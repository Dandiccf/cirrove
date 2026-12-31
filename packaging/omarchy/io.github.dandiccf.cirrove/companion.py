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


def tray(hide=False, restore=False):
    if not shutil.which("omarchy"):
        if hide or restore:
            raise ValueError("Missing Omarchy CLI")
        return False, False, False
    owned, pending = tray_state()
    # Only a confirmed tray can establish that the user restored the icon.
    items = tray_items(require_tray=bool(hide or restore or owned or pending))
    hidden = "cirrove" in items
    if pending:
        deadline = pending["started_at"] + 30.0
        if pending["op"] == "hide":
            # A later user edit must not give us permission to undo their choice.
            path = shell_config_path()
            mtime = path.stat().st_mtime if has_shell_settings(path) else None
            owned = hidden and items == pending["expected"] and (mtime is None or mtime <= deadline)
            complete = hidden
        else:
            owned = hidden
            complete = not hidden
        if complete or time.time() > deadline:
            record_tray(owned)
    elif owned and not hidden and not hide:
        owned = False
        record_tray(False)

    updated = items.copy()
    if hide and not hidden:
        updated.append("cirrove")
    elif restore and owned and hidden:
        updated = [item for item in items if item != "cirrove"]
    if updated != items:
        record_tray(owned, {"op": "hide" if hide else "restore",
                            "expected": updated, "started_at": time.time()})

        def verify():
            if tray_items(require_tray=True) != updated:
                raise ValueError("Tray settings did not persist")

        subprocess.run(["omarchy", "bar", "set", "omarchy.tray", "hidden", json.dumps(updated), "--json"],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=3, check=True)
        wait_until(verify, timeout=1.5)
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
