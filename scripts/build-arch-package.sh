#!/usr/bin/env bash
# Build the Arch packages from the committed tree.
#
# packaging/arch/PKGBUILD is written for a tagged release and downloads a
# tarball by version. There is no tag yet, and a package built from a working
# copy with uncommitted edits would be a package nobody can rebuild. So this
# builds HEAD: it archives the commit under the file name the PKGBUILD's source
# line expects and points makepkg at it. What comes out is what `pacman -U` installs.
#
# Usage: scripts/build-arch-package.sh [output-dir] [-- makepkg args...]
#   default output: target/arch/
#
# The packages are then checked for the files each must carry, because a
# PKGBUILD that installs too little fails on the user's machine, not here.
set -euo pipefail

repo=$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)
out="$repo/target/arch"
if [[ $# -gt 0 && $1 != -- ]]; then out=$1; shift; fi
[[ ${1:-} == -- ]] && shift
makepkg_args=("$@")

if ! git -C "$repo" diff --quiet HEAD -- . ':!target'; then
  echo "note: the working copy has uncommitted changes; the package is built from HEAD, not from them" >&2
fi

# The dev marker sorts before the final version for pacman.
base=$(git -C "$repo" show HEAD:packaging/arch/PKGBUILD | sed -n 's/^pkgver=//p')
if [[ "$base" == *dev ]]; then
  ver="$base.r$(git -C "$repo" rev-list --count HEAD).g$(git -C "$repo" rev-parse --short HEAD)"
else
  ver="$base"
fi

mkdir -p "$out/src"
archive="$out/src/cirrove-$ver.tar.gz"
git -C "$repo" archive --format=tar.gz --prefix="cirrove-$ver/" -o "$archive" HEAD
# Verify the local archive against its own digest. The standalone recipe's
# digest belongs to the archive served by GitHub from the release tag.
digest=$(sha256sum < "$archive")
digest=${digest%% *}
sed -e "s/^pkgver=.*/pkgver=$ver/" -e "s/^sha256sums=.*/sha256sums=('$digest')/" \
  "$repo/packaging/arch/PKGBUILD" > "$out/PKGBUILD"

# makepkg checks makedepends against pacman. A developer whose cargo comes from
# rustup has one pacman cannot see; build with it and say so. A clean build root
# has the distribution's rust and gets the real check.
if ! pacman -T cargo >/dev/null 2>&1 && command -v cargo >/dev/null; then
  echo "note: cargo is not a pacman package here ($(command -v cargo)); building with --nodeps" >&2
  makepkg_args+=(--nodeps)
fi

(
  cd "$out"
  SRCDEST="$out/src" PKGDEST="$out" BUILDDIR="$out/build" \
    makepkg --force --cleanbuild "${makepkg_args[@]}"
)

# What each package must carry. A missing file is a broken install, not a
# warning.
expect() {
  local pkg=$1; shift
  local listing
  listing=$(tar -tf "$pkg")
  for path in "$@"; do
    grep -Fqx "$path" <<<"$listing" || { echo "$pkg lacks $path" >&2; return 1; }
  done
}
id=io.github.Dandiccf.Cirrove
core=$(ls "$out"/cirrove-"$ver"-*.pkg.tar.* | grep -v -- '-debug-')
desktop=$(ls "$out"/cirrove-desktop-"$ver"-*.pkg.tar.* | grep -v -- '-debug-')
dolphin=$(ls "$out"/cirrove-dolphin-"$ver"-*.pkg.tar.* | grep -v -- '-debug-')
expect "$core" \
  usr/bin/cirroved usr/bin/cirrove \
  usr/lib/cirrove/plugins/ext.cirrove.s3/cirrove-provider-s3 \
  usr/lib/cirrove/plugins/ext.cirrove.s3/manifest.json \
  usr/lib/cirrove/plugins/ext.cirrove.webdav/cirrove-provider-webdav \
  usr/lib/cirrove/plugins/ext.cirrove.webdav/manifest.json \
  usr/lib/cirrove/cirrove-yazi-plugin \
  usr/share/cirrove/yazi/cirrove.yazi/main.lua \
  usr/share/cirrove/yazi/cirrove.yazi/helper.py \
  usr/lib/systemd/user/cirroved.service \
  usr/share/licenses/cirrove/LICENSE
expect "$desktop" \
  usr/bin/cirrove-desktop usr/bin/cirrove-tray \
  "usr/share/applications/$id.desktop" \
  "etc/xdg/autostart/$id.Tray.desktop" \
  "usr/share/icons/hicolor/scalable/apps/$id.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-ready.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-working.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-attention.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-kept.svg" \
  "usr/share/icons/hicolor/scalable/apps/$id-fetching.svg" \
  "usr/share/icons/hicolor/symbolic/apps/$id-symbolic.svg" \
  "usr/share/metainfo/$id.metainfo.xml" \
  usr/share/nemo-python/extensions/cirrove.py \
  usr/share/thunarx-python/extensions/cirrove.py \
  usr/lib/cirrove/cirrove-omarchy-panel \
  usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/{manifest.json,Widget.qml,CirroveIcon.qml,Model.js,cirrove-symbolic.svg,companion.py,folio_manager.py,README.md,LICENSE} \
  usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/folio/{cirrove-folio.py,cirrove_provider.py,cirrove.svg} \
  usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/{i18n,folio/i18n}/{en,de,es,fr,pt-BR,ja,zh-CN}.json \
  usr/share/nautilus-python/extensions/cirrove.py \
  usr/share/folio/plugins/cirrove/{manifest.json,cirrove-folio.py,cirrove_provider.py,cirrove.svg} \
  usr/share/folio/plugins/cirrove/i18n/{en,de,es,fr,pt-BR,ja,zh-CN}.json \
  usr/share/licenses/cirrove-desktop/LICENSE
expect "$dolphin" \
  usr/lib/qt6/plugins/kf6/kfileitemaction/cirrovefileitemaction.so \
  usr/lib/qt6/plugins/kf6/overlayicon/cirroveoverlayicon.so \
  usr/share/licenses/cirrove-dolphin/LICENSE
# The daemon package must not pull a desktop library in through the back door.
if tar -xOf "$core" .PKGINFO | grep -E '^depend = (gtk4|libadwaita|qt6-base|kio|ki18n)'; then
  echo "$core depends on a desktop library" >&2; exit 1
fi

echo
echo "built:"
echo "  $core"
echo "  $desktop"
echo "  $dolphin"
echo "install with: sudo pacman -U $core $desktop $dolphin"
