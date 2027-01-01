#!/usr/bin/env bash
# Stage already verified release artifacts. Nothing here authenticates their
# provenance or publishes them. Name each snapshot still in its retention window.
set -euo pipefail
export LC_ALL=C TMPDIR=${TMPDIR:-/var/tmp}
umask 022

fail() { echo "$*" >&2; exit 1; }
usage() {
    echo "usage: $0 [--allow-prerelease] [--allow-unpinned-legacy-depends] [--previous SNAPSHOT]... [--sign-key SUBKEY_FPR] NEW_DIRECTORY CORE.pkg.tar.zst DESKTOP.pkg.tar.zst DOLPHIN.pkg.tar.zst" >&2
    exit 2
}

previous=()
allow_prerelease=false
legacy=false
key=
while [[ ${1:-} == --* ]]; do
    case $1 in
        --previous) previous+=("${2:?missing snapshot}"); shift 2 ;;
        --allow-prerelease) allow_prerelease=true; shift ;;
        --allow-unpinned-legacy-depends) legacy=true; shift ;;
        --sign-key) key=${2:?missing signing subkey fingerprint}; shift 2 ;;
        *) usage ;;
    esac
done
(( $# == 4 )) || usage
root=$1
shift
names=(cirrove cirrove-desktop cirrove-dolphin)
suffix=x86_64.pkg.tar.zst

regular() {
    [[ -f $1 && ! -L $1 ]] || fail "expected a regular file, not a symlink: $1"
}

check_version() {
    [[ $1 != *:* ]] || fail "Arch package versions must not include an epoch"
    # This value becomes both a filename and a tar member selector.
    [[ $1 =~ ^[0-9][0-9A-Za-z._+~]*-[0-9]+([.][0-9]+)?$ ]] || fail "invalid version"
    if ! $allow_prerelease && [[ ! $1 =~ ^[0-9]+[.][0-9]+[.][0-9]+-[0-9]+$ ]]; then
        fail "expected a regular release version, got $1"
    fi
}

check_package() {
    local file=$1 name=$2 version=$3 parent=
    case $name in
        cirrove-desktop) parent=cirrove ;;
        cirrove-dolphin) parent=cirrove-desktop ;;
    esac
    # Inspect the staged bytes. repo-add reads the first .PKGINFO and treats
    # its field names as shell variables. Reject duplicate or ambiguous input.
    [[ $(od -An -tx1 -N4 -- "$file") == ' 28 b5 2f fd' ]] || fail "expected a zstd package"
    bsdtar -tf "$file" | awk '/^(\.\/)?\.PKGINFO$/ {n++} END {exit n!=1}' ||
        fail "expected one .PKGINFO"
    bsdtar -xOqf "$file" .PKGINFO | awk -F ' = ' -v name="$name" -v version="$version" \
        -v parent="$parent" -v legacy="$legacy" '
        function reject(message) { print message > "/dev/stderr"; exit 1 }
        /^#/ || /^$/ {next}
        $1 !~ /^(pkgname|pkgbase|pkgver|pkgdesc|url|builddate|packager|size|arch|license|group|backup|xdata)$/ &&
            $1 !~ /^(depend|optdepend|makedepend|checkdepend|conflict|provides|replaces)$/ {bad=1}
        $1 ~ /^(pkgname|pkgver|arch|depend)$/ && (NF!=2 || $2 ~ /[[:space:]]|^$/) {bad=1}
        $1=="pkgname" {names++; package=$2}
        $1=="pkgver" {versions++; actual=$2}
        $1=="arch" {arches++; arch=$2}
        $1=="depend" && parent!="" {
            if ($2 ~ ("^" parent "([<>=]|$)")) {
                count++
                if ($2==parent "=" version || (legacy=="true" && $2==parent)) matched++
            }
        }
        END {
            if (bad) reject("malformed .PKGINFO")
            if (names!=1 || package!=name) reject("expected " name " in core, desktop, dolphin order")
            if (arches!=1 || arch!="x86_64") reject("expected x86_64 architecture")
            if (versions!=1 || actual!=version) reject("expected matching versions")
            if (parent!="" && (count!=1 || matched!=1))
                reject(name " must require exactly " parent "=" version)
        }'
}

# Require the complete tuple in the client-facing db. Never use an arbitrary
# filename from a descriptor to open a local file. Package signatures embedded
# by --include-sigs must match the detached copies served to existing clients.
check_db() {
    local db=$1 version=$2 name pkg digest sig entries
    entries=$(bsdtar -tf "$db")
    [[ $(grep -c '/desc$' <<< "$entries") == 3 ]] || fail "expected three database entries"
    for name in "${names[@]}"; do
        pkg=$name-$version-$suffix
        digest=$(sha256sum < "$dir/$pkg")
        sig=
        if [[ -f $dir/$pkg.sig ]]; then sig=$(base64 -w0 < "$dir/$pkg.sig"); fi
        bsdtar -xOqf "$db" "$name-$version/desc" |
            awk -v file="$pkg" -v name="$name" -v version="$version" -v sig="$sig" -v sha="${digest%% *}" '
                BEGIN { RS=""; FS="\n" }
                $1 ~ /^%(FILENAME|NAME|VERSION|ARCH|SHA256SUM|PGPSIG)%$/ {
                    if (NF!=2 || seen[$1]++) bad=1
                    value[$1]=$2
                }
                END {
                    exit !(!bad && value["%FILENAME%"]==file && value["%NAME%"]==name &&
                           value["%VERSION%"]==version && value["%ARCH%"]=="x86_64" &&
                           value["%SHA256SUM%"]==sha && value["%PGPSIG%"]==sig)
                }' || fail "$pkg does not match the repository database"
    done
}

