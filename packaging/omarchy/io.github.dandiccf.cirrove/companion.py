#!/usr/bin/python3
"""Read desktop integration state and apply explicitly requested user-level changes."""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
import folio_manager as folio

HOME = Path.home()
DATA = Path(os.environ.get("XDG_DATA_HOME") or HOME / ".local/share")
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config")
SYSTEM = Path("/usr/share")
STATE = Path(os.environ.get("XDG_STATE_HOME") or HOME / ".local/state") / "cirrove-omarchy-companion"
RECEIPT = STATE / "state.json"
FOLIO = Path("folio/plugins/cirrove")
YAZI = Path(os.environ.get("YAZI_CONFIG_HOME") or CONFIG / "yazi") / "plugins/cirrove.yazi"
PLUGIN = "io.github.dandiccf.cirrove"
LEGACY = "cirrove.tray"
BAR_SECTIONS = ("left", "centerBegin", "center", "centerEnd", "right", "tray")
ERRORS = (OSError, ValueError, TypeError, subprocess.SubprocessError)


def tray_state():
    if not RECEIPT.exists():
        return False, None
    if not folio.trusted(STATE) or not folio.trusted(RECEIPT):
        raise ValueError("Untrusted tray receipt")
    state = json.loads(RECEIPT.read_text())
    if not isinstance(state, dict):
        return False, None
    owned = state.get("added_tray_hidden") is True
    pending = state.get("pending_tray")
    if not (isinstance(pending, dict) and pending.get("op") in ("hide", "restore")
            and isinstance(pending.get("expected"), list)
            and all(isinstance(item, str) for item in pending["expected"])
            and isinstance(pending.get("inodes"), list) and pending["inodes"]
            and all(isinstance(pair, list) and len(pair) == 2
                    and all(type(n) is int and n >= 0 for n in pair) for pair in pending["inodes"])
            and isinstance(pending.get("started_at"), float) and math.isfinite(pending["started_at"])):
        pending = None
    return owned, pending


def record_tray(owned, pending=None):
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    if not folio.trusted(STATE):
        raise ValueError("Untrusted tray state directory")
    STATE.chmod(0o700)
    state = {"added_tray_hidden": bool(owned)}
    if pending:
        state["pending_tray"] = pending
    with tempfile.NamedTemporaryFile(mode="w", dir=STATE, delete=False) as stream:
        json.dump(state, stream)
        os.fchmod(stream.fileno(), 0o600)
    os.replace(stream.name, RECEIPT)


def has_shell_settings(path):
    try:
        info = path.stat()
    except FileNotFoundError:
        if path.is_symlink():
            raise ValueError("Broken shell settings link")
        return False
    if not stat.S_ISREG(info.st_mode):
        raise ValueError("Invalid shell settings file")
    return info.st_size > 0


def shell_config_path():
    # Both shell.qml and PluginRegistry.qml use HOME regardless of XDG_CONFIG_HOME.
    if CONFIG != HOME / ".config":
        other = CONFIG / "omarchy"
        paths = (other / "shell.json", other / "plugins" / PLUGIN, other / "plugins" / LEGACY)
        if any(path.exists() or path.is_symlink() for path in paths):
            raise ValueError("Ambiguous shell settings")
    return HOME / ".config/omarchy/shell.json"


def widget_id(entry):
    name = entry.get("id") if isinstance(entry, dict) else entry
    if type(name) is not str or not name:
        raise ValueError("Invalid bar widget entry")
    return name


def invalid_constant(value):
    # Python otherwise accepts NaN and Infinity, which JSON.parse rejects.
    raise ValueError("Invalid shell settings")


