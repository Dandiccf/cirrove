#!/usr/bin/env bash
# Exercise a local repository, two throwaway signing identities and an isolated APT
# client. Each phase can run separately when GnuPG and APT are on different hosts.
set -euo pipefail
export LC_ALL=C
scripts=$(cd "$(dirname "$0")" && pwd)

# Produce an older, empty pair for download tests only. Never install it.
old_pair() {
    local name dir
    for name in cirrove cirrove-desktop; do
        dir="$work/old-$name"
        mkdir -p "$dir/DEBIAN"
        cat > "$dir/DEBIAN/control" <<CONTROL
Package: $name
Version: 0.0.2-1
Architecture: amd64
Maintainer: Test <test@example.invalid>
Description: download fixture only
CONTROL
        if [[ $name == cirrove-desktop ]]; then
            echo 'Depends: cirrove (= 0.0.2-1)' >> "$dir/DEBIAN/control"
        fi
        dpkg-deb --root-owner-group --build "$dir" "$dir.deb"
    done
    "$scripts/stage-apt.sh" "$work/previous" "$work/old-cirrove.deb" "$work/old-cirrove-desktop.deb"
}

stage() {
    if "$scripts/stage-apt.sh" "$work/wrong-pair" "$1" "$1" > "$work/pair.log" 2>&1; then
        echo "accepted core package as desktop" >&2
        exit 1
    fi
    grep -F 'expected matching amd64 packages' "$work/pair.log" >/dev/null
    old_pair
    if "$scripts/stage-apt.sh" --previous "$work/previous" "$work/repeated" \
        "$work/old-cirrove.deb" "$work/old-cirrove-desktop.deb" > "$work/repeated.log" 2>&1; then
        echo "accepted previous snapshot as an upgrade to itself" >&2
        exit 1
    fi
    grep -F 'previous snapshot must have an older version' "$work/repeated.log" >/dev/null
    "$scripts/stage-apt.sh" --previous "$work/previous" "$work/repo" "$1" "$2"
    local index=main/binary-amd64 dist file digest
    for dist in "$work"/{previous,repo}/dists/noble; do
        grep -Fx 'Acquire-By-Hash: yes' "$dist/Release" >/dev/null
        for file in Packages Packages.gz; do
            digest=$(sha256sum "$dist/$index/$file")
            cmp "$dist/$index/$file" "$work/repo/dists/noble/$index/by-hash/SHA256/${digest%% *}"
        done
    done
    dpkg-deb -f "$1" Version > "$work/version"
}

sign_fixture() {
    # Never consult the user's signing keyring, even on a developer machine.
    export GNUPGHOME="$work/gnupg"
    mkdir -m 700 "$GNUPGHOME"
    trap 'gpgconf --homedir "$GNUPGHOME" --kill gpg-agent' EXIT
    local dist signer snapshot
    for snapshot in previous repo; do
        dist=$work/$snapshot/dists/noble
        signer=$snapshot@example.invalid
        gpg --no-options --batch --pinentry-mode loopback --passphrase '' \
            --quick-generate-key "Cirrove local APT test <$signer>" ed25519 sign 1d
        gpg --no-options --batch --local-user "$signer" --clearsign \
            --output "$dist/InRelease" "$dist/Release"
    done
    # Same indexes and successor as the positive control. Change only the
    # metadata dates, without changing the host or client clock.
    dist=$work/stale/dists/noble
    mkdir -p "$dist"
    ln -s "$work/repo/dists/noble/main" "$dist/main"
    local release=$work/repo/dists/noble/Release issued expires
    issued=$(date -d "$(sed -n 's/^Date: //p' "$release")" +%s)
    expires=$(date -d "$(sed -n 's/^Valid-Until: //p' "$release")" +%s)
    [[ $((expires - issued)) == 604800 ]]
    sed -e "s/^Date: .*/Date: $(date -Ru -d "@$((issued - 8 * 86400))")/" \
        -e "s/^Valid-Until: .*/Valid-Until: $(date -Ru -d "@$((expires - 8 * 86400))")/" \
        "$release" > "$dist/Release"
    gpg --no-options --batch --local-user repo@example.invalid --clearsign \
        --output "$dist/InRelease" "$dist/Release"
    gpg --no-options --batch --export previous@example.invalid > "$work/fixture.gpg"
    gpg --no-options --batch --export repo@example.invalid > "$work/successor.gpg"
    [[ -s $work/fixture.gpg && -s $work/successor.gpg ]]
    cat "$work/fixture.gpg" "$work/successor.gpg" > "$work/overlap.gpg"
}

expect_untrusted() {
    local log=$1
    if apt-get update > "$log" 2>&1; then
        echo "accepted a snapshot from a signer outside the client's keyring" >&2
        exit 1
    fi
    grep -F 'NO_PUBKEY' "$log" >/dev/null || {
        echo "expected a missing signing key diagnostic" >&2
        exit 1
    }
}

