#!/usr/bin/python3
"""Verify Cirrove's native Omarchy shell plugin, design guidelines, UI safety rules, and installer."""

from __future__ import annotations

from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

from folio_test_socket import status_socket

ROOT = Path(__file__).resolve().parents[1]
OMARCHY_DIR = ROOT / "packaging/omarchy"
PLUGIN_DIR = OMARCHY_DIR / "io.github.dandiccf.cirrove"
INSTALLER = OMARCHY_DIR / "cirrove-omarchy-panel"

# The IPC client exits before FileView commits its atomic replacement. Inherit
# no pipes from the client, or communicate() would wait for the writer too.
ASYNC_WRITE = """
def queue_write(path, doc):
    import subprocess
    # Stage before the IPC reply, like FileView. Only the commit waits on
    # the child, so Python startup cannot consume the attribution window.
    path.with_suffix(".json.pending").write_text(json.dumps(doc))
    subprocess.Popen([sys.executable, "-c", '''
import os, sys, time
from pathlib import Path
path = Path(sys.argv[1])
time.sleep(float(os.getenv("SAVE_DELAY", "0.125")))
path.with_suffix(".json.pending").replace(path)
path.with_suffix(".saved").touch()
''', str(path)], start_new_session=True, stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
"""


def await_save(path):
    deadline = time.monotonic() + 8
    while not path.with_suffix(".saved").exists():
        if time.monotonic() >= deadline:
            raise AssertionError("Queued shell write did not finish")
        time.sleep(0.02)


