"""Cirrove for nemo-python. All socket operations run on the GLib main loop.

Only the GTK 3 widgets for the properties tab live in Nemo. The sharing window
runs in a separate process. Never resolve a path through the mounted filesystem
to paint a badge or build a menu.
"""
from collections import Counter, defaultdict, deque
import gettext
import json
import os
import re
import subprocess
from urllib.parse import urlsplit
from weakref import WeakSet

import gi

gi.require_version("Nemo", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gio, GLib, GObject, Gtk, Nemo

SOCKET = os.path.join(
    os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}", "cirrove", "control.sock"
)
CONTROL_REQUEST_LIMIT = 8192
REPLY_LIMIT = 1024 * 1024
REMEMBERED = 512
SHARING_PROVIDERS = ("onedrive", "googledrive", "nextcloud", "dropbox")
APP_ID = "io.github.Dandiccf.Cirrove"


def _catalogue():
    data_home = os.environ.get("XDG_DATA_HOME")
    for directory in (os.environ.get("CIRROVE_LOCALE_DIR"),
                      os.path.join(data_home, "locale") if data_home else None,
                      os.path.expanduser("~/.local/share/locale"), "/usr/share/locale"):
        if directory:
            try:
                return gettext.translation("cirrove", localedir=directory).gettext
            except OSError:
                continue
    return gettext.NullTranslations().gettext


_ = _catalogue()


def emblem_names():
    data = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
    names = {state: f"{APP_ID}-{state}" for state in ("kept", "fetching")}
    for base in (data, "/usr/local/share", "/usr/share"):
        apps = os.path.join(base, "icons", "hicolor", "scalable", "apps")
        if all(os.path.isfile(os.path.join(apps, name + ".svg")) for name in names.values()):
            return names
    return {"kept": "emblem-ok-symbolic", "fetching": "emblem-synchronizing-symbolic"}


EMBLEMS = emblem_names()


# Keep the client-side URL policy identical to the standalone Nautilus extension.
def plugin_provider(provider):
    # Match the two lowercase, 1..32 character segments in the plugin protocol.
    segment = r"[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?"
    return isinstance(provider, str) and re.fullmatch(rf"ext\.{segment}\.{segment}", provider) is not None


def supports_sharing(provider):
    return provider in SHARING_PROVIDERS or plugin_provider(provider)


def supports_browser(provider):
    return provider == "icloud" or supports_sharing(provider)


def trusted_browser_url(url, provider, server=None):
    """Repeat the daemon's origin check before anything reaches a browser.

    Compared as text on purpose: the daemon sends a normalized address, so
    anything a URL parser would have to repair is refused instead. ``server`` is
    the configured Nextcloud base or the verified plugin origin from the reply.
    """
    def plain(value):
        return (isinstance(value, str) and len(value) <= 2048 and value.startswith("https://")
                and value.isascii() and value.isprintable() and not set(value) & set(' \\"<>'))

    if not plain(url) or not supports_browser(provider):
        return False
    host, slash, path = url[len("https://"):].partition("/")
    if not host or not slash or any(char in host for char in "@?#"):
        return False
    if provider == "icloud":
        return url in ("https://www.icloud.com/iclouddrive", "https://www.icloud.com/iclouddrive/")
    if plugin_provider(provider):
        if server != "https://" + host or any(c in host for c in "%^|") or host.endswith(":"):
            return False
        try:
            parsed = urlsplit(url)
            return bool(parsed.hostname) and parsed.port != 0
        except ValueError:
            return False
    if provider == "nextcloud":
        steps = path.split("?")[0].split("#")[0].lower().replace("%2e", ".").split("/")
        return (plain(server) and server.endswith("/") and url.startswith(server)
                and "?" not in server and "#" not in server
                and not {".", ".."} & set(steps)
                and re.fullmatch(r"(?:index\.php/)?f/[0-9]{1,32}|apps/files/|s/[A-Za-z0-9_-]+",
                                 url[len(server):]) is not None)
    if provider == "onedrive":
        return (host in ("onedrive.live.com", "1drv.ms")
                or any(host.endswith(domain) and host[0] != "."
                       for domain in (".onedrive.live.com", ".sharepoint.com", ".sharepoint-df.com")))
    return host in {"googledrive": ("drive.google.com", "docs.google.com"),
                    "dropbox": ("www.dropbox.com",)}.get(provider, ())