check_client() {
    local client=$work/$1 name candidate version policy
    # The test expects a new work directory, never reuse an earlier client.
    mkdir "$client"
    mkdir -p "$client/lists/partial" "$client/archives/partial" "$client/downloads" "$client/empty"
    # Only the isolated status file describes an installed version.
    for name in cirrove cirrove-desktop; do
        cat >> "$client/status" <<STATUS
Package: $name
Status: install ok installed
Architecture: amd64
Version: 0.0.1-1
Description: old test version
Maintainer: Test <test@example.invalid>

STATUS
    done
    local endpoint=$work/repo keyring=$client/trusted.gpg
    case $1 in
        signed) cp "$work/fixture.gpg" "$keyring" ;;
        overlap) endpoint=$work/previous; cp "$work/overlap.gpg" "$keyring" ;;
        expired) endpoint=$work/stale; cp "$work/successor.gpg" "$keyring" ;;
        retired) endpoint=$work/previous; cp "$work/successor.gpg" "$keyring" ;;
        successor) cp "$work/successor.gpg" "$keyring" ;;
    esac
    if [[ $1 == signed ]]; then
        endpoint=$work/current
        # Simulate the switch between fetching InRelease and fetching the
        # index. Only the NEW snapshot's by-hash files are reachable.
        local view=$work/mixed/dists/noble
        mkdir -p "$view/main/binary-amd64"
        cp "$work/previous/dists/noble/InRelease" "$view/InRelease"
        ln -s "$work/repo/dists/noble/main/binary-amd64/by-hash" "$view/main/binary-amd64/by-hash"
        ln -s mixed "$endpoint"
    fi
    printf 'deb [arch=amd64 signed-by=%s] file:%s noble main\n' \
        "$keyring" "$endpoint" > "$client/fixture.list"
    # Set these before APT reads host configuration or package manager hooks.
    export APT_CONFIG="$client/apt.conf"
    cat > "$APT_CONFIG" <<CONFIG
Dir::Etc::parts "$client/empty";
Dir::Etc::main "-";
Dir::Etc::sourcelist "$client/fixture.list";
Dir::Etc::sourceparts "$client/empty";
Dir::State "$client";
Dir::State::status "$client/status";
Dir::Cache "$client";
Dir::Log "$client";
Acquire::Languages "none";
APT::Update::Error-Mode "any";
CONFIG
    cd "$client/downloads"
    if [[ $1 == unsigned ]]; then
        if apt-get update > "$client/update.log" 2>&1; then
            echo "unexpected acceptance of unsigned repository" >&2
            exit 1
        fi
        grep -F 'is not signed' "$client/update.log"
        return
    fi
    if [[ $1 == expired ]]; then
        if apt-get update > "$client/update.log" 2>&1; then
            echo "expected rejection of expired metadata" >&2
            exit 1
        fi
        grep -F 'is expired' "$client/update.log" >/dev/null
        echo "APT rejected expired metadata signed by the successor"
        return
    fi
    if [[ $1 == retired ]]; then
        expect_untrusted "$client/update.log"
        echo "A fresh successor-only client rejected the retired signer"
        return
    fi
    if [[ $1 == successor || $1 == overlap ]]; then
        apt-get update
        version=$(cat "$work/version")
        if [[ $1 == overlap ]]; then version=0.0.2-1; fi
        for name in cirrove cirrove-desktop; do
            policy=$(apt-cache policy "$name")
            [[ $(awk '/Candidate:/ {print $2}' <<<"$policy") == "$version" ]]
        done
        echo "Fresh $1 client selected both candidates ($version)"
        return
    fi
    # Cache the previous index, then replace only our fixture's symlink.
    apt-get update
    grep -F 'Candidate: 0.0.2-1' < <(apt-cache policy cirrove)
    echo "APT retrieved the previous signed index by hash from the new snapshot"
    ln -s repo "$work/next"
    mv -Tf "$work/next" "$endpoint"
    mkdir old
    (
        cd old
        for name in cirrove cirrove-desktop; do
            apt-get download "$name=0.0.2-1"
            cmp "${name}_"*.deb "$work/old-$name.deb"
        done
    )
    echo "APT retrieved both previous packages after the snapshot switch"
    expect_untrusted "$client/old-only.log"
    for name in cirrove cirrove-desktop; do
        policy=$(apt-cache policy "$name")
        [[ $(awk '/Candidate:/ {print $2}' <<<"$policy") == 0.0.2-1 ]]
    done
    echo "Old-only client rejected the successor and retained previous candidates"
    cp "$work/overlap.gpg" "$keyring"
    apt-get update
    version=$(cat "$work/version")
    for name in cirrove cirrove-desktop; do
        policy=$(apt-cache policy "$name")
        grep -F 'Installed: 0.0.1-1' <<<"$policy"
        candidate=$(echo "$policy" | awk '/Candidate:/ {print $2}')
        [[ $candidate == "$version" ]]
        apt-get download "$name=$version"
        cmp "${name}_"*.deb "$work/repo/pool/main/c/cirrove/${name}_${version}_amd64.deb"
    done
    echo "APT verified both upgrade candidates and downloads ($version)"
}

check_transition() {
    (check_client overlap)
    (check_client signed)
    (check_client successor)
    (check_client retired)
    (check_client expired)
}

phase=${1:?expected all, stage, unsigned, sign or check}
work=$(realpath "${2:?expected an empty private test directory}")
[[ -d $work && $work != *[[:space:]]* ]]
case $phase in
    all) stage "$3" "$4"; (check_client unsigned); sign_fixture; check_transition ;;
    stage) stage "$3" "$4" ;;
    sign) sign_fixture ;;
    unsigned) check_client unsigned ;;
    check) check_transition ;;
    *) exit 2 ;;
esac