class OmarchyPluginStaticChecks(unittest.TestCase):
    def test_manifest_and_required_files_exist(self) -> None:
        manifest = json.loads((PLUGIN_DIR / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["schemaVersion"], 1)
        self.assertEqual(manifest["id"], "io.github.dandiccf.cirrove")
        self.assertEqual(manifest["kinds"], ["bar-widget"])
        entry = manifest["entryPoints"]["barWidget"]
        self.assertTrue((PLUGIN_DIR / entry).is_file())
        defaults = manifest["barWidget"]["defaults"]
        self.assertEqual(defaults["checkUpdates"], True)
        self.assertEqual(defaults["updateCheckHours"], 6)
        schema = {entry["key"]: entry for entry in manifest["barWidget"]["schema"]}
        for key in ("autoSyncFolio", "hideDuplicateTray"):
            self.assertIs(defaults[key], False)
            self.assertIs(schema[key]["defaultValue"], False)
            self.assertIn(f'setting("{key}", false) === true', (PLUGIN_DIR / "Widget.qml").read_text())
        schema_keys = {item["key"] for item in manifest["barWidget"]["schema"]}
        self.assertEqual(schema_keys, {"checkUpdates", "updateCheckHours", "autoSyncFolio", "hideDuplicateTray"})
        for rel in (
            "README.md", "LICENSE", "companion.py", "folio/cirrove.svg",
            "CirroveIcon.qml",
            "Model.js",
            "cirrove-symbolic.svg",
            "i18n/en.json",
            "i18n/de.json",
        ):
            self.assertTrue((PLUGIN_DIR / rel).is_file(), f"missing {rel}")

    def test_marketplace_listing(self):
        manifest = json.loads((PLUGIN_DIR / "manifest.json").read_text())
        self.assertEqual(manifest.get("aliases"), [
            "onedrive", "gdrive", "dropbox", "nextcloud", "icloud", "s3", "webdav", "folio"])
        readme = (PLUGIN_DIR / "README.md").read_text()
        self.assertIn("The Linux Secret Service keyring protects credentials and seals encrypted "
                      "session state, and secrets never enter widget files.", " ".join(readme.split()))
        for text in ("![Cirrove for Omarchy](preview.png)", "## Why Cirrove on Omarchy", "0.9.2",
                     "en", "de", "pt-BR", "zh-CN", "Folio"):
            self.assertIn(text, readme)

    def test_marketplace_previews(self):
        size = 0
        for ext in ("png", "gif"):
            with self.subTest(ext=ext):
                path = PLUGIN_DIR / ("preview." + ext)
                self.assertTrue(path.is_file())
                self.assertEqual(path.stat().st_mode & 0o777, 0o644)
                data = path.read_bytes()
                size += len(data)
                self.assertGreater(len(data), 10000)
                if ext == "png":
                    self.assertTrue(data.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"))
                    width, height = struct.unpack_from(">II", data, 16)
                else:
                    self.assertTrue(data.startswith(b"GIF89a"))
                    width, height = struct.unpack_from("<HH", data, 6)
                    frames = data.count(b"\x21\xf9\x04")
                    self.assertTrue(3 <= frames <= 300)
                    self.assertLessEqual(width * height * frames, 120_000_000)
                self.assertTrue(1000 <= width <= 2560 and 640 <= height <= 1600)
        self.assertLess(size, 1_500_000)

    def test_marketplace_and_package_documentation(self):
        for path in ("README.md", "site/index.html", "docs/desktop.md"):
            with self.subTest(path=path):
                body = (ROOT / path).read_text()
                for word in ("omarchy plugin add https://github.com/Dandiccf/omarchy-cirrove.git --enable",
                             "/usr/lib/cirrove/cirrove-omarchy-panel enable", "0.9.3",
                             "pt-BR", "zh-CN", "nautilus-python", "Share", "Columns"):
                    self.assertTrue(word in body, f"{path} lacks {word}")
        self.assertIn("0.9.3", (ROOT / "docs/folio.md").read_text())

    def test_staged_marketplace_tree_is_self_contained_text(self):
        with tempfile.TemporaryDirectory(prefix="stage-panel-") as tmp:
            subprocess.run(["bash", OMARCHY_DIR / "stage-panel.sh", tmp, PLUGIN_DIR.name],
                           cwd=ROOT, check=True)
            dest = Path(tmp) / "usr/share/cirrove/omarchy" / PLUGIN_DIR.name
            for source in PLUGIN_DIR.rglob("*"):
                self.assertFalse(source.is_symlink())
                if source.is_file():
                    if source.relative_to(PLUGIN_DIR).as_posix() in ("preview.png", "preview.gif"):
                        self.assertFalse((dest / source.name).exists())
                        continue
                    self.assertNotRegex(source.name, r"(?:^|[-_])(install|installer|setup|uninstall)(?:[-_.]|$)")
                    self.assertNotIn(chr(0), source.read_text())
                    self.assertEqual((dest / source.relative_to(PLUGIN_DIR)).read_bytes(), source.read_bytes())

            # The packaged helper must find its own reader outside the source tree.
            helper = Path(tmp) / "usr/lib/cirrove/cirrove-omarchy-panel"
            shell = Path(tmp) / ".config/omarchy/shell.json"
            shell.parent.mkdir(parents=True)
            shell.write_text('{"version": 1, "bar":{"layout":{"tray":["clock",{"id":"omarchy.tray","hidden":["cirrove"]}]}}}')
            status = subprocess.check_output([helper, "status"], cwd=tmp, env=dict(HOME=tmp, PATH="/usr/bin"))
            self.assertTrue(json.loads(status)["sni_hidden_in_generic_tray"])

    def test_qml_follows_omarchy_bar_foreground_and_panel_tokens(self) -> None:
        widget_src = (PLUGIN_DIR / "Widget.qml").read_text(encoding="utf-8")
        icon_src = (PLUGIN_DIR / "CirroveIcon.qml").read_text(encoding="utf-8")
        svg_src = (PLUGIN_DIR / "cirrove-symbolic.svg").read_text(encoding="utf-8")

        for name, src in (("Widget.qml", widget_src), ("CirroveIcon.qml", icon_src)):
            self.assertIsNone(
                re.search(r"#[0-9A-Fa-f]{3,8}\b", src),
                f"{name} contains a hardcoded hex color instead of Omarchy theme tokens",
            )

        # Must extend Omarchy's official Panel base and honor bar.foreground,
        # barForeground, bar.urgent, bar.fontFamily, and Commons.Color.popups.text.
        self.assertRegex(widget_src, r"(?m)^Panel\s*\{")
        self.assertIn("bar ? bar.foreground : Commons.Color.popups.text", widget_src)
        self.assertIn("bar ? barForeground : Commons.Color.bar.text", widget_src)
        self.assertIn("bar ? bar.urgent : Commons.Color.urgent", widget_src)
        self.assertIn("bar ? bar.fontFamily : Style.font.family", widget_src)
        self.assertNotIn(
            "Commons.Color.foreground",
            widget_src,
            "Widget.qml must derive foreground from bar.foreground / Commons.Color.popups.text",
        )

        # Must build on Omarchy's first-party panel kit components.
        for kit_component in (
            "BarIconButton",
            "KeyboardPanel",
            "PanelKeyCatcher",
            "PanelHero",
            "PanelSeparator",
            "PanelSectionHeader",
            "CursorSurface",
            "PanelActionButton",
        ):
            self.assertIn(kit_component, widget_src, f"missing Omarchy kit component {kit_component}")

        # Vector silhouette in CirroveIcon.qml must match cirrove-symbolic.svg's ring path.
        ring_match = re.search(r'<path\s+d="([^"]+)"', svg_src)
        self.assertIsNotNone(ring_match)
        assert ring_match is not None
        self.assertIn(ring_match.group(1), icon_src)

        # Must expose native update announcement card and safe argv launch.
        self.assertIn("previewUpdate", widget_src)
        self.assertIn("previewCompanion", widget_src)
        self.assertNotIn("systemctl", widget_src)
        self.assertIn('["xdg-open", "https://cirrove.org/#install"]', widget_src)
        self.assertIn("showUpdateSection", widget_src)
        self.assertIn("omarchy-launch-floating-terminal-with-presentation", widget_src)
        self.assertIn("--no-close-prompt", widget_src)

    def test_qml_never_uses_unprotected_autotext_or_reserved_item_properties(self) -> None:
        for qml_path in sorted(PLUGIN_DIR.glob("*.qml")):
            source = qml_path.read_text(encoding="utf-8")
            # Only the `component PlainText: Text` definition may reference raw `Text {`.
            raw_text_blocks = [
                m.start()
                for m in re.finditer(r"(?<![A-Za-z0-9_])Text\s*\{", source)
            ]
            for pos in raw_text_blocks:
                prefix = source[max(0, pos - 40) : pos]
                self.assertIn(
                    "component PlainText:",
                    prefix,
                    f"{qml_path.name} uses raw `Text {{` instead of `PlainText {{` (AutoText sink risk)",
                )
            self.assertIn(
                "textFormat: Text.PlainText",
                source if raw_text_blocks else "textFormat: Text.PlainText",
            )
            for forbidden in ("state", "visible", "enabled", "width", "height", "opacity"):
                self.assertIsNone(
                    re.search(rf"\bproperty\s+\w+\s+{forbidden}\b", source),
                    f"{qml_path.name} shadows built-in QML Item property `{forbidden}`",
                )

    def test_translation_catalogs_match_keys_and_placeholders(self) -> None:
        en = json.loads((PLUGIN_DIR / "i18n/en.json").read_text(encoding="utf-8"))
        for code in ("en", "de", "es", "fr", "pt-BR", "ja", "zh-CN"):
            catalog = json.loads((PLUGIN_DIR / f"i18n/{code}.json").read_text())
            self.assertEqual(set(en), set(catalog))
            forms = {"other"} if code in ("ja", "zh-CN") else {"one", "other"}
            if code in ("fr", "pt-BR"):
                forms.add("many")
            for key, value in en.items():
                translated = catalog[key]
                self.assertIs(type(value), type(translated))
                if isinstance(value, dict):
                    self.assertEqual(set(translated), forms, (code, key))
                for text in translated.values() if isinstance(value, dict) else [translated]:
                    self.assertTrue(text)
                    self.assertEqual(sorted(re.findall(r"%[0-9]+", text)),
                                     sorted(re.findall(r"%[0-9]+", value if isinstance(value, str)
                                                       else value["other"])), (code, key))

    @unittest.skipUnless(shutil.which("node"), "node is optional on minimal test hosts")
    def test_model_js_bounds_status_and_neutralizes_markup(self) -> None:
        model_src = (PLUGIN_DIR / "Model.js").read_text(encoding="utf-8")
        commonjs_src = re.sub(r"^\s*\.pragma\s+library\s*$", "", model_src, flags=re.MULTILINE)
        with tempfile.TemporaryDirectory(prefix="cirrove-omarchy-js-") as tmp:
            mod_file = Path(tmp) / "model.cjs"
            mod_file.write_text(commonjs_src, encoding="utf-8")
            probe = """
const assert = require("node:assert/strict");
const M = require(process.argv[1]);
for (const key of ["pending_uploads", "pending_mutations"]) {
  const account = {state: "ready", mounted: true, activity: {[key]: 2}};
  assert.equal(M.parseStatus({accounts:[account]}).health, "working");
  assert.equal(M.classifyAccount({...account, failed_uploads: 1}).health, "attention");
  const mixed = M.classifyAccount({...account, unconfirmed_changes: 1, activity: {[key]: 2, verifying: 1}});
  assert.equal(mixed.pendingChanges + mixed.unconfirmedChanges, 3);
}
const hostile = '<img src="https://evil.invalid/t">Team & <Reports>';
assert.equal(M.providerTitle("ext.cirrove.s3"), "S3 Storage");
assert.equal(M.providerTitle("ext.cirrove.webdav"), "WebDAV");
assert.equal(M.providerTitle("ext.acme.team-files"), "Team Files");
assert(!M.providerTitle("ext.acme." + hostile).includes("<"));
const safe = M.tooltipSafe(hostile, 200);
assert(!safe.includes("<") && !safe.includes(">"), "angle brackets must be neutralized");
assert(safe.includes("Team & "), "ampersands remain readable");

const parsed = M.parseStatus(JSON.stringify({
  version: "0.6.0-dev",
  restart_required: false,
  accounts: [
    { account_id: "1", label: "Work", provider: "onedrive", enabled: true, mounted: true, state: "ready", mount_path: "/mnt/work", indexed_items: 42 },
    { account_id: "2", label: hostile, provider: "icloud", enabled: true, mounted: true, state: "sign_in_required", mount_path: "relative/rejected", failed_uploads: 1 }
  ]
}));
assert.equal(parsed.ok, true);
assert.equal(parsed.health, "attention");
assert.equal(parsed.totalCount, 2);
assert.equal(parsed.readyCount, 1);
assert.equal(parsed.attentionCount, 1);
assert.equal(parsed.accounts[0].providerName, "OneDrive");
assert.equal(parsed.accounts[0].id, "1");
assert.equal(M.classifyAccount({label: "Ambiguous"}).id, "");
assert.equal(parsed.accounts[1].mountPath, "");

assert.equal(M.isStrictReleaseTag("v0.6.1"), true);
for (const bad of ["", "0.6.1", "v0.6.1-rc.1", "v0.6.1;id", "v0.6.1 $(id)", "v1.2"]) {
  assert.equal(M.isStrictReleaseTag(bad), false, `must reject tag ${bad}`);
}

const upd = M.parseUpdateInfo(JSON.stringify({
  installed_version: "0.6.0",
  can_install: true,
  update_available: true,
  tag: "v0.6.1",
  version: "0.6.1",
  release_url: "https://github.com/Dandiccf/cirrove/releases/tag/v0.6.1"
}));
assert.equal(upd.ok, true);
assert.equal(upd.updateAvailable, true);
assert.equal(upd.canInstall, true);
assert.equal(upd.tag, "v0.6.1");

const badHost = M.parseUpdateInfo(JSON.stringify({
  installed_version: "0.6.0",
  can_install: true,
  update_available: true,
  tag: "v0.6.1",
  version: "0.6.1",
  release_url: "https://evil.invalid/Dandiccf/cirrove/releases/tag/v0.6.1"
}));
assert.equal(badHost.updateAvailable, false);

const badTag = M.parseUpdateInfo(JSON.stringify({
  installed_version: "0.6.0",
  can_install: true,
  update_available: true,
  tag: "v0.6.1;whoami",
  version: "0.6.1",
  release_url: "https://github.com/Dandiccf/cirrove/releases/tag/v0.6.1;whoami"
}));
assert.equal(badTag.updateAvailable, false);

const legacyUp = M.parseUpdateInfo("Cirrove 0.6.0 is up to date.\\n");
assert.equal(legacyUp.ok, true);
assert.equal(legacyUp.updateAvailable, false);
assert.equal(legacyUp.supportsNoClosePrompt, false);

const legacyAvail = M.parseUpdateInfo("Cirrove v0.6.1 is available. See https://github.com/Dandiccf/cirrove/releases/tag/v0.6.1\\n");
assert.equal(legacyAvail.ok, true);
assert.equal(legacyAvail.updateAvailable, true);
assert.equal(legacyAvail.tag, "v0.6.1");
assert.equal(legacyAvail.supportsNoClosePrompt, false);
"""
            subprocess.run(["node", "-e", probe, str(mod_file)], check=True, timeout=10)

    @unittest.skipUnless(shutil.which("node"), "node is optional on minimal test hosts")
    def test_disappearing_actions_disarm_cursor_and_scroll_all_cards(self):
        widget = (PLUGIN_DIR / "Widget.qml").read_text()
        # Run the widget's real JS functions with fake delegates and action targets.
        functions = "\n".join(re.findall(
            r"^  function (?:availableSections|ensureCursor|activateCursor|scrollCursorIntoView)\(.*?^  }",
            widget, re.M | re.S))
        subprocess.run(["node", "-e", functions + """
const assert = require("node:assert/strict")
let headerActionIndex = 0, driveIndex = 0, cursorActive = true, focusSection = "manager:folio-enable"
let focusedDriveId = ""
let onboarding = false, showUpdateSection = false, showRestartSection = false, showEmptySection = false
let showDrivesSection = true, managers = [], effectiveStatus = {accounts: [{}]}, calls = []
let panelFlick = {}, driveColumn = {children: ["drive"]}, panel = {loadedContent: {
  updateCard: "update", restartCard: "restart", emptyCard: "empty", managerRows: {itemAt: i => "manager" + i}
}}
function scrollItemIntoView(item) { calls.push(item) }
function activateDrive() { calls.push("drive") }
function selectedDrive() { return {} }
function launchDesktop() { calls.push("desktop") }
for (const section of ["manager:folio-enable", "update", "restart", "empty"]) {
  cursorActive = true
  focusSection = section
  ensureCursor()
  activateCursor()
  assert.equal(cursorActive, false)
  assert.deepEqual(calls, [])
}
managers = [{actions:["open"]}]
for (const section of ["update", "restart", "empty", "drives", "manager:open"]) {
  focusSection = section
  scrollCursorIntoView()
}
assert.deepEqual(calls, ["update", "restart", "empty", "drive", "manager0"])
"""], check=True, timeout=10)
        for key in ("Managers", "Onboarding", "ShowUpdateSection", "ShowRestartSection", "ShowEmptySection"):
            self.assertIn("on" + key + "Changed:", widget)

    @unittest.skipUnless(shutil.which("node"), "node is optional on minimal test hosts")
    def test_drive_focus_tracks_identity_across_refreshes(self):
        widget = (PLUGIN_DIR / "Widget.qml").read_text()
        self.assertRegex(widget, r"onEffectiveStatusChanged:\s*\{?\s*ensureCursor\(\)")
        functions = "\n".join(re.findall(
            r"^  function (?:availableSections|driveFocusKey|ensureCursor|moveCursor|setDriveCursor|"
            r"selectedDrive|activateCursor)\(.*?^  }", widget, re.M | re.S))
        for change in ("removed", "reordered", "missing-id"):
            with self.subTest(change=change):
                subprocess.run(["node", "-e", functions + """
const assert = require("node:assert/strict")
const change = process.argv[1]
const a = {id: change === "missing-id" ? "" : "A"}, b = {id: "B"}
let headerActionIndex = 2, driveIndex = 0, cursorActive = true, focusSection = "header"
let focusedDriveId = "", managers = [], effectiveStatus = {accounts: [a, b]}, calls = []
let onboarding = false, showUpdateSection = false, showRestartSection = false
let showEmptySection = false, showDrivesSection = true
function scrollCursorIntoView() {}
function activateDrive(drive) { calls.push(drive.id) }
function launchDesktop() { calls.push("desktop") }
if (change === "reordered") {
  moveCursor(0, 1)
  moveCursor(0, 1)
  moveCursor(0, -1)
} else {
  setDriveCursor(0)
}
effectiveStatus = {accounts: change === "removed" ? [b] : [b, a]}
ensureCursor()
activateCursor()
if (change === "reordered") {
  assert.deepEqual(calls, ["A"])
  assert.equal(driveIndex, 1)
  assert.equal(focusedDriveId, "A")
} else {
  assert.deepEqual(calls, [])
  assert.deepEqual([cursorActive, focusedDriveId, driveIndex, focusSection, headerActionIndex],
                   [false, "", 0, "header", 0])
}
""", change], check=True, timeout=10)

    @unittest.skipUnless(shutil.which("qml6"), "Qt Quick runner unavailable")
    def test_reordered_drive_scrolls_into_view(self):
        widget = (PLUGIN_DIR / "Widget.qml").read_text()
        functions = "\n".join(re.findall(
            r"^  function (?:availableSections|driveFocusKey|ensureCursor|setDriveCursor|"
            r"scrollCursorIntoView|scrollItemIntoView)\(.*?^  }", widget, re.M | re.S))
        handler = widget[widget.index("  onEffectiveStatusChanged:"):widget.index("  onManagersChanged:")]
        # Real Qt positioners and deferred calls, without requiring the Omarchy shell.
        with tempfile.TemporaryDirectory() as tmp:
            qml = Path(tmp) / "focus.qml"
            (qml.parent / "Style.js").write_text("function space(n) { return n }")
            qml.write_text("""import QtQuick
import "Style.js" as Style
Window {
  id: root
  width: 420; height: 540; visible: true
  property var effectiveStatus: ({ accounts: [] })
  property bool cursorActive: false
  property string focusSection: "header"
  property string focusedDriveId: ""
  property int headerActionIndex: 0
  property int driveIndex: 0
  property bool onboarding: false
  property bool showUpdateSection: false
  property bool showRestartSection: false
  property bool showEmptySection: false
  property bool showDrivesSection: true
  property var managers: []
  Flickable {
    id: panelFlick
    anchors.fill: parent
    contentHeight: driveColumn.implicitHeight
    Column {
      id: driveColumn
      Repeater {
        id: driveRepeater
        model: root.effectiveStatus.accounts
        Item { required property var modelData; width: 420; height: 64 }
      }
    }
  }
  Component.onCompleted: {
    let rows = []
    for (let i = 0; i < 12; ++i) rows.push({id: String.fromCharCode(65 + i)})
    effectiveStatus = {accounts: rows}
    setDriveCursor(0)
  }
  Timer {
    running: true; repeat: true; interval: 100
    onTriggered: {
      if (root.effectiveStatus.accounts[0].id === "A") {
        let rows = root.effectiveStatus.accounts.slice()
        rows.push(rows.shift())
        root.effectiveStatus = {accounts: rows}
        return
      }
      let row = driveRepeater.itemAt(root.driveIndex)
      let y = row.mapToItem(panelFlick, 0, 0).y
      console.log("position", root.driveIndex, y, panelFlick.contentY)
      if (root.cursorActive && root.driveIndex === 11 && row.modelData.id === "A"
          && panelFlick.contentY > 0 && y >= 0 && y + row.height <= panelFlick.height)
        console.log("focused drive visible")
      Qt.quit()
    }
  }
""" + functions + "\n" + handler + "}\n")
            result = subprocess.run(["qml6", qml], timeout=10, capture_output=True, text=True,
                                    env=dict(os.environ, QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software",
                                             QT_FORCE_STDERR_LOGGING="1"))
            self.assertIn("focused drive visible", result.stdout + result.stderr)


def restore_cases():
    for delay in (2100, 2500):
        for retry in (False, True):
            matching = ["other", "private"] if retry else ["other"]
            for items in (matching, ["different"]):
                yield delay, retry, [*items, "cirrove"]


class TrayTestCase(unittest.TestCase):
    def await_event(self, predicate, log, interval=0.02):
        deadline = time.monotonic() + 8
        while not predicate():
            if time.monotonic() > deadline:
                self.fail(log.read_text() if log.exists() else "Timed out waiting for tray save")
            time.sleep(interval)

    def tray_command(self, env, action, code=0):
        result = subprocess.run([sys.executable, PLUGIN_DIR / "companion.py", action], env=env,
                                text=True, capture_output=True, timeout=8)
        self.assertEqual(result.returncode, code, result.stderr)
        return json.loads(result.stdout)

    def check_superseded_restore(self, shell, env, retry, expected):
        home = Path(env["HOME"])
        receipt = home / ".local/state/cirrove-omarchy-companion/state.json"
        log = home / "log"

        def hidden():
            return json.loads(shell.read_text())["bar"]["layout"]["right"][0]["hidden"]

        def user_set(items):
            previous = shell.stat()
            subprocess.run(["omarchy", "bar", "set", "omarchy.tray", "hidden", json.dumps(items), "--json"],
                           env=dict(env, SAVE_DELAY="0.125"), check=True, capture_output=True, timeout=5)
            self.await_event(lambda: hidden() == items, log)
            self.assertNotEqual(shell.stat().st_ino, previous.st_ino)

        self.tray_command(env, "restore-tray", 1)
        pending = json.loads(receipt.read_text())["pending_tray"]
        self.assertEqual(pending["op"], "restore")
        self.await_event(lambda: hidden() == ["other"], log)
        saved = shell.stat()
        self.assertEqual(pending["inodes"], [[saved.st_dev, saved.st_ino]])

        # No probe between the delayed commit and the user's independent save.
        if retry:
            user_set(["other", "private"])
            self.tray_command(dict(env, IGNORE_WRITE="1"), "hide-tray", 1)
            self.assertEqual(hidden(), ["other", "private"])
        user_set(expected)
        probe = self.tray_command(env, "probe")
        self.assertTrue(probe["trayHidden"])
        self.assertFalse(probe["trayOwned"])
        self.assertEqual(json.loads(receipt.read_text()), {"added_tray_hidden": False})
        self.tray_command(env, "restore-tray")
        self.assertEqual(hidden(), expected)


class CompanionTests(TrayTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="companion-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.data = self.root / "data"
        self.target = self.data / "folio/plugins/cirrove"
        self.env = dict(HOME=tmp.name, XDG_DATA_HOME=str(self.data), XDG_RUNTIME_DIR=tmp.name,
                        XDG_CONFIG_HOME=tmp.name, PATH=str(self.bin))
        for tool in ("cirrove", "cirrove-desktop", "folio", "nautilus", "yazi"):
            (self.bin / tool).symlink_to("/usr/bin/true")

    def invoke(self, *args, success=True):
        result = subprocess.run([sys.executable, PLUGIN_DIR / "companion.py", *args], env=self.env,
                                timeout=10, capture_output=True)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        self.assertLess(len(result.stdout), 16384)
        return json.loads(result.stdout)

    def test_packaged_folio_is_distinct_from_a_user_copy(self):
        # Substitute a private system data root, without adding a production override.
        source = (PLUGIN_DIR / "companion.py").read_text()
        system = self.root / "system"
        manifest = system / "folio/plugins/cirrove/manifest.json"
        manifest.parent.mkdir(parents=True)
        manifest.write_text("{}")
        script = self.root / "companion.py"
        script.write_text(source.replace('Path("/usr/share")', f"Path({str(system)!r})"))
        result = subprocess.check_output([sys.executable, script, "probe"],
                                         env=dict(self.env, PYTHONPATH=str(PLUGIN_DIR)))
        self.assertEqual(json.loads(result)["folioPluginState"], "packaged")
        self.assertFalse(self.target.exists())

    def test_auto_folio_idempotent_and_preserves_edits(self):
        self.assertTrue(self.invoke("probe")["cirroveInstalled"])
        self.assertFalse(self.target.exists())
        self.assertEqual(self.invoke("probe", "--auto-folio")["folioPluginState"], "active")
        manifest = self.target / "manifest.json"
        stamp = manifest.stat().st_mtime_ns
        self.assertEqual(json.loads(manifest.read_text())["details"]["under"], ["~/Cloud/"])
        self.invoke("probe", "--auto-folio")
        self.assertEqual(manifest.stat().st_mtime_ns, stamp)
        self.invoke("folio-disable")
        self.assertFalse(self.target.exists())
        self.invoke("folio-enable")
        svg = self.target / "cirrove.svg"
        svg.write_text("custom")
        self.assertEqual(self.invoke("probe", "--auto-folio")["folioPluginState"], "custom")
        self.invoke("folio-disable", success=False)
        self.assertEqual(svg.read_text(), "custom")

    def test_probe_never_opens_folio_files_through_untrusted_parents(self):
        self.invoke("folio-enable")
        audit = self.root / "sitecustomize.py"
        audit.write_text("""import os, sys
def observe(event, args):
    if event == "open" and str(args[0]).startswith(os.environ["TARGET"] + "/"):
        print("opened plugin file", file=sys.stderr)
sys.addaudithook(observe)
""")
        self.env.update(PYTHONPATH=str(self.root), TARGET=str(self.target))
        def probe():
            result = subprocess.run([sys.executable, PLUGIN_DIR / "companion.py", "probe"],
                                    env=self.env, check=True, capture_output=True, timeout=10)
            return json.loads(result.stdout)["folioPluginState"], result.stderr.count(b"opened plugin file")
        self.assertGreater(probe()[1], 0)  # Ensure the audit hook observes a trusted install.
        for directory in (self.data, self.data / "folio", self.target.parent):
            with self.subTest(directory=directory):
                directory.chmod(0o777)
                try:
                    self.assertEqual(probe(), ("custom", 0))
                finally:
                    directory.chmod(0o700)

    def test_sync_and_enable_keep_explicit_folio_socket(self):
        explicit = self.root / "explicit.sock"
        primary = status_socket(self, explicit, "/custom/A")
        default = status_socket(self, self.root / "cirrove/control.sock", "/default/B")
        for args in (("probe", "--auto-folio"), ("folio-enable",)):
            with self.subTest(args=args):
                primary.mount = "/previous"
                subprocess.run([sys.executable, ROOT / "scripts/install-folio.py", "--socket", explicit],
                               env=self.env, check=True, timeout=5, capture_output=True)
                primary.mount = "/custom/A"
                self.assertFalse(self.invoke(*args)["failed"])
                manifest = json.loads((self.target / "manifest.json").read_text())
                self.assertEqual(manifest["details"]["under"], ["~/Cloud/", "/custom/A/"])
                for hook in [manifest["poll"], manifest["details"], *manifest["actions"]]:
                    self.assertEqual(hook["command"][-3:-1], ["--socket", str(explicit)])
                self.assertEqual(default.requests, [])

    def check_shell_config(self, real):
        # The real CLI reads the fixture and delegates writes to shell IPC.
        # Substitute only that IPC endpoint.
        self.env.update(XDG_CONFIG_HOME=str(self.root / ".config"),
                        OMARCHY_PATH=str(self.root / "defaults"), OMARCHY_PACKAGED_BIN_DIR="/usr/bin")
        shell = self.root / ".config/omarchy/shell.json"
        shell.parent.mkdir(parents=True)
        ipc = self.bin / "omarchy-shell"
        ipc.write_text("""#!/usr/bin/python3
import json, sys
from pathlib import Path
assert sys.argv[1:5] == ["shell", "setBarWidget", "omarchy.tray", "hidden"]
(Path.home() / "set-called").touch()
path = Path.home() / ".config/omarchy/shell.json"
doc = json.loads(path.read_text())
doc["bar"]["layout"]["right"][1]["hidden"] = json.loads(sys.argv[5])
temporary = path.with_suffix(".json.saving")
temporary.write_text(json.dumps(doc))
temporary.replace(path)
print("ok")
""")
        ipc.chmod(0o700)
        if real:
            self.env["PATH"] += ":/usr/bin"
        else:
            stub = self.bin / "omarchy"
            stub.write_text("""#!/bin/sh
[ "$2" = get ] && exit 1
exec omarchy-shell shell setBarWidget "$3" "$4" "$5"
""")
            stub.chmod(0o700)

        called = self.root / "set-called"
        receipt = self.root / ".local/state/cirrove-omarchy-companion/state.json"
        defaults = Path(self.env["OMARCHY_PATH"]) / "config/omarchy/shell.json"
        defaults.parent.mkdir(parents=True)
        defaults.write_text(json.dumps({"version": 1, "bar": {"layout": {"left": [
            "omarchy.clock", {"id": "omarchy.tray", "hidden": ["cirrove"]}]}}}))
        self.assertTrue(self.invoke("probe")["trayHidden"])
        defaults.write_text("{")
        self.assertFalse(self.invoke("probe")["trayAvailable"])
        for bad in ("{", "[]", '{"version": 1, "bar":null}', '{"version": 1, "bar":{"layout":[]}}',
                    '{"version": 1, "bar":{"layout":{"right":[{"id":"omarchy.tray","hidden":[]}],"left":{}}}}',
                    '{"version": 1, "bar":{"layout":{"right":["clock",{"id":"omarchy.tray","hidden":[1]}]}}}'):
            with self.subTest(bad=bad):
                shell.write_text(bad)
                self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                self.assertFalse(called.exists())
                self.assertFalse(receipt.exists())
                self.assertEqual(shell.read_text(), bad)
        for original in (["private", "cirrove", "another"], ["private", "another"]):
            with self.subTest(original=original):
                rows = ["omarchy.clock", {"id": "omarchy.tray", "hidden": original}]
                shell.write_text(json.dumps({"version": 1, "bar": {"layout": {"right": rows}}}))
                def hidden():
                    return json.loads(shell.read_text())["bar"]["layout"]["right"][1]["hidden"]
                owns = "cirrove" not in original
                result = self.invoke("hide-tray")
                self.assertEqual(hidden(), original + (["cirrove"] if owns else []))
                self.assertEqual(result["trayOwned"], owns)
                self.assertEqual(json.loads(receipt.read_text())["added_tray_hidden"], owns)
                self.invoke("restore-tray")
                self.assertEqual(hidden(), original)
                self.assertEqual(called.exists(), owns)

    def test_mixed_and_malformed_shell_with_stub(self):
        self.check_shell_config(False)

    @unittest.skipUnless(Path("/usr/bin/omarchy").is_file(), "Omarchy CLI unavailable")
    def test_mixed_and_malformed_shell_with_real_cli(self):
        self.check_shell_config(True)

    def fake_tray(self, hidden=None):
        self.shell = self.root / ".config/omarchy/shell.json"
        self.shell.parent.mkdir(parents=True)
        self.defaults = self.root / "defaults/config/omarchy/shell.json"
        self.defaults.parent.mkdir(parents=True)
        self.env["OMARCHY_PATH"] = str(self.root / "defaults")
        self.sets = self.root / "sets"
        self.receipt = self.root / ".local/state/cirrove-omarchy-companion/state.json"
        self.panel_receipt = self.root / ".local/state/cirrove-omarchy-panel/installation.json"
        self.write_tray(["other"] if hidden is None else hidden)
        cli = self.bin / "omarchy"
        cli.write_text("""#!/usr/bin/python3
""" + ASYNC_WRITE + """
import json, os, sys
from pathlib import Path
home = Path.home()
user = home / ".config/omarchy/shell.json"
defaults = Path(os.environ["OMARCHY_PATH"]) / "config/omarchy/shell.json"
source = user if user.is_file() and user.stat().st_size else defaults
doc = json.loads(source.read_text())
layout = doc["bar"]["layout"]
args = sys.argv[1:]
if args[:2] == ["bar", "get"]:
    # A successful single-value lookup masks duplicate widgets in defaults.
    print(json.dumps(layout["right"][0].get("hidden", [])))
    sys.exit(0)
with (home / "sets").open("a") as log:
    print(*args, file=log)
assert args[:2] == ["bar", "set"]
if not os.getenv("IGNORE_WRITE"):
    widget = next(entry for rows in layout.values() for entry in rows
                  if isinstance(entry, dict) and entry.get("id") == args[2])
    widget[args[3]] = json.loads(args[4])
    if os.getenv("ASYNC"):
        queue_write(user, doc)
    elif os.getenv("STAGE_ONLY"):
        user.with_suffix(".json.saving").write_text(json.dumps(doc))
    else:
        temporary = user.with_suffix(".json.saving")
        temporary.write_text(json.dumps(doc))
        temporary.replace(user)
        if os.getenv("LOST_REPLY"):
            sys.exit(1)
print("ok")
""")
        cli.chmod(0o700)

    def write_tray(self, hidden, *extra):
        rows = [{"id": "omarchy.tray", "hidden": hidden}, *extra]
        self.shell.write_text(json.dumps({"version": 1, "bar": {"layout": {"right": rows}}}))

    def hidden(self):
        return json.loads(self.shell.read_text())["bar"]["layout"]["right"][0]["hidden"]

    def assert_panel_refuses_restore(self):
        self.panel_receipt.parent.mkdir(parents=True, exist_ok=True)
        self.panel_receipt.write_text('{"hid_cirrove":true}')
        result = subprocess.run([sys.executable, INSTALLER, "disable"], env=self.env,
                                capture_output=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(json.loads(self.panel_receipt.read_text())["hid_cirrove"])
        self.assertFalse(self.sets.exists())

    def test_duplicate_defaults_cannot_be_hidden_by_successful_cli_lookup(self):
        self.fake_tray()
        self.shell.unlink()
        layout = {"right": [{"id": "omarchy.tray", "hidden": ["other"]}],
                  "left": [{"id": "omarchy.tray", "hidden": ["private", "cirrove"]}]}
        original = json.dumps({"version": 1, "bar": {"layout": layout}})
        self.defaults.write_text(original)
        self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
        self.assertFalse(self.shell.exists())
        self.assertFalse(self.sets.exists())
        self.assertFalse(self.receipt.exists())
        self.assertEqual(self.defaults.read_text(), original)
        self.assert_panel_refuses_restore()

    def test_default_tray_write_creates_user_override_and_preserves_defaults(self):
        self.fake_tray(["private", "another"])
        self.shell.replace(self.defaults)
        original = self.defaults.read_bytes()
        self.assertTrue(self.invoke("hide-tray")["trayOwned"])
        self.assertEqual(self.hidden(), ["private", "another", "cirrove"])
        self.assertFalse(self.invoke("restore-tray")["trayOwned"])
        self.assertEqual(self.hidden(), ["private", "another"])
        self.assertEqual(self.defaults.read_bytes(), original)

    def test_unusable_files_never_trigger_tray_writes(self):
        self.fake_tray()
        original = self.shell.read_bytes()
        for path in (self.defaults, self.shell):
            with self.subTest(path=path):
                self.shell.unlink(missing_ok=True)
                self.sets.unlink(missing_ok=True)
                self.receipt.unlink(missing_ok=True)
                if path == self.defaults:
                    path.touch()
                    self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                    path.unlink()
                else:
                    self.defaults.write_bytes(original)
                path.symlink_to(self.root / "missing")
                self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                path.unlink()
                os.mkfifo(path)
                self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                path.unlink()
                for bad in (b"\xff", original.replace(b'"version": 1', b'"version": true'),
                            original.replace(b'"version": 1', b'"version": 1, "extra": NaN')):
                    path.write_bytes(bad)
                    self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                self.assertFalse(self.sets.exists())
                self.assertFalse(self.receipt.exists())

    def test_invalid_widget_ids_and_versions_rejected_before_ipc(self):
        self.fake_tray()
        valid = json.loads(self.shell.read_text())
        for entry in ({"id": ["omarchy.tray"]}, {"id": 123}, {}, {"id": ""}, "", None, 1, []):
            with self.subTest(entry=entry):
                # Even malformed entries in a different section invalidate the layout.
                layout = {**valid["bar"]["layout"], "tray": [entry]}
                self.shell.write_text(json.dumps({"version": 1, "bar": {"layout": layout}}))
                self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                self.assertFalse(self.sets.exists())
                self.assertFalse(self.receipt.exists())
        for version in ({}, {"version": 2}, {"version": True}, {"version": 1.0}):
            with self.subTest(version=version):
                self.shell.write_text(json.dumps({**version, "bar": valid["bar"]}))
                self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                self.assertFalse(self.sets.exists())
                self.assertFalse(self.receipt.exists())

    def test_xdg_only_settings_or_plugin_cannot_override_active_defaults(self):
        self.fake_tray(["private", "cirrove", "another"])
        original = self.shell.read_bytes()
        self.defaults.write_bytes(original)
        xdg = self.root / "omarchy/shell.json"
        xdg.parent.mkdir()
        for hidden in (["unrelated", "cirrove"], ["unrelated"]):
            with self.subTest(hidden=hidden):
                self.sets.unlink(missing_ok=True)
                self.write_tray(hidden)
                self.shell.replace(xdg)
                self.assert_panel_refuses_restore()
                self.assertFalse(self.shell.exists())
                self.assertEqual(self.defaults.read_bytes(), original)
        xdg.unlink()
        for plugin in (PLUGIN_DIR.name, "cirrove.tray"):
            with self.subTest(plugin=plugin):
                copy = xdg.parent / "plugins" / plugin
                copy.mkdir(parents=True)
                try:
                    self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
                    self.assert_panel_refuses_restore()
                finally:
                    copy.rmdir()

    def test_async_tray_and_widget_settings(self):
        self.fake_tray()
        self.env["ASYNC"] = "1"
        self.write_tray(["private"], {"id": PLUGIN_DIR.name, "hideDuplicateTray": True})
        self.assertTrue(self.invoke("hide-tray")["trayOwned"])
        self.assertFalse(self.invoke("restore-tray", "--stop-auto")["trayOwned"])
        self.assertEqual(self.hidden(), ["private"])
        self.assertIs(json.loads(self.shell.read_text())["bar"]["layout"]["right"][1]["hideDuplicateTray"], False)

    def test_late_hide_survives_intermediate_probe(self):
        self.fake_tray()
        self.env.update(ASYNC="1", SAVE_DELAY="2.5")
        self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
        interim = self.invoke("probe")
        intent = json.loads(self.receipt.read_text())
        await_save(self.shell)
        saved = self.shell.stat()
        self.assertEqual(intent["pending_tray"]["inodes"], [[saved.st_dev, saved.st_ino]])
        self.assertFalse(interim["trayHidden"])
        self.assertFalse(interim["trayOwned"])
        after = self.invoke("probe")
        self.assertTrue(after["trayHidden"])
        self.assertTrue(after["trayOwned"])
        self.assertEqual(intent["pending_tray"]["op"], "hide")
        self.assertEqual(intent["pending_tray"]["expected"], ["other", "cirrove"])
        self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": True})
        del self.env["ASYNC"]
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), ["other"])

    def test_late_restore_keeps_ownership_until_saved(self):
        self.fake_tray()
        self.invoke("hide-tray")
        self.env.update(ASYNC="1", SAVE_DELAY="2.5")
        self.assertTrue(self.invoke("restore-tray", success=False)["failed"])
        interim = self.invoke("probe")
        intent = json.loads(self.receipt.read_text())
        await_save(self.shell)
        saved = self.shell.stat()
        self.assertEqual(intent["pending_tray"]["inodes"], [[saved.st_dev, saved.st_ino]])
        self.assertTrue(interim["trayOwned"])
        self.assertTrue(intent["added_tray_hidden"])
        self.assertEqual(intent["pending_tray"]["op"], "restore")
        self.assertEqual(intent["pending_tray"]["expected"], ["other"])
        after = self.invoke("probe")
        self.assertFalse(after["trayHidden"])
        self.assertFalse(after["trayOwned"])
        self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": False})

    def test_superseded_pending_restore(self):
        self.fake_tray()
        for delay, retry, expected in restore_cases():
            with self.subTest(delay=delay, retry=retry, expected=expected):
                self.write_tray(["other"])
                self.assertTrue(self.invoke("hide-tray")["trayOwned"])
                env = dict(self.env, ASYNC="1", SAVE_DELAY=str(delay / 1000))
                self.check_superseded_restore(self.shell, env, retry, expected)

    def test_aborted_pending_restore(self):
        self.fake_tray()
        self.assertTrue(self.invoke("hide-tray")["trayOwned"])
        before = self.shell.stat()
        self.env["STAGE_ONLY"] = "1"
        self.invoke("restore-tray", success=False)
        del self.env["STAGE_ONLY"]
        intent = json.loads(self.receipt.read_text())
        staged = self.shell.with_suffix(".json.saving")
        self.assertEqual(intent["pending_tray"]["inodes"], [[staged.stat().st_dev, staged.stat().st_ino]])
        staged.unlink()
        self.assertEqual(self.shell.stat().st_ino, before.st_ino)
        self.assertTrue(self.invoke("probe")["trayOwned"])
        self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": True})
        self.assertEqual(
            intent["pending_tray"].get("before_inode"),
            [before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns],
        )
        self.assertFalse(self.invoke("restore-tray")["trayOwned"])
        self.assertEqual(self.hidden(), ["other"])

    def test_recycled_inode_after_superseded_restore_relinquishes_ownership(self):
        self.fake_tray(["other", "cirrove"])
        info = self.shell.stat()
        self.receipt.parent.mkdir(parents=True, exist_ok=True)
        stamps = (
            [info.st_dev, info.st_ino],
            [info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns - 1_800_000_000, info.st_ctime_ns - 1_800_000_000],
            [info.st_dev, info.st_ino, info.st_size + 4, info.st_mtime_ns, info.st_ctime_ns],
        )
        for before_stamp in stamps:
            with self.subTest(before_stamp=before_stamp):
                pending = dict(op="restore", expected=["other"], before_inode=before_stamp,
                               inodes=[[info.st_dev, info.st_ino + 1]], started_at=time.time())
                self.receipt.write_text(json.dumps(dict(added_tray_hidden=True, pending_tray=pending)))
                self.assertFalse(self.invoke("probe")["trayOwned"])
                self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": False})
                self.invoke("restore-tray")
                self.assertEqual(self.hidden(), ["other", "cirrove"])

    def test_legacy_pending_restore_without_original_inode_relinquishes_ownership(self):
        self.fake_tray(["other", "cirrove"])
        self.receipt.parent.mkdir(parents=True)
        pending = dict(op="restore", expected=["other"], inodes=[[1, 2]], started_at=time.time())
        self.receipt.write_text(json.dumps(dict(added_tray_hidden=True, pending_tray=pending)))
        self.assertFalse(self.invoke("probe")["trayOwned"])
        self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": False})
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), ["other", "cirrove"])

    def test_write_tray_wait_includes_worker_startup(self):
        with mock.patch.object(sys, "path", [str(PLUGIN_DIR), *sys.path]), \
                mock.patch.object(sys, "dont_write_bytecode", True):
            import companion

        clock = mock.Mock(return_value=0.0)

        def advance(seconds):
            clock.return_value += seconds

        def worker(*args, **kwargs):
            advance(0.06)
            return mock.Mock(stdout='{"committed":false,"pinned":[[1,2]]}')

        with mock.patch.object(subprocess, "run", side_effect=worker), \
                mock.patch.object(time, "monotonic", clock), mock.patch.object(time, "sleep", advance), \
                mock.patch.object(companion, "committed_tray", return_value=None), \
                mock.patch.object(companion, "shell_saves", return_value=[((1, 2), None)]):
            self.assertEqual(companion.write_tray(self.root, ["other"]), [(1, 2)])
        self.assertAlmostEqual(clock.return_value, 1.8, delta=0.021)

    def test_ignored_hide_does_not_claim_user_edits(self):
        self.fake_tray()
        # Even a pre-existing, identical QSaveFile must not count as ours.
        hidden = ["other", "cirrove"]
        self.write_tray(hidden)
        self.shell.replace(self.shell.with_suffix(".json.preexisting"))
        self.write_tray(["other"])
        self.env["IGNORE_WRITE"] = "1"
        self.invoke("hide-tray", success=False)
        del self.env["IGNORE_WRITE"]
        ignored = json.loads(self.receipt.read_text())
        subprocess.run(["omarchy", "bar", "set", "omarchy.tray", "hidden", json.dumps(hidden), "--json"],
                       env=self.env, check=True, capture_output=True)
        probe = self.invoke("probe")
        self.assertTrue(probe["trayHidden"])
        self.assertFalse(probe["trayOwned"])
        self.assertEqual(ignored, {"added_tray_hidden": False})
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), hidden)

    def test_overlapping_tray_setter_blocks_claim_but_command_text_does_not(self):
        self.fake_tray()
        commands = [
            ["omarchy", "bar", "set"], ["omarchy-bar", "set"], ["omarchy-shell", "shell", "setBarWidget"],
            ["omarchy-shell", "-q", "shell", "setBarWidget"], ["omarchy", "shell", "-q", "shell", "setBarWidget"],
            ["qs", "ipc", "-n", "-p", "config", "call", "shell", "setBarWidget"],
            ["quickshell", "ipc", "-n", "-p", "config", "call", "shell", "setBarWidget"],
        ]
        writers = [cmd + ["omarchy.tray", "hidden", "[]", "--json"] for cmd in commands]
        writers.extend([tool, "-", "UNIX-CONNECT:/run/omarchy-shell-test.sock"] for tool in ("socat", "nc", "ncat"))
        for tool, *args in writers:
            setter = self.root / tool
            if tool == "omarchy":
                setter.write_text("#!/usr/bin/python3\nimport sys\nprint('ready', flush=True)\nsys.stdin.read()\n")
            else:
                setter.write_text("#!/bin/sh\necho ready\nread line\n")
            setter.chmod(0o700)
            with self.subTest(tool=tool, args=args), subprocess.Popen(
                    [setter, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as writer:
                self.assertEqual(writer.stdout.readline(), b"ready\n")
                self.write_tray(["other"])
                self.invoke("hide-tray", success=False)
                self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": False})
        self.write_tray(["other"])
        script = "import sys; print('omarchy bar set omarchy.tray hidden', flush=True); sys.stdin.read()"
        with subprocess.Popen([sys.executable, "-c", script], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as other:
            self.assertTrue(other.stdout.readline())
            self.assertTrue(self.invoke("hide-tray")["trayOwned"])

    def test_tray_setter_owns_socket_helper_in_separate_process_group(self):
        self.fake_tray()
        # Omarchy runs socat via timeout, which starts another process group
        # inside the CLI session. This is still our own IPC.
        helper = self.bin / "socat"
        helper.write_text("#!/bin/sh\n/usr/bin/sleep 0.05\n")
        helper.chmod(0o700)
        with (self.bin / "omarchy").open("a") as cli:
            cli.write("""
import subprocess
subprocess.run(["socat", "-", "UNIX-CONNECT:/run/omarchy-shell-test.sock"], process_group=0, check=True)
""")
        self.assertTrue(self.invoke("hide-tray")["trayOwned"])

    def test_descheduled_tray_capture_rejects_new_save(self):
        self.fake_tray()
        with mock.patch.object(sys, "path", [str(PLUGIN_DIR), *sys.path]), \
                mock.patch.object(sys, "dont_write_bytecode", True):
            import companion

        expected = ["other", "cirrove"]
        for phase in ("dispatch", "handoff"):
            for pending in (False, True):
                with self.subTest(phase=phase, pending=pending):
                    self.write_tray(["other"])
                    staged = self.shell.with_suffix(".json.saving")
                    staged.unlink(missing_ok=True)

                    clock = mock.Mock(return_value=0)

                    def paused_tick(_):
                        # A matching save appears during 18 ms without CPU time.
                        clock.return_value += 18_000_000
                        if not staged.exists():
                            doc = json.loads(self.shell.read_text())
                            doc["bar"]["layout"]["right"][0]["hidden"] = expected
                            staged.write_text(json.dumps(doc))
                            if not pending:
                                staged.replace(self.shell)

                    with mock.patch.object(subprocess, "Popen") as launch, \
                            mock.patch.object(time, "monotonic_ns", clock), \
                            mock.patch.object(time, "process_time_ns", return_value=0), \
                            mock.patch.object(time, "sleep", side_effect=paused_tick):
                        proc = launch.return_value.__enter__.return_value
                        proc.poll.side_effect = [None, 0] if phase == "dispatch" else [0]
                        proc.returncode = 0
                        proc.pid = -1
                        with self.assertRaisesRegex(ValueError, "descheduled"):
                            companion.capture_tray(self.shell, expected)

    def test_pre_save_vm_scheduling_pause_does_not_reject_subsequent_clean_save(self):
        self.fake_tray()
        with mock.patch.object(sys, "path", [str(PLUGIN_DIR), *sys.path]), \
                mock.patch.object(sys, "dont_write_bytecode", True):
            import companion

        expected = ["other", "cirrove"]
        self.write_tray(["other"])
        staged = self.shell.with_suffix(".json.saving")
        staged.unlink(missing_ok=True)
        clock = mock.Mock(return_value=0)
        ticks = {"n": 0}

        def vm_tick(_):
            ticks["n"] += 1
            if ticks["n"] == 1:
                # VM preempts worker for 25 ms during child startup before any save exists.
                clock.return_value += 25_000_000
            else:
                # Subsequent 1 ms tick completes the child's atomic save cleanly.
                clock.return_value += 1_000_000
                if not staged.exists():
                    doc = json.loads(self.shell.read_text())
                    doc["bar"]["layout"]["right"][0]["hidden"] = expected
                    staged.write_text(json.dumps(doc))
                    staged.replace(self.shell)

        with mock.patch.object(subprocess, "Popen") as launch, \
                mock.patch.object(time, "monotonic_ns", clock), \
                mock.patch.object(time, "process_time_ns", return_value=0), \
                mock.patch.object(time, "sleep", side_effect=vm_tick):
            proc = launch.return_value.__enter__.return_value
            proc.poll.side_effect = [None, None, 0]
            proc.returncode = 0
            proc.pid = -1
            self.assertEqual(companion.capture_tray(self.shell, expected), {"committed": True, "pinned": []})

    def test_pinned_save_rejects_later_identical_replacement(self):
        self.fake_tray()
        staged = self.shell.with_suffix(".json.saving")
        with subprocess.Popen([sys.executable, PLUGIN_DIR / "companion.py", "hide-tray"],
                              env=dict(self.env, STAGE_ONLY="1"), stdout=subprocess.PIPE) as proc:
            deadline = time.monotonic() + 5
            while not staged.exists() and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertTrue(staged.exists())
            time.sleep(0.4)  # After handoff, during the pinned wait.
            replacement = self.shell.with_suffix(".json.user")
            replacement.write_bytes(staged.read_bytes())
            replacement.replace(self.shell)
            proc.communicate(timeout=5)
        self.assertEqual(proc.returncode, 1)
        info = staged.stat()
        intent = json.loads(self.receipt.read_text())["pending_tray"]
        self.assertEqual(intent["inodes"], [[info.st_dev, info.st_ino]])
        staged.unlink()
        self.assertFalse(self.invoke("probe")["trayOwned"])
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), ["other", "cirrove"])

    def test_failed_cli_cannot_claim_an_atomic_save(self):
        self.fake_tray()
        self.env["LOST_REPLY"] = "1"
        self.assertTrue(self.invoke("hide-tray", success=False)["failed"])
        self.assertFalse(self.invoke("probe")["trayOwned"])
        self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": False})
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), ["other", "cirrove"])

    def test_superseded_tray_save_cannot_claim_identical_settings(self):
        self.fake_tray()
        self.write_tray(["other", "cirrove"])
        pending = self.shell.with_suffix(".json.pending")
        pending.write_bytes(self.shell.read_bytes())
        info = pending.stat()
        self.receipt.parent.mkdir(parents=True)
        for inodes in (None, [], [[info.st_dev, info.st_ino]]):
            intent = dict(op="hide", expected=self.hidden(), started_at=time.time())
            if inodes is not None:
                intent["inodes"] = inodes
            self.receipt.write_text(json.dumps(dict(added_tray_hidden=False, pending_tray=intent)))
            self.assertFalse(self.invoke("probe")["trayOwned"])
        self.assertIn("pending_tray", json.loads(self.receipt.read_text()))
        pending.unlink()
        self.assertFalse(self.invoke("probe")["trayOwned"])
        self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": False})

    def test_async_panel_tray_restoration(self):
        self.fake_tray(["private", "cirrove"])
        self.env["ASYNC"] = "1"
        self.panel_receipt.parent.mkdir(parents=True)
        self.panel_receipt.write_text('{"hid_cirrove":true}')
        result = subprocess.run([sys.executable, INSTALLER, "disable"], env=self.env,
                                capture_output=True, timeout=6)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.hidden(), ["private"])
        self.assertFalse(json.loads(self.panel_receipt.read_text())["hid_cirrove"])

    def test_ignored_tray_write_keeps_only_current_ownership(self):
        self.fake_tray()
        self.env["IGNORE_WRITE"] = "1"
        for action, owned, expected in (("hide-tray", False, False), ("restore-tray", True, True),
                                        ("hide-tray", True, False)):
            with self.subTest(action=action, owned=owned):
                self.write_tray(["private", "cirrove"] if action == "restore-tray" else ["private"])
                if owned:
                    self.receipt.parent.mkdir(parents=True, exist_ok=True)
                    self.receipt.write_text('{"added_tray_hidden":true}')
                self.sets.unlink(missing_ok=True)
                before = self.shell.read_bytes()
                self.assertTrue(self.invoke(action, success=False)["failed"])
                self.assertTrue(self.sets.exists())
                self.assertEqual(self.shell.read_bytes(), before)
                self.assertEqual(json.loads(self.receipt.read_text()), {"added_tray_hidden": expected})

    def test_trayless_layout_preserves_both_receipts(self):
        self.fake_tray()
        rows = ["clock", {"id": PLUGIN_DIR.name, "hideDuplicateTray": True}]
        self.shell.write_text(json.dumps({"version": 1, "bar": {"layout": {"right": rows}}}))
        self.assertFalse(self.invoke("probe")["trayHidden"])
        for args in (("probe",), ("restore-tray",), ("restore-tray", "--stop-auto"), ("hide-tray",)):
            with self.subTest(args=args):
                self.receipt.parent.mkdir(parents=True, exist_ok=True)
                self.receipt.write_text('{"added_tray_hidden":true}')
                self.invoke(*args, success=args == ("probe",))
                self.assertTrue(json.loads(self.receipt.read_text())["added_tray_hidden"])
                self.assertFalse(self.sets.exists())
        self.assert_panel_refuses_restore()

    def test_stop_auto_requires_persisted_opt_out(self):
        self.fake_tray()
        for action, key in (("restore-tray", "hideDuplicateTray"), ("folio-disable", "autoSyncFolio")):
            with self.subTest(action=action):
                self.write_tray(["cirrove"], {"id": PLUGIN_DIR.name, key: True})
                self.env["IGNORE_WRITE"] = "1"
                self.assertTrue(self.invoke(action, "--stop-auto", success=False)["failed"])
                self.assertIn(key, self.sets.read_text())
                del self.env["IGNORE_WRITE"]
                self.env["ASYNC"] = "1"
                self.assertFalse(self.invoke(action, "--stop-auto")["failed"])
                rows = json.loads(self.shell.read_text())["bar"]["layout"]["right"]
                self.assertIs(rows[1][key], False)

    def test_restore_with_auto_hide_does_not_set_anything_on_invalid_layout(self):
        shell = self.root / ".config/omarchy/shell.json"
        shell.parent.mkdir(parents=True)
        shell.write_text('{"version": 1, "bar":{"layout":{"right":[{"id":"omarchy.tray","hidden":false}]}}}')
        cli = self.bin / "omarchy"
        cli.write_text('#!/bin/sh\n[ "$2" = set ] && echo "$4" >> "$HOME/sets"\n')
        cli.chmod(0o700)
        self.invoke("restore-tray", "--stop-auto", success=False)
        self.assertFalse((self.root / "sets").exists())

    def test_user_shell_precedence_and_empty_file_fallback(self):
        self.fake_tray(["cirrove"])
        self.shell.replace(self.defaults)
        self.shell.touch()
        self.assertTrue(self.invoke("probe")["trayHidden"])
        self.shell.write_text('{"version":1,"bar":{"layout":{"left":[{"id":"omarchy.tray"}]}}}')
        self.assertFalse(self.invoke("probe")["trayHidden"])
        self.shell.unlink()
        self.shell.mkdir()
        self.assertFalse(self.invoke("hide-tray", success=False)["trayAvailable"])
        self.assertFalse(self.sets.exists())

    def test_ambiguous_or_unwritable_tray_never_changes_settings_or_ownership(self):
        self.fake_tray()
        home = self.shell
        xdg = self.root / "omarchy/shell.json"
        xdg.parent.mkdir()
        tray = {"id": "omarchy.tray", "hidden": ["private"]}
        for case, layout in {
            "split": {"right": [tray]},
            "broken split link": {"right": [tray]},
            "duplicate sections": {"right": [tray], "left": [{"id": "omarchy.tray"}]},
            "duplicate rows": {"centerBegin": [tray, tray]},
            "shorthand duplicate": {"centerEnd": ["omarchy.tray", tray]},
            "bare tray": {"tray": ["omarchy.tray"]},
            "unknown section": {"other": [tray]},
            "null hidden": {"center": [{"id": "omarchy.tray", "hidden": None}]},
        }.items():
            original = json.dumps({"version": 1, "bar": {"layout": layout}})
            home.write_text(original)
            if case == "split":
                xdg.write_text('{"version": 1, "bar":{"layout":{"left":[{"id":"omarchy.tray"}]}}}')
            elif case == "broken split link":
                xdg.symlink_to(self.root / "missing")
            with self.subTest(case=case, tool="companion"):
                self.assertFalse(self.invoke("hide-tray", success=False)["trayAvailable"])
                self.assertFalse(self.receipt.exists())
                self.assertFalse(self.sets.exists())
                self.assertEqual(home.read_text(), original)
            with self.subTest(case=case, tool="panel"):
                self.assert_panel_refuses_restore()
            xdg.unlink(missing_ok=True)

    def test_default_probe_and_restore_preserve_existing_tray_choice(self):
        original = ["other", "cirrove"]
        self.fake_tray(original)
        self.invoke("probe")
        self.assertFalse(self.target.exists())
        self.assertEqual(self.hidden(), original)
        self.invoke("probe", "--hide-tray")
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), original)

    def test_hide_requires_a_writable_receipt_and_drops_stale_ownership(self):
        self.fake_tray()
        state = self.root / "xdg"
        self.env["XDG_STATE_HOME"] = str(state)
        state.touch()
        self.invoke("hide-tray", success=False)
        self.assertEqual(self.hidden(), ["other"])
        state.unlink()
        self.invoke("hide-tray")
        self.write_tray(["other"])  # The user restored the icon outside Cirrove.
        self.assertFalse(self.invoke("probe")["trayOwned"])
        self.write_tray(["cirrove"])  # They later hid it themselves.
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), ["cirrove"])

    def test_explicit_hide_owns_only_its_entry(self):
        self.fake_tray()
        self.invoke("probe")
        self.assertFalse(self.target.exists())
        self.assertEqual(self.hidden(), ["other"])
        self.assertTrue(self.invoke("hide-tray")["trayOwned"])
        receipt = self.receipt
        self.assertEqual(receipt.parent.stat().st_mode & 0o777, 0o700)
        self.assertEqual(receipt.stat().st_mode & 0o777, 0o600)
        self.assertTrue(json.loads(receipt.read_text())["added_tray_hidden"])
        self.write_tray(["other", "cirrove", "new"])
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), ["other", "new"])
        self.assertFalse(json.loads(receipt.read_text())["added_tray_hidden"])

    def test_tray_and_yazi_are_explicit_and_preserve_other_entries(self):
        self.fake_tray()
        helper = self.root / ".local/lib/cirrove/cirrove-yazi-plugin"
        helper.parent.mkdir(parents=True)
        helper.write_text('#!/bin/sh\necho "$1" > "$HOME/action"\n')
        helper.chmod(0o700)
        for _ in range(2):
            self.assertTrue(self.invoke("probe", "--hide-tray")["trayHidden"])
        self.assertEqual(self.hidden(), ["other", "cirrove"])
        self.invoke("restore-tray")
        self.assertEqual(self.hidden(), ["other"])
        self.assertEqual(self.invoke("probe")["yaziPluginState"], "available")
        for action in ("enable", "disable"):
            self.invoke("yazi-" + action)
            self.assertEqual((self.root / "action").read_text().strip(), action)

    def test_detect_file_managers(self):
        for path in (self.data / "nautilus-python/extensions/cirrove.py",
                     self.root / "strata/providers/cirrove/provider.json",
                     self.root / "yazi/plugins/cirrove.yazi/main.lua",
                     self.root / "yazi/plugins/cirrove.yazi/helper.py"):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()
        result = self.invoke("probe")
        for key in ("cirroveInstalled", "desktopInstalled", "nautilusInstalled",
                    "nautilusExtensionActive", "strataActive", "folioInstalled", "yaziInstalled"):
            self.assertTrue(result[key], key)
        self.assertEqual(result["yaziPluginState"], "active")

    def test_no_cli_no_auto_folio(self):
        (self.bin / "cirrove").unlink()
        status = self.invoke("probe", "--auto-folio")
        self.assertFalse(status["cirroveInstalled"])
        self.assertFalse(self.target.exists())


