#!/usr/bin/python3
"""Exercise the actual tray process against two synthetic accounts on a private bus.

Run with /usr/bin/python3 scripts/test-tray-activity-session.py PATH_TO_TRAY.
Requires dbus-python and dbus-run-session. Never connects to an installed service.
"""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time
import xml.etree.ElementTree as ET

NAME = "io.github.Dandiccf.Cirrove.Tray"


def serve(listener, closed, errors, root):
    """Each subscription starts with both accounts. Only status and recent queries are allowed."""
    streams = []
    listener.settimeout(0.2)
    try:
        while not closed.is_set():
            try:
                connection, _ = listener.accept()
            except TimeoutError:
                continue
            connection.settimeout(2)
            with connection.makefile("rb") as reader:
                line = reader.readline(4096)
            if line == b"subscribe\n":
                streams.append(connection)
                for label in ("north", "south"):
                    mount_path = str(root / "mounts" / label)
                    account_event = dict(event="account", account_id=label, label=label,
                                         state="ready", enabled=True, mounted=True, stuck_changes=1)
                    mount_event = dict(event="mount", account_id=label, label=label,
                                       mount_path=mount_path, mounted=True)
                    connection.sendall(json.dumps(account_event).encode() + b"\n")
                    connection.sendall(json.dumps(mount_event).encode() + b"\n")
                connection.sendall(b'{"event":"ready"}\n')
            elif line == b"status\n":
                with connection:
                    accounts = [
                        dict(
                            account_id=label,
                            label=label,
                            provider="microsoft",
                            account=f"{label}@example.invalid",
                            tenant="tenant",
                            drive="OneDrive",
                            drive_id=f"drive-{label}",
                            root_id="root",
                            mount_path=str(root / "mounts" / label),
                            enabled=True,
                            mounted=True,
                            state="ready",
                            feeds=[],
                            stuck_changes=1,
                            indexed_feeds=1,
                            indexed_items=0,
                        )
                        for label in ("north", "south")
                    ]
                    reply = dict(
                        version="0.5.1",
                        milestone="6",
                        indexed_feeds=2,
                        indexed_items=0,
                        active_mounts=2,
                        accounts=accounts,
                    )
                    connection.sendall(json.dumps(reply).encode() + b"\n")
            else:
                with connection:
                    if not line.startswith(b"recent "):
                        raise RuntimeError(f"unexpected control request: {line!r}")
                    label = json.loads(line[7:])["label"]
                    if label not in ("north", "south"):
                        raise RuntimeError("unexpected account")
                    recent = [dict(id=str(i), at_unix=1, kind="file", name=f"sample-{label}-{i}")
                              for i in range(2 if label == "north" else 4)]
                    connection.sendall(json.dumps(dict(remote=recent)).encode() + b"\n")
    except Exception as error:
        errors.append(error)
    finally:
        for stream in streams:
            stream.close()


