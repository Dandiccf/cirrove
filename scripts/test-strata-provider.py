#!/usr/bin/python3
"""Behavioral protocol tests; no GTK, cloud credentials or real mount needed."""
import importlib.util
import json
import os
from pathlib import Path
import socket
import tempfile
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]

def load(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module

provider = load("provider", "packaging/strata/cirrove-provider.py")
installer = load("installer", "scripts/install-strata.py")

class Daemon:
    def __init__(self, path):
        self.path = str(path)
        self.accounts = [{"account_id": "one", "label": "Cloud", "mounted": True, "mount_path": "/cloud",
                          "provider": "onedrive", "drive_id": "drive", "root_id": "root", "recovery_only": False}]
        self.rows = {}
        self.requests = []
        self.capable = True
        self.browser = False
        self.sharing = False
        self.page = {"url": "https://contoso.sharepoint.com/a%20b"}
        self.sharing_reply = {"item_name": "file", "url": "https://contoso.sharepoint.com/a%20b"}
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(self.path)
        self.server.listen()
        self.server.settimeout(0.1)
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.run)
        self.thread.start()
    def run(self):
        while not self.stopped.is_set():
            try:
                client, _ = self.server.accept()
            except socket.timeout:
                continue
            with client:
                line = client.makefile("rb").readline()
                if len(line) > 8192:
                    continue
                verb, _, body = line.decode("utf-8").strip().partition(" ")
                body = json.loads(body) if body else None
                self.requests.append((verb, body))
                if verb == "capabilities":
                    reply = {"capabilities": {"paths-cached-selected": 1} if self.capable else {"paths-cached": 1}}
                    if self.browser:
                        reply["capabilities"]["item-web-url"] = 1
                    if self.sharing:
                        reply["capabilities"]["item-sharing"] = 1
                elif verb == "status":
                    reply = {"protocol_version": 1, "accounts": self.accounts}
                elif verb == "item-web-url":
                    reply = self.page
                elif verb == "item-sharing":
                    reply = self.sharing_reply
                elif verb == "paths-cached-selected":
                    reply = {"states": [dict(self.rows.get(p, {"refusal": "missing"}), path=p) for p in body["paths"]]}
                else:
                    reply = {"accepted": True}
                client.sendall(json.dumps(reply).encode())
    def close(self):
        self.stopped.set()
        self.thread.join(2)
        self.server.close()

