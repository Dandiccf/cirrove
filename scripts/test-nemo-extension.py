#!/usr/bin/env python3
"""Exercise the GTK 3 extension, including GIO callbacks, without a desktop."""
import ast
from collections import deque
import gc
import gettext
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace as NS
import unittest
from unittest.mock import Mock, patch
from urllib.parse import quote
import weakref

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "packaging/nemo/cirrove.py"
SOCKET = "/run/user/987654/cirrove/control.sock"
sys.dont_write_bytecode = True


class Loop:
    def __init__(self):
        self.queue = deque()
        self.timers = {}

    def idle_add(self, callback, *args):
        self.queue.append((callback, args))

    def timeout_add(self, ms, callback):
        key = object()
        self.timers[key] = (ms, callback)
        return key

    def drain(self):
        for _ in range(5000):
            if not self.queue:
                return
            callback, args = self.queue.popleft()
            callback(*args)
        raise AssertionError("event loop did not settle")


class SocketClient:
    def connect_async(self, address, cancel, callback):
        assert address == SOCKET
        loop.idle_add(callback, self, None)

    def connect_finish(self, result):
        if daemon.absent:
            raise OSError()
        return Stream()


class Stream:
    """One exchange. Replies end at EOF, subscription lines can span reads."""
    def __init__(self):
        self.chunks = deque()
        self.waiting = None

    def get_input_stream(self):
        return self

    def get_output_stream(self):
        return self

    def write_all_async(self, data, priority, cancel, callback):
        assert data.endswith(b"\n") and len(data) <= 8192
        verb, _, raw = data.decode().rstrip("\n").partition(" ")
        body = json.loads(raw) if raw else None
        daemon.calls.append((verb, body))
        if daemon.refuse:
            reply = {"refusal": "unavailable"}
        elif verb == "subscribe":
            daemon.stream = self
            for row in daemon.rows:
                self.event(event="account", account_id=row["account_id"], kept_generation=0)
                self.event(event="mount", account_id=row["account_id"])
            self.event(event="ready")
            reply = None
        elif verb == "status":
            reply = dict(protocol_version=1, accounts=daemon.rows)
        elif verb == "capabilities":
            reply = dict(capabilities=daemon.caps)
        elif verb == "paths-cached-selected":
            reply = dict(states=[daemon.states.get(p, state(p)) for p in body["paths"]])
        elif verb == "item-web-url":
            reply = daemon.page
        else:
            assert verb in ("pin-selected", "unpin-selected")
            reply = {"accepted": True}
        if reply is not None and verb != daemon.stall:
            block = json.dumps(reply).encode()
            self.chunks.extend((block[:3], block[3:], b""))
        loop.idle_add(callback, self, len(data))

    def write_all_finish(self, result):
        return True, result

    def event(self, **fields):
        line = json.dumps(fields).encode() + b"\n"
        self.chunks.extend((line[:7], line[7:]))
        self.pump()

    def pump(self):
        if self.waiting and self.chunks:
            callback, self.waiting = self.waiting, None
            loop.idle_add(callback, self, self.chunks.popleft())

    def read_bytes_async(self, count, priority, cancel, callback):
        self.waiting = callback
        self.pump()

    def read_bytes_finish(self, result):
        return NS(get_data=lambda: result)


class MenuItem(NS):
    def connect(self, signal, callback, *args):
        assert signal == "activate"
        self.activate = lambda: callback(self, *args)


class Grid(NS):
    def __init__(self, **kwargs):
        super().__init__(**kwargs)
        self.cells = {}

    def attach(self, label, col, row, width, height):
        self.cells[col, row] = label.label

    def show_all(self):
        self.visible = True


class File:
    def __init__(self, path="/mnt/test/report", scheme="file"):
        self.path = path
        self.scheme = scheme
        self.gone = False
        self.emblems = []
        self.attributes = {}
        self.invalidations = 0

    def is_gone(self):
        return self.gone

    def get_uri(self):
        return self.scheme + "://" + quote(self.path)

    def get_uri_scheme(self):
        return self.scheme

    def get_location(self):
        return NS(get_path=lambda: self.path)

    def add_emblem(self, name):
        self.emblems.append(name)

    def add_string_attribute(self, name, value):
        self.attributes[name] = value

    def invalidate_extension_info(self):
        self.invalidations += 1


