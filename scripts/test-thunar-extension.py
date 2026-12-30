#!/usr/bin/env python3
"""Thunar callbacks against a private synthetic Cirrove socket, without a display."""

import ast
import importlib.util
import json
import os
from pathlib import Path
import select
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch
import uuid

try:
    from gi.repository import GLib
except ImportError:
    GLib = None

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "packaging/thunar/cirrove.py"
sys.dont_write_bytecode = True


class Widget:
    def __init__(self, **kwargs):
        self.__dict__.update(kwargs)
        self.signals = {}
        self.children = []

    def connect(self, signal, callback, *args):
        self.signals[signal] = callback, args

    def emit(self, signal):
        callback, args = self.signals[signal]
        callback(self, *args)

    def set_label(self, label):
        self.label = label

    def set_text(self, text):
        self.label = text

    def set_sensitive(self, value):
        self.sensitive = value

    def attach(self, child, x, y, width, height):
        self.children.append(child)

    def add(self, child):
        self.children.append(child)

    def show_all(self):
        self.visible = True


class Loop:
    """Drive pending GLib fd watches explicitly, never from a GTK callback."""
    PRIORITY_DEFAULT = 0
    IO_IN, IO_HUP, IO_ERR = 1, 16, 8

    def __init__(self):
        self.sources = {}
        self.serial = 0
        self.idles = []

    def idle_add(self, callback, *args):
        self.idles.append((callback, args))

    def run_idles(self):
        while self.idles:
            callback, args = self.idles.pop(0)
            callback(*args)

    def io_add_watch(self, fd, priority, flags, callback):
        self.serial += 1
        self.sources[self.serial] = (fd, callback)
        return self.serial

    def timeout_add(self, ms, callback):
        return self.io_add_watch(None, 0, 0, callback)

    def source_remove(self, source):
        del self.sources[source]

    def drain(self):
        self.run_idles()
        while self.sources:
            serial, (fd, callback) = next((key, pair) for key, pair in self.sources.items()
                                          if pair[0] is not None)
            assert select.select([fd], [], [], 2)[0], "no response from fixture"
            if not callback(fd, self.IO_IN):
                self.source_remove(serial)
            self.run_idles()


versions = []
gi = ModuleType("gi")
gi.require_version = lambda name, version: versions.append((name, version))
repo = gi.repository = ModuleType("gi.repository")
repo.GObject = SimpleNamespace(GObject=type("GObject", (), {}))
repo.GLib = Loop()
repo.Gtk = SimpleNamespace(Grid=Widget, Label=Widget, Button=Widget)
repo.Thunarx = SimpleNamespace(MenuProvider=type("MenuProvider", (), {}),
                               PropertyPageProvider=type("PropertyPageProvider", (), {}),
                               PropertyPage=type("Page", (Widget,), {}),
                               MenuItem=type("MenuItem", (Widget,), {}))
spec = importlib.util.spec_from_file_location("cirrove_thunar", SOURCE)
ext = importlib.util.module_from_spec(spec)
with patch.dict(sys.modules, {"gi": gi, "gi.repository": repo}), \
        patch.dict(os.environ, {"CIRROVE_SOCKET": "/unused/synthetic.sock"}):
    spec.loader.exec_module(ext)
ext._ = lambda msg: msg


def account(provider="onedrive", label="Work", mount="/drives/work"):
    return dict(account_id="uuid-" + label, label=label, provider=provider, drive_id="drive",
                root_id="root", mounted=True, recovery_only=False, mount_path=mount)


def file(uri):
    return SimpleNamespace(get_uri=lambda: uri)


def local(path):
    return file("file:///drives/work/" + path)


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline(8194)
        verb, _, raw = line.decode().rstrip("\n").partition(" ")
        body = json.loads(raw) if raw else None
        self.server.calls.append((verb, body, len(line)))
        reply = self.server.reply(verb, body)
        self.wfile.write(reply if isinstance(reply, bytes) else json.dumps(reply).encode())