def encode_request_line(verb, body=None):
    line = verb if body is None else verb + " " + json.dumps(body, ensure_ascii=False)
    return (line + "\n").encode("utf-8")


class Exchange:
    """One bounded EOF-framed reply, or newline-framed events until disconnect."""
    def __init__(self, line, done, event=None, timeout=3):
        self.line = line
        self.done = done
        self.event = event
        self.buffer = bytearray()
        self.cancel = Gio.Cancellable()
        self.timer = GLib.timeout_add(timeout * 1000, self._expired)
        self.connection = None
        try:
            client = Gio.SocketClient.new()
            client.connect_async(Gio.UnixSocketAddress.new(SOCKET), self.cancel, self._connected)
        except (GLib.Error, ValueError):
            self._finish()

    def _expired(self):
        self.timer = None
        self._finish()
        return False

    def _finish(self, reply=None):
        if self.done is None:
            return
        done, self.done = self.done, None
        if self.timer:
            GLib.source_remove(self.timer)
        self.cancel.cancel()
        self.connection = self.event = None
        done(reply)

    def _connected(self, client, result):
        if not self.done:
            return
        try:
            self.connection = client.connect_finish(result)
            self.connection.get_output_stream().write_all_async(
                self.line, GLib.PRIORITY_DEFAULT, self.cancel, self._written)
        except GLib.Error:
            self._finish()

    def _written(self, stream, result):
        if not self.done:
            return
        try:
            ok, count = stream.write_all_finish(result)
            if ok and count == len(self.line):
                self._read()
            else:
                self._finish()
        except GLib.Error:
            self._finish()

    def _read(self):
        self.connection.get_input_stream().read_bytes_async(
            65536, GLib.PRIORITY_DEFAULT, self.cancel, self._received)

    def _received(self, stream, result):
        if not self.done:
            return
        try:
            chunk = stream.read_bytes_finish(result).get_data()
            if not chunk:
                reply = json.loads(self.buffer) if self.buffer and not self.event else None
                if not isinstance(reply, dict) or reply.get("refusal") is not None:
                    reply = None
                self._finish(reply)
                return
            self.buffer.extend(chunk)
            if len(self.buffer) > REPLY_LIMIT:
                self._finish()
                return
            if self.event:
                while b"\n" in self.buffer:
                    line, _, self.buffer = self.buffer.partition(b"\n")
                    event = json.loads(line)
                    if not isinstance(event, dict):
                        self._finish()
                        return
                    if event.get("event") == "lagged" and not self.timer:
                        self.timer = GLib.timeout_add(3000, self._expired)
                    if event.get("event") == "ready" and self.timer:
                        # Idle time after priming is normal, even for hours.
                        GLib.source_remove(self.timer)
                        self.timer = None
                    self.event(event)
            self._read()
        except (GLib.Error, ValueError, RecursionError):
            self._finish()


def request_async(verb, body, done, timeout=3):
    line = encode_request_line(verb, body)
    if len(line) > CONTROL_REQUEST_LIMIT:
        GLib.idle_add(done, None)
        return
    Exchange(line, done, timeout=timeout)


def capabilities(reply):
    caps = reply.get("capabilities") if reply else None
    if not isinstance(caps, dict):
        return set()
    return {name for name, version in caps.items() if type(version) is int and version == 1}


def valid_text(value):
    return (isinstance(value, str) and value.strip() and "\0" not in value
            and not re.search(r"[\ud800-\udfff]", value))


def valid_path(path):
    return (valid_text(path) and path.startswith("/") and len(path) <= 16384
            and all(part not in ("", ".", "..") for part in path[1:].split("/")))


def local_path(file):
    if file.is_gone() or file.get_uri_scheme() != "file" or not (file.get_uri() or "").startswith("file:///"):
        return None
    location = file.get_location()
    path = location.get_path() if location else None
    return path if valid_path(path) else None