def load():
    global versions, complete, result, glib
    versions = []
    complete = Mock()
    result = NS(COMPLETE=0, IN_PROGRESS=2)
    nemo = NS(OperationResult=result, MenuItem=MenuItem, PropertyPage=NS, Column=NS)
    for name in ("InfoProvider", "MenuProvider", "ColumnProvider", "PropertyPageProvider",
                 "NameAndDescProvider"):
        setattr(nemo, name, type(name, (), {}))
    nemo.InfoProvider.update_complete_invoke = complete
    gtk = NS(Grid=Grid, Label=NS)
    glib = NS(PRIORITY_DEFAULT=0, Error=OSError, idle_add=lambda *a: loop.idle_add(*a),
              timeout_add=lambda *a: loop.timeout_add(*a), source_remove=lambda k: loop.timers.pop(k))
    gio = NS(SocketClient=NS(new=SocketClient), UnixSocketAddress=NS(new=lambda path: path),
             Cancellable=Mock)
    repo = NS(Nemo=nemo, Gtk=gtk, GObject=NS(GObject=type("GObject", (), {})), Gio=gio, GLib=glib)
    gi = NS(require_version=lambda *args: versions.append(args), repository=repo)
    spec = importlib.util.spec_from_file_location("cirrove_nemo", SOURCE)
    module = importlib.util.module_from_spec(spec)
    with patch.dict(sys.modules, {"gi": gi, "gi.repository": repo}), \
            patch.dict(os.environ, LANGUAGE="C"), patch.object(os, "getuid", return_value=987654):
        os.environ.pop("XDG_RUNTIME_DIR", None)
        spec.loader.exec_module(module)
    return module


def state(path="report", **overrides):
    return dict(dict(path=path, item="item", kind="file", pinned=None, can_pin=True,
                     size=100, resident=0), **overrides)


def account(**overrides):
    return dict(dict(account_id="a", label="Work", provider="onedrive", drive_id="drive",
                     root_id="root", mounted=True, mount_path="/mnt/test", recovery_only=False),
                **overrides)


IDENTITY = dict(account="a", label="Work", provider="onedrive", drive="drive",
                root="root", mount="/mnt/test")
PAGES = {
    "onedrive": ("https://tenant.sharepoint.com/file", None),
    "googledrive": ("https://drive.google.com/file", None),
    "dropbox": ("https://www.dropbox.com/home/file", None),
    "nextcloud": ("https://cloud.test/nc/index.php/f/42", "https://cloud.test/nc/"),
    "icloud": ("https://www.icloud.com/iclouddrive/", None),
    "ext.acme.cloud": ("https://plugin.test:9443/file", "https://plugin.test:9443"),
}


class NativeFiles(unittest.TestCase):
    @unittest.skipUnless(os.access("/usr/bin/python3", os.X_OK), "needs system Python")
    def test_native_file_lifetime(self):
        # Use the system GI bindings even when the suite runs with -S or in a venv.
        run = subprocess.run(["/usr/bin/python3", "-I", __file__, "--native-files"],
                             capture_output=True, text=True)
        if run.returncode == 77:
            self.skipTest("needs PyGObject and Gio")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertFalse(run.stderr, run.stderr)  # Includes errors from finalization callbacks.


