#!/usr/bin/python3
"""Cirrove's external Strata file provider. JSON lines; never opens selected files."""
import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit

LIMIT = 200
FRAME = 1024 * 1024
TIMEOUT = 1.0
STATUS_LINE_LIMIT = 7680
CONTROL_LINE_LIMIT = 8192
# The daemon asks the provider for an item's page and gives up after nine
# seconds. Wait a little longer, so its reason arrives instead of a timeout.
BROWSER_TIMEOUT = 11.0
SHARING_PROVIDERS = ("onedrive", "googledrive", "nextcloud", "dropbox")


def request_line(verb, body):
    line = verb + (" " + json.dumps(body, ensure_ascii=False) if body is not None else "")
    return (line + "\n").encode("utf-8")


def answer(address, verb, body=None, timeout=TIMEOUT, *, deadline=None):
    line = request_line(verb, body)
    end = time.monotonic() + timeout
    if deadline is not None:
        end = min(end, deadline)

    def remaining():
        seconds = end - time.monotonic()
        if seconds <= 0:
            raise TimeoutError("control request timed out")
        return seconds

    with socket.socket(socket.AF_UNIX) as stream:
        stream.settimeout(remaining())
        stream.connect(address)
        stream.settimeout(remaining())
        stream.sendall(line)
        data = bytearray()
        while True:
            stream.settimeout(remaining())
            part = stream.recv(65536)
            if not part:
                break
            data.extend(part)
            if len(data) > FRAME or time.monotonic() >= end:
                raise ValueError("response limit")
    reply = json.loads(data)
    if not isinstance(reply, dict):
        raise ValueError("malformed response")
    return reply


def exchange(address, verb, body=None, *, deadline=None):
    reply = answer(address, verb, body, deadline=deadline)
    if reply.get("refusal"):
        raise ValueError("service refusal")
    return reply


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


def trusted_sharing_url(url, provider, server=None):
    return supports_sharing(provider) and trusted_browser_url(url, provider, server)


def launch_browser(url):
    """The verified address starts with https://, so it cannot be an option."""
    for command in (["gio", "open", url], ["xdg-open", url]):
        try:
            opener = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                      stderr=subprocess.DEVNULL, start_new_session=True)
            if opener.wait(timeout=2) == 0:
                return True
        except subprocess.TimeoutExpired:
            # Some openers stay as long as the browser they started.
            return True
        except OSError:
            continue
    return False


