#!/usr/bin/env python3
"""Safety-fenced preflight and redacted evidence helper for OneDrive 1.0 M4 live gates.

Supports the three remaining Milestone 4 live Microsoft observations
(`personal`, `denied-root`, `effective-permissions`) on an isolated test profile.

Hard safety invariants:
- Refuses to run if `--state-dir`, `--socket`, `--mount-path`, or any file argument
  resolves inside or encloses `~/.local/state/cirrove`, `~/.config/cirrove`,
  `~/Cloud/Cirrove-OneDrive`, `/run/user/<uid>/cirrove`, or `tmpfs` (`/tmp`, `/dev/shm`).
- Performs read-only local/socket inspection only; never mutates cloud data, restarts
  services, or reads keyring secrets.
- Emits strictly redacted JSON containing zero paths, account IDs, tenant UUIDs,
  operation UUIDs, emails, tokens, URLs, or provider bodies.
"""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import pwd
import re
import socket
import stat
import subprocess
import sys
from typing import Any

PERSONAL_TENANT = "9188040d-6c67-4c5b-b112-36a304b66dad"
GATES = ("personal", "denied-root", "effective-permissions")
TMPFS_TYPES = frozenset({"tmpfs", "ramfs", "devtmpfs"})
MAX_SOCKET_REPLY_BYTES = 1024 * 1024
MAX_JSON_FILE_BYTES = 1024 * 1024
MAX_BINARY_BYTES = 256 * 1024 * 1024
MAX_PAYLOAD_BYTES = 64 * 1024 * 1024

UUID_RE = re.compile(
    r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"
)
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
CONFLICT_COPY_RE = re.compile(r" \(conflicted copy \d{4}-\d{2}-\d{2}\)(?:\.[^./]+)?$")
DATE_ONLY_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")


class SafetyFenceError(Exception):
    """Raised when a path, environment, or live-gate invariant fails verification."""


def _authoritative_uid_and_homes() -> tuple[int, list[Path]]:
    uid = os.getuid()
    homes: list[Path] = []
    pw_home = Path(pwd.getpwuid(uid).pw_dir)
    homes.append(pw_home)
    env_home = os.environ.get("HOME")
    if env_home:
        candidate = Path(env_home)
        if candidate.is_absolute() and candidate not in homes:
            homes.append(candidate)
    return uid, homes


def _protected_roots() -> list[tuple[str, Path]]:
    uid, homes = _authoritative_uid_and_homes()
    roots: list[tuple[str, Path]] = []
    for home in homes:
        roots.extend(
            [
                ("production state directory", home / ".local/state/cirrove"),
                ("production config directory", home / ".config/cirrove"),
                ("production OneDrive mount", home / "Cloud/Cirrove-OneDrive"),
            ]
        )
    xdg_state = os.environ.get("XDG_STATE_HOME")
    if xdg_state and Path(xdg_state).is_absolute():
        roots.append(("XDG state directory", Path(xdg_state) / "cirrove"))
    xdg_config = os.environ.get("XDG_CONFIG_HOME")
    if xdg_config and Path(xdg_config).is_absolute():
        roots.append(("XDG config directory", Path(xdg_config) / "cirrove"))
    roots.append(("user runtime Cirrove directory", Path(f"/run/user/{uid}/cirrove")))
    xdg_runtime = os.environ.get("XDG_RUNTIME_DIR")
    if xdg_runtime and Path(xdg_runtime).is_absolute():
        roots.append(("XDG runtime Cirrove directory", Path(xdg_runtime) / "cirrove"))
    roots.extend(
        [
            ("tmpfs /tmp directory", Path("/tmp")),
            ("tmpfs /dev/shm directory", Path("/dev/shm")),
        ]
    )
    deduped: list[tuple[str, Path]] = []
    seen: set[Path] = set()
    for label, root in roots:
        for variant in (Path(os.path.normpath(str(root))), root.resolve(strict=False)):
            if variant not in seen:
                seen.add(variant)
                deduped.append((label, variant))
    return deduped


def _clean_absolute_path(raw: Path, role: str) -> Path:
    text = str(raw)
    if not text or "\x00" in text or not raw.is_absolute():
        raise SafetyFenceError(f"{role} must be a clean absolute path")
    parts = Path(text).parts
    if any(part in {".", ".."} for part in parts):
        raise SafetyFenceError(f"{role} must not contain '.' or '..' traversal segments")
    return Path(text)


def _check_no_symlink_ancestry(path: Path, role: str, allow_leaf_regular: bool = True) -> None:
    chain = [path, *path.parents]
    for candidate in reversed(chain):
        try:
            st = candidate.lstat()
        except FileNotFoundError:
            continue
        except OSError as exc:
            raise SafetyFenceError(f"{role} ancestry could not be inspected safely") from exc
        if stat.S_ISLNK(st.st_mode):
            raise SafetyFenceError(f"{role} must not traverse or target a symbolic link")
        if candidate == path and not allow_leaf_regular and not stat.S_ISDIR(st.st_mode):
            raise SafetyFenceError(f"{role} must be a real directory")


def _paths_overlap(a: Path, b: Path) -> bool:
    return a == b or b in a.parents or a in b.parents


def _existing_probe_target(path: Path) -> Path:
    current = path
    while True:
        try:
            current.lstat()
            return current
        except FileNotFoundError:
            if current.parent == current:
                return current
            current = current.parent


