#!/usr/bin/env bash
# Do the website, README and Arch recipe agree with the published tag?
#
# Only this check compares the recipe against the archive on GitHub. It went wrong
# on the first release and was caught by eye: the tag was moved after the digest
# was filled in, so `sha256sums` named a tarball that no longer existed and an
# AUR user building from source would have hit a mismatch. `.SRCINFO` carried
# the same stale value, which is what the AUR would have been handed.
#
# Not part of scripts/check.sh: it needs the network and a published tag, and a
# check that cannot run offline is a check people learn to skip. The release
# procedure calls it after tagging, before reopening development.
#
# Usage: scripts/verify-release-recipe.sh [tag]     (default: the pkgver's tag)
set -euo pipefail
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
recipe="$repo/packaging/arch/PKGBUILD"
srcinfo="$repo/packaging/arch/.SRCINFO"

pkgver=$(sed -n 's/^pkgver=//p' "$recipe")
tag=${1:-v$pkgver}
declared=$(sed -n "s/^sha256sums=('\\(.*\\)')$/\\1/p" "$recipe")

if [[ "$declared" == SKIP ]]; then
  echo "sha256sums is SKIP, so there is nothing to verify."
  echo "That is correct between releases and wrong in one: pkgver=$pkgver"
  [[ "$pkgver" == *dev* ]] && exit 0
  echo "  -- pkgver names a release, so the recipe must carry a digest" >&2
  exit 1
fi

if [[ "$tag" != *-canary* && "$pkgver" != *dev* ]]; then
  if [[ "$tag" != "v$pkgver" ]]; then
    echo "MISMATCH: the recipe says pkgver $pkgver, expected tag v$pkgver instead of $tag." >&2
    exit 1
  fi

  # Check local links before fetching the archive so stale pages fail offline too.
  python3 - "$repo" "$tag" <<'PY'
from html.parser import HTMLParser
from pathlib import Path
import re
import sys

repo = Path(sys.argv[1])
tag = sys.argv[2]
releases = "https://github.com/Dandiccf/cirrove/releases"
release = f"{releases}/tag/{tag}"
download = f"{releases}/download/{tag}/"
asset = re.compile(re.escape(download) + r"[^/?#\s]+")


class Links(HTMLParser):
    def __init__(self):
        super().__init__()
        self.hrefs = set()

    def handle_starttag(self, name, attrs):
        if name == "a" and (href := dict(attrs).get("href")):
            self.hrefs.add(href)


for page in ("site/index.html", "site/plugins.html"):
    if not (repo / page).is_file():
        sys.exit(f"MISMATCH: missing page: {page}")
    source = (repo / page).read_text(encoding="utf-8")
    links = Links()
    links.feed(source)
    # Include URLs in copyable install commands as well as clickable links.
    for version in re.findall(r"""releases/(?:tag|download)/(v[^/"'?#\s<>]+)""", source):
        if version != tag:
            sys.exit(f"MISMATCH: {page} still points at {version} instead of {tag}; "
                     "update cirrove.org download links and version copy before closing the release.")
    if release not in links.hrefs:
        sys.exit(f"MISMATCH: {page} must link to {release}.")
    if page == "site/index.html" and not any(asset.match(href) for href in links.hrefs):
        sys.exit(f"MISMATCH: {page} must link to a release asset under {download}")

if f"]({release})" not in (repo / "README.md").read_text(encoding="utf-8"):
    sys.exit(f"MISMATCH: README.md must link to {release}.")
PY
  python3 "$repo/scripts/check-oauth-site.py" --release
  python3 "$repo/scripts/test-plugin-docs.py"
fi

url="https://github.com/Dandiccf/cirrove/archive/refs/tags/$tag.tar.gz"
tmp=$(mktemp) && trap 'rm -f "$tmp"' EXIT
echo "fetching $url"
curl -fsSL -o "$tmp" "$url"
actual=$(sha256sum "$tmp" | cut -d' ' -f1)

echo "  recipe   $declared"
echo "  tarball  $actual"
if [[ "$declared" != "$actual" ]]; then
  echo "MISMATCH: an AUR build from source would refuse this tarball." >&2
  echo "  updpkgsums in packaging/arch, then makepkg --printsrcinfo > .SRCINFO" >&2
  exit 1
fi

# The index the AUR is actually handed has to agree with the recipe it indexes.
# It is generated, so it drifts silently the moment the recipe changes without
# it -- which is exactly how the stale digest reached it.
indexed=$(sed -n 's/^\tsha256sums = //p' "$srcinfo" | head -1)
echo "  .SRCINFO $indexed"
if [[ "$indexed" != "$actual" ]]; then
  echo "MISMATCH: .SRCINFO disagrees with the recipe it indexes." >&2
  echo "  cd packaging/arch && makepkg --printsrcinfo > .SRCINFO" >&2
  exit 1
fi
indexed_ver=$(sed -n 's/^\tpkgver = //p' "$srcinfo" | head -1)
if [[ "$indexed_ver" != "$pkgver" ]]; then
  echo "MISMATCH: .SRCINFO says pkgver $indexed_ver, the recipe says $pkgver." >&2
  exit 1
fi

echo "the recipe, its index and the tag's tarball all agree."
