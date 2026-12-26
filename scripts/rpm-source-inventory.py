#!/usr/bin/env python3
"""List third-party Cargo sources in a prepared Cirrove SRPM for human review.

Includes build, test and target-specific sources. Optional COPR checks apply
to the supplied build tree and do not determine which code is linked.
"""
import argparse
import json
from pathlib import Path
import re
import struct
import sys
import tomllib

from licence_policy import acceptable

BINARY_SUFFIXES = {".a", ".lib", ".dll", ".so", ".dylib", ".exe", ".o", ".obj", ".wasm", ".rlib"}
VERSIONED_SO = re.compile(r"\.so(\.\d+)+$", re.IGNORECASE)
MACH_O_MAGICS = {
    b"\xfe\xed\xfa\xce",
    b"\xce\xfa\xed\xfe",
    b"\xfe\xed\xfa\xcf",
    b"\xcf\xfa\xed\xfe",
}
COFF_MACHINES = {0x014C, 0x8664, 0xAA64, 0x01C0, 0x01C4}
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def has_binary_signature(path):
    try:
        with path.open("rb") as stream:
            head = stream.read(512)
    except OSError:
        return False
    if head.startswith((b"\x7fELF", b"!<arch>\n", b"\x00asm\x01\x00\x00\x00")):
        return True
    if len(head) >= 4 and head[:4] in MACH_O_MAGICS:
        return True
    if len(head) >= 64 and head[:2] == b"MZ":
        pe_offset = struct.unpack_from("<I", head, 0x3C)[0]
        if pe_offset < 1024 * 1024:
            try:
                with path.open("rb") as stream:
                    stream.seek(pe_offset)
                    if stream.read(4) == b"PE\x00\x00":
                        return True
            except OSError:
                pass
    if len(head) >= 20:
        machine, nsects, _, symptr, nsyms, optsize, _ = struct.unpack_from("<HHIIIHH", head, 0)
        if machine in COFF_MACHINES and 1 <= nsects <= 96 and optsize == 0 and (symptr == 0 or symptr >= 20):
            size = path.stat().st_size
            if 20 + nsects * 40 <= size and (symptr == 0 or symptr + nsyms * 18 <= size):
                return True
    return False


def read_toml(path):
    with path.open("rb") as stream:
        return tomllib.load(stream)


def entry(root, directory, locked):
    relative = directory.relative_to(root).as_posix()
    manifest = read_toml(directory / "Cargo.toml")["package"]
    if any(manifest[key] != locked[key] for key in ("name", "version")):
        raise ValueError(f"{relative}: manifest does not match Cargo.lock")
    if "source" in locked:
        checksum = json.loads((directory / ".cargo-checksum.json").read_text())
        if not locked.get("checksum") or checksum["package"] != locked["checksum"]:
            raise ValueError(f"{relative}: package checksum differs from Cargo.lock")

    license_id = manifest.get("license")
    license_file = manifest.get("license-file")
    if not (isinstance(license_id, str) and license_id.strip()) and not license_file:
        raise ValueError(f"{relative}: missing license declaration")
    if license_file:
        path = directory / license_file
        if (Path(license_file).is_absolute() or not path.is_file()
                or not path.resolve().is_relative_to(directory.resolve())):
            raise ValueError(f"{relative}: invalid license-file")

    notices = []
    binaries = []
    for path in directory.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"{relative}: unexpected symbolic link {path.relative_to(directory).as_posix()}")
        if not path.is_file():
            continue
        if path.name.upper().startswith(
            ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
        ):
            notices.append(path.relative_to(directory).as_posix())
        if (path.suffix.lower() in BINARY_SUFFIXES
                or VERSIONED_SO.search(path.name)
                or has_binary_signature(path)):
            binaries.append(path.relative_to(directory).as_posix())
    return dict(name=locked["name"], version=locked["version"], source=relative,
                license=license_id, license_file=license_file, notices=sorted(notices),
                prebuilt_binaries=sorted(binaries))