class OmarchyPanelInstallerTests(TrayTestCase):
    def test_enable_and_disable_manage_plugin_and_preserve_other_hidden_tray_items(self) -> None:
        with tempfile.TemporaryDirectory(prefix="cirrove-omarchy-inst-") as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            cfg_dir = root / ".config"
            state_dir = root / "state"
            bin_dir.mkdir(mode=0o700)
            (cfg_dir / "omarchy").mkdir(parents=True, mode=0o700)
            state_dir.mkdir(mode=0o700)

            shell_json = cfg_dir / "omarchy/shell.json"
            shell_json.write_text(
                json.dumps(
                    {
                        "version": 1,
                        "bar": {
                            "layout": {
                                "right": [
                                    {"id": "omarchy.tray", "hidden": ["io.github.Dandiccf.Lumi"]},
                                    {"id": "lumi.tray"},
                                ]
                            }
                        },
                    }
                ),
                encoding="utf-8",
            )
            fake_state = root / "fake-omarchy-state.json"
            fake_state.write_text(
                json.dumps({"hidden": ["io.github.Dandiccf.Lumi"], "disabled": [], "placed": []}),
                encoding="utf-8",
            )

            fake_omarchy = bin_dir / "omarchy"
            fake_omarchy.write_text(
                f"""#!/usr/bin/python3
import json, pathlib, sys
st_path = pathlib.Path({str(fake_state)!r})
st = json.loads(st_path.read_text())
args = sys.argv[1:]
if args[:2] == ["plugin", "validate"]:
    assert (pathlib.Path(args[2]) / "manifest.json").is_file()
    sys.exit(0)
if args == ["plugin", "list", "--json"]:
    print(json.dumps([{{"id": "cirrove.tray", "enabled": "cirrove.tray" not in st["disabled"]}}]))
    sys.exit(0)
if args[:2] == ["plugin", "disable"]:
    st["disabled"].append(args[2])
    st_path.write_text(json.dumps(st))
    sys.exit(0)
if args[:4] == ["bar", "get", "omarchy.tray", "hidden"]:
    print(json.dumps(st["hidden"]))
    sys.exit(0)
if args[:4] == ["bar", "set", "omarchy.tray", "hidden"]:
    st["hidden"] = json.loads(args[4])
    st_path.write_text(json.dumps(st))
    sys.exit(0)
raise SystemExit(f"unexpected fake omarchy args: {{args}}")
""",
                encoding="utf-8",
            )
            fake_omarchy.chmod(0o700)

            fake_shell = bin_dir / "omarchy-shell"
            fake_shell.write_text(
                f"""#!/usr/bin/python3
import json, pathlib, sys
st_path = pathlib.Path({str(fake_state)!r})
st = json.loads(st_path.read_text())
args = sys.argv[1:]
if args == ["shell", "rescanPlugins"]:
    print("ok")
    sys.exit(0)
if args == ["shell", "reloadPlugins"]:
    st.setdefault("reloaded", 0)
    st["reloaded"] += 1
    st_path.write_text(json.dumps(st))
    print("ok")
    sys.exit(0)
if args[:2] == ["shell", "putBarWidget"]:
    st["placed"].append((args[2], json.loads(args[3])))
    shell = pathlib.Path({str(shell_json)!r})
    doc = json.loads(shell.read_text())
    doc["bar"]["layout"]["right"].append(dict(id=args[2]))
    shell.write_text(json.dumps(doc))
    st_path.write_text(json.dumps(st))
    print("ok")
    sys.exit(0)
if args == ["io.github.dandiccf.cirrove", "probe"]:
    print(json.dumps({{"running": True, "health": "ready", "accounts": 1}}))
    sys.exit(0)
if args in (["io.github.dandiccf.cirrove", "refresh"], ["io.github.dandiccf.cirrove", "clearUpdate"]):
    st.setdefault("ipc", []).append(args[1])
    st_path.write_text(json.dumps(st))
    print("ok")
    sys.exit(0)
raise SystemExit(f"unexpected fake omarchy-shell args: {{args}}")
""",
                encoding="utf-8",
            )
            fake_shell.chmod(0o700)

            env = {
                **os.environ,
                "PATH": f"{bin_dir}:{os.environ.get('PATH', '/usr/bin')}",
                "HOME": str(root),
                "XDG_CONFIG_HOME": str(root / "unused-xdg"),
                "XDG_STATE_HOME": str(state_dir),
            }

            # Before enable, sync-if-enabled must be a clean no-op.
            subprocess.run(
                [sys.executable, str(INSTALLER), "sync-if-enabled", "--payload", str(PLUGIN_DIR)],
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertFalse((cfg_dir / "omarchy/plugins/io.github.dandiccf.cirrove").exists())

            legacy = cfg_dir / "omarchy/plugins/cirrove.tray"
            legacy.mkdir(parents=True)
            (legacy / "manifest.json").write_text('{"id":"cirrove.tray"}')
            subprocess.run(
                [sys.executable, str(INSTALLER), "sync-if-enabled", "--payload", str(PLUGIN_DIR)],
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            st = json.loads(fake_state.read_text(encoding="utf-8"))
            self.assertEqual(st["hidden"], ["io.github.Dandiccf.Lumi"])
            self.assertEqual(st["disabled"], ["cirrove.tray"])
            self.assertTrue((legacy / "manifest.json").is_file())
            self.assertEqual(st["placed"], [["io.github.dandiccf.cirrove", {"after": "lumi.tray"}]])
            installed_manifest = json.loads(
                (cfg_dir / "omarchy/plugins/io.github.dandiccf.cirrove/manifest.json").read_text(encoding="utf-8")
            )
            first_entry = installed_manifest["entryPoints"]["barWidget"]
            self.assertTrue(first_entry.startswith("versions/"))
            # Ensure daemon state dir was never created or polluted.
            self.assertFalse((state_dir / "cirrove").exists())

            # Simulate an upgraded package payload and verify sync-if-enabled switches revision and refreshes IPC.
            upgraded_payload = root / "upgraded-payload"
            shutil.copytree(PLUGIN_DIR, upgraded_payload)
            with (upgraded_payload / "Widget.qml").open("a", encoding="utf-8") as fh:
                fh.write("\n// upgraded revision\n")
            subprocess.run(
                [sys.executable, str(INSTALLER), "sync-if-enabled", "--payload", str(upgraded_payload)],
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            synced_manifest = json.loads(
                (cfg_dir / "omarchy/plugins/io.github.dandiccf.cirrove/manifest.json").read_text(encoding="utf-8")
            )
            self.assertNotEqual(synced_manifest["entryPoints"]["barWidget"], first_entry)
            st_synced = json.loads(fake_state.read_text(encoding="utf-8"))
            self.assertIn("clearUpdate", st_synced.get("ipc", []))
            self.assertIn("refresh", st_synced.get("ipc", []))

            subprocess.run(
                [sys.executable, str(INSTALLER), "disable"],
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            st_after = json.loads(fake_state.read_text(encoding="utf-8"))
            self.assertEqual(st_after["hidden"], ["io.github.Dandiccf.Lumi"])
            self.assertEqual(st_after["disabled"], ["cirrove.tray", "io.github.dandiccf.cirrove"])

            # A Marketplace checkout is owned by Omarchy. Package updates must leave it alone.
            marketplace = cfg_dir / "omarchy/plugins/io.github.dandiccf.cirrove/manifest.json"
            original = (PLUGIN_DIR / "manifest.json").read_bytes()
            marketplace.write_bytes(original)
            subprocess.run([sys.executable, INSTALLER, "sync-if-enabled", "--payload", PLUGIN_DIR],
                           env=env, check=True, capture_output=True)
            self.assertEqual(marketplace.read_bytes(), original)

    @unittest.skipUnless(Path("/usr/bin/omarchy").is_file(), "Omarchy CLI unavailable")
    def test_migrated_mixed_tray_restoration_requires_confirmed_write(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            shell = home / ".config/omarchy/shell.json"
            shell.parent.mkdir(parents=True)
            receipt = home / ".local/state/cirrove-omarchy-panel/installation.json"
            receipt.parent.mkdir(parents=True)
            receipt.write_text('{"hid_cirrove":true}')
            original = ["private", "cirrove", "another"]
            rows = ["clock", {"id": "omarchy.tray", "hidden": original}, {"id": "cirrove.tray"}]
            shell.write_text(json.dumps({"version": 1, "bar": {"layout": {"right": rows}}}))
            ipc = home / "omarchy-shell"
            ipc.write_text("""#!/usr/bin/python3
import json, os, sys
from pathlib import Path
path = Path.home() / ".config/omarchy/shell.json"
doc = json.loads(path.read_text())
rows = doc["bar"]["layout"]["right"]
args = sys.argv[1:]
if args[1] == "probe":
    print('{"health":"ready"}')
    sys.exit(0)
if args[1] == "listPlugins":
    print(json.dumps([{"id": r["id"], "enabled": True} for r in rows if isinstance(r, dict)]))
    sys.exit(0)
if args[1] == "setPluginEnabled":
    rows[:] = [r for r in rows if not isinstance(r, dict) or r["id"] != args[2]]
elif args[1] == "setBarWidget":
    assert args[2:4] == ["omarchy.tray", "hidden"]
    if os.getenv("WRITE") == "fail":
        sys.exit(1)
    if os.getenv("WRITE") == "apply":
        rows[1]["hidden"] = json.loads(args[4])
else:
    assert args[1] in ("reloadConfig", "rescanPlugins", "reloadPlugins")
path.write_text(json.dumps(doc))
print("ok")
""")
            ipc.chmod(0o700)
            env = dict(HOME=tmp, PATH=tmp + ":/usr/bin", OMARCHY_PATH=tmp, OMARCHY_PACKAGED_BIN_DIR="/usr/bin")
            def run(action, write=""):
                return subprocess.run([sys.executable, INSTALLER, action], env=dict(env, WRITE=write),
                                      capture_output=True, timeout=10)
            def layout():
                return json.loads(shell.read_text())["bar"]["layout"]["right"]
            result = run("sync-if-enabled")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(layout(), rows[:2] + [{"id": PLUGIN_DIR.name}])
            self.assertTrue(json.loads(receipt.read_text())["hid_cirrove"])
            for write in ("fail", "ignored", "apply"):
                with self.subTest(write=write):
                    result = run("disable", write)
                    restored = write == "apply"
                    self.assertEqual(layout()[1]["hidden"], ["private", "another"] if restored else original)
                    self.assertEqual(json.loads(receipt.read_text())["hid_cirrove"], not restored)
                    self.assertEqual(result.returncode == 0, restored, result.stderr)

    def check_registry(self, home, doc):
        # Exercise the actual shell scanner when an Omarchy checkout is available.
        source = Path(os.environ.get("OMARCHY_PATH") or "/usr/share/omarchy") / "shell"
        registry = source / "services/PluginRegistry.qml"
        if not (registry.is_file() and shutil.which("quickshell") and shutil.which("dbus-run-session")):
            return

        # A known manifest proves the scan read this synthetic home's plugin directory.
        legacy = home / ".config/omarchy/plugins/cirrove.tray"
        legacy.mkdir(parents=True)
        manifest = json.loads((PLUGIN_DIR / "manifest.json").read_text())
        manifest["id"] = legacy.name
        (legacy / "manifest.json").write_text(json.dumps(manifest))
        harness = home / "scan"
        harness.mkdir()
        shutil.copy2(registry, harness)
        shutil.copytree(source / "Commons", harness / "Commons")
        (harness / "shell.qml").write_text("""import Quickshell
ShellRoot {
    PluginRegistry {
        shellConfigProvider: () => JSON.parse(Quickshell.env("FIXTURE"))
        onScanFinished: {
            const id = Quickshell.env("PLUGIN")
            const registered = !!installedPlugins[id]
            console.log("legacy", !!installedPlugins["cirrove.tray"] && isEnabled("cirrove.tray"),
                        "registered", registered, "enabled", registered && isEnabled(id))
            Qt.quit()
        }
    }
}
""")
        runtime = home / "runtime"
        runtime.mkdir(mode=0o700)
        env = dict(HOME=str(home), PATH="/usr/bin", LANG="C.UTF-8", XDG_RUNTIME_DIR=str(runtime),
                   TMPDIR=str(home), QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software",
                   PLUGIN=PLUGIN_DIR.name, FIXTURE=json.dumps(doc))
        result = subprocess.run(["dbus-run-session", "--", "quickshell", "-p", harness, "--no-color"],
                                env=env, text=True, capture_output=True, timeout=10)
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, 0, output)
        self.assertIn("legacy true registered false enabled false", output)

    def check_legacy_migration(self, installer, action, state, fault="", existing=False, delay=None):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            shell = home / ".config/omarchy/shell.json"
            defaults = home / "defaults/config/omarchy/shell.json"
            defaults.parent.mkdir(parents=True)
            prefs = dict(checkUpdates=False, updateCheckHours=17)
            old = dict(id="cirrove.tray", **prefs)
            rows = ["clock", old, "volume"]
            layout = {"centerEnd": rows, "right": []}
            if fault == "duplicate legacy":
                layout["right"].append("cirrove.tray")
            if fault == "duplicate plugin":
                layout["right"].extend([PLUGIN_DIR.name, {"id": PLUGIN_DIR.name}])
            if fault == "conflict":
                layout["right"].append({"id": PLUGIN_DIR.name})
            elif fault == "conflicting hours":
                layout["right"].append(dict(id=PLUGIN_DIR.name, checkUpdates=False, updateCheckHours=6))
            elif fault and not fault.startswith("duplicate"):
                layout["right"].append(dict(id=PLUGIN_DIR.name, **prefs) if existing else PLUGIN_DIR.name)
            doc = {"version": 1, "bar": {"layout": layout}}
            original = json.dumps(doc).encode()
            defaults.write_bytes(original)
            replacement = dict(id=PLUGIN_DIR.name, **prefs)
            if state == "populated" and not fault:
                # A user layout takes precedence and may already contain the new widget.
                layout["right"].append(dict(id=PLUGIN_DIR.name, checkUpdates=True, autoSyncFolio=True))
                replacement["autoSyncFolio"] = True
            if state != "absent":
                shell.parent.mkdir(parents=True)
                if fault == "after disable":
                    shell.symlink_to(home / "dotfiles.json")
                shell.write_bytes(json.dumps(doc).encode() if state == "populated" else b"")
            before = shell.read_bytes() if shell.exists() else None

            destination = shell.parent / "plugins" / PLUGIN_DIR.name
            if existing:
                entry = "versions/previous/Widget.qml"
                (destination / entry).parent.mkdir(parents=True)
                (destination / entry).write_text("// previous version")
                manifest = json.loads((PLUGIN_DIR / "manifest.json").read_text())
                manifest["entryPoints"]["barWidget"] = entry
                (destination / "manifest.json").write_text(json.dumps(manifest))

            def installed_files():
                if not destination.exists():
                    return None
                return {p.relative_to(destination): p.read_bytes() for p in destination.rglob("*") if p.is_file()}

            previous = installed_files()
            # The running shell mutates its in-memory layout. Only reloadConfig
            # imports an externally written shell.json before the next mutation.
            (home / "memory").write_text(json.dumps(doc))
            cli = home / "omarchy"
            cli.write_text("""#!/usr/bin/python3
""" + ASYNC_WRITE + """
import json, os, sys
from pathlib import Path
home = Path.home()
user = home / ".config/omarchy/shell.json"
defaults = home / "defaults/config/omarchy/shell.json"
memory = home / "memory"
doc = json.loads(memory.read_text())
layout = doc["bar"]["layout"]
args = sys.argv[1:]
fault = os.environ["FAULT"]
with (home / "calls").open("a") as log:
    print(*args[:2], file=log)
if args[:2] == ["plugin", "validate"]:
    if fault == "duplicate during validation":
        layout["right"].extend(["io.github.dandiccf.cirrove"] * 2)
        memory.write_text(json.dumps(doc))
        user.write_bytes(memory.read_bytes())
    sys.exit(0)
if args == ["shell", "reloadConfig"]:
    source = user if user.is_file() and user.stat().st_size else defaults
    memory.write_bytes(source.read_bytes())
elif args == ["plugin", "list", "--json"]:
    print("[]")
    sys.exit(0)
elif args[:2] == ["shell", "putBarWidget"]:
    layout["right"].append(dict(id=args[2], checkUpdates=True, updateCheckHours=6))
    memory.write_text(json.dumps(doc))
    user.write_bytes(memory.read_bytes())
elif args[-1] == "probe":
    (home / "at-probe").write_text(json.dumps(layout))
    if fault == "before disable":
        layout["centerEnd"][2]["checkUpdates"] = True
        user.write_text(json.dumps(doc))
    print('{}' if fault == "probe" else '{"health":"ready"}')
    sys.exit(0)
elif args[:2] == ["plugin", "disable"]:
    assert args[2] == "cirrove.tray"
    receipt = home / ".local/state/cirrove-omarchy-panel/installation.json"
    if receipt.is_file():
        (home / "at-disable").write_bytes(receipt.read_bytes())
    if fault == "dropped":
        sys.exit(1)
    layout["centerEnd"].pop(1)
    if fault == "after disable":
        layout["centerEnd"][1]["updateCheckHours"] = 6
    memory.write_text(json.dumps(doc))
    if os.environ.get("SAVE_DELAY"):
        queue_write(user, doc)
        if fault == "lost reply":
            sys.exit(1)
    else:
        user.write_bytes(memory.read_bytes())
else:
    assert args[1] in ("rescanPlugins", "reloadPlugins", "clearUpdate", "refresh")
print("ok")
""")
            cli.chmod(0o700)
            (home / "omarchy-shell").symlink_to(cli)
            env = dict(HOME=tmp, PATH=tmp, OMARCHY_PATH=str(home / "defaults"), FAULT=fault)
            if delay:
                env["SAVE_DELAY"] = str(delay)
            receipt = home / ".local/state/cirrove-omarchy-panel/installation.json"
            result = subprocess.run([sys.executable, installer, action], env=env,
                                    capture_output=True, timeout=10)
            at_exit = json.loads(receipt.read_text()) if receipt.exists() else {}
            published = (destination / "manifest.json").is_file()
            if delay:
                await_save(shell)
            self.assertEqual(defaults.read_bytes(), original)
            log = home / "calls"
            calls = log.read_text().splitlines() if log.exists() else []
            if fault == "after disable":
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue(published)
                self.assertIs(at_exit["pending_legacy_disable"], False)
                self.assertTrue(shell.is_symlink())
                saved = json.loads(shell.read_text())["bar"]["layout"]
                self.assertEqual(saved["centerEnd"], ["clock", dict(replacement, updateCheckHours=6), "volume"])
            elif fault and fault not in ("lost reply", "dropped"):
                if fault == "duplicate during validation":
                    layout["right"].extend([PLUGIN_DIR.name] * 2)
                    before = json.dumps(doc).encode()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(shell.read_bytes() if shell.exists() else None, before)
                self.assertEqual(json.loads((home / "memory").read_text()), doc)
                self.assertNotIn("plugin disable", calls)
                if not existing:
                    self.check_registry(home, doc)
                self.assertEqual(destination.exists(), existing)
                if existing:
                    self.assertEqual(set(installed_files()), set(previous))
                    self.assertEqual(installed_files(), previous)
                if fault.startswith("conflict"):
                    self.assertIn(b"Conflicting legacy and replacement Cirrove widget settings", result.stderr)
                    self.assertEqual(calls, [])
                    return
                if fault.startswith("duplicate"):
                    self.assertIn(b"Ambiguous Cirrove widget layout", result.stderr)
                    self.assertEqual(calls, ["plugin validate"] if fault == "duplicate during validation" else [])
                    return
                if fault == "probe":
                    self.assertIn(b"The native Cirrove panel did not load", result.stderr)
                else:
                    self.assertIn(b"Could not confirm Cirrove update preferences", result.stderr)
                rollback = ["shell reloadConfig", "shell rescanPlugins"]
                if existing:
                    rollback.append("shell reloadPlugins")
                self.assertEqual(calls[-len(rollback):], rollback)
                state_dir = home / ".local/state/cirrove-omarchy-panel"
                self.assertEqual(len(list(state_dir.glob("*/failed-plugin/manifest.json"))), 1)
            else:
                if fault == "dropped" or (delay and delay > 5):
                    self.assertEqual(result.returncode, 1)
                    self.assertIn(b"retirement is still pending", result.stderr)
                    self.assertTrue(published)
                    self.assertTrue(at_exit["pending_legacy_disable"])
                    if fault == "dropped":
                        # Repair a missing manifest while retrying the disabled IPC.
                        (destination / "manifest.json").unlink()
                    result = subprocess.run([sys.executable, installer, "sync-if-enabled"],
                                            env=dict(env, FAULT="", SAVE_DELAY=""),
                                            capture_output=True, timeout=10)
                    if fault != "dropped":
                        self.assertEqual(log.read_text().splitlines().count("plugin disable"), 1)
                        self.assertIn(f"{PLUGIN_DIR.name} refresh", log.read_text())
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue((destination / "manifest.json").is_file())
                intent = json.loads((home / "at-disable").read_text())
                self.assertTrue(intent["pending_legacy_disable"])
                self.assertIs(json.loads(receipt.read_text())["pending_legacy_disable"], False)
                self.assertEqual(receipt.stat().st_mode & 0o777, 0o600)
                migrated = json.loads(shell.read_text())
                self.assertEqual(migrated, {
                    "version": 1, "bar": {"layout": {
                        "centerEnd": ["clock", replacement, "volume"], "right": []}}})
                self.assertIs(migrated["bar"]["layout"]["centerEnd"][1]["checkUpdates"], False)
                self.assertIn("plugin disable", calls)
            self.assertEqual(calls[1:4], ["shell reloadConfig", "shell rescanPlugins", "shell reloadPlugins"])
            self.assertEqual(calls[4], f"{PLUGIN_DIR.name} probe")
            self.assertEqual(json.loads((home / "at-probe").read_text()),
                             {"centerEnd": ["clock", old, replacement, "volume"], "right": []})

    def test_offscreen_fileview_migration(self):
        source = Path(os.environ.get("OMARCHY_PATH") or "/usr/share/omarchy") / "shell"
        if not ((source / "services/PluginRegistry.qml").is_file()
                and all(shutil.which(x) for x in ("quickshell", "dbus-run-session"))):
            self.skipTest("Omarchy shell and Quickshell required")
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            subprocess.run(["bash", OMARCHY_DIR / "stage-panel.sh", stage, PLUGIN_DIR.name],
                           cwd=ROOT, check=True)
            packaged = stage / "usr/lib/cirrove/cirrove-omarchy-panel"
            for installer, action in ((INSTALLER, "sync-if-enabled"), (packaged, "enable")):
                for state, case in (("populated", "matching"), ("absent", "normal"), ("empty", "normal"),
                                    ("populated", "conflict"), ("populated", "lost"), ("populated", "stale")):
                    with self.subTest(action=action, state=state, case=case), tempfile.TemporaryDirectory() as home:
                        self.run_offscreen_migration(Path(home), source, installer, action, state, case)

    def prepare_shell(self, home, source):
        harness = home / "shell"
        harness.mkdir()
        shutil.copy2(ROOT / "scripts/omarchy-test-shell.qml", harness / "shell.qml")
        shutil.copy2(source / "services/PluginRegistry.qml", harness)
        shutil.copy2(source / "plugins/bar/BarModel.js", harness)
        for directory in ("Commons", "Ui"):
            shutil.copytree(source / directory, harness / directory)

        # Qt offscreen has no layer-shell backend. Only replace the popup
        # window. The actual widget, startup timer and IPC handler run as shipped.
        (harness / "Ui/KeyboardPanel.qml").write_text("""import QtQuick
Item {
    property var anchorItem
    property var owner
    property var bar
    property bool open
    property var focusTarget
    property int contentWidth
    property int contentHeight
    property Component content
    property Item loadedContent: null
    property real loadedContentHeight: 0
    function fittedContentWidth(n) { return n }
    function fittedContentHeight(n, limit) { return Math.min(n, limit) }
}
""")
        return harness

    def run_offscreen_migration(self, home, source, installer, action, state, case):
        harness = self.prepare_shell(home, source)
        shell = home / ".config/omarchy/shell.json"
        legacy = shell.parent / "plugins/cirrove.tray"
        legacy.mkdir(parents=True)
        manifest = json.loads((PLUGIN_DIR / "manifest.json").read_text())
        (legacy / "manifest.json").write_text(json.dumps(dict(manifest, id=legacy.name)))
        destination = legacy.parent / PLUGIN_DIR.name
        installed = case in ("conflict", "matching", "lost")
        if installed:
            shutil.copytree(PLUGIN_DIR, destination / "versions/previous")
            manifest["entryPoints"]["barWidget"] = "versions/previous/Widget.qml"
            (destination / "manifest.json").write_text(json.dumps(manifest))
        replacement = dict(id=PLUGIN_DIR.name, checkUpdates=False, updateCheckHours=17)
        right = [] if case == "normal" else [replacement if case in ("matching", "lost") else PLUGIN_DIR.name]
        layout = dict(centerEnd=["clock", dict(replacement, id=legacy.name), "volume"], right=right)
        original = json.dumps(dict(version=1, bar=dict(layout=layout)))
        defaults = home / "config/omarchy/shell.json"
        defaults.parent.mkdir(parents=True)
        defaults.write_text(original)
        if state != "absent":
            shell.write_text(original if state == "populated" else "")
        if case == "conflict":
            before = (shell.stat().st_ino, destination.stat().st_mtime_ns)

        # Only the synthetic shell receives IPC. Exercise the loaded widget's
        # actual probe, and lose the reply after queuing a write in the lost and stale cases.
        cli = home / "omarchy"
        cli.write_text("""#!/bin/sh
echo "$*" >> "$HOME/calls"
case "$1 $2" in
    "plugin validate") exit 0 ;;
    "plugin list") exec quickshell ipc -n -p "$HOME/shell" call shell listPlugins ;;
    "plugin disable")
        quickshell ipc -n -p "$HOME/shell" call shell disableLegacy || exit 1
        case "$CASE" in lost|stale) exit 1 ;; esac ;;
    *) exec quickshell ipc -n -p "$HOME/shell" call -- "$@" ;;
esac
""")
        cli.chmod(0o700)
        (home / "omarchy-shell").symlink_to(cli)
        mock = home / "cirrove"
        mock.write_text('#!/bin/sh\necho "$*" >> "$HOME/mock"\necho "{}"\n')
        mock.chmod(0o700)
        env = dict(HOME=str(home), PATH=f"{home}:/usr/bin", LANG="C.UTF-8", XDG_RUNTIME_DIR=str(home),
                   TMPDIR=str(home), QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software",
                   PLUGIN=PLUGIN_DIR.name, FIXTURE=original, OMARCHY_PATH=str(home),
                   INSTALLER=str(installer), ACTION=action, CASE=case)
        result = subprocess.run(["dbus-run-session", "--", "quickshell", "-p", harness, "--no-color"],
                                env=env, text=True, capture_output=True, timeout=22)
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, 0, output)
        self.assertNotIn("ERROR", output)
        self.assertEqual(defaults.read_text(), original)
        calls = (home / "mock").read_text().splitlines()
        start = calls.index("start")
        self.assertEqual(calls[:start].count("update --check-json"), int(case == "conflict"), output)
        self.assertNotIn("update --check-json", calls[start:], output)
        if installed:
            self.assertIn("loaded versions/previous/Widget.qml", output)
        if case == "conflict":
            self.assertIn("Conflicting legacy and replacement Cirrove widget settings", output)
            self.assertFalse((home / "calls").exists())
            self.assertEqual((shell.stat().st_ino, destination.stat().st_mtime_ns), before)
        else:
            self.assertIn("centerEnd 2 false 17", output)
            self.assertIn("plugin disable cirrove.tray", (home / "calls").read_text())
        if case == "conflict":
            self.assertIn("helper exit 1", output)
            self.assertEqual(shell.read_text(), original)
            self.assertEqual(destination.exists(), installed)
            self.assertIn("final " + ("versions/previous/Widget.qml" if installed else "absent"), output)
        else:
            self.assertIn("helper exit 0", output)
            self.assertIn("centerEnd 1 false 17", output)
            self.assertIn("final versions/", output)
            saved = json.loads(shell.read_text())["bar"]["layout"]
            self.assertEqual(saved["centerEnd"], ["clock", replacement, "volume"])
            self.assertEqual(saved["right"], [])
            self.assertTrue((destination / "manifest.json").is_file())

    @contextmanager
    def delayed_shell(self, case, delay, *, owned=False):
        # Hold the real Qt commit after FileView has opened and written its
        # QSaveFile. A QML timer before setText would leave no inode to identify.
        source = Path(os.environ.get("OMARCHY_PATH") or "/usr/share/omarchy") / "shell"
        if not ((source / "services/PluginRegistry.qml").is_file()
                and all(shutil.which(x) for x in ("quickshell", "dbus-run-session", "g++", "pkg-config", "omarchy"))
                and subprocess.run(["pkg-config", "--exists", "Qt6Core"]).returncode == 0):
            self.skipTest("Omarchy, Quickshell and Qt6Core development files required")
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            harness = self.prepare_shell(home, source)
            if case in ("ignored", "delayed", "retry", "abort"):
                # Omarchy starts FileView.setText in the IPC handler. Delay only
                # QSaveFile::commit, keeping the migration fixture's timer separate.
                qml = harness / "shell.qml"
                source_text = qml.read_text().replace("flush.start()", "file.setText(flush.pending)")
                if case == "retry":
                    # Accept the first two saves, then ignore Cirrove's hide retry.
                    source_text = source_text.replace("if (shell.ignoreNextWrite)", "if (++writes === 3)").replace(
                        'target: "shell"', 'target: "shell"\n        property int writes: 0')
                qml.write_text(source_text)
            lib = home / "delay.so"
            flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "Qt6Core"], text=True)
            interposer = ROOT / "scripts/omarchy-delay-save.cpp"
            if case == "abort":
                # Cancel only the first delayed QSaveFile, so a retry can commit.
                commit = "const bool saved = commitFile(this);"
                source_text = interposer.read_text().replace(
                    commit, 'if (QFile::remove(home + "/cancel")) cancelWriting();\n    ' + commit)
                interposer = home / "abort.cpp"
                interposer.write_text(source_text)
                (home / "cancel").touch()
            subprocess.run(["g++", "-shared", "-fPIC", interposer,
                            "-o", lib, *flags.split(), "-ldl"], check=True)
            shell = home / ".config/omarchy/shell.json"
            legacy = shell.parent / "plugins/cirrove.tray"
            legacy.mkdir(parents=True)
            manifest = json.loads((PLUGIN_DIR / "manifest.json").read_text())
            (legacy / "manifest.json").write_text(json.dumps(dict(manifest, id=legacy.name)))
            layout = dict(right=[dict(id="omarchy.tray", hidden=["other"])])
            if owned:
                layout["right"][0]["hidden"].append("cirrove")
                receipt = home / ".local/state/cirrove-omarchy-companion/state.json"
                receipt.parent.mkdir(parents=True)
                receipt.write_text(json.dumps({"added_tray_hidden": True}))
            if case in ("populated", "absent", "empty"):
                layout["centerEnd"] = ["clock", dict(id=legacy.name, checkUpdates=False, updateCheckHours=17)]
            original = json.dumps(dict(version=1, bar=dict(layout=layout)))
            defaults = home / "config/omarchy/shell.json"
            defaults.parent.mkdir(parents=True)
            defaults.write_text(original)
            if case != "absent":
                shell.write_text("" if case == "empty" else original)
            for name, script in {
                # Prefix arrays so the Quickshell CLI does not split them into positional arguments.
                "omarchy-shell": """if [ "$1" = -q ]; then shift; fi
if [ "$2" = setBarWidget ]; then
    set -- "$1" "$2" "$3" "$4" "json:$5" "$6"
fi
exec quickshell ipc -n -p "$HOME/shell" call "$@"
""",
                "cirrove": 'echo "{}"',
            }.items():
                tool = home / name
                tool.write_text("#!/bin/sh\n" + script + "\n")
                tool.chmod(0o700)
            env = dict(HOME=tmp, PATH=f"{home}:/usr/bin", LANG="C.UTF-8", XDG_RUNTIME_DIR=tmp,
                       TMPDIR=tmp, QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software",
                       PLUGIN=PLUGIN_DIR.name, FIXTURE=original, OMARCHY_PATH=tmp, MANUAL="1",
                       OMARCHY_PACKAGED_BIN_DIR="/usr/bin", CASE=case, SAVE_MS=str(delay))
            log = home / "log"
            with log.open("w") as stream, subprocess.Popen(
                    ["dbus-run-session", "--", "env", f"LD_PRELOAD={lib}", "quickshell", "-p", harness, "--no-color"],
                    env=env, stdout=stream, stderr=subprocess.STDOUT) as proc:
                try:
                    self.await_event(lambda: "fixture ready" in log.read_text(), log)
                    yield home, shell, env
                finally:
                    subprocess.run(["omarchy-shell", "shell", "finish"], env=env, capture_output=True, timeout=3)
                    proc.wait(timeout=5)
            self.assertEqual(proc.returncode, 0, log.read_text())
            self.assertNotIn("ERROR", log.read_text())
            self.assertEqual(defaults.read_text(), original)

    def test_offscreen_ignored_tray_write_does_not_claim_user_save(self):
        for lag in (0.4, 0):
            for delay, first in ((0, "different"), (0, "other"), (2500, "other")):
                with self.subTest(lag=lag, delay=delay, first=first):
                    self.check_ignored_hide("standard", delay, first, lag)

    def test_offscreen_ignored_hide_with_independent_writer(self):
        for case in ("quiet", "suspended"):
            for delay in (0, 2500):
                with self.subTest(case=case, delay=delay):
                    self.check_ignored_hide(case, delay, "other")
        for first in ("other", "different"):
            with self.subTest(case="retry", first=first):
                self.check_ignored_hide("retry", 0, first)

    def check_ignored_hide(self, case, delay, first, lag=0):
        with self.delayed_shell("retry" if case == "retry" else "ignored", delay) as (home, shell, env):
            log = home / "log"
            receipt = home / ".local/state/cirrove-omarchy-companion/state.json"
            expected = [first, "cirrove"]

            def hidden():
                return json.loads(shell.read_text())["bar"]["layout"]["right"][0]["hidden"]

            def user_set(items):
                if case == "quiet":
                    cmd = ["omarchy-shell", "-q", "shell", "setBarWidget", "omarchy.tray", "hidden",
                           json.dumps(items), "{}"]
                else:
                    cmd = ["omarchy", "bar", "set", "omarchy.tray", "hidden", json.dumps(items), "--json"]
                subprocess.run(cmd, env=env, capture_output=True, check=True, timeout=5)

            if case == "retry":
                self.assertTrue(self.tray_command(env, "hide-tray")["trayOwned"])
                user_set(["other"])
                self.await_event(lambda: hidden() == ["other"], log)
                self.assertEqual(json.loads(receipt.read_text()), {"added_tray_hidden": True})

            with subprocess.Popen([sys.executable, PLUGIN_DIR / "companion.py", "hide-tray"],
                                  env=env, stdout=subprocess.PIPE) as proc:
                self.await_event(lambda: "ignored tray write" in log.read_text(), log, interval=0.001)
                if case == "retry":
                    proc.communicate(timeout=6)
                if lag:
                    time.sleep(lag)
                if case == "suspended":
                    self.assertIsNone(proc.poll())
                    os.kill(proc.pid, signal.SIGSTOP)
                try:
                    if case == "suspended":
                        _, status = os.waitpid(proc.pid, os.WUNTRACED)
                        self.assertTrue(os.WIFSTOPPED(status))
                    user_set(expected)
                finally:
                    if case == "suspended":
                        os.kill(proc.pid, signal.SIGCONT)
                proc.communicate(timeout=6)
            interim = json.loads(receipt.read_text())
            self.await_event(lambda: hidden() == expected, log)
            probe = self.tray_command(env, "probe")
            self.assertIs(probe["trayHidden"], True)
            self.assertIs(probe["trayOwned"], False)
            self.assertEqual(interim, {"added_tray_hidden": False})
            self.assertEqual(json.loads(receipt.read_text()), {"added_tray_hidden": False})
            self.assertEqual(proc.returncode, 1)
            self.tray_command(env, "restore-tray")
            self.assertEqual(hidden(), expected)

    def test_offscreen_superseded_pending_restore(self):
        for delay, retry, expected in restore_cases():
            with self.subTest(delay=delay, retry=retry, expected=expected):
                case = "retry" if retry else "delayed"
                with self.delayed_shell(case, delay, owned=True) as (home, shell, env):
                    self.check_superseded_restore(shell, env, retry, expected)
                    self.assertEqual("ignored tray write" in (home / "log").read_text(), retry)

    def test_offscreen_aborted_pending_restore(self):
        for delay in (2100, 2500):
            with self.subTest(delay=delay), self.delayed_shell("abort", delay, owned=True) as (home, shell, env):
                receipt = home / ".local/state/cirrove-omarchy-companion/state.json"
                before = shell.stat()
                self.tray_command(env, "restore-tray", 1)
                pending = json.loads(receipt.read_text())["pending_tray"]
                self.await_event(lambda: "Atomic commit failed" in (home / "log").read_text(), home / "log")
                self.assertEqual(shell.stat().st_ino, before.st_ino)
                # Discard the shell's unsaved in-memory change before trying again.
                subprocess.run(["omarchy-shell", "shell", "reloadConfig"], env=env, check=True, timeout=5)
                self.assertTrue(self.tray_command(env, "probe")["trayOwned"])
                self.assertEqual(json.loads(receipt.read_text()), {"added_tray_hidden": True})
                self.assertEqual(
                    pending.get("before_inode"),
                    [before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns],
                )
                self.tray_command(env, "restore-tray", 1)
                self.await_event(lambda: (home / "saved").exists(), home / "log")
                probe = self.tray_command(env, "probe")
                self.assertFalse(probe["trayHidden"])
                self.assertFalse(probe["trayOwned"])
                self.assertEqual(json.loads(receipt.read_text()), {"added_tray_hidden": False})

    def test_offscreen_tray_save_provenance(self):
        for delay, direct in ((0, False), (1450, False), (2100, False), (2500, False), (2500, True)):
            with self.subTest(delay=delay, direct=direct), self.delayed_shell("delayed", delay) as (home, shell, env):
                receipt = home / ".local/state/cirrove-omarchy-companion/state.json"

                def hidden():
                    return json.loads(shell.read_text())["bar"]["layout"]["right"][0]["hidden"]

                for action, expected in (("hide-tray", ["other", "cirrove"]), ("restore-tray", ["other"])):
                    hide = action == "hide-tray"
                    pending = delay > 1800
                    self.tray_command(env, action, int(pending))
                    interim = json.loads(receipt.read_text())
                    if pending and not direct:
                        self.assertEqual(self.tray_command(env, "probe")["trayOwned"], not hide)
                    self.await_event(lambda: hidden() == expected, home / "log")
                    if pending:
                        info = shell.stat()
                        self.assertEqual(interim["pending_tray"]["inodes"], [[info.st_dev, info.st_ino]])
                    if direct and hide:
                        continue  # restore-tray must reconcile the completed hide without a probe.
                    probe = self.tray_command(env, "probe")
                    self.assertEqual(probe["trayHidden"], hide)
                    self.assertEqual(probe["trayOwned"], hide)
                    self.assertEqual(json.loads(receipt.read_text()), {"added_tray_hidden": hide})

    def test_offscreen_edit_during_retirement(self):
        for action in ("enable", "sync-if-enabled"):
            for state in ("populated", "absent", "empty"):
                with self.subTest(action=action, state=state), self.delayed_shell(state, 6000) as (home, shell, env):
                    log = home / "log"
                    manifest = shell.parent / "plugins" / PLUGIN_DIR.name / "manifest.json"
                    receipt = home / ".local/state/cirrove-omarchy-panel/installation.json"
                    with subprocess.Popen([INSTALLER, action], env=env, stdout=subprocess.PIPE,
                                          stderr=subprocess.PIPE) as first:
                        self.await_event(lambda: (home / "saving").exists() or first.poll() is not None, log)
                        if first.poll() is not None:
                            self.fail(first.communicate()[1].decode() + log.read_text())
                        time.sleep(0.4)
                        doc = json.loads(shell.read_text())
                        layout = doc["bar"]["layout"]
                        entry = layout["centerEnd"].pop(2)
                        self.assertEqual(entry["id"], PLUGIN_DIR.name)
                        entry["updateCheckHours"] = 18
                        layout["right"].append(entry)
                        edit = home / "edit"
                        edit.write_text(json.dumps(doc))
                        edit.replace(shell)
                        _, error = first.communicate(timeout=9)
                    self.assertEqual(first.returncode, 1, error)
                    self.assertTrue(manifest.is_file(), error)
                    self.assertTrue(json.loads(receipt.read_text())["pending_legacy_disable"])
                    self.assertIn(b"retirement is still pending", error)
                    self.await_event(lambda: (home / "saved").exists(), log)
                    result = subprocess.run([INSTALLER, "sync-if-enabled"], env=env, capture_output=True, timeout=10)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIs(json.loads(receipt.read_text())["pending_legacy_disable"], False)
                    entry = json.loads(manifest.read_text())["entryPoints"]["barWidget"]
                    self.assertTrue((manifest.parent / entry).is_file())
                    probe = subprocess.check_output(["omarchy-shell", PLUGIN_DIR.name, "probe"], env=env, timeout=5)
                    self.assertIn("health", json.loads(probe))

    def test_async_migration_and_lost_reply(self):
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(["bash", OMARCHY_DIR / "stage-panel.sh", tmp, PLUGIN_DIR.name],
                           cwd=ROOT, check=True)
            packaged = Path(tmp) / "usr/lib/cirrove/cirrove-omarchy-panel"
            for installer, action in ((INSTALLER, "sync-if-enabled"), (packaged, "enable")):
                for state in ("populated", "absent", "empty"):
                    for fault in ("", "lost reply"):
                        with self.subTest(action=action, state=state, fault=fault):
                            self.check_legacy_migration(installer, action, state, fault, delay=0.125)

    def test_failed_placement_retains_cleanup_until_late_save(self):
        for delay_removal in (True, False):
            with self.subTest(delay_removal=delay_removal), tempfile.TemporaryDirectory() as tmp:
                self.check_failed_placement(tmp, delay_removal)

    def check_failed_placement(self, tmp, delay_removal):
        home = Path(tmp)
        shell = home / ".config/omarchy/shell.json"
        shell.parent.mkdir(parents=True)
        shell.write_text(json.dumps(dict(version=1, bar=dict(layout=dict(right=["clock"])))))
        receipt = home / ".local/state/cirrove-omarchy-panel/installation.json"
        manifest = shell.parent / "plugins" / PLUGIN_DIR.name / "manifest.json"
        cli = home / "omarchy"
        cli.write_text("""#!/usr/bin/python3
""" + ASYNC_WRITE + """
import json, os, sys
from pathlib import Path
path = Path.home() / ".config/omarchy/shell.json"
doc = json.loads(path.read_text())
rows = doc["bar"]["layout"]["right"]
if sys.argv[2] == "putBarWidget":
    rows.append(sys.argv[3])
    if os.getenv("DELAY_REMOVAL"):
        path.write_text(json.dumps(doc))
    else:
        queue_write(path, doc)
    sys.exit(1)  # Lost reply, with the placement already requested.
if sys.argv[2] == "disable" and sys.argv[3] in rows:
    rows.remove(sys.argv[3])
    if os.getenv("DELAY_REMOVAL"):
        queue_write(path, doc)
    else:
        path.write_text(json.dumps(doc))
print("ok")
""")
        cli.chmod(0o700)
        (home / "omarchy-shell").symlink_to(cli)
        env = dict(HOME=tmp, PATH=tmp, SAVE_DELAY="0.5")
        if delay_removal:
            env.update(DELAY_REMOVAL="1", SAVE_DELAY="3.6")
        result = subprocess.run([sys.executable, INSTALLER, "enable"], env=env,
                                capture_output=True, timeout=10)
        await_save(shell)
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(manifest.is_file())
        self.assertTrue(json.loads(receipt.read_text())["pending_cleanup"])
        subprocess.run([sys.executable, INSTALLER, "sync-if-enabled"], env=env,
                       check=True, capture_output=True, timeout=10)
        self.assertEqual(json.loads(shell.read_text())["bar"]["layout"]["right"], ["clock"])
        self.assertFalse(json.loads(receipt.read_text()).get("pending_cleanup"))

    def test_pending_retirement_preserves_independent_edits(self):
        for action in ("enable", "sync-if-enabled"):
            for legacy, manifest in ((True, True), (False, True), (False, False)):
                with self.subTest(action=action, legacy=legacy, manifest=manifest), tempfile.TemporaryDirectory() as tmp:
                    home = Path(tmp)
                    shell = home / ".config/omarchy/shell.json"
                    dest = shell.parent / "plugins" / PLUGIN_DIR.name
                    dest.mkdir(parents=True)
                    if manifest:
                        (dest / "manifest.json").write_text('{"entryPoints":{"barWidget":"versions/old/Widget.qml"}}')
                    prefs = dict(checkUpdates=False, updateCheckHours=17)
                    edited = dict(id=PLUGIN_DIR.name, checkUpdates=False, updateCheckHours=18)
                    layout = dict(centerEnd=[dict(id="cirrove.tray", **prefs)] if legacy else [], right=[edited])
                    shell.write_text(json.dumps(dict(version=1, bar=dict(layout=layout))))
                    receipt = home / ".local/state/cirrove-omarchy-panel/installation.json"
                    receipt.parent.mkdir(parents=True)
                    receipt.write_text(json.dumps(dict(pending_legacy_disable=True, expected_section="centerEnd",
                                                       expected_prefs=prefs)))
                    cli = home / "omarchy"
                    cli.write_text("""#!/usr/bin/python3
import json, sys
from pathlib import Path
home = Path.home()
shell = home / ".config/omarchy/shell.json"
doc = json.loads(shell.read_text())
layout = doc["bar"]["layout"]
with (home / "calls").open("a") as log:
    print(sys.argv[2], file=log)
if sys.argv[2] == "disable":
    assert sys.argv[3] == "cirrove.tray" and "probe" in (home / "calls").read_text()
    layout["centerEnd"].clear()
    shell.write_text(json.dumps(doc))
elif sys.argv[2] == "list":
    print("[]")
elif sys.argv[2] == "probe":
    print('{"health":"ready"}')
else:
    assert sys.argv[2] in ("validate", "rescanPlugins", "reloadPlugins", "reloadConfig", "refresh", "clearUpdate")
""")
                    cli.chmod(0o700)
                    (home / "omarchy-shell").symlink_to(cli)
                    env = dict(HOME=tmp, PATH=tmp)
                    result = subprocess.run([INSTALLER, action], env=env, capture_output=True, timeout=10)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(json.loads(shell.read_text())["bar"]["layout"], dict(centerEnd=[], right=[edited]))
                    self.assertIs(json.loads(receipt.read_text())["pending_legacy_disable"], False)
                    entry = json.loads((dest / "manifest.json").read_text())["entryPoints"]["barWidget"]
                    self.assertTrue((dest / entry).is_file())
                    if legacy or not manifest or action == "enable":
                        self.assertIn("probe", (home / "calls").read_text())
                    if not legacy and action == "sync-if-enabled":
                        layout["right"].clear()
                        shell.write_text(json.dumps(dict(version=1, bar=dict(layout=layout))))
                        receipt.write_text('{"pending_legacy_disable":true}')
                        subprocess.run([INSTALLER, action], env=env, capture_output=True, check=True, timeout=10)
                        self.assertIs(json.loads(receipt.read_text())["pending_legacy_disable"], False)
                        self.assertEqual(json.loads(shell.read_text())["bar"]["layout"], layout)

    def test_slow_legacy_retirement(self):
        for delay, fault in ((0.95, "lost reply"), (4.2, ""), (6.0, ""), (None, "dropped")):
            with self.subTest(delay=delay, fault=fault):
                self.check_legacy_migration(INSTALLER, "enable", "populated", fault, delay=delay)

    def test_conflicting_active_preferences_rejected_before_ipc(self):
        for action in ("enable", "sync-if-enabled"):
            for fault in ("conflict", "conflicting hours"):
                with self.subTest(action=action, fault=fault):
                    self.check_legacy_migration(INSTALLER, action, "populated", fault, existing=True)

    def test_sync_repairs_only_managed_placed_plugin(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            shell = home / ".config/omarchy/shell.json"
            shell.parent.mkdir(parents=True)
            receipt = home / ".local/state/cirrove-omarchy-panel/installation.json"
            receipt.parent.mkdir(parents=True)
            destination = shell.parent / "plugins" / PLUGIN_DIR.name
            cli = home / "omarchy"
            cli.write_text("""#!/bin/sh
case "$2" in
    probe) echo '{"health":"ready"}' ;;
    validate|rescanPlugins|reloadPlugins) echo ok ;;
    *) exit 1 ;;
esac
""")
            cli.chmod(0o700)
            (home / "omarchy-shell").symlink_to(cli)
            for placed, managed in ((True, False), (False, True), (True, True)):
                rows = [dict(id=PLUGIN_DIR.name, checkUpdates=False)] if placed else []
                original = json.dumps(dict(version=1, bar=dict(layout=dict(right=rows))))
                shell.write_text(original)
                if managed:
                    receipt.write_text('{"hid_cirrove":true}')
                subprocess.run([sys.executable, INSTALLER, "sync-if-enabled"], env=dict(HOME=tmp, PATH=tmp),
                               check=True, capture_output=True, timeout=6)
                self.assertEqual(shell.read_text(), original)
                self.assertEqual(destination.exists(), placed and managed)
            manifest = json.loads((destination / "manifest.json").read_text())
            self.assertTrue((destination / manifest["entryPoints"]["barWidget"]).is_file())
            self.assertTrue(json.loads(receipt.read_text())["hid_cirrove"])
            # A stale receipt must not grant ownership of a Marketplace checkout.
            independent = (PLUGIN_DIR / "manifest.json").read_bytes()
            (destination / "manifest.json").write_bytes(independent)
            subprocess.run([sys.executable, INSTALLER, "sync-if-enabled"], env=dict(HOME=tmp, PATH=tmp),
                           check=True, capture_output=True, timeout=6)
            self.assertEqual((destination / "manifest.json").read_bytes(), independent)

    def test_legacy_migration_uses_effective_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(["bash", OMARCHY_DIR / "stage-panel.sh", tmp, PLUGIN_DIR.name],
                           cwd=ROOT, check=True)
            for installer in (INSTALLER, Path(tmp) / "usr/lib/cirrove/cirrove-omarchy-panel"):
                for action in ("enable", "sync-if-enabled"):
                    for state in ("populated", "absent", "empty"):
                        with self.subTest(installer=installer, action=action, state=state):
                            self.check_legacy_migration(installer, action, state)

    def test_legacy_migration_rejects_ambiguity_and_rolls_back_publication(self):
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(["bash", OMARCHY_DIR / "stage-panel.sh", tmp, PLUGIN_DIR.name],
                           cwd=ROOT, check=True)
            packaged = Path(tmp) / "usr/lib/cirrove/cirrove-omarchy-panel"
            cases = [("absent", "probe"), ("empty", "before disable"), ("populated", "after disable"),
                     ("populated", "duplicate during validation")]
            for state in ("populated", "absent"):
                cases.extend([(state, "duplicate legacy"), (state, "duplicate plugin")])
            for installer, action in ((INSTALLER, "sync-if-enabled"), (packaged, "enable")):
                for state, fault in cases:
                    for existing in (False, True):
                        with self.subTest(action=action, state=state, fault=fault, existing=existing):
                            self.check_legacy_migration(installer, action, state, fault, existing)

    def test_refuses_symlinked_destination(self):
        for action in ("enable", "sync-if-enabled"):
            with self.subTest(action=action), tempfile.TemporaryDirectory() as tmp:
                home = Path(tmp)
                destination = home / ".config/omarchy/plugins" / PLUGIN_DIR.name
                destination.parent.mkdir(parents=True)
                target = home / "elsewhere"
                target.mkdir()
                destination.symlink_to(target)
                shell = home / ".config/omarchy/shell.json"
                shell.write_text(json.dumps({"version": 1, "bar": {"layout": {"left": ["cirrove.tray"]}}}))
                result = subprocess.run([sys.executable, INSTALLER, action], env=dict(HOME=tmp, PATH=tmp),
                                        capture_output=True, timeout=10)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"symlink", result.stderr)
                self.assertTrue(destination.is_symlink())
                self.assertEqual(list(target.iterdir()), [])

    def test_migration_preserves_settings_and_placement_even_after_failed_probe(self):
        for interrupt in (False, True):
            with self.subTest(interrupt=interrupt), tempfile.TemporaryDirectory() as tmp:
                home = Path(tmp)
                legacy = home / ".config/omarchy/plugins/cirrove.tray"
                legacy.mkdir(parents=True)
                (legacy / "manifest.json").write_text("{}")
                config = home / ".config/omarchy/shell.json"
                settings = dict(checkUpdates=False, updateCheckHours=21)
                before = ["clock", dict(id="cirrove.tray", **settings), "volume"]
                config.write_text(json.dumps({"version": 1, "bar": {"layout": {"left": before, "right": []}}}))
                cli = home / "omarchy-cli"
                cli.write_text("""#!/usr/bin/python3
import json, os, sys
from pathlib import Path
base = Path(os.environ["HOME"])
config = base / ".config/omarchy/shell.json"
doc = json.loads(config.read_text())
rows = doc["bar"]["layout"]["left"]
args = sys.argv[1:]
def named(name):
    return next((r for r in rows if isinstance(r, dict) and r["id"] == name), None)
if args[:2] == ["plugin", "list"]:
    print(json.dumps([{"id":"cirrove.tray", "enabled": bool(named("cirrove.tray"))}]))
elif args[:2] == ["plugin", "disable"]:
    if args[2] == "cirrove.tray":
        assert (base / "ack").exists()
    if named(args[2]):
        rows.remove(named(args[2]))
elif args[:2] == ["bar", "get"]:
    print('["cirrove"]')
elif args[:2] == ["shell", "putBarWidget"]:
    rows.append({"id": args[2]})
    print("ok")
elif args[-1] == "probe":
    assert named("cirrove.tray") or (base / "ack").exists()
    if os.getenv("FAIL_PROBE"):
        print("{}")
    else:
        (base / "ack").write_text(json.dumps(named(args[0])))
        print('{"health":"ready"}')
else:
    print("ok")
config.write_text(json.dumps(doc))
""")
                cli.chmod(0o700)
                tools = home / "bin"
                tools.mkdir()
                for name in ("omarchy", "omarchy-shell"):
                    (tools / name).symlink_to(cli)
                env = dict(HOME=tmp, XDG_CONFIG_HOME=tmp, PATH=str(tools))
                def install(action, **extra):
                    return subprocess.run([sys.executable, INSTALLER, action, "--payload", PLUGIN_DIR],
                                          env={**env, **extra}, capture_output=True, timeout=10)
                def layout():
                    return json.loads(config.read_text())["bar"]["layout"]
                if interrupt:
                    self.assertNotEqual(install("enable", FAIL_PROBE="1").returncode, 0)
                    self.assertEqual(layout()["left"], before)
                    self.assertFalse((legacy.parent / PLUGIN_DIR.name).exists())
                result = install("sync-if-enabled")
                self.assertEqual(result.returncode, 0, result.stderr)
                replacement = dict(id=PLUGIN_DIR.name, **settings)
                self.assertEqual(layout(), {"left": ["clock", replacement, "volume"], "right": []})
                self.assertEqual(json.loads((home / "ack").read_text()), replacement)
                self.assertEqual(install("enable").returncode, 0)
                self.assertEqual(layout()["left"], ["clock", replacement, "volume"])

    def test_active_jobs_classification_in_model_js(self) -> None:
        if shutil.which("node") is None:
            self.skipTest("node is not installed")
        subprocess.run(
            [sys.executable, str(OMARCHY_DIR / "test_active_jobs.py")],
            check=True,
            timeout=10,
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
