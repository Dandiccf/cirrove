#!/usr/bin/env python3
"""Hold packaging/nautilus/cirrove.py to what it promises, without Files.

The extension's logic lives in plain functions above its GTK classes, so this
imports the file and drives those: where a path lands, what badge a state
earns, what the menu says, and -- against a daemon that is only a socket --
that a listing is asked for in batches of the daemon's ceiling and that a
daemon that refuses draws nothing rather than raising.
"""

import gc
import importlib.util
import json
import os
import pathlib
import socket
import sys
import tempfile
import threading
import time
import unittest
import weakref

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "packaging/nautilus/cirrove.py"


def load():
    # Assert the English strings, whatever language the machine speaks. The
    # extension binds gettext now, and this developer's desktop is German, so
    # without this every expectation below would read "Offline behalten" on one
    # machine and "Keep offline" on the next.
    for name in ("LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"):
        os.environ[name] = "de_DE.UTF-8" if os.environ.get("CIRROVE_FILES_LANG") == "de" else "en_US.UTF-8"
    spec = importlib.util.spec_from_file_location("cirrove_nautilus", SOURCE)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    # A developer's own daemon may be running. Tests that need one bring theirs.
    module.SOCKET = "/nonexistent/cirrove-test.sock"
    return module


ext = load()


class FakeDaemon:
    """Answers `status`, `paths`, `pin` and `unpin`; records what it was asked."""

    def __init__(self, directory, status, states, refuse=False):
        self.path = os.path.join(directory, "control.sock")
        self.status = status
        self.states = states
        self.refuse = refuse
        self.page = {}
        self.sharing = {}
        self.requests = []
        self._server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self._server.bind(self.path)
        self._server.listen(8)
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._thread.start()

    def _serve(self):
        while True:
            try:
                client, _ = self._server.accept()
            except OSError:
                return
            with client:
                line = b""
                while not line.endswith(b"\n"):
                    data = client.recv(4096)
                    if not data:
                        break
                    line += data
                text = line.decode().rstrip("\n")
                verb, _, body = text.partition(" ")
                self.requests.append(text)
                if self.refuse:
                    reply = {"refusal": "unknown control request"}
                elif verb == "status":
                    reply = self.status
                elif verb == "capabilities":
                    reply = {"capabilities": {"item-web-url": 1, "item-sharing": 1, "create-share-link": 1}}
                elif verb == "item-web-url":
                    reply = self.page
                elif verb == "item-sharing":
                    reply = self.sharing
                elif verb == "item-access":
                    reply = dict(inquiry=json.loads(body), direct_role="read", writable_mount=False,
                                 folder_scope=dict(provider="onedrive", account="a", collection="shared"))
                elif verb == "paths-selected":
                    asked = json.loads(body)["paths"]
                    reply = {
                        "states": [
                            self.states.get(p, {"path": p, "refusal": "no such path"})
                            for p in asked
                        ]
                    }
                else:
                    reply = {"accepted": True, "item": "x"}
                client.sendall(json.dumps(reply).encode())

    def close(self):
        self._server.close()


@unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
class OfflineMenu(unittest.TestCase):
    original = dict(mounted=True, label="work", provider="onedrive",
                    mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")

    def selection(self, rows, pinned=False, changed=None, path="team/report"):
        from unittest.mock import Mock, patch

        class Menu:
            _offline_items = ext.CirroveExtension._offline_items
            _on_activate = ext.CirroveExtension._on_activate
            _mounts = ext.Mounts()

        menu = Menu()
        menu._mounts.adopt(dict(accounts=rows))
        file = Mock()
        file.get_location.return_value.get_path.return_value = "/m/work/" + path
        states = {path: dict(pinned="direct" if pinned else None)}
        with patch.object(ext, "Nautilus"), patch.object(ext, "states_for", return_value=states), \
                patch.object(ext, "request_async") as send:
            items = menu._offline_items([(file, "work", path, True)])
            for item in items:
                _, activate, *args = item.connect.call_args.args
                if changed:
                    menu._mounts.adopt(dict(accounts=[dict(rows[0], **changed)]))
                activate(item, *args)
            return [call.args[:2] for call in send.call_args_list]

    def test_cached_direct_file_can_refresh_or_stop_on_the_same_mount(self):
        from unittest.mock import Mock, patch

        menu = Mock()
        menu._mounts = ext.Mounts()
        menu._mounts.adopt(dict(accounts=[self.original]))
        menu._on_activate = ext.CirroveExtension._on_activate.__get__(menu)
        menu._located.return_value = [(Mock(), "work", "report", False)]
        menu._destroy_item.return_value = None
        state = dict(kind="file", pinned="direct", cached_only=True)
        with patch.object(ext, "Nautilus") as api, patch.object(ext, "access_item", return_value=None), \
                patch.object(ext, "states_for", return_value={"report": state}) as lookup, \
                patch.object(ext, "request_async") as send:
            api.MenuItem.side_effect = lambda **kwargs: Mock()
            menu._offline_items = ext.CirroveExtension._offline_items.__get__(menu)
            items = ext.CirroveExtension.get_file_items(menu, [Mock()])
            lookup.assert_called_once()
            self.assertEqual(len(items), 2)
            for item in items:
                _, activate, *args = item.connect.call_args.args
                activate(item, *args)
            body = dict(menu._mounts.offline["work"], label="work", path="report", recursive=False)
            self.assertEqual([call.args[:2] for call in send.call_args_list],
                             [("pin-selected", body), ("unpin-selected", body)])

    def test_badges_bind_the_mount_and_discard_late_results(self):
        from unittest.mock import Mock, patch
        for change in ("same", "other account", "child mount", "renamed", "gone", "wrong path", "duplicate", "refused"):
            with self.subTest(change=change), patch.object(ext, "request_async") as send:
                owner = Mock()
                owner._mounts = ext.Mounts()
                owner._mounts.adopt(dict(accounts=[self.original]))
                file = Mock()
                file.is_gone.return_value = change == "gone"
                file.get_location.return_value.get_path.return_value = "/m/work/" + (
                    "new" if change == "renamed" else "team/report")
                token = (file, None, None, None)
                ext.CirroveExtension._ask(owner, "work", [("team/report", token)])
                verb, body, done = send.call_args.args
                self.assertEqual(verb, "paths-selected")
                self.assertEqual(body, dict(selection=dict(label="work", account="a", provider="onedrive",
                    drive="primary", root="root", mount="/m/work"), paths=["team/report"]))
                if change == "other account":
                    owner._mounts.adopt(dict(accounts=[dict(self.original, account_id="b")]))
                if change == "child mount":
                    owner._mounts.adopt(dict(accounts=[self.original, dict(self.original, account_id="b",
                        label="second", mount_path="/m/work/team")]))
                state = dict(path="other" if change == "wrong path" else "team/report", pinned="direct")
                done(dict(states=[state, state] if change == "duplicate" else [state],
                          refusal="no" if change == "refused" else None))
                owner._complete.assert_called_once_with(token, state if change == "same" else {})

    def test_reassignment_and_disconnect_expire_visible_badges(self):
        from unittest.mock import Mock, patch
        for change in ("mount", "account_removed", "lagged", "disconnect"):
            with self.subTest(change=change), patch.object(ext, "subscribe_async") as subscribe, patch.object(ext, "GLib"):
                owner = Mock()
                owner._mounts = ext.Mounts()
                owner._mounts.adopt(dict(accounts=[self.original]))
                owner._shown = ext.Shown()
                owner._shown.remember("work", "report", Mock())
                owner._refreshes = ext.Refreshes()
                owner._reconnects = 0
                ext.CirroveExtension._watch(owner)
                event, ended = subscribe.call_args.args
                event(dict(event="ready"))
                owner._refresh.assert_not_called()
                if change == "disconnect":
                    ended()
                else:
                    event(dict(event=change, label="second", account_id="b"))
                self.assertFalse(owner._mounts.fresh())
                self.assertFalse(owner._mounts.offline)
                owner._refresh.assert_called_once_with("work")

    def test_both_offline_actions_bind_the_original_mount(self):
        for provider in ("onedrive", "googledrive", "nextcloud", "dropbox", "icloud"):
            for pinned in (False, True):
                expected = dict(label="work", account="a", drive="primary", root="root",
                                mount="/m/work", provider=provider, path="team/report", recursive=True)
                verb = "unpin-selected" if pinned else "pin-selected"
                self.assertEqual(self.selection([dict(self.original, provider=provider)], pinned),
                                 [(verb, expected)])

    def test_offline_actions_stop_on_mount_change(self):
        for change in (dict(account_id="b"), dict(drive_id="different"), dict(provider="icloud"),
                       dict(mount_path="/m/other"), dict(root_id="other"), dict(recovery_only=True),
                       dict(mounted=False)):
            for pinned in (False, True):
                self.assertEqual(self.selection([self.original], pinned, change), [])

    def test_offline_actions_need_an_unambiguous_nonroot_selection(self):
        for rows in ([self.original, dict(self.original, account_id="b")],
                     [self.original, dict(self.original, label="home", account_id="b")],
                     [self.original, dict(self.original, label="home", mount_path="/m/home")],
                     [dict(self.original, provider="")], [dict(self.original, root_id="")],
                     [dict(self.original, recovery_only=True)]):
            self.assertEqual(self.selection(rows), [])
        for path in ("", ".", "../other", "team//file"):
            self.assertEqual(self.selection([self.original], path=path), [])


class ItemAccess(unittest.TestCase):
    instance = "10101010-1010-4010-8010-101010101010"
    other = "20202020-2020-4020-8020-202020202020"

    def selected_file(self, path):
        from unittest.mock import Mock
        file = Mock()
        file.get_name.return_value = path.rsplit("/", 1)[-1]
        file.get_location.return_value.get_path.return_value = "/m/work/" + path
        file.is_gone.return_value = False
        return file

    def target(self, path):
        return dict(engine_instance=self.instance, path=path, item="id-"+path, version="v1",
                    scope=dict(provider="onedrive", account="a", collection="drive"))


    @unittest.skipUnless(os.environ.get("CIRROVE_FILES_DPI"), "needs a private GTK display")
    def test_native_delete_confirmation(self):
        from unittest.mock import Mock, patch
        gtk = ext.Gtk
        gtk.init()
        dpi = int(os.environ["CIRROVE_FILES_DPI"])
        settings = gtk.Settings.get_default()
        settings.set_property("gtk-xft-dpi", dpi * 1024)
        self.assertEqual(settings.get_property("gtk-xft-dpi"), dpi * 1024)
        if os.environ.get("CIRROVE_FILES_LANG") == "de":
            self.assertEqual(ext._("Cancel"), "Abbrechen")

        def tree(widget):
            yield widget
            child = widget.get_first_child()
            while child is not None:
                yield from tree(child)
                child = child.get_next_sibling()

        def settle():
            until = time.monotonic() + 0.25
            context = ext.GLib.MainContext.default()
            while time.monotonic() < until:
                while context.pending():
                    context.iteration(False)
                time.sleep(0.005)

        paths = ["A/Report, final.pdf", "B/Report, final.pdf", "A/line\nbreak", "C/" + "QuarterlyReview" * 9 + ".txt"]
        paths.extend(f"D/{i}.txt" for i in range(4, ext.PATHS_PER_REQUEST))
        menu = Mock()
        with patch.object(ext, "request_async") as send:
            for answer in ("cancel", "close", "escape", "delete"):
                files = [(self.selected_file(path), "work", path, False) for path in paths]
                targets = tuple(self.target(p) for p in paths)
                ext.CirroveExtension._confirm_destroy(menu, "work", files, targets, None, None)
                settle()
                dialog, = [w for w in gtk.Window.list_toplevels() if w.get_visible()]
                widgets = list(tree(dialog))
                labels = [w.get_text() for w in widgets if isinstance(w, gtk.Label)]
                self.assertIn(ext._("{} ({} selected)").format("work", len(paths)), labels)
                self.assertTrue(any(paths[0] in text for text in labels), "first directory missing")
                self.assertTrue(any(paths[1] in text for text in labels), "second directory missing")
                scroll, = [w for w in widgets if isinstance(w, gtk.ScrolledWindow)]
                rows = [w for w in tree(scroll) if isinstance(w, gtk.Label)]
                self.assertEqual([json.loads(w.get_text()) for w in rows], paths)
                self.assertTrue(all(not w.get_layout().is_ellipsized() for w in rows))
                self.assertTrue(all(w.get_layout().get_pixel_size().width <= w.get_width() + 1 for w in rows))
                adj = scroll.get_vadjustment()
                self.assertGreater(adj.get_upper(), adj.get_page_size())
                if answer == "cancel" and os.environ.get("CIRROVE_FILES_SNAPSHOT"):
                    import subprocess
                    subprocess.run(["grim", os.environ["CIRROVE_FILES_SNAPSHOT"]], check=True)
                adj.set_value(adj.get_upper())
                settle()
                self.assertAlmostEqual(adj.get_value() + adj.get_page_size(), adj.get_upper(), delta=1)
                cancel, delete = [next(w for w in widgets if isinstance(w, gtk.Button)
                                       and w.get_label() == ext._(s)) for s in ("Cancel", "Delete permanently")]
                self.assertIs(dialog.get_default_widget(), cancel)
                self.assertIs(dialog.get_focus(), cancel)
                for button in (cancel, delete):
                    ok, rect = button.compute_bounds(dialog)
                    self.assertTrue(ok and rect.get_x() >= 0 and rect.get_y() >= 0
                                    and rect.get_x() + rect.get_width() <= dialog.get_width() + 1
                                    and rect.get_y() + rect.get_height() <= dialog.get_height() + 1)
                markers = [b.get_prev_sibling() for b in (cancel, delete)]
                for index, action in enumerate((cancel, delete, cancel)):
                    self.assertTrue(action.grab_focus())
                    self.assertEqual([m.get_opacity() for m in markers],
                                     [0, 1] if index == 1 else [1, 0])
                self.assertTrue(cancel.grab_focus())
                dialog.emit("move-focus", gtk.DirectionType.TAB_FORWARD)
                self.assertIs(dialog.get_focus(), delete)
                dialog.emit("move-focus", gtk.DirectionType.TAB_FORWARD)
                self.assertIs(dialog.get_focus(), scroll)
                self.assertTrue(scroll.has_css_class("cirrove-focused"),
                                "focused scrollable file list must display a visible focus ring")
                if answer == "cancel":
                    def emit_scroll_key(wayland_name, gdk_key):
                        if os.environ.get("WAYLAND_DISPLAY") and os.path.isfile("/usr/bin/wtype"):
                            import subprocess
                            context = ext.GLib.MainContext.default()
                            until = time.monotonic() + 1.0
                            while time.monotonic() < until and not dialog.is_active():
                                while context.pending():
                                    context.iteration(False)
                                time.sleep(0.005)
                            self.assertTrue(dialog.is_active(), "delete dialog did not become active on Wayland")
                            proc = subprocess.Popen(["/usr/bin/wtype", "-k", wayland_name])
                            deadline = time.monotonic() + 0.6
                            while time.monotonic() < deadline:
                                while context.pending():
                                    context.iteration(False)
                                if proc.poll() is not None:
                                    break
                                time.sleep(0.005)
                            proc.wait(timeout=1.0)
                            tail = time.monotonic() + 0.05
                            while time.monotonic() < tail:
                                while context.pending():
                                    context.iteration(False)
                                time.sleep(0.005)
                        else:
                            self.assertTrue(any(
                                c.emit("key-pressed", gdk_key, 0, ext.Gdk.ModifierType(0))
                                for c in dialog.observe_controllers()
                                if isinstance(c, gtk.EventControllerKey)
                            ), f"scroll key {wayland_name} was not handled")

                    adj.set_value(0.0)
                    settle()
                    self.assertLessEqual(adj.get_value(), 1.0)
                    emit_scroll_key("Down", ext.Gdk.KEY_Down)
                    after_down = adj.get_value()
                    self.assertIs(dialog.get_focus(), scroll, "Down jumped focus off scroll stop")
                    self.assertGreater(after_down, 1.0, "Down did not advance overflowing scroll list")
                    emit_scroll_key("Up", ext.Gdk.KEY_Up)
                    self.assertIs(dialog.get_focus(), scroll, "Up jumped focus off scroll stop")
                    self.assertLess(adj.get_value(), after_down - 1.0, "Up did not step scroll list back")
                    emit_scroll_key("End", ext.Gdk.KEY_End)
                    self.assertIs(dialog.get_focus(), scroll, "End jumped focus off scroll stop")
                    self.assertAlmostEqual(adj.get_value() + adj.get_page_size(), adj.get_upper(), delta=1.5)
                    emit_scroll_key("Home", ext.Gdk.KEY_Home)
                    self.assertIs(dialog.get_focus(), scroll, "Home jumped focus off scroll stop")
                    self.assertLessEqual(adj.get_value(), 1.0)
                dialog.emit("move-focus", gtk.DirectionType.TAB_FORWARD)
                self.assertIs(dialog.get_focus(), cancel)
                self.assertFalse(scroll.has_css_class("cirrove-focused"))
                if answer == "escape":
                    self.assertTrue(any(c.emit("key-pressed", ext.Gdk.KEY_Escape, 0, ext.Gdk.ModifierType(0))
                                        for c in dialog.observe_controllers() if isinstance(c, gtk.EventControllerKey)))
                elif answer == "close":
                    dialog.close()
                else:
                    (cancel if answer == "cancel" else delete).emit("clicked")
                settle()
                self.assertFalse(dialog.get_visible())
                send.assert_not_called()
                if answer == "delete":
                    menu._delete_next_checked.assert_called_once_with("work", files, targets, None, 0, None)
                else:
                    menu._delete_next_checked.assert_not_called()

            # A short selection that needs no scrolling must not create an extra Tab stop.
            short_files = [(self.selected_file(path), "work", path, False) for path in paths[:2]]
            ext.CirroveExtension._confirm_destroy(menu, "work", short_files, tuple(self.target(p) for p in paths[:2]), None, None)
            settle()
            dialog, = [w for w in gtk.Window.list_toplevels() if w.get_visible()]
            widgets = list(tree(dialog))
            scroll, = [w for w in widgets if isinstance(w, gtk.ScrolledWindow)]
            cancel, delete = [next(w for w in widgets if isinstance(w, gtk.Button)
                                   and w.get_label() == ext._(s)) for s in ("Cancel", "Delete permanently")]
            self.assertFalse(scroll.get_focusable())
            self.assertIs(dialog.get_focus(), cancel)
            dialog.emit("move-focus", gtk.DirectionType.TAB_FORWARD)
            self.assertIs(dialog.get_focus(), delete)
            dialog.emit("move-focus", gtk.DirectionType.TAB_FORWARD)
            self.assertIs(dialog.get_focus(), cancel)
            if os.environ.get("WAYLAND_DISPLAY") and os.path.isfile("/usr/bin/wtype"):
                import subprocess
                context = ext.GLib.MainContext.default()
                until = time.monotonic() + 1.0
                while time.monotonic() < until and not dialog.is_active():
                    while context.pending():
                        context.iteration(False)
                    time.sleep(0.005)
                self.assertTrue(dialog.is_active(), "short dialog did not become active on Wayland")
                self.assertTrue(cancel.grab_focus())

                def send_key(args):
                    proc = subprocess.Popen(["/usr/bin/wtype", *args])
                    deadline = time.monotonic() + 0.6
                    while time.monotonic() < deadline:
                        while context.pending():
                            context.iteration(False)
                        if proc.poll() is not None:
                            break
                        time.sleep(0.005)
                    proc.wait(timeout=1.0)
                    tail = time.monotonic() + 0.05
                    while time.monotonic() < tail:
                        while context.pending():
                            context.iteration(False)
                        time.sleep(0.005)

                send_key(["-k", "Tab"])
                self.assertIs(dialog.get_focus(), delete, "real Tab failed on 2-file dialog")
                send_key(["-k", "Tab"])
                self.assertIs(dialog.get_focus(), cancel, "second real Tab failed on 2-file dialog")
                send_key(["-M", "shift", "-k", "ISO_Left_Tab", "-m", "shift"])
                self.assertIs(dialog.get_focus(), delete, "real Shift+Tab stuck on Cancel on 2-file dialog")
                send_key(["-M", "shift", "-k", "ISO_Left_Tab", "-m", "shift"])
                self.assertIs(dialog.get_focus(), cancel, "second real Shift+Tab failed on 2-file dialog")
            dialog.close()
            settle()

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_root_access_from_background_requires_the_exact_active_mount(self):
        from unittest.mock import patch

        class Menu:
            _located = ext.CirroveExtension._located
            _offline_items = ext.CirroveExtension._offline_items
            get_background_items = ext.CirroveExtension.get_background_items

        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        for case in ("empty", "site", "reported", "readonly", "wrong_drive", "alias", "missing_scope",
                     "changed", "moved", "gone", "duplicate", "other", "file"):
            with self.subTest(case=case), patch.object(ext, "Nautilus"), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext, "_", lambda message: message), patch.object(ext, "states_for") as offline:
                menu = Menu()
                menu._mounts = ext.Mounts()
                status = dict(accounts=[row, row] if case == "duplicate" else
                              [dict(row, provider="dropbox") if case == "other" else row])
                menu._mounts.adopt(status)
                folder = self.selected_file("root")
                folder.is_directory.return_value = case != "file"
                path = folder.get_location.return_value.get_path
                path.return_value = "/m/work"
                calls = []

                def respond(verb, body, done):
                    calls.append(verb)
                    if verb == "status":
                        done(dict(accounts=[dict(row, root_id="new")]) if case == "changed" else status)
                        return
                    self.assertEqual(body, dict(label="work", path=".", selection=dict(
                        account="a", drive="primary", root="root", mount="/m/work")))
                    scope = dict(provider="onedrive", account="a",
                                 collection="wrong" if case == "wrong_drive" else "primary")
                    done(dict(inquiry=body, direct_role="unknown", writable_mount=case != "readonly",
                              failed_creation_permission=case == "empty",
                              root_without_list_item=case in ("empty", "reported"),
                              permission_pages=dict(empty=case == "empty", site_groups=case == "site"),
                              folder_scope=None if case == "missing_scope" else scope,
                              item_rights=dict(add=False, edit=False, delete=False) if case == "reported" else None,
                              selected_shortcut=False, shortcut_path=[["primary", "link"]] if case == "alias" else []))

                with patch.object(ext, "request_async", respond):
                    items = menu.get_background_items(folder)
                    offline.assert_not_called()
                    self.assertFalse(calls)
                    if case in ("other", "duplicate", "file"):
                        self.assertFalse(items)
                        continue
                    item, = items
                    if case == "moved":
                        path.return_value = "/m/work/sub"
                    folder.is_gone.return_value = case == "gone"
                    item.connect.call_args.args[1](item)
                if case in ("changed", "moved", "gone"):
                    self.assertEqual(calls, ["status"])
                else:
                    self.assertEqual(calls, ["status", "item-access", "status"])
                dialog = gtk.AlertDialog.return_value
                if case in ("empty", "site", "reported", "readonly"):
                    detail = dialog.set_detail.call_args.args[0]
                    self.assertEqual("Add right unknown" in detail, case != "reported")
                    self.assertEqual("no list item for this root" in detail, case == "empty")
                    self.assertEqual("A previous attempt to create a file" in detail, case == "empty")
                    self.assertEqual("no add right" in detail, case == "reported")
                    self.assertEqual("no sharing entries" in detail, case == "empty")
                    self.assertEqual("site groups" in detail, case == "site")
                    self.assertEqual("Read-only mount" in detail, case == "readonly")
                    self.assertNotIn("Recycle bin", detail)
                else:
                    dialog.set_detail.assert_not_called()
                    self.assertIn("Could not verify", gtk.AlertDialog.call_args.kwargs["message"])

    @unittest.skipIf(ext.Nautilus is None or not hasattr(ext.Gtk, "AlertDialog"), "needs GTK alert dialogs")
    def test_alert_dialog_uses_the_installed_python_binding(self):
        message = "Access for 50% of {}"
        dialog = ext.alert_dialog(message)
        self.assertEqual(dialog.get_message(), message)
        dialog.set_buttons(["Cancel", "Delete"])
        dialog.set_default_button(0)
        dialog.set_cancel_button(0)
        self.assertEqual(dialog.get_default_button(), 0)
        self.assertEqual(dialog.get_cancel_button(), 0)

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_browser_action_is_for_one_supported_item(self):
        from unittest.mock import Mock, patch

        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        identity = dict(label="work", account="a", provider="onedrive", drive="primary", root="root", mount="/m/work")
        page = dict(url="https://contoso.sharepoint.com/a%20b")
        browser = "CirroveNautilus::open_in_browser"

        def names(rows, paths=("team/Q1 ü%20.docx",), count=None, capability=1):
            with patch.object(ext, "Nautilus") as nautilus, patch.object(ext, "Gtk"), \
                    patch.object(ext, "_", lambda message: message), \
                    patch.object(ext, "request", return_value=dict(capabilities={"item-web-url": capability, "item-sharing": capability})) as ask, \
                    patch.object(ext, "request_async") as send:
                menu = Mock()
                menu._mounts = ext.Mounts()
                menu._mounts.adopt(dict(accounts=rows))
                files = [self.selected_file(path) for path in paths]
                menu._located.return_value = [(file, "work", path, False) for file, path in zip(files, paths)]
                menu._offline_items.return_value = []
                menu._destroy_item.return_value = None
                ext.CirroveExtension.get_file_items(menu, files + [Mock()] * ((count or len(files)) - len(files)))
                send.assert_not_called()
                return [call.kwargs["name"] for call in nautilus.MenuItem.call_args_list], ask.call_count

        for name in ("onedrive", "googledrive", "nextcloud", "dropbox", "icloud", "ext.acme.cloud"):
            items = names([dict(row, provider=name)])[0]
            self.assertIn(browser, items, name)
            self.assertEqual("CirroveNautilus::manage_sharing" in items, name != "icloud", name)
        self.assertIn(browser, names([row], paths=("",))[0])
        for case in (dict(rows=[dict(row, provider="ext.invalid")]), dict(rows=[dict(row, recovery_only=True)]),
                     dict(rows=[row], paths=("a", "b")), dict(rows=[row], count=2)):
            found, asked = names(**case)
            self.assertNotIn(browser, found, case)
            self.assertEqual(asked, 0, "only a selection that could use it costs a request")
        self.assertNotIn(browser, names([row], capability=0)[0])

        for changed in (False, True):
            with self.subTest(changed=changed), patch.object(ext, "Nautilus"), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext, "request", return_value=dict(capabilities={"item-web-url": 1})), \
                    patch.object(ext.Gio.AppInfo, "launch_default_for_uri", return_value=True) as launch, \
                    patch.object(ext, "request_async") as send:
                mounts = ext.Mounts()
                mounts.adopt(dict(accounts=[row]))
                item = ext.browser_item(mounts, [(Mock(), "work", "team/Q1 ü%20.docx", False)])
                if changed:
                    mounts.adopt(dict(accounts=[dict(row, account_id="other")]))
                item.connect.call_args.args[1](item)
                if changed:
                    send.assert_not_called()
                    gtk.AlertDialog.assert_called_once()
                    continue
                verb, body, done = send.call_args.args
                self.assertEqual((verb, body), ("item-web-url", dict(selection=identity, path="team/Q1 ü%20.docx")))
                self.assertGreater(send.call_args.kwargs["timeout"], 7, "the daemon answers within seven seconds")
                done(page)
                launch.assert_called_once_with(page["url"], None)
                gtk.AlertDialog.assert_not_called()
                launch.return_value = False
                done(page)
                done(None)
                self.assertEqual(gtk.AlertDialog.call_count, 2)

    def test_created_links_check_dropbox_routes_and_plugin_origins(self):
        origin = "https://cloud.test:8443"
        reply = {"server": origin, "url": origin + "/s/key"}
        check = ext.verify_created_share_reply
        self.assertEqual(check(reply, "ext.acme.cloud", origin), (reply["url"], None))
        self.assertIsNone(check(reply, "ext.acme.cloud", "https://cloud.test")[0])
        self.assertIsNone(check(dict(reply, url="https://cloud.test/s/key"), "ext.acme.cloud", origin)[0])
        page = "https://www.dropbox.com/home"
        self.assertTrue(ext.trusted_sharing_url(page, "dropbox"))
        self.assertIsNone(check({"url": page}, "dropbox", None)[0])
        link = "https://www.dropbox.com/scl/fi/key"
        self.assertEqual(check({"url": link}, "dropbox", None), (link, None))

    def test_nextcloud_file_pages_require_a_bare_ascii_id(self):
        base = "https://cloud.example.test/nc/"
        for check in (ext.trusted_browser_url, ext.trusted_sharing_url):
            self.assertTrue(check(base + "apps/files/", "nextcloud", base))
            for route in ("index.php/f/", "f/"):
                self.assertTrue(check(base + route + "42", "nextcloud", base))
                for suffix in ("", "abc", "４２", "%34", "42/extra", "42?download", "42#section"):
                    with self.subTest(check=check.__name__, path=route + suffix):
                        self.assertFalse(check(base + route + suffix, "nextcloud", base))
        self.assertTrue(ext.trusted_sharing_url(base + "s/Tok1", "nextcloud", base))

    def test_dropbox_sharing_scope_notice_offers_reauthorization_and_browser(self):
        notice = ext.localized_sharing_restriction("dropbox_oauth_scope")
        for text in ("sharing.read", "sharing.write", "Sign in again", "Allow changes", "browser"):
            self.assertIn(text, notice)

    def test_pure_sharing_helpers_validate_urls_expirations_and_requests(self):
        self.assertTrue(ext.trusted_sharing_url("https://1drv.ms/w/s!AbCd123", "onedrive"))
        self.assertTrue(ext.trusted_sharing_url("https://cloud.example.test/nc/s/Tok1", "nextcloud", "https://cloud.example.test/nc/"))
        self.assertFalse(ext.trusted_sharing_url("https://cloud.example.test/nc/%2e%2e/s/Tok1", "nextcloud", "https://cloud.example.test/nc/"))
        self.assertFalse(ext.trusted_sharing_url("http://1drv.ms/w/s!AbCd", "onedrive"))

        ok, normalized, _ = ext.valid_share_expiration("", required=False, max_days=14, today="2026-12-29")
        self.assertEqual((ok, normalized), (True, None))
        ok, _, _ = ext.valid_share_expiration("", required=True, max_days=14, today="2026-12-29")
        self.assertFalse(ok)
        ok, _, _ = ext.valid_share_expiration("2026-12-29", required=False, max_days=14, today="2026-12-29")
        self.assertFalse(ok)
        ok, normalized, _ = ext.valid_share_expiration("2027-01-05", required=True, max_days=14, today="2026-12-29")
        self.assertEqual((ok, normalized), (True, "2027-01-05"))
        ok, _, _ = ext.valid_share_expiration("2027-01-20", required=True, max_days=14, today="2026-12-29")
        self.assertFalse(ok)

        parsed = ext.parse_sharing_reply({
            "item_name": "Report.docx",
            "url": "https://contoso.sharepoint.com/sites/a/Report.docx",
            "native": {
                "confirmation": {"collection": "drive", "item_id": "i1", "revision": "v1", "kind": "file"},
                "audiences": ["organization", "anyone"],
                "access_levels": ["view", "edit"],
                "supports_expiration": True,
                "expiration_required": False,
            },
        }, "onedrive")
        self.assertIsNotNone(parsed)
        self.assertEqual(parsed["item_name"], "Report.docx")
        self.assertEqual(parsed["native"]["audiences"], ["organization", "anyone"])
        self.assertIsNone(ext.parse_sharing_reply({"url": "https://evil.example.test/a"}, "onedrive"))

        selection = {"label": "work", "account": "a", "provider": "onedrive", "drive": "d", "root": "r", "mount": "/m"}
        req = ext.build_create_share_link_request(
            selection, "Report.docx", parsed["native"]["confirmation"], "anyone", "edit", "2027-01-05"
        )
        self.assertEqual(req["audience"], "anyone")
        self.assertEqual(req["access"], "edit")
        self.assertEqual(req["expires_on"], "2027-01-05")
        self.assertIn("2027-01-05", ext.sharing_grant_summary("anyone", "edit", "2027-01-05"))

    def test_sharing_dialog_freezes_controls_pins_server_preserves_clipboard_and_checks_request_size(self):
        from unittest.mock import Mock, patch

        # L1: oversized request (> 8192 bytes) rejected by pure size check.
        huge_req = {"selection": {"label": "w"}, "path": "a" * 8200}
        self.assertFalse(ext.sharing_request_fits("item-sharing", huge_req))
        self.assertTrue(ext.sharing_request_fits("item-sharing", {"selection": {"label": "w"}, "path": "a"}))

        # M4 + M3-B: swapped server or untrusted 2xx url in create-share-link reply warns of uncertainty.
        pinned = "https://cloud.example.test/nc/"
        url, err = ext.verify_created_share_reply(
            {"url": "https://evil.example.test/nc/s/AbCd123", "server": "https://evil.example.test/nc/"},
            "nextcloud",
            pinned,
        )
        self.assertIsNone(url)
        self.assertIn("could not confirm whether the sharing link was created", err)
        url, err = ext.verify_created_share_reply(
            {"url": "https://1drv.ms/w/s!Ok", "server": "https://evil.example.test/"},
            "onedrive",
            None,
        )
        self.assertIsNone(url)
        self.assertIn("could not confirm whether the sharing link was created", err)

        # Low 2: restriction_code and refusal code map through gettext _(msg) instead of raw daemon strings.
        with patch.object(ext, "_", lambda m: f"DE<{m}>"):
            parsed_nc = ext.parse_sharing_reply(
                {
                    "item_name": "Notes.md",
                    "url": "https://cloud.example.test/nc/f/42",
                    "server": pinned,
                    "restriction": "RAW_ENGLISH_DAEMON_RESTRICTION",
                    "restriction_code": "nextcloud_mutable_path",
                },
                "nextcloud",
            )
            self.assertIsNotNone(parsed_nc)
            self.assertTrue(parsed_nc["restriction"].startswith("DE<"), parsed_nc["restriction"])
            self.assertNotIn("RAW_ENGLISH_DAEMON_RESTRICTION", parsed_nc["restriction"])

            _u, refusal_de = ext.verify_created_share_reply(
                {"code": "item_changed", "refusal": "RAW_ENGLISH_DAEMON_REFUSAL"},
                "onedrive",
                None,
            )
            self.assertTrue(refusal_de.startswith("DE<"), refusal_de)
            self.assertNotIn("RAW_ENGLISH_DAEMON_REFUSAL", refusal_de)

        # H5 + L2: drive present_sharing_dialog with lightweight widget stubs.
        clipboard_writes = []

        class FakeClipboard:
            def set(self, text):
                clipboard_writes.append(text)

        class FakeWidget:
            def __init__(self, **kwargs):
                self.props = dict(kwargs)
                self.label = kwargs.get("label", "")
                self.text = ""
                self.visible = True
                self.sensitive = True
                self.selected = 0
                self.children = []
                self.callbacks = {}
                self.root = None

            def set_destroy_with_parent(self, _v): pass
            def add_controller(self, _c): pass
            def set_margin_top(self, _v): pass
            def set_margin_bottom(self, _v): pass
            def set_margin_start(self, _v): pass
            def set_margin_end(self, _v): pass
            def set_child(self, c):
                c.root = self
                self.children.append(c)
            def append(self, c):
                c.root = self.root
                self.children.append(c)
            def add_css_class(self, _c): pass
            def set_wrap(self, _v): pass
            def set_wrap_mode(self, _v): pass
            def set_placeholder_text(self, _t): pass
            def set_visible(self, v): self.visible = v
            def set_sensitive(self, v): self.sensitive = v
            def set_text(self, t):
                self.text = t
                for cb in self.callbacks.get("changed", []):
                    cb(self)
            def get_text(self): return self.text
            def get_selected(self): return self.selected
            def select(self, idx):
                self.selected = idx
                for cb in self.callbacks.get("notify::selected", []):
                    cb(self, None)
            def connect(self, sig, cb):
                self.callbacks.setdefault(sig, []).append(cb)
            def click(self):
                for cb in self.callbacks.get("clicked", []):
                    cb(self)
            def get_root(self): return fake_window
            def get_clipboard(self): return FakeClipboard()
            def present(self): pass
            def close(self): pass

        fake_window = FakeWidget()
        widgets = []

        def make_widget(**kwargs):
            w = FakeWidget(**kwargs)
            widgets.append(w)
            return w

        fake_gtk = Mock()
        fake_gtk.Window.side_effect = lambda **kw: fake_window
        fake_gtk.Box.side_effect = make_widget
        fake_gtk.Label.side_effect = make_widget
        fake_gtk.Button.side_effect = make_widget
        fake_gtk.Entry.side_effect = make_widget
        fake_gtk.DropDown.new_from_strings.side_effect = lambda strings: make_widget(strings=strings)
        fake_gtk.EventControllerKey.return_value = Mock()
        fake_gtk.PropagationPhase.CAPTURE = 1

        pending_callbacks = []

        def fake_request_async(verb, body, cb, timeout=None, **_kwargs):
            if verb == "capabilities":
                cb({"capabilities": {"item-sharing": 1, "create-share-link": 1}})
                return
            pending_callbacks.append((verb, body, cb))

        mount = dict(provider="onedrive", account="a", drive="d", root="r", mount="/m")
        parsed = {
            "item_name": "Report.docx",
            "url": "https://contoso.sharepoint.com/sites/a/Report.docx",
            "server": None,
            "restriction": "",
            "native": {
                "confirmation": {"collection": "d", "item_id": "i1", "revision": "v1", "kind": "file"},
                "audiences": ["organization", "anyone"],
                "access_levels": ["view", "edit"],
                "supports_expiration": True,
                "expiration_required": False,
                "max_expiration_days": None,
            },
        }
        with patch.object(ext, "Gtk", fake_gtk), \
                patch.object(ext, "Pango", Mock()), \
                patch.object(ext, "Gdk", Mock()), \
                patch.object(ext, "request_async", side_effect=fake_request_async), \
                patch.object(ext, "dialog_parent", return_value=None), \
                patch.object(ext, "_", lambda m: m):
            ext.present_sharing_dialog("work", mount, "Report.docx", parsed)

            buttons = {w.label: w for w in widgets if w.label}
            dropdowns = [w for w in widgets if "strings" in w.props]
            aud_drop, acc_drop = dropdowns[0], dropdowns[1]
            entries = [w for w in widgets if "editable" in w.props or w.props == {}]
            exp_entry = [w for w in widgets if w not in dropdowns and "clicked" not in w.callbacks and "changed" in w.callbacks][0]
            created_entry = [w for w in widgets if w.props.get("editable") is False][0]

            create_btn = buttons["Create Sharing Link"]
            copy_btn = buttons["Copy Link"]

            create_btn.click()
            # H5: option controls must all be frozen while request is in flight!
            self.assertFalse(create_btn.sensitive)
            self.assertFalse(aud_drop.sensitive)
            self.assertFalse(acc_drop.sensitive)
            self.assertFalse(exp_entry.sensitive)

            _, _, done = pending_callbacks.pop()
            done({"url": "https://1drv.ms/u/s!LinkOne"})
            self.assertTrue(aud_drop.sensitive)
            self.assertEqual(created_entry.get_text(), "https://1drv.ms/u/s!LinkOne")
            # L2: clipboard must NOT be touched automatically on creation!
            self.assertEqual(clipboard_writes, [])
            copy_btn.click()
            self.assertEqual(clipboard_writes, ["https://1drv.ms/u/s!LinkOne"])

            # H5: changing any option clears the created link, and a failed retry leaves it cleared!
            acc_drop.select(1)
            self.assertEqual(created_entry.get_text(), "")
            create_btn.click()
            _, _, done2 = pending_callbacks.pop()
            done2({"code": "uncertain", "refusal": "Cirrove could not confirm whether the sharing link was created"})
            self.assertEqual(created_entry.get_text(), "")

            # M2: missing or withdrawn create-share-link capability must suppress/abort pre-send
            # with zero create-share-link requests and non-uncertain capability guidance!
            # (a) Mid-dialog withdrawn create-share-link capability on Create click:
            sent_verbs = []

            def withdrawn_caps_request_async(verb, body, cb, timeout=None, **_kwargs):
                sent_verbs.append(verb)
                if verb == "capabilities":
                    cb({"capabilities": {"item-sharing": 1}})
                    return
                cb({"code": "uncertain"})

            with patch.object(ext, "request_async", side_effect=withdrawn_caps_request_async):
                create_btn.click()
            self.assertEqual(
                sent_verbs,
                ["capabilities"],
                "withdrawn create-share-link capability must transmit zero create-share-link requests",
            )
            self.assertEqual(created_entry.get_text(), "")
            visible_texts = [w.text or w.label for w in widgets if w.visible]
            self.assertTrue(
                any("cannot manage cloud sharing" in t for t in visible_texts),
                f"expected capability guidance, got {visible_texts}",
            )
            self.assertFalse(
                any("could not confirm whether the sharing link was created" in t for t in visible_texts),
                "pre-send missing capability must never show uncertainty warning",
            )

            self.assertTrue(ext.supports_capability({"capabilities": {"create-share-link": 1}}, "create-share-link"))
            self.assertTrue(ext.supports_capability({"capabilities": {"create-share-link": 2}}, "create-share-link"))
            self.assertFalse(ext.supports_capability({"capabilities": {"create-share-link": 0}}, "create-share-link"))
            self.assertFalse(ext.supports_capability({"capabilities": {"create-share-link": True}}, "create-share-link"))
            self.assertFalse(ext.supports_capability({"capabilities": {"item-sharing": 1}}, "create-share-link"))

            # (b) Missing create-share-link capability at dialog open suppresses native create controls:
            widgets.clear()
            ext.present_sharing_dialog("work", mount, "Report.docx", parsed, can_create=False)
            open_only_buttons = {w.label: w for w in widgets if w.label}
            self.assertIn("Open Sharing in Browser", open_only_buttons)
            self.assertNotIn("Create Sharing Link", open_only_buttons)
            self.assertTrue(
                any("cannot manage cloud sharing" in (w.label or w.text) for w in widgets),
                "dialog opened without create-share-link capability must show update guidance",
            )

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_manage_sharing_menu_item_queries_daemon_and_creates_verified_link(self):
        from unittest.mock import Mock, patch

        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        identity = dict(label="work", account="a", provider="onedrive", drive="primary", root="root", mount="/m/work")
        sharing_name = "CirroveNautilus::manage_sharing"

        with patch.object(ext, "Nautilus") as nautilus, patch.object(ext, "Gtk"), \
                patch.object(ext, "_", lambda message: message), \
                patch.object(ext, "request", return_value=dict(capabilities={"item-web-url": 1, "item-sharing": 1})) as ask, \
                patch.object(ext, "request_async") as send:
            menu = Mock()
            menu._mounts = ext.Mounts()
            menu._mounts.adopt(dict(accounts=[row]))
            f = self.selected_file("team/Report.docx")
            menu._located.return_value = [(f, "work", "team/Report.docx", False)]
            menu._offline_items.return_value = []
            menu._destroy_item.return_value = None
            ext.CirroveExtension.get_file_items(menu, [f])
            send.assert_not_called()
            names = [call.kwargs["name"] for call in nautilus.MenuItem.call_args_list]
            self.assertIn(sharing_name, names)
            self.assertEqual(ask.call_count, 1, "capabilities queried once for both browser and sharing items")

        with patch.object(ext, "Nautilus"), \
                patch.object(ext, "_", lambda message: message), \
                patch.object(ext, "request", return_value=dict(capabilities={"item-sharing": 1, "create-share-link": 1})), \
                patch.object(ext, "present_sharing_dialog") as present, \
                patch.object(ext, "request_async") as send:
            mounts = ext.Mounts()
            mounts.adopt(dict(accounts=[row]))
            self.assertTrue(mounts.creates_share_links())
            item = ext.sharing_item(mounts, [(Mock(), "work", "team/Report.docx", False)])
            item.connect.call_args.args[1](item)
            verb, body, done = send.call_args.args
            self.assertEqual((verb, body), ("item-sharing", dict(selection=identity, path="team/Report.docx")))
            reply = {
                "item_name": "Report.docx",
                "url": "https://contoso.sharepoint.com/sites/a/Report.docx",
                "native": {
                    "confirmation": {"collection": "primary", "item_id": "i1", "revision": "v1", "kind": "file"},
                    "audiences": ["anyone"],
                    "access_levels": ["view"],
                    "supports_expiration": False,
                    "expiration_required": False,
                },
            }
            done(reply)
            # L5: capability must be refreshed asynchronously after item-sharing completes
            # rather than reusing menu-time mounts._capabilities!
            present.assert_not_called()
            cap_verb, cap_body, cap_done = send.call_args.args
            self.assertEqual((cap_verb, cap_body), ("capabilities", None))
            cap_done({"capabilities": {"item-sharing": 1}})
            present.assert_called_once()
            self.assertIs(present.call_args.kwargs.get("can_create"), False)

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_access_menu_only_reads_on_activation_and_rechecks_the_selection(self):
        from unittest.mock import Mock, patch

        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        for scenario in ("now_folder", "now_file", "stale_folder", "stale_file", "missing", "held", "mine", "folder", "wrong_account", "wrong_path", "moved", "removed", "changed", "expired", "denied", "mixed", "other"):
            with self.subTest(scenario=scenario), patch.object(ext, "Nautilus"), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext, "_", lambda message: message):
                menu = Mock()
                menu._mounts = ext.Mounts()
                if scenario == "other":
                    row_for_menu = dict(row, provider="googledrive")
                else:
                    row_for_menu = row
                menu._mounts.adopt(dict(accounts=[row_for_menu]))
                file = self.selected_file("team/item")
                menu._located.return_value = [(file, "work", "team/item", scenario in ("folder", "stale_folder", "now_file"))]
                menu._offline_items.return_value = []
                menu._destroy_item.return_value = None
                files = [file, Mock()] if scenario == "mixed" else [file]
                calls = []

                def respond(verb, body, done):
                    calls.append(verb)
                    if verb == "status":
                        changed = scenario == "removed" or (scenario == "changed" and len(calls) > 1)
                        done(dict(accounts=[dict(row, account_id="other") if changed else row]))
                    else:
                        self.assertEqual(verb, "item-access")
                        self.assertEqual(body, dict(label="work", path="team/item", selection=dict(
                            account="a", drive="primary", root="root", mount="/m/work")))
                        if scenario == "moved":
                            file.get_location.return_value.get_path.return_value = "/m/work/team/new"
                        scope = dict(provider="onedrive", collection="shared",
                                     account="b" if scenario == "wrong_account" else "a")
                        binding = (dict(folder_scope=scope) if scenario in ("folder", "stale_folder", "now_folder") else
                                   dict(move_source=dict(scope=scope, path="other" if scenario == "wrong_path" else "team/item")))
                        inquiry = body
                        if scenario == "stale_folder":
                            inquiry = dict(body, path="team/other")
                        elif scenario == "stale_file":
                            binding = {}
                            inquiry = dict(body, selection=dict(body.get("selection", {}), account="other"))
                        elif scenario == "missing":
                            inquiry = None
                        done(dict(**binding, inquiry=inquiry, item_identity="a" * 64, direct_role="write", writable_mount=True,
                                  versioned_file=scenario not in ("folder", "stale_folder", "stale_file", "now_folder"),
                                  direct_role_expires_ms=1 if scenario == "expired" else None,
                                  refusal="private-error" if scenario == "denied" else None,
                                  checked_out=scenario != "folder", checkout_blocks_replacement=scenario == "held",
                                  retention={"content_update_allowed":False}, engine_instance=self.instance))

                with patch.object(ext, "request_async", respond):
                    items = ext.CirroveExtension.get_file_items(menu, files)
                    self.assertEqual(calls, [])
                    if scenario in ("mixed", "other"):
                        self.assertEqual(items, [])
                        continue
                    self.assertEqual(len(items), 1)
                    _, activate, *args = items[0].connect.call_args.args
                    activate(items[0], *args)
                self.assertEqual(calls, ["status"] if scenario == "removed" else ["status", "item-access", "status"])
                gtk.AlertDialog.assert_called_once()
                dialog = gtk.AlertDialog.return_value
                self.assertNotIn("private-", str(gtk.mock_calls))
                if scenario in ("now_folder", "now_file", "stale_folder", "stale_file", "missing", "removed", "changed", "expired", "denied", "wrong_account", "wrong_path", "moved"):
                    dialog.show.assert_called_once_with(None)
                    dialog.set_detail.assert_not_called()
                else:
                    dialog.choose.assert_called_once()
                    detail = dialog.set_detail.call_args.args[0]
                    self.assertIn("Direct role: Write", detail)
                    self.assertEqual("replacement uploads" in detail, scenario == "held")
                    self.assertEqual("matches your account" in detail, scenario == "mine")
                    self.assertEqual("blocks content updates" in detail, scenario != "folder")

    def test_only_unambiguous_mounted_onedrive_identities_are_eligible(self):
        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        self.assertEqual(ext.onedrive_mounts(dict(accounts=[row])),
                         {"work": ext.OneDriveMount("a", "primary", "/m/work", "root")})
        for status in (None, {}, [], dict(accounts=None), dict(accounts=[None]),
                       dict(accounts=[row, dict(row, account_id="b")])):
            self.assertEqual(ext.onedrive_mounts(status), {})
        for change in (dict(mounted=False), dict(provider="googledrive"),
                       dict(recovery_only=True), dict(account_id=None),
                       dict(drive_id=""), dict(root_id=""), dict(mount_path="")):
            self.assertEqual(ext.onedrive_mounts(dict(accounts=[dict(row, **change)])), {})

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_read_only_mount_keeps_access_and_offline_without_deletion(self):
        from unittest.mock import Mock, patch

        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        menu = Mock()
        menu._mounts = ext.Mounts()
        files = [(self.selected_file("report"), "work", "report", False)]
        with patch.object(ext, "Nautilus"), patch.object(ext, "Gtk"):
            for extra, visible in [({}, True), (dict(writable_mount=True), True),
                                   (dict(writable_mount=False), False)]:
                menu._mounts.adopt(dict(accounts=[dict(row, **extra)]))
                self.assertIn("work", menu._mounts.onedrive)
                self.assertIn("work", menu._mounts.offline)
                item = ext.CirroveExtension._destroy_item(menu, files)
                self.assertEqual(item is not None, visible)

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_menu_cannot_follow_a_reassigned_account_label(self):
        from unittest.mock import Mock, patch

        class Menu:
            _destroy_item = ext.CirroveExtension._destroy_item
            _on_destroy = ext.CirroveExtension._on_destroy
            _check_next_file = ext.CirroveExtension._check_next_file
            _confirm_destroy = Mock()
            _mounts = ext.Mounts()

        original = dict(mounted=True, label="work", provider="onedrive",
                        mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        files = [(self.selected_file(path), "work", path, False) for path in ("first", "second")]
        for change in (dict(writable_mount=False), dict(account_id="b"), dict(drive_id="different"),
                       dict(mount_path="/m/other"), dict(root_id="other"), dict(recovery_only=True)):
            for stage in ("activation", "second reply", "status"):
                menu = Menu()
                menu._mounts.adopt(dict(accounts=[original]))
                replacement = dict(original, **change)

                def request(verb, body, done):
                    if verb == "status":
                        done(dict(accounts=[replacement]))
                        return
                    self.assertEqual(verb, "item-access")
                    target = self.target(body["path"])
                    if stage == "second reply" and body["path"] == "second":
                        menu._mounts.adopt(dict(accounts=[replacement]))
                        target["scope"]["account"] = replacement["account_id"]
                    done(dict(inquiry=body, engine_instance=self.instance, target=target, writable_mount=True, versioned_file=True,
                              direct_role="write"))

                with patch.object(ext, "Nautilus"), patch.object(ext, "Gtk"), \
                        patch.object(ext, "request_async", request):
                    item = menu._destroy_item(files)
                    _, activate, *args = item.connect.call_args.args
                    if stage == "activation":
                        menu._mounts.adopt(dict(accounts=[replacement]))
                    activate(item, *args)
                    menu._confirm_destroy.assert_not_called()

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_expiring_role_is_rechecked_before_and_after_the_status_request(self):
        from unittest.mock import Mock, patch

        class Menu:
            _check_next_file = ext.CirroveExtension._check_next_file
            _mounts = ext.Mounts()

        menu = Menu()
        status = dict(accounts=[dict(mounted=True, label="work", provider="onedrive",
                                     mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")])
        menu._mounts.adopt(status)
        mount = menu._mounts.onedrive["work"]
        files = [(self.selected_file(path), "work", path, False) for path in ("first", "second")]
        targets = tuple(self.target(path) for _, _, path, _ in files)
        for stage in ("second", "status", "valid"):
            with self.subTest(stage=stage), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext, "_", lambda message: message), patch.object(ext.time, "time_ns") as clock:
                menu._confirm_destroy = Mock()
                calls = []
                clock.return_value = 999_999_999

                def request(verb, body, done):
                    key = "status" if verb == "status" else body["path"]
                    calls.append(key)
                    if key == stage:
                        clock.return_value = 1_000_000_000
                    if verb == "status":
                        done(status)
                        return
                    self.assertEqual(verb, "item-access")
                    done(dict(inquiry=body, engine_instance=self.instance, direct_role="write", writable_mount=True,
                              versioned_file=True, target=self.target(key),
                              direct_role_expires_ms=1000 if key == "first" else 2000))

                with patch.object(ext, "request_async", request):
                    menu._check_next_file("work", files, mount, 0)
                self.assertEqual(calls, ["first", "second"] + ([] if stage == "second" else ["status"]))
                if stage == "valid":
                    menu._confirm_destroy.assert_called_once_with("work", files, targets, mount, 1000)
                    gtk.AlertDialog.assert_not_called()
                else:
                    menu._confirm_destroy.assert_not_called()
                    gtk.AlertDialog.assert_called_once_with(
                        message="The OneDrive role check is no longer valid. Select the files again. Nothing was deleted.")

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_role_expiring_after_confirmation_stops_remaining_deletions(self):
        from unittest.mock import Mock, patch

        class Menu:
            _check_next_file = ext.CirroveExtension._check_next_file
            _confirm_destroy = ext.CirroveExtension._confirm_destroy
            _delete_next_checked = ext.CirroveExtension._delete_next_checked
            _mounts = ext.Mounts()

        menu = Menu()
        status = dict(accounts=[dict(mounted=True, label="work", provider="onedrive",
                                     mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")])
        menu._mounts.adopt(status)
        mount = menu._mounts.onedrive["work"]
        files = [(self.selected_file(path), "work", path, False) for path in ("first", "second")]
        for expire_at, expected in [(2, []), (3, ["first"]), (4, ["first", "second"])]:
            with self.subTest(expire_at=expire_at), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext.time, "time_ns") as clock:
                clock.return_value = 999_999_999
                sent = []
                checks = []

                def request(verb, body, done):
                    if verb == "status":
                        checks.append(verb)
                        if len(checks) == expire_at:
                            clock.return_value = 1_000_000_000
                        done(status)
                    elif verb == "item-access":
                        path = body["path"]
                        done(dict(inquiry=body, engine_instance=self.instance, direct_role="write", writable_mount=True,
                                  versioned_file=True, target=self.target(path),
                                  direct_role_expires_ms=1000 if path == "second" else None))
                    else:
                        self.assertEqual(verb, "delete-checked")
                        path = body["target"]["path"]
                        sent.append(path)
                        done(dict(deletions=[dict(path=path, removed=True)]))

                with patch.object(ext, "request_async", request):
                    menu._check_next_file("work", files, mount, 0)
                    delete = gtk.Button.return_value
                    delete.connect.call_args.args[-1](delete)
                self.assertEqual(sent, expected)
                if expire_at < 4:
                    message = gtk.AlertDialog.call_args.kwargs["message"]
                    self.assertIn("Nothing was deleted" if expire_at == 2 else "Check which files remain", message)

    def test_indirect_grants_are_separate_and_require_current_evidence(self):
        from unittest.mock import patch

        base = dict(direct_role="read", writable_mount=True, versioned_file=True,
                    engine_instance=self.instance, target=self.target("report"),
                    inquiry=dict(groups=True), group_role="write", named_edit_link=True,
                    group_inheritance_reported=True)
        for changes, group, link in [
            ({}, True, True),
            (dict(inquiry={}), False, True),
            (dict(group_role_expires_ms=1), False, True),
            (dict(group_role_expires_ms=True), False, True),
            (dict(group_role=["private"]), False, True),
            (dict(group_role="unknown"), False, True),
            (dict(group_inheritance_reported="yes"), True, True),
            (dict(named_edit_link="true"), True, False),
            (dict(named_edit_link_expires_ms=1), True, False),
            (dict(named_edit_link_expires_ms="private"), True, False),
        ]:
            with self.subTest(changes=changes), patch.object(ext, "_", lambda text: text):
                reply = dict(base, **changes)
                detail = ext.access_summary(reply, "a", "report")
                self.assertEqual("Group role: Write" in detail, group)
                self.assertEqual("OneDrive reports an inherited grant for this group role." in detail,
                                 group and reply["group_inheritance_reported"] is True)
                self.assertEqual("An edit link lists this account." in detail, link)
                self.assertIn("Direct role: Read", detail)
                self.assertIn("Permanent deletion confirmation: Unavailable", detail)
                self.assertNotIn("private", detail)
                self.assertFalse(ext.verified_for_confirmation(reply))

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_group_lookup_requires_opt_in_and_the_same_connection(self):
        from unittest.mock import patch

        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        for case in ("ok", "close", "moved", "restart", "missing_echo", "old_service", "missing_group", "replaced", "legacy", "bad_key"):
            with self.subTest(case=case), patch.object(ext, "Nautilus"), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext, "_", lambda message: message):
                mounts = ext.Mounts()
                status = dict(accounts=[row])
                mounts.adopt(status)
                file = self.selected_file("report")
                requests = []

                def respond(verb, body, done):
                    if verb == "status":
                        done(status)
                        return
                    self.assertEqual(verb, "item-access")
                    requests.append(body)
                    second = len(requests) == 2
                    result = dict(inquiry=body, direct_role="read" if second else "write",
                                  engine_instance=self.instance, versioned_file=True,
                                  target=self.target("report"), writable_mount=True)
                    if case != "legacy":
                        result["item_identity"] = ("b" if second and case == "replaced" else "a") * 64
                    if case == "bad_key":
                        result["item_identity"] = "invalid"
                    if case == "old_service":
                        del result["engine_instance"]
                    if second:
                        if case != "missing_group":
                            result["group_role"] = "write"
                        if case == "restart":
                            result["engine_instance"] = self.other
                        if case == "missing_echo":
                            result["inquiry"] = requests[0]
                    done(result)

                with patch.object(ext, "request_async", respond):
                    item = ext.access_item(mounts, [(file, "work", "report", False)])
                    item.connect.call_args.args[1](item)
                    self.assertEqual(len(requests), 1)
                    self.assertNotIn("groups", requests[0])
                    dialog = gtk.AlertDialog.return_value
                    if case in ("old_service", "legacy", "bad_key"):
                        dialog.choose.assert_not_called()
                        dialog.show.assert_called_once()
                        continue
                    dialog.set_default_button.assert_called_once_with(0)
                    dialog.set_cancel_button.assert_called_once_with(0)
                    dialog.choose_finish.return_value = 0 if case == "close" else 1
                    if case == "moved":
                        file.get_location.return_value.get_path.return_value = "/m/work/elsewhere"
                    dialog.choose.call_args.args[-1](dialog, None)
                if case in ("close", "moved"):
                    self.assertEqual(len(requests), 1)
                else:
                    self.assertEqual(requests[1:], [dict(requests[0], groups=True, expected_engine=self.instance, expected_item="a" * 64)])
                if case in ("ok", "missing_group"):
                    detail = dialog.set_detail.call_args.args[0]
                    self.assertIn("Direct role: Read", detail)
                    self.assertIn("Group role: Write" if case == "ok" else "Group role: Unknown", detail)
                    self.assertNotIn("Direct role: Write", detail)
                elif case != "close":
                    self.assertIn("Could not verify", gtk.AlertDialog.call_args.kwargs["message"])

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_current_folder_check_requires_opt_in_and_matching_fresh_routes(self):
        from unittest.mock import patch

        row = dict(mounted=True, label="work", provider="onedrive",
                   mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")
        for case in ("root_unknown", "revoked_add", "changed_folder", "late_missing", "other_parent", "moved_parent", "missing_parent", "old_service", "missing_add", "unknown_policy", "changed_policy_file", "legacy_location", "unknown_file", "add", "root", "root_wrong_drive", "root_alias", "no_rights", "restart", "other_account",
                     "other_drive", "other_route", "wrong_echo", "refused", "moved",
                     "readonly", "shortcut", "no_edit", "no_delete", "no_route", "changed_file"):
            with self.subTest(case=case), patch.object(ext, "Nautilus"), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext, "_", lambda message: message):
                mounts = ext.Mounts()
                status = dict(accounts=[row])
                mounts.adopt(status)
                path = "report" if case.startswith("root") else "team/report"
                file = self.selected_file(path)
                requests = []
                route = [] if case.startswith("root") else [["primary", "link"]]

                def respond(verb, body, done):
                    if verb == "status":
                        done(status)
                        return
                    self.assertEqual(verb, "item-access")
                    requests.append(body)
                    reply = dict(inquiry=body, direct_role="read", engine_instance=self.instance,
                                 shortcut_path=route, item_identity="a" * 64, writable_mount=case != "readonly",
                                 item_rights=dict(add=case == "add", edit=case != "no_edit", delete=case != "no_delete"))
                    if case != "old_service":
                        reply["folder_identity"] = "a" * 64
                    if case == "moved_parent" and len(requests) == 3:
                        reply["folder_identity"] = "b" * 64
                    if body["path"] == path:
                        target = self.target(path)
                        if case in ("root", "root_unknown", "root_alias"):
                            target["scope"]["collection"] = "primary"
                        if case == "changed_file" and len(requests) > 1:
                            target["item"] = "different"
                        reply.update(versioned_file=True, target=target, selected_shortcut=case == "shortcut")
                        if case in ("unknown_policy", "changed_policy_file"):
                            reply["source_revision"] = "b" * 64 if case == "changed_policy_file" and len(requests) > 1 else "a" * 64
                            del reply["target"]
                            reply.update(retention_check_failed=True, move_source=dict(path=path, scope=target["scope"]))
                        if case == "legacy_location":
                            del reply["target"]
                            reply.update(retention_check_failed=True, move_source=dict(path=path, scope=target["scope"]))
                        if case == "unknown_file":
                            del reply["item_rights"]
                        if case == "no_route":
                            del reply["shortcut_path"]
                    else:
                        scope = self.target(path)["scope"]
                        if case in ("root", "root_unknown", "root_alias"):
                            scope["collection"] = "primary"
                        reply.update(folder_scope=scope, versioned_file=False, selected_shortcut=case == "root_alias")
                        if case == "changed_folder" and len(requests) == 4:
                            reply["item_identity"] = "b" * 64
                        if case == "revoked_add":
                            reply["item_rights"]["add"] = len(requests) == 2
                        if case == "root_unknown" and len(requests) == 4:
                            del reply["item_rights"]
                            reply["root_without_list_item"] = True
                            reply["failed_creation_permission"] = True
                        if case == "late_missing" and len(requests) == 4:
                            reply = None
                        if case == "other_parent":
                            reply["folder_identity"] = "b" * 64
                        if case == "missing_parent":
                            del reply["folder_identity"]
                        if case == "other_account":
                            scope["account"] = "another"
                        if case == "other_drive":
                            scope["collection"] = "another"
                        if case == "other_route":
                            reply["shortcut_path"] = [["primary", "other"]]
                        if case == "restart":
                            reply["engine_instance"] = self.other
                        if case == "wrong_echo":
                            reply["inquiry"] = requests[0]
                        if case == "no_rights":
                            del reply["item_rights"]
                        if case == "refused":
                            reply = None
                    done(reply)

                with patch.object(ext, "request_async", respond):
                    item = ext.access_item(mounts, [(file, "work", path, False)])
                    item.connect.call_args.args[1](item)
                    self.assertEqual(len(requests), 1)
                    dialog = gtk.AlertDialog.return_value
                    buttons = dialog.set_buttons.call_args.args[0]
                    if case in ("readonly", "shortcut", "no_edit", "no_delete", "no_route", "legacy_location", "old_service"):
                        self.assertNotIn("Check current folder", buttons)
                        continue
                    self.assertEqual(buttons[2:], ["Check current folder"])
                    dialog.choose_finish.return_value = 2
                    if case == "moved":
                        file.get_location.return_value.get_path.return_value = "/m/work/elsewhere"
                    dialog.choose.call_args.args[-1](dialog, None)
                if case == "moved":
                    self.assertEqual(len(requests), 1)
                if case in ("missing_add", "unknown_policy", "unknown_file", "add", "root", "no_rights", "root_unknown", "revoked_add"):
                    bound = dict(requests[0], expected_engine=self.instance)
                    folder_request = dict(bound, path="." if case.startswith("root") else "team")
                    self.assertEqual(requests[1:], [folder_request, bound, folder_request])
                    detail = dialog.set_detail.call_args.args[0]
                    self.assertIn("Current folder:", detail)
                    if case == "unknown_policy":
                        self.assertIn("Rename or move: Retention policy unknown", detail)
                        self.assertIn("Permanent deletion confirmation: Unavailable", detail)
                    self.assertEqual("Cirrove blocks the file rename" in detail, case in ("missing_add", "unknown_policy", "unknown_file", "root", "revoked_add"))
                    self.assertEqual("Add right unknown" in detail, case in ("no_rights", "root_unknown"))
                    self.assertEqual("no list item for this root" in detail, case == "root_unknown")
                    self.assertEqual("A previous attempt to create a file" in detail, case == "root_unknown")
                    self.assertEqual("reports add rights" in detail, case == "add")
                else:
                    self.assertIn("Could not verify", gtk.AlertDialog.call_args.kwargs["message"])

    def test_read_only_mount_does_not_hide_reported_sharepoint_rights(self):
        from unittest.mock import patch
        target = self.target("report")
        base = dict(direct_role="unknown", writable_mount=False,
                    permission_pages=dict(initial=1, empty=True))
        with patch.object(ext, "_", lambda text: text):
            for binding, description, restriction in [
                    (dict(versioned_file=True, target=target), "Edit no, Delete yes", "Replacement"),
                    (dict(folder_scope=target["scope"]), "Add yes, Delete yes", "Create files or folders")]:
                reply = dict(base, **binding)
                self.assertNotIn("SharePoint reports", ext.access_summary(reply, "a", "report"))
                reply["item_rights"] = dict(add=True, edit=False, delete=True)
                summary = ext.access_summary(reply, "a", "report")
                self.assertIn("SharePoint reports for item: " + description, summary)
                self.assertIn(restriction + ": Read-only mount", summary)
                self.assertIn("OneDrive returned no sharing entries", summary)
                self.assertFalse(ext.verified_for_confirmation(reply))

    def test_sharepoint_rights_separate_edit_add_and_deletion(self):
        from unittest.mock import patch
        base = dict(engine_instance=self.instance, direct_role="write", writable_mount=True,
                    versioned_file=True, target=self.target("report"))
        with patch.object(ext, "_", lambda text: text):
            positive = dict(base, item_rights=dict(add=False, edit=False, delete=True))
            self.assertFalse(ext.verified_for_confirmation(positive))
            bound = dict(base["target"], require_delete_right=True)
            self.assertTrue(ext.verified_for_confirmation(dict(positive, target=bound)))
            self.assertFalse(ext.verified_for_confirmation(dict(base, target=bound)))
            self.assertFalse(ext.verified_for_confirmation(dict(positive, target=dict(bound, require_delete_right=1))))
            for rights in (dict(add=False, edit=True, delete=False), {}, "private", dict(delete=1)):
                self.assertFalse(ext.verified_for_confirmation(dict(base, item_rights=rights)))
            for edit in (True, False):
                rights = dict(add=not edit, edit=edit, delete=False)
                result = ext.access_summary(dict(base, item_rights=rights, direct_role="read"), "a", "report")
                self.assertIn("Replacement: SharePoint reports edit rights. Upload unverified" if edit
                              else "Replacement: SharePoint reports no edit right", result)
                self.assertIn("Recycle bin: SharePoint reports no delete right", result)
                folder = dict(direct_role="write", writable_mount=True, folder_scope=base["target"]["scope"], item_rights=rights)
                summary = ext.access_summary(folder, "a", "team")
                self.assertIn("Create files or folders: SharePoint reports no add right" if edit
                              else "Create files or folders: SharePoint reports add rights. Creation unverified", summary)
            self.assertFalse(ext.verified_for_confirmation(dict(base, direct_role="read",
                              item_rights=dict(add=True,edit=True,delete=True))))

    def test_inheritance_requires_positive_evidence_for_the_reported_role(self):
        from unittest.mock import patch

        target = self.target("report")
        for binding in (dict(versioned_file=True, target=target),
                        dict(folder_scope=target["scope"], selected_shortcut=True)):
            for evidence, reported in (
                ({}, False),
                (dict(inheritance_reported=False), False),
                (dict(inheritance_reported="false"), False),
                (dict(inheritance_reported=1), False),
                (dict(inheritance_reported=True), True),
                (dict(inheritance_reported=True, direct_role="unknown"), False),
            ):
                with self.subTest(binding=binding, evidence=evidence), patch.object(ext, "_", lambda s: s):
                    reply = dict(binding, engine_instance=self.instance, direct_role="read",
                                 group_role="write", writable_mount=True)
                    reply.update(evidence)
                    lines = ext.access_summary(reply, "a", "report").splitlines()
                    self.assertEqual("OneDrive can omit your role even when you have access." in lines,
                                     reply["direct_role"] == "unknown")
                    self.assertEqual("OneDrive reports an inherited grant for this role." in lines, reported)
                    self.assertEqual("Inheritance is unknown." in lines, not reported)
                    self.assertFalse(ext.verified_for_confirmation(reply))

    def test_file_summary_separates_replacement_from_deletion_and_direct_grants(self):
        from unittest.mock import patch

        base = dict(engine_instance=self.instance, direct_role="write", writable_mount=True,
                    versioned_file=True, target=self.target("report"))
        for change, replacement, prompt in (
            ({}, "Write permission unverified", True),
            (dict(pending_content_update=True), "Write permission unverified", False),
            (dict(pending_local_changes=True), "Write permission unverified", False),
            (dict(direct_role="read"), "No direct write grant reported", False),
            (dict(direct_role="unknown"), "No direct write grant reported", False),
            (dict(direct_role="read", group_role="write"), "No direct write grant reported", False),
            (dict(writable_mount=False), "Read-only mount", False),
            (dict(checked_out=True, checkout_blocks_replacement=True), "Held by checkout", False),
            (dict(checked_out=True, checkout_blocks_replacement=False), "Write permission unverified", False),
            (dict(retention_check_failed=True), "Retention policy unknown", False),
            (dict(retention=dict(record_locked=True, delete_allowed=False)), "Write permission unverified", False),
            (dict(retention=dict(content_update_allowed=False, delete_allowed=True)), "Blocked by retention", True),
        ):
            with self.subTest(change=change), patch.object(ext, "_", lambda message: message):
                summary = ext.access_summary(dict(base, **change), "a", "report")
                if change.get("pending_content_update"):
                    self.assertIn("pending content update", summary)
                if change.get("pending_local_changes"):
                    self.assertIn("local changes", summary)
                self.assertIn("Replacement: " + replacement, summary)
                for action in ("Rename or move", "Recycle bin"):
                    self.assertEqual(action + ": Held by checkout" in summary, replacement == "Held by checkout")
                expected = "Local file checks passed" if prompt else "Unavailable"
                self.assertIn("Permanent deletion confirmation: " + expected, summary)
                self.assertEqual("Retention record: Locked" in summary,
                                 change.get("retention", {}).get("record_locked") is True)
        with patch.object(ext, "_", lambda message: message):
            folder = ext.access_summary(dict(direct_role="write", writable_mount=True,
                                             folder_scope=base["target"]["scope"]), "a", "team")
            self.assertNotIn("Replacement:", folder)
            self.assertNotIn("Local file checks passed", folder)

    def test_rename_and_move_distinguish_metadata_from_content_and_deletion(self):
        from unittest.mock import patch
        for binding in [dict(folder_scope=self.target("item")["scope"]),
                        dict(versioned_file=True, target=self.target("item"))]:
            for changes, expected in [
                (dict(retention=dict(metadata_update_allowed=False)), "Blocked by retention"),
                (dict(retention=dict(content_update_allowed=False, delete_allowed=False)), "Permission unverified"),
                (dict(retention_check_failed=True), "Retention policy unknown"),
                (dict(writable_mount=False), "Read-only mount"),
            ]:
                with self.subTest(binding=binding, changes=changes), patch.object(ext, "_", lambda text: text):
                    reply = dict(binding, writable_mount=True, direct_role="owner")
                    reply.update(changes)
                    if binding.get("folder_scope"):
                        expected = "Cirrove does not support moving or renaming OneDrive folders"
                    self.assertIn("Rename or move: " + expected, ext.access_summary(reply, "a", "item"))
                    reply["selected_shortcut"] = True
                    self.assertNotIn("Rename or move:", ext.access_summary(reply, "a", "item"))

    def test_unavailable_policy_preserves_known_sharepoint_refusals(self):
        from unittest.mock import patch
        for edit, delete in [(False, True), (True, False), (False, False), (True, True)]:
            with self.subTest(edit=edit, delete=delete), patch.object(ext, "_", lambda text: text):
                reply = dict(versioned_file=True, move_source=self.target("item"), writable_mount=True,
                             direct_role="owner", retention_check_failed=True,
                             item_rights=dict(add=True, edit=edit, delete=delete))
                lines = ext.access_summary(reply, "a", "item").splitlines()
                self.assertIn("The retention policy check failed.", lines)
                self.assertIn("Permanent deletion confirmation: Unavailable", lines)
                self.assertIn("Replacement: Retention policy unknown" if edit
                              else "Replacement: SharePoint reports no edit right", lines)
                self.assertIn("Recycle bin: Retention policy unknown" if delete
                              else "Recycle bin: SharePoint reports no delete right", lines)
                if edit and delete:
                    self.assertIn("Rename or move: Retention policy unknown", lines)
                else:
                    self.assertIn("Rename: SharePoint reports no delete right on the file" if edit
                                  else "Rename: SharePoint reports no edit right", lines)
                    self.assertIn("Move to another folder: SharePoint reports no edit right on the source" if delete
                                  else "Move to another folder: SharePoint reports no delete right on the source", lines)

    def test_sharepoint_rename_and_move_check_edit_and_delete(self):
        from unittest.mock import patch
        for binding in [dict(folder_scope=self.target("item")["scope"]),
                        dict(versioned_file=True, target=self.target("item"))]:
            for edit, delete in [(True, False), (False, True), (False, False), (True, True)]:
                with self.subTest(binding=binding, edit=edit, delete=delete), patch.object(ext, "_", lambda text: text):
                    reply = dict(binding, writable_mount=True, direct_role="read",
                                 item_rights=dict(add=False, edit=edit, delete=delete))
                    lines = ext.access_summary(reply, "a", "item").splitlines()
                    if binding.get("folder_scope"):
                        self.assertIn("Rename or move: Cirrove does not support moving or renaming OneDrive folders", lines)
                        self.assertFalse(any(line.startswith(("Rename:", "Move to another folder:")) for line in lines))
                        continue
                    if edit and not delete:
                        self.assertIn("Rename: SharePoint reports no delete right on the file", lines)
                    else:
                        self.assertIn("Rename: SharePoint reports edit rights. Rename unverified" if edit
                                      else "Rename: SharePoint reports no edit right", lines)
                    self.assertIn("Move to another folder: Check Add on the destination" if edit and delete
                                  else "Move to another folder: SharePoint reports no edit right on the source" if delete
                                  else "Move to another folder: SharePoint reports no delete right on the source", lines)
                    self.assertFalse(any(line.startswith("Rename or move:") for line in lines))
                    reply["retention"] = dict(metadata_update_allowed=False)
                    blocked = ext.access_summary(reply, "a", "item")
                    self.assertIn("Rename or move: Blocked by retention", blocked)
                    self.assertNotIn("Move to another folder:", blocked)

    def test_recycle_policy_is_separate_from_uploads_and_permanent_deletion(self):
        from unittest.mock import patch
        for binding in [dict(folder_scope=self.target("item")["scope"]),
                        dict(versioned_file=True, target=self.target("item"))]:
            for changes, expected in [
                (dict(retention=dict(delete_allowed=False)), "Blocked by retention"),
                (dict(retention=dict(content_update_allowed=False)), "Permission unverified"),
                (dict(retention_check_failed=True), "Retention policy unknown"),
                (dict(writable_mount=False), "Read-only mount"),
            ]:
                with self.subTest(binding=binding, changes=changes), patch.object(ext, "_", lambda text: text):
                    reply = dict(binding, writable_mount=True, direct_role="owner")
                    reply.update(changes)
                    self.assertIn("Recycle bin: " + expected, ext.access_summary(reply, "a", "item"))
                    reply["selected_shortcut"] = True
                    self.assertNotIn("Recycle bin:", ext.access_summary(reply, "a", "item"))

    def test_only_confirmed_empty_listings_explain_missing_roles(self):
        from unittest.mock import patch

        for pages in (None, {"initial": 1}, {"initial": 1, "empty": True}, {"initial": 1, "site_groups": True}):
            with self.subTest(pages=pages), patch.object(ext, "_", lambda text: text):
                reply = dict(direct_role="unknown", writable_mount=False, permission_pages=pages)
                summary = ext.access_summary(reply, "a", "Team")
                self.assertIn("Direct role: Unknown", summary)
                self.assertEqual("SharePoint lists site groups" in summary, bool(pages and pages.get("site_groups")))
                self.assertEqual("OneDrive returned no sharing entries. You may still have access." in summary,
                                 bool(pages and pages.get("empty")))

    def test_folder_creation_is_separate_from_file_replacement_and_group_roles(self):
        from unittest.mock import patch

        scope = dict(provider="onedrive", account="a", collection="shared")
        for role, writable, expected in (
            ("owner", True, "Permission unverified"),
            ("write", True, "Permission unverified"),
            ("read", True, "No direct write grant reported"),
            ("unknown", True, "No direct write grant reported"),
            ("owner", False, "Read-only mount"),
        ):
            with self.subTest(role=role, writable=writable), patch.object(ext, "_", lambda text: text):
                reply = dict(direct_role=role, group_role="write", writable_mount=writable,
                             folder_scope=scope, selected_shortcut=True)
                summary = ext.access_summary(reply, "a", "Team")
                self.assertIn("Create files or folders: " + expected, summary)
                self.assertNotIn("Replacement:", summary)
                self.assertNotIn("Permanent deletion confirmation:", summary)
                self.assertIsNone(ext.access_summary(dict(reply, versioned_file=True), "a", "Team"))
                self.assertIsNone(ext.access_summary(dict(reply, target=self.target("Team")), "a", "Team"))
                del reply["folder_scope"]
                self.assertNotIn("Create files or folders:", ext.access_summary(reply, "a", "Team"))

    def test_role_expiry_requires_a_future_integer_in_unix_milliseconds(self):
        from unittest.mock import patch

        valid = dict(engine_instance=self.instance, direct_role="owner", writable_mount=True,
                     versioned_file=True, target=self.target("file"))
        with patch.object(ext.time, "time_ns", return_value=1_000_000_000):
            self.assertTrue(ext.verified_for_confirmation(valid))
            for value in (None, 1001, (1 << 63) - 1):
                self.assertTrue(ext.verified_for_confirmation(dict(valid, direct_role_expires_ms=value)))
            for value in (-1, 0, 999, 1000, True, False, "1001", 1001.0, {}, [], 1 << 63):
                with self.subTest(expiration=value):
                    self.assertFalse(ext.verified_for_confirmation(dict(valid, direct_role_expires_ms=value)))

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_changed_files_stop_the_question_and_remaining_deletions(self):
        from unittest.mock import Mock, patch

        class Menu:
            _check_next_file = ext.CirroveExtension._check_next_file
            _delete_next_checked = ext.CirroveExtension._delete_next_checked
            _mounts = ext.Mounts()

        status = dict(accounts=[dict(mounted=True, label="work", provider="onedrive",
                                     mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")])
        menu = Menu()
        menu._mounts.adopt(status)
        mount = menu._mounts.onedrive["work"]
        for stage in ("prompt", "dispatch", "batch", "completed"):
            with self.subTest(stage=stage), patch.object(ext, "Gtk"):
                menu._confirm_destroy = Mock()
                files = [(self.selected_file(path), "work", path, False) for path in ("first", "second")]
                targets = tuple(self.target(row[2]) for row in files)
                sent = []

                def request(verb, body, done):
                    if verb == "status":
                        if stage == "prompt":
                            files[1][0].get_location.return_value.get_path.return_value = "/m/work/new"
                        if stage == "dispatch":
                            files[1][0].get_location.return_value = None
                        done(status)
                    elif verb == "item-access":
                        done(dict(inquiry=body, engine_instance=self.instance, direct_role="write",
                                  writable_mount=True, versioned_file=True, target=self.target(body["path"])))
                    else:
                        self.assertEqual(verb, "delete-checked")
                        path = body["target"]["path"]
                        sent.append(path)
                        files[0][0].is_gone.return_value = True
                        if stage == "batch":
                            files[1][0].is_gone.return_value = True
                        done(dict(deletions=[dict(path=path, removed=True)]))

                with patch.object(ext, "request_async", request):
                    if stage == "prompt":
                        menu._check_next_file("work", files, mount, 0)
                        menu._confirm_destroy.assert_not_called()
                    else:
                        menu._delete_next_checked("work", files, targets, mount, 0)
                expected = {"batch": ["first"], "completed": ["first", "second"]}
                self.assertEqual(sent, expected.get(stage, []))

    @unittest.skipIf(ext.Nautilus is None, "needs Nautilus introspection")
    def test_a_mixed_selection_requires_every_check_before_confirmation(self):
        from unittest.mock import Mock, patch

        class Menu:
            _check_next_file = ext.CirroveExtension._check_next_file
            _confirm_destroy = Mock()
            _delete_next_checked = ext.CirroveExtension._delete_next_checked
            _mounts = ext.Mounts()

        menu = Menu()
        status = dict(accounts=[dict(mounted=True, label="work", provider="onedrive",
                                     mount_path="/m/work", account_id="a", drive_id="primary", root_id="root")])
        menu._mounts.adopt(status)
        mount = menu._mounts.onedrive["work"]
        files = [(self.selected_file(path), "work", path, False) for path in ("first", "second")]
        valid = dict(engine_instance=self.instance, direct_role="write", writable_mount=True, versioned_file=True)
        initial = dict(valid, target=self.target("first"))
        accepted = dict(valid, target=self.target("second"))
        duplicate = dict(accepted, target=dict(initial["target"], path="second", version="v2"))
        other_drive = dict(duplicate, target=dict(duplicate["target"], scope=dict(
            initial["target"]["scope"], collection="second-drive")))
        restarted = dict(accepted, engine_instance=self.other,
                         target=dict(accepted["target"], engine_instance=self.other))
        missing = dict(accepted, target=self.target("second"))
        del missing["target"]["engine_instance"]
        legacy = dict(missing)
        del legacy["engine_instance"]
        refused = dict(legacy, refusal="private details")
        for last in (None, valid, initial, duplicate, other_drive, restarted, legacy, missing, refused,
                     dict(accepted, inquiry=None),
                     dict(accepted, inquiry=dict(label="work", path="second", selection=dict(
                         account="a", drive="changed", root="root", mount="/m/work"))),
                     dict(accepted, direct_role="read"),
                     dict(accepted, pending_content_update=True), dict(accepted, pending_content_update=0),
                     dict(accepted, pending_local_changes=True), dict(accepted, pending_local_changes=0),
                     dict(accepted, checked_out=True), dict(accepted, checked_out=0),
                     dict(accepted, retention={"delete_allowed": False}),
                     dict(accepted, retention_check_failed=True),
                     dict(accepted, target=dict(self.target("second"), scope=dict(
                         provider="onedrive", account="other", collection="drive"))), accepted):
            calls = []

            def request(verb, body, done):
                if verb == "status":
                    done(status)
                    return
                self.assertEqual(verb, "item-access")
                self.assertEqual(body["selection"], dict(account="a", drive="primary",
                                                         root="root", mount="/m/work"))
                calls.append(body["path"])
                reply = initial if len(calls) == 1 else last
                done(dict(reply, inquiry=reply.get("inquiry", body)) if reply else reply)

            with patch.object(ext, "request_async", request), patch.object(ext, "Gtk") as gtk, \
                    patch.object(ext, "_", lambda message: message):
                menu._check_next_file("work", files, mount, 0)
                if last is restarted:
                    with self.subTest(reason="connection restarted"):
                        gtk.AlertDialog.assert_called_once_with(
                            message="OneDrive connection restarted. Select the files again. Nothing was deleted.")
                if last is legacy:
                    with self.subTest(reason="old service"):
                        gtk.AlertDialog.assert_called_once_with(
                            message="Update the service before permanently deleting OneDrive files. Nothing was deleted.")
                if last is missing or last is refused:
                    gtk.AlertDialog.assert_called_once_with(
                        message="Could not verify a direct OneDrive write role and a writable file. Nothing was deleted.")
                if last is duplicate:
                    menu._confirm_destroy.assert_not_called()
                    gtk.AlertDialog.assert_called_once()
                    self.assertIn("same OneDrive file", gtk.AlertDialog.call_args.kwargs["message"])
                if last and last.get("checked_out") is True:
                    gtk.AlertDialog.assert_called_once_with(
                        message="Cirrove does not permanently delete checked-out OneDrive files. Nothing was deleted.")
                if last and last.get("pending_content_update") is True:
                    self.assertIn("pending content update", gtk.AlertDialog.call_args.kwargs["message"])
                if last and last.get("pending_local_changes") is True:
                    self.assertIn("local changes", gtk.AlertDialog.call_args.kwargs["message"])
                if last and last.get("retention"):
                    self.assertIn("retention policy prevents", gtk.AlertDialog.call_args.kwargs["message"])
                if last and last.get("retention_check_failed"):
                    self.assertIn("Could not check the OneDrive retention policy", gtk.AlertDialog.call_args.kwargs["message"])
            self.assertEqual(calls, ["first", "second"])
            allowed = last is accepted or last is other_drive
            self.assertEqual(menu._confirm_destroy.call_count, int(allowed))
            if allowed:
                targets = (initial["target"], last["target"])
                menu._confirm_destroy.assert_called_once_with("work", files, targets, mount, None)
            menu._confirm_destroy.reset_mock()

        # An overlaid directory can change which account owns the second
        # visible path without changing any field on the parent mount.
        nested = [(self.selected_file(path), "work", path, False) for path in ("first", "team/second")]
        nested_targets = (initial["target"], self.target("team/second"))
        child = dict(status["accounts"][0], label="team", account_id="b", mount_path="/m/work/team")
        for stage in ("prompt", "dispatch"):
            sent = []

            def overlay(verb, body, done):
                if verb == "status":
                    done(dict(accounts=[*status["accounts"], child]))
                elif verb == "item-access":
                    done(dict(valid, inquiry=body, target=self.target(body["path"])))
                else:
                    sent.append(verb)

            with self.subTest(stage=stage), patch.object(ext, "request_async", overlay), patch.object(ext, "Gtk"):
                if stage == "prompt":
                    menu._check_next_file("work", nested, mount, 0)
                    menu._confirm_destroy.assert_not_called()
                else:
                    menu._delete_next_checked("work", nested, nested_targets, mount, 1)
                    self.assertEqual(sent, [])

        # A change noticed while the dialog is open stops dispatch.
        menu._mounts.adopt(None)
        with patch.object(ext, "request_async") as send, patch.object(ext, "Gtk"):
            menu._delete_next_checked("work", files, targets, mount, 0)
            send.assert_not_called()
        menu._mounts.adopt(status)
        # Cached status can lag behind a remount during the dialog or batch.
        for change_at in (0, 1):
            sent = []

            def reassigned(verb, body, done):
                if verb == "status":
                    row = status["accounts"][0]
                    done(dict(accounts=[dict(row, root_id="changed") if len(sent) == change_at else row]))
                    return
                self.assertEqual(verb, "delete-checked")
                sent.append(body["target"])
                done(dict(deletions=[dict(path=sent[-1]["path"], removed=True)]))

            with patch.object(ext, "request_async", reassigned), patch.object(ext, "Gtk") as gtk:
                menu._delete_next_checked("work", files, targets, mount, 0)
                self.assertEqual(sent, list(targets[:change_at]))
                gtk.AlertDialog.assert_called_once()

        for success, switched in ((True, False), (False, False), (True, True)):
            sent = []

            def remove(verb, body, done):
                if verb == "status":
                    done(status)
                    return
                self.assertEqual(verb, "delete-checked")
                self.assertEqual(body, dict(label="work", confirmed=True, target=targets[len(sent)]))
                sent.append(body["target"])
                if switched:
                    menu._mounts.adopt(None)
                done(dict(deletions=[dict(path=sent[-1]["path"], removed=success)]))

            with patch.object(ext, "request_async", remove), patch.object(ext, "Gtk") as gtk:
                menu._delete_next_checked("work", files, targets, mount, 0)
                self.assertEqual(gtk.AlertDialog.call_count, int(not success or switched))
            self.assertEqual(sent, list(targets if success and not switched else targets[:1]))

    def test_checked_out_or_malformed_checkout_stops_confirmation_even_with_a_target(self):
        for role in ("write", "owner"):
            valid = dict(engine_instance=self.instance, direct_role=role, writable_mount=True, versioned_file=True,
                         target=self.target("file"))
            self.assertTrue(ext.verified_for_confirmation(valid))
            for value in (False, None):
                self.assertTrue(ext.verified_for_confirmation(dict(valid, checked_out=value)))
            for value in (True, 0, 1, "false", "", [], {}):
                with self.subTest(role=role, checked_out=value):
                    self.assertFalse(ext.verified_for_confirmation(dict(valid, checked_out=value)))

    def test_incomplete_or_ambiguous_identity_never_reaches_confirmation(self):
        def eligible(target):
            return ext.verified_for_confirmation(dict(
                engine_instance=self.instance, direct_role="owner", writable_mount=True, versioned_file=True, target=target))

        good = self.target("team/report")
        self.assertTrue(eligible(dict(good, version='"revision,1"')))
        for instance in (None, "", self.other, 42):
            self.assertFalse(eligible(dict(good, engine_instance=instance)))
        for version in ("*", "one,two", '"one","two"', '""', " v1", "v1\r", 23, ["v1"], "a" * 4097):
            with self.subTest(version_type=type(version).__name__):
                self.assertFalse(eligible(dict(good, version=version)))
        for path in (".", "a/../report", "/report", "team//report", "team/./report"):
            self.assertFalse(eligible(dict(good, path=path)))
        for bad in (None, "", 42, ["id"], "id\0"):
            self.assertFalse(eligible(dict(good, item=bad)))
            for key in ("account", "collection"):
                self.assertFalse(eligible(dict(good, scope=dict(good["scope"], **{key: bad}))))

    def test_only_a_direct_writer_on_a_versioned_writable_file_gets_confirmation(self):
        valid = dict(engine_instance=self.instance, direct_role="write", writable_mount=True, versioned_file=True)
        valid["target"] = self.target("file")
        self.assertTrue(ext.verified_for_confirmation(valid))
        self.assertTrue(ext.verified_for_confirmation(dict(valid, direct_role="owner")))
        for retention in (None, {}, {"delete_allowed": None}, {"delete_allowed": True},
                          {"content_update_allowed": False},
                          {"record_locked": False, "metadata_update_allowed": False}):
            self.assertTrue(ext.verified_for_confirmation(dict(valid, retention=retention)))
        for role in ("write", "owner"):
            self.assertFalse(ext.verified_for_confirmation(dict(
                valid, direct_role=role, retention={"delete_allowed": False, "content_update_allowed": True,
                                                     "metadata_update_allowed": True, "record_locked": False})))
        for invalid in (None, {}, dict(valid, direct_role="unknown"), dict(valid, direct_role="read"),
                        dict(valid, folder_scope=valid["target"]["scope"]), dict(valid, move_source=valid["target"]),
                        dict(valid, retention_check_failed=True),
                        dict(valid, selected_shortcut=True), dict(valid, selected_shortcut="false"),
                        dict(valid, refusal="denied"), dict(valid, writable_mount=False),
                        dict(valid, versioned_file=False), dict(valid, writable_mount="false")):
            self.assertFalse(ext.verified_for_confirmation(invalid))


class Locating(unittest.TestCase):
    def test_the_longest_mount_wins_and_the_root_is_the_empty_path(self):
        accounts = [("/home/a/Cloud", "outer"), ("/home/a/Cloud/inner", "inner")]
        self.assertEqual(ext.locate(accounts, "/home/a/Cloud/x.txt"), ("outer", "x.txt"))
        self.assertEqual(
            ext.locate(accounts, "/home/a/Cloud/inner/y.txt"), ("inner", "y.txt")
        )
        self.assertEqual(ext.locate(accounts, "/home/a/Cloud/inner"), ("inner", ""))
        self.assertEqual(ext.locate(accounts, "/home/a/Cloud"), ("outer", ""))
        self.assertIsNone(ext.locate(accounts, "/home/a/Cloudy/z"), "a prefix of the name is not the mount")
        self.assertIsNone(ext.locate(accounts, "/home/a"))

    def test_only_mounted_accounts_count(self):
        status = {
            "accounts": [
                {"mount_path": "/m/a", "label": "a", "mounted": True},
                {"mount_path": "/m/b", "label": "b", "mounted": False},
            ]
        }
        self.assertEqual(ext.mounted_accounts(status), [("/m/a", "a")])


class Badges(unittest.TestCase):
    """Which state earns a badge, independent of which icons are installed.

    The name set is passed in on purpose. Reading the module's own would make
    these pass or fail by whether the machine running them happens to have
    Cirrove's icons in its home, which is a fact about the machine and not
    about the mapping under test. `Emblems` covers the choice between sets.
    """

    GENERIC = {"kept": "emblem-ok-symbolic", "fetching": "emblem-synchronizing-symbolic"}

    def test_on_demand_files_get_no_badge_and_say_so_in_the_column(self):
        state = {"kind": "file", "pinned": None, "size": 10, "resident": 0}
        self.assertIsNone(ext.emblem_for(state, self.GENERIC))
        self.assertEqual(ext.describe(state), "On demand")

    def test_a_pin_that_is_fetched_is_ok_and_one_still_fetching_is_synchronizing(self):
        kept = {"kind": "file", "pinned": "direct", "size": 10, "resident": 10}
        fetching = {"kind": "file", "pinned": "direct", "size": 10, "resident": 4}
        self.assertEqual(ext.emblem_for(kept, self.GENERIC), "emblem-ok-symbolic")
        self.assertEqual(ext.emblem_for(fetching, self.GENERIC), "emblem-synchronizing-symbolic")
        self.assertEqual(ext.describe(kept), "Kept offline")
        self.assertEqual(ext.describe(fetching), "Kept offline · fetching 40%")

    def test_cached_only_revision_never_gets_a_kept_badge(self):
        for pin in ("direct", "inherited"):
            state = dict(kind="file", pinned=pin, size=10, resident=10, cached_only=True)
            self.assertIsNone(ext.emblem_for(state, self.GENERIC))
            self.assertEqual(ext.describe(state), "Current version cached temporarily")
            props = dict(ext.properties(state, "report"))
            self.assertEqual(props["On this computer"], "all 10 B, until the space is needed")
            self.assertEqual(props["Kept offline"], "current version not protected")

    def test_inherited_pins_say_through_which_folder_and_folders_are_kept(self):
        via = {"kind": "file", "pinned": "inherited", "size": 10, "resident": 10}
        folder = {"kind": "folder", "pinned": "direct", "size": 0, "resident": 0}
        self.assertEqual(ext.describe(via), "Kept offline through a folder")
        self.assertEqual(ext.emblem_for(folder, self.GENERIC), "emblem-ok-symbolic")
        self.assertEqual(ext.describe(folder), "Kept offline")

    def test_a_refusal_draws_nothing_and_says_nothing(self):
        state = {"path": "x", "refusal": "no such path"}
        self.assertIsNone(ext.emblem_for(state, self.GENERIC))
        self.assertEqual(ext.describe(state), "")


class Emblems(unittest.TestCase):
    """Which icon names the badges use, and what happens when ours are absent."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.theme = pathlib.Path(self.temp.name) / "icons/hicolor/scalable/apps"
        self.theme.mkdir(parents=True)

    def tearDown(self):
        self.temp.cleanup()

    def install_ours(self):
        for name in ("kept", "fetching"):
            (self.theme / f"{ext.APP_ID}-{name}.svg").write_text("<svg/>")

    def test_cirroves_own_emblems_are_used_when_they_are_installed(self):
        self.install_ours()
        names = ext.emblem_names([self.theme.parent.parent.parent])
        self.assertEqual(names["kept"], f"{ext.APP_ID}-kept")
        self.assertEqual(names["fetching"], f"{ext.APP_ID}-fetching")

    def test_the_freedesktop_ones_are_used_when_ours_are_not_installed(self):
        # An icon name nothing provides draws nothing at all, so the badge would
        # simply vanish. A generic tick is worse than ours and far better than
        # no badge.
        names = ext.emblem_names([self.theme.parent.parent.parent])
        self.assertEqual(names["kept"], "emblem-ok-symbolic")
        self.assertEqual(names["fetching"], "emblem-synchronizing-symbolic")

    def test_a_kept_file_that_is_here_and_one_still_arriving_get_different_badges(self):
        self.install_ours()
        names = ext.emblem_names([self.theme.parent.parent.parent])
        here = {"kind": "file", "pinned": "direct", "size": 10, "resident": 10}
        arriving = {"kind": "file", "pinned": "direct", "size": 10, "resident": 4}
        folder = {"kind": "folder", "pinned": "direct", "size": 0, "resident": 0}
        self.assertEqual(ext.emblem_for(here, names), f"{ext.APP_ID}-kept")
        self.assertEqual(ext.emblem_for(arriving, names), f"{ext.APP_ID}-fetching")
        self.assertEqual(ext.emblem_for(folder, names), f"{ext.APP_ID}-kept")
        self.assertIsNone(ext.emblem_for({"kind": "file", "pinned": None}, names))

    def test_the_icons_this_names_are_the_ones_the_tree_ships(self):
        # The names and the files must agree, or the badge is silently absent.
        for name in ("kept", "fetching"):
            shipped = ROOT / f"packaging/icons/scalable/apps/{ext.APP_ID}-{name}.svg"
            self.assertTrue(shipped.is_file(), f"{shipped} is named but not shipped")


class Menu(unittest.TestCase):
    def test_all_pinned_offers_to_stop_and_anything_else_offers_to_keep(self):
        direct = {"pinned": "direct"}
        none = {"pinned": None}
        self.assertEqual(ext.menu_label([direct, direct], []), ("Stop keeping offline", True))
        self.assertEqual(ext.menu_label([direct, none], []), ("Keep offline", False))
        self.assertEqual(ext.menu_label([none], []), ("Keep offline", False))
        # Inherited is not the item's own pin; un-keeping it would have to
        # touch the folder above, which the user did not select.
        self.assertEqual(ext.menu_label([{"pinned": "inherited"}], []), ("Keep offline", False))

    def test_what_the_item_does_is_not_read_off_its_label(self):
        """The label is for the person; the flag is for the program.

        This used to be decided with `text.startswith("Stop")`, which is the
        program reading its own user interface. It worked only while the label
        was English: the first translation would have turned every "stop
        keeping" into a "keep", silently, on somebody's German desktop.
        """
        for states, folders in (
            ([{"pinned": "direct"}], []),
            ([{"pinned": None}], []),
            ([{"pinned": None}], ["one"]),
            ([{"pinned": "inherited"}], []),
        ):
            text, unpin = ext.menu_label(states, folders)
            self.assertIsInstance(unpin, bool)
            # The only case that un-keeps is the one where every selected item
            # holds a pin of its own.
            self.assertEqual(
                unpin, all(s.get("pinned") == "direct" for s in states), text
            )

    def test_folders_are_named_as_folders(self):
        self.assertEqual(
            ext.menu_label([{"pinned": None}], ["one"]), ("Keep folder offline", False)
        )
        self.assertEqual(
            ext.menu_label([{"pinned": None}, {"pinned": None}], ["one", "two"]),
            ("Keep folders offline", False),
        )


class Properties(unittest.TestCase):
    def test_a_kept_file_lists_availability_where_it_is_and_the_pin(self):
        state = {"kind": "file", "pinned": "direct", "size": 2048, "resident": 2048, "item": "01ABC"}
        pairs = dict(ext.properties(state, "Dokumente/Report.docx"))
        self.assertEqual(pairs["Availability"], "Kept offline")
        self.assertEqual(pairs["On this computer"], "all 2.0 KB")
        self.assertEqual(pairs["Kept offline"], "yes")
        self.assertEqual(pairs["Cloud location"], "/Dokumente/Report.docx")
        self.assertEqual(pairs["Provider item"], "01ABC")

    def test_an_on_demand_file_says_not_downloaded_and_not_pinned(self):
        state = {"kind": "file", "pinned": None, "size": 1000, "resident": 0}
        pairs = dict(ext.properties(state, "a.txt"))
        self.assertEqual(pairs["Availability"], "On demand")
        self.assertEqual(pairs["On this computer"], "not downloaded yet")
        self.assertEqual(pairs["Kept offline"], "no")

    def test_a_cached_but_unpinned_file_says_the_copy_is_not_guaranteed(self):
        # The contradiction this guards: "Availability: On demand" beside
        # "On this computer: all 66.2 KB" tells the reader nothing about
        # whether the copy will still be there tomorrow. Without a pin it can
        # be reclaimed, and the dialog has to say so.
        state = {"kind": "file", "pinned": None, "size": 67789, "resident": 67789}
        pairs = dict(ext.properties(state, "deck.pptx"))
        self.assertEqual(pairs["Availability"], "On demand")
        self.assertEqual(
            pairs["On this computer"], "all 66.2 KB, until the space is needed"
        )

    def test_a_pinned_file_that_is_here_does_not_hedge(self):
        # A pin is the promise; nothing may suggest it could go away.
        state = {"kind": "file", "pinned": "direct", "size": 67789, "resident": 67789}
        pairs = dict(ext.properties(state, "deck.pptx"))
        self.assertEqual(pairs["On this computer"], "all 66.2 KB")

    def test_a_partly_fetched_file_shows_how_much(self):
        state = {"kind": "file", "pinned": "direct", "size": 4096, "resident": 1024}
        pairs = dict(ext.properties(state, "x"))
        self.assertEqual(pairs["On this computer"], "1.0 KB of 4.0 KB")

    def test_a_folder_omits_on_this_computer_and_an_inherited_pin_says_via_folder(self):
        state = {"kind": "folder", "pinned": "inherited", "size": 0, "resident": 0}
        pairs = dict(ext.properties(state, "Dokumente"))
        self.assertNotIn("On this computer", pairs)
        self.assertEqual(pairs["Kept offline"], "yes, through a folder above")

    def test_a_refused_or_missing_state_shows_no_section(self):
        self.assertEqual(ext.properties({"refusal": "no such path"}, "x"), [])
        self.assertEqual(ext.properties({}, "x"), [])


class StayingCurrent(unittest.TestCase):
    """What the daemon's event stream makes Files ask again about.

    The defect this answers: Files keeps the answer it got when it listed a
    directory, so a pin made in the Cirrove window left an open Files window
    showing the opposite of the truth for as long as it was left open.
    """

    @staticmethod
    def account(label, kept, state="ready"):
        return {
            "event": "account",
            "account_id": f"id-{label}",
            "label": label,
            "state": state,
            "enabled": True,
            "mounted": True,
            "kept_generation": kept,
        }

    def primed(self, *accounts):
        watch = ext.Refreshes()
        for account in accounts:
            self.assertEqual(watch.observe(account), set())
        self.assertEqual(watch.observe({"event": "ready"}), set())
        return watch

    def test_priming_is_not_a_change(self):
        # A subscription opens with current state. A client that treated those
        # as changes would refresh every open window every time it reconnected.
        watch = self.primed(self.account("work", 7), self.account("home", 2))
        self.assertEqual(watch.observe({"event": "ready"}), set())

    def test_what_is_kept_changing_asks_only_that_accounts_entries_again(self):
        watch = self.primed(self.account("work", 7), self.account("home", 2))
        self.assertEqual(watch.observe(self.account("work", 8)), {"work"})
        self.assertEqual(watch.observe(self.account("home", 2)), set())

    def test_an_account_change_that_keeps_nothing_new_asks_nothing(self):
        # The account event travels for several reasons -- a state change, a
        # refused save. Only what is kept offline changes a badge.
        watch = self.primed(self.account("work", 7))
        self.assertEqual(
            watch.observe(self.account("work", 7, state="sign_in_required")), set()
        )

    def test_an_older_daemon_that_does_not_count_asks_nothing(self):
        # No kept_generation reads back as zero, which never moves. An older
        # daemon leaves the extension exactly as it was, rather than refreshing
        # every listing on every event.
        watch = self.primed({"event": "account", "label": "work", "state": "ready"})
        self.assertEqual(
            watch.observe({"event": "account", "label": "work", "state": "ready"}), set()
        )

    def test_a_lagged_stream_treats_everything_as_stale_once(self):
        # Intermediate states were dropped, so nothing held is known to be
        # current; the re-priming that follows is a record, not a change.
        watch = self.primed(self.account("work", 7), self.account("home", 2))
        self.assertEqual(watch.observe({"event": "lagged", "dropped": 9}), {"work", "home"})
        self.assertEqual(watch.observe(self.account("work", 40)), set())
        self.assertEqual(watch.observe({"event": "ready"}), set())
        self.assertEqual(watch.observe(self.account("work", 41)), {"work"})

    def test_an_event_this_build_does_not_know_is_ignored(self):
        watch = self.primed(self.account("work", 7))
        self.assertEqual(watch.observe({"event": "something-newer"}), set())
        self.assertEqual(watch.observe({}), set())


class Remembering(unittest.TestCase):
    """What the extension holds on to so it can refresh it."""

    def test_only_the_named_accounts_entries_come_back(self):
        shown = ext.Shown()
        shown.remember("work", "a.txt", "A")
        shown.remember("home", "b.txt", "B")
        self.assertEqual(shown.under("work"), ["A"])
        self.assertEqual(shown.under("home"), ["B"])
        self.assertEqual(shown.under("nothing"), [])

    def test_a_file_seen_again_is_held_once_with_the_newer_handle(self):
        shown = ext.Shown()
        shown.remember("work", "a.txt", "first")
        shown.remember("work", "a.txt", "second")
        self.assertEqual(shown.under("work"), ["second"])
        self.assertEqual(len(shown), 1)

    def test_the_registry_is_bounded_and_drops_the_oldest(self):
        # Files never says a file has gone, so an unbounded registry in a
        # process that lives as long as a login session is a leak with a
        # schedule.
        shown = ext.Shown(limit=3)
        for i in range(5):
            shown.remember("work", f"f{i}", i)
        self.assertEqual(len(shown), 3)
        self.assertEqual(shown.under("work"), [2, 3, 4])


class AgainstADaemon(unittest.TestCase):
    mount = dict(account="a", provider="onedrive", drive="primary", root="root", mount="/m/work")

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        status = {"accounts": [{"mount_path": "/m/work", "label": "work", "mounted": True}]}
        states = {
            f"dir/f{i}": {"path": f"dir/f{i}", "kind": "file", "pinned": None, "size": 1, "resident": 0}
            for i in range(450)
        }
        states["dir/kept"] = {"path": "dir/kept", "kind": "file", "pinned": "direct", "size": 1, "resident": 1}
        self.daemon = FakeDaemon(self.temp.name, status, states)

    def tearDown(self):
        self.daemon.close()
        self.temp.cleanup()

    def test_a_listing_is_asked_for_in_batches_of_the_daemons_ceiling(self):
        entries = [(f"dir/f{i}", None) for i in range(450)] + [("dir/kept", None), ("dir/gone", None)]
        found = ext.states_for("work", entries, self.mount, path=self.daemon.path)
        asked = [r for r in self.daemon.requests if r.startswith("paths-selected ")]
        self.assertEqual(len(asked), 3, "452 paths at 200 per request is three requests")
        for line in asked:
            self.assertLessEqual(len(json.loads(line.split(" ", 1)[1])["paths"]), ext.PATHS_PER_REQUEST)
        self.assertEqual(found["dir/kept"]["pinned"], "direct")
        self.assertEqual(found["dir/gone"]["refusal"], "no such path")
        self.assertEqual(len(found), 452)

    def test_the_mount_list_comes_from_status_and_is_cached(self):
        mounts = ext.Mounts(self.daemon.path)
        self.assertEqual(mounts.locate("/m/work/dir/f1"), ("work", "dir/f1"))
        self.assertEqual(mounts.locate("/m/work/dir/f2"), ("work", "dir/f2"))
        self.assertEqual(
            sum(1 for r in self.daemon.requests if r == "status"),
            1,
            "two lookups inside the TTL are one status request",
        )

    def test_a_daemon_that_refuses_draws_nothing_rather_than_raising(self):
        self.daemon.refuse = True
        found = ext.states_for("work", [("dir/f1", None)], self.mount, path=self.daemon.path)
        self.assertEqual(found, {})
        mounts = ext.Mounts(self.daemon.path)
        self.assertIsNone(mounts.locate("/m/work/dir/f1"))

    def test_no_daemon_at_all_is_the_same_as_a_refusing_one(self):
        missing = os.path.join(self.temp.name, "absent.sock")
        self.assertEqual(ext.states_for("work", [("a", None)], self.mount, path=missing), {})
        self.assertIsNone(ext.Mounts(missing).locate("/m/work/a"))


@unittest.skipIf(ext.Nautilus is None, "needs the Nautilus typelib")
class LettingGo(unittest.TestCase):
    """Nothing a finished exchange touched may wait for the garbage collector.

    A badge request carries the provider object Files handed over, and that is
    a reference on an object Files owns. Files 51 frees its list of those
    objects on the way out and only then shuts Python down; one that is
    released as late as that, by the collector's last pass, is unlinked from a
    list that is already gone, and Files segfaults on exit. So a callback that
    is finished must be released by its last reference, there and then: the
    collector is off for these.
    """

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        status = {"accounts": [{"mount_path": "/m/work", "label": "work", "mounted": True}]}
        self.daemon = FakeDaemon(self.temp.name, status, {})
        gc.collect()
        gc.disable()

    def tearDown(self):
        gc.enable()
        self.daemon.close()
        self.temp.cleanup()

    def _settle(self, done):
        context = ext.GLib.MainContext.default()
        deadline = time.monotonic() + 10
        while not done() and time.monotonic() < deadline:
            context.iteration(True)
        self.assertTrue(done(), "the exchange never finished")
        # The turns in which Gio lets go of the callbacks it was holding.
        for _ in range(20):
            while context.pending():
                context.iteration(False)
            time.sleep(0.005)

    def _held(self):
        class Held:
            """Stands for the provider object a badge request carries."""

        held = Held()
        return held, weakref.ref(held)

    def test_access_menu_releases_the_file_after_the_last_socket_reply(self):
        from unittest.mock import patch

        class Folder:
            def is_gone(self):
                return False

            def get_location(self):
                return ext.Gio.File.new_for_path("/m/work/team")

            def get_name(self):
                return "team"

        self.daemon.status["accounts"][0].update(provider="onedrive", account_id="a",
                                                  drive_id="primary", root_id="root")
        mounts = ext.Mounts()
        mounts.adopt(self.daemon.status)
        folder = Folder()
        alive = weakref.ref(folder)
        with patch.object(ext, "SOCKET", self.daemon.path), patch.object(ext, "Gtk") as gtk:
            item = ext.access_item(mounts, [(folder, "work", "team", True)])
            self.assertFalse(self.daemon.requests)
            item.activate()
            del item, folder
            dialog = gtk.AlertDialog.return_value
            self._settle(lambda: dialog.show.called)
            self.assertIn("Direct role: Read", dialog.set_detail.call_args.args[0])
            self.assertIn("Mount: Read-only", dialog.set_detail.call_args.args[0])
            self.assertEqual([r.split()[0] for r in self.daemon.requests], ["status", "item-access", "status"])
            self.assertIsNone(alive())

    def test_opening_in_the_browser_releases_the_file_and_reports_the_reason(self):
        from unittest.mock import patch

        self.daemon.status["accounts"][0].update(provider="onedrive", account_id="a",
                                                  drive_id="primary", root_id="root")
        with patch.object(ext, "SOCKET", self.daemon.path), patch.object(ext, "Gtk") as gtk, \
                patch.object(ext.Gio.AppInfo, "launch_default_for_uri", return_value=True) as launch:
            mounts = ext.Mounts()
            mounts.adopt(self.daemon.status)
            for page, opened, words in (
                    (dict(url="https://contoso.sharepoint.com/a%20b"), 1, None),
                    (dict(refusal="private detail", code="pending_upload"), 0, "not been uploaded"),
                    (dict(url="https://attacker.example.test/"), 0, "could not open")):
                with self.subTest(page=page):
                    self.daemon.page = page
                    launch.reset_mock()
                    gtk.reset_mock()
                    held, alive = self._held()
                    item = ext.browser_item(mounts, [(held, "work", "team", True)])
                    item.activate()
                    del item, held
                    self._settle(lambda: launch.called or gtk.AlertDialog.called)
                    self.assertIsNone(alive())
                    self.assertEqual(launch.call_count, opened)
                    if words:
                        self.assertIn(words, gtk.AlertDialog.call_args.kwargs["message"])
                        gtk.AlertDialog.return_value.show.assert_called_once()
            self.assertEqual([r.split()[0] for r in self.daemon.requests], ["capabilities"] + ["item-web-url"] * 3)

    def test_managing_sharing_releases_the_file_when_refused(self):
        from unittest.mock import patch

        self.daemon.status["accounts"][0].update(provider="onedrive", account_id="a",
                                                  drive_id="primary", root_id="root")
        self.daemon.sharing = dict(refusal="private detail", code="pending_upload")
        with patch.object(ext, "SOCKET", self.daemon.path), patch.object(ext, "Gtk") as gtk:
            mounts = ext.Mounts()
            mounts.adopt(self.daemon.status)
            held, alive = self._held()
            item = ext.sharing_item(mounts, [(held, "work", "team", True)])
            item.activate()
            del item, held
            self._settle(lambda: gtk.AlertDialog.called)
            self.assertIsNone(alive())
            self.assertIn("not been uploaded", gtk.AlertDialog.call_args.kwargs["message"])
            gtk.AlertDialog.return_value.show.assert_called_once()

    def test_an_answered_request_lets_go_of_what_its_callback_held(self):
        held, alive = self._held()
        replies = []

        def on_reply(reply, held=held):
            replies.append(reply)

        ext.request_async("status", None, on_reply, path=self.daemon.path)
        del held, on_reply
        self._settle(lambda: replies)
        self.assertEqual(replies[0]["accounts"][0]["label"], "work")
        self.assertIsNone(alive(), "a finished request kept its callback alive")

    def test_an_unanswered_request_lets_go_too(self):
        held, alive = self._held()
        replies = []

        def on_reply(reply, held=held):
            replies.append(reply)

        missing = os.path.join(self.temp.name, "absent.sock")
        ext.request_async("status", None, on_reply, path=missing)
        del held, on_reply
        self._settle(lambda: replies)
        self.assertEqual(replies, [None])
        self.assertIsNone(alive(), "a refused request kept its callback alive")

    def test_dropped_create_share_link_reply_surfaces_uncertainty(self):
        drop_sock = os.path.join(self.temp.name, "drop-create.sock")
        listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        listener.bind(drop_sock)
        listener.listen(2)
        self.addCleanup(listener.close)
        seen_lines = []

        def accept_and_drop():
            conn, _ = listener.accept()
            with conn:
                seen_lines.append(conn.recv(4096).decode("utf-8"))
                # Close without sending any reply bytes!

        t = threading.Thread(target=accept_and_drop, daemon=True)
        t.start()

        outcomes = []
        ext.request_mutation_async(
            "create-share-link",
            {"path": "Report.docx"},
            lambda reply: outcomes.append(reply),
            path=drop_sock,
        )
        self._settle(lambda: outcomes)
        t.join(timeout=2)
        self.assertTrue(seen_lines and seen_lines[0].startswith("create-share-link "))
        self.assertEqual(outcomes[0].get("code"), "uncertain")

        # Pre-connect failure (missing socket): zero bytes written -> None (not uncertain).
        pre_connect = []
        ext.request_mutation_async(
            "create-share-link",
            {"path": "Report.docx"},
            lambda reply: pre_connect.append(reply),
            path=os.path.join(self.temp.name, "missing-create.sock"),
        )
        self._settle(lambda: pre_connect)
        self.assertEqual(pre_connect, [None])

    def test_an_event_stream_that_ended_lets_go_of_its_callbacks(self):
        held, alive = self._held()
        events, ended = [], []

        def on_event(event, held=held):
            events.append(event)

        def on_end(held=held):
            ended.append(True)

        # The fake daemon answers one line and hangs up: one event, then the end.
        ext.subscribe_async(on_event, on_end, path=self.daemon.path)
        del held, on_event, on_end
        self._settle(lambda: ended)
        self.assertEqual(len(events), 1)
        self.assertIsNone(alive(), "an ended event stream kept its callbacks alive")

    @unittest.skipIf(ext.Nautilus is None, "requires Nautilus GI typelib")
    def test_nautilus_4_0_typelib_fallback_for_ubuntu_24_04(self):
        from unittest.mock import patch
        import gi

        real_require = gi.require_version
        seen = []

        def ubuntu_require(namespace, version):
            seen.append((namespace, version))
            if namespace == "Nautilus":
                if version == "4.1":
                    raise ValueError("Namespace Nautilus not available for version 4.1")
                if version == "4.0":
                    return None
            return real_require(namespace, version)

        with patch("gi.require_version", side_effect=ubuntu_require):
            reloaded = load()
        self.assertIsNotNone(reloaded.Nautilus, "Ubuntu 24.04 Nautilus 4.0 typelib must load")
        self.assertIn(("Nautilus", "4.0"), seen)


if __name__ == "__main__":
    if os.environ.get("CIRROVE_REQUIRE_NAUTILUS") == "1" and ext.Nautilus is None:
        sys.exit("Nautilus introspection is required for the Files action tests")
    unittest.main(verbosity=2)