def native_files():
    try:
        from gi.repository import Gio, GLib, GObject
    except ImportError:
        sys.exit(77)

    with patch.object(ext, "Exchange"):
        provider = ext.CirroveExtension()
    provider.ready = True
    provider.levels["a"] = 1
    invalidated = []
    gone = set()
    # Instance attributes would keep Python wrappers alive. Only the native
    # list store owns the files, just as a Nemo directory would.
    Gio.FileInfo.get_uri = lambda self: self.get_attribute_string("cirrove::uri")
    Gio.FileInfo.is_gone = lambda self: self.get_uri() in gone
    Gio.FileInfo.add_string_attribute = lambda self, name, value: None
    Gio.FileInfo.invalidate_extension_info = lambda self: invalidated.append(self.get_uri())
    store = Gio.ListStore.new(Gio.FileInfo)
    uris = [f"file:///mnt/test/{i}" for i in range(513)]
    for uri in uris:
        file = Gio.FileInfo.new()
        file.set_attribute_string("cirrove::uri", uri)
        store.append(file)
    del file

    def paint():
        wrappers = []
        for i in range(store.get_n_items()):
            file = store.get_item(i)
            wrappers.append(weakref.ref(file))
            provider._paint(file, IDENTITY, state(str(i)))
        del file
        gc.collect()
        assert all(ref() is None for ref in wrappers)

    def check(event):
        invalidated.clear()
        provider._event(event)
        expected = set(uris) - gone
        assert len(invalidated) == len(expected) and set(invalidated) == expected, (
            event, len(invalidated), len(expected))

    paint()
    check(dict(event="account", account_id="a", kept_generation=2))
    check(dict(event="account", account_id="a", kept_generation=3))
    group = provider.displayed["a"]
    refs = group._native.copy()
    paint()
    assert len(refs) == 513 and group._native == refs
    check(dict(event="account", account_id="a", kept_generation=4))
    check(dict(event="lagged"))
    assert not provider.displayed and not group._native
    assert all(ref() is None for ref in refs.values())

    provider.ready = True
    paint()
    group = provider.displayed["a"]
    first = group._native[hash(store.get_item(0))]
    gone.add(uris[0])
    check(dict(event="account", account_id="a", kept_generation=5))
    assert first() is None and len(group._native) == 512
    store.remove_all()
    gc.collect()
    assert not group._native