def mounts(status):
    """Keep ambiguous or ineligible child mounts as barriers to parent matches."""
    if not status or type(status.get("protocol_version")) is not int or status["protocol_version"] != 1:
        return {}
    rows = status.get("accounts")
    if not isinstance(rows, list) or not all(
            isinstance(row, dict) and isinstance(row.get("mounted"), bool) for row in rows):
        return {}
    rows = [row for row in rows if row.get("mounted") is True]
    if not all(valid_path(row.get("mount_path")) for row in rows):
        return {}
    counts = {key: Counter(row[key] for row in rows if valid_text(row.get(key)))
              for key in ("account_id", "label", "mount_path")}
    result = {}
    for row in rows:
        path = row["mount_path"]
        identity = dict(account=row.get("account_id"), provider=row.get("provider"),
                        label=row.get("label"), drive=row.get("drive_id"),
                        root=row.get("root_id"), mount=path)
        eligible = (row.get("recovery_only") is False
                    and all(map(valid_text, identity.values()))
                    and all(counts[key][row[key]] == 1 for key in counts))
        result[path] = identity if eligible else None
    return result


def locate(drives, path):
    if path:
        root = max((m for m in drives if path == m or path.startswith(m + "/")),
                   key=len, default=None)
        return drives.get(root)


def state_for(reply, relative):
    states = reply.get("states") if reply else None
    if not isinstance(states, list) or len(states) != 1:
        return None
    row = states[0]
    if (isinstance(row, dict) and row.get("path") == relative and row.get("refusal") is None
            and row.get("kind") in ("file", "folder") and valid_text(row.get("item"))
            and row.get("pinned") in (None, "direct", "inherited")
            and all(type(row.get(k)) is int and 0 <= row[k] < 2**64 for k in ("resident", "size"))):
        return row


def settled(state):
    return state["kind"] == "folder" or state["resident"] >= state["size"]


