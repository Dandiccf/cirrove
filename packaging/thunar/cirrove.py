"""Cirrove offline actions and file properties for Thunar (GTK 3)."""

import gettext
import json
import os
import re
import socket
import subprocess
import time
from urllib.parse import unquote, urlsplit

import gi

gi.require_version("Thunarx", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, GObject, Gtk, Thunarx

DEFAULT_SOCKET = os.path.join(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}",
                              "cirrove", "control.sock")
SOCKET = os.environ.get("CIRROVE_SOCKET") or DEFAULT_SOCKET
SHARING_PROVIDERS = ("onedrive", "googledrive", "nextcloud", "dropbox")
TIMEOUT = 3
STATUS_TTL = 2
LIMIT = 8192
MAX_REPLY = 1024 * 1024
PATHS = "paths-cached-selected"


def catalogue():
    data_home = os.environ.get("XDG_DATA_HOME")
    for directory in (os.environ.get("CIRROVE_LOCALE_DIR"),
                      os.path.join(data_home, "locale") if data_home else None,
                      os.path.expanduser("~/.local/share/locale"), "/usr/share/locale"):
        if directory:
            try:
                return gettext.translation("cirrove", localedir=directory).gettext
            except OSError:
                pass
    return gettext.NullTranslations().gettext


_ = catalogue()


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


def request_line(verb, body=None):
    line = verb if body is None else verb + " " + json.dumps(body, ensure_ascii=False)
    payload = (line + "\n").encode()
    if len(payload) > LIMIT:
        raise ValueError("control line too long")
    return payload


def decode(data):
    try:
        reply = json.loads(data)
    except (ValueError, RecursionError):
        return None
    if isinstance(reply, dict) and reply.get("refusal") is None:
        return reply
    return None


def request_async(payload, callback, timeout=TIMEOUT, event=None):
    """One short local write and a bounded, nonblocking reply on Thunar's loop."""
    try:
        stream = socket.socket(socket.AF_UNIX)
    except OSError:
        callback(None)
        return
    data = bytearray()

    def expired():
        GLib.source_remove(watch)
        stream.close()
        callback(None)
        return False

    def readable(_fd, _condition):
        nonlocal timer
        try:
            chunk = stream.recv(65536)
        except BlockingIOError:
            return True
        except OSError:
            chunk = None
        if chunk:
            data.extend(chunk)
            if len(data) <= MAX_REPLY:
                if event is None:
                    return True
                # Subscription records are newline framed, including when a
                # single read ends halfway through the next record.
                while b"\n" in data:
                    end = data.index(b"\n")
                    row = decode(data[:end])
                    del data[:end + 1]
                    if not row:
                        break
                    if row.get("event") == "ready" and timer:
                        GLib.source_remove(timer)
                        timer = None
                    elif row.get("event") == "lagged" and not timer:
                        timer = GLib.timeout_add(int(timeout * 1000), expired)
                    event(row)
                else:
                    return True
        if timer:
            GLib.source_remove(timer)
        stream.close()
        callback(decode(data) if chunk == b"" and event is None else None)
        return False

    try:
        # Linux AF_UNIX connects immediately or fails if the queue is full.
        stream.setblocking(False)
        stream.connect(SOCKET)
        stream.sendall(payload)
    except OSError:
        stream.close()
        callback(None)
        return
    watch = GLib.io_add_watch(stream.fileno(), GLib.PRIORITY_DEFAULT,
                              GLib.IO_IN | GLib.IO_HUP | GLib.IO_ERR, readable)
    timer = GLib.timeout_add(int(timeout * 1000), expired)


def valid_path(path):
    return (isinstance(path, str) and path.startswith("/") and "\0" not in path
            and all(part not in ("", ".", "..") for part in path[1:].split("/")))


def local_path(file):
    uri = file.get_uri()
    if not isinstance(uri, str) or not uri.startswith("file:///") or "?" in uri or "#" in uri:
        return None
    # Never stat a selected path, follow symlinks or silently replace invalid UTF-8.
    path = unquote(uri[7:], errors="strict").removesuffix("/")
    return path if valid_path(path) else None


