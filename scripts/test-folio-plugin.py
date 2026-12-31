#!/usr/bin/python3
"""Exercise the installed Folio commands with a synthetic Cirrove socket."""

import importlib.util
import json
import os
from pathlib import Path
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

from folio_test_socket import status_socket

ROOT = Path(__file__).resolve().parents[1]
ACCOUNT = {"account_id": "fixture", "label": "Test drive", "mount_path": "/fixtures/Cirrove Drive",
           "mounted": True, "state": "sign_in_required", "recovery_only": False,
           "provider": "onedrive", "drive_id": "drive", "root_id": "root"}
IDENTITY = {"label": "Test drive", "account": "fixture", "provider": "onedrive", "drive": "drive",
            "root": "root", "mount": ACCOUNT["mount_path"]}
MUTATIONS = {"pin", "unpin", "pin-selected", "unpin-selected"}


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline()
        self.server.line_sizes.append(len(line))
        verb, _, raw = line.decode().strip().partition(" ")
        body = json.loads(raw) if raw else None
        self.server.requests.append((verb, body))
        if verb == "capabilities":
            reply = {"capabilities": self.server.capabilities}
        elif verb == "status":
            reply = {"protocol_version": 1, "accounts": self.server.accounts}
        elif verb == "paths-cached-selected":
            reply = {"states": [{"path": path, **self.server.state} for path in body["paths"]]}
            if self.server.fail_batch and body["paths"][0].startswith("second"):
                reply = self.server.fail_batch
        elif verb == "item-web-url":
            reply = self.server.page
        elif verb == "item-sharing":
            reply = self.server.sharing_page
        elif verb in MUTATIONS:
            reply = self.server.response
        else:
            raise AssertionError(f"Unexpected control verb: {verb}")
        if delay := getattr(self.server, "delay", 0):
            time.sleep(delay)
        try:
            self.wfile.write(json.dumps(reply).encode() + b"\n")
        except BrokenPipeError:
            if not delay:
                raise


class SyntheticSocket(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="cirrove-folio-")
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.address = self.directory / "s"
        self.server = socketserver.UnixStreamServer(str(self.address), Handler)
        self.server.accounts = [ACCOUNT]
        self.server.capabilities = {"paths-cached-selected": 1}
        self.server.requests = []
        self.server.line_sizes = []
        self.server.fail_batch = None
        self.server.response = {"accepted": True}
        self.server.page = {"url": "https://contoso.sharepoint.com/a%20b"}
        self.server.sharing_page = {"item_name": "a b", "url": "https://1drv.ms/w/s!Share1"}
        self.server.state = {"kind": "file", "item": "fictional-id", "can_pin": True,
                             "pinned": "inherited", "resident": 1, "size": 2}
        thread = threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.01})
        thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(self.server.shutdown)


