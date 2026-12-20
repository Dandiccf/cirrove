#!/usr/bin/python3
"""Folio commands for Cirrove. Selected paths are resolved by the local daemon."""

import argparse
import json
import os

from cirrove_provider import Provider, describe, exchange, valid_path

STATUS = {
    "ready": "Mounted",
    "starting": "Starting",
    "sign_in_required": "Sign in again",
    "updating_or_offline": "Updating or offline",
}
GERMAN_DETAILS = {
    "On demand": "Bei Bedarf",
    "Kept offline": "Offline verfügbar",
    "Kept offline through a folder": "Über einen Ordner offline verfügbar",
}
CONTROL_ERRORS = (OSError, ValueError, TypeError, KeyError)


def socket_address():
    runtime = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    return os.path.join(runtime, "cirrove/control.sock")


def mounted_accounts(provider):
    accounts, _ = provider.mounts()
    return [account for account in accounts if account.get("mounted") is True
            and account.get("account_id") and account.get("label")
            and valid_path(account.get("mount_path")) and account["mount_path"].strip("/")]


def poll(provider):
    items = []
    for account in mounted_accounts(provider):
        item = {"id": account["account_id"], "name": account["label"],
                "icon": "drive", "open": {"path": account["mount_path"]}}
        status = STATUS.get(account.get("state"))
        if status:
            item["subtitle"] = status
        items.append(item)
    return {"items": items, "actions": ["pin", "unpin"] if items else []}


def details(state, language):
    message = describe(state)
    german = language.replace("_", "-").split("-", 1)[0] == "de"
    if state.get("kind") == "folder" and state.get("pinned"):
        if state["pinned"] == "inherited":
            message = "Offline-Vormerkung vom übergeordneten Ordner" if german else "Offline pin inherited from a parent folder"
        else:
            message = "Offline-Vormerkung für Ordner" if german else "Folder pinned for offline access"
    elif german:
        summary, _, progress = message.partition(" · fetching ")
        if progress:
            pending = "Über einen Ordner für offline vorgemerkt" if state.get("pinned") == "inherited" else "Für offline vorgemerkt"
            message = f"{pending} · Download {progress}"
        else:
            message = GERMAN_DETAILS[summary]
    return [["Cirrove availability", message]]


def run(provider, command, path=None, language="en"):
    if command == "poll":
        return poll(provider)
    if not valid_path(path):
        return [] if command == "details" else {"error": "Choose an item in a mounted Cirrove drive."}

    entries = provider.states([path], fresh=True)
    if not entries:
        return [] if command == "details" else {"error": "Cirrove could not resolve this item from its local index."}
    _, account, relative, state = entries[0]
    if command == "details":
        return details(state, language)
    if not relative:
        return {"error": "Choose an item in a mounted Cirrove drive."}
    if command == "unpin" and state.get("pinned") != "direct":
        return {"error": "This item has no direct offline pin. A folder pin applies from its original folder."}
    if command == "pin" and state.get("can_pin") is not True:
        return {"error": "Cirrove cannot keep this item offline."}

    try:
        response = exchange(provider.address, command, {"label": account["label"], "path": relative,
                            "recursive": command == "pin" and state["kind"] == "folder"})
    except CONTROL_ERRORS:
        return {"error": "Cirrove could not confirm the change. Check its status before trying again."}
    if response.get("accepted") is not True:
        return {"error": "Cirrove did not accept the offline request."}
    return {"notice": "Offline download requested in Cirrove." if command == "pin"
            else "Offline pin removed in Cirrove."}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--socket", default=socket_address())
    parser.add_argument("command", choices=("poll", "details", "pin", "unpin"))
    parser.add_argument("path", nargs="?")
    args = parser.parse_args()
    try:
        result = run(Provider(args.socket), args.command, args.path, os.environ.get("FOLIO_LANGUAGE", "en"))
    except CONTROL_ERRORS:
        result = {"poll": {"items": [], "actions": []}, "details": []}.get(
            args.command, {"error": "Cirrove is unavailable. Check the Cirrove window."})
    print(json.dumps(result))


if __name__ == "__main__":
    main()