def exercise(binary, root):
    import dbus
    from dbus.mainloop.glib import DBusGMainLoop
    from gi.repository import GLib

    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    if bus.name_has_owner(NAME):
        raise RuntimeError("expected an empty private bus")
    observed_new_status = []

    def capture_sni_signals(connection, message):
        if (
            message.get_type() == dbus.lowlevel.MESSAGE_TYPE_SIGNAL
            and message.get_interface() == "org.kde.StatusNotifierItem"
            and message.get_member() == "NewStatus"
        ):
            observed_new_status.append((message.get_signature(), list(message.get_args_list())))
        return dbus.lowlevel.HANDLER_RESULT_NOT_YET_HANDLED

    bus.add_match_string("type='signal',interface='org.kde.StatusNotifierItem',member='NewStatus'")
    bus.add_message_filter(capture_sni_signals)
    marker = root / "hide-recent-activity"
    control = root / "fixture.sock"
    closed = threading.Event()
    errors = []
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(control))
        listener.listen()
        worker = threading.Thread(target=serve, args=(listener, closed, errors, root), daemon=True)
        worker.start()
        try:
            for run in range(4):
                hidden = bool(run % 2)
                if hidden:
                    marker.touch(mode=0o600)
                else:
                    marker.unlink(missing_ok=True)
                previous = None
                tray = subprocess.Popen([binary, "--socket", str(control), "--state-dir", str(root)])
                try:
                    deadline = time.monotonic() + 8
                    while not bus.name_has_owner(NAME):
                        if tray.poll() is not None or time.monotonic() > deadline:
                            raise RuntimeError("tray failed to start")
                        time.sleep(0.05)
                    # dbus-python falls back to guessed signatures on malformed
                    # introspection XML. A stricter shell may reject the item.
                    for path in ("/MenuBar", "/StatusNotifierItem"):
                        proxy = bus.get_object(NAME, path, introspect=False)
                        xml = dbus.Interface(proxy, "org.freedesktop.DBus.Introspectable").Introspect()
                        tree = ET.fromstring(xml)
                        if path == "/StatusNotifierItem":
                            sni_iface = next(
                                (el for el in tree.findall("interface")
                                 if el.get("name") == "org.kde.StatusNotifierItem"),
                                None,
                            )
                            new_status_sig = None if sni_iface is None else next(
                                (el for el in sni_iface.findall("signal")
                                 if el.get("name") == "NewStatus"),
                                None,
                            )
                            args = [] if new_status_sig is None else [
                                a.get("type") for a in new_status_sig.findall("arg")
                            ]
                            if args != ["s"]:
                                raise RuntimeError(
                                    f"StatusNotifierItem.NewStatus must introspect signature ['s'], got {args!r}"
                                )
                    menu = dbus.Interface(bus.get_object(NAME, "/MenuBar"), "com.canonical.dbusmenu")
                    props = dbus.Interface(bus.get_object(NAME, "/StatusNotifierItem"),
                                           "org.freedesktop.DBus.Properties")
                    for step in range(13):
                        if step:
                            hidden = not hidden
                            if hidden:
                                marker.touch(mode=0o600)
                            else:
                                marker.unlink()
                        deadline = time.monotonic() + 4
                        while True:
                            if errors:
                                raise errors[0]
                            revision, layout = menu.GetLayout(0, -1, [])
                            tip = str(props.Get("org.kde.StatusNotifierItem", "ToolTip")[3])
                            drawn = str(layout)
                            if "sample-" in tip or (hidden and (
                                    "sample-" in drawn or "Recent activity" in tip
                                    or "Recent activity" in drawn)):
                                raise RuntimeError("activity privacy violation")
                            ready = drawn.count("Discard 1 change") == 2
                            if not hidden:
                                ready &= all(f"sample-{label}-{i}" in drawn
                                             for label, n in (("north", 2), ("south", 4))
                                             for i in range(n))
                                ready &= all(f"Recent activity: {n}" in tip for n in (2, 4))
                            if ready and (not step or revision != previous):
                                break
                            if time.monotonic() > deadline:
                                raise RuntimeError(f"tray did not refresh on run {run}, step {step}")
                            time.sleep(0.05)
                        previous = revision
                    ctx = GLib.MainContext.default()
                    while ctx.iteration(False):
                        pass
                    if not observed_new_status:
                        raise RuntimeError("expected NewStatus(s) signals on org.kde.StatusNotifierItem")
                    bad_sigs = [item for item in observed_new_status if item[0] != "s"]
                    if bad_sigs:
                        raise RuntimeError(
                            f"NewStatus emitted invalid D-Bus signature(s) instead of 's': {bad_sigs[:3]!r}"
                        )
                    if not any(args == ["NeedsAttention"] for _, args in observed_new_status):
                        raise RuntimeError(
                            f"NewStatus never announced 'NeedsAttention': {observed_new_status[:5]!r}"
                        )
                    observed_new_status.clear()
                    print(f"session {run + 1}: startup and 12 visibility transitions passed", flush=True)
                finally:
                    tray.terminate()
                    tray.wait(timeout=5)
        finally:
            closed.set()
            worker.join(timeout=3)
        if errors:
            raise errors[0]


if __name__ == "__main__":
    if len(sys.argv) == 2:
        subprocess.run(["dbus-run-session", "--", sys.executable, __file__,
                        "--private", str(Path(sys.argv[1]).resolve())], check=True)
    elif len(sys.argv) == 3 and sys.argv[1] == "--private":
        with tempfile.TemporaryDirectory(prefix="tray-") as directory:
            os.environ.update(HOME=directory, XDG_RUNTIME_DIR=directory)
            exercise(sys.argv[2], Path(directory))
    else:
        sys.exit(__doc__)