def describe(state):
    if state.get("cached_only"):
        return _("Current version cached temporarily")
    if not state.get("pinned"):
        return _("On demand")
    inherited = state["pinned"] == "inherited"
    if settled(state):
        return _("Kept offline through a folder") if inherited else _("Kept offline")
    template = (_("Kept offline through a folder · fetching {percent}%") if inherited
                else _("Kept offline · fetching {percent}%"))
    return template.format(percent=100 * state["resident"] // state["size"])


def human_bytes(n):
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if n < 1024 or unit == "TB":
            return f"{n} B" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024


def properties(state, mount):
    pairs = [(_("Availability"), describe(state))]
    if state["kind"] == "file":
        resident, size = state["resident"], state["size"]
        if resident >= size and size:
            template = (_("all {size}") if state.get("pinned") and not state.get("cached_only")
                        else _("all {size}, until the space is needed"))
            local = template.format(size=human_bytes(size))
        elif resident:
            local = _("{here} of {total}").format(here=human_bytes(resident), total=human_bytes(size))
        else:
            local = _("not downloaded yet")
        pairs.append((_("On this computer"), local))
    coverage = {"direct": _("yes"), "inherited": _("yes, through a folder above")}
    pairs.extend([
        (_("Kept offline"), _("current version not protected") if state.get("cached_only")
         else coverage.get(state.get("pinned"), _("no"))),
        (_("Cloud account"), mount["label"]),
        (_("Provider"), mount["provider"]),
    ])
    return pairs


def launch(*commands):
    for command in commands:
        try:
            subprocess.Popen(command, start_new_session=True, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return
        except OSError:
            continue


class DisplayedFiles:
    """Track Nemo's native files even when their Python wrappers disappear."""

    def __init__(self):
        self._native = {}
        self._python = WeakSet()

    def add(self, file):
        weak_ref = getattr(file, "weak_ref", None)
        if not callable(weak_ref):
            try:
                self._python.add(file)
            except TypeError:
                pass  # Never retain a non-weakrefable file.
            return

        # PyGObject hashes the native pointer, stable across wrapper recreation.
        key = hash(file)
        existing = self._native.get(key)
        if existing is not None:
            if existing() == file:
                return
            self._detach(key, existing)

        def retired(*_args):
            if self._native.get(key) is gref:
                del self._native[key]

        gref = weak_ref(retired)
        self._native[key] = gref

    def _detach(self, key, gref):
        if self._native.get(key) is gref:
            del self._native[key]
        if gref() is not None:
            try:
                gref.unref()
            except ValueError:
                pass  # Finalized between the liveness check and unref.

    def snapshot(self):
        files = []
        for key, gref in list(self._native.items()):
            file = gref()
            if file is None or file.is_gone():
                self._detach(key, gref)
            else:
                files.append(file)
        for file in list(self._python):
            if file.is_gone():
                self._python.discard(file)
            else:
                files.append(file)
        return files

    def clear(self):
        for key, gref in list(self._native.items()):
            self._detach(key, gref)
        self._python.clear()


class CirroveExtension(GObject.GObject, Nemo.InfoProvider, Nemo.MenuProvider,
                       Nemo.ColumnProvider, Nemo.PropertyPageProvider, Nemo.NameAndDescProvider):
    def __init__(self):
        super().__init__()
        self.drives = {}
        self.caps = set()
        self.shown = {}
        # Metadata is bounded, but Nemo can still display evicted paths or
        # several FileInfo objects for the same path in different views.
        self.displayed = defaultdict(DisplayedFiles)
        self.pending = {}
        self.queue = deque()
        self.warming = set()
        self.active = 0
        self.epoch = 0
        self.delay = 2000
        self._watch()

    def get_name_and_desc(self):
        return ["Cirrove:::" + _("Whether the file is kept offline")]

    def _watch(self):
        self.levels = {}
        self.loading = True
        self.ready = False
        Exchange(b"subscribe\n", self._disconnected, self._event)
        return False

    def _disconnected(self, _reply):
        self.ready = self.loading = False
        self._reset()
        self._drain()
        GLib.timeout_add(self.delay, self._watch)
        self.delay = min(60000, self.delay * 2)

    def _invalidate(self, account=None):
        for path, (mount, state) in list(self.shown.items()):
            if account is None or mount["account"] == account:
                self.shown.pop(path, None)
        # A second generation can arrive before Nemo repaints the first.
        # Retire the old account bindings only on a full mount reset.
        if account is None:
            files = {file for group in self.displayed.values() for file in group.snapshot()}
            for group in self.displayed.values():
                group.clear()
            self.displayed = defaultdict(DisplayedFiles)
        else:
            group = self.displayed.get(account)
            files = group.snapshot() if group is not None else []
        for file in files:
            file.invalidate_extension_info()

    def _reset(self):
        self.epoch += 1
        self.drives = {}
        self.caps = set()
        self._invalidate()

    def _event(self, event):
        kind = event.get("event")
        if kind == "account":
            account = event.get("account_id")
            level = event.get("kept_generation")
            if valid_text(account) and type(level) is int:
                previous = self.levels.get(account)
                self.levels[account] = level
                if self.ready and previous != level:
                    self._invalidate(account)
        elif kind == "lagged":
            self.ready = False
            self.loading = True
            self.levels.clear()
            self._reset()
        elif kind == "ready":
            self.ready = True
            self.delay = 2000
            self._refresh()
        elif self.ready and kind in ("mount", "account_removed"):
            self.loading = True
            self._reset()
            self._refresh()

    def _refresh(self, delay=2000):
        epoch = self.epoch

        def retry():
            if epoch == self.epoch:
                self._refresh(min(delay * 2, 60000))
            return False

        def adopted(status):
            if epoch == self.epoch:
                self.drives = mounts(status)
                self.loading = False
                self._drain()
                # A dropped status exchange need not interrupt the event
                # stream. Retry discovery without holding up Nemo's listing.
                if status is None:
                    GLib.timeout_add(delay, retry)

        def discovered(reply):
            if epoch == self.epoch:
                self.caps = capabilities(reply)
                if "paths-cached-selected" in self.caps:
                    request_async("status", None, adopted)
                else:
                    adopted(None if reply is None else {})

        request_async("capabilities", None, discovered)

    def update_file_info_full(self, provider, handle, closure, file):
        path = local_path(file)
        if not path or (not self.loading and not locate(self.drives, path)):
            return Nemo.OperationResult.COMPLETE
        if len(self.pending) >= REMEMBERED or len(self.queue) >= REMEMBERED:
            return Nemo.OperationResult.COMPLETE
        self.pending[handle] = (provider, closure)
        self._enqueue(file, path, handle)
        return Nemo.OperationResult.IN_PROGRESS

    def cancel_update(self, provider, handle):
        self.pending.pop(handle, None)

    def update_file_info(self, file):
        # Older loaders can only consume a completed result. On a cold lookup
        # invalidate once the reply is cached, then paint from it on re-entry.
        path = local_path(file)
        if path in self.shown:
            self._paint(file, *self.shown[path])
        else:
            self._warm(file, path)
        return Nemo.OperationResult.COMPLETE

    def _warm(self, file, path):
        # A folder background need not have appeared in the listing. Menus
        # and property pages are synchronous, so populate their cache on idle.
        if (path and path not in self.warming and len(self.queue) < REMEMBERED
                and (self.loading or locate(self.drives, path))):
            self.warming.add(path)
            self._enqueue(file, path, None)

    def _enqueue(self, file, path, handle):
        self.queue.append((file, path, handle))
        if len(self.queue) == 1:
            GLib.idle_add(self._drain)

    def _drain(self):
        while self.queue and not self.loading and self.active < 8:
            file, path, handle = self.queue.popleft()
            if handle is not None and handle not in self.pending:
                continue
            mount = locate(self.drives, path)
            if not mount or local_path(file) != path:
                if handle is None:
                    self.warming.discard(path)
                self._complete(file, handle, None, None)
            else:
                self._ask(file, path, handle, mount)
        return False

    def _ask(self, file, path, handle, mount, retry=True):
        self.active += 1
        relative = path[len(mount["mount"]) + 1:]
        epoch, level = self.epoch, self.levels.get(mount["account"])

        def answered(reply):
            self.active -= 1
            state = None
            current = (self.epoch == epoch and local_path(file) == path
                       and (handle is None or handle in self.pending))
            if current and self.levels.get(mount["account"]) != level:
                # A pin changed while the reply was in flight. One fresh read
                # covers the race without starving completion on a busy drive.
                if retry:
                    self._ask(file, path, handle, mount, retry=False)
                    return
            elif current:
                state = state_for(reply, relative)
                self.shown.pop(path, None)
                if state:
                    if len(self.shown) >= REMEMBERED:
                        self.shown.pop(next(iter(self.shown)))
                    self.shown[path] = (mount, state)
            if handle is None:
                self.warming.discard(path)
            self._complete(file, handle, mount, state)
            self._drain()

        request_async("paths-cached-selected", dict(selection=mount, paths=[relative]), answered)

    def _complete(self, file, handle, mount, state):
        if handle is None:
            if state:
                file.invalidate_extension_info()
            return
        token = self.pending.pop(handle, None)
        if token:
            provider, closure = token
            try:
                self._paint(file, mount, state)
            finally:
                Nemo.InfoProvider.update_complete_invoke(
                    closure, provider, handle, Nemo.OperationResult.COMPLETE)

    def _paint(self, file, mount, state):
        if state:
            self.displayed[mount["account"]].add(file)
            if state.get("pinned") and not state.get("cached_only"):
                file.add_emblem(EMBLEMS["kept" if settled(state) else "fetching"])
            file.add_string_attribute("cirrove_status", describe(state))

    def get_columns(self):
        return [Nemo.Column(name="Cirrove::status", attribute="cirrove_status", label=_("Cirrove"),
                            description=_("Whether the file is kept offline"))]

    def get_property_pages(self, files):
        if len(files) != 1:
            return []
        path = local_path(files[0])
        entry = self.shown.get(path)
        if not entry:
            self._warm(files[0], path)
            return []
        mount, state = entry
        grid = Gtk.Grid(column_spacing=16, row_spacing=8, border_width=12)
        for row, (label, text) in enumerate(properties(state, mount)):
            grid.attach(Gtk.Label(label=label, xalign=1), 0, row, 1, 1)
            grid.attach(Gtk.Label(label=text, xalign=0, selectable=True, wrap=True,
                                  max_width_chars=42), 1, row, 1, 1)
        grid.show_all()
        return [Nemo.PropertyPage(name="Cirrove::properties", label=Gtk.Label(label=_("Cirrove")),
                                  page=grid)]

    def get_background_items(self, window, current_folder):
        return self.get_file_items(window, [current_folder])

    def get_file_items(self, window, files):
        if not files or len(files) > 200:
            return []
        paths = [local_path(file) for file in files]
        mount = locate(self.drives, paths[0])
        if not mount or any(locate(self.drives, path) != mount for path in paths):
            return []
        entries = [(file, path, path[len(mount["mount"]) + 1:]) for file, path in zip(files, paths)]
        items = []

        def add(action, label):
            item = Nemo.MenuItem(name="Cirrove::" + action, label=label, icon=APP_ID + "-symbolic")
            item.connect("activate", self._activate, action, mount, entries)
            items.append(item)

        for file, path, relative in entries:
            if path not in self.shown:
                self._warm(file, path)
        states = [self.shown[path][1] for path in paths if path in self.shown]
        if len(states) == len(files) and all(relative for _, _, relative in entries):
            direct = all(s.get("pinned") == "direct" for s in states)
            if direct:
                if len(states) == 1 and states[0].get("cached_only"):
                    add("pin", _("Keep current version offline"))
                add("unpin", _("Stop keeping offline"))
            elif all(s.get("can_pin") is True for s in states):
                if all(s["kind"] == "folder" for s in states):
                    add("pin", _("Keep folder offline") if len(files) == 1 else _("Keep folders offline"))
                else:
                    add("pin", _("Keep offline"))
        if len(files) == 1:
            if supports_browser(mount["provider"]) and "item-web-url" in self.caps:
                add("open_in_browser", _("Open in Browser"))
            if supports_sharing(mount["provider"]) and "item-sharing" in self.caps:
                add("manage_sharing", _("Manage Sharing…"))
        return items

    def _activate(self, item, action, mount, entries):
        def current(drives):
            return all(local_path(file) == path and locate(drives, path) == mount
                       for file, path, _ in entries)

        def checked(status):
            if not current(self.drives) or not current(mounts(status)):
                return
            if action in ("pin", "unpin"):
                self._offline(action + "-selected", mount, entries)
            else:
                request_async("capabilities", None, discovered)

        def discovered(reply):
            caps = capabilities(reply)
            if not current(self.drives):
                return
            file, path, relative = entries[0]
            if action == "manage_sharing" and "item-sharing" in caps:
                launch(["cirrove", "share", "--socket", SOCKET, "--dialog", "--", path])
            elif action == "open_in_browser" and "item-web-url" in caps:
                request_async("item-web-url", dict(selection=mount, path=relative), opened, timeout=11)

        def opened(reply):
            if (reply and current(self.drives)
                    and trusted_browser_url(reply.get("url"), mount["provider"], reply.get("server"))):
                launch(["gio", "open", reply["url"]], ["xdg-open", reply["url"]])

        request_async("status", None, checked)

    def _offline(self, verb, mount, entries):
        # Preflight the entire selection before the first change. A refused or
        # lost reply stops the sequence. Never retry by label.
        changes = deque()
        for file, path, relative in entries:
            entry = self.shown.get(path)
            if not entry:
                return
            body = dict(mount, path=relative, recursive=entry[1]["kind"] == "folder")
            if len(encode_request_line(verb, body)) > CONTROL_REQUEST_LIMIT:
                return
            changes.append((file, path, body))

        def send():
            file, path, body = changes.popleft()
            if local_path(file) != path or locate(self.drives, path) != mount:
                return

            def changed(reply):
                self.shown.pop(path, None)
                if not file.is_gone():
                    file.invalidate_extension_info()
                if changes and reply and reply.get("accepted") is True:
                    send()

            request_async(verb, body, changed)

        send()
