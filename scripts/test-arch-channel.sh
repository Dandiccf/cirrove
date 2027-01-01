#!/usr/bin/env bash
# scripts/test-arch-channel.sh [CORE DESKTOP DOLPHIN] (optional 0.9.3-1 files)
# Use only the cached Arch image. Mount optional release inputs read-only and
# never install them. Every key, package database and install root is disposable.
set -euo pipefail
export LC_ALL=C TMPDIR=/var/tmp
unset CDPATH
scripts=$(cd "$(dirname "$0")" && pwd)
if [[ ${1:-} != --inside ]]; then
    if (( $# != 0 && $# != 3 )); then
        echo "usage: $0 [CORE.pkg.tar.zst DESKTOP.pkg.tar.zst DOLPHIN.pkg.tar.zst]" >&2
        exit 2
    fi
    mounts=()
    inputs=()
    for path in "$@"; do
        [[ -f $path && ! -L $path && $path == *.pkg.tar.zst ]]
        file=/input/${#inputs[@]}.pkg.tar.zst
        mounts+=(-v "$(realpath -e -- "$path"):$file:ro")
        inputs+=("$file")
    done
    exec podman run --rm --pull=never --network=none \
        -v "$scripts/stage-arch-repo.sh:/stage:ro" -v "$scripts/test-arch-channel.sh:/test:ro" \
        "${mounts[@]}" docker.io/library/archlinux:base-devel bash /test --inside "${inputs[@]}"
fi
shift
[[ -f /run/.containerenv && $0 == /test && $EUID == 0 ]]
work=$(mktemp -d /var/tmp/cirrove-arch.XXXXXXXX)
cd "$work"
names=(cirrove cirrove-desktop cirrove-dolphin)
suffix=x86_64.pkg.tar.zst
stage() { bash /stage "$@"; }
fail() { echo "$*" >&2; exit 1; }

# Each rejection must fail for the intended reason. A missing command, broken
# HTTP connection or missing dependency must never satisfy a rejection test.
reject() {
    local label=$1 diagnostic=$2
    shift 2
    if "$@" > "$work/$label.log" 2>&1; then
        fail "unexpectedly accepted $label"
    fi
    grep -Ei -- "$diagnostic" "$work/$label.log" >/dev/null || {
        cat "$work/$label.log" >&2
        fail "wrong failure for $label (expected $diagnostic)"
    }
    echo "Rejected $label"
}

fixture() {
    local path=$1 name=$2 version=$3 arch=$4 dep
    shift 4
    mkdir -p fixture/usr/share/cirrove-test
    printf '%s\n' "$version" > "fixture/usr/share/cirrove-test/$name"
    {
        printf 'pkgname = %s\npkgver = %s\narch = %s\n' "$name" "$version" "$arch"
        printf 'pkgdesc = Cirrove local channel test\nsize = 8\nbuilddate = 1700000000\n'
        for dep in "$@"; do printf 'depend = %s\n' "$dep"; done
    } > fixture/.PKGINFO
    bsdtar --zstd -cf "$path" --mtime @1700000000 -C fixture .PKGINFO "usr/share/cirrove-test/$name"
}

triple() {
    local dir=$1 v=$2
    mkdir "$dir"
    fixture "$dir/core.pkg.tar.zst" cirrove "$v" x86_64
    fixture "$dir/desktop.pkg.tar.zst" cirrove-desktop "$v" x86_64 "cirrove=$v"
    fixture "$dir/dolphin.pkg.tar.zst" cirrove-dolphin "$v" x86_64 "cirrove-desktop=$v"
}

triple one 0.0.1-1
triple two 0.0.2-1
triple three 0.0.3-1
triple dev 0.0.3dev.r42.gabcd-1
one=(one/{core,desktop,dolphin}.pkg.tar.zst)
two=(two/{core,desktop,dolphin}.pkg.tar.zst)
three=(three/{core,desktop,dolphin}.pkg.tar.zst)
dev=(dev/{core,desktop,dolphin}.pkg.tar.zst)
sha256sum "${one[@]}" "${two[@]}" > inputs.sha256

reject order 'expected cirrove ' stage order "${one[1]}" "${one[0]}" "${one[2]}"
reject mixed 'matching versions' stage mixed "${one[0]}" "${two[1]}" "${one[2]}"
reject incomplete 'usage:' stage incomplete "${one[@]:0:2}"
bad=bad.pkg.tar.zst
fixture "$bad" cirrove-debug 0.0.1-1 x86_64
reject debug 'expected cirrove ' stage debug "$bad" "${one[@]:1}"
fixture "$bad" cirrove 0.0.1-1 aarch64
reject arch 'expected x86_64' stage arch "$bad" "${one[@]:1}"
fixture "$bad" cirrove 1:0.0.1-1 x86_64
reject epoch 'epoch' stage --allow-prerelease epoch "$bad" "${one[@]:1}"
fixture "$bad" cirrove '0.0.1/other-1' x86_64
reject unsafe 'invalid version' stage --allow-prerelease unsafe "$bad" "${one[@]:1}"
fixture "$bad" cirrove 0.0.1-1 x86_64
echo 'pkgname = cirrove' >> fixture/.PKGINFO
bsdtar --zstd -cf "$bad" -C fixture .PKGINFO
reject repeated-name 'expected cirrove ' stage repeated-name "$bad" "${one[@]:1}"
ln -s "${one[0]}" link.pkg.tar.zst
reject symlink 'regular file' stage symlink link.pkg.tar.zst "${one[@]:1}"
reject missing 'regular file' stage missing absent.pkg.tar.zst "${one[@]:1}"
reject prerelease 'regular release' stage prerelease "${dev[@]}"
stage --allow-prerelease prerelease-ok "${dev[@]}"
mkdir existing
echo preserved > existing/marker
reject existing 'File exists' stage existing "${one[@]}"
[[ $(cat existing/marker) == preserved ]]

legacy=--allow-unpinned-legacy-depends
for i in 1 2; do
    name=${names[i]}
    dep=${names[i-1]}
    tuple=("${one[@]}")
    tuple[i]=$bad
    diagnostic="$name must require"
    fixture "$bad" "$name" 0.0.1-1 x86_64 "$dep"
    reject "bare-$i" "$diagnostic" stage "bare-$i" "${tuple[@]}"
    cp "$bad" "legacy-$i.pkg.tar.zst"
    for policy in strict legacy; do
        options=()
        if [[ $policy == legacy ]]; then options+=("$legacy"); fi
        label=$policy-$i
        fixture "$bad" "$name" 0.0.1-1 x86_64 "$dep-extra"
        reject "missing-$label" "$diagnostic" stage "${options[@]}" "missing-$label" "${tuple[@]}"
        fixture "$bad" "$name" 0.0.1-1 x86_64 "$dep=0.0.2-1"
        reject "wrong-$label" "$diagnostic" stage "${options[@]}" "wrong-$label" "${tuple[@]}"
        fixture "$bad" "$name" 0.0.1-1 x86_64 "$dep=0.0.1-1" "$dep>=0.0.1"
        reject "conflict-$label" "$diagnostic" stage "${options[@]}" "conflict-$label" "${tuple[@]}"
    done
done
stage "$legacy" legacy "${one[0]}" legacy-{1,2}.pkg.tar.zst
reject mixed-legacy 'matching versions' stage "$legacy" mixed-legacy "${two[0]}" legacy-{1,2}.pkg.tar.zst
stage "$legacy" --previous legacy transition "${two[@]}"

stage unsigned "${one[@]}"
stage repeat "${one[@]}"
diff -r unsigned repeat
[[ -z $(find unsigned -name '*.sig' -print) ]]
reject equal 'strictly older' stage --previous unsigned equal "${one[@]}"
stage later "${two[@]}"
reject newer 'strictly older' stage --previous later newer "${one[@]}"
# Lexicographic order would reject this valid upgrade.
triple ten 0.0.10-1
stage --previous later numeric ten/{core,desktop,dolphin}.pkg.tar.zst
cp -R unsigned corrupt
bsdtar -cf - --mtime @0 "@${one[0]}" | zstd -q > "corrupt/x86_64/cirrove-0.0.1-1-$suffix"
reject modified-previous 'does not match' stage --previous corrupt modified-previous "${two[@]}"
cp later/x86_64/cirrove.db corrupt/x86_64/cirrove.db
reject swapped-db 'copies disagree' stage --previous corrupt swapped-db "${three[@]}"
cp -R unsigned linked
ln -sf "$work/${one[0]}" "linked/x86_64/cirrove-0.0.1-1-$suffix"
reject linked-previous 'regular file' stage --previous linked linked-previous "${two[@]}"

# Offline certification-only primary and a separate operational signing home.
declare -A master sub
for id in first next; do
    offline=$work/$id-master
    signer=$work/$id-signer
    mkdir -m700 "$offline" "$signer"
    keygen=(gpg --no-options --homedir "$offline" --batch --pinentry-mode loopback --passphrase '')
    "${keygen[@]}" --quick-generate-key "Cirrove test <$id@example.invalid>" ed25519 cert 3y
    master[$id]=$("${keygen[@]}" --with-colons -K | awk -F: '$1=="fpr" {print $10}')
    "${keygen[@]}" --quick-add-key "${master[$id]}" ed25519 sign 365d
    sub[$id]=$("${keygen[@]}" --with-colons -K | awk -F: '$1=="fpr" && ++n==2 {print $10}')
    "${keygen[@]}" --export "${master[$id]}" > "$id.gpg"
    "${keygen[@]}" --export-secret-subkeys "${sub[$id]}!" |
        gpg --no-options --batch --homedir "$signer" --import
    gpg --no-options --batch --homedir "$signer" --with-colons -K |
        awk -F: '$1=="sec" && $15=="#" {stub++} $1=="ssb" && $15=="+" {secret++}
                 END {exit !(stub==1 && secret==1)}'
    # repo-add --sign would honor this setting. Staging must ignore it.
    echo 'digest-algo SHA256' > "$signer/gpg.conf"
done
GNUPGHOME=$work/first-master reject primary 'primary secret key' stage --sign-key "${sub[first]}" primary "${one[@]}"
# Even a different master in the same home violates the offline custody rule.
gpg --no-options --batch --homedir "$work/next-master" --export-secret-subkeys "${sub[next]}!" |
    gpg --no-options --batch --homedir "$work/first-master" --import
GNUPGHOME=$work/first-master reject unrelated-primary 'primary secret key' stage --sign-key "${sub[next]}" unrelated-primary "${one[@]}"
GNUPGHOME=$work/first-signer reject wrong-key 'signing subkey' stage --sign-key "${master[first]}" wrong-key "${one[@]}"
GNUPGHOME=$work/first-signer reject short-key 'full signing subkey' stage --sign-key "${sub[first]: -16}" short-key "${one[@]}"

signed_stage() {
    local id=$1
    shift
    GNUPGHOME=$work/$id-signer stage --sign-key "${sub[$id]}" "$@"
}
signed_stage first previous "${one[@]}"
signed_stage next --previous previous current "${two[@]}"
signed_stage next --previous previous --previous current multiple "${three[@]}"
sha256sum --quiet -c inputs.sha256

check_repo() (
    local dir=$1 id=$2 version=$3 file alias
    cd "$dir/x86_64"
    [[ -z $(find . -mindepth 1 ! -type f -print) ]]
    sha256sum -- cirrove* | cmp - SHA256SUMS
    for alias in cirrove.db cirrove.files; do
        cmp "$alias" "$alias.tar.gz"
        cmp "$alias.sig" "$alias.tar.gz.sig"
        diff -u <(printf '%s\n' "${names[@]/%/-$version/desc}" | sort) \
            <(bsdtar -tf "$alias" | grep '/desc$' | sort)
    done
    for file in cirrove.{db,files} *-"$version"-"$suffix"; do
        gpg --no-options --batch --homedir "$work/$id-signer" --status-fd 1 \
            --verify "$file.sig" "$file" 2>/dev/null |
            awk -v key="${sub[$id]}" '$2=="VALIDSIG" && $3==key && $10==10 {ok++} END {exit ok!=1}'
    done
)
check_repo previous first 0.0.1-1
check_repo current next 0.0.2-1
check_repo multiple next 0.0.3-1
for path in previous/x86_64/*.pkg.tar.zst{,.sig}; do
    cmp "$path" "current/x86_64/${path##*/}"
done
for path in current/x86_64/*.pkg.tar.zst{,.sig}; do
    cmp "$path" "multiple/x86_64/${path##*/}"
done
cp -R previous badsig
echo altered >> "badsig/x86_64/cirrove-0.0.1-1-$suffix.sig"
reject modified-signature 'does not match' stage --previous badsig modified-signature "${two[@]}"
if (( $# )); then
    reject legacy-release 'cirrove-desktop must require' stage strict-release "$@"
    signed_stage next "$legacy" release "$@"
    check_repo release next 0.9.3-1
fi
echo 'Staging and signature checks passed'

# Serve a single switchable URL. Make the first Last-Modified unambiguously
# older so a normal -Syu (not a forced refresh) sees the switch even on fast CI.
touch -d @1600000000 previous/x86_64/cirrove.db{,.sig}
mkdir public
publish() { ln -sfn "$work/$1/x86_64" public/x86_64; }
publish previous
server=http://127.0.0.1:8080
python3 -m http.server 8080 --bind 127.0.0.1 --directory public > http.log 2>&1 &
http_pid=$!
trap 'kill "$http_pid" 2>/dev/null || true' EXIT
curl -fs --retry 5 --retry-connrefused --retry-delay 1 "$server/x86_64/cirrove.db" |
    cmp - previous/x86_64/cirrove.db

# Import both public certificates so untrusted-key negatives test local trust,
# without prompting for an unknown key or attempting a keyserver lookup.
init_keys() {
    local ring=$work/$1 signer=$2
    pacman-key --gpgdir "$ring" --init
    pacman-key --gpgdir "$ring" --add first.gpg next.gpg
    pacman-key --gpgdir "$ring" --lsign-key "${master[$signer]}"
}
init_keys old-ring first
init_keys new-ring next

client() {
    local base=$work/$1 ring=$2
    mkdir -p "$base"/{root,db,cache}
    cat > "$base/pacman.conf" <<CONFIG
[options]
Architecture = x86_64
RootDir = $base/root
DBPath = $base/db
CacheDir = $base/cache
LogFile = $base/pacman.log
GPGDir = $work/$ring
SigLevel = Required
[cirrove]
Server = $server/\$arch
CONFIG
}

pm() {
    local conf=$work/$1/pacman.conf
    shift
    pacman --config "$conf" --noconfirm "$@"
}

installed() {
    local name
    for name in "${names[@]}"; do
        [[ $(pm "$1" -Q "$name") == "$name $2" ]]
        [[ $(cat "$1/root/usr/share/cirrove-test/$name") == "$2" ]]
    done
    echo "$1 installed all three packages ($2)"
}

downloaded() {
    local name file
    for name in "${names[@]}"; do
        file=$name-$2-$suffix
        cmp "$1/cache/$file" "public/x86_64/$file"
    done
    echo "$1 downloaded and verified all three packages ($2)"
}

# Prime two independent clients before publication. Leave the second cache empty.
client upgrade old-ring
client inflight old-ring
pm upgrade -Sy
pm upgrade -Fy
pm upgrade -S "${names[@]}"
installed upgrade 0.0.1-1
pm inflight -Sy
publish current
pm inflight -Sw "${names[@]}"
downloaded inflight 0.0.1-1

client untrusted old-ring
reject untrusted-db 'unknown trust' pm untrusted -Sy
pacman-key --gpgdir "$work/old-ring" --lsign-key "${master[next]}"
pm upgrade -Syu
installed upgrade 0.0.2-1
client successor new-ring
pm successor -Sy
pm successor -Sw "${names[@]}"
downloaded successor 0.0.2-1
publish previous
client retired new-ring
reject retired-db 'unknown trust' pm retired -Sy

# Mutate one served file at a time, keeping a valid signed package set behind
# the unsigned database and exactly the same bytes in both DB copies on input.
cp -R current no-signature
unlink no-signature/x86_64/cirrove.db.sig
publish no-signature
client unsigned-db new-ring
reject unsigned-db 'missing required signature|signature.*missing|cirrove.db.sig.*404' pm unsigned-db -Sy

# Isolate package signature policy from the signed database and SHA-256 checks.
gpg --no-options --batch --homedir "$work/next-signer" --local-user "${sub[next]}!" \
    --detach-sign unsigned/x86_64/cirrove.db
publish unsigned
client unsigned-pkg new-ring
pm unsigned-pkg -Sy
reject unsigned-pkg 'missing required signature|signature.*missing|pkg.tar.zst.sig.*404' pm unsigned-pkg -S "${names[@]}"

cp -R current altered-db
# Change only gzip MTIME. The archive still decompresses to the same entries.
printf '\001' | dd of=altered-db/x86_64/cirrove.db bs=1 seek=4 conv=notrunc status=none
gzip -dc altered-db/x86_64/cirrove.db | cmp - <(gzip -dc current/x86_64/cirrove.db)
publish altered-db
client damaged-db new-ring
reject damaged-db 'invalid or corrupted database .*PGP signature|bad signature' pm damaged-db -Sy

cp -R current altered-pkg
file=altered-pkg/x86_64/cirrove-0.0.2-1-$suffix
# Repack valid contents so the package still parses but its signature fails.
bsdtar -cf - --mtime @0 "@${two[0]}" | zstd -q > "$file"
publish altered-pkg
client damaged-pkg new-ring
pm damaged-pkg -Sy
reject damaged-pkg 'invalid or corrupted package .*PGP signature|invalid signature' pm damaged-pkg -S "${names[@]}"

if (( $# )); then
    publish release
    client real new-ring
    pm real -Sy
    # The base image lacks the desktop dependencies. Download only, retaining
    # mandatory DB and package signature checks, and compare to the inputs.
    pm real -Swdd "${names[@]}"
    downloaded real 0.9.3-1
    for name in "${names[@]}"; do
        cmp "$1" "real/cache/$name-0.9.3-1-$suffix"
        shift
    done
fi
echo 'Offline Ed25519 Pacman channel checks passed'
