#!/usr/bin/env bash
# Build the RPM packages from the committed tree.
#
# Like scripts/build-arch-package.sh: HEAD is archived under the name the spec's
# Source0 expects, the spec's Version is rewritten to name the commit, and
# rpmbuild builds all binary packages in its own tree under the output
# directory. Needs rpm-build and a cargo on PATH -- see the note in
# packaging/rpm/cirrove.spec on why cargo is not a BuildRequires.
#
# Usage: scripts/build-rpm-package.sh [output-dir]   default: target/rpm/
#        scripts/build-rpm-package.sh --offline-srpm [--copr] NEW_OUTPUT_DIR
# The latter stages sources for a network-isolated rebuild. Preparing the
# vendor archive needs a populated registry cache or access to crates.io.
# --copr omits reviewed Windows objects and test fixtures for Linux x86_64.
set -euo pipefail

repo=$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)
offline=false
copr=false
if [[ ${1:-} == --offline-srpm ]]; then
  offline=true
  shift
  if [[ ${1:-} == --copr ]]; then
    copr=true
    shift
  fi
  [[ $# == 1 ]] || { echo "provide a new SRPM output directory" >&2; exit 2; }
fi
out=${1:-$repo/target/rpm}

if ! git -C "$repo" diff --quiet HEAD -- . ':!target'; then
  echo "note: the working copy has uncommitted changes; using sources from HEAD and the working tree spec" >&2
fi
for tool in rpmbuild cargo; do
  command -v "$tool" >/dev/null || { echo "$tool is not installed" >&2; exit 1; }
done

# 0.1.0~dev sorts before 0.1.0 for rpm (tilde sorts before everything), and
# the revision count keeps successive dev builds upgradeable.
base=$(git -C "$repo" show HEAD:packaging/rpm/cirrove.spec | sed -n 's/^Version:[[:space:]]*//p')
if [[ "$base" == *~dev ]]; then
  ver="$base.r$(git -C "$repo" rev-list --count HEAD).g$(git -C "$repo" rev-parse --short HEAD)"
else
  ver="$base"
fi

if $offline; then
  mkdir -- "$out"
else
  mkdir -p -- "$out"
fi
out=$(realpath "$out")
top=$(mktemp -d "$out/rpmbuild.XXXXXXXX")
mkdir -p "$top"/{SOURCES,SPECS,BUILD,RPMS,SRPMS}
source_archive="$top/SOURCES/cirrove-$ver.tar.gz"
git -C "$repo" archive --format=tar.gz --prefix="cirrove-$ver/" -o "$source_archive" HEAD
{
  if $offline; then echo '%global cirrove_offline 1'; fi
  sed "s/^Version:.*/Version:        $ver/" "$repo/packaging/rpm/cirrove.spec"
} > "$top/SPECS/cirrove.spec"

if $offline; then
  # Read the manifests and the lockfile from the same commit as Source0.
  # Keep the existing vendor/srp path dependency in Source0 unchanged.
  (
    cd "$top"
    tar -xzf "$source_archive"
    cd "cirrove-$ver"
    mkdir -p .cargo
    cargo vendor --locked --versioned-dirs vendor-crates > .cargo/config.toml
    if $copr; then
      # Only the fresh Source1 staging tree. Keep the registry digest and
      # every retained file checksum. New versions need a fresh review.
      python3 - <<'PY'
import json
from pathlib import Path

reviewed = {
    "aws-lc-sys-0.45.0": ["builder/prebuilt-nasm/*.obj"],
    "ring-0.17.14": ["pregenerated/*.o"],
    "system-deps-7.0.8": ["src/tests/lib/libteststatic.a"],
    "system-deps-9.0.0": ["src/tests/lib/libteststatic.a", "src/tests/uninstalled/lib/libtest.a"],
    "vcpkg-0.2.15": ["test-data/**/*.dll", "test-data/**/*.lib", "test-data/**/*.a"],
}
for crate, patterns in reviewed.items():
    root = Path("vendor-crates") / crate
    if not root.exists():
        continue
    manifest = root / ".cargo-checksum.json"
    checksum = json.loads(manifest.read_text())
    paths = [path for pattern in patterns for path in root.glob(pattern)]
    for path in paths:
        del checksum["files"][path.relative_to(root).as_posix()]
        path.unlink()
    manifest.write_text(json.dumps(checksum, sort_keys=True))
    print(f"COPR: omitted {len(paths)} reviewed files from {crate}")
PY
    fi
    CARGO_HOME="$top/empty-cargo" cargo metadata --format-version 1 --frozen >/dev/null
    tar --sort=name --mtime="@$(git -C "$repo" show -s --format=%ct HEAD)" \
      --owner=0 --group=0 --numeric-owner -cf - vendor-crates .cargo/config.toml |
      gzip -n > "$top/SOURCES/cirrove-$ver-vendor.tar.gz"
  )
  rpmbuild -bs --define "_topdir $top" "$top/SPECS/cirrove.spec"
  cp "$top"/SRPMS/*.src.rpm "$out/"
  exit 0
fi

rpmbuild -bb --define "_topdir $top" "$top/SPECS/cirrove.spec"

# What each package must carry. A missing file is a broken install, not a
# warning.
expect() {
  local pkg=$1; shift
  local listing
  listing=$(rpm -qlp "$pkg" 2>/dev/null)
  for path in "$@"; do
    grep -Fqx "$path" <<<"$listing" || { echo "$pkg lacks $path" >&2; return 1; }
  done
}
id=io.github.Dandiccf.Cirrove
core=$(ls "$top"/RPMS/*/cirrove-"$ver"-*.rpm)
desktop=$(ls "$top"/RPMS/*/cirrove-desktop-"$ver"-*.rpm)
dolphin=$(ls "$top"/RPMS/*/cirrove-dolphin-"$ver"-*.rpm)
expect "$core" \
  /usr/bin/cirroved /usr/bin/cirrove \
  /usr/lib/cirrove/plugins/ext.cirrove.s3/cirrove-provider-s3 \
  /usr/lib/cirrove/plugins/ext.cirrove.s3/manifest.json \
  /usr/lib/cirrove/plugins/ext.cirrove.webdav/cirrove-provider-webdav \
  /usr/lib/cirrove/plugins/ext.cirrove.webdav/manifest.json \
  /usr/lib/cirrove/cirrove-yazi-plugin \
  /usr/share/cirrove/yazi/cirrove.yazi/main.lua \
  /usr/share/cirrove/yazi/cirrove.yazi/helper.py \
  /usr/lib/systemd/user/cirroved.service
expect "$desktop" \
  /usr/bin/cirrove-desktop /usr/bin/cirrove-tray \
  "/usr/share/applications/$id.desktop" \
  "/etc/xdg/autostart/$id.Tray.desktop" \
  "/usr/share/icons/hicolor/scalable/apps/$id.svg" \
  "/usr/share/icons/hicolor/scalable/apps/$id-attention.svg" \
  "/usr/share/icons/hicolor/scalable/apps/$id-kept.svg" \
  "/usr/share/icons/hicolor/scalable/apps/$id-fetching.svg" \
  "/usr/share/metainfo/$id.metainfo.xml" \
  /usr/share/nemo-python/extensions/cirrove.py \
  /usr/share/thunarx-python/extensions/cirrove.py \
  /usr/lib/cirrove/cirrove-omarchy-panel \
  /usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/{manifest.json,Widget.qml,CirroveIcon.qml,Model.js,cirrove-symbolic.svg,companion.py,folio_manager.py,README.md,LICENSE} \
  /usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/folio/{cirrove-folio.py,cirrove_provider.py,cirrove.svg} \
  /usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/{i18n,folio/i18n}/{en,de,es,fr,pt-BR,ja,zh-CN}.json \
  /usr/share/nautilus-python/extensions/cirrove.py
expect "$dolphin" \
  /usr/lib64/qt6/plugins/kf6/kfileitemaction/cirrovefileitemaction.so \
  /usr/lib64/qt6/plugins/kf6/overlayicon/cirroveoverlayicon.so
# The daemon package must not pull a desktop library in through the back door.
if rpm -qpR "$core" 2>/dev/null | grep -E '^(gtk4|libadwaita|kf6-|qt6-)|libgtk-4|libadwaita-1|libKF6|libQt6'; then
  echo "$core depends on a desktop library" >&2; exit 1
fi

mkdir -p "$out"
cp "$core" "$desktop" "$dolphin" "$out/"
echo
echo "built:"
echo "  $out/$(basename "$core")"
echo "  $out/$(basename "$desktop")"
echo "  $out/$(basename "$dolphin")"
echo "install with: sudo dnf install $out/$(basename "$core") $out/$(basename "$desktop") $out/$(basename "$dolphin")"
