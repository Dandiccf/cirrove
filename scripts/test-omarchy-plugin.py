#!/usr/bin/python3
"""Verify Cirrove's native Omarchy shell plugin, design guidelines, UI safety rules, and installer."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
OMARCHY_DIR = ROOT / "packaging/omarchy"
PLUGIN_DIR = OMARCHY_DIR / "io.github.dandiccf.cirrove"
INSTALLER = OMARCHY_DIR / "cirrove-omarchy-panel"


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
        self.assertIs(defaults["autoSyncFolio"], True)
        self.assertIs(defaults["hideDuplicateTray"], True)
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

    def test_staged_marketplace_tree_is_self_contained_text(self):
        with tempfile.TemporaryDirectory(prefix="stage-panel-") as tmp:
            subprocess.run(["bash", OMARCHY_DIR / "stage-panel.sh", tmp, PLUGIN_DIR.name],
                           cwd=ROOT, check=True)
            dest = Path(tmp) / "usr/share/cirrove/omarchy" / PLUGIN_DIR.name
            for source in PLUGIN_DIR.rglob("*"):
                self.assertFalse(source.is_symlink())
                if source.is_file():
                    self.assertNotRegex(source.name, r"(?:^|[-_])(install|installer|setup|uninstall)(?:[-_.]|$)")
                    self.assertNotIn(chr(0), source.read_text())
                    self.assertEqual((dest / source.relative_to(PLUGIN_DIR)).read_bytes(), source.read_bytes())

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


class CompanionTests(unittest.TestCase):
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

    def test_tray_and_yazi_are_explicit_and_preserve_other_entries(self):
        hidden = self.root / "hidden"
        hidden.write_text('["other"]')
        cli = self.bin / "omarchy"
        cli.write_text(f"""#!/usr/bin/python3
import pathlib,sys
hidden = pathlib.Path({str(hidden)!r})
assert sys.argv[3:5] == ['omarchy.tray','hidden']
if sys.argv[2] == 'get': print(hidden.read_text())
else: hidden.write_text(sys.argv[5])
""")
        cli.chmod(0o700)
        helper = self.root / ".local/lib/cirrove/cirrove-yazi-plugin"
        helper.parent.mkdir(parents=True)
        helper.write_text('#!/bin/sh\necho "$1" > "$HOME/action"\n')
        helper.chmod(0o700)
        for _ in range(2):
            self.assertTrue(self.invoke("probe", "--hide-tray")["trayHidden"])
        self.assertEqual(json.loads(hidden.read_text()), ["other", "cirrove"])
        self.invoke("restore-tray")
        self.assertEqual(json.loads(hidden.read_text()), ["other"])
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


class OmarchyPanelInstallerTests(unittest.TestCase):
    def test_enable_and_disable_manage_plugin_and_preserve_other_hidden_tray_items(self) -> None:
        with tempfile.TemporaryDirectory(prefix="cirrove-omarchy-inst-") as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            cfg_dir = root / "config"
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
                "XDG_CONFIG_HOME": str(cfg_dir),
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
            self.assertEqual(st["hidden"], ["io.github.Dandiccf.Lumi", "cirrove"])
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

    def test_active_jobs_classification_in_model_js(self) -> None:
        if shutil.which("node") is None:
            self.skipTest("node is not installed")
        subprocess.run(
            [sys.executable, str(OMARCHY_DIR / "test_active_jobs.py")],
            check=True,
            timeout=10,
        )


if __name__ == "__main__":
    unittest.main(argv=[sys.argv[0], "-v"])