def inventory(root):
    # The workspace uses crates/* and carries local third-party code in vendor/.
    members = {read_toml(p)["package"]["name"] for p in (root / "crates").glob("*/Cargo.toml")}
    expected = {}
    for package in read_toml(root / "Cargo.lock")["package"]:
        name = package["name"]
        if package.get("source") == REGISTRY:
            directory = root / "vendor-crates" / f"{name}-{package['version']}"
        elif "source" in package:
            raise ValueError(f"{name}: unsupported Cargo source")
        elif name in members:
            continue
        else:
            directory = root / "vendor" / name
        if directory in expected:
            raise ValueError(f"duplicate source directory: {directory.name}")
        expected[directory] = package

    actual = {p for parent in ("vendor-crates", "vendor") for p in (root / parent).glob("*")}
    if actual != expected.keys():
        difference = sorted(str(p.relative_to(root)) for p in actual ^ expected.keys())
        raise ValueError(f"source inventory differs from lockfile: {difference}")
    if any(p.is_symlink() or not p.is_dir() for p in actual):
        raise ValueError("expected unpacked source directories")
    return {"packages": [entry(root, p, expected[p]) for p in sorted(actual)]}


def mark_build_tree(report, graph, tree):
    # cargo tree --prefix none --format '{p}' may repeat a package with
    # a (*) suffix or append a checkout path. Keep only the name and version.
    selected = set()
    for line in tree.read_text().splitlines():
        if not line.strip():
            continue
        fields = line.split(maxsplit=2)
        if len(fields) < 2 or not fields[1].startswith("v"):
            raise ValueError("unexpected cargo tree output")
        selected.add((fields[0], fields[1][1:]))
    members = set(graph["workspace_members"])
    roots = {(p["name"], p["version"]) for p in graph["packages"] if p["id"] in members}
    inventory_keys = {(p["name"], p["version"]) for p in report["packages"]}
    if not roots or not roots <= selected or not selected <= roots | inventory_keys:
        raise ValueError("cargo tree is missing workspace members or contains unknown packages")
    if inventory_keys and not selected & inventory_keys:
        raise ValueError("cargo tree contains no third-party dependencies for Cirrove")
    for package in report["packages"]:
        package["in_build_tree"] = (package["name"], package["version"]) in selected


def enforce_copr_policy(report):
    violations = []
    for package in report["packages"]:
        if not package["in_build_tree"]:
            continue
        crate = f"{package['name']} {package['version']}"
        if not acceptable(package["license"]):
            violations.append(f"{crate}: missing or unapproved license expression {package['license']!r}")
        binaries = package["prebuilt_binaries"]
        if binaries:
            violations.append(f"{crate}: {len(binaries)} prebuilt binaries, first: {binaries[0]}")
    if violations:
        raise ValueError("COPR policy failed:\n" + "\n".join(violations))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="SRPM source tree after rpmbuild -rp")
    parser.add_argument("--metadata", type=Path, help="cross-check cargo metadata --format-version 1 --frozen JSON")
    parser.add_argument("--build-tree", type=Path, help="target-specific cargo tree --prefix none output")
    parser.add_argument("--enforce-copr-policy", action="store_true",
                        help="require permissive licenses and no prebuilt binaries in the build tree")
    args = parser.parse_args()
    if args.enforce_copr_policy and not args.build_tree:
        parser.error("--enforce-copr-policy requires --build-tree and --metadata")
    if args.build_tree and not args.metadata:
        parser.error("--build-tree requires --metadata")
    try:
        report = inventory(args.root)
        if args.metadata:
            graph = json.loads(args.metadata.read_text())
            members = set(graph["workspace_members"])
            resolved = {(p["name"], p["version"]) for p in graph["packages"]
                        if p["id"] not in members}
            listed = {(p["name"], p["version"]) for p in report["packages"]}
            if resolved != listed:
                raise ValueError(f"Cargo resolution differs from inventory: {sorted(resolved ^ listed)}")
            if args.build_tree:
                mark_build_tree(report, graph, args.build_tree)
                if args.enforce_copr_policy:
                    enforce_copr_policy(report)
    except (OSError, KeyError, TypeError, ValueError) as error:
        sys.exit(f"RPM inventory: {error}")
    print(json.dumps(report, indent=2, sort_keys=True))