retain() {
    local src=$1 dest=$dir/${1##*/}
    regular "$src"
    if [[ -e $dest ]]; then
        cmp -s -- "$src" "$dest" || fail "conflicting snapshot payload"
    else
        cp -- "$src" "$dest"
    fi
}

if [[ -n $key ]]; then
    [[ $key =~ ^[[:xdigit:]]{40}$ ]] || fail "expected full signing subkey fingerprint"
    [[ -d ${GNUPGHOME:-} ]] || fail "set GNUPGHOME to the operational signing home"
    # Check every primary, including ones unrelated to the requested subkey.
    gpg --no-options --batch --with-colons --with-subkey-fingerprint -K |
        awk -F: -v key="${key^^}" '
            $1=="sec" {if ($15!="#") primary=1; else stubs++; signing=0}
            $1=="ssb" {signing=($12 ~ /s/ && $15!="#")}
            $1=="fpr" && signing && $10==key {found++}
            END {
                if (primary) {print "primary secret key present: expected sec# stubs only" > "/dev/stderr"; exit 1}
                if (!stubs || found!=1) {print "missing signing subkey" > "/dev/stderr"; exit 1}
            }'
fi
sign() {
    gpg --no-options --batch --yes --digest-algo SHA512 --local-user "$key!" \
        --detach-sign --output "$1.sig" "$1"
}

for input in "$@"; do
    regular "$input"
    [[ $input == *.pkg.tar.zst ]] || fail "expected .pkg.tar.zst"
done
version=$(bsdtar -xOqf "$1" .PKGINFO | sed -n 's/^pkgver = //p')
check_version "$version"
mkdir -- "$root"
mkdir -- "$root/x86_64"
dir=$(realpath -e -- "$root/x86_64")
current=()
for name in "${names[@]}"; do
    pkg=$name-$version-$suffix
    cp -- "$1" "$dir/$pkg"
    check_package "$dir/$pkg" "$name" "$version"
    current+=("$pkg")
    shift
done

for snapshot in "${previous[@]}"; do
    old=$snapshot/x86_64
    [[ -d $old && ! -L $old ]] || fail "missing previous x86_64 directory"
    regular "$old/cirrove.db"
    regular "$old/cirrove.db.tar.gz"
    cmp -s -- "$old/cirrove.db" "$old/cirrove.db.tar.gz" || fail "previous database copies disagree"
    prior=$(bsdtar -tf "$old/cirrove.db" | sed -n 's|^cirrove-\([0-9][^/]*\)/desc$|\1|p')
    check_version "$prior"
    [[ $(vercmp "$prior" "$version") == -1 ]] || fail "previous snapshot must be strictly older"
    for name in "${names[@]}"; do
        pkg=$name-$prior-$suffix
        retain "$old/$pkg"
        if [[ -e $old/$pkg.sig || -L $old/$pkg.sig ]]; then retain "$old/$pkg.sig"; fi
    done
    check_db "$old/cirrove.db" "$prior"
    for name in "${names[@]}"; do check_package "$dir/$name-$prior-$suffix" "$name" "$prior"; done
done

if [[ -n $key ]]; then
    for pkg in "${current[@]}"; do sign "$dir/$pkg"; done
fi
# Explicit arguments keep retained versions out of both indexes. Normalize
# repo-add's wall clock and builder identity, and replace its symlink aliases.
(
    cd -- "$dir"
    repo-add --quiet --include-sigs cirrove.db.tar.gz "${current[@]}"
    for alias in cirrove.db cirrove.files; do
        rm -f -- "$alias"
        bsdtar -cf - --format ustar --uid 0 --gid 0 --uname root --gname root \
            --mtime @0 "@$alias.tar.gz" | gzip -n > "$alias"
        cp -- "$alias" "$alias.tar.gz"
    done
)
check_db "$dir/cirrove.db" "$version"
# repo-add --sign reads gpg.conf and can return success after a signing error.
if [[ -n $key ]]; then
    for alias in cirrove.db cirrove.files; do
        sign "$dir/$alias.tar.gz"
        cp -- "$dir/$alias.tar.gz.sig" "$dir/$alias.sig"
    done
fi
(cd -- "$dir" && sha256sum -- cirrove* > SHA256SUMS)
