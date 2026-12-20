#!/usr/bin/env python3
"""Release packages have their final version before CI attests their binaries.

Development builds keep a commit suffix even on a tagged snapshot. Exercise
the three package scripts' version derivation in a throwaway repository.
"""

import re
import pathlib
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parent.parent
SCRIPTS = {
    "arch": REPO / "scripts/build-arch-package.sh",
    "deb": REPO / "scripts/build-deb-package.sh",
    "rpm": REPO / "scripts/build-rpm-package.sh",
}


def derivation(script: pathlib.Path) -> str:
    """The `base`/`ver` block, lifted out of the script it belongs to.

    Running the whole script would build a package; what is under test is the
    six lines that decide the version, and they are taken from the file rather
    than copied here so this cannot pass against a script that has changed.
    """
    text = script.read_text()
    start = text.index("base=")
    # To the `fi` that closes the release branch, not to the first newline
    # after the dev version -- that one falls inside the `else` and leaves an
    # unterminated `if`, which is a bug in this extraction and not in the
    # script, and it looked exactly like a broken script.
    end = text.index("\nfi\n", start) + len("\nfi")
    return text[start:end]


class VersionDependsOnTheSourceVersion(unittest.TestCase):
    def run_derivation(self, family: str, development: bool, tag: str | None = None) -> str:
        with tempfile.TemporaryDirectory() as tmp:
            work = pathlib.Path(tmp)
            run = lambda *a: subprocess.run(
                a, cwd=work, check=True, capture_output=True, text=True
            )
            run("git", "init", "-q", "-b", "main")
            run("git", "config", "user.email", "t@example.invalid")
            run("git", "config", "user.name", "t")
            arch = "0.2.0dev" if development else "0.2.0"
            distro = "0.2.0~dev" if development else "0.2.0"
            for path, body in {
                "packaging/arch/PKGBUILD": f"pkgver={arch}\n",
                "packaging/debian/changelog": f"cirrove ({distro}-1) unstable; urgency=medium\n",
                "packaging/rpm/cirrove.spec": f"Version:        {distro}\n",
            }.items():
                target = work / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(body)
            run("git", "add", "-A")
            run("git", "commit", "-qm", "one")
            if tag:
                run("git", "tag", tag)
            script = work / "derive.sh"
            script.write_text(
                "set -euo pipefail\nrepo=%s\n%s\necho \"$ver\"\n"
                % (work, derivation(SCRIPTS[family]))
            )
            out = subprocess.run(
                ["bash", str(script)], cwd=work, capture_output=True, text=True
            )
            self.assertEqual(out.returncode, 0, out.stderr)
            return out.stdout.strip()

    def test_final_source_version_builds_release_packages_before_tagging(self):
        for family in SCRIPTS:
            with self.subTest(family=family):
                self.assertEqual(self.run_derivation(family, development=False), "0.2.0")

    def test_development_builds_keep_the_commit_suffix_even_when_tagged(self):
        for family, marker in (("arch", "dev"), ("deb", "~dev"), ("rpm", "~dev")):
            for tag in (None, "v0.2.0-canary.3"):
                with self.subTest(family=family, tag=tag):
                    version = self.run_derivation(family, development=True, tag=tag)
                    self.assertRegex(version, rf"^0\.2\.0{marker}\.r1\.g[0-9a-f]{{7,}}$")


class SourceArchiveVerification(unittest.TestCase):
    def test_the_arch_script_rewrites_the_checksum_as_well_as_the_version(self):
        """The script substitutes its own archive of HEAD for the release
        tarball, so verifying it against the tag tarball's digest is not a
        check but a guaranteed failure. It broke every dev build the moment
        step 7 filled the sum in."""
        text = SCRIPTS["arch"].read_text()
        self.assertIn('digest=$(sha256sum < "$archive")', text)
        self.assertIn("s/^sha256sums=.*/sha256sums=('$digest')/", text)

    def test_the_recipe_needs_a_checksum_to_offer_a_standalone_download(self):
        recipe = REPO / "packaging/arch/PKGBUILD"
        sums = re.search(r"^sha256sums=\((.*)\)$", recipe.read_text(), re.M)
        self.assertIsNotNone(sums, "the recipe has no sha256sums line")
        digest = sums.group(1).strip()
        source_count = subprocess.check_output(
            ["bash", "-c", 'source "$1"; printf "%s" "${#source[@]}"', "bash", str(recipe)],
            text=True,
        )
        if digest == "'SKIP'":
            self.assertEqual(source_count, "0")
            failure = subprocess.run(
                ["bash", "-c", 'source "$1"; prepare', "bash", str(recipe)],
                capture_output=True, text=True,
            )
            self.assertNotEqual(failure.returncode, 0)
            self.assertIn("requires the tagged tarball checksum", failure.stderr)
        else:
            self.assertRegex(digest, r"^'[0-9a-f]{64}'$")
            self.assertEqual(source_count, "1")


if __name__ == "__main__":
    unittest.main(verbosity=2)
