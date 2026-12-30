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
TIMEOUT = 1.5
STATUS_TTL = 2
LIMIT = 8192
MAX_REPLY = 1024 * 1024
PATHS = "paths-cached-selected"


def catalogue():
    for directory in (os.environ.get("CIRROVE_LOCALE_DIR"),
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


def request(payload, deadline):
    """Only for local lookups that Thunar requires before returning a menu or tab."""
    def remaining():
        seconds = deadline - time.monotonic()
        if seconds <= 0:
            raise TimeoutError
        return seconds

    with socket.socket(socket.AF_UNIX) as stream:
        stream.settimeout(remaining())
        stream.connect(SOCKET)
        stream.sendall(payload)
        data = bytearray()
        while len(data) <= MAX_REPLY:
            stream.settimeout(remaining())
            chunk = stream.recv(65536)
            if not chunk:
                reply = decode(data)
                if reply is not None:
                    return reply
                break
            data.extend(chunk)
    raise ValueError("unavailable reply")


def request_async(payload, callback, timeout=TIMEOUT):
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
        try:
            chunk = stream.recv(65536)
        except BlockingIOError:
            return True
        except OSError:
            chunk = None
        if chunk:
            data.extend(chunk)
            if len(data) <= MAX_REPLY:
                return True
        GLib.source_remove(timer)
        stream.close()
        callback(decode(data) if chunk == b"" else None)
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
    command = ["cirrove", "share", "--dialog"]
    if SOCKET != DEFAULT_SOCKET:
        command.extend(["--socket", SOCKET])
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
        self.expires = 0
        self.status = None

    def selection(self, files, deadline):
        if not files or len(files) > 200:
            return None
        paths = [local_path(file) for file in files]
        if None in paths or len(set(paths)) != len(paths):
            return None
        if time.monotonic() >= self.expires:
            self.status = None
            self.expires = time.monotonic() + STATUS_TTL
            self.status = request(request_line("status"), min(deadline, time.monotonic() + 0.1))
        return locate(self.status, paths)

    def get_file_menu_items(self, window, files):
        try:
            deadline = time.monotonic() + TIMEOUT
            selected = self.selection(files, deadline)
            if not selected:
                return []
            identity, paths = selected
            states = []
            for batch in path_batches(identity, paths):
                payload = request_line(PATHS, dict(selection=identity, paths=batch))
                rows = states_for(request(payload, deadline), batch)
                if not rows:
                    return []
                states.extend(rows)
            items = []

            def add(name, label, action):
                def activate(_item):
                    self.expires = 0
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
                caps = request(request_line("capabilities"), deadline).get("capabilities")
                if not isinstance(caps, dict):
                    return items
                browser = caps.get("item-web-url")
                sharing = caps.get("item-sharing")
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
            selected = self.selection(files, time.monotonic() + 0.1)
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
            request_async(payload, refreshed)

        button.connect("clicked", refresh)
        page.show_all()
        refresh(button)
        return [page]