def launch_share_dialog(address, path, env=None, which=shutil.which):
    """Spawn the common native GTK4/libadwaita sharing dialog when available."""
    environ = os.environ if env is None else env
    if not (environ.get("WAYLAND_DISPLAY") or environ.get("DISPLAY")):
        return False
    desktop = which("cirrove-desktop")
    if not desktop:
        return False
    try:
        proc = subprocess.Popen(
            [desktop, "--socket", address, "--share", path],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        return proc.poll() in (None, 0)
    except OSError:
        return False


PENDING_UPLOAD = "This item has not been uploaded to the cloud yet. Try again after the upload."
NOT_OPENED = "Cirrove could not open this item in the browser."
NOT_SHARED = "Cirrove could not open sharing for this item."
REQUEST_TOO_LONG = "The selected path is too long for a Cirrove sharing request."
UNCERTAIN_SHARE = (
    "Cirrove could not confirm whether the sharing link was created; check the item's sharing settings in the browser before trying again."
)


def open_in_browser(address, account, relative, launch=launch_browser, timeout=BROWSER_TIMEOUT):
    """Open one item's page. None on success, otherwise a sentence for a person."""
    identity = browser_identity(account)
    if not identity:
        return NOT_OPENED
    try:
        reply = answer(address, "item-web-url", dict(selection=identity, path=relative), timeout)
    except (OSError, ValueError):
        return NOT_OPENED
    if reply.get("refusal"):
        return PENDING_UPLOAD if reply.get("code") == "pending_upload" else NOT_OPENED
    if not trusted_browser_url(reply.get("url"), identity["provider"], reply.get("server")):
        return NOT_OPENED
    return None if launch(reply["url"]) else NOT_OPENED


def open_item_sharing_in_browser(address, account, relative, launch=launch_browser, timeout=BROWSER_TIMEOUT):
    """Fallback when no local graphical cirrove-desktop dialog is available."""
    identity = sharing_identity(account)
    if not identity:
        return NOT_SHARED
    body = dict(selection=identity, path=relative)
    if len(request_line("item-sharing", body)) > CONTROL_LINE_LIMIT:
        return REQUEST_TOO_LONG
    try:
        reply = answer(address, "item-sharing", body, timeout)
    except (OSError, ValueError):
        return NOT_SHARED
    if reply.get("refusal"):
        if reply.get("code") == "pending_upload":
            return PENDING_UPLOAD
        if reply.get("code") == "uncertain":
            return UNCERTAIN_SHARE
        return NOT_SHARED
    if not trusted_sharing_url(reply.get("url"), identity["provider"], reply.get("server")):
        return NOT_SHARED
    return None if launch(reply["url"]) else NOT_SHARED


def cached_states(address, identity, paths, *, deadline=None):
    """Keep the verb, escaped selection, paths and newline below the daemon's 8 KiB limit."""
    verb = "paths-cached-selected"

    def fits(batch):
        return len(request_line(verb, {"selection": identity, "paths": batch})) <= STATUS_LINE_LIMIT

    batches = []
    batch = []
    for path in paths:
        if not fits(batch + [path]):
            if not batch or not fits([path]):
                return []
            batches.append(batch)
            batch = []
        batch.append(path)
    batches.append(batch)

    states = []
    for batch in batches:
        reply = exchange(address, verb, {"selection": identity, "paths": batch}, deadline=deadline)
        rows = reply.get("states")
        if (reply.get("refusal") or not isinstance(rows, list)
                or any(not isinstance(row, dict) for row in rows)
                or [row.get("path") for row in rows] != batch):
            return []
        states.extend(rows)
    return states


def valid_path(path):
    return (isinstance(path, str) and path.startswith("/") and len(path) <= 16384
            and "\0" not in path and not any(0xD800 <= ord(c) <= 0xDFFF for c in path)
            and all(p not in (".", "..") for p in path.split("/")))


def locate(accounts, path):
    """Lexical mount boundaries; do not stat/resolve symlinks or hydrate paths."""
    if not isinstance(accounts, list) or not valid_path(path):
        return None
    matches = []
    for account in accounts:
        if not isinstance(account, dict) or not isinstance(account.get("mounted"), bool):
            return None
        if not account["mounted"]:
            continue
        mount = account.get("mount_path")
        # Never route a malformed child mount to a healthy parent instead.
        if not valid_path(mount) or "//" in mount or mount.endswith("/"):
            return None
        if path == mount or path.startswith(mount + "/"):
            matches.append(account)
    if not matches:
        return None
    account = max(matches, key=lambda a: len(a["mount_path"]))
    for field in ("account_id", "label", "mount_path"):
        value = account.get(field)
        if not isinstance(value, str) or not value.strip() or "\0" in value:
            return None
        if sum(a.get(field) == value for a in accounts if a["mounted"]) != 1:
            return None
    return account, path[len(account["mount_path"]) + 1:]


def mount_identity(account):
    """Require the same mount for cached status and pin changes."""
    identity = dict(label=account.get("label"), account=account.get("account_id"),
                    provider=account.get("provider"), drive=account.get("drive_id"),
                    root=account.get("root_id"), mount=account.get("mount_path"))
    if not isinstance(account.get("recovery_only"), bool) or not all(
            isinstance(value, str) and value.strip() and "\0" not in value for value in identity.values()):
        return None
    return identity


def pin_identity(account):
    return mount_identity(account) if account.get("recovery_only") is False else None


def browser_identity(account):
    return pin_identity(account) if supports_browser(account.get("provider")) else None


def sharing_identity(account):
    return pin_identity(account) if supports_sharing(account.get("provider")) else None


def pin_request(account, relative, state):
    identity = pin_identity(account)
    if not identity or not all(relative.split("/")):
        return None
    return dict(identity, path=relative, recursive=state["kind"] == "folder")


def describe(state):
    if state.get("cached_only"):
        return "Current version cached temporarily"
    inherited = state.get("pinned") == "inherited"
    if not state.get("pinned"):
        return "On demand"
    text = "Kept offline through a folder" if inherited else "Kept offline"
    if state.get("kind") != "folder" and state.get("resident", 0) < state.get("size", 0):
        text += " · fetching {}%".format(100 * state.get("resident", 0) // max(state.get("size", 0), 1))
    return text


def badge(state):
    if state.get("refusal") or state.get("cached_only") or state.get("pinned") not in ("direct", "inherited"):
        return None
    return "kept" if state.get("kind") == "folder" or state.get("resident", 0) >= state.get("size", 0) else "fetching"


def browser_target(accounts, paths, enabled, identity=browser_identity):
    if not enabled or len(paths) != 1:
        return None
    located = locate(accounts, paths[0])
    if not located:
        return None
    account, relative = located
    if not identity(account) or (relative and not all(relative.split("/"))):
        return None
    return account, relative


def menu(entries, total, browser=False, sharing=False):
    if len(entries) != total or not entries or len({e[1]["account_id"] for e in entries}) != 1:
        fallback = []
        if browser:
            fallback.append({"id": "open_in_browser", "label": "Open in browser", "icon": "mark"})
        if sharing:
            fallback.append({"id": "manage_sharing", "label": "Manage Sharing…", "icon": "mark"})
        return fallback
    actions = []
    eligible = all(pin_request(a, relative, state) for _, a, relative, state in entries)
    if eligible and all(e[3].get("pinned") == "direct" for e in entries):
        actions.append({"id": "unpin", "label": "Stop keeping offline", "icon": "mark"})
    elif eligible and all(e[3].get("can_pin") is True for e in entries):
        folders = all(e[3]["kind"] == "folder" for e in entries)
        label = ("Keep folder offline" if total == 1 else "Keep folders offline") if folders else "Keep offline"
        actions.append({"id": "pin", "label": label, "icon": "mark"})
    if browser:
        actions.append({"id": "open_in_browser", "label": "Open in browser", "icon": "mark"})
    if sharing:
        actions.append({"id": "manage_sharing", "label": "Manage Sharing…", "icon": "mark"})
    actions.append({"id": "availability", "label": "Show availability", "icon": "mark"})
    return actions


class Provider:
    def __init__(self, address, emit=None, *, deadline=None):
        self.deadline = deadline
        self.address = address
        self.emit = emit or (lambda _: None)
        self.launch = launch_browser
        self.launch_dialog = launch_share_dialog
        self.lock = threading.Lock()
        self.generation = 0
        self.cached = None
        self.cached_at = 0
        # Whether the daemon behind `cached` can look up an item's page or sharing options.
        self.browser = False
        self.sharing = False
        self.stop = threading.Event()

    def invalidate(self):
        with self.lock:
            self.generation += 1
            self.cached = None
        self.emit({"version": 1, "event": "invalidate"})

    def mounts(self, fresh=False):
        with self.lock:
            generation = self.generation
            if not fresh and self.cached is not None and time.monotonic() - self.cached_at < 2:
                return self.cached, generation
        caps = exchange(self.address, "capabilities", deadline=self.deadline).get("capabilities", {})
        # Never fall back to `paths`: it may fetch/export uncached content.
        if caps.get("paths-cached-selected") != 1:
            return [], generation
        status = exchange(self.address, "status", deadline=self.deadline)
        if status.get("protocol_version") != 1:
            return [], generation
        accounts = status.get("accounts", [])
        with self.lock:
            if generation != self.generation:
                return [], self.generation
            self.cached = accounts
            self.browser = caps.get("item-web-url") == 1
            self.sharing = caps.get("item-sharing") == 1
            self.cached_at = time.monotonic()
        return accounts, generation

    def states_with_accounts(self, paths, fresh=False):
        accounts, generation = self.mounts(fresh)
        groups = {}
        for path in paths:
            found = locate(accounts, path)
            if found:
                a, relative = found
                groups.setdefault(a["account_id"], []).append((path, a, relative))
        # Bound the number of accounts queried for a selection.
        if len(groups) > 2:
            with self.lock:
                return (accounts if generation == self.generation else []), []
        entries = {}
        for group in groups.values():
            identity = mount_identity(group[0][1])
            if not identity:
                continue
            try:
                states = cached_states(self.address, identity, [e[2] for e in group], deadline=self.deadline)
            except (OSError, ValueError):
                # A refusal, timeout or malformed reply invalidates badges for this account.
                continue
            for (path, account, relative), state in zip(group, states):
                if state and not state.get("refusal") and state.get("kind") in ("file", "folder") and state.get("item"):
                    entries[path] = (path, account, relative, state)
        with self.lock:
            if generation != self.generation:
                return [], []
            return accounts, [entries[p] for p in paths if p in entries]

    def states(self, paths, fresh=False):
        _, entries = self.states_with_accounts(paths, fresh=fresh)
        return entries

    def handle(self, request):
        reply = {"version": 1, "id": request.get("id"), "decorations": [], "actions": []}
        paths = request.get("paths")
        method = request.get("method")
        if (request.get("version") != 1 or not isinstance(request.get("id"), int)
                or not isinstance(paths, list) or not 0 < len(paths) <= LIMIT
                or len(set(paths)) != len(paths) or not all(valid_path(p) for p in paths)
                or request.get("background") not in (True, False)
                or (request.get("background") and len(paths) != 1)):
            return reply
        try:
            if method == "activate" and request.get("action") == "open_in_browser":
                accounts, generation = self.mounts(fresh=True)
                with self.lock:
                    enabled = self.browser if generation == self.generation else False
                target = browser_target(accounts if enabled else [], paths, enabled)
                if not target:
                    reply["message"] = "This selection is no longer eligible. Reopen the menu after Cirrove refreshes."
                else:
                    failure = open_in_browser(self.address, *target, self.launch, timeout=4)
                    reply["message"] = failure or "Opened in the browser."
                return reply
            if method == "activate" and request.get("action") == "manage_sharing":
                accounts, generation = self.mounts(fresh=True)
                with self.lock:
                    enabled = self.sharing if generation == self.generation else False
                target = browser_target(accounts if enabled else [], paths, enabled, sharing_identity)
                if not target:
                    reply["message"] = "This selection is no longer eligible. Reopen the menu after Cirrove refreshes."
                elif self.launch_dialog(self.address, paths[0]):
                    reply["message"] = "Opened sharing options in Cirrove."
                else:
                    failure = open_item_sharing_in_browser(self.address, *target, self.launch, timeout=4)
                    reply["message"] = failure or "Opened sharing in the browser."
                return reply
            accounts, entries = self.states_with_accounts(paths, fresh=method in ("menu", "activate"))
            target = browser_target(accounts, paths, self.browser)
            share_target = browser_target(accounts, paths, self.sharing, sharing_identity)
            actions = menu(entries, len(paths), bool(target), bool(share_target))
            if method == "query":
                reply["decorations"] = [{"path": p, "badge": badge(s), "description": describe(s)} for p, _, _, s in entries]
            elif method == "menu":
                reply["actions"] = actions
            elif method == "activate":
                action = request.get("action")
                if action not in {a["id"] for a in actions}:
                    reply["message"] = "This selection is no longer eligible. Reopen the menu after Cirrove refreshes."
                elif action == "availability":
                    reply["message"] = "\n".join("{}: {}".format(os.path.basename(p) or p, describe(s)) for p, _, _, s in entries)[:16000]
                else:
                    # At most 200 explicit operations. No retry of an uncertain pin.
                    # A batch is not a transaction; report partial acceptance.
                    accepted = 0
                    deadline = time.monotonic() + 4
                    for _, a, relative, state in entries:
                        if time.monotonic() >= deadline:
                            break
                        response = exchange(self.address, action + "-selected", pin_request(a, relative, state))
                        if response.get("accepted") is not True:
                            break
                        accepted += 1
                    reply["message"] = "Cirrove accepted {} of {} requests. {}".format(accepted, len(entries), "Downloads continue in Cirrove." if action == "pin" else "Inherited folder pins still apply.")
                    self.invalidate()
        except (OSError, ValueError, TypeError, KeyError):
            with self.lock:
                self.cached = None
            if method == "activate":
                reply["message"] = "Cirrove could not confirm the request. Some items may already have been accepted; check availability before retrying."
        return reply

    def watch(self):
        delay = 1
        while not self.stop.is_set():
            try:
                with socket.socket(socket.AF_UNIX) as stream:
                    stream.settimeout(1)
                    stream.connect(self.address)
                    stream.sendall(b"subscribe\n")
                    data = bytearray()
                    levels = {}
                    ready = False
                    while not self.stop.is_set():
                        try:
                            part = stream.recv(65536)
                        except socket.timeout:
                            continue
                        if not part:
                            break
                        data.extend(part)
                        if len(data) > FRAME:
                            break
                        while b"\n" in data:
                            line, _, rest = data.partition(b"\n")
                            data = bytearray(rest)
                            event = json.loads(line)
                            kind = event.get("event")
                            if kind == "ready":
                                ready = True
                                delay = 1
                                self.invalidate()
                            elif kind == "account":
                                key = event.get("account_id")
                                level = (event.get("mounted"), event.get("kept_generation"), event.get("state"))
                                if ready and levels.get(key) != level:
                                    self.invalidate()
                                if len(levels) > 256:
                                    levels.clear()
                                levels[key] = level
                            elif ready and kind in ("mount", "account_removed", "lagged"):
                                self.invalidate()
            except (OSError, ValueError, TypeError):
                pass
            self.invalidate()
            self.stop.wait(delay)
            delay = min(delay * 2, 60)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--socket", default=os.path.join(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}", "cirrove/control.sock"))
    args = parser.parse_args()
    output_lock = threading.Lock()

    def emit(value):
        with output_lock:
            sys.stdout.write(json.dumps(value, ensure_ascii=True) + "\n")
            sys.stdout.flush()

    provider = Provider(args.socket, emit)
    threading.Thread(target=provider.watch, daemon=True).start()
    try:
        while True:
            line = sys.stdin.buffer.readline(FRAME + 1)
            if not line:
                break
            if len(line) > FRAME or not line.endswith(b"\n"):
                break
            try:
                request = json.loads(line)
                if isinstance(request, dict):
                    emit(provider.handle(request))
            except (ValueError, TypeError, KeyError):
                break
    finally:
        provider.stop.set()


if __name__ == "__main__":
    main()
