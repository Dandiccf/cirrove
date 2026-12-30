#!/usr/bin/python3
"""Install the optional Cirrove commands into Folio's user plugin directory."""

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PLUGIN = ROOT / "packaging/folio"
PROVIDER = ROOT / "packaging/strata/cirrove-provider.py"
MARKER = ".cirrove-install.json"
ASSETS = {"cirrove-folio.py": PLUGIN / "cirrove-folio.py",
          "cirrove_provider.py": PROVIDER, "i18n/de.json": PLUGIN / "de.json"}


class InstallError(ValueError):
    """An installer diagnostic with no account or socket details."""


def manifest(mounts, address, browser_mounts, sharing_mounts):
    # Folio v1 evaluates action scope in the manifest, not in the poll output.
    # Each activation also validates the selected path with the running daemon.
    command = ["/usr/bin/python3", "-B", "./cirrove-folio.py", "--socket", address]
    def inside(paths):
        return sorted({path.rstrip("/") + "/" for path in paths})

    under = inside(mounts)
    # The poll withholds these actions while the daemon cannot look up pages or
    # sharing options, so an updated daemon needs no new installation.
    browser = [
        {"id": "open-in-browser", "label": "Open in Browser",
         "command": [*command, "open-in-browser"],
         "under": inside(browser_mounts), "single": True},
    ] if browser_mounts else []
    sharing = [
        {"id": "manage-sharing", "label": "Manage Sharing…",
         "command": [*command, "manage-sharing"],
         "under": inside(sharing_mounts), "single": True},
    ] if sharing_mounts else []
    return {"folio": 1,
            "poll": {"command": [*command, "poll"]},
            "details": {"command": [*command, "details"], "under": under},
            "actions": [
                {"id": "pin", "label": "Keep Offline", "command": [*command, "pin"],
                 "under": under, "single": True},
                {"id": "unpin", "label": "Stop Keeping Offline", "command": [*command, "unpin"],
                 "under": under, "single": True},
                *browser,
                *sharing,
            ]}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def trusted(path):
    info = path.lstat()
    return not path.is_symlink() and info.st_uid == os.getuid() and info.st_mode & 0o022 == 0


def verify(target):
    marker = target / MARKER
    entries = {path.name for path in target.iterdir()}
    if not entries:
        return False
    if entries != {MARKER, "manifest.json", "cirrove-folio.py", "cirrove_provider.py", "i18n"}:
        raise InstallError("The Folio plugin directory contains unexpected files. Installation stopped.")
    locale_dir = target / "i18n"
    if not trusted(locale_dir) or not locale_dir.is_dir() or {p.name for p in locale_dir.iterdir()} != {"de.json"}:
        raise InstallError("The Folio plugin directory contains unexpected translations. Installation stopped.")
    if not trusted(marker) or not marker.is_file():
        raise InstallError("The Folio plugin installation marker is untrusted.")
    recorded = json.loads(marker.read_text())
    if not isinstance(recorded, dict) or set(recorded) != {*ASSETS, "manifest.json"}:
        raise InstallError("The Folio plugin installation marker is invalid.")
    for name, checksum in recorded.items():
        path = target / name
        if not trusted(path) or not path.is_file() or digest(path.read_bytes()) != checksum:
            raise InstallError("The Folio plugin has local edits. Installation stopped.")
    return True


def detected_mounts(address):
    # Load the existing Cirrove cached-status client, also shipped with the plugin.
    spec = importlib.util.spec_from_file_location("cirrove_provider", PROVIDER)
    provider = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = provider
    spec.loader.exec_module(provider)
    folio_spec = importlib.util.spec_from_file_location("cirrove_folio", PLUGIN / "cirrove-folio.py")
    folio = importlib.util.module_from_spec(folio_spec)
    folio_spec.loader.exec_module(folio)
    accounts = folio.mounted_accounts(provider.Provider(address))
    return ([account["mount_path"] for account in accounts],
            [account["mount_path"] for account in accounts
             if provider.browser_identity(account)],
            [account["mount_path"] for account in accounts if provider.sharing_identity(account)])


def install(data_home, address, remove=False):
    if not data_home.is_absolute() or not os.path.isabs(address):
        raise InstallError("The data directory and Cirrove socket must be absolute paths.")
    target = data_home / "folio/plugins/cirrove"
    if remove and not target.exists() and not target.is_symlink():
        return
    contents = {}
    if not remove:
        mounts, browser_mounts, sharing_mounts = detected_mounts(address)
        if not mounts:
            raise InstallError("No mounted accounts found on a daemon with cached file status.")
        contents = {name: source.read_bytes() for name, source in ASSETS.items()}
        contents["manifest.json"] = (json.dumps(manifest(mounts, address, browser_mounts, sharing_mounts), indent=2) + "\n").encode()
        contents[MARKER] = (json.dumps({name: digest(data) for name, data in contents.items()}) + "\n").encode()
    for directory in (data_home, data_home / "folio", target.parent, target):
        if directory.exists() or directory.is_symlink():
            if not trusted(directory) or not directory.is_dir():
                raise InstallError("The Folio plugin directory is untrusted.")
        else:
            directory.mkdir(mode=0o700, parents=True)
    managed = verify(target)
    if remove:
        if managed:
            for name in (*ASSETS, "manifest.json", MARKER):
                (target / name).unlink()
            (target / "i18n").rmdir()
            target.rmdir()
        return
    (target / "i18n").mkdir(mode=0o700, exist_ok=True)
    for name, data in contents.items():
        path = target / name
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".install-", delete=False) as stream:
            stream.write(data)
        os.replace(stream.name, path)


def main():
    runtime = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-home", type=Path, default=Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share"))
    parser.add_argument("--socket", default=os.path.join(runtime, "cirrove/control.sock"))
    parser.add_argument("--remove", action="store_true")
    args = parser.parse_args()
    try:
        sys.dont_write_bytecode = True
        install(args.data_home, args.socket, args.remove)
    except InstallError as error:
        print(error, file=sys.stderr)
        return 1
    except (OSError, ValueError, TypeError, KeyError):
        # A daemon or socket error can contain private paths.
        print("Folio plugin could not be changed. Check Cirrove and the user plugin directory.", file=sys.stderr)
        return 1
    print("Cirrove Folio plugin removed." if args.remove else "Cirrove Folio plugin installed. Press F5 in Folio.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
