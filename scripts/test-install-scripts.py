#!/usr/bin/env python3
"""install-developer.sh and switch-to-package.sh must be exact inverses.

Both installs put files in the same places, and a file in the home shadows the
packaged file of the same name: two Files extensions mean every badge and menu
item twice, and a home icon hides the packaged one, so the panel keeps drawing
a version that is no longer installed. The machine this was written on ended up
in exactly that state -- the report was "no it is doubled!", and then eight
stale icons had to be found by hand.

install-developer.sh refuses to run while the packages are installed, which
closes one direction. This closes the other: everything the developer install
writes into the home must be named by the script that moves back to packages,
so a new file added to one is a failure here rather than a duplicate on
someone's desktop.
"""

import gettext
import os
import pathlib
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

ROOT = pathlib.Path(__file__).resolve().parent.parent
INSTALL = ROOT / "scripts/install-developer.sh"
SWITCH = ROOT / "scripts/switch-to-package.sh"

# Programs and service configuration are checked statically. Exercise the
# desktop data and file-manager integrations directly in private homes below.
HOME_LOCATIONS = {
    "bin": "$HOME/.local/bin -- the binaries",
    "systemd/user": "~/.config/systemd/user/cirroved.service -- the unit",
    "autostart": "~/.config/autostart/...Tray.desktop -- the tray autostart entry",
    "qt6/plugins": "~/.local/lib/qt6/plugins -- the Dolphin plugins",
    "environment.d": "~/.config/environment.d -- the user-local Qt plugin path",
}

# What to look for in each script to decide it handles a location. Kept as
# substrings of the resolved text rather than exact lines, so reformatting the
# scripts does not fail this.
MARKERS = {
    "bin": [".local/bin"],
    "systemd/user": [".config/systemd/user"],
    "autostart": [".config/autostart"],
    "qt6/plugins": [".local/lib/qt6/plugins"],
    "environment.d": [".config/environment.d"],
}


def text(path: pathlib.Path) -> str:
    """The script with its variables expanded enough to match on."""
    body = path.read_text()
    # Resolve the handful of path variables the scripts define at the top, so a
    # marker matches whether the script spells the path out or names a variable.
    for name, value in re.findall(r'^(\w+)="([^"]+)"$', body, re.MULTILINE):
        body = body.replace(f"${{{name}}}", value).replace(f"${name}", value)
    # A second pass, because the definitions reference each other.
    for name, value in re.findall(r'^(\w+)="([^"]+)"$', body, re.MULTILINE):
        body = body.replace(f"${{{name}}}", value).replace(f"${name}", value)
    return body


def run_data_block(body, home, data_home):
    env = dict(HOME=str(home), repo=str(ROOT), PATH="/usr/bin:/bin")
    if data_home is not None:
        env["XDG_DATA_HOME"] = str(data_home)
    subprocess.run(["bash", "-eu", "-c", body], env=env, check=True)


def install_data(home, data_home=None):
    # Run only the path definitions and user data copies, never the build or services.
    script = INSTALL.read_text()
    paths = script[script.index("id=io.github."):script.index("if pacman ")]
    copies = script[script.index('install -Dm644 "$repo/packaging/desktop/'):script.index("# Qt ")]
    run_data_block(paths + copies, home, data_home)


def switch_data(home, data_home=None):
    script = SWITCH.read_text()
    cleanup = script[script.index("reload_files=false"):script.index("if $reload_files; then")]
    run_data_block(cleanup, home, data_home)


def remaining_files(home):
    # GTK maintains its own cache, checked separately in IconCache.
    return {p for p in home.rglob("*") if p.is_file() and p.name != "icon-theme.cache"}