def parse_shell(text, *, require_tray=False):
    document = json.loads(text, parse_constant=invalid_constant)
    if (not isinstance(document, dict) or type(document.get("version")) is not int
            or document["version"] != 1 or not isinstance(document.get("bar", {}), dict)):
        raise ValueError("Invalid shell settings")
    layout = document.get("bar", {}).get("layout", {})
    if not isinstance(layout, dict) or any(
            key not in BAR_SECTIONS or not isinstance(rows, list) for key, rows in layout.items()):
        raise ValueError("Invalid bar layout")
    # Keep references to the original rows for the packaged helper's migration.
    sections = {key: layout[key] for key in BAR_SECTIONS if key in layout}
    trays = [entry for rows in sections.values() for entry in rows if widget_id(entry) == "omarchy.tray"]
    if len(trays) > 1:
        raise ValueError("Ambiguous tray layout")
    if not trays:
        if require_tray:
            raise ValueError("Missing tray widget")
        return document, sections, []
    if not isinstance(trays[0], dict):
        raise ValueError("Tray widget entry must be an object")
    hidden = trays[0].get("hidden", [])
    if not isinstance(hidden, list) or not all(type(item) is str for item in hidden):
        raise ValueError("Invalid tray settings")
    return document, sections, hidden


def effective_bar(*, require_tray=False):
    path = shell_config_path()
    if not has_shell_settings(path):
        base = Path(os.environ.get("OMARCHY_PATH") or "/usr/share/omarchy")
        path = base / "config/omarchy/shell.json"
        if not has_shell_settings(path):
            raise ValueError("Missing default shell settings")
    _, sections, hidden = parse_shell(path.read_text(encoding="utf-8"), require_tray=require_tray)
    return sections, hidden


def tray_items(*, require_tray=False):
    return effective_bar(require_tray=require_tray)[1]


def wait_until(predicate, timeout=3.0, interval=0.03):
    """Retry a read-only check that raises until FileView's atomic write lands."""
    deadline = time.monotonic() + timeout
    while True:
        try:
            return predicate()
        except (OSError, ValueError, RuntimeError):
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise
            time.sleep(min(interval, remaining))


def stop_auto(command):
    key = {"folio-disable": "autoSyncFolio", "restore-tray": "hideDuplicateTray"}[command]

    def settings():
        sections, _ = effective_bar(require_tray=command == "restore-tray")
        entries = [entry for rows in sections.values() for entry in rows if widget_id(entry) == PLUGIN]
        if len(entries) != 1 or not isinstance(entries[0], dict):
            raise ValueError("Missing or ambiguous Cirrove widget")
        return entries[0]

    def verify():
        if settings().get(key) is not False:
            raise ValueError("Widget settings did not persist")

    settings()
    subprocess.run(["omarchy", "bar", "set", PLUGIN, key, "false", "--json"],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=3, check=True)
    wait_until(verify, timeout=1.0)


def inode(info):
    return info.st_dev, info.st_ino


def file_stamp(info):
    # ext4 reuses unlinked inode numbers across atomic saves in the same directory.
    return [info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns]


def shell_saves(path, *, snapshot=False):
    """Snapshot named saves and Qt's Linux O_TMPFILE saves before atomic rename."""
    directory = path.parent
    if not directory.is_dir():
        return
    prefix = path.name if snapshot else path.name + "."
    for sibling in directory.iterdir():
        if not sibling.name.startswith(prefix) and sibling.name not in ("shell.pending", ".pending"):
            continue
        try:
            info = sibling.lstat()
        except FileNotFoundError:
            continue
        if snapshot or (stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()):
            yield inode(info), sibling

    # On Btrfs Qt can keep the file anonymous and its contents buffered until
    # commit. Inspect only metadata for Quickshell's registered instances.
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime:
        return
    directory = directory.resolve()
    for instance in (Path(runtime) / "quickshell/by-pid").glob("*"):
        if not instance.name.isdecimal():
            continue
        for fd in (Path("/proc") / instance.name / "fd").glob("*"):
            try:
                target = fd.readlink()
                if target.parent != directory or not target.name.startswith("#"):
                    continue
                info = fd.stat()
                if (target.name == f"#{info.st_ino} (deleted)" and info.st_nlink == 0
                        and stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()):
                    yield inode(info), None
            except OSError:
                continue


def matching_save(path, identity, expected):
    # Read the same regular file we identified, even if a rename races the scan.
    def open_temporary(name, flags):
        return os.open(name, flags | os.O_NOFOLLOW | os.O_NONBLOCK)

    try:
        with open(path, encoding="utf-8", opener=open_temporary) as stream:
            info = os.fstat(stream.fileno())
            return (inode(info) == identity and info.st_uid == os.getuid() and stat.S_ISREG(info.st_mode)
                    and parse_shell(stream.read(), require_tray=True)[2] == expected)
    except (OSError, ValueError):
        return False


