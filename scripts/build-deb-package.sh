#!/usr/bin/env bash
# Build the Debian packages from the committed tree.
#
# Like scripts/build-arch-package.sh: HEAD is archived, packaging/debian
# becomes the tree's debian/ directory with the changelog version rewritten to
# name the commit, and dpkg-buildpackage builds both binary packages. Needs
# dpkg-dev and debhelper, and a rustup cargo on PATH -- see the note in
# packaging/debian/control on why cargo is not a build dependency, which is
# also why this passes -d.
#
# Usage: scripts/build-deb-package.sh [output-dir]   default: target/deb/
set -euo pipefail

repo=$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)
out=${1:-$repo/target/deb}

if ! git -C "$repo" diff --quiet HEAD -- . ':!target'; then
  echo "note: the working copy has uncommitted changes; the package is built from HEAD, not from them" >&2
fi
for tool in dpkg-buildpackage dh cargo; do
  command -v "$tool" >/dev/null || { echo "$tool is not installed" >&2; exit 1; }
done

# 0.1.0~dev sorts before 0.1.0 for dpkg (tilde sorts before everything), and
# the revision count keeps successive dev builds upgradeable.
base=$(git -C "$repo" show HEAD:packaging/debian/changelog | sed -n '1s/^cirrove (\(.*\)-[0-9]*) .*/\1/p')
if [[ "$base" == *~dev ]]; then
  ver="$base.r$(git -C "$repo" rev-list --count HEAD).g$(git -C "$repo" rev-parse --short HEAD)"
else
  ver="$base"
fi

work="$out/cirrove-$ver"
rm -rf "$work"
mkdir -p "$work"
git -C "$repo" archive --format=tar HEAD | tar -x -C "$work"
cp -r "$repo/packaging/debian" "$work/debian"
sed -i "1s/.*/cirrove ($ver-1) unstable; urgency=medium/" "$work/debian/changelog"

(
  cd "$work"
  # -us -uc: unsigned; -b: binary packages only; -d: build-deps not checked,
  # because the toolchain is rustup's, not a package.
  dpkg-buildpackage -us -uc -b -d
)

# What each package must carry. A missing file is a broken install, not a
# warning.
expect() {
  local pkg=$1; shift
  local listing
  listing=$(dpkg-deb -c "$pkg" | awk '{print $6}' | sed 's|^\./||')
  for path in "$@"; do
    grep -Fqx "$path" <<<"$listing" || { echo "$pkg lacks $path" >&2; return 1; }
  done
}
id=io.github.Dandiccf.Cirrove
core=$(ls "$out"/cirrove_"$ver"-1_*.deb)
desktop=$(ls "$out"/cirrove-desktop_"$ver"-1_*.deb)
expect "$core" \
  usr/bin/cirroved usr/bin/cirrove \
  usr/lib/cirrove/plugins/ext.cirrove.s3/cirrove-provider-s3 \
  usr/lib/cirrove/plugins/ext.cirrove.s3/manifest.json \
  usr/lib/cirrove/plugins/ext.cirrove.webdav/cirrove-provider-webdav \
  usr/lib/cirrove/plugins/ext.cirrove.webdav/manifest.json \
  usr/lib/cirrove/cirrove-yazi-plugin \
  usr/share/cirrove/yazi/cirrove.yazi/main.lua \
  usr/share/cirrove/yazi/cirrove.yazi/helper.py \
  usr/lib/systemd/user/cirroved.service
expect "$desktop" \
  usr/bin/cirrove-desktop usr/bin/cirrove-tray \
  "usr/share/applications/$id.desktop" \
  "etc/xdg/autostart/$id.Tray.desktop" \
  "usr/share/icons/hicolor/scalable/apps/$id.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-attention.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-kept.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-fetching.svg" \
  "usr/share/metainfo/$id.metainfo.xml" \
  usr/share/nemo-python/extensions/cirrove.py \
  usr/share/thunarx-python/extensions/cirrove.py \
  usr/lib/cirrove/cirrove-omarchy-panel \
  usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/{manifest.json,Widget.qml,CirroveIcon.qml,Model.js,cirrove-symbolic.svg,companion.py,folio_manager.py,README.md,LICENSE} \
  usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/folio/{cirrove-folio.py,cirrove_provider.py,cirrove.svg} \
  usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/{i18n,folio/i18n}/{en,de,es,fr,pt-BR,ja,zh-CN}.json \
  usr/share/nautilus-python/extensions/cirrove.py
# The daemon package must not pull a desktop library in through the back door.
if dpkg-deb -f "$core" Depends | grep -E 'libgtk-4|libadwaita'; then
  echo "$core depends on a desktop library" >&2; exit 1
fi

echo
echo "built:"
echo "  $core"
echo "  $desktop"
echo "install with: sudo apt install $core $desktop"
