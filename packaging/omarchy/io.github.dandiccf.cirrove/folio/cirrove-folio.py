#!/usr/bin/python3
"""Folio commands for Cirrove. Selected paths are resolved by the local daemon."""

import argparse
import hashlib
import json
import os
import time
from pathlib import Path

from cirrove_provider import (Provider, browser_identity, describe, exchange, launch_browser,
                              launch_share_dialog, locate, open_in_browser,
                              open_item_sharing_in_browser, pin_identity, pin_request,
                              sharing_identity, valid_path)

PROVIDERS = {"onedrive": "OneDrive", "googledrive": "Google Drive", "dropbox": "Dropbox",
             "nextcloud": "Nextcloud", "icloud": "iCloud Drive",
             "ext.cirrove.s3": "S3 Storage", "ext.cirrove.webdav": "WebDAV"}
CONTROL_ERRORS = (OSError, ValueError, TypeError, KeyError, AttributeError)


def socket_address():
    runtime = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    return os.path.join(runtime, "cirrove/control.sock")


def mounted_accounts(accounts):
    return [account for account in accounts if isinstance(account, dict) and account.get("mounted") is True
            and locate(accounts, account.get("mount_path"))]


def translations(language):
    # Folio translates labels and templates, but never the values in details.
    code = language.replace("_", "-").split(".")[0]
    for locale in ("de", "es", "fr", "pt-BR", "ja", "zh-CN"):
        if code == locale or code.split("-")[0] == locale.split("-")[0]:
            return json.loads((Path(__file__).parent / "i18n" / (locale + ".json")).read_text())
    return {}


def details(state, language):
    catalog = translations(language)
    message, _, progress = describe(state).partition(" · fetching ")
    if state.get("kind") == "folder" and state.get("pinned") and not state.get("cached_only"):
        message = ("Offline pin inherited from a parent folder" if state["pinned"] == "inherited"
                   else "Folder pinned for offline access")
    if progress:
        message += " · fetching %1"
    return [["Cirrove availability", catalog.get(message, message).replace("%1", progress)]]


def account_status(account, transfers):
    state = account.get("state")
    if state == "sign_in_required":
        return "Sign-in required", "sign in", "error"
    if (account.get("failed_uploads") or account.get("stuck_changes") or account.get("save_refusal")
            or account.get("recovery_only") or state in ("linked_updates_unavailable", "error", "conflict")
            or not account.get("mounted")):
        return "Needs review", "needs review", "error"
    if (state in ("starting", "updating", "updating_or_offline", "syncing")
            or account.get("unconfirmed_changes") or transfers):
        return "Syncing", "syncing", "warning"
    return "Ready", None, None


def poll(provider, language):
    accounts, _ = provider.mounts()
    mounted = mounted_accounts(accounts)
    actions = ["pin", "unpin"] if any(pin_identity(a) for a in mounted) else []
    if provider.browser and any(browser_identity(a) for a in mounted):
        actions.append("open-in-browser")
    if provider.sharing and any(sharing_identity(a) for a in mounted):
        actions.extend(["manage-sharing", "share-cirrove"])

    catalog = translations(language)
    rows = []
    for account in accounts:
        if not isinstance(account, dict):
            continue
        path = account.get("mount_path")
        if not valid_path(path) or "//" in path or path.endswith("/"):
            continue
        if account.get("mounted") is not True and (account.get("enabled") is False
                or account.get("state") in (None, "disabled", "unmounted", "ready")):
            continue
        title = PROVIDERS.get(account.get("provider"), account.get("provider") or "Cirrove")
        jobs = [job for job in account.get("jobs", [])
                if job.get("state") in ("running", "stopping")]
        transfers = account.get("active_transfers", 0) + len(jobs)
        progress = [sum(job.get(field, 0) for job in jobs) for field in ("files_done", "bytes_done")]
        # Journal activity excludes verification, already in unconfirmed_changes.
        activity = account.get("activity") or {}
        pending = [activity.get(key, 0) for key in ("pending_uploads", "pending_mutations")]
        status, badge, tone = account_status(account, transfers or any(pending))
        item = {"id": account.get("account_id") or path, "icon": "cirrove.svg",
                "name": account.get("label") or account.get("drive") or title,
                "subtitle": ["%1 · " + status, title] if badge else title,
                "details": [["Provider", title], ["Status", catalog.get(status, status)], ["Folder", path]],
                "open": {"path": path}}
        place = {"path": path, "icon": "cirrove.svg"}
        if badge:
            place.update(status=badge, tone=tone)
        level = [account.get(k) for k in ("account_id", "drive_id", "root_id", "mounted", "state",
                                          "kept_generation", "unconfirmed_changes", "failed_uploads",
                                          "stuck_changes", "indexed_items")]
        rows.append((item, place, [*level, transfers, pending, progress, status]))
    if not rows:
        return {"actions": []}
    rows.sort(key=lambda row: (row[0]["name"].casefold(), row[0]["id"]))
    items, places, levels = zip(*rows)
    token = hashlib.sha256(json.dumps(levels, sort_keys=True).encode()).hexdigest()[:24]
    return {"actions": actions, "items": list(items), "places": list(places), "state": token}


def run(provider, command, path=None, language="en", launch=launch_browser, launch_dialog=launch_share_dialog):
    if command == "poll":
        try:
            return poll(provider, language)
        except CONTROL_ERRORS:
            return {"actions": []}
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
        # Folio terminates details after two seconds, including process startup.
        deadline = time.monotonic() + 1.4 if args.command == "details" else None
        result = run(Provider(args.socket, deadline=deadline), args.command, args.path,
                     os.environ.get("FOLIO_LANGUAGE", "en"))
    except CONTROL_ERRORS:
        result = {"poll": {"actions": []}, "details": []}.get(
            args.command, {"error": "Cirrove is unavailable. Check the Cirrove window."})
    print(json.dumps(result))


if __name__ == "__main__":
    main()
