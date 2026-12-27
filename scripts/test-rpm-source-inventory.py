#!/usr/bin/env python3
"""Exercise the source inventory CLI on synthetic unpacked RPM sources."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


INVENTORY = Path(__file__).with_name("rpm-source-inventory.py").resolve()
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


class SourceInventoryTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory(prefix="cirrove-rpm-inventory-")
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        (self.root / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/*"]\nexclude = ["vendor/srp"]\n'
            '[workspace.package]\nversion = "0.5.1"\nlicense = "Apache-2.0"\n'
        )
        member = self.root / "crates/app"
        member.mkdir(parents=True)
        (member / "Cargo.toml").write_text(
            '[package]\nname = "app"\nversion.workspace = true\nlicense.workspace = true\n'
        )
        self.srp = self.root / "vendor/srp"
        self.srp.mkdir(parents=True)
        self.manifest(self.srp, "srp", "0.7.0-rc.3", 'license = "MIT OR Apache-2.0"')
        (self.srp / "LICENSE").write_text("Local license fixture")
        self.first = self.registry_package("1.0.0", "a")
        self.second = self.registry_package("2.0.0", "b")
        self.lockfile = self.root / "Cargo.lock"
        self.lockfile.write_text(
            'version = 4\n'
            '[[package]]\nname = "app"\nversion = "0.5.1"\n'
            '[[package]]\nname = "srp"\nversion = "0.7.0-rc.3"\n'
            + self.lock_entry("1.0.0", "a")
            + self.lock_entry("2.0.0", "b")
        )

    @staticmethod
    def manifest(directory, name, version, license_field):
        (directory / "Cargo.toml").write_text(
            f'[package]\nname = "{name}"\nversion = "{version}"\n{license_field}\n'
        )

    @staticmethod
    def lock_entry(version, digit):
        return (
            f'[[package]]\nname = "foo"\nversion = "{version}"\n'
            f'source = "{REGISTRY}"\nchecksum = "{digit * 64}"\n'
        )

    def registry_package(self, version, digit):
        directory = self.root / "vendor-crates" / f"foo-{version}"
        directory.mkdir(parents=True)
        self.manifest(directory, "foo", version, 'license = "MIT"')
        (directory / "LICENSE").write_text("Registry license fixture")
        (directory / ".cargo-checksum.json").write_text(
            json.dumps({"package": digit * 64, "files": {}})
        )
        return directory

    def invoke(self, *args):
        return subprocess.run(
            [sys.executable, INVENTORY, self.root, *args],
            cwd=self.root.parent,
            capture_output=True,
            text=True,
            timeout=10,
        )

    def inventory(self):
        result = self.invoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)["packages"]

    def assert_rejected(self):
        result = self.invoke()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")

    def test_multiple_versions_and_patched_dependency(self):
        packages = self.inventory()
        self.assertCountEqual(
            packages,
            [
                dict(name="foo", version=version, source=f"vendor-crates/foo-{version}",
                     license="MIT", license_file=None, notices=["LICENSE"], prebuilt_binaries=[])
                for version in ("1.0.0", "2.0.0")
            ] + [
                dict(name="srp", version="0.7.0-rc.3", source="vendor/srp",
                     license="MIT OR Apache-2.0", license_file=None, notices=["LICENSE"], prebuilt_binaries=[])
            ],
        )

    def test_resolution_must_match_archive(self):
        graph = self.root / "metadata.json"
        packages = [dict(id="app", name="app", version="0.5.1"),
                    dict(id="srp", name="srp", version="0.7.0-rc.3"),
                    dict(id="first", name="foo", version="1.0.0"),
                    dict(id="second", name="foo", version="2.0.0")]
        for rows, valid in ((packages, True), (packages[:-1], False),
                            (packages + [dict(id="extra", name="extra", version="1")], False)):
            graph.write_text(json.dumps(dict(workspace_members=["app"], packages=rows)))
            result = self.invoke("--metadata", graph)
            self.assertEqual(result.returncode == 0, valid, result.stderr)
            if not valid:
                self.assertEqual(result.stdout, "")

    def test_nested_notices_keep_relative_path_and_version(self):
        for subdir in ("upstream", "third_party/tool"):
            path = self.second / subdir
            path.mkdir(parents=True)
            (path / "LICENSE").write_text("Nested example")
        rows = {p["source"]: p["notices"] for p in self.inventory()}
        self.assertEqual(rows["vendor-crates/foo-1.0.0"], ["LICENSE"])
        self.assertEqual(rows["vendor-crates/foo-2.0.0"],
                         ["LICENSE", "third_party/tool/LICENSE", "upstream/LICENSE"])

    def build_tree_args(self):
        metadata = self.root / "metadata.json"
        packages = [dict(id="app", name="app", version="0.5.1"),
                    dict(id="srp", name="srp", version="0.7.0-rc.3"),
                    dict(id="first", name="foo", version="1.0.0"),
                    dict(id="second", name="foo", version="2.0.0")]
        metadata.write_text(json.dumps(dict(workspace_members=["app"], packages=packages)))
        tree = self.root / "tree"
        tree.write_text("app v0.5.1 (/private/build)\nfoo v2.0.0\n"
                        "foo v2.0.0 (*)\n\nsrp v0.7.0-rc.3 (/private/build/vendor/srp)\n")
        return ["--metadata", metadata, "--build-tree", tree]

    def test_copr_requires_explicit_build_tree(self):
        result = self.invoke("--enforce-copr-policy")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires --build-tree", result.stderr)

    def test_copr_reports_foreign_archives_but_checks_only_selected_versions(self):
        (self.first / "lib").mkdir()
        paths = ["lib/foo." + ext for ext in "a lib dll so dylib exe o obj wasm rlib".split()]
        paths.append("lib/libfoo.so.1.2")
        for path in paths + ["lib/foo.rs"]:
            (self.first / path).touch()
        self.manifest(self.first, "foo", "1.0.0", 'license = "GPL-3.0-only"')
        self.manifest(self.second, "foo", "2.0.0",
                      'license = "(MIT OR GPL-3.0-only) AND Apache-2.0 WITH LLVM-exception"')
        args = self.build_tree_args()
        result = self.invoke(*args, "--enforce-copr-policy")
        self.assertEqual(result.returncode, 0, result.stderr)
        rows = {row["version"]: row for row in json.loads(result.stdout)["packages"]}
        self.assertEqual(rows["1.0.0"]["prebuilt_binaries"], sorted(paths))
        self.assertEqual(rows["2.0.0"]["prebuilt_binaries"], [])

    def test_copr_rejects_build_tree_binary_even_in_test_data(self):
        (self.srp / "tests").mkdir()
        for name in ("helper.o", "helper.obj", "libplanted.so.1"):
            with self.subTest(name=name):
                planted = self.srp / "tests" / name
                planted.touch()
                try:
                    args = self.build_tree_args()
                    self.assertEqual(self.invoke(*args).returncode, 0)
                    result = self.invoke(*args, "--enforce-copr-policy")
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, "")
                    self.assertIn("srp 0.7.0-rc.3", result.stderr)
                    self.assertIn(f"tests/{name}", result.stderr)
                finally:
                    planted.unlink()

    def test_copr_rejects_magic_signature_binaries_and_symlinks(self):
        import struct

        pe = bytearray(128)
        pe[0:2] = b"MZ"
        struct.pack_into("<I", pe, 0x3C, 64)
        pe[64:68] = b"PE\x00\x00"
        coff = struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, 0, 0) + (b"\x00" * 40)
        signatures = {
            "elf.bin": b"\x7fELF\x02\x01\x01\x00",
            "archive.dat": b"!<arch>\n",
            "module.raw": b"\x00asm\x01\x00\x00\x00",
            "macho.dat": b"\xcf\xfa\xed\xfe\x07\x00\x00\x01",
            "winpe.dat": bytes(pe),
            "wincoff.dat": coff,
        }
        (self.srp / "fixtures").mkdir()
        args = self.build_tree_args()
        for name, payload in signatures.items():
            with self.subTest(signature=name):
                target = self.srp / "fixtures" / name
                target.write_bytes(payload)
                try:
                    inv = self.invoke(*args)
                    self.assertEqual(inv.returncode, 0, inv.stderr)
                    srp_row, = [r for r in json.loads(inv.stdout)["packages"] if r["name"] == "srp"]
                    self.assertIn(f"fixtures/{name}", srp_row["prebuilt_binaries"])
                    enforced = self.invoke(*args, "--enforce-copr-policy")
                    self.assertNotEqual(enforced.returncode, 0)
                    self.assertIn(f"fixtures/{name}", enforced.stderr)
                finally:
                    target.unlink()

        for sym_name, sym_target in (("live.rs", self.srp / "LICENSE"), ("dangling.o", self.srp / "missing.o")):
            with self.subTest(symlink=sym_name):
                link = self.srp / "fixtures" / sym_name
                link.symlink_to(sym_target)
                try:
                    self.assert_rejected()
                finally:
                    link.unlink()

    def test_copr_rejects_unapproved_or_missing_expression(self):
        args = self.build_tree_args()
        for field in ('license = "MIT AND GPL-3.0-only"', 'license-file = "LICENSE"',
                      'license = "MIT OR"', 'license = "MIT!"', 'license = "MIT ORGPL-3.0-only"'):
            with self.subTest(field=field):
                self.manifest(self.second, "foo", "2.0.0", field)
                self.assertEqual(self.invoke(*args).returncode, 0)
                result = self.invoke(*args, "--enforce-copr-policy")
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn("foo 2.0.0", result.stderr)
                self.assertIn("license", result.stderr)

    def test_build_tree_marks_only_selected_versions_and_excludes_local_paths(self):
        args = self.build_tree_args()
        tree = args[-1]
        result = self.invoke(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("/private", result.stdout)
        selected = {row["version"]: row["in_build_tree"]
                    for row in json.loads(result.stdout)["packages"]}
        self.assertEqual(selected, {"0.7.0-rc.3": True, "1.0.0": False, "2.0.0": True})
        for invalid in ("", "app v0.5.1", "foo v1.0.0", "app v0.5.1\nfoo v3.0.0", "app v0.5.1\ninvalid"):
            tree.write_text(invalid)
            result = self.invoke(*args)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")

    def test_locked_package_missing(self):
        with self.lockfile.open("a") as out:
            out.write(self.lock_entry("3.0.0", "c"))
        self.assert_rejected()

    def test_unlocked_package_present(self):
        self.registry_package("3.0.0", "c")
        self.assert_rejected()

    def test_directory_and_manifest_must_identify_the_same_package(self):
        for name, version in (("other", "2.0.0"), ("foo", "1.0.0")):
            with self.subTest(name=name, version=version):
                self.manifest(self.second, name, version, 'license = "MIT"')
                self.assert_rejected()

    def test_checksum_from_another_version_is_rejected(self):
        (self.second / ".cargo-checksum.json").write_text(
            (self.first / ".cargo-checksum.json").read_text()
        )
        self.assert_rejected()

    def test_notice_alone_cannot_replace_a_license_declaration(self):
        self.manifest(self.second, "foo", "2.0.0", "")
        self.assert_rejected()

    def test_license_file_is_resolved_relative_to_the_package(self):
        self.manifest(self.second, "foo", "2.0.0", 'license-file = "legal/terms.txt"')
        (self.root / "legal").mkdir()
        (self.root / "legal/terms.txt").write_text("Outside this package")
        self.assert_rejected()
        (self.second / "legal").mkdir()
        (self.second / "legal/terms.txt").write_text("Local terms fixture")
        package, = [p for p in self.inventory() if p["source"] == "vendor-crates/foo-2.0.0"]
        self.assertIsNone(package["license"])
        self.assertEqual(package["license_file"], "legal/terms.txt")


if __name__ == "__main__":
    unittest.main()
