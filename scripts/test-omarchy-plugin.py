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
PLUGIN_DIR = OMARCHY_DIR / "cirrove.tray"
INSTALLER = OMARCHY_DIR / "cirrove-omarchy-panel"


class OmarchyPluginStaticChecks(unittest.TestCase):
    def test_manifest_and_required_files_exist(self) -> None:
        manifest = json.loads((PLUGIN_DIR / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["schemaVersion"], 1)
        self.assertEqual(manifest["id"], "cirrove.tray")
        self.assertEqual(manifest["kinds"], ["bar-widget"])
        entry = manifest["entryPoints"]["barWidget"]
        self.assertTrue((PLUGIN_DIR / entry).is_file())
        defaults = manifest["barWidget"]["defaults"]
        self.assertEqual(defaults["checkUpdates"], True)
        self.assertEqual(defaults["updateCheckHours"], 6)
        schema_keys = {item["key"] for item in manifest["barWidget"]["schema"]}
        self.assertEqual(schema_keys, {"checkUpdates", "updateCheckHours"})
        for rel in (
            "CirroveIcon.qml",
            "Model.js",
            "cirrove-symbolic.svg",
            "i18n/en.json",
            "i18n/de.json",
        ):
            self.assertTrue((PLUGIN_DIR / rel).is_file(), f"missing {rel}")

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
        de = json.loads((PLUGIN_DIR / "i18n/de.json").read_text(encoding="utf-8"))
        self.assertEqual(set(en.keys()), set(de.keys()))
        placeholder_re = re.compile(r"%[0-9]+")
        for key, en_val in en.items():
            de_val = de[key]
            self.assertIs(type(en_val), type(de_val), f"type mismatch on {key}")
            if isinstance(en_val, dict):
                self.assertEqual(set(en_val.keys()), {"one", "other"}, f"plural forms on {key}")
                self.assertEqual(set(de_val.keys()), {"one", "other"}, f"plural forms on {key}")
                for form in ("one", "other"):
                    self.assertEqual(
                        set(placeholder_re.findall(en_val[form])),
                        set(placeholder_re.findall(de_val[form])),
                        f"placeholder mismatch on {key}.{form}",
                    )
            else:
                self.assertEqual(
                    set(placeholder_re.findall(en_val)),
                    set(placeholder_re.findall(de_val)),
                    f"placeholder mismatch on {key}",
                )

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
if args == ["cirrove.tray", "probe"]:
    print(json.dumps({{"running": True, "health": "ready", "accounts": 1}}))
    sys.exit(0)
if args in (["cirrove.tray", "refresh"], ["cirrove.tray", "clearUpdate"]):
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
            self.assertFalse((cfg_dir / "omarchy/plugins/cirrove.tray").exists())

            subprocess.run(
                [sys.executable, str(INSTALLER), "enable", "--payload", str(PLUGIN_DIR)],
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            st = json.loads(fake_state.read_text(encoding="utf-8"))
            self.assertEqual(st["hidden"], ["io.github.Dandiccf.Lumi", "cirrove"])
            self.assertEqual(st["placed"], [["cirrove.tray", {"after": "lumi.tray"}]])
            installed_manifest = json.loads(
                (cfg_dir / "omarchy/plugins/cirrove.tray/manifest.json").read_text(encoding="utf-8")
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
                (cfg_dir / "omarchy/plugins/cirrove.tray/manifest.json").read_text(encoding="utf-8")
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
            self.assertEqual(st_after["disabled"], ["cirrove.tray"])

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
