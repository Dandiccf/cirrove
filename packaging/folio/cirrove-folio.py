#!/usr/bin/python3
"""Folio commands for Cirrove. Selected paths are resolved by the local daemon."""

import argparse
import json
import os

from cirrove_provider import (Provider, browser_identity, describe, exchange, launch_browser,
                              launch_share_dialog, locate, open_in_browser,
                              open_item_sharing_in_browser, pin_identity, pin_request,
                              sharing_identity, valid_path)

GERMAN_DETAILS = {
    "On demand": "Bei Bedarf",
    "Current version cached temporarily": "Aktuelle Version vorübergehend gespeichert",
    "Kept offline": "Offline verfügbar",
    "Kept offline through a folder": "Über einen Ordner offline verfügbar",
}
CONTROL_ERRORS = (OSError, ValueError, TypeError, KeyError)


def socket_address():
    runtime = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    return os.path.join(runtime, "cirrove/control.sock")


def mounted_accounts(provider):
    accounts, _ = provider.mounts()
    return [account for account in accounts if isinstance(account, dict) and account.get("mounted") is True
            and locate(accounts, account.get("mount_path"))]


def details(state, language):
    message = describe(state)
    german = language.replace("_", "-").split("-", 1)[0] == "de"
    if state.get("kind") == "folder" and state.get("pinned") and not state.get("cached_only"):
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


def run(provider, command, path=None, language="en", launch=launch_browser, launch_dialog=launch_share_dialog):
    if command == "poll":
        accounts = mounted_accounts(provider)
        actions = ["pin", "unpin"] if any(pin_identity(account) for account in accounts) else []
        if provider.browser and any(browser_identity(account) for account in accounts):
            actions.append("open-in-browser")
        if provider.sharing and any(sharing_identity(account) for account in accounts):
            actions.append("manage-sharing")
        return {"actions": actions}
    if not valid_path(path):
        return [] if command == "details" else {"error": "Choose an item in a mounted Cirrove drive."}

    if command == "open-in-browser":
        # The daemon resolves the path, including names changed only locally.
        accounts, _ = provider.mounts(fresh=True)
        located = locate(accounts, path)
        if not located:
            return {"error": "Choose an item in a mounted Cirrove drive."}
        if not provider.browser or not browser_identity(located[0]):
            return {"error": "Cirrove cannot open items from this drive in the browser."}
        failure = open_in_browser(provider.address, *located, launch=launch)
        return {"error": failure} if failure else {"notice": "Opened in the browser."}

    if command == "manage-sharing":
        accounts, _ = provider.mounts(fresh=True)
        located = locate(accounts, path)
        if not located:
            return {"error": "Choose an item in a mounted Cirrove drive."}
        if not provider.sharing or not sharing_identity(located[0]):
            return {"error": "Cirrove cannot manage sharing for items on this drive."}
        if launch_dialog(provider.address, path):
            return {"notice": "Opened sharing options in Cirrove."}
        failure = open_item_sharing_in_browser(provider.address, *located, launch=launch)
        return {"error": failure} if failure else {"notice": "Opened sharing in the browser."}

    entries = provider.states([path], fresh=True)
    if not entries:
        return [] if command == "details" else {"error": "Cirrove could not resolve this item from its local index."}
    _, account, relative, state = entries[0]
    if command == "details":
        return details(state, language)
    body = pin_request(account, relative, state)
    if not body:
        return {"error": "Choose an item in a mounted Cirrove drive."}
    if command == "unpin" and state.get("pinned") != "direct":
        return {"error": "This item has no direct offline pin. A folder pin applies from its original folder."}
    if command == "pin" and state.get("can_pin") is not True:
        return {"error": "Cirrove cannot keep this item offline."}

    try:
        response = exchange(provider.address, command + "-selected", body)
    except CONTROL_ERRORS:
        return {"error": "Cirrove could not confirm the change. Check its status before trying again."}
    if response.get("accepted") is not True:
        return {"error": "Cirrove did not accept the offline request."}
    return {"notice": "Offline download requested in Cirrove." if command == "pin"
            else "Offline pin removed in Cirrove."}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--socket", default=socket_address())
    parser.add_argument("command", choices=("poll", "details", "pin", "unpin", "open-in-browser", "manage-sharing"))
    parser.add_argument("path", nargs="?")
    args = parser.parse_args()
    try:
        result = run(Provider(args.socket), args.command, args.path, os.environ.get("FOLIO_LANGUAGE", "en"))
    except CONTROL_ERRORS:
        result = {"poll": {"actions": []}, "details": []}.get(
            args.command, {"error": "Cirrove is unavailable. Check the Cirrove window."})
    print(json.dumps(result))


if __name__ == "__main__":
    main()