class FolioCommands(SyntheticSocket):
    """Run the source hooks against the synthetic socket without installing anything."""
    def setUp(self):
        super().setUp()
        spec = importlib.util.spec_from_file_location("cirrove_provider", ROOT / "packaging/strata/cirrove-provider.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with patch.dict(sys.modules, {"cirrove_provider": module}):
            spec = importlib.util.spec_from_file_location("folio", ROOT / "packaging/folio/cirrove-folio.py")
            self.folio = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(self.folio)
        self.client = module.Provider(str(self.address))

    def test_pending_journal_work_invalidates_places_and_details(self):
        drive = dict(ACCOUNT, state="ready")
        self.server.accounts = [drive]
        def poll():
            self.client.invalidate()
            return self.folio.run(self.client, "poll")
        original = poll()
        for key in ("pending_uploads", "pending_mutations"):
            with self.subTest(key=key):
                drive["activity"] = {key: 1}
                first = poll()
                self.assertEqual(first["places"][0]["status"], "syncing")
                self.assertEqual(first["places"][0]["tone"], "warning")
                self.assertNotEqual(first["state"], original["state"])
                drive["activity"][key] += 1
                self.assertNotEqual(first["state"], poll()["state"])
                drive["activity"] = None
                self.assertEqual(original, poll())

    def test_poll_status_priority_and_stable_invalidation(self):
        def poll():
            self.client.invalidate()
            return self.folio.run(self.client, "poll")
        drive = dict(ACCOUNT, state="ready", provider="ext.cirrove.s3")
        other = dict(ACCOUNT, account_id="second", label="Work", mount_path="/work",
                     provider="ext.cirrove.webdav", mounted=False)
        self.server.accounts = [drive, other]
        initial = poll()
        self.assertEqual(initial["places"][0], dict(path=drive["mount_path"], icon="cirrove.svg"))
        self.assertEqual(initial["items"][0]["subtitle"], "S3 Storage")
        self.assertEqual(initial["items"][1]["subtitle"], ["%1 · Sign-in required", "WebDAV"])
        self.server.accounts.reverse()
        self.assertEqual(initial, poll())
        drive["kept_generation"] = 4
        self.assertNotEqual(initial["state"], poll()["state"])
        drive["jobs"] = [{"state": "running"}]
        syncing = poll()
        self.assertEqual(syncing["places"][0]["tone"], "warning")
        self.assertEqual(syncing["items"][0]["subtitle"], ["%1 · Syncing", "S3 Storage"])
        drive["unconfirmed_changes"] = 1
        self.assertNotEqual(syncing["state"], poll()["state"])
        for field in ("stuck_changes", "failed_uploads", "save_refusal"):
            drive[field] = 1
            self.assertEqual(poll()["places"][0]["status"], "needs review")
            del drive[field]
        self.server.accounts = [other]
        self.assertEqual(poll()["actions"], [])
        self.server.accounts = []
        self.assertEqual(poll(), {"actions": []})

    def test_sync_progress_and_invalid_mount_do_not_leak_into_sidebar(self):
        job = {"state": "running", "bytes_done": 10, "name": "private"}
        self.server.accounts = [dict(ACCOUNT, state="ready", jobs=[job]),
                                dict(ACCOUNT, account_id="other", mounted=False, mount_path="/a/../b")]
        first = self.folio.run(self.client, "poll")
        self.assertNotIn("private", json.dumps(first))
        self.assertEqual(len(first["items"]), 1)
        job["bytes_done"] += 10
        self.client.invalidate()
        self.assertNotEqual(first["state"], self.folio.run(self.client, "poll")["state"])

    def test_long_path_batches_fit_the_socket_and_preserve_decoration_order(self):
        names = [f'{i:03}-' + ('ä雪"\\' * 30 if i % 2 else 'a' * 210) for i in range(200)]
        paths = [ACCOUNT["mount_path"] + "/" + name for name in names]
        result = self.client.handle(dict(version=1, id=1, method="query", paths=paths, background=False))
        self.assertLessEqual(max(self.server.line_sizes), 7680)
        batches = [body for verb, body in self.server.requests if verb == "paths-cached-selected"]
        self.assertGreater(len(batches), 1)
        self.assertTrue(all(batch["selection"] == IDENTITY for batch in batches))
        self.assertEqual([p for batch in batches for p in batch["paths"]], names)
        self.assertEqual([d["path"] for d in result["decorations"]], paths)

    def test_bad_later_batch_discards_only_its_account(self):
        self.server.accounts.append(dict(ACCOUNT, account_id="second", label="Other", mount_path="/other"))
        prefix = ACCOUNT["mount_path"] + "/"
        paths = [prefix + "first" + "雪" * 1600, "/other/valid", prefix + "second" + "雪" * 1600]
        for failure in ({"refusal": "unavailable"}, {"states": [{"path": "wrong"}]}, {"states": [None]}):
            with self.subTest(failure=failure):
                self.server.fail_batch = failure
                result = self.client.handle(dict(version=1, id=1, method="query", paths=paths, background=False))
                self.assertEqual(len(result["decorations"]), 1)
                self.assertEqual(result["decorations"][0]["path"], "/other/valid")

    def test_interleaved_accounts_keep_query_order(self):
        self.server.accounts.append(dict(ACCOUNT, account_id="second", label="Other", mount_path="/other"))
        paths = [ACCOUNT["mount_path"] + "/a", "/other/b", ACCOUNT["mount_path"] + "/c"]
        result = self.client.handle(dict(version=1, id=1, method="query", paths=paths, background=False))
        self.assertEqual([d["path"] for d in result["decorations"]], paths)

    def test_oversized_single_path_fails_closed_for_its_account(self):
        paths = [ACCOUNT["mount_path"] + "/" + name for name in ["valid", "雪" * 2600]]
        result = self.client.handle(dict(version=1, id=1, method="query", paths=paths, background=False))
        self.assertLessEqual(max(self.server.line_sizes), 7680)
        self.assertEqual(result["decorations"], [])

    def test_file_actions_bind_to_the_fresh_mount(self):
        path = ACCOUNT["mount_path"] + "/child"
        self.server.state.update(pinned="direct")
        for action in ("pin", "unpin"):
            self.server.accounts = [{**ACCOUNT, "drive_id": action + "-drive"}]
            self.assertIn("notice", self.folio.run(self.client, action, path))
            expected = {**IDENTITY, "drive": action + "-drive", "path": "child", "recursive": False}
            self.assertEqual(self.server.requests[-1], (action + "-selected", expected))

    def test_selected_requests_do_not_retry_an_unsupported_verb(self):
        self.server.state.update(kind="folder", pinned="direct")
        for provider in ("onedrive", "googledrive", "nextcloud", "dropbox", "icloud"):
            self.server.accounts = [{**ACCOUNT, "provider": provider}]
            for action in ("pin", "unpin"):
                self.server.requests.clear()
                self.server.response = {"refusal": "unsupported"}
                result = self.folio.run(self.client, action, ACCOUNT["mount_path"] + "/child")
                expected = {**IDENTITY, "provider": provider, "path": "child", "recursive": True}
                self.assertIn("error", result)
                self.assertEqual([(v, body) for v, body in self.server.requests if v in MUTATIONS],
                                 [(action + "-selected", expected)])

    def test_unsafe_scope_never_sends_an_offline_action(self):
        path = ACCOUNT["mount_path"] + "/child"
        self.server.state.update(pinned="direct")
        for rows in ([ACCOUNT, ACCOUNT], [{**ACCOUNT, "recovery_only": True}],
                     [{**ACCOUNT, "root_id": ""}], [{**ACCOUNT, "drive_id": None}],
                     [ACCOUNT, {**ACCOUNT, "account_id": "", "mount_path": path}]):
            self.server.accounts = rows
            for action in ("pin", "unpin"):
                self.assertIn("error", self.folio.run(self.client, action, path))
        self.assertFalse(any(v in MUTATIONS for v, _ in self.server.requests))

    def test_recovery_keeps_details_but_not_actions(self):
        self.server.accounts = [{**ACCOUNT, "recovery_only": True}]
        self.assertEqual(self.folio.run(self.client, "poll")["actions"], [])
        self.assertTrue(self.folio.run(self.client, "details", ACCOUNT["mount_path"] + "/child"))

    def test_browser_action_needs_the_capability_and_a_supported_mount(self):
        def poll():
            self.client.invalidate()  # Folio starts a new process for each poll.
            return self.folio.run(self.client, "poll")["actions"]
        self.assertEqual(poll(), ["pin", "unpin"])
        self.server.capabilities["item-web-url"] = 1
        for name in ("onedrive", "googledrive", "nextcloud", "dropbox", "ext.acme.cloud", "icloud"):
            self.server.accounts = [{**ACCOUNT, "provider": name}]
            self.assertEqual(poll(), ["pin", "unpin", "open-in-browser"], name)
        for account in ({**ACCOUNT, "provider": "ext.invalid"}, {**ACCOUNT, "recovery_only": True}, {**ACCOUNT, "mounted": False}):
            self.server.accounts = [account]
            self.assertNotIn("open-in-browser", poll())

    def test_open_in_browser_opens_only_a_verified_page(self):
        opened = []
        def open_item(path=ACCOUNT["mount_path"] + "/Q1 ü%20.docx", launch=lambda url: opened.append(url) or True):
            return self.folio.run(self.client, "open-in-browser", path, launch=launch)
        self.assertIn("error", open_item())
        self.server.capabilities["item-web-url"] = 1
        self.assertEqual(open_item(), {"notice": "Opened in the browser."})
        self.assertEqual(opened, ["https://contoso.sharepoint.com/a%20b"])
        self.assertEqual(self.server.requests[-1], ("item-web-url", {"selection": IDENTITY, "path": "Q1 ü%20.docx"}))
        # A file only this computer knows has no cached cloud state to consult.
        self.assertNotIn("paths-cached-selected", [verb for verb, _ in self.server.requests])
        self.assertIn("error", open_item(launch=lambda _: False))
        for page, words in (({"refusal": "private detail", "code": "pending_upload"}, "not been uploaded"),
                            ({"refusal": "private detail", "code": "sign_in_required"}, "could not open"),
                            ({"url": "https://attacker.example.test/a"}, "could not open"),
                            ({"url": "https://u@contoso.sharepoint.com/a"}, "could not open"), ([], "could not open")):
            self.server.page = page
            result = open_item()
            self.assertEqual(list(result), ["error"])
            self.assertIn(words, result["error"])
        self.assertEqual(len(opened), 1)
        self.server.requests.clear()
        self.assertIn("error", open_item("/elsewhere/file"))
        self.assertNotIn("item-web-url", [verb for verb, _ in self.server.requests])
        self.server.accounts = [{**ACCOUNT, "provider": "icloud"}]
        self.server.page = {"url": "https://www.icloud.com/iclouddrive"}
        self.assertIn("notice", open_item())
        self.server.accounts = [{**ACCOUNT, "provider": "ext.acme.cloud"}]
        self.server.page = {"url": "https://cloud.test/a", "server": "https://cloud.test"}
        self.assertIn("notice", open_item())
        self.server.page["server"] = "https://other.test"
        self.assertIn("error", open_item())

    def test_manage_sharing_polls_launches_dialog_and_falls_back_to_browser(self):
        def poll():
            self.client.invalidate()
            return self.folio.run(self.client, "poll")["actions"]
        self.assertNotIn("manage-sharing", poll())
        self.server.capabilities["item-sharing"] = 1
        for name in ("onedrive", "googledrive", "nextcloud", "dropbox", "ext.acme.cloud"):
            self.server.accounts = [{**ACCOUNT, "provider": name}]
            self.assertIn("manage-sharing", poll(), name)
        self.server.accounts = [{**ACCOUNT, "provider": "icloud"}]
        self.assertNotIn("manage-sharing", poll())
        self.server.accounts = [ACCOUNT]

        dialogs, opened = [], []
        path = ACCOUNT["mount_path"] + "/Q1 ü%20.docx"
        res = self.folio.run(
            self.client, "manage-sharing", path,
            launch=lambda url: opened.append(url) or True,
            launch_dialog=lambda addr, p: dialogs.append((addr, p)) or True,
        )
        self.assertEqual(res, {"notice": "Opened sharing options in Cirrove."})
        self.assertEqual(dialogs, [(str(self.address), path)])
        self.assertEqual(opened, [])

        # Fallback when headless or cirrove-desktop absent:
        res_fb = self.folio.run(
            self.client, "manage-sharing", path,
            launch=lambda url: opened.append(url) or True,
            launch_dialog=lambda _addr, _p: False,
        )
        self.assertEqual(res_fb, {"notice": "Opened sharing in the browser."})
        self.assertEqual(opened, ["https://1drv.ms/w/s!Share1"])
        self.assertEqual(self.server.requests[-1], ("item-sharing", {"selection": IDENTITY, "path": "Q1 ü%20.docx"}))

        self.server.sharing_page = {"url": "https://attacker.example.test/x"}
        bad = self.folio.run(
            self.client, "manage-sharing", path,
            launch=lambda url: opened.append(url) or True,
            launch_dialog=lambda _addr, _p: False,
        )
        self.assertIn("error", bad)
        self.assertEqual(len(opened), 1)


class FolioPlugin(SyntheticSocket):
    def setUp(self):
        super().setUp()
        self.plugin = self.directory / "folio/plugins/cirrove"
        self.install()
        self.manifest = json.loads((self.plugin / "manifest.json").read_text())
        self.server.requests.clear()

    def install(self, *args, check=True):
        return subprocess.run([sys.executable, str(ROOT / "scripts/install-folio.py"),
                               "--data-home", str(self.directory), "--socket", str(self.address), *args],
                              capture_output=True, check=check, timeout=5)

    def hook(self, command, *args):
        return json.loads(subprocess.check_output([*command, *args], cwd=self.plugin,
                                                  env={**os.environ, "FOLIO_LANGUAGE": "de"}, timeout=5))

    def action(self, action, path):
        return self.hook(next(item["command"] for item in self.manifest["actions"] if item["id"] == action), path)

    def test_details_shares_one_deadline_across_daemon_replies(self):
        self.server.delay = 0.75
        start = time.monotonic()
        result = self.hook(self.manifest["details"]["command"], ACCOUNT["mount_path"] + "/slow")
        self.assertLess(time.monotonic() - start, 1.7)
        self.assertEqual(result, [])
        self.assertEqual([verb for verb, _ in self.server.requests], ["capabilities", "status"])

    def test_sidebar_and_details_use_only_the_local_index(self):
        poll = self.hook(self.manifest["poll"]["command"])
        self.assertEqual(poll["actions"], ["pin", "unpin"])
        item, = poll["items"]
        self.assertEqual(item, dict(id="fixture", name="Test drive", icon="cirrove.svg",
                                    subtitle=["%1 · Sign-in required", "OneDrive"],
                                    details=[["Provider", "OneDrive"], ["Status", "Anmeldung erforderlich"],
                                             ["Folder", ACCOUNT["mount_path"]]],
                                    open={"path": ACCOUNT["mount_path"]}))
        self.assertEqual(poll["places"], [dict(path=ACCOUNT["mount_path"], icon="cirrove.svg",
                                               status="sign in", tone="error")])
        self.assertEqual(self.manifest["section"], {"title": "Cirrove", "rows": "all"})
        self.assertEqual(self.manifest["poll"]["every"], 10)
        self.assertNotIn("view", self.manifest)
        details = self.manifest["details"]
        self.assertEqual(details["under"], ["~/Cloud/", ACCOUNT["mount_path"] + "/"])
        self.assertEqual(self.hook(details["command"], ACCOUNT["mount_path"] + "/File with spaces"),
                         [["Cirrove availability", "Über einen Ordner für offline vorgemerkt · Download 50%"]])
        self.assertEqual(self.server.requests[-1], ("paths-cached-selected", {"selection": IDENTITY, "paths": ["File with spaces"]}))
        self.server.state.update(kind="folder", pinned="direct")
        self.assertEqual(self.hook(details["command"], ACCOUNT["mount_path"] + "/folder"),
                         [["Cirrove availability", "Offline-Vormerkung für Ordner"]])
        self.server.capabilities.clear()
        self.assertEqual(self.hook(details["command"], ACCOUNT["mount_path"] + "/file"), [])
        self.assertEqual(self.hook(self.manifest["poll"]["command"]), {"actions": []})
        self.assertNotIn("paths", [verb for verb, _ in self.server.requests])

    def test_pin_scope_and_inherited_pin(self):
        path = ACCOUNT["mount_path"] + "/child"
        self.assertTrue(all(action["single"] and action["under"] == ["~/Cloud/", ACCOUNT["mount_path"] + "/"]
                            for action in self.manifest["actions"]))
        self.assertIn("error", self.action("unpin", path))
        self.assertIn("error", self.action("pin", ACCOUNT["mount_path"] + "-elsewhere/file"))
        self.assertIn("error", self.action("pin", ACCOUNT["mount_path"]))
        self.server.state.update(can_pin=False)
        self.assertIn("error", self.action("pin", path))
        self.assertTrue(all(verb not in MUTATIONS for verb, _ in self.server.requests))
        self.server.state.update(kind="folder", can_pin=True, pinned="direct")
        self.assertIn("notice", self.action("pin", path))
        self.assertEqual(self.server.requests[-1], ("pin-selected", {**IDENTITY, "path": "child", "recursive": True}))
        self.assertIn("notice", self.action("unpin", path))
        self.assertEqual(self.server.requests[-1], ("unpin-selected", {**IDENTITY, "path": "child", "recursive": True}))
        self.server.accounts = [{**ACCOUNT, "mounted": False}]
        self.assertIn("error", self.action("pin", path))

    def test_installed_browser_action_is_translated_and_scoped(self):
        seen = self.directory / "seen"
        for name in ("gio", "xdg-open"):
            tool = self.directory / name
            tool.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" >> "{seen}"\n')
            tool.chmod(0o755)
        self.server.capabilities["item-web-url"] = 1
        entry, = [item for item in self.manifest["actions"] if item["id"] == "open-in-browser"]
        self.assertEqual((entry["label"], entry["single"]), ("Open in Browser", True))
        # Folio translates labels and replies through the plugin's own table.
        german = json.loads((ROOT / "packaging/folio/i18n/de.json").read_text())
        self.assertEqual(german["Open in Browser"], "Im Browser öffnen")
        with patch.dict(os.environ, PATH=f"{self.directory}:{os.environ['PATH']}"):
            self.assertEqual(self.action("open-in-browser", ACCOUNT["mount_path"] + "/a b"), {"notice": "Opened in the browser."})
            self.server.page = {"refusal": "private detail", "code": "pending_upload"}
            result = self.action("open-in-browser", ACCOUNT["mount_path"] + "/new")
        self.assertIn("noch nicht in die Cloud hochgeladen", german[result["error"]])
        for message in ("Opened in the browser.", "Cirrove could not open this item in the browser.",
                        "Cirrove cannot open items from this drive in the browser."):
            self.assertIn("Browser", german[message])
        self.assertEqual(seen.read_text().split(), ["open", "https://contoso.sharepoint.com/a%20b"])
        self.server.accounts = [ACCOUNT, {**ACCOUNT, "account_id": "photos", "label": "Photos", "provider": "icloud",
                                          "mount_path": "/fixtures/photos"}]
        self.install()
        scopes = {item["id"]: item["under"] for item in json.loads((self.plugin / "manifest.json").read_text())["actions"]}
        self.assertCountEqual(scopes["open-in-browser"], ["~/Cloud/", ACCOUNT["mount_path"] + "/", "/fixtures/photos/"])
        self.assertEqual(scopes["manage-sharing"], ["~/Cloud/", ACCOUNT["mount_path"] + "/"])
        self.assertEqual(len(scopes["pin"]), 3)
        self.server.accounts = self.server.accounts[1:]
        self.install()
        actions = json.loads((self.plugin / "manifest.json").read_text())["actions"]
        self.assertEqual(next(a for a in actions if a["id"] == "manage-sharing")["under"], ["~/Cloud/"])

    def test_installed_manage_sharing_action_is_translated_and_scoped(self):
        self.server.capabilities["item-sharing"] = 1
        entry, = [item for item in self.manifest["actions"] if item["id"] == "manage-sharing"]
        self.assertEqual((entry["label"], entry["single"]), ("Manage Sharing…", True))
        share, = [a for a in self.manifest["actions"] if a["id"] == "share-cirrove"]
        self.assertEqual(share, dict(entry, id="share-cirrove", menu="share"))
        self.assertEqual(self.hook(self.manifest["poll"]["command"])["actions"][-2:],
                         ["manage-sharing", "share-cirrove"])
        german = json.loads((ROOT / "packaging/folio/i18n/de.json").read_text())
        self.assertEqual(german["Manage Sharing…"], "Freigabe verwalten…")
        for msg in ("Opened sharing options in Cirrove.", "Opened sharing in the browser.",
                    "Cirrove could not open sharing for this item.",
                    "Cirrove cannot manage sharing for items on this drive.",
                    "The selected path is too long for a Cirrove sharing request.",
                    "Cirrove could not confirm whether the sharing link was created; check the item's sharing settings in the browser before trying again."):
            self.assertTrue(german.get(msg), msg)

    def test_catalogs_static_manifest_and_default_scope(self):
        self.server.accounts = [dict(ACCOUNT, mount_path=str(Path.home() / "Cloud/Work"))]
        self.install()
        manifest = json.loads((self.plugin / "manifest.json").read_text())
        static = json.loads((ROOT / "packaging/folio/manifest.json").read_text())
        for hook in [manifest["poll"], manifest["details"], *manifest["actions"]]:
            hook["command"].remove("--socket")
            hook["command"].remove(str(self.address))
            self.assertEqual(hook.get("under", ["~/Cloud/"]), ["~/Cloud/"])
        self.assertEqual(manifest, static)
        self.assertIn('viewBox="0 0 24 24"', (self.plugin / "cirrove.svg").read_text())
        catalogs = {p.stem: json.loads(p.read_text()) for p in (self.plugin / "i18n").glob("*.json")}
        self.assertEqual(set(catalogs), {"en", "de", "es", "fr", "pt-BR", "ja", "zh-CN"})
        for code, catalog in catalogs.items():
            self.assertEqual(set(catalog), set(catalogs["en"]))
            for key, text in catalog.items():
                self.assertTrue(text)
                self.assertEqual(key.count("%1"), text.count("%1"), (code, key))
            for key in ["Status", "sign in", "%1 · Syncing", "Kept offline",
                        *[entry["label"] for entry in manifest["actions"]]]:
                self.assertIn(key, catalog)
        self.server.accounts = []
        self.install()
        self.assertEqual(self.hook(self.manifest["poll"]["command"]), {"actions": []})

    def test_sync_keeps_verified_socket_and_refreshes_only_its_scopes(self):
        default = self.directory / "cirrove/control.sock"
        other = status_socket(self, default, "/default/B")
        self.server.accounts = [dict(ACCOUNT, mount_path="/custom/A")]
        env = dict(HOME=str(self.directory), XDG_RUNTIME_DIR=str(self.directory))
        def sync(*args):
            subprocess.run([sys.executable, ROOT / "scripts/install-folio.py",
                            "--data-home", self.directory, *args], env=env, check=True, timeout=5,
                           capture_output=True)
            return json.loads((self.plugin / "manifest.json").read_text())

        refreshed = sync()
        self.assertEqual(refreshed["details"]["under"], ["~/Cloud/", "/custom/A/"])
        self.assertEqual(refreshed["poll"]["command"][-3:], ["--socket", str(self.address), "poll"])
        self.address.unlink()
        self.assertEqual(sync(), refreshed)
        self.assertEqual(other.requests, [])
        changed = sync("--socket", default)
        self.assertEqual(changed["details"]["under"], ["~/Cloud/", "/default/B/"])
        self.assertEqual(changed["poll"]["command"][-3:], ["--socket", str(default), "poll"])

    def test_unmanaged_edits_stop_socket_access_and_absent_remove_creates_nothing(self):
        config = self.plugin / "manifest.json"
        config.write_bytes(config.read_bytes() + b"\n")
        self.assertNotEqual(self.install(check=False).returncode, 0)
        self.assertEqual(self.server.requests, [])
        absent = self.directory / "absent"
        self.install("--data-home", absent, "--remove")
        self.assertFalse(absent.exists())

    def test_runtime_socket_and_companion_refresh(self):
        # A fresh companion install resolves the session socket at invocation.
        self.install("--remove")
        runtime = self.directory / "runtime"
        (runtime / "cirrove").mkdir(parents=True)
        address = runtime / "cirrove/control.sock"
        address.symlink_to(self.address)
        binaries = self.directory / "bin"
        binaries.mkdir()
        env = dict(HOME=str(self.directory), XDG_DATA_HOME=str(self.directory),
                   XDG_RUNTIME_DIR=str(runtime), PATH=str(binaries))
        for tool in ("cirrove", "folio"):
            (binaries / tool).symlink_to("/usr/bin/true")
        helper = ROOT / "packaging/omarchy/io.github.dandiccf.cirrove/companion.py"
        self.server.accounts = [dict(ACCOUNT, mount_path="/custom/Work")]
        subprocess.run([sys.executable, helper, "probe", "--auto-folio"], env=env, check=True,
                       capture_output=True, timeout=5)
        manifest = json.loads((self.plugin / "manifest.json").read_text())
        self.assertEqual(manifest["details"]["under"], ["~/Cloud/", "/custom/Work/"])
        command = manifest["poll"]["command"]
        self.assertNotIn("--socket", command)
        def poll():
            return json.loads(subprocess.check_output(command, cwd=self.plugin, env=env, timeout=5))
        self.assertEqual(poll()["items"][0]["open"]["path"], "/custom/Work")
        address.unlink()
        self.assertEqual(poll(), {"actions": []})

    def test_unknown_files_and_linked_catalogs_are_preserved(self):
        extra = self.plugin / "i18n/local.json"
        extra.write_text("{}")
        self.assertNotEqual(self.install(check=False).returncode, 0)
        self.assertNotEqual(self.install("--remove", check=False).returncode, 0)
        self.assertEqual(extra.read_text(), "{}")
        extra.unlink()
        catalog = self.plugin / "i18n/de.json"
        saved = self.directory / "original"
        catalog.rename(saved)
        catalog.symlink_to(saved)
        self.assertNotEqual(self.install(check=False).returncode, 0)
        self.assertNotEqual(self.install("--remove", check=False).returncode, 0)
        self.assertTrue(catalog.is_symlink())

    def test_update_and_remove_preserve_user_edits(self):
        self.server.accounts = [{**ACCOUNT, "mount_path": "/fixtures/renamed"}]
        self.install()
        config = self.plugin / "manifest.json"
        self.assertEqual(json.loads(config.read_text())["details"]["under"], ["~/Cloud/", "/fixtures/renamed/"])
        previous = config.read_bytes()
        config.write_bytes(previous + b"\n")
        self.assertNotEqual(self.install(check=False).returncode, 0)
        self.assertNotEqual(self.install("--remove", check=False).returncode, 0)
        self.assertEqual(config.read_bytes(), previous + b"\n")
        config.write_bytes(previous)
        self.install("--remove")
        self.assertFalse(self.plugin.exists())

    def test_cached_only_revision_availability(self):
        subprocess.run(
            [sys.executable, str(ROOT / "packaging/folio/test_cached_only.py")],
            check=True,
            timeout=10,
        )


if __name__ == "__main__":
    unittest.main()