def locate(status, paths):
    """Check all mount boundaries before filtering out ineligible accounts."""
    if not status or type(status.get("protocol_version")) is not int or status["protocol_version"] != 1:
        return None
    rows = status.get("accounts")
    if not isinstance(rows, list) or any(
            not isinstance(a, dict) or type(a.get("mounted")) is not bool for a in rows):
        return None
    mounts = [a for a in rows if a["mounted"]]
    if not all(valid_path(a.get("mount_path")) for a in mounts):
        return None
    selected = None
    relative = []
    for path in paths:
        matches = [a for a in mounts if path == a["mount_path"] or path.startswith(a["mount_path"] + "/")]
        if not matches:
            return None
        row = max(matches, key=lambda a: len(a["mount_path"]))
        if selected is not None and row is not selected:
            return None
        selected = row
        relative.append(path[len(row["mount_path"]) + 1:])
    if selected is None or selected.get("recovery_only") is not False:
        return None
    for field in ("account_id", "label", "mount_path"):
        if sum(a.get(field) == selected.get(field) for a in mounts) != 1:
            return None
    identity = dict(label=selected.get("label"), account=selected.get("account_id"),
                    provider=selected.get("provider"), drive=selected.get("drive_id"),
                    root=selected.get("root_id"), mount=selected["mount_path"])
    if all(isinstance(value, str) and value.strip() and "\0" not in value
           and not re.search(r"[\ud800-\udfff]", value) for value in identity.values()):
        return identity, relative
    return None


def states_for(reply, paths):
    states = reply.get("states") if reply else None
    if not isinstance(states, list) or len(states) != len(paths):
        return []
    for state, path in zip(states, paths):
        if (not isinstance(state, dict) or state.get("path") != path or state.get("refusal") is not None
                or state.get("kind") not in ("file", "folder") or not state.get("item")
                or state.get("pinned") not in (None, "direct", "inherited")
                or any(type(state.get(k)) is not int or state[k] < 0 for k in ("resident", "size"))):
            return []
    return states


def path_batches(identity, paths):
    """Split only between names, counting JSON escaping, separators and newline."""
    batch = []
    overhead = len(request_line(PATHS, dict(selection=identity, paths=[])))
    used = overhead
    for path in paths:
        size = len(json.dumps(path, ensure_ascii=False).encode())
        if batch and used + 2 + size > LIMIT:
            yield batch
            batch = []
            used = overhead
        used += size + (2 if batch else 0)
        batch.append(path)
    yield batch