def detect_fstype(path: Path) -> str:
    """Return the backing filesystem type for `path` (or its nearest existing ancestor)."""
    probe = _existing_probe_target(path)
    try:
        result = subprocess.run(
            ["findmnt", "-no", "FSTYPE", "-T", str(probe)],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise SafetyFenceError("findmnt filesystem check could not be completed") from exc
    lines = [line.strip() for line in result.stdout.splitlines() if line.strip()]
    if result.returncode != 0 or not lines:
        raise SafetyFenceError("backing filesystem type could not be determined")
    return lines[-1]


def _enforce_protected_fence(path: Path, role: str) -> Path:
    clean = _clean_absolute_path(path, role)
    _check_no_symlink_ancestry(clean, role)
    resolved = clean.resolve(strict=False)
    for label, protected in _protected_roots():
        if _paths_overlap(clean, protected) or _paths_overlap(resolved, protected):
            raise SafetyFenceError(
                f"safety fence refused {role}: overlaps or encloses {label}"
            )
    return resolved


def _enforce_disk_backed(path: Path, role: str, allow_cirrove_fuse_leaf: bool = False) -> str:
    fstype = detect_fstype(path)
    lower = fstype.lower()
    if lower in TMPFS_TYPES:
        raise SafetyFenceError(f"safety fence refused {role}: backed by tmpfs ({fstype})")
    if lower.startswith("fuse"):
        if allow_cirrove_fuse_leaf and lower == "fuse.cirrove":
            parent_fs = detect_fstype(path.parent)
            if parent_fs.lower() in TMPFS_TYPES or parent_fs.lower().startswith("fuse"):
                raise SafetyFenceError(
                    f"safety fence refused {role}: mount parent is not disk-backed ({parent_fs})"
                )
            return fstype
        raise SafetyFenceError(
            f"safety fence refused {role}: resides on a FUSE mount ({fstype})"
        )
    return fstype


def enforce_trial_fence(
    state_dir: Path,
    socket_path: Path,
    mount_path: Path,
    require_btrfs: bool = False,
) -> dict[str, str]:
    """Validate isolation and disk-backed filesystems for `--state-dir`, `--socket`, `--mount-path`."""
    clean_state = _enforce_protected_fence(state_dir, "--state-dir")
    clean_socket = _enforce_protected_fence(socket_path, "--socket")
    clean_mount = _enforce_protected_fence(mount_path, "--mount-path")

    if _paths_overlap(clean_state, clean_mount):
        raise SafetyFenceError("safety fence refused: --state-dir and --mount-path must be disjoint")
    if _paths_overlap(clean_socket, clean_mount):
        raise SafetyFenceError("safety fence refused: --socket and --mount-path must be disjoint")
    if clean_socket == clean_state or clean_socket in clean_state.parents:
        raise SafetyFenceError("safety fence refused: --socket must not enclose --state-dir")

    for env_name in ("TMPDIR", "SQLITE_TMPDIR"):
        raw_env = os.environ.get(env_name)
        if raw_env:
            env_path = _clean_absolute_path(Path(raw_env), env_name)
            env_fs = detect_fstype(env_path)
            if env_fs.lower() in TMPFS_TYPES:
                raise SafetyFenceError(
                    f"safety fence refused {env_name}: must not point to tmpfs ({env_fs})"
                )

    state_fs = _enforce_disk_backed(clean_state, "--state-dir", allow_cirrove_fuse_leaf=False)
    socket_fs = _enforce_disk_backed(clean_socket.parent, "--socket", allow_cirrove_fuse_leaf=False)
    mount_fs = _enforce_disk_backed(clean_mount, "--mount-path", allow_cirrove_fuse_leaf=True)
    mount_parent_fs = _enforce_disk_backed(
        clean_mount.parent, "--mount-path parent", allow_cirrove_fuse_leaf=False
    )

    if require_btrfs:
        for role, fs in (
            ("--state-dir", state_fs),
            ("--socket", socket_fs),
            ("--mount-path parent", mount_parent_fs),
        ):
            if fs != "btrfs":
                raise SafetyFenceError(f"{role} must reside on btrfs (observed {fs})")

    return {
        "state_dir_fstype": state_fs,
        "socket_dir_fstype": socket_fs,
        "mount_parent_fstype": mount_parent_fs,
        "mount_leaf_fstype": mount_fs,
    }


def _check_private_dir(path: Path, role: str) -> None:
    try:
        st = path.lstat()
    except FileNotFoundError as exc:
        raise SafetyFenceError(f"{role} does not exist") from exc
    except OSError as exc:
        raise SafetyFenceError(f"{role} could not be inspected") from exc
    if not stat.S_ISDIR(st.st_mode):
        raise SafetyFenceError(f"{role} is not a real directory")
    if st.st_uid != os.getuid():
        raise SafetyFenceError(f"{role} is not owned by the current user")
    if st.st_mode & 0o077 != 0:
        raise SafetyFenceError(f"{role} must have private mode 0700")


def hash_regular_file(
    path: Path,
    role: str,
    max_bytes: int,
    require_executable: bool = False,
    allow_root_owner: bool = False,
) -> tuple[int, str]:
    """Hash a regular file safely without following leaf symlinks."""
    try:
        before = path.lstat()
    except FileNotFoundError as exc:
        raise SafetyFenceError(f"{role} does not exist") from exc
    except OSError as exc:
        raise SafetyFenceError(f"{role} could not be inspected") from exc
    if stat.S_ISLNK(before.st_mode) or not stat.S_ISREG(before.st_mode):
        raise SafetyFenceError(f"{role} must be a regular non-symlink file")
    allowed_owners = {os.getuid(), 0} if allow_root_owner else {os.getuid()}
    if before.st_uid not in allowed_owners:
        raise SafetyFenceError(f"{role} has an unexpected file owner")
    if require_executable and (before.st_mode & 0o111 == 0 or before.st_mode & 0o022 != 0):
        raise SafetyFenceError(f"{role} must be executable and not group/world-writable")
    if before.st_size > max_bytes:
        raise SafetyFenceError(f"{role} exceeds inspection size limit")

    fd = os.open(path, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW)
    try:
        opened = os.fstat(fd)
        if (opened.st_dev, opened.st_ino) != (before.st_dev, before.st_ino):
            raise SafetyFenceError(f"{role} changed while opening")
        digest = hashlib.sha256()
        total = 0
        while True:
            chunk = os.read(fd, 64 * 1024)
            if not chunk:
                break
            total += len(chunk)
            if total > max_bytes:
                raise SafetyFenceError(f"{role} exceeded inspection size limit while reading")
            digest.update(chunk)
        after = os.fstat(fd)
        if (
            after.st_size != total
            or after.st_mtime_ns != opened.st_mtime_ns
            or after.st_ino != opened.st_ino
        ):
            raise SafetyFenceError(f"{role} changed while hashing")
        return total, digest.hexdigest()
    finally:
        os.close(fd)


def query_control_socket(socket_path: Path, verb: str, payload: dict[str, Any] | None = None) -> dict[str, Any]:
    """Send one bounded control request over the isolated Unix socket."""
    try:
        st = socket_path.lstat()
    except FileNotFoundError as exc:
        raise SafetyFenceError("isolated control socket does not exist (is isolated cirroved running?)") from exc
    except OSError as exc:
        raise SafetyFenceError("isolated control socket could not be inspected") from exc
    if not stat.S_ISSOCK(st.st_mode):
        raise SafetyFenceError("--socket path is not a Unix domain socket")
    if st.st_uid != os.getuid():
        raise SafetyFenceError("--socket is not owned by the current user")

    line = verb if payload is None else f"{verb} {json.dumps(payload, separators=(',', ':'))}"
    request_bytes = (line + "\n").encode("utf-8")
    if len(request_bytes) > 8 * 1024:
        raise SafetyFenceError("control socket request exceeds size bound")

    data = bytearray()
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
            client.settimeout(5.0)
            client.connect(str(socket_path))
            client.sendall(request_bytes)
            while True:
                chunk = client.recv(64 * 1024)
                if not chunk:
                    break
                data.extend(chunk)
                if len(data) > MAX_SOCKET_REPLY_BYTES:
                    raise SafetyFenceError("control socket reply exceeds size bound")
    except SafetyFenceError:
        raise
    except OSError as exc:
        raise SafetyFenceError("isolated control socket is unreachable") from exc

    try:
        parsed = json.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, ValueError) as exc:
        raise SafetyFenceError("isolated control socket returned malformed JSON") from exc
    if not isinstance(parsed, dict):
        raise SafetyFenceError("isolated control socket reply is not a JSON object")
    return parsed


