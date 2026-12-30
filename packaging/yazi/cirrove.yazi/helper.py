#!/usr/bin/python3
"""One bounded Yazi job. Only compact availability or a user-facing message goes to stdout."""

import argparse
from itertools import islice
import json
import os
import re
import socket
import subprocess
import time
from urllib.parse import urlsplit

LIMIT = 200
LINE = 8192
FRAME = 1024 * 1024
SHARING_PROVIDERS = ("onedrive", "googledrive", "nextcloud", "dropbox")
OUTSIDE = "Choose items in one mounted Cirrove drive."
CONTROL_ERRORS = (OSError, ValueError, TypeError, KeyError, RecursionError)


class Refused(Exception):
    """Only fixed client messages may cross into Yazi."""


# Standalone user install. Keep this policy identical to packaging/strata/cirrove-provider.py.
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


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def request_line(verb, body=None):
    line = verb.encode() + (b" " + encode(body) if body is not None else b"") + b"\n"
    if len(line) > LINE:
        raise Refused("The selected path is too long for Cirrove.")
    return line


class Control:
    def __init__(self, address, budget):
        self.address = address
        self.deadline = time.monotonic() + budget

    def request(self, verb, body=None, timeout=1):
        line = request_line(verb, body)
        end = min(self.deadline, time.monotonic() + timeout)
        with socket.socket(socket.AF_UNIX) as stream:
            def bound():
                remaining = end - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError
                stream.settimeout(remaining)

            bound()
            stream.connect(self.address)
            bound()
            stream.sendall(line)
            data = bytearray()
            while True:
                bound()
                part = stream.recv(65536)
                if not part:
                    break
                data.extend(part)
                if len(data) > FRAME:
                    raise ValueError
        reply = json.loads(data)
        if not isinstance(reply, dict):
            raise ValueError
        if reply.get("refusal"):
            if reply.get("code") == "pending_upload":
                raise Refused("Wait for this item to finish uploading.")
            raise Refused("Cirrove refused the request. Check the drive status.")
        return reply


def valid_path(path):
    return (isinstance(path, str) and path.startswith("/") and len(path) <= 16384
            and "\0" not in path and not re.search(r"[\ud800-\udfff]", path)
            and all(part not in ("", ".", "..") for part in path[1:].split("/")))


def mounts(status):
    if (type(status.get("protocol_version")) is not int or status["protocol_version"] != 1
            or not isinstance(status.get("accounts"), list)):
        raise ValueError
    result = []
    for account in status["accounts"]:
        if not isinstance(account, dict) or type(account.get("mounted")) is not bool:
            raise ValueError
        if not account["mounted"]:
            continue
        identity = dict(account=account["account_id"], provider=account["provider"],
                        label=account["label"], drive=account["drive_id"],
                        root=account["root_id"], mount=account["mount_path"])
        if (not valid_path(identity["mount"]) or type(account.get("recovery_only")) is not bool
                or not all(isinstance(v, str) and v.strip() and "\0" not in v for v in identity.values())):
            raise ValueError
        result.append((identity, account))
    for field in ("account", "label", "mount"):
        if len({ident[field] for ident, _ in result}) != len(result):
            raise ValueError
    return sorted(result, key=lambda pair: len(pair[0]["mount"]), reverse=True)


def locate(accounts, path):
    # Lexical, longest mount first. Never stat a projected document to identify it.
    if valid_path(path):
        for identity, account in accounts:
            mount = identity["mount"]
            if path == mount or path.startswith(mount + "/"):
                return identity, account
    return None


def cached_states(control, identity, paths):
    # The unqualified paths verb can fetch uncached exports. Bind every batch to this mount.
    verb = "paths-cached-selected"
    overhead = len(request_line(verb, dict(selection=identity, paths=[])))
    used, batch = overhead, []
    for path in paths:
        size = len(encode(path))
        if batch and (len(batch) == LIMIT or used + 1 + size > LINE):
            yield from read_batch(control, verb, identity, batch)
            used, batch = overhead, []
        used += size + bool(batch)
        batch.append(path)
    if batch:
        yield from read_batch(control, verb, identity, batch)


def read_batch(control, verb, identity, paths):
    rows = control.request(verb, dict(selection=identity, paths=paths)).get("states")
    if (not isinstance(rows, list) or any(not isinstance(row, dict) for row in rows)
            or [row.get("path") for row in rows] != paths):
        raise ValueError
    yield from rows


def known(row):
    return not row.get("refusal") and row.get("item") and row.get("kind") in ("file", "folder")


def badge(account, row):
    if (account.get("failed_uploads") or account.get("stuck_changes") or account.get("save_refusal")
            or account.get("state") in ("error", "conflict", "sign_in_required", "linked_updates_unavailable")):
        return "Attention"
    if row.get("pinned") in ("direct", "inherited") and not row.get("cached_only"):
        if row["kind"] == "file" and row["resident"] < row["size"]:
            return "Fetching"
        return "Kept"
    if account.get("unconfirmed_changes") or account.get("state") in ("starting", "updating_or_offline", "syncing"):
        return "Syncing"
    return "On demand"