def availability(state):
    if state.get("cached_only"):
        return _("Current version cached temporarily")
    if not state.get("pinned"):
        return _("On demand")
    inherited = state["pinned"] == "inherited"
    if state["kind"] == "file" and state["resident"] < state["size"]:
        text = (_("Kept offline through a folder · fetching {percent}%") if inherited
                else _("Kept offline · fetching {percent}%"))
        return text.format(percent=100 * state["resident"] // state["size"])
    return _("Kept offline through a folder") if inherited else _("Kept offline")


def alert(message):
    dialog = Gtk.MessageDialog(message_type=Gtk.MessageType.ERROR, buttons=Gtk.ButtonsType.CLOSE,
                               text=message)
    dialog.connect("response", lambda widget, _response: widget.destroy())
    dialog.show_all()


def launch(command):
    try:
        subprocess.Popen(command, start_new_session=True, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return True
    except OSError:
        return False


def open_browser(identity, reply):
    url = reply.get("url") if reply else None
    if (reply and trusted_browser_url(url, identity["provider"], reply.get("server"))
            and (launch(["gio", "open", url]) or launch(["xdg-open", url]))):
        return
    alert(_("Cirrove could not open this item in the browser."))


def share(identity, path, status):
    # The CLI accepts an absolute path, so check the original mount again.
    selected = locate(status, [path])
    command = ["cirrove", "share", "--dialog", "--socket", SOCKET]
    if not selected or selected[0] != identity or not launch(command + [path]):
        alert(_("Cirrove could not open sharing for this item."))


def change_pins(payloads):
    """One request in flight. Never retry an uncertain change."""
    pending = iter(payloads)

    def next_item(reply):
        if not reply or reply.get("accepted") is not True:
            alert(_("Cirrove could not change offline availability"))
            return
        payload = next(pending, None)
        if payload is not None:
            request_async(payload, next_item)

    request_async(next(pending), next_item)


class CirroveThunar(GObject.GObject, Thunarx.MenuProvider, Thunarx.PropertyPageProvider):
    def __init__(self):
        super().__init__()
        self.watching = False
        self.ready = False
        self.levels = {}
        self.recent = ()
        self._reset()
        self._prime()

    def _reset(self):
        self.status = None
        self.caps = {}
        self.expires = 0
        self.discovery = None
        self._forget_paths()

    def _forget_paths(self):
        # Replacing the cache also fences replies from the previous generation.
        self.cache = {}
        self.pending = set()

    def _prime(self):
        if self.discovery is not None or time.monotonic() < self.expires:
            return
        # Without a live mount subscription the TTL is the only evidence
        # that a cached path still belongs to the same account and drive.
        if not self.ready:
            self._reset()
        self.discovery = token = object()

        def adopted(status):
            if self.discovery is not token:
                return
            self.discovery = None
            self.expires = time.monotonic() + STATUS_TTL
            self.status = status
            self.caps = {}
            self._forget_paths()
            if status:
                request_async(request_line("capabilities"), lambda reply: discovered(status, reply))
                self._warm(self.recent)

        def discovered(status, reply):
            if status is not self.status:
                return
            caps = reply.get("capabilities") if reply else None
            self.caps = caps if isinstance(caps, dict) else {}
            if not self.watching and type(self.caps.get("events")) is int and self.caps["events"] == 1:
                self.watching = True
                request_async(request_line("subscribe"), self._disconnected, event=self._event)

        GLib.idle_add(request_async, request_line("status"), adopted)

    def _disconnected(self, _reply):
        self.watching = self.ready = False
        self.levels.clear()
        self._reset()

    def _event(self, event):
        kind = event.get("event")
        if kind == "ready":
            self.ready = True
        elif kind == "lagged" or (self.ready and kind in ("mount", "account_removed")):
            if kind == "lagged":
                self.ready = False
                self.levels.clear()
            self._reset()
            self._prime()
        elif kind == "account":
            account, level = event.get("account_id"), event.get("kept_generation")
            if isinstance(account, str) and type(level) is int:
                changed = self.levels.get(account) != level
                self.levels[account] = level
                if self.ready and changed:
                    self._forget_paths()
                    self._warm(self.recent)

    def _warm(self, absolute):
        if self.discovery is not None or absolute in self.pending or len(self.pending) >= 8:
            return
        selected = locate(self.status, absolute)
        if not selected:
            return
        identity, paths = selected
        cache = self.cache
        missing = [path for full, path in zip(absolute, paths) if full not in cache]
        if not missing:
            return
        self.pending.add(absolute)
        batches = path_batches(identity, missing)

        def fetch():
            if cache is not self.cache:
                return
            try:
                batch = next(batches, None)
                if batch:
                    payload = request_line(PATHS, dict(selection=identity, paths=batch))
                    request_async(payload, lambda reply: answered(batch, reply))
                    return
            except ValueError:
                pass  # An individual path exceeds the wire limit.
            self.pending.discard(absolute)

        def answered(batch, reply):
            if cache is not self.cache:
                return
            rows = states_for(reply, batch)
            if not rows:
                self.pending.discard(absolute)
                return
            for row in rows:
                full = os.path.join(identity["mount"], row["path"]) if row["path"] else identity["mount"]
                cache[full] = row
                if len(cache) > 512:
                    cache.pop(next(iter(cache)))
            fetch()

        GLib.idle_add(fetch)

    def selection(self, files):
        if not files or len(files) > 200:
            return None
        paths = tuple(local_path(file) for file in files)
        if None in paths or len(set(paths)) != len(paths):
            return None
        self.recent = paths
        self._prime()
        return locate(self.status, paths)

    def get_file_menu_items(self, window, files):
        try:
            selected = self.selection(files)
            if not selected:
                return []
            identity, paths = selected
            if any(path not in self.cache for path in self.recent):
                self._warm(self.recent)
                return []
            states = [self.cache[path] for path in self.recent]
            items = []

            def add(name, label, action):
                def activate(_item):
                    self._reset()
                    action()

                item = Thunarx.MenuItem(name="CirroveThunar::" + name, label=label,
                                        tooltip="", icon="io.github.Dandiccf.Cirrove-symbolic")
                item.connect("activate", activate)
                items.append(item)

            stop = all(row.get("pinned") == "direct" for row in states)
            if all(paths) and (stop or all(row.get("can_pin") is True for row in states)):
                verb = "unpin-selected" if stop else "pin-selected"
                label = _("Stop keeping offline") if stop else _("Keep offline")
                if not stop and all(row["kind"] == "folder" for row in states):
                    label = _("Keep folder offline") if len(paths) == 1 else _("Keep folders offline")
                payloads = [request_line(verb, dict(identity, path=row["path"], recursive=row["kind"] == "folder"))
                            for row in states]
                add(verb, label, lambda: change_pins(payloads))

            provider = identity["provider"]
            if len(paths) == 1 and supports_browser(provider):
                browser = self.caps.get("item-web-url")
                sharing = self.caps.get("item-sharing")
                if type(browser) is int and browser >= 1:
                    line = request_line("item-web-url", dict(selection=identity, path=paths[0]))
                    add("browser", _("Open in Browser"),
                        lambda: request_async(line, lambda reply: open_browser(identity, reply), timeout=11))
                if supports_sharing(provider) and type(sharing) is int and sharing >= 1:
                    path = os.path.join(identity["mount"], paths[0]) if paths[0] else identity["mount"]
                    add("share", _("Manage Sharing…"),
                        lambda: request_async(request_line("status"), lambda status: share(identity, path, status)))
            return items
        except (OSError, ValueError):
            return []

    def get_folder_menu_items(self, window, folder):
        return self.get_file_menu_items(window, [folder])

    def get_property_pages(self, files):
        if len(files) != 1:
            return []
        try:
            selected = self.selection(files)
            if not selected:
                return []
            identity, paths = selected
            payload = request_line(PATHS, dict(selection=identity, paths=paths))
        except (OSError, ValueError):
            return []

        page = Thunarx.PropertyPage()
        page.set_label(_("Cirrove"))
        grid = Gtk.Grid(row_spacing=10, column_spacing=18, border_width=12)
        page.add(grid)
        values = []
        for index, (caption, text) in enumerate((
                (_("Cloud account"), identity["label"]), (_("Provider"), identity["provider"]),
                (_("Availability"), "…"), (_("On this computer"), "…"))):
            grid.attach(Gtk.Label(label=caption, xalign=1), 0, index, 1, 1)
            value = Gtk.Label(label=text, xalign=0, selectable=True)
            grid.attach(value, 1, index, 1, 1)
            values.append(value)
        button = Gtk.Button(label=_("Refresh connection status"))
        grid.attach(button, 1, len(values), 1, 1)

        def refresh(source):
            def refreshed(reply):
                states = states_for(reply, paths)
                state = states[0] if states else None
                values[2].set_text(availability(state) if state else _("Service unavailable"))
                values[3].set_text(f'{state["resident"]} B' if state and state["kind"] == "file" else "—")
                source.set_sensitive(True)

            source.set_sensitive(False)
            request_async(payload, lambda reply: GLib.idle_add(refreshed, reply))

        button.connect("clicked", refresh)
        page.show_all()
        refresh(button)
        return [page]