class Extension(unittest.TestCase):
    def patched(self, target, name, *args, **kwargs):
        replacement = patch.object(target, name, *args, **kwargs)
        self.addCleanup(replacement.stop)
        return replacement.start()

    def setUp(self):
        address = os.path.join(tempfile.gettempdir(), f"thunar-{uuid.uuid4().hex}.sock")
        self.server = socketserver.UnixStreamServer(address, Handler)
        self.addCleanup(os.unlink, address)
        self.addCleanup(self.server.server_close)
        self.server.calls = []
        self.server.reply = self.reply
        thread = threading.Thread(target=self.server.serve_forever, args=(0.005,), daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.shutdown)
        self.accounts = [account()]
        self.states = {}
        self.caps = {"paths-cached-selected": 1, "item-sharing": 1, "item-web-url": 1}
        self.web = {}
        self.patched(ext, "SOCKET", address)
        self.patched(repo, "GLib", Loop())
        self.patched(ext, "GLib", repo.GLib)
        self.provider = ext.CirroveThunar()
        self.launch = self.patched(subprocess, "Popen")
        self.alert = self.patched(ext, "alert")

    def reply(self, verb, body):
        if verb == "status":
            return {"protocol_version": 1, "accounts": self.accounts}
        if verb == "capabilities":
            return {"capabilities": self.caps}
        if verb == "paths-cached-selected":
            return {"states": [dict(dict(path=p, item="id-" + p, kind="file", can_pin=True,
                                         size=10, resident=0), **self.states.get(p, {}))
                               for p in body["paths"]]}
        if verb == "item-web-url":
            return self.web
        return {"accepted": verb in ("pin-selected", "unpin-selected")}

    def calls(self, verb):
        return [body for v, body, _ in self.server.calls if v == verb]

    def menu(self, *paths, background=False):
        files = [local(p) for p in paths]

        def query():
            if background:
                return self.provider.get_folder_menu_items(None, files[0])
            return self.provider.get_file_menu_items(None, files)

        query()
        repo.GLib.drain()
        items = query()
        repo.GLib.drain()
        self.assertTrue(all(isinstance(i, repo.Thunarx.MenuItem) for i in items))
        return {item.label: item for item in items}

    def activate(self, label, *paths, **kwargs):
        items = self.menu(*paths, **kwargs)
        self.assertIn(label, items)
        items[label].emit("activate")
        repo.GLib.drain()

    def test_gtk3_only_and_catalogue(self):
        self.assertCountEqual(versions, [("Gtk", "3.0"), ("Thunarx", "3.0")])
        tree = ast.parse(SOURCE.read_text())
        labels = {ast.literal_eval(node.args[0]) for node in ast.walk(tree)
                  if isinstance(node, ast.Call) and getattr(node.func, "id", None) == "_"}
        self.assertIn("Keep offline", labels)
        for catalog in ("cirrove.pot", "de.po"):
            messages = {ast.literal_eval(line[6:]) for line in (ROOT / "po" / catalog).read_text().splitlines()
                        if line.startswith("msgid ")}
            self.assertFalse(labels - messages)

    @unittest.skipUnless(GLib, "requires GLib for the main-loop latency check")
    def test_slow_paths_do_not_block_menus_or_idle(self):
        self.patched(ext, "GLib", GLib)

        def spin_until(predicate, seconds):
            loop = GLib.MainLoop()
            end = time.monotonic() + seconds

            def check():
                if predicate() or time.monotonic() >= end:
                    loop.quit()
                    return False
                return True

            GLib.timeout_add(2, check)
            loop.run()
            self.assertTrue(predicate())

        self.states["a"] = dict(pinned="direct")

        def delayed(verb, body):
            if verb == ext.PATHS:
                time.sleep(1.5)
            return self.reply(verb, body)

        self.server.reply = delayed
        provider = ext.CirroveThunar()
        provider.get_folder_menu_items(None, file("file:///outside"))
        spin_until(lambda: provider.status, 1)
        fired = []
        GLib.idle_add(lambda: fired.append(time.monotonic()))
        start = time.monotonic()
        provider.get_file_menu_items(None, [local("a")])
        elapsed = time.monotonic() - start
        self.assertLess(elapsed, 0.05)
        provider.get_folder_menu_items(None, local("a"))
        spin_until(lambda: fired, 0.05)
        self.assertLess(fired[0] - start, 0.05)
        spin_until(lambda: provider.cache, 2.5)
        items = provider.get_file_menu_items(None, [local("a")])
        self.assertEqual({i.label for i in items}, {"Stop keeping offline", "Manage Sharing…", "Open in Browser"})
        self.assertEqual(len(self.calls(ext.PATHS)), 1)

    def test_slow_status_never_blocks_cold_callbacks(self):
        def delayed(verb, body):
            if verb == "status":
                time.sleep(1.5)
            return self.reply(verb, body)

        self.server.reply = delayed
        provider = self.provider
        start = time.monotonic()
        self.assertEqual(provider.get_file_menu_items(None, [local("a")]), [])
        self.assertEqual(provider.get_folder_menu_items(None, local("a")), [])
        self.assertEqual(provider.get_property_pages([local("a")]), [])
        elapsed = time.monotonic() - start
        repo.GLib.drain()
        self.assertLess(elapsed, 0.02)
        self.assertEqual(len(self.calls("status")), 1)
        self.assertIn("Keep offline", [i.label for i in provider.get_file_menu_items(None, [local("a")])])

    def test_subscription_reads_multiple_records_and_closes_at_eof(self):
        events, ended = [], []
        rows = [dict(event="ready"), dict(event="lagged"), dict(event="ready")]
        self.server.reply = lambda v, b: (b"".join(json.dumps(r).encode() + b"\n" for r in rows)
                                          if v == "subscribe" else self.reply(v, b))
        ext.request_async(b"subscribe\n", ended.append, event=events.append)
        repo.GLib.drain()
        self.assertEqual(events, rows)
        self.assertEqual(ended, [None])

    def test_generation_change_rewarms_and_rejects_late_paths(self):
        self.caps["events"] = 1
        subscribe, held = [], []
        request = ext.request_async

        def intercept(payload, done, **options):
            if payload == b"subscribe\n":
                subscribe.append(options["event"])
            elif payload.startswith(ext.PATHS.encode()) and not held:
                held.append(done)
            else:
                request(payload, done, **options)

        self.patched(ext, "request_async", intercept)
        repo.GLib.drain()
        event, = subscribe
        account_event = dict(event="account", account_id="uuid-Work", kept_generation=0)
        event(account_event)
        event(dict(event="ready"))
        self.provider.get_file_menu_items(None, [local("a")])
        repo.GLib.drain()
        stale = self.reply(ext.PATHS, dict(paths=["a"]))
        self.states["a"] = dict(pinned="direct")
        event(dict(account_event, kept_generation=1))
        repo.GLib.drain()
        held[0](stale)
        self.assertIn("Stop keeping offline", [i.label for i in self.provider.get_folder_menu_items(None, local("a"))])
        self.accounts.clear()
        event(dict(event="lagged"))
        event(dict(event="ready"))
        repo.GLib.drain()
        self.assertFalse(self.menu("a"))

    def test_repeated_mount_events_reject_superseded_status(self):
        repo.GLib.drain()
        waiting = []
        request = ext.request_async

        def intercept(payload, done, **options):
            if payload == b"status\n":
                waiting.append(done)
            else:
                request(payload, done, **options)

        self.patched(ext, "request_async", intercept)
        self.provider = ext.CirroveThunar()
        self.provider._event(dict(event="ready"))
        repo.GLib.run_idles()
        self.provider._event(dict(event="mount"))
        repo.GLib.run_idles()
        first, second = waiting
        first(self.reply("status", None))
        second(dict(protocol_version=1, accounts=[]))
        repo.GLib.drain()
        self.assertEqual(self.menu("a"), {})

    def test_absent_and_refusing_service(self):
        with patch.object(ext, "SOCKET", ext.SOCKET + ".absent"):
            self.assertEqual(self.menu("a"), {})
            self.assertEqual(self.provider.get_property_pages([local("a")]), [])
        for reply in ({"refusal": "unavailable"}, b"not-json", [], {"accounts": [None]}):
            self.server.reply = lambda *_: reply
            self.provider = ext.CirroveThunar()
            self.assertEqual(self.menu("a"), {})
            self.assertEqual(self.menu("a", background=True), {})
            self.assertEqual(self.provider.get_property_pages([local("a")]), [])

    def test_boundaries_and_negative_cache(self):
        for uri in ("trash:///drives/work/a", "sftp://host/drives/work/a", "file://host/drives/work/a",
                    "file:///drives/work/%2e%2e/b", "file:///drives/work/a%00", "file:///drives/work/%FF"):
            self.assertEqual(self.provider.get_file_menu_items(None, [file(uri)]), [])
        self.assertFalse(self.server.calls)
        repo.GLib.drain()
        for uri in ("file:///drives/worker/a", "file:///tmp/x"):
            self.assertEqual(self.provider.get_folder_menu_items(None, file(uri)), [])
            self.assertEqual(self.provider.get_file_menu_items(None, [local("a"), file(uri)]), [])
            self.assertEqual(self.provider.get_property_pages([file(uri)]), [])
        self.assertEqual(self.server.calls, [("status", None, 7), ("capabilities", None, 13)])

    def test_nested_and_cross_mount(self):
        self.accounts.append(account("dropbox", "Home", "/drives/work/nested"))
        self.assertFalse(self.menu("a", "nested/b"))
        self.assertFalse(self.calls(ext.PATHS))
        self.activate("Keep offline", "nested/b")
        body, = self.calls("pin-selected")
        self.assertEqual(body["account"], "uuid-Home")
        self.assertEqual(body["path"], "b")

    def test_incompatible_status(self):
        for version in (0, True, 2):
            self.server.reply = lambda v, b: (dict(protocol_version=version, accounts=self.accounts)
                                               if v == "status" else self.reply(v, b))
            self.provider = ext.CirroveThunar()
            self.assertFalse(self.menu("a"))

    def test_inactive_ambiguous_and_recovery(self):
        for rows in ([dict(account(), mounted=False)], [account(), account()],
                     [dict(account(), recovery_only=True)], [dict(account(), drive_id="")]):
            self.accounts = rows
            self.provider = ext.CirroveThunar()
            self.assertEqual(self.menu("a"), {})

    def test_refresh_mount_after_ttl_and_action(self):
        with patch.object(ext.time, "monotonic", return_value=10) as clock:
            self.assertIn("Keep offline", self.menu("a"))
            self.menu("a")
            self.assertEqual(len(self.calls("status")), 1)
            clock.return_value += 2.1
            self.activate("Keep offline", "a")
            self.assertEqual(len(self.calls("status")), 2)
            self.accounts.clear()
            self.assertFalse(self.menu("a"))
            self.assertEqual(len(self.calls("status")), 3)

    def test_expired_mount_without_events_hides_stale_actions(self):
        self.assertIn("Keep offline", self.menu("a"))
        self.accounts.clear()
        with patch.object(ext.time, "monotonic", return_value=self.provider.expires + 1):
            items = self.provider.get_file_menu_items(None, [local("a")])
            repo.GLib.drain()
            self.assertEqual(items, [])
            self.assertEqual(self.menu("a"), {})

    def test_single_file_pin_and_unpin(self):
        self.activate("Keep offline", "caf%C3%A9%20file")
        selected = dict(account="uuid-Work", label="Work", provider="onedrive", drive="drive",
                        root="root", mount="/drives/work", path="café file", recursive=False)
        self.assertEqual(self.calls("pin-selected"), [selected])
        self.states["café file"] = dict(pinned="direct")
        self.activate("Stop keeping offline", "caf%C3%A9%20file")
        self.assertEqual(self.calls("unpin-selected"), [selected])

    def test_folder_background_actions_and_drive_root(self):
        self.states["docs"] = dict(kind="folder")
        self.activate("Keep folder offline", "docs", background=True)
        self.assertTrue(self.calls("pin-selected")[0]["recursive"])
        self.states["docs"]["pinned"] = "direct"
        self.activate("Stop keeping offline", "docs", background=True)
        self.assertTrue(self.calls("unpin-selected")[0]["recursive"])
        self.assertEqual(set(self.menu("", background=True)), {"Open in Browser", "Manage Sharing…"})

    def test_multi_selection(self):
        self.states.update(a=dict(pinned="direct"), b=dict(kind="folder"))
        self.assertEqual(set(self.menu("a", "b")), {"Keep offline"})
        self.activate("Keep offline", "a", "b")
        self.assertEqual([(b["path"], b["recursive"]) for b in self.calls("pin-selected")],
                         [("a", False), ("b", True)])
        self.states["b"]["pinned"] = "direct"
        self.activate("Stop keeping offline", "a", "b")
        self.assertEqual([b["path"] for b in self.calls("unpin-selected")], ["a", "b"])

    def test_limit_and_batch_by_encoded_length(self):
        paths = ["ü" * 48 + str(i) for i in range(200)]
        self.assertFalse(self.menu(*paths, "extra"))
        self.assertFalse(self.calls(ext.PATHS))
        self.assertIn("Keep offline", self.menu(*paths))
        self.assertEqual([p for b in self.calls("paths-cached-selected") for p in b["paths"]], paths)
        self.assertTrue(all(n <= 8192 for _, _, n in self.server.calls))

    def test_utf8_request_limit_includes_newline(self):
        for length in (8191, 8192, 8193):
            prefix = 'pin-selected {"path": "'
            suffix = '"}\n'
            path = "☁" * 2000 + "x" * (length - len(prefix + suffix) - 6000)
            payload = (prefix + path + suffix).encode()
            self.assertEqual(len(payload), length)
            if length <= 8192:
                self.assertEqual(ext.request_line("pin-selected", {"path": path}), payload)
            else:
                with self.assertRaises(ValueError):
                    ext.request_line("pin-selected", {"path": path})
        self.assertEqual(self.menu("ü" * 4096), {})
        self.assertFalse(self.calls("paths-cached-selected"))

    def test_path_refusal_or_wrong_order(self):
        for state in (dict(path="wrong"), dict(refusal="unknown"), dict(kind="unknown")):
            self.states["a"] = state
            self.assertEqual(self.menu("a", "b"), {})
        self.states["a"] = dict(can_pin=False)
        self.assertNotIn("Keep offline", self.menu("a"))

    def test_pin_refusal_stops_batch(self):
        self.server.reply = lambda v, b: {"refusal": "denied"} if v == "pin-selected" else self.reply(v, b)
        self.activate("Keep offline", "a", "b")
        self.assertEqual(len(self.calls("pin-selected")), 1)
        self.alert.assert_called_once()

    def test_open_in_browser(self):
        for provider, url, server in (
                ("onedrive", "https://org.sharepoint.com/docs", None),
                ("googledrive", "https://drive.google.com/item", None),
                ("dropbox", "https://www.dropbox.com/item", None),
                ("icloud", "https://www.icloud.com/iclouddrive/", None),
                ("nextcloud", "https://host/path/f/99", "https://host/path/"),
                ("nextcloud", "https://host/path/index.php/f/99", "https://host/path/"),
                ("ext.acme.cloud", "https://acme:444/docs", "https://acme:444")):
            self.accounts = [account(provider)]
            self.web = dict(url=url, server=server)
            self.activate("Open in Browser", "folder", background=True)
            self.assertEqual(self.calls("item-web-url")[-1]["selection"]["provider"], provider)
            self.assertEqual(self.launch.call_args.args[0], ["gio", "open", url])
            self.launch.reset_mock()

    def test_browser_rechecks_origin_before_launch(self):
        for provider, server, urls in (
                ("nextcloud", "https://host/", ("https://host/index.php/f/evil", "https://host/f/99?q",
                                               "https://host/index.php/f/99#frag", "https://evil/f/99")),
                ("ext.acme.cloud", "https://acme", ("https://acme.evil/x", "https://acme:444/x")),
                ("ext.acme.cloud", None, ("https://acme/x",)),
                ("icloud", None, ("https://www.icloud.com/iclouddrive/evil",)),
                ("onedrive", None, ("https://onedrive.live.com.evil/x", "http://onedrive.live.com/x"))):
            self.accounts = [account(provider)]
            for url in urls:
                self.web = dict(url=url, server=server)
                self.activate("Open in Browser", "a")
                self.launch.assert_not_called()

    def test_browser_opener_fallback(self):
        url = "https://drive.google.com/item"
        self.accounts = [account("googledrive")]
        self.web = dict(url=url)
        self.launch.side_effect = [FileNotFoundError(), None]
        self.activate("Open in Browser", "a")
        self.assertEqual(self.launch.call_args.args[0], ["xdg-open", url])

    def test_browser_refusal(self):
        self.web = dict(refusal="denied", url="https://onedrive.live.com/item")
        self.activate("Open in Browser", "a")
        self.launch.assert_not_called()
        self.alert.assert_called_once()

    def test_capabilities_and_unsupported_providers(self):
        for caps in ({}, {"item-sharing": True, "item-web-url": "1"}):
            self.caps = caps
            self.provider = ext.CirroveThunar()
            self.assertEqual(set(self.menu("a")), {"Keep offline"})
        self.caps = {"item-web-url": 1, "item-sharing": 1}
        for provider in ("ext.a", "ext.acme.Bad", "unknown"):
            self.accounts = [account(provider)]
            self.provider = ext.CirroveThunar()
            self.assertEqual(set(self.menu("a")), {"Keep offline"})
        self.accounts = [account("icloud")]
        self.provider = ext.CirroveThunar()
        self.assertNotIn("Manage Sharing…", self.menu("a"))

    def test_manage_sharing(self):
        for provider in ("onedrive", "googledrive", "dropbox", "nextcloud", "ext.acme.cloud"):
            self.accounts = [account(provider)]
            self.activate("Manage Sharing…", "a%20b", background=provider == "nextcloud")
            self.launch.assert_called_once_with(
                ["cirrove", "share", "--dialog", "--socket", ext.SOCKET, "/drives/work/a b"],
                start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL)
            self.launch.reset_mock()

    def test_share_without_runtime_dir(self):
        module = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ), patch.dict(sys.modules, {"gi": gi, "gi.repository": repo}), \
                patch.object(gi, "require_version"):
            os.environ.pop("XDG_RUNTIME_DIR", None)
            os.environ.pop("CIRROVE_SOCKET", None)
            spec.loader.exec_module(module)
            status = self.reply("status", None)
            path = "/drives/work/a"
            identity, _ = module.locate(status, [path])
            module.share(identity, path, status)
            self.assertEqual(self.launch.call_args.args[0], [
                "cirrove", "share", "--dialog", "--socket", f"/run/user/{os.getuid()}/cirrove/control.sock", path])

    def test_share_rejects_replaced_mount(self):
        action = self.menu("a")["Manage Sharing…"]
        self.accounts[0]["account_id"] = "new"
        action.emit("activate")
        repo.GLib.drain()
        self.launch.assert_not_called()

    def test_async_timeout_closes_watch(self):
        repo.GLib.drain()
        page, = self.provider.get_property_pages([local("a")])
        grid, = page.children
        timer, expire = next((key, cb) for key, (fd, cb) in repo.GLib.sources.items() if fd is None)
        fd = next(fd for fd, _ in repo.GLib.sources.values() if fd is not None)
        self.assertTrue(select.select([fd], [], [], 2)[0])
        self.assertFalse(expire())
        repo.GLib.source_remove(timer)
        repo.GLib.run_idles()
        self.assertFalse(repo.GLib.sources)
        self.assertIn("Service unavailable", [w.label for w in grid.children])

    def test_inherited_and_unprotected_file_availability(self):
        self.states["a"] = dict(pinned="inherited", resident=10)
        self.assertNotIn("Stop keeping offline", self.menu("a"))
        page, = self.provider.get_property_pages([local("a")])
        repo.GLib.drain()
        grid, = page.children
        self.assertIn("Kept offline through a folder", [w.label for w in grid.children])
        self.states["a"]["cached_only"] = True
        next(w for w in grid.children if "clicked" in w.signals).emit("clicked")
        repo.GLib.drain()
        self.assertIn("Current version cached temporarily", [w.label for w in grid.children])

    def test_async_properties_and_refresh(self):
        self.accounts = [account("ext.acme.cloud")]
        repo.GLib.drain()
        self.assertEqual(self.provider.get_property_pages([local("a"), local("b")]), [])
        page, = self.provider.get_property_pages([local("a")])
        self.assertIsInstance(page, repo.Thunarx.PropertyPage)
        self.assertEqual(page.label, "Cirrove")
        grid, = page.children
        button = next(w for w in grid.children if "clicked" in w.signals)
        self.assertFalse(button.sensitive)
        repo.GLib.drain()
        labels = lambda: [w.label for w in grid.children]
        self.assertTrue({"Work", "ext.acme.cloud", "On demand", "0 B"} <= set(labels()))
        for n, description in [(4, "Kept offline · fetching 40%"), (10, "Kept offline")]:
            self.states["a"] = dict(pinned="direct", resident=n)
            button.emit("clicked")
            self.assertFalse(button.sensitive)
            repo.GLib.drain()
            self.assertTrue(button.sensitive)
            self.assertIn(description, labels())
            self.assertIn(f"{n} B", labels())
        self.states["a"] = dict(refusal="unavailable")
        button.emit("clicked")
        repo.GLib.drain()
        self.assertIn("Service unavailable", labels())
        self.assertNotIn("10 B", labels())


if __name__ == "__main__":
    unittest.main()
