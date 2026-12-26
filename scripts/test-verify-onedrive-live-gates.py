#!/usr/bin/env python3
"""Unit tests for scripts/verify-onedrive-1.0-live-gates.py.

Exercises the hard safety fence, Personal vs Business tenant classification,
baseline journal cleanliness checks, SHA-256 export/mount comparisons, and
strict zero-PII/zero-path/zero-UUID output redaction.
"""

from __future__ import annotations

import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import pwd
import socket
import stat
import tempfile
import threading
import unittest
from unittest import mock

SCRIPT_PATH = Path(__file__).resolve().parent / "verify-onedrive-1.0-live-gates.py"
SPEC = importlib.util.spec_from_file_location("verify_onedrive_live_gates", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

PERSONAL_TENANT = "9188040d-6c67-4c5b-b112-36a304b66dad"
BUSINESS_TENANT = "11111111-2222-4333-8444-555555555555"
ACCOUNT_ID = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
CRED_ID = "bbbbbbbb-cccc-4ddd-8eee-ffffffffffff"
CLIENT_ID = "cccccccc-dddd-4eee-8fff-000000000000"


def _disk_test_base() -> Path:
    env_tmp = os.environ.get("TMPDIR")
    if env_tmp and len(env_tmp.encode("utf-8")) <= 50 and Path(env_tmp).is_dir():
        try:
            if MODULE.detect_fstype(Path(env_tmp)).lower() not in MODULE.TMPFS_TYPES:
                return Path(env_tmp)
        except MODULE.SafetyFenceError:
            pass
    return Path("/var/tmp")


class MockControlSocket:
    """Bounded AF_UNIX mock control socket speaking Cirrove's single-line protocol."""

    def __init__(self, socket_path: Path, status_reply: dict, recent_reply: dict) -> None:
        self.socket_path = socket_path
        self.status_reply = status_reply
        self.recent_reply = recent_reply
        self._stop = threading.Event()
        self._server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            self._server.bind(str(socket_path))
            os.chmod(socket_path, 0o600)
            self._server.listen(8)
            self._server.settimeout(0.1)
        except BaseException:
            self._server.close()
            raise
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._thread.start()

    def _serve(self) -> None:
        while not self._stop.is_set():
            try:
                conn, _ = self._server.accept()
            except TimeoutError:
                continue
            except OSError:
                break
            with conn:
                conn.settimeout(2.0)
                line = b""
                while not line.endswith(b"\n") and len(line) < 8192:
                    chunk = conn.recv(1024)
                    if not chunk:
                        break
                    line += chunk
                text = line.decode("utf-8", errors="replace").strip()
                if text == "status":
                    payload = self.status_reply
                elif text.startswith("recent "):
                    payload = self.recent_reply
                else:
                    payload = {"refusal": "unsupported mock verb"}
                conn.sendall(json.dumps(payload).encode("utf-8"))

    def close(self) -> None:
        self._stop.set()
        try:
            self._server.close()
        except OSError:
            pass
        self._thread.join(timeout=2.0)
        if self.socket_path.exists():
            os.unlink(self.socket_path)


class VerifyOneDriveLiveGatesTests(unittest.TestCase):
    def setUp(self) -> None:
        base = _disk_test_base()
        self.root = Path(tempfile.mkdtemp(prefix="cirrove-m4-gate-test-", dir=str(base)))
        os.chmod(self.root, 0o700)
        self._created_files: list[Path] = []
        self._created_dirs: list[Path] = [self.root]
        self._sockets: list[MockControlSocket] = []

        self.state_dir = self._mkdir(self.root / "state", 0o700)
        self.runtime_dir = self._mkdir(self.root / "runtime", 0o700)
        self.mount_dir = self._mkdir(self.root / "mount", 0o700)
        self.refs_dir = self._mkdir(self.root / "refs", 0o700)
        self.bin_dir = self._mkdir(self.root / "bin", 0o700)
        self.socket_path = self.runtime_dir / "control.sock"

        self.cirrove_bin = self._write_file(
            self.bin_dir / "cirrove", b"#!/bin/sh\nexit 0\n", 0o700
        )
        self.cirroved_bin = self._write_file(
            self.bin_dir / "cirroved", b"#!/bin/sh\nexit 0\n", 0o700
        )

    def tearDown(self) -> None:
        for srv in self._sockets:
            srv.close()
        # Explicit non-recursive cleanup of known test files and empty directories only.
        for file_path in reversed(self._created_files):
            try:
                if file_path.exists() or file_path.is_symlink():
                    os.unlink(file_path)
            except OSError:
                pass
        for dir_path in reversed(self._created_dirs):
            try:
                if dir_path.exists():
                    os.rmdir(dir_path)
            except OSError:
                pass

    def _mkdir(self, path: Path, mode: int = 0o700) -> Path:
        path.mkdir(mode=mode)
        os.chmod(path, mode)
        self._created_dirs.append(path)
        return path

    def _write_file(self, path: Path, data: bytes, mode: int = 0o600) -> Path:
        path.write_bytes(data)
        os.chmod(path, mode)
        if path not in self._created_files:
            self._created_files.append(path)
        return path

    def _write_profile(
        self,
        *,
        tenant_id: str = PERSONAL_TENANT,
        drive_type: str = "personal",
        authority: str = "consumers",
        access: str = "read_write",
        writable_mount: bool = True,
        state: str = "ready",
        stuck_changes: int = 0,
        failed_uploads: int = 0,
        unconfirmed_changes: int = 0,
        recent_local: list | None = None,
        recent_failed: list | None = None,
    ) -> MockControlSocket:
        accounts_doc = {
            "version": 2,
            "accounts": [
                {
                    "id": ACCOUNT_ID,
                    "label": "isolated-trial",
                    "registration": {
                        "provider": "microsoft",
                        "client_id": CLIENT_ID,
                        "authority": authority,
                    },
                    "identity": {
                        "tenant_id": tenant_id,
                        "subject": "private-subject-value",
                        "username": "private.tester@example.invalid",
                        "graph_user_id": "private-graph-user",
                        "display_name": "Private Tester",
                    },
                    "credential_id": CRED_ID,
                    "access": access,
                    "drive": {
                        "id": "private-drive-id",
                        "name": "OneDrive Test",
                        "driveType": drive_type,
                        "webUrl": "https://onedrive.live.com/private",
                    },
                    "root_id": "root",
                    "mount_path": str(self.mount_dir),
                    "enabled": True,
                    "poll_seconds": 30,
                    "cache_bytes": 134217728,
                }
            ],
        }
        self._write_file(
            self.state_dir / "accounts.json",
            json.dumps(accounts_doc).encode("utf-8"),
            0o600,
        )
        status_doc = {
            "protocol_version": 1,
            "version": "0.5.1",
            "milestone": "1.0-rc",
            "indexed_feeds": 1,
            "indexed_items": 12,
            "active_mounts": 1,
            "restart_required": False,
            "accounts": [
                {
                    "account_id": ACCOUNT_ID,
                    "provider": "onedrive",
                    "drive_id": "private-drive-id",
                    "root_id": "root",
                    "enabled": True,
                    "label": "isolated-trial",
                    "account": "private.tester@example.invalid",
                    "tenant": tenant_id,
                    "drive": "OneDrive Test",
                    "mount_path": str(self.mount_dir),
                    "mounted": True,
                    "writable_mount": writable_mount,
                    "local_recovery": True,
                    "recovery_only": False,
                    "state": state,
                    "feeds": [{"collection": "private-drive-id", "state": "ready"}],
                    "stuck_changes": stuck_changes,
                    "failed_uploads": failed_uploads,
                    "unconfirmed_changes": unconfirmed_changes,
                    "save_refusal": None,
                    "jobs": [],
                    "indexed_feeds": 1,
                    "indexed_items": 12,
                }
            ],
        }
        recent_doc = {
            "remote": [],
            "local": recent_local if recent_local is not None else [],
            "stuck": [],
            "failed": recent_failed if recent_failed is not None else [],
            "refusal": None,
        }
        srv = MockControlSocket(self.socket_path, status_doc, recent_doc)
        self._sockets.append(srv)
        return srv

    def _run_cli(self, argv: list[str]) -> tuple[int, str, str]:
        stdout = io.StringIO()
        stderr = io.StringIO()
        with (
            mock.patch.dict(
                os.environ,
                {
                    "TMPDIR": str(_disk_test_base()),
                    "SQLITE_TMPDIR": str(_disk_test_base()),
                },
                clear=False,
            ),
            mock.patch("sys.stdout", stdout),
            mock.patch("sys.stderr", stderr),
        ):
            code = MODULE.main(argv)
        return code, stdout.getvalue(), stderr.getvalue()

    def test_hard_safety_fence_blocks_production_and_enclosing_and_tmpfs_paths(self) -> None:
        uid = os.getuid()
        pw_home = Path(pwd.getpwuid(uid).pw_dir)
        forbidden_candidates = [
            pw_home / ".local/state/cirrove",
            pw_home / ".local/state/cirrove/nested",
            pw_home / ".local/state",
            pw_home,
            Path("/"),
            pw_home / ".config/cirrove",
            pw_home / "Cloud/Cirrove-OneDrive",
            pw_home / "Cloud/Cirrove-OneDrive/Trial",
            pw_home / "Cloud",
            Path(f"/run/user/{uid}/cirrove"),
            Path(f"/run/user/{uid}/cirrove/control.sock"),
            Path(f"/run/user/{uid}"),
            Path("/tmp/cirrove-trial"),
            Path("/dev/shm/cirrove-trial"),
        ]
        for bad in forbidden_candidates:
            with self.subTest(role="state-dir", bad=str(bad)):
                with self.assertRaises(MODULE.SafetyFenceError):
                    MODULE.enforce_trial_fence(bad, self.socket_path, self.mount_dir)
            with self.subTest(role="socket", bad=str(bad)):
                with self.assertRaises(MODULE.SafetyFenceError):
                    MODULE.enforce_trial_fence(self.state_dir, bad, self.mount_dir)
            with self.subTest(role="mount-path", bad=str(bad)):
                with self.assertRaises(MODULE.SafetyFenceError):
                    MODULE.enforce_trial_fence(self.state_dir, self.socket_path, bad)

    def test_hard_safety_fence_blocks_symlinks_and_overlapping_trial_paths(self) -> None:
        uid = os.getuid()
        pw_home = Path(pwd.getpwuid(uid).pw_dir)
        link = self.root / "symlink-escape"
        os.symlink(pw_home / ".local/state/cirrove", link)
        self._created_files.append(link)
        with self.assertRaises(MODULE.SafetyFenceError):
            MODULE.enforce_trial_fence(link, self.socket_path, self.mount_dir)

        # Overlapping state_dir and mount_path must be rejected.
        nested_mount = self._mkdir(self.state_dir / "nested-mount", 0o700)
        with self.assertRaises(MODULE.SafetyFenceError):
            MODULE.enforce_trial_fence(self.state_dir, self.socket_path, nested_mount)

        # TMPDIR on tmpfs must be rejected.
        with mock.patch.dict(os.environ, {"TMPDIR": "/tmp"}, clear=False):
            with mock.patch.object(
                MODULE,
                "detect_fstype",
                side_effect=lambda p: "tmpfs" if str(p).startswith("/tmp") else "btrfs",
            ):
                with self.assertRaises(MODULE.SafetyFenceError):
                    MODULE.enforce_trial_fence(self.state_dir, self.socket_path, self.mount_dir)

    def test_preflight_personal_gate_succeeds_and_redacts_all_identifiers(self) -> None:
        self._write_profile()
        code, out, err = self._run_cli(
            [
                "preflight",
                "--gate",
                "personal",
                "--state-dir",
                str(self.state_dir),
                "--socket",
                str(self.socket_path),
                "--mount-path",
                str(self.mount_dir),
                "--cirrove-bin",
                str(self.cirrove_bin),
                "--cirroved-bin",
                str(self.cirroved_bin),
            ]
        )
        self.assertEqual(code, 0, err)
        report = json.loads(out)
        self.assertTrue(report["preflight_passed"])
        self.assertEqual(
            report["selected_account"]["account_class"], "microsoft_personal_consumers"
        )
        self.assertTrue(report["selected_account"]["consumers_tenant"])
        self.assertEqual(report["selected_account"]["drive_type"], "personal")
        self.assertTrue(report["journal_baseline"]["clean_baseline"])
        self.assertEqual(
            report["binaries"]["cirrove_sha256"],
            hashlib.sha256(self.cirrove_bin.read_bytes()).hexdigest(),
        )
        # Ensure zero sensitive identifiers appear anywhere in the serialized output.
        for forbidden in (
            PERSONAL_TENANT,
            ACCOUNT_ID,
            CRED_ID,
            CLIENT_ID,
            "private.tester@example.invalid",
            "private-drive-id",
            "isolated-trial",
            str(self.root),
            "https://",
        ):
            self.assertNotIn(forbidden, out)

    def test_preflight_enforces_gate_class_and_clean_journal(self) -> None:
        # Business profile must be rejected for `--gate personal` but accepted for
        # `denied-root` (including `linked_updates_unavailable`) and `effective-permissions`.
        srv = self._write_profile(
            tenant_id=BUSINESS_TENANT,
            drive_type="business",
            authority="organizations",
            state="linked_updates_unavailable",
        )
        code, _, err = self._run_cli(
            [
                "preflight",
                "--gate",
                "personal",
                "--state-dir",
                str(self.state_dir),
                "--socket",
                str(self.socket_path),
                "--mount-path",
                str(self.mount_dir),
            ]
        )
        self.assertEqual(code, 1)
        self.assertIn("consumers", err)

        code, out, err = self._run_cli(
            [
                "preflight",
                "--gate",
                "denied-root",
                "--state-dir",
                str(self.state_dir),
                "--socket",
                str(self.socket_path),
                "--mount-path",
                str(self.mount_dir),
            ]
        )
        self.assertEqual(code, 0, err)
        self.assertEqual(
            json.loads(out)["selected_account"]["account_class"],
            "microsoft_work_or_school",
        )
        srv.close()

        # Dirty baseline journal (failed_uploads=1) must fail preflight.
        self._write_profile(failed_uploads=1)
        code, _, err = self._run_cli(
            [
                "preflight",
                "--gate",
                "personal",
                "--state-dir",
                str(self.state_dir),
                "--socket",
                str(self.socket_path),
                "--mount-path",
                str(self.mount_dir),
            ]
        )
        self.assertEqual(code, 1)
        self.assertIn("baseline journal is not clean", err)

    def test_check_exports_verifies_same_size_digests_and_emits_redacted_skeleton(self) -> None:
        self._write_profile()
        baseline_bytes = b"personal-live-trial-same-size:baseline-payload!\n"
        edit_a_bytes = b"personal-live-trial-same-size:local-edit-a-dat!\n"
        edit_b_bytes = b"personal-live-trial-same-size:cloud-edit-b-dat!\n"
        self.assertEqual(len(baseline_bytes), len(edit_a_bytes))
        self.assertEqual(len(edit_a_bytes), len(edit_b_bytes))

        baseline = self._write_file(self.refs_dir / "baseline.txt", baseline_bytes)
        edit_a = self._write_file(self.refs_dir / "edit_a.txt", edit_a_bytes)
        edit_b = self._write_file(self.refs_dir / "edit_b.txt", edit_b_bytes)
        exported = self._write_file(self.refs_dir / "exported.txt", edit_a_bytes)
        mounted_orig = self._write_file(self.mount_dir / "Report.txt", edit_b_bytes)
        mounted_copy = self._write_file(
            self.mount_dir / "Report (conflicted copy 2026-12-26).txt", edit_a_bytes
        )
        out_json = self.refs_dir / "personal-live-skeleton.json"
        self._created_files.append(out_json)

        code, _, err = self._run_cli(
            [
                "check-exports",
                "--gate",
                "personal",
                "--state-dir",
                str(self.state_dir),
                "--socket",
                str(self.socket_path),
                "--mount-path",
                str(self.mount_dir),
                "--baseline",
                str(baseline),
                "--edit-a",
                str(edit_a),
                "--edit-b",
                str(edit_b),
                "--exported-save",
                str(exported),
                "--mounted-original",
                str(mounted_orig),
                "--mounted-conflict-copy",
                str(mounted_copy),
                "--cirrove-bin",
                str(self.cirrove_bin),
                "--cirroved-bin",
                str(self.cirroved_bin),
                "--recorded-on",
                "2026-12-26",
                "--output",
                str(out_json),
            ]
        )
        self.assertEqual(code, 0, err)
        st = out_json.lstat()
        self.assertEqual(stat.S_IMODE(st.st_mode), 0o600)
        raw = out_json.read_text(encoding="utf-8")
        doc = json.loads(raw)
        self.assertTrue(doc["assertions"]["equal_byte_length_across_versions"])
        self.assertTrue(doc["assertions"]["exported_save_matches_edit_a"])
        self.assertTrue(doc["assertions"]["mounted_original_matches_edit_b"])
        self.assertTrue(doc["assertions"]["mounted_conflict_copy_matches_edit_a"])
        self.assertTrue(doc["post_trial_service_health"]["journal_settled"])

        for forbidden in (
            PERSONAL_TENANT,
            ACCOUNT_ID,
            "Report.txt",
            str(self.root),
            "private.tester@example.invalid",
        ):
            self.assertNotIn(forbidden, raw)

        # Corrupting the conflict copy or placing exported_save inside mount_dir must fail.
        self._write_file(mounted_copy, baseline_bytes)
        code, _, err = self._run_cli(
            [
                "check-exports",
                "--state-dir",
                str(self.state_dir),
                "--socket",
                str(self.socket_path),
                "--mount-path",
                str(self.mount_dir),
                "--baseline",
                str(baseline),
                "--edit-a",
                str(edit_a),
                "--edit-b",
                str(edit_b),
                "--exported-save",
                str(exported),
                "--mounted-original",
                str(mounted_orig),
                "--mounted-conflict-copy",
                str(mounted_copy),
            ]
        )
        self.assertEqual(code, 1)
        self.assertIn("mounted conflict copy does not match", err)

        self._write_file(mounted_copy, edit_a_bytes)
        in_mount_export = self._write_file(self.mount_dir / "bad-export.txt", edit_a_bytes)
        code, _, err = self._run_cli(
            [
                "check-exports",
                "--state-dir",
                str(self.state_dir),
                "--socket",
                str(self.socket_path),
                "--mount-path",
                str(self.mount_dir),
                "--baseline",
                str(baseline),
                "--edit-a",
                str(edit_a),
                "--edit-b",
                str(edit_b),
                "--exported-save",
                str(in_mount_export),
                "--mounted-original",
                str(mounted_orig),
                "--mounted-conflict-copy",
                str(mounted_copy),
            ]
        )
        self.assertEqual(code, 1)
        self.assertIn("outside --state-dir and --mount-path", err)


if __name__ == "__main__":
    unittest.main()