def _load_isolated_settings(state_dir: Path) -> dict[str, Any]:
    accounts_file = state_dir / "accounts.json"
    try:
        st = accounts_file.lstat()
    except FileNotFoundError as exc:
        raise SafetyFenceError("isolated state directory has no accounts.json") from exc
    except OSError as exc:
        raise SafetyFenceError("isolated accounts.json could not be inspected") from exc
    if stat.S_ISLNK(st.st_mode) or not stat.S_ISREG(st.st_mode):
        raise SafetyFenceError("isolated accounts.json must be a regular file")
    if st.st_uid != os.getuid() or st.st_mode & 0o077 != 0:
        raise SafetyFenceError("isolated accounts.json must be owned by current user with mode 0600")
    if st.st_size > MAX_JSON_FILE_BYTES:
        raise SafetyFenceError("isolated accounts.json exceeds size bound")
    try:
        settings = json.loads(accounts_file.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        raise SafetyFenceError("isolated accounts.json contains invalid JSON") from exc
    if (
        not isinstance(settings, dict)
        or settings.get("version") != 2
        or not isinstance(settings.get("accounts"), list)
    ):
        raise SafetyFenceError("isolated accounts.json must use Settings schema version 2")
    return settings


def _is_valid_uuid(value: str) -> bool:
    return bool(UUID_RE.fullmatch(value))


def classify_microsoft_account(config_entry: dict[str, Any], status_entry: dict[str, Any]) -> dict[str, Any]:
    """Classify Personal (`consumers`) vs Work/School without returning raw IDs or paths."""
    reg = config_entry.get("registration")
    identity = config_entry.get("identity")
    drive = config_entry.get("drive")
    if not isinstance(reg, dict) or not isinstance(identity, dict) or not isinstance(drive, dict):
        raise SafetyFenceError("account configuration is missing registration, identity, or drive")
    if reg.get("provider") != "microsoft" or status_entry.get("provider") != "onedrive":
        raise SafetyFenceError("selected account is not a Microsoft OneDrive connection")

    tenant = identity.get("tenant_id", "")
    status_tenant = status_entry.get("tenant", "")
    if not isinstance(tenant, str) or not _is_valid_uuid(tenant):
        raise SafetyFenceError("Microsoft account tenant_id is missing or malformed")
    if isinstance(status_tenant, str) and status_tenant and status_tenant.lower() != tenant.lower():
        raise SafetyFenceError("daemon status tenant disagrees with isolated accounts.json")

    drive_type = drive.get("driveType", "")
    if not isinstance(drive_type, str) or drive_type not in {
        "personal",
        "business",
        "documentLibrary",
    }:
        raise SafetyFenceError("Microsoft driveType must be personal, business, or documentLibrary")

    authority = reg.get("authority", "")
    is_consumers_tenant = tenant.lower() == PERSONAL_TENANT
    if is_consumers_tenant and drive_type == "personal":
        account_class = "microsoft_personal_consumers"
    elif not is_consumers_tenant and drive_type in {"business", "documentLibrary"}:
        account_class = "microsoft_work_or_school"
    else:
        raise SafetyFenceError(
            "Microsoft tenant classification and driveType do not form a consistent Personal or Business pair"
        )

    access = config_entry.get("access", "read_only")
    if access not in {"read_only", "read_write"}:
        raise SafetyFenceError("account access mode is invalid")

    return {
        "provider": "onedrive",
        "account_class": account_class,
        "consumers_tenant": is_consumers_tenant,
        "authority_kind": authority if authority in {"common", "consumers", "organizations"} else "custom_directory",
        "drive_type": drive_type,
        "access_mode": access,
        "enabled": bool(config_entry.get("enabled") is True and status_entry.get("enabled") is True),
        "mounted": bool(status_entry.get("mounted") is True),
        "writable_mount": bool(status_entry.get("writable_mount") is True),
        "local_recovery": bool(status_entry.get("local_recovery") is True),
        "recovery_only": bool(status_entry.get("recovery_only") is True),
        "state": str(status_entry.get("state", "unknown")),
    }


def _select_account_pair(
    settings: dict[str, Any],
    status: dict[str, Any],
    mount_path: Path,
    label: str | None,
) -> tuple[str, dict[str, Any], dict[str, Any]]:
    configured = settings.get("accounts", [])
    live_accounts = status.get("accounts", [])
    if not isinstance(live_accounts, list) or not configured:
        raise SafetyFenceError("isolated profile has no configured accounts")

    if label is not None:
        cfg_matches = [a for a in configured if isinstance(a, dict) and a.get("label") == label]
        live_matches = [a for a in live_accounts if isinstance(a, dict) and a.get("label") == label]
    else:
        if len(configured) != 1 or len(live_accounts) != 1:
            raise SafetyFenceError(
                "multiple accounts exist in isolated profile; pass --label explicitly"
            )
        cfg_matches = [a for a in configured if isinstance(a, dict)]
        live_matches = [a for a in live_accounts if isinstance(a, dict)]

    if len(cfg_matches) != 1 or len(live_matches) != 1:
        raise SafetyFenceError("selected account label was not found unambiguously in isolated daemon")

    cfg = cfg_matches[0]
    live = live_matches[0]
    selected_label = str(cfg.get("label", ""))
    if not selected_label or live.get("label") != selected_label:
        raise SafetyFenceError("daemon status account label mismatch")
    if cfg.get("id") != live.get("account_id"):
        raise SafetyFenceError("daemon status account binding disagrees with isolated accounts.json")

    cfg_mount = Path(str(cfg.get("mount_path", ""))).resolve(strict=False)
    live_mount = Path(str(live.get("mount_path", ""))).resolve(strict=False)
    expected_mount = mount_path.resolve(strict=False)
    if cfg_mount != expected_mount or live_mount != expected_mount:
        raise SafetyFenceError("selected account mount_path does not match --mount-path")

    return selected_label, cfg, live


def _check_clean_journal_baseline(
    socket_path: Path,
    selected_label: str,
    status_entry: dict[str, Any],
) -> dict[str, Any]:
    stuck = status_entry.get("stuck_changes", 0)
    failed = status_entry.get("failed_uploads", 0)
    unconfirmed = status_entry.get("unconfirmed_changes", 0)
    save_refusal = status_entry.get("save_refusal")
    jobs = status_entry.get("jobs", [])
    if not all(isinstance(v, int) and v >= 0 for v in (stuck, failed, unconfirmed)):
        raise SafetyFenceError("daemon status returned invalid journal counters")
    if stuck != 0 or failed != 0 or unconfirmed != 0:
        raise SafetyFenceError(
            f"baseline journal is not clean (stuck={stuck}, failed={failed}, unconfirmed={unconfirmed})"
        )
    if save_refusal is not None:
        raise SafetyFenceError("baseline daemon reports a prior save_refusal")
    if not isinstance(jobs, list):
        raise SafetyFenceError("daemon status jobs field is malformed")
    active_or_failed_jobs = [
        j for j in jobs if isinstance(j, dict) and j.get("state") != "succeeded"
    ]
    if active_or_failed_jobs:
        raise SafetyFenceError("baseline daemon has active or failed background jobs")

    recent = query_control_socket(socket_path, "recent", {"label": selected_label, "limit": 25})
    if recent.get("refusal") is not None:
        raise SafetyFenceError("isolated daemon refused baseline recent-changes check")
    recent_stuck = recent.get("stuck", [])
    recent_failed = recent.get("failed", [])
    recent_local = recent.get("local", [])
    if not all(isinstance(x, list) for x in (recent_stuck, recent_failed, recent_local)):
        raise SafetyFenceError("isolated daemon returned malformed recent-changes payload")
    if recent_stuck or recent_failed:
        raise SafetyFenceError("baseline recent-changes list contains stuck or failed items")
    dirty_states = {
        str(item.get("state", ""))
        for item in recent_local
        if isinstance(item, dict) and item.get("state") not in {"uploaded", "resolved"}
    }
    if dirty_states:
        raise SafetyFenceError("baseline journal has unsettled local operations")

    return {
        "stuck_changes": 0,
        "failed_uploads": 0,
        "unconfirmed_changes": 0,
        "unsettled_local_operations": 0,
        "active_or_failed_jobs": 0,
        "clean_baseline": True,
    }


def _check_gate_readiness(gate: str, classification: dict[str, Any]) -> None:
    if not classification["enabled"] or not classification["mounted"]:
        raise SafetyFenceError("selected isolated account must be enabled and mounted")
    if classification["recovery_only"]:
        raise SafetyFenceError("selected isolated daemon is running in recovery-only mode")

    if gate == "personal":
        if classification["account_class"] != "microsoft_personal_consumers":
            raise SafetyFenceError(
                "personal gate requires a Microsoft Personal (consumers tenant, driveType=personal) account"
            )
        if classification["access_mode"] != "read_write" or not classification["writable_mount"]:
            raise SafetyFenceError("personal gate requires an active writable mount")
        if classification["state"] != "ready":
            raise SafetyFenceError(
                f"personal gate requires account state 'ready' (observed {classification['state']!r})"
            )
    elif gate == "denied-root":
        if classification["state"] not in {"ready", "linked_updates_unavailable"}:
            raise SafetyFenceError(
                f"denied-root gate requires state 'ready' or 'linked_updates_unavailable' (observed {classification['state']!r})"
            )
    elif gate == "effective-permissions":
        if classification["account_class"] != "microsoft_work_or_school":
            raise SafetyFenceError(
                "effective-permissions gate requires a Microsoft Work/School (non-consumers) account"
            )
        if classification["state"] != "ready":
            raise SafetyFenceError(
                f"effective-permissions gate requires account state 'ready' (observed {classification['state']!r})"
            )
    else:
        raise SafetyFenceError(f"unsupported gate: {gate!r}")


def _check_active_embargoes(repo_root: Path) -> bool:
    benchmarks = repo_root / "docs/benchmarks"
    if not benchmarks.is_dir():
        return False
    host = socket.gethostname()
    uid = os.getuid()
    for path in sorted(benchmarks.glob("*.json")):
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 4 * 1024 * 1024:
            continue
        try:
            doc = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if not isinstance(doc, dict):
            continue
        embargo = doc.get("restart_embargo")
        if (
            isinstance(embargo, dict)
            and embargo.get("hostname") == host
            and embargo.get("uid") == uid
            and embargo.get("state") == "active"
        ):
            return True
    return False


def _resolve_binaries(
    cirrove_bin: Path | None,
    cirroved_bin: Path | None,
) -> dict[str, str]:
    result: dict[str, str] = {}
    pairs = [
        ("cirrove_sha256", cirrove_bin, "--cirrove-bin"),
        ("cirroved_sha256", cirroved_bin, "--cirroved-bin"),
    ]
    for key, candidate, flag in pairs:
        if candidate is None:
            continue
        resolved = _clean_absolute_path(candidate, flag)
        _check_no_symlink_ancestry(resolved, flag, allow_leaf_regular=True)
        _, digest = hash_regular_file(
            resolved,
            flag,
            MAX_BINARY_BYTES,
            require_executable=True,
            allow_root_owner=True,
        )
        result[key] = digest
    return result


def assert_redacted(payload: Any) -> None:
    """Fail closed if any path, UUID, email, URL, or credential token appears in output."""

    def walk(node: Any, key_hint: str = "") -> None:
        if isinstance(node, dict):
            for k, v in node.items():
                if not isinstance(k, str):
                    raise SafetyFenceError("redaction check failed: non-string JSON key")
                walk(k, "key")
                walk(v, k)
        elif isinstance(node, list):
            for item in node:
                walk(item, key_hint)
        elif isinstance(node, str):
            if UUID_RE.search(node):
                raise SafetyFenceError("redaction check failed: UUID detected in output")
            if "@" in node:
                raise SafetyFenceError("redaction check failed: email or @-identifier detected")
            lower = node.lower()
            if any(
                scheme in lower
                for scheme in ("http://", "https://", "file://", "ws://", "wss://", "bearer ")
            ):
                raise SafetyFenceError("redaction check failed: URL or bearer token detected")
            if node.startswith("/") or "/home/" in node or "\\\\" in node:
                raise SafetyFenceError("redaction check failed: filesystem path detected")
            if "sha256" in key_hint and not SHA256_RE.fullmatch(node):
                raise SafetyFenceError("redaction check failed: malformed SHA-256 field")
        elif node is not None and not isinstance(node, (int, float, bool)):
            raise SafetyFenceError("redaction check failed: unsupported JSON value type")

    walk(payload)


def _write_or_print_json(report: dict[str, Any], output: Path | None) -> None:
    assert_redacted(report)
    rendered = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if output is None:
        sys.stdout.write(rendered)
        return
    clean_out = _enforce_protected_fence(output, "--output")
    _enforce_disk_backed(clean_out.parent, "--output parent", allow_cirrove_fuse_leaf=False)
    clean_out.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(
        clean_out,
        os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW | os.O_CLOEXEC,
        0o600,
    )
    try:
        os.fchmod(fd, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            fd = -1
            handle.write(rendered)
            handle.flush()
            os.fsync(handle.fileno())
    finally:
        if fd >= 0:
            os.close(fd)


def run_preflight(args: argparse.Namespace) -> dict[str, Any]:
    fs_info = enforce_trial_fence(
        args.state_dir,
        args.socket,
        args.mount_path,
        require_btrfs=args.require_btrfs,
    )
    _check_private_dir(args.state_dir, "--state-dir")
    _check_private_dir(args.socket.parent, "--socket parent")

    binaries = _resolve_binaries(args.cirrove_bin, args.cirroved_bin)
    settings = _load_isolated_settings(args.state_dir)
    status = query_control_socket(args.socket, "status")

    selected_label, cfg_entry, status_entry = _select_account_pair(
        settings,
        status,
        args.mount_path,
        args.label,
    )
    classification = classify_microsoft_account(cfg_entry, status_entry)
    _check_gate_readiness(args.gate, classification)
    journal_baseline = _check_clean_journal_baseline(args.socket, selected_label, status_entry)

    feeds = status_entry.get("feeds", [])
    feed_states: dict[str, int] = {}
    if isinstance(feeds, list):
        for feed in feeds:
            if isinstance(feed, dict):
                st = str(feed.get("state", "other"))
                if "/" not in st and "@" not in st and not UUID_RE.search(st):
                    feed_states[st] = feed_states.get(st, 0) + 1

    repo_root = args.repo.resolve(strict=False) if args.repo else Path(__file__).resolve().parent.parent
    host_embargo_active = _check_active_embargoes(repo_root)

    report: dict[str, Any] = {
        "schema_version": 1,
        "kind": "m4_live_gate_preflight",
        "gate": args.gate,
        "recorded_on": datetime.now(timezone.utc).strftime("%Y-%m-%d"),
        "safety_fence": {
            "isolated_from_production_state": True,
            "isolated_from_production_mount": True,
            "isolated_from_production_runtime": True,
            "non_tmpfs_verified": True,
            "host_service_restart_embargo_active": host_embargo_active,
            **fs_info,
        },
        "binaries": binaries,
        "daemon": {
            "version": str(status.get("version", "unknown")),
            "protocol_version": int(status.get("protocol_version", 0)),
            "restart_required": bool(status.get("restart_required") is True),
            "configured_accounts_in_profile": len(settings.get("accounts", [])),
            "active_mounts_in_profile": int(status.get("active_mounts", 0)),
        },
        "selected_account": {
            "alias": "trial_account_primary",
            **classification,
            "indexed_feeds": int(status_entry.get("indexed_feeds", 0)),
            "indexed_items": int(status_entry.get("indexed_items", 0)),
            "feed_state_counts": feed_states,
        },
        "journal_baseline": journal_baseline,
        "preflight_passed": True,
    }
    assert_redacted(report)
    return report


def _gate_metadata(gate: str) -> tuple[str, str]:
    if gate == "personal":
        return (
            "Does an isolated OneDrive Personal (consumers) writable mount preserve both equal-length edits across offline save, active recovery export, competing remote replacement, keep-both rescue, and daemon restart?",
            "Offline edit_a exports byte-for-byte before and after HTTP 412 conflict without overwriting remote edit_b; after keep-both and restart, the original path serves edit_b and the conflict-copy path serves edit_a.",
        )
    if gate == "denied-root":
        return (
            "Does a folder-only OneDrive/SharePoint share whose backing drive root returns HTTP 403 list and read shared contents, surface linked_updates_unavailable when applicable, and preserve pinned bytes offline across restart without exposing siblings?",
            "Shared subfolder entries and pinned bytes match baseline before and after offline restart while root enumeration remains denied.",
        )
    return (
        "Do Cirrove's pre-action item-access and mounted write checks agree with SharePoint/OneDrive effective permissions across direct, group, inherited, and link grants without losing refused local edits?",
        "Restricted actions stop locally or preserve exportable local edits without unintended remote mutations while permitted controls deliver exact bytes.",
    )


def _validate_external_reference_file(
    path: Path,
    role: str,
    state_dir: Path,
    mount_path: Path,
) -> tuple[int, str]:
    resolved = _enforce_protected_fence(path, role)
    _enforce_disk_backed(resolved.parent, f"{role} parent", allow_cirrove_fuse_leaf=False)
    if _paths_overlap(resolved, state_dir) or _paths_overlap(resolved, mount_path):
        raise SafetyFenceError(
            f"safety fence refused {role}: reference/export files must live outside --state-dir and --mount-path"
        )
    return hash_regular_file(resolved, role, MAX_PAYLOAD_BYTES)


def _validate_mounted_file(
    path: Path,
    role: str,
    mount_path: Path,
    require_conflict_name: bool = False,
) -> tuple[int, str]:
    clean = _clean_absolute_path(path, role)
    _check_no_symlink_ancestry(clean, role, allow_leaf_regular=True)
    resolved = clean.resolve(strict=False)
    if resolved == mount_path or mount_path not in resolved.parents:
        raise SafetyFenceError(f"{role} must reside inside --mount-path")
    if require_conflict_name and not CONFLICT_COPY_RE.search(resolved.name):
        raise SafetyFenceError(
            f"{role} filename does not match Cirrove '(conflicted copy YYYY-MM-DD)' naming"
        )
    return hash_regular_file(resolved, role, MAX_PAYLOAD_BYTES)


def run_check_exports(args: argparse.Namespace) -> dict[str, Any]:
    fs_info = enforce_trial_fence(
        args.state_dir,
        args.socket,
        args.mount_path,
        require_btrfs=args.require_btrfs,
    )
    clean_state = args.state_dir.resolve(strict=False)
    clean_mount = args.mount_path.resolve(strict=False)
    _check_private_dir(clean_state, "--state-dir")

    baseline_size, baseline_sha = _validate_external_reference_file(
        args.baseline, "--baseline", clean_state, clean_mount
    )
    edit_a_size, edit_a_sha = _validate_external_reference_file(
        args.edit_a, "--edit-a", clean_state, clean_mount
    )
    edit_b_size, edit_b_sha = _validate_external_reference_file(
        args.edit_b, "--edit-b", clean_state, clean_mount
    )
    exported_size, exported_sha = _validate_external_reference_file(
        args.exported_save, "--exported-save", clean_state, clean_mount
    )

    if args.mounted_original.resolve(strict=False) == args.mounted_conflict_copy.resolve(strict=False):
        raise SafetyFenceError("--mounted-original and --mounted-conflict-copy must be distinct files")

    orig_size, orig_sha = _validate_mounted_file(
        args.mounted_original, "--mounted-original", clean_mount, require_conflict_name=False
    )
    copy_size, copy_sha = _validate_mounted_file(
        args.mounted_conflict_copy,
        "--mounted-conflict-copy",
        clean_mount,
        require_conflict_name=True,
    )

    if min(baseline_size, edit_a_size, edit_b_size) == 0:
        raise SafetyFenceError("baseline, edit_a, and edit_b must be non-empty")
    if len({baseline_sha, edit_a_sha, edit_b_sha}) != 3:
        raise SafetyFenceError("baseline, edit_a, and edit_b must have three distinct SHA-256 digests")
    same_size = baseline_size == edit_a_size == edit_b_size
    if not args.allow_different_sizes and not same_size:
        raise SafetyFenceError(
            "same-size conflict verification requires baseline, edit_a, and edit_b to have identical byte lengths"
        )

    export_matches_edit_a = (exported_size, exported_sha) == (edit_a_size, edit_a_sha)
    original_matches_edit_b = (orig_size, orig_sha) == (edit_b_size, edit_b_sha)
    conflict_copy_matches_edit_a = (copy_size, copy_sha) == (edit_a_size, edit_a_sha)

    if not export_matches_edit_a:
        raise SafetyFenceError("exported recovery file does not match edit_a byte-for-byte")
    if not original_matches_edit_b:
        raise SafetyFenceError("mounted original file does not match remote edit_b byte-for-byte")
    if not conflict_copy_matches_edit_a:
        raise SafetyFenceError("mounted conflict copy does not match local edit_a byte-for-byte")

    binaries = _resolve_binaries(args.cirrove_bin, args.cirroved_bin)

    service_health: dict[str, Any] = {"checked": False}
    if not args.skip_socket_check:
        settings = _load_isolated_settings(clean_state)
        status = query_control_socket(args.socket, "status")
        selected_label, cfg_entry, status_entry = _select_account_pair(
            settings, status, clean_mount, args.label
        )
        classification = classify_microsoft_account(cfg_entry, status_entry)
        _check_gate_readiness(args.gate, classification)
        settled = _check_clean_journal_baseline(args.socket, selected_label, status_entry)
        service_health = {
            "checked": True,
            "account_class": classification["account_class"],
            "drive_type": classification["drive_type"],
            "mounted": classification["mounted"],
            "writable_mount": classification["writable_mount"],
            "state": classification["state"],
            "journal_settled": settled["clean_baseline"],
        }

    recorded_on = args.recorded_on or datetime.now(timezone.utc).strftime("%Y-%m-%d")
    if not DATE_ONLY_RE.fullmatch(recorded_on):
        raise SafetyFenceError("--recorded-on must use YYYY-MM-DD format")
    question, prediction = _gate_metadata(args.gate)

    skeleton: dict[str, Any] = {
        "schema_version": 1,
        "kind": "m4_live_gate_measurement_skeleton",
        "milestone": "M4 Complete OneDrive coverage",
        "trial_gate": args.gate,
        "recorded_on": recorded_on,
        "status": "measured-awaiting-independent-online-confirmation",
        "question": question,
        "prediction": prediction,
        "environment": {
            "isolated_test_profile": True,
            "non_tmpfs_verified": True,
            **fs_info,
            "binaries": binaries,
        },
        "aliases": {
            "primary_account": "trial_account_primary",
            "collaborator_session": "trial_session_secondary",
            "target_file": "disposable_file_target",
            "conflict_copy_file": "disposable_file_conflict_copy",
        },
        "payload_digests": {
            "baseline": {"bytes": baseline_size, "sha256": baseline_sha},
            "edit_a": {"bytes": edit_a_size, "sha256": edit_a_sha},
            "edit_b": {"bytes": edit_b_size, "sha256": edit_b_sha},
            "exported_recovery_save": {"bytes": exported_size, "sha256": exported_sha},
            "mounted_original_after_restart": {"bytes": orig_size, "sha256": orig_sha},
            "mounted_conflict_copy_after_restart": {"bytes": copy_size, "sha256": copy_sha},
        },
        "assertions": {
            "equal_byte_length_across_versions": same_size,
            "three_distinct_payload_digests": True,
            "exported_save_matches_edit_a": export_matches_edit_a,
            "mounted_original_matches_edit_b": original_matches_edit_b,
            "mounted_conflict_copy_matches_edit_a": conflict_copy_matches_edit_a,
            "conflict_copy_filename_pattern_valid": True,
        },
        "post_trial_service_health": service_health,
        "redaction_attestation": {
            "contains_paths": False,
            "contains_account_or_tenant_ids": False,
            "contains_operation_uuids": False,
            "contains_tokens_or_urls": False,
            "contains_provider_bodies": False,
        },
    }
    assert_redacted(skeleton)
    return skeleton


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Safety-fenced preflight and redacted evidence helper for M4 OneDrive live gates."
    )
    subparsers = parser.add_subparsers(dest="subcommand", required=True)

    def add_common_flags(sub: argparse.ArgumentParser, default_gate: str | None = None) -> None:
        sub.add_argument(
            "--gate",
            choices=GATES,
            required=default_gate is None,
            default=default_gate,
            help="Target M4 live gate under verification.",
        )
        sub.add_argument(
            "--state-dir",
            type=Path,
            required=True,
            help="Isolated 0700 state directory (never ~/.local/state/cirrove or tmpfs).",
        )
        sub.add_argument(
            "--socket",
            type=Path,
            required=True,
            help="Isolated daemon control socket (never /run/user/<uid>/cirrove or tmpfs).",
        )
        sub.add_argument(
            "--mount-path",
            type=Path,
            required=True,
            help="Isolated mount directory (never ~/Cloud/Cirrove-OneDrive or tmpfs).",
        )
        sub.add_argument(
            "--label",
            type=str,
            default=None,
            help="Account label inside the isolated profile (required when >1 account exists).",
        )
        sub.add_argument(
            "--cirrove-bin",
            type=Path,
            default=None,
            help="Optional path to cirrove CLI binary for SHA-256 attestation.",
        )
        sub.add_argument(
            "--cirroved-bin",
            type=Path,
            default=None,
            help="Optional path to cirroved daemon binary for SHA-256 attestation.",
        )
        sub.add_argument(
            "--require-btrfs",
            action="store_true",
            help="Require disk-backed directories to report btrfs specifically.",
        )
        sub.add_argument(
            "--output",
            type=Path,
            default=None,
            help="Write mode-0600 redacted JSON report to this path instead of stdout.",
        )

    preflight = subparsers.add_parser(
        "preflight",
        help="Verify isolated disk-backed paths, binary digests, tenant class, and clean baseline journal.",
    )
    add_common_flags(preflight)
    preflight.add_argument(
        "--repo",
        type=Path,
        default=None,
        help="Optional repository root to check docs/benchmarks/*.json restart embargoes.",
    )

    check_exports = subparsers.add_parser(
        "check-exports",
        help="Verify baseline/edit_a/edit_b/export/mount SHA-256 digests and emit redacted benchmark JSON.",
    )
    add_common_flags(check_exports, default_gate="personal")
    check_exports.add_argument("--baseline", type=Path, required=True)
    check_exports.add_argument("--edit-a", type=Path, required=True)
    check_exports.add_argument("--edit-b", type=Path, required=True)
    check_exports.add_argument("--exported-save", type=Path, required=True)
    check_exports.add_argument("--mounted-original", type=Path, required=True)
    check_exports.add_argument("--mounted-conflict-copy", type=Path, required=True)
    check_exports.add_argument(
        "--allow-different-sizes",
        action="store_true",
        help="Allow baseline, edit_a, and edit_b to have differing byte lengths.",
    )
    check_exports.add_argument(
        "--skip-socket-check",
        action="store_true",
        help="Skip querying the live control socket (for offline post-unmount verification).",
    )
    check_exports.add_argument(
        "--recorded-on",
        type=str,
        default=None,
        help="Optional YYYY-MM-DD date stamp for the benchmark skeleton.",
    )

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        if args.subcommand == "preflight":
            report = run_preflight(args)
        elif args.subcommand == "check-exports":
            report = run_check_exports(args)
        else:
            raise SafetyFenceError("unknown subcommand")
        _write_or_print_json(report, args.output)
    except SafetyFenceError as exc:
        print(f"refused: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
