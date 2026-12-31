#!/usr/bin/python3
"""Read desktop integration state and apply explicitly requested user-level changes."""
import argparse
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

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
BAR_SECTIONS = ("left", "centerBegin", "center", "centerEnd", "right", "tray")
ERRORS = (OSError, ValueError, TypeError, subprocess.SubprocessError)


def tray_owned():
    if not RECEIPT.exists():
        return False
    if not folio.trusted(STATE) or not folio.trusted(RECEIPT):
        raise ValueError("Untrusted tray receipt")
    state = json.loads(RECEIPT.read_text())
    return isinstance(state, dict) and state.get("added_tray_hidden") is True


def record_tray(owned):
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    if not folio.trusted(STATE):
        raise ValueError("Untrusted tray state directory")
    STATE.chmod(0o700)
    with tempfile.NamedTemporaryFile(mode="w", dir=STATE, delete=False) as stream:
        json.dump({"added_tray_hidden": owned}, stream)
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


def shell_config_path(*, allow_xdg_only=False):
    # The shell and omarchy-shell-config always use HOME, even with XDG set.
    home = HOME / ".config/omarchy/shell.json"
    xdg = CONFIG / "omarchy/shell.json"
    if xdg != home and (xdg.exists() or xdg.is_symlink()):
        if allow_xdg_only and not has_shell_settings(home):
            return xdg
        raise ValueError("Ambiguous shell settings")
    return home


def bar_sections(document):
    if not isinstance(document, dict) or not isinstance(document.get("bar", {}), dict):
        raise ValueError("Invalid shell settings")
    layout = document.get("bar", {}).get("layout", {})
    if not isinstance(layout, dict) or any(
            key not in BAR_SECTIONS or not isinstance(rows, list) for key, rows in layout.items()):
        raise ValueError("Invalid bar layout")
    return [layout[key] for key in BAR_SECTIONS if key in layout]


def layout_hidden(path):
    document = json.loads(path.read_text(encoding="utf-8"))
    trays = [entry for rows in bar_sections(document) for entry in rows
             if entry == "omarchy.tray" or (isinstance(entry, dict) and entry.get("id") == "omarchy.tray")]
    if len(trays) > 1:
        raise ValueError("Ambiguous tray layout")
    if not trays:
        return []
    if not isinstance(trays[0], dict):
        raise ValueError("Tray widget entry must be an object")
    return trays[0].get("hidden", [])


def tray_hidden(path):
    # A shorthand widget before the tray makes bar get fail just like an unset key.
    if has_shell_settings(path):
        return layout_hidden(path)
    result = subprocess.run(["omarchy", "bar", "get", "omarchy.tray", "hidden"],
                            capture_output=True, timeout=3)
    if result.returncode == 1 and not result.stdout.strip() and not result.stderr.strip():
        base = Path(os.environ.get("OMARCHY_PATH") or "/usr/share/omarchy")
        return layout_hidden(base / "config/omarchy/shell.json")
    result.check_returncode()
    return json.loads(result.stdout)


def tray_items(shell_config=None):
    items = tray_hidden(shell_config if shell_config is not None else shell_config_path())
    if not isinstance(items, list) or not all(isinstance(item, str) for item in items):
        raise ValueError("Invalid tray settings")
    return items


def tray(hide=False, restore=False):
    if not shutil.which("omarchy"):
        return False, False, False
    items = tray_items()
    owned = tray_owned()
    if owned and "cirrove" not in items:
        # The user restored the icon elsewhere. Relinquish ownership.
        record_tray(False)
        owned = False
    updated = items.copy()
    if hide and "cirrove" not in items:
        # Fail before changing the tray if the receipt cannot be written.
        record_tray(False)
        updated.append("cirrove")
    elif restore and owned:
        updated.remove("cirrove")
    if updated != items:
        subprocess.run(["omarchy", "bar", "set", "omarchy.tray", "hidden", json.dumps(updated), "--json"],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=3, check=True)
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
            # Even changing the automatic setting writes to the same layout.
            tray_items()
            key = {"folio-disable": "autoSyncFolio", "restore-tray": "hideDuplicateTray"}[args.command]
            subprocess.run(["omarchy", "bar", "set", "io.github.dandiccf.cirrove", key, "false", "--json"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=3, check=True)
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
        hidden, owned, available = tray(args.hide_tray or args.command == "hide-tray",
                                        args.command == "restore-tray" and not failed)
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
