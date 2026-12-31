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

HERE = Path(__file__).resolve().parent
# The standalone shell plugin carries this same module beside its Folio payload.
BUNDLED = (HERE / "folio").is_dir()
PLUGIN = HERE / "folio" if BUNDLED else HERE.parent / "packaging/folio"
PROVIDER = PLUGIN / "cirrove_provider.py" if BUNDLED else PLUGIN.parent / "strata/cirrove-provider.py"
MARKER = ".cirrove-install.json"
ASSETS = {"cirrove-folio.py": PLUGIN / "cirrove-folio.py", "cirrove_provider.py": PROVIDER,
          "cirrove.svg": PLUGIN / "cirrove.svg",
          **{"i18n/" + p.name: p for p in sorted((PLUGIN / "i18n").glob("*.json"))}}
LEGACY = {"manifest.json", "cirrove-folio.py", "cirrove_provider.py", "i18n/de.json"}


class InstallError(ValueError):
    """An installer diagnostic with no account or socket details."""


def manifest(mounts, address, browser_mounts, sharing_mounts):
    command = ["/usr/bin/python3", "-B", "./cirrove-folio.py"]
    if address:
        command.extend(["--socket", address])

    def inside(paths):
        cloud = str(Path.home() / "Cloud") + "/"
        custom = {path.rstrip("/") + "/" for path in paths}
        return ["~/Cloud/", *sorted(path for path in custom if not path.startswith(cloud))]

    under = inside(mounts)
    browser_under = inside(browser_mounts)
    sharing_under = inside(sharing_mounts)

    def action(verb, label, scope):
        return {"id": verb, "label": label, "single": True, "under": scope, "command": [*command, verb]}

    sharing = action("manage-sharing", "Manage Sharing…", sharing_under)
    return {"folio": 1,
            "poll": {"command": [*command, "poll"], "every": 10},
            "section": {"title": "Cirrove", "rows": "all"},
            "details": {"command": [*command, "details"], "under": under},
            "actions": [
                action("pin", "Keep Offline", under),
                action("unpin", "Stop Keeping Offline", under),
                action("open-in-browser", "Open in Browser", browser_under),
                sharing, dict(sharing, id="share-cirrove", menu="share"),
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
    if not trusted(marker) or not marker.is_file():
        raise InstallError("The Folio plugin installation marker is untrusted.")
    recorded = json.loads(marker.read_text())
    if not isinstance(recorded, dict) or set(recorded) not in (LEGACY, {*ASSETS, "manifest.json"}):
        raise InstallError("The Folio plugin installation marker is invalid.")
    if entries != {MARKER, *(name.split("/")[0] for name in recorded)}:
        raise InstallError("The Folio plugin directory contains unexpected files. Installation stopped.")
    locale_dir = target / "i18n"
    locales = {name.split("/")[1] for name in recorded if name.startswith("i18n/")}
    if not trusted(locale_dir) or not locale_dir.is_dir() or {p.name for p in locale_dir.iterdir()} != locales:
        raise InstallError("The Folio plugin directory contains unexpected translations. Installation stopped.")
    for name, checksum in recorded.items():
        path = target / name
        if not trusted(path) or not path.is_file() or digest(path.read_bytes()) != checksum:
            raise InstallError("The Folio plugin has local edits. Installation stopped.")
    return recorded


def detected_mounts(address):
    # Load the existing Cirrove cached-status client, also shipped with the plugin.
    spec = importlib.util.spec_from_file_location("cirrove_provider", PROVIDER)
    provider = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = provider
    spec.loader.exec_module(provider)
    folio_spec = importlib.util.spec_from_file_location("cirrove_folio", PLUGIN / "cirrove-folio.py")
    folio = importlib.util.module_from_spec(folio_spec)
    folio_spec.loader.exec_module(folio)
    accounts, _ = provider.Provider(address or folio.socket_address()).mounts()
    accounts = folio.mounted_accounts(accounts)
    return ([account["mount_path"] for account in accounts],
            [account["mount_path"] for account in accounts
             if provider.browser_identity(account)],
            [account["mount_path"] for account in accounts if provider.sharing_identity(account)])


def checked_installation(data_home, target, create=False):
    for directory in (data_home, data_home / "folio", target.parent, target):
        if not directory.exists() and not directory.is_symlink():
            if not create:
                return False
            directory.mkdir(mode=0o700, parents=True)
        if not trusted(directory) or not directory.is_dir():
            raise InstallError("The Folio plugin directory is untrusted.")
    return verify(target)


def managed_socket(target, managed):
    data = (target / "manifest.json").read_bytes()
    if digest(data) != managed["manifest.json"]:
        raise InstallError("The Folio manifest changed during synchronization.")
    command = json.loads(data)["poll"]["command"]
    if not isinstance(command, list) or not all(isinstance(arg, str) for arg in command):
        raise InstallError("Invalid Folio poll command.")
    if "--socket" not in command:
        return None
    index = command.index("--socket") + 1
    if index >= len(command) or not os.path.isabs(command[index]):
        raise InstallError("Invalid Folio socket.")
    return command[index]


def install(data_home, address, remove=False):
    if not data_home.is_absolute() or (address is not None and not os.path.isabs(address)):
        raise InstallError("The data directory and Cirrove socket must be absolute paths.")
    target = data_home / "folio/plugins/cirrove"
    managed = checked_installation(data_home, target)
    if remove:
        if managed:
            for name in (*managed, MARKER):
                (target / name).unlink()
            (target / "i18n").rmdir()
            target.rmdir()
        return
    effective_address = managed_socket(target, managed) if address is None and managed else address
    try:
        scopes = detected_mounts(effective_address)
    except (OSError, ValueError, TypeError, KeyError, AttributeError):
        scopes = None
    if scopes is None and managed:
        # Keep custom scopes intact while the daemon is unreachable.
        return
    mounts, browser, sharing = scopes or ([], [], [])
    contents = {name: source.read_bytes() for name, source in ASSETS.items()}
    document = manifest(mounts, effective_address, browser, sharing)
    contents["manifest.json"] = (json.dumps(document, indent=2, ensure_ascii=False) + "\n").encode()
    checksums = {name: digest(data) for name, data in contents.items()}
    if managed == checksums:
        return
    # Socket I/O may have given another installer or a local editor time to act.
    if checked_installation(data_home, target, create=True) != managed:
        raise InstallError("The Folio installation changed during synchronization.")
    contents[MARKER] = (json.dumps(checksums) + "\n").encode()
    (target / "i18n").mkdir(mode=0o700, exist_ok=True)
    for name, data in contents.items():
        path = target / name
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".install-", delete=False) as stream:
            stream.write(data)
            os.fchmod(stream.fileno(), 0o700 if name == "cirrove-folio.py" else 0o600)
        os.replace(stream.name, path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-home", type=Path, default=Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share"))
    parser.add_argument("--socket")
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