def saved_tray(path):
    # Bind the contents and metadata to one open file across a racing rename.
    with path.open(encoding="utf-8") as stream:
        info = os.fstat(stream.fileno())
        return inode(info), file_stamp(info), parse_shell(stream.read(), require_tray=True)[2]


def process_ancestors():
    ancestors = {1}
    pid = os.getpid()
    while pid > 0 and pid not in ancestors:
        ancestors.add(pid)
        try:
            # The parenthesized process name can itself contain spaces and ')'.
            fields = Path(f"/proc/{pid}/stat").read_bytes().rpartition(b")")[2].split()
            pid = int(fields[1])
        except (OSError, IndexError, ValueError):
            break
    return ancestors


def tray_writer_command(argv):
    # /proc includes the interpreter for scripts. Only unwrap command prefixes,
    # never search arbitrary arguments (such as shell source) for a command.
    args = iter(argv)
    env = False
    for arg in args:
        if env and arg in (b"-u", b"--unset", b"-C", b"--chdir"):
            next(args, None)
            continue
        if env and (arg.startswith(b"-") or b"=" in arg):
            continue
        prog = os.path.basename(arg)
        env = prog == b"env"
        if env or prog in (b"sh", b"bash", b"dash", b"python", b"python3"):
            continue
        if prog in (b"socat", b"nc", b"ncat"):
            return any(b"omarchy-shell-" in token and b".sock" in token for token in args)
        if prog not in (b"omarchy", b"omarchy-bar", b"omarchy-shell", b"qs", b"quickshell"):
            return False
        words = {token for token in args if not token.startswith(b"-")}
        return (b"omarchy.tray" in words and b"hidden" in words
                and (b"set" in words or b"setBarWidget" in words))
    return False


def external_tray_writer(own_pgid, ancestors):
    """Recognize concurrent tray setters without searching arbitrary command text."""
    uid = os.getuid()
    with os.scandir("/proc") as processes:
        for entry in processes:
            if not entry.name.isdecimal() or int(entry.name) in ancestors:
                continue
            try:
                if entry.stat().st_uid != uid or os.getpgid(int(entry.name)) == own_pgid:
                    continue
                # timeout puts Omarchy's own socat in a new group within the
                # session whose leader is the CLI we launched.
                if own_pgid is not None and os.getsid(int(entry.name)) == own_pgid:
                    continue
                with open(entry.path + "/cmdline", "rb") as stream:
                    raw = stream.read(16384).rstrip(b"\0")
            except OSError:
                continue  # Exited or inaccessible.
            if not raw:
                continue
            if tray_writer_command(raw.split(b"\0")):
                return True
    return False


def committed_tray(path, updated):
    try:
        if has_shell_settings(path):
            saved, _, current = saved_tray(path)
            if current == updated:
                return saved
    except (OSError, ValueError):
        pass
    return None