def poll(control, accounts, directory, visible):
    found = locate(accounts, directory)
    if not found:
        return {"entries": {}}
    identity, account = found
    mount = identity["mount"]
    # Yazi passes the current window. Standalone poll-dir reads only a bounded set of names.
    if visible is None:
        with os.scandir(directory) as entries:
            visible = [e.path for e in islice(entries, 1000)]
    paths = [p[len(mount) + 1:] for p in visible[:1000]
             if os.path.dirname(p) == directory and locate(accounts, p) == found]
    rows = cached_states(control, identity, paths)
    return dict(mount=mount, entries={os.path.basename(r["path"]): badge(account, r)
                                     for r in rows if known(r)})


def change_pins(control, identity, paths, action):
    if not all(paths) or len(set(paths)) != len(paths):
        raise Refused("Choose distinct files or folders below the mount root.")
    verb = action + "-selected"
    requests = []
    for row in cached_states(control, identity, paths):
        if not known(row) or (action == "pin" and row.get("can_pin") is not True):
            raise Refused("Cirrove cannot keep every selected item offline.")
        if action == "unpin" and row.get("pinned") != "direct":
            raise Refused("Only direct pins can be removed. Check for a parent folder pin.")
        body = dict(identity, path=row["path"], recursive=row["kind"] == "folder")
        request_line(verb, body)
        requests.append(body)
    # Preflight the whole selection before dispatch. Multiple changes are not atomic.
    for count, body in enumerate(requests):
        try:
            if control.request(verb, body).get("accepted") is not True:
                raise ValueError
        except (Refused, *CONTROL_ERRORS):
            raise Refused(f"Confirmed {count} of {len(paths)} requests. Check availability before retrying.")
    return {"notice": "Offline download requested." if action == "pin" else "Direct offline pins removed."}


def launch(*commands):
    for argv in commands:
        try:
            child = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                     stderr=subprocess.DEVNULL, start_new_session=True)
            if child.wait(timeout=1) == 0:
                return True
        except subprocess.TimeoutExpired:
            return True  # A dialog can remain open.
        except OSError:
            continue
    return False


def web_action(control, identity, path, relative, action, print_only):
    sharing = action != "open-in-browser"
    provider = identity["provider"]
    if sharing and not supports_sharing(provider):
        raise Refused("Sharing is unavailable for this drive.")
    if not supports_browser(provider):
        raise Refused("This drive has no browser action.")
    verb = "item-sharing" if sharing else "item-web-url"
    body = dict(selection=identity, path=relative)
    request_line(verb, body)
    caps = control.request("capabilities").get("capabilities")
    if not isinstance(caps, dict) or caps.get(verb) != 1:
        raise Refused("This Cirrove service does not support the requested action.")
    gui = not print_only and (os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY"))
    if action == "share" and gui:
        if launch(["cirrove", "share", "--dialog", path, "--socket", control.address]):
            return {"notice": "Opened sharing options."}
        raise Refused("Could not start the sharing dialog. Try share-status.")
    reply = control.request(verb, body, timeout=11)
    url = reply.get("url")
    if not trusted_browser_url(url, provider, reply.get("server")):
        raise Refused("Cirrove could not verify the browser address.")
    if sharing:
        native = reply.get("native")
        summary = "Browser sharing only"
        if isinstance(native, dict):
            audiences = [a for a in ("organization", "anyone") if a in native.get("audiences", [])]
            levels = [a for a in ("view", "edit") if a in native.get("access_levels", [])]
            if audiences and levels:
                summary = "Native links for " + ", ".join(audiences) + " (" + ", ".join(levels) + ")"
        return {"notice": summary + "\n" + url}
    if not gui:
        return {"notice": url}
    if launch(["gio", "open", url], ["xdg-open", url]):
        return {"notice": "Opened in the browser."}
    raise Refused("Could not start a browser. Try --print-only.")


def run(args):
    action, paths = args.action, args.paths
    pins = action in ("pin", "unpin")
    if pins and len(paths) > LIMIT:
        raise Refused("Select at most 200 items.")
    if not pins and action != "poll-dir" and len(paths) != 1:
        raise Refused("Select one item.")
    control = Control(args.socket, 2 if action == "poll-dir" else 5 if pins else 13)
    accounts = mounts(control.request("status"))
    if action == "poll-dir":
        return poll(control, accounts, paths[0], paths[1:] if args.window or len(paths) > 1 else None)
    found = locate(accounts, paths[0])
    if not found or found[1]["recovery_only"] or any(locate(accounts, p) != found for p in paths):
        raise Refused(OUTSIDE)
    identity = found[0]
    relative = [p[len(identity["mount"]) + 1:] for p in paths]
    if pins:
        return change_pins(control, identity, relative, action)
    return web_action(control, identity, paths[0], relative[0], action, args.print_only)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    runtime = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    parser.add_argument("--socket", default=os.path.join(runtime, "cirrove/control.sock"))
    parser.add_argument("--window", action="store_true", help="use only the supplied visible entries")
    parser.add_argument("--print-only", action="store_true")
    parser.add_argument("action", choices=("poll-dir", "pin", "unpin", "open-in-browser", "share", "share-status"))
    parser.add_argument("paths", nargs="+")
    args = parser.parse_intermixed_args()
    try:
        result = run(args)
    except Refused as exc:
        result = {"error": str(exc)}
    except CONTROL_ERRORS:
        result = {"error": "Cirrove is unavailable. Check the drive status."}
    print(json.dumps(result, separators=(",", ":")))


if __name__ == "__main__":
    main()