class Protocol(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.daemon = Daemon(Path(self.temp.name) / "socket")
        self.emitted = []
        self.opened = []
        self.client = provider.Provider(self.daemon.path, self.emitted.append)
        self.client.launch = lambda url: self.opened.append(url) or True
        self.daemon.rows = {"file": self.state(), "folder": self.state(kind="folder"), "": self.state(kind="folder")}
    def tearDown(self):
        self.daemon.close()
        self.temp.cleanup()
    def state(self, **changes):
        return dict({"item": "id", "kind": "file", "size": 10, "resident": 0, "pinned": None, "can_pin": True}, **changes)
    def ask(self, method="menu", paths=None, **extra):
        return self.client.handle(dict(version=1, id=1, method=method, paths=paths or ["/cloud/file"], background=False, **extra))
    def ids(self, **kw):
        return [a["id"] for a in self.ask(**kw)["actions"]]
    def test_direct_inherited_and_mixed_pins(self):
        self.assertEqual(self.ids(), ["pin", "availability"])
        self.daemon.rows["file"]["pinned"] = "direct"
        self.assertEqual(self.ids(), ["unpin", "availability"])
        self.daemon.rows["file"]["pinned"] = "inherited"
        self.assertEqual(self.ids(), ["pin", "availability"])
        self.assertEqual(self.ids(paths=["/cloud/file", "/cloud/folder"]), ["pin", "availability"])
    def test_mixed_unrelated_missing_and_cross_account_selections_are_silent(self):
        for paths in [["/cloud/file", "/elsewhere"], ["/cloudish/file"], ["/cloud/missing"], ["/cloud/../file"]]:
            self.assertEqual(self.ids(paths=paths), [])
        self.daemon.accounts.append({"account_id": "two", "label": "Nested", "mounted": True, "mount_path": "/cloud/nested"})
        self.assertEqual(self.ids(paths=["/cloud/file", "/cloud/nested/file"]), [])
        self.assertEqual(provider.locate(self.daemon.accounts,"/cloud/nested/file")[0]["label"], "Nested")
    def test_badges_follow_bytes_and_pins_not_extensions(self):
        for pin, resident, expected in [(None, 10, None), ("direct", 2, "fetching"), ("inherited", 10, "kept")]:
            self.daemon.rows["file"] = self.state(pinned=pin,resident=resident)
            self.assertEqual(self.ask("query")["decorations"][0]["badge"], expected)
        self.daemon.rows["file"] = {"refusal":"unknown"}
        self.assertEqual(self.ask("query")["decorations"], [])
    def test_cached_capability_required_and_no_mutation_from_rendering(self):
        self.ask("query"); self.ask("menu")
        self.assertEqual(self.daemon.requests[-1][1], {"selection": {"label":"Cloud","account":"one","drive":"drive","provider":"onedrive","root":"root","mount":"/cloud"}, "paths":["file"]})
        self.assertTrue(all(v in ("capabilities","status","paths-cached-selected") for v,_ in self.daemon.requests))
        self.daemon.capable = False
        self.client.invalidate()
        self.assertEqual(self.ids(), [])
        self.assertNotIn("paths", [v for v,_ in self.daemon.requests])
    def test_activation_rechecks_state_and_preserves_literal_names(self):
        path = "quotes ' $(echo bad)\nü.txt"
        self.daemon.rows[path] = self.state()
        result = self.ask("activate", ["/cloud/" + path], action="pin")
        self.assertIn("accepted 1 of 1",result["message"])
        self.assertEqual(self.daemon.requests[-1], ("pin-selected", {"label":"Cloud","path":path,"recursive":False,
            "account":"one","drive":"drive","provider":"onedrive","root":"root","mount":"/cloud"}))
        self.daemon.rows[path]["pinned"] = "inherited"
        self.ask("activate", ["/cloud/" + path], action="unpin")
        self.assertFalse(any(v.startswith("unpin") for v, _ in self.daemon.requests))
    def test_selection_does_not_change_while_waiting_for_path_state(self):
        original = provider.exchange
        def during(address, verb, body=None, **options):
            result = original(address, verb, body, **options)
            if verb == "paths-cached-selected":
                self.daemon.accounts[0]["drive_id"] = "replacement"
            return result
        with patch.object(provider, "exchange", during):
            self.ask("activate", action="pin")
        self.assertEqual(self.daemon.requests[-1][0], "pin-selected")
        self.assertEqual(self.daemon.requests[-1][1]["drive"], "drive")
    def test_direct_unpin_uses_the_nested_mount_identity(self):
        self.daemon.accounts.append(dict(self.daemon.accounts[0], account_id="two", label="Nested",
                                        provider="icloud", mount_path="/cloud/nested"))
        self.daemon.rows["file"]["pinned"] = "direct"
        self.ask("activate", ["/cloud/nested/file"], action="unpin")
        self.assertEqual(self.daemon.requests[-1], ("unpin-selected", {"label": "Nested", "path": "file",
            "account": "two", "provider": "icloud", "drive": "drive", "root": "root",
            "mount": "/cloud/nested", "recursive": False}))
    def test_unsafe_mount_is_never_reinterpreted_as_its_parent(self):
        parent = self.daemon.accounts[0]
        child = dict(parent, account_id="two", label="Nested", mount_path="/cloud/nested")
        self.daemon.rows["nested/file"] = self.state()
        for field in ("account_id", "label", "provider", "drive_id", "root_id", "recovery_only", "mount_path", "mounted"):
            broken = child.copy()
            del broken[field]
            self.daemon.accounts = [parent, broken]
            self.assertNotIn("pin", self.ids(paths=["/cloud/nested/file"]), field)
            self.ask("activate", ["/cloud/nested/file"], action="pin")
        for field in ("label", "account_id", "mount_path"):
            self.daemon.accounts = [parent, child, dict(parent, **{field:child[field]})]
            self.assertNotIn("pin", self.ids(paths=["/cloud/nested/file"]), field)
        self.assertFalse(any(v.startswith("pin") for v, _ in self.daemon.requests))
    def test_mount_root_and_recovery_only_keep_availability(self):
        self.assertEqual(self.ids(paths=["/cloud"]), ["availability"])
        self.daemon.accounts[0]["recovery_only"] = True
        self.assertEqual(self.ids(), ["availability"])
        self.daemon.rows["file"]["pinned"] = "direct"
        self.assertEqual(self.ids(), ["availability"])
    def test_background_is_recursive_and_disappearance_clears_state(self):
        req = dict(version=1,id=8,method="activate",paths=["/cloud/folder"],background=True,action="pin")
        self.client.handle(req)
        self.assertEqual(self.daemon.requests[-1][1]["recursive"],True)
        self.daemon.accounts[0]["mounted"] = False
        self.client.invalidate()
        self.assertEqual(self.ask("query")["decorations"],[])
    def test_generation_change_during_reply_rejects_old_badge(self):
        original = provider.exchange
        def during(address, verb, body=None, **options):
            result = original(address, verb, body, **options)
            if verb == "paths-cached-selected": self.client.invalidate()
            return result
        with patch.object(provider,"exchange",during):
            self.assertEqual(self.ask("query")["decorations"],[])
    def test_selection_bound_and_daemon_absence_fail_closed(self):
        self.assertEqual(self.ids(paths=[f"/cloud/{i}" for i in range(201)]),[])
        self.client.address += "-missing"
        self.assertEqual(self.ids(),[])
    def test_one_supported_item_opens_its_verified_page(self):
        self.assertNotIn("open_in_browser", self.ids(), "the daemon does not advertise the lookup")
        self.daemon.browser = True
        self.assertNotIn("open_in_browser", self.ids(paths=["/cloud/file", "/cloud/folder"]))
        self.assertNotIn("open_in_browser", self.ids(paths=["/cloud/file", "/home/other"]))
        for name in ("onedrive", "googledrive", "nextcloud", "dropbox", "icloud", "ext.acme.cloud"):
            self.daemon.accounts[0]["provider"] = name
            self.assertIn("open_in_browser", self.ids(), name)
        self.daemon.accounts[0]["provider"] = "onedrive"
        self.assertIn("open_in_browser", self.ids(paths=["/cloud"]))
        self.assertFalse(any(verb == "item-web-url" for verb, _ in self.daemon.requests), "a menu asks no provider")
        reply = self.ask("activate", action="open_in_browser")
        self.assertEqual(reply["message"], "Opened in the browser.")
        self.assertEqual(self.opened, [self.daemon.page["url"]])
        self.assertEqual(self.daemon.requests[-1], ("item-web-url", {"path": "file", "selection": {
            "label": "Cloud", "account": "one", "provider": "onedrive", "drive": "drive",
            "root": "root", "mount": "/cloud"}}))
        for page, message in (
                ({"refusal": "private detail", "code": "pending_upload"}, provider.PENDING_UPLOAD),
                ({"refusal": "private detail", "code": "not_found"}, provider.NOT_OPENED),
                ({"url": "https://attacker.example.test/a"}, provider.NOT_OPENED), ({}, provider.NOT_OPENED)):
            self.daemon.page = page
            self.assertEqual(self.ask("activate", action="open_in_browser")["message"], message)
        self.assertEqual(len(self.opened), 1)
        self.daemon.accounts[0]["recovery_only"] = True
        self.assertNotIn("open_in_browser", self.ids())
    def test_browser_action_survives_directory_limit_badge_refusal(self):
        self.daemon.browser = True
        self.daemon.rows["big/Report.txt"] = {"refusal": "directory exceeds cached badge limit"}
        self.assertEqual(self.ids(paths=["/cloud/big/Report.txt"]), ["open_in_browser"])
        reply = self.ask("activate", paths=["/cloud/big/Report.txt"], action="open_in_browser")
        self.assertEqual(reply["message"], "Opened in the browser.")
        self.assertEqual(self.opened, [self.daemon.page["url"]])
        self.assertEqual(self.daemon.requests[-1], ("item-web-url", {"path": "big/Report.txt", "selection": {
            "label": "Cloud", "account": "one", "provider": "onedrive", "drive": "drive",
            "root": "root", "mount": "/cloud"}}))
    def test_browser_menu_and_activation_survive_badge_timeout(self):
        self.daemon.browser = True
        def stalled_badges(*_args, **_kwargs):
            raise socket.timeout("badge lookup timed out")
        with patch.object(provider, "cached_states", stalled_badges):
            self.assertEqual(self.ids(paths=["/cloud/file"]), ["open_in_browser"])
            reply = self.ask("activate", paths=["/cloud/file"], action="open_in_browser")
        self.assertEqual(reply["message"], "Opened in the browser.")
        self.assertEqual(self.opened, [self.daemon.page["url"]])
    def test_long_unicode_browser_requests_use_compact_utf8_within_daemon_limit(self):
        self.daemon.browser = True
        unicode_rel = "/".join(["äöüßÄÖÜ" * 4] * 56) + "/Präsentation.gslides"
        self.assertLessEqual(len(unicode_rel.split("/")), 128)
        self.assertGreater(len(unicode_rel.encode("utf-8")), 3200)
        self.assertLess(len(unicode_rel.encode("utf-8")), 3600)
        selection = provider.browser_identity(self.daemon.accounts[0])
        line = provider.request_line("item-web-url", {"selection": selection, "path": unicode_rel})
        self.assertLess(len(line), 8192, "UTF-8 path expanded past daemon 8 KiB control line limit")
        reply = self.ask("activate", paths=["/cloud/" + unicode_rel], action="open_in_browser")
        self.assertEqual(reply["message"], "Opened in the browser.")
        nautilus = load("nautilus_utf8", "packaging/nautilus/cirrove.py")
        nautilus_reply = nautilus.request("item-web-url", {"selection": selection, "path": unicode_rel}, path=self.daemon.path)
        self.assertEqual(nautilus_reply, self.daemon.page)
    def test_nextcloud_file_pages_require_a_bare_ascii_id(self):
        base = "https://cloud.example.test/nc/"
        for check in (provider.trusted_browser_url, provider.trusted_sharing_url):
            self.assertTrue(check(base + "apps/files/", "nextcloud", base))
            for route in ("index.php/f/", "f/"):
                self.assertTrue(check(base + route + "42", "nextcloud", base))
                for suffix in ("", "abc", "４２", "%34", "42/extra", "42?download", "42#section"):
                    with self.subTest(check=check.__name__, path=route + suffix):
                        self.assertFalse(check(base + route + suffix, "nextcloud", base))
        self.assertTrue(provider.trusted_sharing_url(base + "s/Tok1", "nextcloud", base))

    def test_only_the_providers_own_pages_are_trusted(self):
        nautilus = load("nautilus", "packaging/nautilus/cirrove.py")
        cloud = "https://cloud.example.test/base/"
        trusted = [("onedrive", "https://contoso.sharepoint.com/a%20b?web=1", None), ("onedrive", "https://1drv.ms/f/a", None),
                   ("onedrive", "https://onedrive.live.com/?id=1", None), ("googledrive", "https://drive.google.com/open?id=a", None),
                   ("googledrive", "https://docs.google.com/document/d/a", None), ("dropbox", "https://www.dropbox.com/home/a", None),
                   ("nextcloud", cloud + "f/42", cloud), ("nextcloud", "https://localhost:8443/f/42", "https://localhost:8443/")]
        refused = [("onedrive", value, None) for value in (
            None, 7, "", "http://contoso.sharepoint.com/a", "https://user@contoso.sharepoint.com/a",
            "https://contoso.sharepoint.com:8443/a", "https://contoso.sharepoint.com.attacker.example.test/a",
            "https://attacker.example.test/contoso.sharepoint.com/", "https://attacker.example.test?.sharepoint.com/a",
            "https://attacker.example.test#.sharepoint.com/a", "https://attacker.example.test\\.sharepoint.com/a",
            "https://.sharepoint.com/a", "https://sharepoint.com/a", "https://contoso.sharepoint.com",
            "https://contoso.sharepoint.com/a b", "https://contoso.sharepoint.com/a\n", "file:///etc/passwd",
            "javascript:alert(1)", "https://contoso.sharepoint.com/" + "a" * 2048)]
        refused += [("googledrive", "https://contoso.sharepoint.com/a", None), ("dropbox", "https://dropbox.com.example.test/a", None),
                    ("icloud", "https://www.icloud.com/a", None), ("nextcloud", cloud + "f/42", None),
                    ("nextcloud", cloud + "../f/42", cloud), ("nextcloud", cloud + "%2E%2e/f/42", cloud),
                    ("nextcloud", "https://cloud.example.test/based/f/42", cloud), ("nextcloud", "http://a.test/f/1", "http://a.test/"),
                    ("nextcloud", "https://cloud.example.test/base.evil/", "https://cloud.example.test/base")]
        for module in (provider, nautilus):
            for name, url, server in trusted:
                self.assertTrue(module.trusted_browser_url(url, name, server), (module.__name__, name, url))
            for name, url, server in refused:
                self.assertFalse(module.trusted_browser_url(url, name, server), (module.__name__, name, url))
    def test_plugin_origins_and_icloud_browser_only(self):
        origin = "https://cloud.test:8443"
        page = origin + "/a"
        for module in (provider, load("nautilus", "packaging/nautilus/cirrove.py")):
            icloud = "https://www.icloud.com/iclouddrive"
            self.assertTrue(module.trusted_browser_url(icloud, "icloud"))
            self.assertFalse(module.trusted_sharing_url(icloud, "icloud"))
            for check in (module.trusted_browser_url, module.trusted_sharing_url):
                self.assertTrue(check(page, "ext.acme.cloud", origin))
                for bad in ("ext.", "ext.acme", "ext.a-.b", "ext.Acme.xyz", "ext.a.b.c"):
                    self.assertFalse(check(page, bad, origin))
                for server in (None, "https://cloud.test", origin + "/", origin + "/a"):
                    self.assertFalse(check(page, "ext.acme.cloud", server))
                for bad in ("http://host", "https://user@host", "https://@host", "https://host:0",
                            "https://:8443", "https://[bad", "https://host:99999", "https://bad|host"):
                    self.assertFalse(check(bad + "/a", "ext.acme.cloud", bad))
        self.daemon.sharing = True
        self.daemon.accounts[0]["provider"] = "icloud"
        self.client.launch_dialog = lambda *_: self.fail("iCloud cannot launch the sharing dialog")
        self.ask("activate", action="manage_sharing")
        self.assertNotIn("item-sharing", [v for v, _ in self.daemon.requests])

    def test_the_launcher_falls_back_and_never_uses_a_shell(self):
        seen = Path(self.temp.name) / "seen"
        for name, code in (("gio", 1), ("xdg-open", 0)):
            tool = Path(self.temp.name) / name
            tool.write_text(f'#!/bin/sh\nprintf "%s|" {name} "$@" >> "{seen}"\nexit {code}\n')
            tool.chmod(0o755)
        with patch.dict(os.environ, PATH=self.temp.name):
            self.assertTrue(provider.launch_browser("https://a.test/$(id)"))
            (Path(self.temp.name) / "xdg-open").unlink()
            self.assertFalse(provider.launch_browser("https://a.test/b"))
        self.assertEqual(seen.read_text(), "gio|open|https://a.test/$(id)|xdg-open|https://a.test/$(id)|gio|open|https://a.test/b|")
    def test_unsupported_pin_keeps_availability_and_no_pin_action(self):
        self.daemon.rows["file"]["can_pin"] = False
        self.assertEqual(self.ids(),["availability"])

    def test_manage_sharing_launches_desktop_dialog_or_falls_back_to_verified_browser(self):
        self.assertNotIn("manage_sharing", self.ids())
        self.daemon.sharing = True
        self.assertNotIn("manage_sharing", self.ids(paths=["/cloud/file", "/cloud/folder"]))
        for name in ("onedrive", "googledrive", "nextcloud", "dropbox", "icloud", "ext.acme.cloud"):
            self.daemon.accounts[0]["provider"] = name
            self.assertEqual("manage_sharing" in self.ids(), name != "icloud", name)
        self.daemon.accounts[0]["provider"] = "onedrive"

        # Survives badge refusal and badge timeout without querying item-sharing on menu render.
        self.daemon.rows["big/Report.txt"] = {"refusal": "directory exceeds cached badge limit"}
        self.assertEqual(self.ids(paths=["/cloud/big/Report.txt"]), ["manage_sharing"])
        self.assertNotIn("item-sharing", [v for v, _ in self.daemon.requests])

        # Graphical display + cirrove-desktop spawns cirrove-desktop --socket <addr> --share <path>.
        dialogs = []
        self.client.launch_dialog = lambda addr, path: dialogs.append((addr, path)) or True
        reply = self.ask("activate", paths=["/cloud/file"], action="manage_sharing")
        self.assertIn("Cirrove", reply["message"])
        self.assertEqual(dialogs, [(self.daemon.path, "/cloud/file")])
        self.assertEqual(self.opened, [])

        # Headless / missing cirrove-desktop falls back to item-sharing + trusted_sharing_url + browser.
        self.client.launch_dialog = lambda _addr, _path: False
        reply = self.ask("activate", paths=["/cloud/file"], action="manage_sharing")
        self.assertEqual(reply["message"], "Opened sharing in the browser.")
        self.assertEqual(self.opened, ["https://contoso.sharepoint.com/a%20b"])
        self.assertEqual(self.daemon.requests[-1], ("item-sharing", {
            "path": "file",
            "selection": {"label": "Cloud", "account": "one", "provider": "onedrive",
                          "drive": "drive", "root": "root", "mount": "/cloud"}
        }))

        # Untrusted sharing URL or pending_upload is rejected safely.
        self.daemon.sharing_reply = {"url": "https://attacker.example.test/steal"}
        self.assertEqual(self.ask("activate", paths=["/cloud/file"], action="manage_sharing")["message"],
                         provider.NOT_SHARED)
        self.assertEqual(len(self.opened), 1)
        self.daemon.sharing_reply = {"refusal": "pending", "code": "pending_upload"}
        self.assertEqual(self.ask("activate", paths=["/cloud/file"], action="manage_sharing")["message"],
                         provider.PENDING_UPLOAD)
        # L1: oversized item-sharing request (> 8192 bytes) fails with an explicit message before opening socket.
        before_count = len(self.daemon.requests)
        huge_path = "/cloud/" + ("a" * 8200)
        self.assertIn("too long", provider.open_item_sharing_in_browser(
            self.daemon.path, self.daemon.accounts[0], "a" * 8200, launch=self.opened.append))
        self.assertEqual(len(self.daemon.requests), before_count)
        let_unused = huge_path
        del let_unused

class Installation(unittest.TestCase):
    def test_install_update_and_remove_only_owned_files(self):
        with tempfile.TemporaryDirectory() as root:
            config = Path(root) / "config"
            installer.install(config)
            target=config / "strata/providers/cirrove"
            self.assertTrue((target/"provider.json").exists())
            installer.install(config)
            (config/"strata/preferences.json").write_text("keep me")
            installer.install(config,remove=True)
            self.assertFalse(target.exists())
            self.assertEqual((config/"strata/preferences.json").read_text(),"keep me")
    def test_user_modified_or_symlink_installation_is_preserved(self):
        with tempfile.TemporaryDirectory() as root:
            config=Path(root)/"config"
            installer.install(config)
            target=config/"strata/providers/cirrove"
            (target/"cirrove-provider.py").write_text("modified")
            with self.assertRaises(ValueError): installer.install(config,remove=True)
            self.assertTrue(target.exists())
            other=Path(root)/"other";other.mkdir();(other/"strata").symlink_to(config/"strata")
            with self.assertRaises(ValueError): installer.install(other)
            with self.assertRaises(ValueError): installer.install(other,remove=True)

if __name__ == "__main__": unittest.main()