def capture_tray(path, updated):
    """Observe dispatch and the IPC handoff in one independently scheduled process."""
    ancestors = process_ancestors()  # Includes the companion waiting for this worker.
    before = {key for key, _ in shell_saves(path, snapshot=True)}
    ambiguous = external_tray_writer(None, ancestors)
    hide = "cirrove" in updated
    pinned = set()
    descheduled = False
    gap = False

    def candidates():
        saved = committed_tray(path, updated)
        if saved is not None and saved not in before:
            return {saved}
        return {key for key, file in shell_saves(path)
                if key not in before and (file is None or matching_save(file, key, updated))}

    def scheduling_gap():
        return (hide and time.monotonic_ns() - mono > 15_000_000
                and time.process_time_ns() - cpu < 5_000_000)

    mono, cpu = time.monotonic_ns(), time.process_time_ns()
    with subprocess.Popen(["omarchy", "bar", "set", "omarchy.tray", "hidden", json.dumps(updated), "--json"],
                          start_new_session=True, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as proc:
        deadline = time.monotonic() + 3
        handoff = None
        while True:
            if handoff is None:
                status = proc.poll()
                if status is None:
                    if time.monotonic() >= deadline:
                        proc.kill()
                        raise subprocess.TimeoutExpired(proc.args, 3)
                elif status:
                    raise subprocess.CalledProcessError(status, proc.args)
                else:
                    handoff = time.monotonic() + 0.025
            elif time.monotonic() >= handoff:
                raise ValueError("Tray settings did not persist")

            ambiguous = ambiguous or external_tray_writer(proc.pid, ancestors)
            # Freeze the last observed identities only if a new candidate appeared
            # across a scheduling gap; a VM pause before any save exists is harmless.
            if not descheduled:
                observed = candidates()
                gap = gap or scheduling_gap()
                if gap and (observed - pinned):
                    descheduled = True
                elif not gap:
                    pinned = observed
                else:
                    gap = False
            if handoff is not None:
                if ambiguous:
                    raise ValueError("Concurrent tray modification; preserving user ownership")
                if pinned:
                    if committed_tray(path, updated) in pinned:
                        return {"committed": True, "pinned": []}
                    return {"committed": False, "pinned": sorted(pinned)}
                if descheduled:
                    raise ValueError("Process descheduled during tray attribution; preserving user ownership")

            mono, cpu = time.monotonic_ns(), time.process_time_ns()
            time.sleep(0.001)
            gap = gap or scheduling_gap()
            mono, cpu = time.monotonic_ns(), time.process_time_ns()


def write_tray(path, updated):
    """Only the worker may identify saves. A suspended parent cannot widen the handoff."""
    started = time.monotonic()
    result = subprocess.run([sys.executable, __file__, "--_write-tray-worker"],
                            start_new_session=True, input=json.dumps(updated), text=True,
                            stdout=subprocess.PIPE, timeout=5, check=True)
    capture = json.loads(result.stdout)
    if capture.get("error"):
        raise ValueError(capture["error"])
    if capture["committed"]:
        return []
    pinned = {tuple(pair) for pair in capture["pinned"]}
    deadline = started + 1.8
    while time.monotonic() < deadline:
        if committed_tray(path, updated) in pinned:
            return []
        time.sleep(0.02)

    # Scan first, then check for a rename that raced the scan.
    live = [key for key, _ in shell_saves(path) if key in pinned]
    if committed_tray(path, updated) in pinned:
        return []
    if not live:
        raise ValueError("Tray settings did not persist")
    return live


def tray(hide=False, restore=False):
    if not shutil.which("omarchy"):
        if hide or restore:
            raise ValueError("Missing Omarchy CLI")
        return False, False, False
    owned, pending = tray_state()
    path = shell_config_path()
    # Scan temporary files first so a rename during the scan is visible below.
    if pending:
        identities = {tuple(pair) for pair in pending["inodes"]}
        active = time.time() <= pending["started_at"] + 30 and any(
            key in identities for key, _ in shell_saves(path))
    if (pending or hide or restore) and has_shell_settings(path):
        saved, stamp, items = saved_tray(path)
    else:
        saved = stamp = None
        items = tray_items(require_tray=bool(hide or restore or owned or pending))
    hidden = "cirrove" in items
    if pending:
        if saved in identities and items == pending["expected"]:
            owned = pending["op"] == "hide"
            record_tray(owned)
        elif active:
            # Do not dispatch a second write over an in-flight save.
            if hide or restore:
                raise ValueError("Tray settings are still being saved")
            return hidden, owned, True
        else:
            # Only an aborted restore with the original file still in place
            # can retain ownership. ext4 can reuse st_ino across later saves.
            before = pending.get("before_inode")
            owned = (owned and pending["op"] == "restore" and hidden
                     and isinstance(before, list) and len(before) == 5
                     and all(type(n) is int for n in before) and stamp == before)
            record_tray(owned)
    if owned and not hidden:
        owned = False
        record_tray(False)

    updated = items.copy()
    if hide and not hidden:
        updated.append("cirrove")
    elif restore and owned and hidden:
        updated = [item for item in items if item != "cirrove"]
    if updated != items:
        # Establish that we can persist ownership before sending any IPC.
        record_tray(owned)
        try:
            live = write_tray(path, updated)
        except ValueError:
            # An ignored or ambiguous request cannot change ownership or
            # leave a receipt for a later independent save.
            record_tray(owned)
            raise
        if live:
            record_tray(owned, {"op": "hide" if hide else "restore", "expected": updated,
                                "before_inode": stamp, "inodes": live, "started_at": time.time()})
            raise ValueError("Tray settings are still being saved")
        owned = hide
        record_tray(owned)
    elif hide and not RECEIPT.exists():
        record_tray(False)
    return "cirrove" in updated, owned, True


def folio_state(installed):
    target = DATA / FOLIO
    try:
        if folio.checked_installation(DATA, target):
            return "active"
        if target.exists() or target.is_symlink():
            return "custom"
    except ERRORS:
        return "custom"
    if not installed:
        return "absent"
    return "packaged" if (SYSTEM / FOLIO / "manifest.json").is_file() else "available"


def probe(args):
    has_cli = bool(shutil.which("cirrove"))
    has_folio = bool(shutil.which("folio"))
    has_files = bool(shutil.which("nautilus"))
    has_yazi = bool(shutil.which("yazi"))
    helper = next((p for p in (HOME / ".local/lib/cirrove/cirrove-yazi-plugin",
                               Path("/usr/lib/cirrove/cirrove-yazi-plugin"))
                   if p.is_file() and os.access(p, os.X_OK)), None)
    failed = False
    try:
        # A manual opt-out must survive the next automatic refresh.
        if args.stop_auto:
            stop_auto(args.command)
        if args.command == "folio-disable":
            folio.install(DATA, None, remove=True)
        elif args.command == "folio-enable" or (args.auto_folio and has_cli and has_folio):
            folio.install(DATA, None)
        elif args.command.startswith("yazi-"):
            if not helper:
                raise ValueError("Missing Yazi helper")
            subprocess.run([helper, args.command.split("-")[1]], check=True, timeout=5,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except ERRORS:
        failed = True
    try:
        if failed and args.stop_auto:
            # Do not relinquish ownership after a failed opt-out.
            hidden = owned = available = False
        else:
            hidden, owned, available = tray(args.hide_tray or args.command == "hide-tray",
                                            args.command == "restore-tray")
    except ERRORS:
        hidden = owned = available = False
        failed |= args.command in ("hide-tray", "restore-tray")
    yazi = "absent"
    if has_yazi:
        if all((YAZI / name).is_file() for name in ("main.lua", "helper.py")):
            yazi = "active"
        elif helper:
            yazi = "available"
    return dict(cirroveInstalled=has_cli, desktopInstalled=bool(shutil.which("cirrove-desktop")),
                folioInstalled=has_folio, folioPluginState=folio_state(has_folio),
                nautilusInstalled=has_files, nautilusExtensionActive=has_files and any(
                    (base / "nautilus-python/extensions/cirrove.py").is_file() for base in (DATA, SYSTEM)),
                strataActive=(CONFIG / "strata/providers/cirrove/provider.json").is_file(),
                yaziInstalled=has_yazi, yaziPluginState=yazi, trayHidden=hidden,
                trayOwned=owned, trayAvailable=available, failed=failed)


if __name__ == "__main__":
    if sys.argv[1:] == ["--_write-tray-worker"]:
        try:
            result = capture_tray(shell_config_path(), json.load(sys.stdin))
        except ValueError as error:
            result = {"committed": False, "pinned": [], "error": str(error)}
        except (OSError, subprocess.SubprocessError):
            result = {"committed": False, "pinned": [], "error": "Tray command failed"}
        print(json.dumps(result))
        sys.exit(0)

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("probe", "folio-enable", "folio-disable",
                                            "yazi-enable", "yazi-disable", "hide-tray", "restore-tray"))
    parser.add_argument("--auto-folio", action="store_true")
    parser.add_argument("--hide-tray", action="store_true")
    parser.add_argument("--stop-auto", action="store_true")
    args = parser.parse_args()
    if args.stop_auto and args.command not in ("folio-disable", "restore-tray"):
        parser.error("--stop-auto requires folio-disable or restore-tray")
    state = probe(args)
    print(json.dumps(state))
    sys.exit(int(state["failed"] and args.command != "probe"))
