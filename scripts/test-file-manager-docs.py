#!/usr/bin/env python3
"""Hold the file-manager promise to what the code actually offers.

M5 line 292 carries one rule with teeth: no control and no state may be
reachable only through one file manager. Everything either file-manager
integration can do has to be reachable from the command line too, or a person
using another manager loses something.

This asserts the rule rather than the prose. Every user-facing daemon verb the
Files and Dolphin integrations speak must correspond to a CLI command.

The lighter checks are that the decision and the published list still exist:
a deferral nobody can find is indistinguishable from neglect.
"""

import ast
import re
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXTENSION = ROOT / "packaging/nautilus/cirrove.py"
DOLPHIN = [path for path in (ROOT / "packaging/dolphin").glob("*.cpp")
           if not path.name.endswith("tests.cpp")]
DESKTOP = ROOT / "docs/desktop.md"
ADR = ROOT / "docs/adr/0010-file-managers-and-dolphin.md"
CLI = ROOT / "crates/cirrove-service/src/bin/cirrove.rs"

def extension_verbs():
    """Include multiline calls and hyphenated verbs in both request helpers."""
    verbs = set()
    for call in ast.walk(ast.parse(EXTENSION.read_text())):
        if not isinstance(call, ast.Call) or not isinstance(call.func, ast.Name):
            continue
        if call.func.id not in {"request", "request_async", "request_mutation_async"}:
            continue
        arg = call.args[0]
        for verb in (arg.body, arg.orelse) if isinstance(arg, ast.IfExp) else (arg,):
            if not isinstance(verb, ast.Constant) or not isinstance(verb.value, str):
                raise AssertionError(f"unrecognised request verb at line {call.lineno}")
            verbs.add(verb.value)
    return verbs


def cli_verbs():
    """The CLI's subcommands, as clap renders them in --help."""
    out = subprocess.run(
        ["cargo", "run", "-q", "--bin", "cirrove", "--", "--help"],
        cwd=ROOT, capture_output=True, text=True, timeout=600,
    )
    if out.returncode != 0:
        raise AssertionError(f"cirrove --help failed:\n{out.stderr[-2000:]}")
    verbs = set()
    inside = False
    for line in out.stdout.splitlines():
        if line.startswith("Commands:"):
            inside = True
            continue
        if inside:
            if not line.startswith("  "):
                break
            word = line.strip().split(" ", 1)[0]
            if word:
                verbs.add(word)
    return verbs


def dolphin_verbs():
    """Queries and actions exposed by the KF6 plugins.

    `subscribe` is an invalidation channel and `capabilities` asks what the
    daemon can do. Neither is a user-visible control or state of its own, so
    they do not belong to this parity check.
    """
    source = "\n".join(path.read_text() for path in DOLPHIN)
    # The paths member of a selected request is a JSON key, not a verb.
    source = re.sub(r'\{\s*QStringLiteral\("paths"\)\s*,', '{', source)
    return set(re.findall(r'QStringLiteral\("(status|paths|paths-selected|pin|unpin|pin-selected|unpin-selected|item-web-url|item-sharing|create-share-link)"\)', source))


class FileManagerPromise(unittest.TestCase):
    def test_onedrive_access_and_checked_delete_are_included(self):
        self.assertTrue({"item-access", "delete-checked", "delete-permanently"} <= extension_verbs())

    def test_both_menus_bind_offline_actions_to_the_mount(self):
        for verbs in (extension_verbs(), dolphin_verbs()):
            self.assertTrue({"paths-selected", "pin-selected", "unpin-selected"} <= verbs)
            self.assertFalse({"paths", "pin", "unpin"} & verbs)

    def test_both_menus_open_items_in_the_browser(self):
        for verbs in (extension_verbs(), dolphin_verbs()):
            self.assertIn("item-web-url", verbs)

    def test_both_menus_manage_sharing(self):
        for verbs in (extension_verbs(), dolphin_verbs()):
            self.assertTrue({"item-sharing", "create-share-link"} <= verbs)

    def test_the_extension_speaks_no_verb_the_command_line_lacks(self):
        extension = (extension_verbs() | dolphin_verbs()) - {"capabilities"}
        self.assertTrue(extension, "found no verbs in the extension; the pattern has rotted")
        cli = cli_verbs()
        # The CLI selects the checked wire verb for OneDrive automatically.
        # onedrive_delete_cli.rs exercises this branch against a private socket.
        # The menus also send mount identity for the same two offline actions.
        commands = {"paths-selected": "paths", "delete-checked": "delete-permanently",
                    "pin-selected": "pin", "unpin-selected": "unpin",
                    "item-web-url": "open-in-browser",
                    "item-sharing": "share", "create-share-link": "share"}
        only_in_files = sorted({commands.get(verb, verb) for verb in extension} - cli)
        self.assertEqual(
            only_in_files, [],
            "these are reachable from Files but not from the command line, which "
            "breaks M5's rule that no control or state may be reachable only "
            "through one file manager -- and with it the Dolphin deferral in "
            f"ADR 0010: {only_in_files}",
        )

    def test_the_dolphin_decision_is_findable(self):
        self.assertTrue(ADR.exists(), "ADR 0010 is gone; the Dolphin decision is unrecorded")
        self.assertIn(
            "adr/0010-file-managers-and-dolphin.md", DESKTOP.read_text(),
            "the desktop notes no longer point at the Dolphin decision",
        )

    def test_the_access_guarantee_is_stated(self):
        text = DESKTOP.read_text()
        self.assertIn(
            "Every file manager can use the mount", text,
            "M5 line 292 requires saying that unsupported managers still reach "
            "mounted files; that sentence is gone",
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
