#!/usr/bin/env bash
# Build the unsigned input for an Ubuntu 24.04 and 26.04 amd64 snapshot.
# Never sign, install, replace an existing tree or contact a remote service.
set -euo pipefail
export LC_ALL=C
# Explicitly name every still-supported snapshot. Never infer retention
# from directory contents, and never copy previous signatures.
previous=()
allow_prerelease=false
while [[ ${1:-} == --* ]]; do
    case $1 in
        --previous) previous+=("$(realpath -e -- "${2:?missing snapshot}")"); shift 2 ;;
        --allow-prerelease) allow_prerelease=true; shift ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done
if (( $# < 3 || $# % 2 == 0 )); then
    echo "usage: $0 [--allow-prerelease] [--previous SNAPSHOT]... NEW_DIRECTORY CORE.deb DESKTOP.deb [CORE.deb DESKTOP.deb]..." >&2
    exit 2
fi
root=$1
shift

validate_pair() {
    local version=$1 core=$2 desktop=$3 name package
    dpkg --validate-version "$version"
    if [[ $version == *:* ]]; then
        echo "Cirrove package filenames require a version without a Debian epoch" >&2
        exit 1
    fi
    if ! $allow_prerelease && [[ ! $version =~ ^[0-9]+[.][0-9]+[.][0-9]+-[0-9]+$ ]]; then
        echo "expected a regular release version, got $version" >&2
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
    if ! dpkg-deb -f "$desktop" Depends | awk -v exact="cirrove (= $version)" '
        BEGIN { RS="," }
        { gsub(/^[[:space:]]+|[[:space:]]+$/, "") }
        /^cirrove([[:space:](:]|$)/ { count++; if ($0 == exact) matched++ }
        END { exit !(count == 1 && matched == 1) }
    '; then
        echo "desktop must require exactly the supplied core version" >&2
        exit 1
    fi
}

declare -A advertised=() core_paths=() desktop_paths=()
newest=
while (( $# )); do
    version=$(dpkg-deb -f "$1" Version)
    validate_pair "$version" "$1" "$2"
    for other in "${!advertised[@]}"; do
        if dpkg --compare-versions "$version" eq "$other"; then
            echo "duplicate version: $version" >&2
            exit 1
        fi
    done
    core_paths[$version]=$1
    desktop_paths[$version]=$2
    advertised[$version]=1
    if [[ -z $newest ]] || dpkg --compare-versions "$version" gt "$newest"; then
        newest=$version
    fi
    shift 2
done

# An existing directory might contain an earlier release or its signatures.
mkdir -- "$root"
pool=pool/main/c/cirrove
mkdir -p "$root/$pool"
for version in "${!advertised[@]}"; do
    cp -- "${core_paths[$version]}" "$root/$pool/cirrove_${version}_amd64.deb"
    cp -- "${desktop_paths[$version]}" "$root/$pool/cirrove-desktop_${version}_amd64.deb"
done
cd "$root"
index=main/binary-amd64
suites=(noble resolute)
for suite in "${suites[@]}"; do
    mkdir -p "dists/$suite/$index/by-hash/SHA256"
done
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
    old_index=$snapshot/dists/noble/$index/Packages
    for suite in "${suites[@]}"; do
        dist=dists/$suite
        # Older snapshots predate resolute. A partial suite is never valid.
        if [[ $suite != noble && ! -e $snapshot/$dist && ! -L $snapshot/$dist ]]; then
            continue
        fi
        [[ -f $snapshot/$dist/Release ]] || { echo "missing previous Release for $suite" >&2; exit 1; }
        for file in "$index/Packages" "$index/Packages.gz"; do
            digest=$(sha256sum "$snapshot/$dist/$file")
            digest=${digest%% *}
            awk -v file="$file" -v hash="$digest" '$1==hash && $3==file {found++} END {exit found!=1}' \
                "$snapshot/$dist/Release" || { echo "previous index does not match Release" >&2; exit 1; }
            retain "$snapshot/$dist/$file" "$dist/$index/by-hash/SHA256/$digest"
        done
        # All suites publish the same Packages from one pool. Validate the
        # shared versions and package digests once, after checking both forms.
        if ! cmp -s "$old_index" "$snapshot/$dist/$index/Packages"; then
            echo "previous suites disagree on Packages" >&2
            exit 1
        fi
        gzip -dc "$snapshot/$dist/$index/Packages.gz" | cmp - "$old_index"
    done
    # Advertise the newest pair from each named snapshot. Keep the rest
    # downloadable for clients that already fetched its signed index.
    old_versions=$(awk '/^Version: / {print $2}' "$old_index" | sort -u)
    latest=
    while IFS= read -r version; do
        dpkg --validate-version "$version"
        dpkg --compare-versions "$version" lt "$newest" || {
            echo "previous snapshot must have an older version" >&2
            exit 1
        }
        if [[ -z $latest ]] || dpkg --compare-versions "$version" gt "$latest"; then
            latest=$version
        fi
        for name in cirrove cirrove-desktop; do
            file=$pool/${name}_${version}_amd64.deb
            digest=$(sha256sum "$snapshot/$file")
            awk -v file="$file" -v hash="${digest%% *}" '
                /^Filename: / {path=$2}
                /^SHA256: / && path==file && $2==hash {matched++}
                END {exit matched!=1}
            ' "$old_index" || { echo "previous package does not match index" >&2; exit 1; }
            retain "$snapshot/$file" "$file"
        done
        validate_pair "$version" "$pool/cirrove_${version}_amd64.deb" "$pool/cirrove-desktop_${version}_amd64.deb"
    done <<< "$old_versions"
    advertised[$latest]=1
done
dpkg-scanpackages --multiversion --hash sha256 pool /dev/null |
    awk -v versions="${!advertised[*]}" '
        BEGIN {
            RS=""; FS="\n"
            split(versions, list, " ")
            for (i in list) keep["Version: " list[i]]=1
        }
        { for (i=1; i<=NF; i++) if ($i in keep) { print $0 "\n"; break } }
    ' > "dists/noble/$index/Packages"
[[ $(grep -c '^Package: ' "dists/noble/$index/Packages") == $((2 * ${#advertised[@]})) ]]
gzip -n -9 -c "dists/noble/$index/Packages" > "dists/noble/$index/Packages.gz"
now=$(date +%s)
for suite in "${suites[@]}"; do
    dist=dists/$suite
    if [[ $suite != noble ]]; then
        cp "dists/noble/$index/Packages"{,.gz} "$dist/$index/"
    fi
    {
        echo 'Origin: Cirrove'
        echo 'Label: Cirrove'
        echo "Suite: $suite"
        echo "Codename: $suite"
        echo 'Components: main'
        echo 'Architectures: amd64'
        printf 'Date: %s\n' "$(date -Ru -d "@$now")"
        printf 'Valid-Until: %s\n' "$(date -Ru -d "@$((now + 7 * 86400))")"
        echo 'Acquire-By-Hash: yes'
        echo 'SHA256:'
        for file in "$index/Packages" "$index/Packages.gz"; do
            digest=$(sha256sum "$dist/$file")
            retain "$dist/$file" "$dist/$index/by-hash/SHA256/${digest%% *}"
            printf ' %s %s %s\n' "${digest%% *}" "$(stat -c %s "$dist/$file")" "$file"
        done
    } > "$dist/Release"
done