class Extension(unittest.TestCase):
    def setUp(self):
        self.launch = Mock()
        replacement = patch.object(subprocess, "Popen", self.launch)
        replacement.start()
        self.addCleanup(replacement.stop)
        self.start()

    def start(self, rows=None, **changes):
        global loop, daemon
        loop = Loop()
        daemon = NS(rows=rows if rows is not None else [account()], states={}, page={},
                    caps={"paths-cached-selected": 1, "item-sharing": 1, "item-web-url": 1},
                    calls=[], absent=False, refuse=False, stall=None)
        vars(daemon).update(changes)
        self.launch.reset_mock()
        complete.reset_mock()
        self.file = File()
        self.ext = ext.CirroveExtension()
        loop.drain()

    def update(self, file=None):
        file = file or self.file
        provider, handle, closure = object(), object(), object()
        complete.reset_mock()
        code = self.ext.update_file_info_full(provider, handle, closure, file)
        complete.assert_not_called()
        loop.drain()
        if code == result.IN_PROGRESS:
            complete.assert_called_once_with(closure, provider, handle, result.COMPLETE)
        else:
            self.assertEqual(code, result.COMPLETE)
        return file

    def menu(self, *files, background=False):
        if background:
            items = self.ext.get_background_items(None, files[0])
        else:
            items = self.ext.get_file_items(None, list(files or (self.file,)))
        return {item.name.split("::")[-1]: item for item in items}

    def activate(self, action, *files, **options):
        self.menu(*files, **options)[action].activate()
        loop.drain()

    def test_absence_and_refusal(self):
        for failure in ("absent", "refuse"):
            self.start(**{failure: True})
            self.assertFalse(self.update().attributes)
            self.assertEqual(self.menu(), {})
            self.assertEqual(self.ext.get_property_pages([self.file]), [])
            self.assertFalse(self.file.emblems)
            self.assertTrue(loop.timers, "reconnect must back off")

    def test_no_local_remote_mixed_or_cross_mount_actions(self):
        self.start([account(), account(account_id="b", label="Other", mount_path="/mnt/test/sub")])
        self.update()
        for other in (File("/mnt/testx/file"), File("/tmp/report"), File(scheme="smb"),
                      File("/mnt/test/../file"), File("/mnt/test//file")):
            self.assertFalse(self.menu(other))
            self.assertFalse(self.menu(self.file, other))
            self.assertFalse(self.menu(other, background=True))
            self.assertFalse(self.ext.get_property_pages([other]))
        child = self.update(File("/mnt/test/sub/x"))
        self.assertEqual(daemon.calls[-1][1]["selection"]["account"], "b")
        self.assertFalse(self.menu(self.file, child))

    def test_ambiguous_stopped_and_recovery_only(self):
        for rows in ([account(), account(account_id="b")], [account(mounted=False)],
                     [account(recovery_only=True)], [account(drive_id="")]):
            self.start(rows)
            self.assertFalse(self.update().attributes)
            self.assertFalse(self.menu())

    def test_cold_folder_background_and_properties_warm_without_blocking(self):
        daemon.states["dir"] = state("dir", kind="folder")
        folder = File("/mnt/test/dir")
        before = len(daemon.calls)
        self.menu(folder, background=True)
        self.ext.get_property_pages([self.file])
        self.assertEqual(len(daemon.calls), before)
        loop.drain()
        self.assertIn("pin", self.menu(folder, background=True))
        self.assertTrue(self.ext.get_property_pages([self.file]))
        self.assertEqual(folder.invalidations, 1)

    def test_declined_capabilities_and_malformed_child_fail_closed(self):
        for caps in ({}, {"paths-cached-selected": True}):
            self.start(caps=caps)
            self.assertFalse(self.update().attributes)
            self.assertFalse(self.menu())
        self.start([account(), account(label="Home", account_id="b", mount_path="/mnt/test/sub",
                                       mounted="bad")])
        self.assertFalse(self.menu(File("/mnt/test/sub/item")))

    def test_legacy_loader_and_bounded_cache(self):
        self.assertEqual(self.ext.update_file_info(self.file), result.COMPLETE)
        self.assertFalse(self.file.attributes)
        loop.drain()
        self.assertEqual(self.file.invalidations, 1)
        self.ext.update_file_info(self.file)
        self.assertEqual(self.file.attributes["cirrove_status"], "On demand")
        with patch.object(ext, "REMEMBERED", 2):
            self.update(File("/mnt/test/b"))
            self.update(File("/mnt/test/c"))
            self.assertEqual(len(self.ext.shown), 2)
            self.assertNotIn(self.file.path, self.ext.shown)

    def test_in_flight_generation_change_requeries_before_painting(self):
        original = ext.request_async
        held = []

        def intercept(verb, body, callback, **options):
            if verb == "paths-cached-selected" and not held:
                held.append(callback)
            else:
                original(verb, body, callback, **options)

        with patch.object(ext, "request_async", intercept):
            self.ext.update_file_info_full(5, 6, 7, self.file)
            loop.drain()
            daemon.stream.event(event="account", account_id="a", kept_generation=1)
            loop.drain()
            held[0](dict(states=[state(pinned="direct")]))
            loop.drain()
        complete.assert_called_once_with(7, 5, 6, result.COMPLETE)
        self.assertFalse(self.file.emblems)
        self.assertEqual(self.file.attributes, {"cirrove_status": "On demand"})

    def test_reconnect_after_service_start(self):
        self.start(absent=True)
        daemon.absent = False
        key, (ms, callback) = next(iter(loop.timers.items()))
        loop.timers.pop(key)
        callback()
        self.update()
        self.assertIn("manage_sharing", self.menu())

    def test_stalled_status_recovers_without_a_mount_event(self):
        self.start(stall="status")
        self.assertFalse(self.menu())
        for delay in (3000, 2000):
            self.assertTrue(loop.timers, "bounded retry on temporary discovery failure")
            key, (ms, callback) = next(iter(loop.timers.items()))
            self.assertEqual(ms, delay)
            loop.timers.pop(key)
            daemon.stall = None
            callback()
            loop.drain()
        self.assertIn("pin", self.menu(self.update()))

    def test_subscription_reprime_timeout_completes_pending_lookup(self):
        daemon.stream.event(event="lagged")
        loop.drain()
        self.ext.update_file_info_full(5, 6, 7, self.file)
        loop.drain()
        key, (ms, callback) = next(iter(loop.timers.items()))
        self.assertEqual(ms, 3000)
        loop.timers.pop(key)
        callback()
        loop.drain()
        complete.assert_called_once_with(7, 5, 6, result.COMPLETE)
        self.assertFalse(self.file.attributes)

    def test_no_partial_batch_if_last_request_is_too_long(self):
        self.update()
        second = self.update(File("/mnt/test/ü" + "x" * 100))
        limit = len(ext.encode_request_line("pin-selected", dict(IDENTITY, path="report", recursive=False)))
        with patch.object(ext, "CONTROL_REQUEST_LIMIT", limit):
            self.activate("pin", self.file, second)
        self.assertNotIn("pin-selected", [verb for verb, body in daemon.calls])

    def test_column_and_badges(self):
        column, = self.ext.get_columns()
        self.assertEqual((column.name, column.attribute), ("Cirrove::status", "cirrove_status"))
        for branded in (False, True):
            with patch("os.path.isfile", return_value=branded):
                icons = ext.emblem_names()
            prefix = "io.github.Dandiccf.Cirrove-"
            with patch.object(ext, "EMBLEMS", icons):
                for pinned, resident, expected, description in (
                    (None, 0, None, "On demand"),
                    ("direct", 100, prefix+"kept" if branded else "emblem-ok-symbolic", "Kept offline"),
                    ("inherited", 47, prefix+"fetching" if branded else "emblem-synchronizing-symbolic",
                     "Kept offline through a folder · fetching 47%"),
                ):
                    daemon.states["report"] = state(pinned=pinned, resident=resident)
                    file = self.update(File())
                    self.assertEqual(file.emblems, [expected] if expected else [])
                    self.assertEqual(file.attributes, {"cirrove_status": description})

    def test_refused_malformed_or_mismatched_metadata(self):
        for row in (state(refusal="no"), state("wrong"), state(size=None), state(kind=[])):
            daemon.states["report"] = row
            self.assertFalse(self.update().attributes)
            self.assertNotIn("pin", self.menu())
            self.assertFalse(self.ext.get_property_pages([self.file]))

    def test_events_invalidate_one_account_and_lag_expires_all(self):
        self.start([account(), account(label="Home", account_id="b", mount_path="/home/test")])
        first, second = self.update(), self.update(File("/home/test/log"))
        for level in (0, 1, 1, 2):
            daemon.stream.event(event="account", account_id="a", kept_generation=level)
            loop.drain()
            self.assertEqual((first.invalidations, second.invalidations), (level, 0))
        daemon.stream.event(event="lagged")
        loop.drain()
        self.assertEqual(first.invalidations, 3)
        self.assertEqual(second.invalidations, 1)
        self.assertFalse(self.menu())

    def test_invalidate_every_displayed_file_after_metadata_eviction(self):
        for event in (dict(event="account", account_id="a", kept_generation=1), dict(event="lagged")):
            with self.subTest(event=event["event"]):
                self.start()
                daemon.states = {str(i): state(str(i), pinned="direct", resident=100) for i in range(513)}
                files = [self.update(File("/mnt/test/" + name)) for name in daemon.states]
                self.assertTrue(all(f.emblems == [ext.EMBLEMS["kept"]] for f in files))
                self.assertEqual(len(self.ext.shown), 512)
                daemon.stream.event(**event)
                loop.drain()
                self.assertEqual(sum(f.invalidations == 1 for f in files), 513)

    def test_legacy_repaint_tracks_both_handles_without_retaining_them(self):
        original = self.update(File())
        self.ext.update_file_info(self.file)
        daemon.stream.event(event="account", account_id="a", kept_generation=1)
        loop.drain()
        self.assertEqual((original.invalidations, self.file.invalidations), (1, 1))
        released = weakref.ref(self.update(File()))
        gc.collect()
        self.assertIsNone(released())
        self.assertIn(self.file.path, self.ext.shown)

    def test_disconnect_and_mount_change_expire_badges(self):
        for disconnect in (False, True):
            self.start()
            self.update()
            daemon.rows.clear()
            if disconnect:
                daemon.stream.chunks.append(b"")
                daemon.stream.pump()
            else:
                daemon.stream.event(event="mount", account_id="a")
            loop.drain()
            self.assertEqual(self.file.invalidations, 1)
            self.assertFalse(self.menu())

    def test_timeout_and_cancel_complete_at_most_once(self):
        daemon.stall = "paths-cached-selected"
        for cancel in (False, True):
            complete.reset_mock()
            code = self.ext.update_file_info_full(5, 6, 7, self.file)
            self.assertEqual(code, result.IN_PROGRESS)
            loop.drain()
            if cancel:
                self.ext.cancel_update(5, 6)
            key, (ms, callback) = next(iter(loop.timers.items()))
            self.assertEqual(ms, 3000)
            loop.timers.pop(key)
            callback()
            loop.drain()
            self.assertEqual(complete.call_count, int(not cancel))
            self.assertFalse(self.file.attributes)

    def test_renamed_during_lookup(self):
        self.ext.update_file_info_full(1, 2, 3, self.file)
        self.file.path += ".new"
        loop.drain()
        self.assertFalse(self.file.attributes)
        complete.assert_called_once_with(3, 1, 2, result.COMPLETE)

    def test_offline_file_selection_and_background(self):
        for pinned, action in ((None, "pin"), ("direct", "unpin")):
            for selection in ("file", "both", "background"):
                self.start()
                daemon.states = {"report": state(pinned=pinned),
                                 "dir": state("dir", kind="folder", pinned=pinned)}
                files = [self.update(), self.update(File("/mnt/test/dir"))]
                if selection == "file":
                    files.pop()
                if selection == "background":
                    files.pop(0)
                if len(files) == 2:
                    self.assertEqual(list(self.menu(*files)), [action])
                self.activate(action, *files, background=selection == "background")
                sent = [body for verb, body in daemon.calls if verb == action + "-selected"]
                self.assertEqual(sent, [dict(IDENTITY, path=f.path.split("/")[-1],
                                             recursive=f.path.endswith("dir")) for f in files])
                self.assertTrue(all(f.invalidations for f in files))

    def test_inherited_and_temporary_copy(self):
        daemon.states["report"] = state(pinned="inherited")
        self.update()
        self.assertNotIn("unpin", self.menu())
        daemon.states["report"] = state(pinned="direct", cached_only=True, resident=100)
        self.file = File()
        self.update()
        self.assertFalse(self.file.emblems)
        self.assertIn("unpin", self.menu())
        self.assertIn("pin", self.menu())

    def test_root_has_no_pin(self):
        root = self.update(File("/mnt/test"))
        self.assertEqual(set(self.menu(root, background=True)), {"open_in_browser", "manage_sharing"})

    def test_mounts_rejects_non_integer_protocol_version(self):
        for version in (True, 1.0, "1", 0, 2, None):
            self.assertEqual(ext.mounts(dict(protocol_version=version, accounts=[account()])), {})

    def test_no_action_follows_reassignment_or_moved_file(self):
        for change in ("account_id", "root_id", "drive_id", "provider", "mount_path", "file"):
            self.start()
            self.update()
            items = self.menu()
            self.assertEqual(len(items), 3)
            if change == "file":
                self.file.path += ".new"
            else:
                daemon.rows[0][change] = "changed"
            for item in items.values():
                item.activate()
                loop.drain()
            self.assertFalse(any(v in ("item-web-url", "pin-selected") for v, _ in daemon.calls))
            self.launch.assert_not_called()

    def test_wire_limit_includes_utf8_and_newline(self):
        for verb in ("pin-selected", "unpin-selected"):
            for size in (8191, 8192, 8193):
                body = dict(IDENTITY, path='ä"\\', recursive=False)
                base = len((verb + " " + json.dumps(body, ensure_ascii=False) + "\n").encode())
                body["path"] += "a" * (size - base)
                before = len(daemon.calls)
                callback = Mock()
                ext.request_async(verb, body, callback)
                loop.drain()
                self.assertEqual(len(daemon.calls) - before, int(size <= 8192))
                callback.assert_called_once_with({"accepted": True} if size <= 8192 else None)

    def test_browser_and_sharing_all_providers(self):
        for provider, (url, server) in PAGES.items():
            self.start([account(provider=provider)], page=dict(url=url, server=server))
            path = "/mnt/test/- x ' ü $(false)"
            file = self.update(File(path))
            self.activate("open_in_browser", file)
            self.assertEqual(daemon.calls[-1], ("item-web-url", dict(
                selection=dict(IDENTITY, provider=provider), path=path[len("/mnt/test/"):])))
            self.assertEqual(self.launch.call_args.args[0], ["gio", "open", url])
            self.launch.reset_mock()
            if provider == "icloud":
                self.assertNotIn("manage_sharing", self.menu(file))
            else:
                self.activate("manage_sharing", file)
                self.launch.assert_called_once_with(
                    ["cirrove", "share", "--socket", SOCKET, "--dialog", "--", path],
                    start_new_session=True, stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def test_capabilities_required_even_at_activation(self):
        self.update()
        old = self.menu()
        daemon.caps.clear()
        for action in ("open_in_browser", "manage_sharing"):
            old[action].activate()
            loop.drain()
        self.launch.assert_not_called()
        self.assertNotIn("item-web-url", [v for v, _ in daemon.calls])
        self.start(caps={"paths-cached-selected": 1})
        self.update()
        self.assertEqual(set(self.menu()), {"pin"})

    def test_share_without_runtime_dir(self):
        with patch.dict(os.environ):
            os.environ.pop("XDG_RUNTIME_DIR", None)
            self.activate("manage_sharing", self.update())
            self.assertEqual(self.launch.call_args.args[0],
                             ["cirrove", "share", "--socket", SOCKET, "--dialog", "--", self.file.path])

    def test_browser_validation(self):
        check = ext.trusted_browser_url
        base = "https://cloud.test/nc/"
        for route in ("f/", "index.php/f/"):
            self.assertTrue(check(base + route + "42", "nextcloud", base))
            for tail in ("abc", "", "42?foo", "42#foo", "42/", "４２", "%34"):
                self.assertFalse(check(base + route + tail, "nextcloud", base))
        self.assertFalse(check(PAGES["icloud"][0] + "file", "icloud"))
        self.assertFalse(check("https://onedrive.live.com.attacker.test/x", "onedrive"))
        for url, origin in (("https://wrong.test/doc", "https://plugin.test"),
                            ("http://plugin.test/doc", "http://plugin.test"),
                            ("https://user@plugin.test/doc", "https://user@plugin.test"),
                            ("https://plugin.test:0/doc", "https://plugin.test:0")):
            self.start([account(provider="ext.acme.cloud")], page=dict(url=url, server=origin))
            self.update()
            self.activate("open_in_browser")
            self.launch.assert_not_called()

    def test_properties(self):
        self.start([account(provider="ext.acme.cloud")])
        daemon.states["report"] = state(pinned="inherited", resident=25)
        self.update()
        page, = self.ext.get_property_pages([self.file])
        self.assertEqual(page.label.label, "Cirrove")
        self.assertTrue(page.page.visible)
        values = set(page.page.cells.values())
        self.assertTrue({"Availability", "25 B of 100 B", "yes, through a folder above",
                         "Cloud account", "Work", "Provider", "ext.acme.cloud"} <= values)
        self.assertFalse(self.ext.get_property_pages([self.file, self.file]))

    def test_binding_versions_and_german_catalogue(self):
        self.assertEqual(set(versions), {("Nemo", "3.0"), ("Gtk", "3.0")})
        tree = ast.parse(SOURCE.read_text())
        labels = {ast.literal_eval(node.args[0]) for node in ast.walk(tree)
                  if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "_"}
        self.assertTrue({"Manage Sharing…", "Open in Browser", "Keep offline"} <= labels)
        pot = (ROOT / "po/cirrove.pot").read_text()
        de = (ROOT / "po/de.po").read_text()
        translated = {}
        for label in labels:
            line = "msgid " + json.dumps(label, ensure_ascii=False) + "\n"
            self.assertIn(line, pot)
            self.assertIn(line, de)
            translation = de.split(line, 1)[1].splitlines()[0]
            translated[label] = ast.literal_eval(translation.removeprefix("msgstr "))
            self.assertTrue(translated[label], label)
        with patch.object(gettext, "translation", return_value=NS(gettext=translated.__getitem__)), \
                patch.object(ext, "_", ext._catalogue()):
            self.update()
            self.assertEqual(self.menu()["pin"].label, "Offline behalten")


if __name__ == "__main__":
    ext = load()
    if sys.argv[1:] == ["--native-files"]:
        native_files()
        sys.exit(0)
    unittest.main()
