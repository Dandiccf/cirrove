#!/usr/bin/python3
"""Exercise the installed Folio commands with a synthetic Cirrove socket."""

import json
import os
from pathlib import Path
import socketserver
import subprocess
import sys
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[1]
ACCOUNT = {"account_id": "fixture", "label": "Test drive", "mount_path": "/fixtures/Cirrove Drive",
           "mounted": True, "state": "sign_in_required"}


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline().decode().strip()
        verb, _, raw = line.partition(" ")
        body = json.loads(raw) if raw else None
        self.server.requests.append((verb, body))
        if verb == "capabilities":
            reply = {"capabilities": self.server.capabilities}
        elif verb == "status":
            reply = {"protocol_version": 1, "accounts": self.server.accounts}
        elif verb == "paths-cached":
            reply = {"states": [{"path": path, **self.server.state} for path in body["paths"]]}
        elif verb in ("pin", "unpin"):
            reply = {"accepted": True}
        else:
            raise AssertionError(f"Unexpected control verb: {verb}")
        self.wfile.write(json.dumps(reply).encode() + b"\n")


class FolioPlugin(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="cirrove-folio-")
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.address = self.directory / "control.sock"
        self.server = socketserver.UnixStreamServer(str(self.address), Handler)
        self.server.accounts = [ACCOUNT]
        self.server.capabilities = {"paths-cached": 1}
        self.server.requests = []
        self.server.state = {"kind": "file", "item": "fictional-id", "can_pin": True,
                             "pinned": "inherited", "resident": 1, "size": 2}
        thread = threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.01})
        thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(self.server.shutdown)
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

    def test_sidebar_and_details_use_only_the_local_index(self):
        poll = self.hook(self.manifest["poll"]["command"])
        self.assertEqual(poll["items"], [{"id": "fixture", "name": "Test drive", "icon": "drive",
                                         "open": {"path": ACCOUNT["mount_path"]}, "subtitle": "Sign in again"}])
        details = self.manifest["details"]
        self.assertEqual(details["under"], [ACCOUNT["mount_path"] + "/"])
        self.assertEqual(self.hook(details["command"], ACCOUNT["mount_path"] + "/File with spaces"),
                         [["Cirrove availability", "Über einen Ordner für offline vorgemerkt · Download 50%"]])
        self.assertEqual(self.server.requests[-1], ("paths-cached", {"label": "Test drive", "paths": ["File with spaces"]}))
        self.server.state.update(kind="folder", pinned="direct")
        self.assertEqual(self.hook(details["command"], ACCOUNT["mount_path"] + "/folder"),
                         [["Cirrove availability", "Offline-Vormerkung für Ordner"]])
        self.server.capabilities.clear()
        self.assertEqual(self.hook(details["command"], ACCOUNT["mount_path"] + "/file"), [])
        self.assertEqual(self.hook(self.manifest["poll"]["command"]), {"items": [], "actions": []})
        self.assertNotIn("paths", [verb for verb, _ in self.server.requests])

    def test_pin_scope_and_inherited_pin(self):
        path = ACCOUNT["mount_path"] + "/child"
        self.assertTrue(all(action["single"] and action["under"] == [ACCOUNT["mount_path"] + "/"]
                            for action in self.manifest["actions"]))
        self.assertIn("error", self.action("unpin", path))
        self.assertIn("error", self.action("pin", ACCOUNT["mount_path"] + "-elsewhere/file"))
        self.assertIn("error", self.action("pin", ACCOUNT["mount_path"]))
        self.server.state.update(can_pin=False)
        self.assertIn("error", self.action("pin", path))
        self.assertTrue(all(verb not in {"pin", "unpin"} for verb, _ in self.server.requests))
        self.server.state.update(kind="folder", can_pin=True, pinned="direct")
        self.assertIn("notice", self.action("pin", path))
        self.assertEqual(self.server.requests[-1], ("pin", {"label": "Test drive", "path": "child", "recursive": True}))
        self.assertIn("notice", self.action("unpin", path))
        self.assertEqual(self.server.requests[-1], ("unpin", {"label": "Test drive", "path": "child", "recursive": False}))
        self.server.accounts = [{**ACCOUNT, "mounted": False}]
        self.assertIn("error", self.action("pin", path))

    def test_update_and_remove_preserve_user_edits(self):
        self.server.accounts = [{**ACCOUNT, "mount_path": "/fixtures/renamed"}]
        self.install()
        config = self.plugin / "manifest.json"
        self.assertEqual(json.loads(config.read_text())["details"]["under"], ["/fixtures/renamed/"])
        previous = config.read_bytes()
        config.write_bytes(previous + b"\n")
        self.assertNotEqual(self.install(check=False).returncode, 0)
        self.assertNotEqual(self.install("--remove", check=False).returncode, 0)
        self.assertEqual(config.read_bytes(), previous + b"\n")
        config.write_bytes(previous)
        self.install("--remove")
        self.assertFalse(self.plugin.exists())


if __name__ == "__main__":
    unittest.main()
