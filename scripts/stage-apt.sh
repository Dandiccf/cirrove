#!/usr/bin/env bash
# Build the unsigned input for a single Ubuntu 24.04 amd64 snapshot.
# Never sign, install, replace an existing tree or contact a remote service.
set -euo pipefail
export LC_ALL=C
# Explicitly name every still-supported snapshot. Never infer retention
# from directory contents, and never copy previous signatures.
previous=()
while [[ ${1:-} == --previous && $# -ge 2 ]]; do
    previous+=("$(realpath -e -- "$2")")
    shift 2
done
if [[ $# != 3 ]]; then
    echo "usage: $0 [--previous SNAPSHOT]... NEW_DIRECTORY CORE.deb DESKTOP.deb" >&2
    exit 2
fi
root=$1
core=$2
desktop=$3
version=$(dpkg-deb -f "$core" Version)
dpkg --validate-version "$version"
if [[ $version == *:* ]]; then
    echo "Cirrove package filenames require a version without a Debian epoch" >&2
    exit 1
fi
for name in cirrove cirrove-desktop; do
    package=$core
    if [[ $name == cirrove-desktop ]]; then package=$desktop; fi
    if [[ $(dpkg-deb -f "$package" Package) != "$name" ||
          $(dpkg-deb -f "$package" Architecture) != amd64 ||
          $(dpkg-deb -f "$package" Version) != "$version" ]]; then
        echo "expected matching amd64 packages in core, desktop order" >&2
        exit 1
    fi
done

if ! dpkg-deb -f "$desktop" Depends | tr ',' '\n' | sed 's/^ *//;s/ *$//' |
        grep -Fx "cirrove (= $version)" >/dev/null; then
    echo "desktop must require exactly the supplied core version" >&2
    exit 1
fi

# An existing directory might contain an earlier release or its signatures.
mkdir -- "$root"
pool=pool/main/c/cirrove
index=main/binary-amd64
mkdir -p "$root/$pool" "$root/dists/noble/$index"
cp -- "$core" "$root/${pool}/cirrove_${version}_amd64.deb"
cp -- "$desktop" "$root/${pool}/cirrove-desktop_${version}_amd64.deb"
cd "$root"
dpkg-scanpackages --hash sha256 pool /dev/null > "dists/noble/$index/Packages"
# Only the new pair belongs in Packages. Retain the old payloads after
# scanning so an old index can finish a download across a snapshot switch.
dist=dists/noble
hashdir=$dist/$index/by-hash/SHA256
mkdir -p "$hashdir"
retain() {
    local source=$1 dest=$2
    [[ -f $source && ! -L $source ]]
    if [[ -e $dest ]]; then
        cmp "$source" "$dest" || { echo "conflicting snapshot payload" >&2; exit 1; }
    else
        cp -- "$source" "$dest"
    fi
}
for snapshot in "${previous[@]}"; do
    old_index=$snapshot/$dist/$index/Packages
    old_version=$(awk '/^Version: / {print $2}' "$old_index" | sort -u)
    dpkg --validate-version "$old_version"
    dpkg --compare-versions "$old_version" lt "$version" || {
        echo "previous snapshot must have an older version" >&2
        exit 1
    }
    for name in cirrove cirrove-desktop; do
        file=$pool/${name}_${old_version}_amd64.deb
        digest=$(sha256sum "$snapshot/$file")
        awk -v file="$file" -v hash="${digest%% *}" '
            /^Filename: / {path=$2}
            /^SHA256: / && path==file && $2==hash {matched++}
            END {exit matched!=1}
        ' "$old_index" || { echo "previous package does not match index" >&2; exit 1; }
        retain "$snapshot/$file" "$file"
    done
    for file in "$index/Packages" "$index/Packages.gz"; do
        digest=$(sha256sum "$snapshot/$dist/$file")
        digest=${digest%% *}
        awk -v file="$file" -v hash="$digest" '$1==hash && $3==file {found++} END {exit found!=1}' \
            "$snapshot/$dist/Release" || { echo "previous index does not match Release" >&2; exit 1; }
        retain "$snapshot/$dist/$file" "$hashdir/$digest"
    done
done
cd "$dist"
[[ $(grep -c '^Package: ' "$index/Packages") == 2 ]]
gzip -n -9 -c "$index/Packages" > "$index/Packages.gz"
{
    echo 'Origin: Cirrove'
    echo 'Label: Cirrove'
    echo 'Suite: noble'
    echo 'Codename: noble'
    echo 'Components: main'
    echo 'Architectures: amd64'
    now=$(date +%s)
    printf 'Date: %s\n' "$(date -Ru -d "@$now")"
    printf 'Valid-Until: %s\n' "$(date -Ru -d "@$((now + 7 * 86400))")"
    echo 'Acquire-By-Hash: yes'
    echo 'SHA256:'
    for file in "$index/Packages" "$index/Packages.gz"; do
        digest=$(sha256sum "$file")
        retain "$file" "$index/by-hash/SHA256/${digest%% *}"
        printf ' %s %s %s\n' "${digest%% *}" "$(stat -c %s "$file")" "$file"
    done
} > Release