class Inverses(unittest.TestCase):
    def setUp(self):
        # The install delegates the autostart entry to a helper, so the helper
        # is part of what the install writes.
        self.install = text(INSTALL) + text(ROOT / "scripts/install-tray-autostart.py")
        self.switch = text(SWITCH)

    def test_the_developer_install_writes_to_every_place_we_think_it_does(self):
        # Guards the test itself: if the install stops using a location, this
        # fails rather than quietly checking nothing.
        for key, description in HOME_LOCATIONS.items():
            self.assertTrue(
                any(m in self.install for m in MARKERS[key]),
                f"install-developer.sh no longer writes {description}; "
                f"remove it from this test or fix the script",
            )

    def test_switching_to_packages_removes_everything_the_developer_install_wrote(self):
        missing = [
            description
            for key, description in HOME_LOCATIONS.items()
            if not any(m in self.switch for m in MARKERS[key])
        ]
        self.assertEqual(
            missing,
            [],
            "switch-to-package.sh leaves these behind, where they shadow the "
            "packaged files: " + "; ".join(missing),
        )

    def test_folio_overlay_switch_preserves_edits_in_both_data_homes(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = pathlib.Path(tmp)
            data = home / "data"
            for share in (data, home / ".local/share"):
                subprocess.run([sys.executable, ROOT / "scripts/install-folio.py", "--data-home", share,
                                "--socket", home / "offline.sock"], check=True, capture_output=True)
            custom = data / "folio/plugins/cirrove/cirrove.svg"
            custom.write_text("custom")
            switch_data(home, data)
            self.assertEqual(custom.read_text(), "custom")
            self.assertFalse((home / ".local/share/folio/plugins/cirrove").exists())
            self.assertIn("scripts/install-folio.py", INSTALL.read_text())

    def test_folio_package_lifecycle(self):
        script = (ROOT / "scripts/check-packaged-file-managers.sh").read_text()
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            folio = root / "usr/share/folio/plugins/cirrove"
            folio.mkdir(parents=True)
            # Check only the package assertions, with a synthetic root owner.
            body = script.split('expect_mode "$installer"')[0].replace("/usr/", tmp + "/usr/")
            body = body.replace("0:0:", f"{os.getuid()}:{os.getgid()}:")
            for loader in ("nautilus", "nemo", "thunarx"):
                ext = root / f"usr/share/{loader}-python/extensions/cirrove.py"
                ext.parent.mkdir(parents=True)
                ext.touch()
                ext.chmod(0o644)
            def check(stage, arch=True):
                setup = "pacman() { :; }" if arch else 'command() { return 1; }'
                return subprocess.run(["bash", "-c", setup + "\n" + body, "_", stage],
                                      capture_output=True).returncode
            self.assertNotEqual(check("desktop"), 0)
            for name in ("manifest.json", "cirrove_provider.py", "cirrove.svg", "cirrove-folio.py",
                         *("i18n/" + p.name for p in (ROOT / "packaging/folio/i18n").glob("*.json"))):
                file = folio / name
                file.parent.mkdir(exist_ok=True)
                file.touch()
                file.chmod(0o755 if name.endswith("-folio.py") else 0o644)
            self.assertEqual(check("desktop"), 0)
            self.assertNotEqual(check("desktop", False), 0)
            (folio / "i18n/de.json").chmod(0o755)
            self.assertNotEqual(check("desktop"), 0)
            for ext in root.glob("usr/share/*-python/extensions/cirrove.py"):
                ext.unlink()
            for stage in ("removed", "core"):
                self.assertNotEqual(check(stage), 0)

    def test_file_manager_install_and_switch_in_a_private_home(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = pathlib.Path(tmp)
            install_data(home)
            unrelated = set()
            for manager, loader in [("nautilus", "nautilus"), ("nemo", "nemo"), ("thunar", "thunarx")]:
                folder = home / f".local/share/{loader}-python/extensions"
                source = ROOT / f"packaging/{manager}/cirrove.py"
                self.assertEqual((folder / "cirrove.py").read_bytes(), source.read_bytes())
                cache = folder / "__pycache__"
                cache.mkdir()
                (cache / "cirrove.cpython-312.pyc").touch()
                (cache / "cirrove.cpython-314.opt-1.pyc").touch()
                other = cache / "cirrove_other.cpython-312.pyc"
                other.touch()
                unrelated.add(other)
            lib = home / ".local/lib/cirrove"
            for name in ("cirrove-yazi-plugin", "cirrove.yazi/main.lua", "cirrove.yazi/helper.py"):
                self.assertEqual((lib / name).read_bytes(), (ROOT / "packaging/yazi" / name).read_bytes())
            self.assertFalse((home / ".config").exists())
            # Cleanup must still catch orphaned bytecode after a manual removal.
            (home / ".local/share/thunarx-python/extensions/cirrove.py").unlink()
            personal = home / ".config/yazi/plugins/cirrove.yazi/main.lua"
            personal.parent.mkdir(parents=True)
            personal.write_text("-- personal")
            unrelated.add(personal)
            for _ in range(2):
                switch_data(home)
                self.assertEqual(remaining_files(home), unrelated)
                self.assertEqual(personal.read_text(), "-- personal")

    def test_custom_data_home_install_and_switch(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = pathlib.Path(tmp)
            data = home / "custom data"
            install_data(home, data)
            self.assertFalse((home / ".local/share").exists())
            app_id = "io.github.Dandiccf.Cirrove"
            for name in (
                f"applications/{app_id}.desktop",
                f"metainfo/{app_id}.metainfo.xml",
                f"icons/hicolor/scalable/apps/{app_id}.svg",
                f"icons/hicolor/symbolic/apps/{app_id}-symbolic.svg",
                "nautilus-python/extensions/cirrove.py",
                "nemo-python/extensions/cirrove.py",
                "thunarx-python/extensions/cirrove.py",
            ):
                self.assertTrue((data / name).is_file(), name)
            if shutil.which("msgfmt", path="/usr/bin:/bin"):
                self.assertTrue((data / "locale/de/LC_MESSAGES/cirrove.mo").is_file())
            switch_data(home, data)
            self.assertEqual(remaining_files(home), set())

    @unittest.skipUnless(shutil.which("msgfmt", path="/usr/bin:/bin"), "needs gettext tools")
    def test_installed_extensions_find_custom_data_home_translations(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = pathlib.Path(tmp)
            data = home / "custom data"
            commands = home / "commands"
            release = home / "target/release"
            commands.mkdir()
            release.mkdir(parents=True)
            # Only expose the tools needed to install data. Stub preflight, service
            # and desktop commands, including env which would reset PATH for Nautilus.
            for name in ("dirname", "install", "basename", "msgfmt", "ls", "wc", "seq", "sed"):
                (commands / name).symlink_to(shutil.which(name, path="/usr/bin:/bin"))
            for name in ("python3", "systemctl", "pkill", "sleep", "setsid", "env", "git"):
                (commands / name).symlink_to("/usr/bin/true")
            for name in ("pacman", "pgrep"):
                (commands / name).symlink_to("/usr/bin/false")
            for name in ("cirroved", "cirrove", "cirrove-desktop", "cirrove-tray"):
                (release / name).symlink_to("/usr/bin/true")
            env = dict(HOME=str(home), XDG_DATA_HOME=str(data), PATH=str(commands),
                       CARGO_TARGET_DIR=str(release.parent), LANGUAGE="de",
                       LC_ALL="de_DE.UTF-8", LANG="de_DE.UTF-8")
            subprocess.run(["/bin/bash", INSTALL, "--no-build"], env=env, check=True,
                           stdout=subprocess.DEVNULL)
            self.assertTrue((data / "locale/de/LC_MESSAGES/cirrove.mo").is_file())
            self.assertFalse((home / ".local/share/locale").exists())

            # Load the installed modules without GTK or file-manager typelibs.
            bases = SimpleNamespace(**{name: type(name, (), {}) for name in (
                "GObject", "InfoProvider", "MenuProvider", "ColumnProvider",
                "PropertyPageProvider", "NameAndDescProvider")})
            repo = SimpleNamespace(GObject=bases, Nemo=bases, Thunarx=bases,
                                   Gio=None, GLib=None, Gtk=None)
            gi = SimpleNamespace(require_version=lambda *args: None, repository=repo)
            translation = gettext.translation

            def installed_translation(domain, localedir):
                # A packaged catalogue on the test host must never mask a miss.
                if pathlib.Path(localedir) != data / "locale":
                    raise FileNotFoundError
                return translation(domain, localedir=localedir)

            with patch.dict(os.environ, env, clear=True), \
                    patch.dict(sys.modules, {"gi": gi, "gi.repository": repo}), \
                    patch.object(gettext, "translation", installed_translation):
                for loader in ("nautilus", "nemo", "thunarx"):
                    with self.subTest(loader=loader):
                        path = data / f"{loader}-python/extensions/cirrove.py"
                        extension = runpy.run_path(str(path))
                        self.assertEqual(extension["_"]("Keep offline"), "Offline behalten")

    def test_switch_cleans_legacy_and_custom_data_together(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = pathlib.Path(tmp)
            data = home / "custom data"
            legacy = home / ".local/share"
            install_data(home)
            shutil.copytree(legacy, data)
            keep = set()
            for root in (legacy, data):
                cache = root / "nemo-python/extensions/__pycache__"
                cache.mkdir()
                (cache / "cirrove.cpython-312.pyc").touch()
                other = cache / "other.cpython-312.pyc"
                other.touch()
                keep.add(other)
            for _ in range(2):
                switch_data(home, data)
                self.assertEqual(remaining_files(home), keep)

    def test_the_developer_install_refuses_to_sit_beside_the_packages(self):
        self.assertIn("pacman -Qq cirrove", self.install)
        self.assertIn("exit 1", self.install)

    def test_neither_script_touches_the_state_directory(self):
        # Accounts, credentials, the index, the cache and bytes not yet sent.
        for name, body in (("install-developer.sh", self.install), ("switch-to-package.sh", self.switch)):
            for line in body.splitlines():
                stripped = line.strip()
                if stripped.startswith("#"):
                    continue
                if "state/cirrove" in stripped:
                    self.assertNotIn(
                        "rm ", stripped, f"{name} removes something under the state directory: {stripped!r}"
                    )


@unittest.skipUnless(shutil.which("gtk-update-icon-cache"), "GTK icon cache tool is not installed")
class IconCache(unittest.TestCase):
    def setUp(self):
        self.fixture = pathlib.Path(tempfile.mkdtemp(prefix="cirrove-icon-cache-"))
        self.icons = self.fixture / ".local/share/icons/hicolor"
        self.apps = self.icons / "scalable/apps"
        self.apps.mkdir(parents=True)
        self.cirrove = self.apps / "io.github.Dandiccf.Cirrove-kept.svg"
        self.other = self.apps / "unrelated-fixture.svg"
        svg = '<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16"/></svg>'
        self.cirrove.write_text(svg)
        self.other.write_text(svg)
        self.cache = self.icons / "icon-theme.cache"

    def tearDown(self):
        # Only these fixture files can be removed; never walk a mount or home.
        for path in (self.cirrove, self.other, self.cache):
            path.unlink(missing_ok=True)
        for path in (self.apps, self.apps.parent, self.icons, self.icons.parent,
                     self.icons.parent.parent, self.fixture / ".local", self.fixture):
            path.rmdir()

    def seed_cache(self):
        subprocess.run(["gtk-update-icon-cache", "-f", "-t", str(self.icons)],
                       check=True, capture_output=True)
        self.assertIn(self.cirrove.stem.encode(), self.cache.read_bytes())

    def test_developer_install_creates_cache_without_a_theme_index(self):
        command = next(line for line in INSTALL.read_text().splitlines()
                       if line.startswith("gtk-update-icon-cache "))
        env = dict(os.environ, CIRROVE_TEST_ICONS=str(self.icons))
        subprocess.run(["bash", "-eu", "-c", 'icons="$CIRROVE_TEST_ICONS"\n' + command],
                       env=env, check=True, capture_output=True)
        self.assertTrue(self.cache.exists(), "user hicolor has no index.theme; the installer must still build its cache")
        self.assertIn(self.cirrove.stem.encode(), self.cache.read_bytes())

    def test_switch_removes_cached_developer_icons_and_preserves_other_icons(self):
        self.seed_cache()
        switch_data(self.fixture)
        self.assertFalse(self.cirrove.exists())
        self.assertNotIn(self.cirrove.stem.encode(), self.cache.read_bytes())
        self.assertTrue(self.other.exists())
        self.assertIn(self.other.stem.encode(), self.cache.read_bytes())

    def test_switch_repairs_a_stale_cache_even_when_icon_files_are_already_gone(self):
        self.seed_cache()
        self.cirrove.unlink()
        switch_data(self.fixture)
        self.assertNotIn(self.cirrove.stem.encode(), self.cache.read_bytes())
        self.assertIn(self.other.stem.encode(), self.cache.read_bytes())


if __name__ == "__main__":
    unittest.main(argv=[sys.argv[0], "-v"])
