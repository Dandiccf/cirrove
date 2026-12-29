# Signed APT and Fedora COPR publication plan

> [!NOTE]
> **Live channels deployed and validated on 27 December 2026.**
> Both the signed Ubuntu 24.04 APT repository
> (`https://dandiccf.github.io/cirrove-apt`, master fingerprint
> `D97F2D9EBE1D724CD4594B5A39DF0708C1C8EFCE`) and the offline Fedora COPR
> repository (`https://copr.fedorainfracloud.org/coprs/dandiccf/cirrove/`,
> signing fingerprint `92E2FAA906BDE3EDEA800BD7D97F3B384DE2E8C2`,
> `fedora-43-x86_64` and `fedora-44-x86_64`, `--enable-net off`) are live and
> verified across `0.5.1-1` (`N-1`) and `0.6.0-1` (`N`). Full pre-registered
> clean-VM upgrade, pending-edit, rollback and uninstall evidence is recorded in
> [apt-and-copr-live-channels-2026-12-27.md](benchmarks/apt-and-copr-live-channels-2026-12-27.md).
> CI-attested packages also remain published on GitHub Releases
> ([distribution.md](distribution.md), [release-procedure.md](release-procedure.md)).

This runbook provides copy-paste-ready procedures to take Cirrove's validated
local packaging scripts — [scripts/stage-apt.sh](../scripts/stage-apt.sh),
[scripts/test-apt-channel.sh](../scripts/test-apt-channel.sh),
[scripts/build-rpm-package.sh](../scripts/build-rpm-package.sh)
(`--offline-srpm`), [scripts/rpm-source-inventory.py](../scripts/rpm-source-inventory.py)
and [packaging/rpm/cirrove.spec](../packaging/rpm/cirrove.spec) — into
production public update channels (`81/83 -> 83/83` once the two remaining
Milestone 4 live Microsoft trials in
[product-milestones.md](product-milestones.md#4-complete-onedrive-coverage)
also close).

## Contents

1. [Shared release boundaries and provenance rules](#1-shared-release-boundaries-and-provenance-rules)
2. [Signed APT channel for Ubuntu 24.04](#2-signed-apt-channel-for-ubuntu-2404)
   - [OpenPGP key hierarchy and offline custody](#21-openpgp-key-hierarchy-and-offline-custody)
   - [Staging, clearsigning `InRelease` and static HTTPS publication](#22-staging-clearsigning-inrelease-and-static-https-publication)
   - [Seven-day `Valid-Until` metadata refresh automation](#23-seven-day-valid-until-metadata-refresh-automation)
   - [Ubuntu 24.04 client configuration with `Signed-By`](#24-ubuntu-2404-client-configuration-with-signed-by)
   - [Signing key rotation and emergency revocation](#25-signing-key-rotation-and-emergency-revocation)
   - [Ubuntu 24.04 clean-VM upgrade and rollback acceptance checklist](#26-ubuntu-2404-clean-vm-upgrade-and-rollback-acceptance-checklist)
3. [Fedora COPR channel](#3-fedora-copr-channel)
   - [Resolving the Rust 1.98 toolchain floor on Fedora 42 and 44 chroots](#31-resolving-the-rust-198-toolchain-floor-on-fedora-42-and-44-chroots)
   - [Public SRPM OAuth build-input boundary](#32-public-srpm-oauth-build-input-boundary)
   - [Reviewing the 15 notice-less out-of-build-tree crates and prebuilt blobs](#33-reviewing-the-15-notice-less-out-of-build-tree-crates-and-prebuilt-blobs)
   - [Optional offline vendor tarball pruning](#34-optional-offline-vendor-tarball-pruning)
   - [COPR project creation and offline SRPM submission](#35-copr-project-creation-and-offline-srpm-submission)
   - [Fedora SELinux-Enforcing COPR acceptance checklist](#36-fedora-selinux-enforcing-copr-acceptance-checklist)
4. [Closing the two Milestone 6 checkboxes](#4-closing-the-two-milestone-6-checkboxes)

---

## 1. Shared release boundaries and provenance rules

- **Architecture and platform scope:** Publish `x86_64` (`amd64` on Ubuntu)
  only, matching the validated platform matrix in
  [distribution.md](distribution.md#supported-versions). Do not enable untested
  architectures (`aarch64`, `i686`) or older distributions lacking GTK 4.14 and
  libadwaita 1.5 (such as Debian 12 `bookworm` for `cirrove-desktop`).
- **Supported-version retention (`N` and `N-1`):** Cirrove supports the latest
  regular release `N` and the one immediately preceding it `N-1` for one release
  cycle ([distribution.md](distribution.md#supported-versions)). Both channels
  must retain `N-1` packages across a release cutover so in-flight updates and
  tested rollbacks remain downloadable.
- **No prereleases on regular channels:** Canary snapshots (`0.x.y~dev...`)
  must never be staged into the production `noble` suite or production COPR
  project.
- **Interaction with built-in updates (`cirrove update`):** The desktop window's
  **Check for updates** action ([user-guide.md](user-guide.md#installing))
  queries GitHub Releases, verifies SHA-256 digests, and invokes `sudo apt
  install` or `sudo dnf install` on downloaded `.deb`/`.rpm` files. Because the
  APT channel stages the exact CI-built `.deb` files and COPR builds the exact
  tagged `Version` and `Release` (`1%{?dist}`), package names and versions align
  cleanly across manual updates and `apt upgrade` / `dnf upgrade`.
- **User-service restart contract:** As measured in
  [upgrade-and-rollback.json](benchmarks/upgrade-and-rollback.json), neither
  `dpkg` nor `rpm` restarts per-user `systemd --user` processes from root
  maintainer scripts (and package scripts must never touch a logged-in user's
  home directory or session D-Bus). Users and acceptance checks must run
  `systemctl --user daemon-reload && systemctl --user restart cirroved.service`
  (or log out and back in, which also restarts `cirrove-tray`) after upgrading.

---

## 2. Signed APT channel for Ubuntu 24.04

Ubuntu 24.04 LTS builds `cirrove` (daemon, CLI, user systemd unit) and
`cirrove-desktop` (GTK4 window, StatusNotifierItem tray, desktop entries, icons,
AppStream metainfo, Nautilus extension) from
[packaging/debian/control](../packaging/debian/control). Ubuntu 24.04 omits
`cirrove-dolphin` because Ubuntu 24.04 provides no KF6 KIO development packages.
[scripts/stage-apt.sh](../scripts/stage-apt.sh) enforces that both `amd64`
packages carry identical epoch-free versions and that `cirrove-desktop` declares
`Depends: cirrove (= <version>)`.

### 2.1 OpenPGP key hierarchy and offline custody

Never sign production APT metadata with a key residing in a daily development
`~/.gnupg` directory, and never publish the disposable `example.invalid` test
keys created by [scripts/test-apt-channel.sh](../scripts/test-apt-channel.sh).

Use a two-tier Ed25519 OpenPGP hierarchy:

1. **Offline Master Identity (`[SC]`, `ed25519`, 3-year validity, air-gapped):**
   Certifies identity and mints/revokes subkeys. Stored solely on two redundant
   LUKS-encrypted offline USB drives alongside a pre-generated revocation
   certificate stored on separate physical media.
2. **Operational Archive Signing Subkey (`[S]`, `ed25519`, 365-day validity):**
   Signs `dists/noble/InRelease` and `dists/noble/Release.gpg`. Exported via
   `--export-secret-subkeys` so the operational keyring contains only a `sec#`
   primary stub (no master secret material), and held either on a dedicated
   hardware token (YubiKey OpenPGP slot) or in a GitHub Actions Environment
   secret (`APT_SIGNING_SUBKEY_ASC` + passphrase) gated by required maintainer
   review and restricted to the `main`/release workflow.

Run the one-time ceremony on an offline Linux workstation with a private tmpfs
or encrypted working directory:

```bash
set -euo pipefail
umask 077

export MASTER_GNUPGHOME="/run/user/$(id -u)/cirrove-apt-master-gpg"
export SIGNER_GNUPGHOME="/run/user/$(id -u)/cirrove-apt-signer-gpg"
export OUT_DIR="/run/user/$(id -u)/cirrove-apt-keys-out"
mkdir -p "$MASTER_GNUPGHOME" "$SIGNER_GNUPGHOME" "$OUT_DIR"

# 1. Generate the offline Ed25519 Certify-only master key (prompts for strong passphrase).
gpg --homedir "$MASTER_GNUPGHOME" --no-options --full-generate-key <<'EOF'
Key-Type: eddsa
Key-Curve: ed25519
Key-Usage: cert
Name-Real: Cirrove APT Archive
Name-Email: packages@cirrove.org
Expire-Date: 3y
%commit
EOF

MASTER_FPR=$(gpg --homedir "$MASTER_GNUPGHOME" --no-options --with-colons \
  --list-keys "packages@cirrove.org" | awk -F: '$1 == "fpr" { print $10; exit }')
echo "Master fingerprint: $MASTER_FPR"

# 2. Pre-generate and archive the emergency master revocation certificate.
gpg --homedir "$MASTER_GNUPGHOME" --no-options --output \
  "$OUT_DIR/cirrove-apt-master-revocation.asc" --gen-revoke "$MASTER_FPR"

# 3. Add a 365-day Ed25519 signing subkey (rotate at month 9-10).
gpg --homedir "$MASTER_GNUPGHOME" --no-options \
  --quick-add-key "$MASTER_FPR" ed25519 sign 365d

SUBKEY_FPR=$(gpg --homedir "$MASTER_GNUPGHOME" --no-options --with-colons \
  --list-keys "$MASTER_FPR" | awk -F: '$1 == "sub" { sub_seen=1 } sub_seen && $1 == "fpr" { print $10; exit }')
echo "Signing subkey fingerprint: $SUBKEY_FPR"

# 4. Export public keyring in binary OpenPGP format for /usr/share/keyrings/
#    and ASCII-armored copy for human inspection and release notes.
gpg --homedir "$MASTER_GNUPGHOME" --no-options --export "$MASTER_FPR" \
  > "$OUT_DIR/cirrove-archive-keyring.gpg"
gpg --homedir "$MASTER_GNUPGHOME" --no-options --armor --export "$MASTER_FPR" \
  > "$OUT_DIR/cirrove-archive-keyring.asc"

# 5. Export ONLY the signing subkey into the operational signer keyring and
#    verify `sec#` (proving the primary secret key is absent).
gpg --homedir "$MASTER_GNUPGHOME" --no-options \
  --export-secret-subkeys "${SUBKEY_FPR}!" \
  | gpg --homedir "$SIGNER_GNUPGHOME" --no-options --import

gpg --homedir "$SIGNER_GNUPGHOME" --no-options -K
# REQUIRED OUTPUT CHECK: line must read `sec#  ed25519/...` (hash `#` present)
# and `ssb   ed25519/...` for the signing subkey.
gpg --homedir "$SIGNER_GNUPGHOME" --no-options --with-colons -K "$MASTER_FPR" \
  | awk -F: '$1 == "sec" { if ($15 != "#") { print "FATAL: primary secret key present!"; exit 1 } }'
```

Copy `$MASTER_GNUPGHOME` to the encrypted cold USB media, copy
`cirrove-apt-master-revocation.asc` to separate offline media, transfer
`$SIGNER_GNUPGHOME` (or move the subkey onto a YubiKey via `keytocard`) to the
signing host, and wipe `/run/user/$(id -u)/cirrove-apt-*`.

### 2.2 Staging, clearsigning `InRelease` and static HTTPS publication

Always stage the exact `.deb` artifacts built and attested by `.github/workflows/ci.yml`
(`deb-package` job on `refs/heads/main`), never an unattested local rebuild:
CI injects `CIRROVE_GOOGLE_DESKTOP_CLIENT_SECRET` on `main` and binds each `.deb`
to its source SHA via Sigstore ([release-procedure.md](release-procedure.md#the-signature-and-the-one-decision-it-needs)).

#### Step 1: Verify `.deb` attestations and stage the new snapshot

Keep verified local copies of every still-supported previous snapshot directory
(for example `$APT_STATE/snapshots/0.5.0-1`) so `--previous` retains both older
`.deb` payloads in `pool/main/c/cirrove/` and their compressed/plain `Packages`
files under `dists/noble/main/binary-amd64/by-hash/SHA256/`. The new index
advertises the newest pair from each named snapshot alongside every explicitly
supplied pair. Supply only the immediately preceding snapshot for N and N-1.
Older packages referenced by that snapshot remain downloadable during the
switch without being advertised to new clients.

```bash
set -euo pipefail

REPO_ROOT="/path/to/clean/cirrove-checkout"
APT_STATE="/srv/cirrove-apt"          # private persistent staging archive (not on tmpfs or FUSE)
SIGNER_GNUPGHOME="/srv/cirrove-signer-gnupg"
SUBKEY_FPR="<40-HEX-CHAR-SIGNING-SUBKEY-FINGERPRINT>"
KEYRING_PUB="$APT_STATE/keys/cirrove-archive-keyring.gpg"

VER="0.6.0-1"
PREV_VER="0.5.1-1"
INCOMING="$APT_STATE/incoming/$VER"
CORE_DEB="$INCOMING/cirrove_${VER}_amd64.deb"
DESKTOP_DEB="$INCOMING/cirrove-desktop_${VER}_amd64.deb"
NEW_SNAP="$APT_STATE/snapshots/$VER"
PREV_SNAP="$APT_STATE/snapshots/$PREV_VER"

# 1. Verify GitHub OIDC build provenance on both CI-built .deb files.
for deb in "$CORE_DEB" "$DESKTOP_DEB"; do
  gh attestation verify "$deb" \
    --repo Dandiccf/cirrove \
    --signer-workflow Dandiccf/cirrove/.github/workflows/ci.yml \
    --source-ref refs/heads/main
done

# 2. Stage the unsigned snapshot, retaining supported previous snapshots.
#    Repeat `--previous <dir>` for every still-supported release.
"$REPO_ROOT/scripts/stage-apt.sh" \
  --previous "$PREV_SNAP" \
  "$NEW_SNAP" \
  "$CORE_DEB" \
  "$DESKTOP_DEB"

# 3. Sign InRelease (primary) and Release.gpg (detached fallback) with the
#    exact signing subkey (trailing `!` forces GnuPG to use only that subkey).
DIST="$NEW_SNAP/dists/noble"
gpg --homedir "$SIGNER_GNUPGHOME" --no-options --batch \
  --digest-algo SHA512 --local-user "${SUBKEY_FPR}!" \
  --clearsign --output "$DIST/InRelease" "$DIST/Release"

gpg --homedir "$SIGNER_GNUPGHOME" --no-options --batch \
  --digest-algo SHA512 --local-user "${SUBKEY_FPR}!" \
  --armor --detach-sign --output "$DIST/Release.gpg" "$DIST/Release"

# 4. Copy the public keyring to the repository root for HTTPS retrieval.
install -m 0644 "$KEYRING_PUB" "$NEW_SNAP/cirrove-archive-keyring.gpg"

# 5. Offline signature +Valid-Until + by-hash sanity check before upload.
gpgv --keyring "$KEYRING_PUB" "$DIST/InRelease"
gpgv --keyring "$KEYRING_PUB" "$DIST/Release.gpg" "$DIST/Release"
grep -Fx 'Acquire-By-Hash: yes' "$DIST/Release" >/dev/null
```

#### Step 2: Atomic static HTTPS publication (Cloudflare R2 or GitHub Pages)

APT fetches `InRelease` first and then fetches `by-hash/SHA256/<digest>` and
`pool/main/c/cirrove/*.deb`. An upload order that updates `InRelease` before the
new `by-hash` or `pool` files exist causes mid-sync `404` failures; conversely,
deleting old `by-hash` or `pool` files immediately breaks clients that fetched
the previous `InRelease` moments before the switch (the exact race reproduced by
`check_client signed` in [scripts/test-apt-channel.sh](../scripts/test-apt-channel.sh)).

**Option A — Cloudflare R2 with custom domain (for example `https://apt.cirrove.org`, recommended):**

Upload immutable content-addressed paths first with long `Cache-Control`, then
upload mutable `Packages` and `InRelease` last with short `Cache-Control`:

```bash
set -euo pipefail
BUCKET="r2:cirrove-apt"

# Phase 1: Immutable pool packages and SHA-256 by-hash indexes (safe to cache).
rclone copy "$NEW_SNAP/pool" "$BUCKET/pool" \
  --header-upload "Cache-Control: public, max-age=31536000, immutable" \
  --checksum --transfers 4

rclone copy "$NEW_SNAP/dists/noble/main/binary-amd64/by-hash" \
  "$BUCKET/dists/noble/main/binary-amd64/by-hash" \
  --header-upload "Cache-Control: public, max-age=31536000, immutable" \
  --checksum --transfers 4

# Phase 2: Non-hashed index fallbacks and public keyring.
for rel in \
  "cirrove-archive-keyring.gpg" \
  "dists/noble/main/binary-amd64/Packages" \
  "dists/noble/main/binary-amd64/Packages.gz"; do
  rclone copyto "$NEW_SNAP/$rel" "$BUCKET/$rel" \
    --header-upload "Cache-Control: public, max-age=300, must-revalidate"
done

# Phase 3: Publish Release, Release.gpg and InRelease LAST (commits the cutover).
for meta in Release Release.gpg InRelease; do
  rclone copyto "$NEW_SNAP/dists/noble/$meta" "$BUCKET/dists/noble/$meta" \
    --header-upload "Cache-Control: public, max-age=60, must-revalidate"
done
```

> [!NOTE]
> Do **not** run `rclone sync --delete` during release cutover. Prune retired
> release payloads outside `--previous` only after at least **8 days** (one full
> 7-day `Valid-Until` window plus 24 hours) have elapsed since any signed
> `InRelease` referenced them.

**Option B — GitHub Pages (dedicated `cirrove-apt` repository via Actions Pages artifact):**

Never commit `.deb` binaries to the main `cirrove` source repository. Use a
separate `cirrove-apt` repository deployed via `actions/upload-pages-artifact`
and `actions/deploy-pages` (which atomically swaps the entire static root in a
single deployment without storing binary history in Git branches). Keep total
retained pool size well below GitHub Pages' 1 GB site / 100 MB single-file
limits, and account for Fastly's 10-minute Pages CDN cache TTL during verification.

### 2.3 Seven-day `Valid-Until` metadata refresh automation

[scripts/stage-apt.sh](../scripts/stage-apt.sh) writes:

```text
Date: <UTC-now>
Valid-Until: <UTC-now + 7 days>
```

As verified by `check_client expired` in
[scripts/test-apt-channel.sh](../scripts/test-apt-channel.sh), APT rejects a
validly signed `InRelease` the moment `Valid-Until` passes (`Release file for
.../InRelease is expired`). If Cirrove goes more than 7 days between releases,
`apt update` will fail for every Ubuntu user unless `Release` / `InRelease` is
refreshed automatically.

#### Refresh architecture

- **Schedule:** Every **72 hours** (`0 6 */3 * *` UTC), leaving a **96-hour
  (4-day) failure margin** before the 168-hour expiry cliff.
- **Zero-rescan integrity rule:** The refresh job must **never** rebuild
  `Packages` from unverified bucket contents. It verifies the currently
  published `InRelease` against `cirrove-archive-keyring.gpg`, verifies every
  `SHA256` entry and byte size in `Release` against the existing `Packages`,
  `Packages.gz` and `by-hash/SHA256/*` files, updates **only** `Date:` and
  `Valid-Until:` (`+7d`), re-signs `InRelease` and `Release.gpg` with
  `${SUBKEY_FPR}!`, verifies with `gpgv`, and uploads `Release`, `Release.gpg`
  and `InRelease`.

Copy-paste-ready refresh script (`refresh-apt-release.sh`):

```bash
#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

SNAP_DIR=${1:?usage: refresh-apt-release.sh CURRENT_SNAPSHOT_DIR}
SIGNER_GNUPGHOME=${SIGNER_GNUPGHOME:?set SIGNER_GNUPGHOME}
SUBKEY_FPR=${SUBKEY_FPR:?set SUBKEY_FPR}
KEYRING_PUB=${KEYRING_PUB:?set KEYRING_PUB}

DIST="$SNAP_DIR/dists/noble"
WORK=$(mktemp -d)
trap 'rm -f "$WORK/expected.txt" "$WORK/Release" "$WORK/Release.gpg" "$WORK/InRelease" && rmdir "$WORK"' EXIT

# 1. Authenticate current metadata and verify every listed index file hash & size.
gpgv --keyring "$KEYRING_PUB" "$DIST/InRelease"
awk '
  /^SHA256:$/ { in_sha=1; next }
  in_sha && /^ / { print $1, $2, $3; next }
  in_sha { in_sha=0 }
' "$DIST/Release" > "$WORK/expected.txt"
[[ -s "$WORK/expected.txt" ]]

while read -r hash size relpath; do
  target="$DIST/$relpath"
  [[ -f "$target" && ! -L "$target" ]]
  [[ "$(stat -c %s "$target")" == "$size" ]]
  [[ "$(sha256sum "$target" | awk "{print \$1}")" == "$hash" ]]
  cmp -s "$target" "$DIST/main/binary-amd64/by-hash/SHA256/$hash"
done < "$WORK/expected.txt"

# 2. Rewrite Date and Valid-Until (+7 days) without altering checksums.
now=$(date +%s)
date_hdr=$(date -Ru -d "@$now")
until_hdr=$(date -Ru -d "@$((now + 7 * 86400))")

sed -e "s/^Date: .*/Date: $date_hdr/" \
    -e "s/^Valid-Until: .*/Valid-Until: $until_hdr/" \
    "$DIST/Release" > "$WORK/Release"

# 3. Sign and verify before replacing in-place and uploading Phase 3 files.
gpg --homedir "$SIGNER_GNUPGHOME" --no-options --batch \
  --digest-algo SHA512 --local-user "${SUBKEY_FPR}!" \
  --clearsign --output "$WORK/InRelease" "$WORK/Release"
gpg --homedir "$SIGNER_GNUPGHOME" --no-options --batch \
  --digest-algo SHA512 --local-user "${SUBKEY_FPR}!" \
  --armor --detach-sign --output "$WORK/Release.gpg" "$WORK/Release"

gpgv --keyring "$KEYRING_PUB" "$WORK/InRelease"
gpgv --keyring "$KEYRING_PUB" "$WORK/Release.gpg" "$WORK/Release"

install -m 0644 "$WORK/Release" "$DIST/Release"
install -m 0644 "$WORK/Release.gpg" "$DIST/Release.gpg"
install -m 0644 "$WORK/InRelease" "$DIST/InRelease"
```

- **Independent daily expiry monitor:** Run an unprivileged daily cron or GitHub
  Actions check (`15 8 * * *` UTC) that fetches
  `https://apt.cirrove.org/dists/noble/InRelease` over HTTPS, runs `gpgv`, and
  fails loudly if remaining validity falls below **72 hours** (`259200` seconds):

```bash
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -f "$tmp/InRelease" && rmdir "$tmp"' EXIT
curl -fsSL https://apt.cirrove.org/dists/noble/InRelease -o "$tmp/InRelease"
gpgv --keyring /path/to/cirrove-archive-keyring.gpg "$tmp/InRelease"
expires=$(date -d "$(sed -n 's/^Valid-Until: //p' "$tmp/InRelease")" +%s)
remaining=$(( expires - $(date +%s) ))
echo "APT InRelease remaining validity: ${remaining}s"
(( remaining >= 259200 )) || { echo "ALERT: InRelease expires in <72h!" >&2; exit 1; }
```

### 2.4 Ubuntu 24.04 client configuration with `Signed-By`

Scope trust strictly to the Cirrove repository with `Signed-By` pointing at
`/usr/share/keyrings/cirrove-archive-keyring.gpg` (`0644`, `root:root`). Never
place keys in `/etc/apt/trusted.gpg` or `/etc/apt/trusted.gpg.d/`.

```bash
# 1. Download the archive keyring and verify its exact 40-char master fingerprint
#    before installing into /usr/share/keyrings/ (works with curl or wget and
#    before ~/.gnupg exists on a fresh Ubuntu 24.04 Desktop install).
EXPECTED_FPR="D97F2D9EBE1D724CD4594B5A39DF0708C1C8EFCE"
tmp_dir=$(mktemp -d)
chmod 0700 "$tmp_dir"
if command -v curl >/dev/null 2>&1; then
  curl -fsSL https://dandiccf.github.io/cirrove-apt/cirrove-archive-keyring.gpg -o "$tmp_dir/keyring.gpg"
else
  wget -qO "$tmp_dir/keyring.gpg" https://dandiccf.github.io/cirrove-apt/cirrove-archive-keyring.gpg
fi

actual_fpr=$(gpg --homedir "$tmp_dir" --no-options --with-colons --show-keys "$tmp_dir/keyring.gpg" \
  | awk -F: '$1 == "fpr" { print $10; exit }')
test "$actual_fpr" = "$EXPECTED_FPR" || {
  echo "Keyring fingerprint mismatch: got $actual_fpr" >&2
  rm -rf "$tmp_dir"
  exit 1
}
sudo install -o root -g root -m 0644 "$tmp_dir/keyring.gpg" \
  /usr/share/keyrings/cirrove-archive-keyring.gpg
rm -rf "$tmp_dir"

# 2. Write the Ubuntu 24.04 (noble) DEB822 source stanza.
sudo tee /etc/apt/sources.list.d/cirrove.sources >/dev/null <<'EOF'
Types: deb
URIs: https://dandiccf.github.io/cirrove-apt
Suites: noble
Components: main
Architectures: amd64
Signed-By: /usr/share/keyrings/cirrove-archive-keyring.gpg
EOF

# 3. Update package lists and install Cirrove (core + desktop, or core alone on headless hosts).
sudo apt update
sudo apt install cirrove cirrove-desktop
```

### 2.5 Signing key rotation and emergency revocation

The three-phase key transition validated in
[scripts/test-apt-channel.sh](../scripts/test-apt-channel.sh)
([distribution.md](distribution.md#local-signing-key-transition)) prevents
`NO_PUBKEY` lockouts during planned key rotation:

| Phase | Published `cirrove-archive-keyring.gpg` | `InRelease` / `Release.gpg` signer(s) | Client impact |
| --- | --- | --- | --- |
| **1. Overlap distribution** (≥ 1 release cycle / ≥ 30 days before cutover) | Concatenated binary bundle (`cat current.gpg successor.gpg > cirrove-archive-keyring.gpg`, matching `overlap.gpg`) | Signed by **both** `--local-user "${OLD_SUBKEY_FPR}!"` and `--local-user "${NEW_SUBKEY_FPR}!"` (or `OLD` alone while distributing the updated keyring) | Clients holding `current.gpg` only AND fresh clients installing `overlap.gpg` or `successor.gpg` all validate `InRelease`. Announce keyring refresh (or ship updated keyring file) during this window. |
| **2. Signer cutover** | `overlap.gpg` (`current + successor`) | `${NEW_SUBKEY_FPR}!` only | Clients with `overlap.gpg` or `successor.gpg` update normally; un-updated `current.gpg`-only clients fail closed with `NO_PUBKEY` and keep their existing installed packages until they refresh `/usr/share/keyrings/cirrove-archive-keyring.gpg`. |
| **3. Retirement** | `successor.gpg` only | `${NEW_SUBKEY_FPR}!` only | Retired signer is rejected even if an old snapshot is replayed (`check_client retired` in `scripts/test-apt-channel.sh`). |

- **Subkey rotation under the same offline master `[SC]` key (annual routine):**
  Mint the new 365-day `[S]` subkey 60–90 days before the active subkey expires,
  re-export `cirrove-archive-keyring.gpg` (which now contains the same master
  key plus both `[S]` subkeys), distribute the updated keyring during Phase 1
  while still signing (or dual-signing) with the expiring subkey, then cut over
  to the new subkey in Phase 2.
- **Emergency compromise revocation:** Import `cirrove-apt-master-revocation.asc`
  (or revoke the compromised `[S]` subkey offline), mint a fresh keypair, replace
  `cirrove-archive-keyring.gpg`, re-sign `InRelease` from verified CI-attested
  `.deb` artifacts, and publish a security advisory on GitHub Releases and
  `SECURITY.md` with the new fingerprint verification command from
  [Section 2.4](#24-ubuntu-2404-client-configuration-with-signed-by).
  Because APT does not fetch keyserver CRLs, clients must replace
  `/usr/share/keyrings/cirrove-archive-keyring.gpg` explicitly to distrust a
  compromised key before its natural expiry.

### 2.6 Ubuntu 24.04 clean-VM upgrade and rollback acceptance checklist

Execute on a clean Ubuntu 24.04 Desktop VM (`scripts/vm/run.sh ubuntu`,
mirroring [scripts/vm/check.sh](../scripts/vm/check.sh) and
[upgrade-and-rollback.json](benchmarks/upgrade-and-rollback.json)):

- [x] **MAC baseline:** Confirm `aa-enabled` prints `Yes`.
- [x] **Local preflight:** Run `scripts/test-apt-channel.sh all "$work" "$core_deb" "$desktop_deb"` on the candidate `.deb` pair before publishing.
- [x] **Fresh install of `N-1` from HTTPS APT:** Configure `/usr/share/keyrings/cirrove-archive-keyring.gpg` and `/etc/apt/sources.list.d/cirrove.sources`; run `sudo apt update && sudo apt install -y cirrove cirrove-desktop`; verify `apt-cache policy cirrove cirrove-desktop` points to the signed HTTPS channel.
- [x] **Headless dependency boundary:** In a minimal `ubuntu:24.04` container configured with the same APT source, run `apt-get install -y --no-install-recommends cirrove` and confirm `dpkg -l | grep -E 'libgtk-4|libadwaita'` is empty while `fuse3` and `xdg-utils` are installed.
- [x] **Desktop session, keyring, FUSE & reboot on `N-1`:** Run `systemctl --user enable --now cirroved.service`, sign in to a disposable/test cloud account, confirm credential storage in `gnome-keyring`, pin one test file, reboot the VM, and verify `cirroved.service` is `active`, `cirrove-tray` is registered on `org.kde.StatusNotifierWatcher`, Files loads a single `/usr/share/nautilus-python/extensions/cirrove.py`, and `journalctl` records zero AppArmor `DENIED` lines for `cirrove`.
- [x] **Live upgrade `N-1 -> N` with pending local edits:** Block outbound TCP/443 to the cloud provider inside the VM (preserving local APT HTTPS reachability or unblocking only the APT host), write a test edit into the mounted drive so it queues in the upload journal (`stuck_changes == 0`), stage and sign release `N` with `--previous <N-1>`, run `sudo apt update && sudo apt upgrade -y`, then run `systemctl --user daemon-reload && systemctl --user restart cirroved.service` and restart `cirrove-tray`. Confirm `/proc/$(pgrep -x cirroved)/exe` points to `/usr/bin/cirroved` (not `(deleted)`), existing credentials and pins survive without reauthentication, and restoring TCP/443 completes the queued upload cleanly.
- [x] **Rollback `N -> N-1`:** Download or install retained `N-1` (`sudo apt install -y --allow-downgrades cirrove=<N-1> cirrove-desktop=<N-1>`) and restart `cirroved.service`. If `N` and `N-1` share metadata/journal schema versions, confirm the mount comes back ready with pins and grants intact. If `N` upgraded `metadata.db` or the journal schema ([user-guide.md](user-guide.md#installing)), confirm `N-1` refuses startup explicitly (`unsupported database schema version`) without damaging `~/.local/state/cirrove`, and starts cleanly once the pre-upgrade stopped state backup ([development.md](development.md#retained-state-upgrades)) is restored.
- [x] **Clean purge and data preservation:** Run `sudo apt purge -y cirrove-desktop cirrove` and verify `find /usr /etc -iname '*cirrove*' -not -path '*/__pycache__/*'` is empty while `~/.local/state/cirrove` and desktop keyring entries remain intact.

---

## 3. Fedora COPR channel

[packaging/rpm/cirrove.spec](../packaging/rpm/cirrove.spec) builds all three
packages from one SRPM: `cirrove` (daemon, CLI, user systemd unit, zero desktop
dependencies), `cirrove-desktop` (exact `Requires: cirrove = %{version}-%{release}`,
GTK 4.14+, libadwaita 1.5+, Nautilus extension, tray autostart, icons, metainfo,
compiled `.mo` locales) and `cirrove-dolphin` (exact `Requires: cirrove-desktop =
%{version}-%{release}`, KF6 KIO and KI18n plugins).

### 3.1 Resolving the Rust 1.98 toolchain floor on Fedora 42 and 44 chroots

Cirrove's workspace declares `edition = "2024"` and `rust-version = "1.98"`
([Cargo.toml](../Cargo.toml)), pinned to `1.98.1`
([rust-toolchain.toml](../rust-toolchain.toml)). When
[scripts/build-rpm-package.sh](../scripts/build-rpm-package.sh) builds an
offline SRPM (`--offline-srpm`), it prepends `%global cirrove_offline 1` to
[packaging/rpm/cirrove.spec](../packaging/rpm/cirrove.spec), activating:

```spec
%if 0%{?cirrove_offline}
Source1:        %{name}-%{version}-vendor.tar.gz
BuildRequires:  cargo >= 1.98
BuildRequires:  rust >= 1.98
BuildRequires:  gcc-c++
BuildRequires:  systemd-rpm-macros
%endif
```

On 22 December 2026 ([distribution.md](distribution.md#offline-fedora-source-rpm)),
standard Fedora 42 repositories did not yet provide `rust >= 1.98` and
`cargo >= 1.98`, stopping an unassisted `rpmbuild --rebuild` at dependency
resolution.

> [!WARNING]
> **Do not enable network access (`--enable-net on`) in COPR to download
> `rustup` during `%build`.** Network-enabled builds defeat `--offline-srpm`
> reproducibility and pull mutable external binaries at build time. Keep COPR
> builds strictly offline (`--enable-net off`) and resolve the compiler floor
> through the chroot repositories below.

#### Resolution matrix (check in order before creating chroots)

1. **Probe native Fedora chroot versions first:**
   ```bash
   for rel in 42 44 rawhide; do
     echo "=== Fedora $rel ==="
     dnf --releasever="$rel" --forcearch=x86_64 repoquery \
       --qf '%{name}-%{version}-%{release}.%{arch}' rust cargo 2>/dev/null || true
   done
   ```
   Any `fedora-<N>-x86_64` chroot whose official `updates` repository provides
   `rust >= 1.98` and `cargo >= 1.98` builds the unmodified `--offline-srpm`
   out of the box.

2. **Option A (Recommended while Fedora 42 / 44 official updates lag `1.98`) —
   External toolchain COPR repository attached to the chroot:**
   Provide `rust >= 1.98` and `cargo >= 1.98` as signed RPMs in a dedicated
   companion COPR project (for example `<owner>/cirrove-rust-toolchain`, built
   from Fedora `rust.spec` at `1.98.1`, or an audited Fedora `@rust` SIG COPR
   repository) and attach it to the `cirrove` COPR chroot's buildroot
   repositories:
   ```bash
   copr-cli edit-chroot <owner>/cirrove/fedora-42-x86_64 \
     --repos "copr://@<owner>/cirrove-rust-toolchain"
   copr-cli edit-chroot <owner>/cirrove/fedora-44-x86_64 \
     --repos "copr://@<owner>/cirrove-rust-toolchain"
   ```
   **Why this is cleanest:** Mock installs `rust` and `cargo` as ordinary build
   dependencies before disabling network access for `%prep`/`%build`;
   [packaging/rpm/cirrove.spec](../packaging/rpm/cirrove.spec) and
   [scripts/build-rpm-package.sh](../scripts/build-rpm-package.sh) need **zero
   modifications**; and end users installing `cirrove` binary RPMs do **not**
   need the toolchain COPR enabled (`rust` is a `BuildRequires` only, never a
   runtime `Requires`).

3. **Option B (Chroot floor gating):**
   If Fedora 44 (or 45) ships `rust >= 1.98` in official `updates` while Fedora
   42 remains below `1.98` near EOL, enable only the supported chroots that
   natively satisfy `rust >= 1.98` in COPR, and serve Fedora 42 users through
   the CI-attested GitHub Release `.fc42.x86_64.rpm` assets until Fedora 42
   leaves Cirrove's supported matrix.

### 3.2 Public SRPM OAuth build-input boundary

Every SRPM, spec file and build log uploaded to Fedora COPR is publicly
downloadable. Review compile-time environment inputs before submitting any
SRPM:

| Build-time variable | Crate location | Public COPR SRPM handling | Runtime behavior on COPR installs |
| --- | --- | --- | --- |
| `CIRROVE_GOOGLE_DESKTOP_CLIENT_SECRET` | `crates/cirrove-auth/src/google.rs` | **Must NOT be embedded** in a public SRPM or spec file unless explicitly cleared for public source disclosure after Google OAuth verification ([google-oauth-verification-prep.md](google-oauth-verification-prep.md)). Leave unset. | Google Drive sign-in prompts the user to select **Use another Google OAuth app** (their own Desktop client JSON). CI-attested GitHub Release RPMs continue to bundle the secret via GitHub Actions secrets. |
| `CIRROVE_DROPBOX_APP_KEY` | `crates/cirrove-auth/src/dropbox.rs` | Leave unset; defaults to public app key `x9d5ivjnk2ab8ec`. | Identical to GitHub Release builds. |
| `CIRROVE_MICROSOFT_CLIENT_ID` | `crates/cirrove-auth/src/microsoft.rs` | Leave unset; defaults to Cirrove's public Microsoft Entra client ID `801c6e3b-330d-4798-bf3d-2cd04f7c683e` (`cirrove.org`). | Identical to GitHub Release builds; users can still pass custom `--client-id` / `--tenant` overrides at runtime. |
| Nextcloud / iCloud | `cirrove-nextcloud`, `cirrove-icloud` | No build-time OAuth client inputs exist (Nextcloud Login Flow v2, local Apple session). | Identical to GitHub Release builds. |

Document the Google OAuth app selection note in the COPR project description if
`CIRROVE_GOOGLE_DESKTOP_CLIENT_SECRET` is omitted.

### 3.3 Reviewing the 15 notice-less out-of-build-tree crates and prebuilt blobs

Running [scripts/rpm-source-inventory.py](../scripts/rpm-source-inventory.py) on
the 0.5.1 sources at `52503d41` (`Cargo.lock` with 453 registry crates plus
`vendor/srp` = **454 third-party packages**) confirms:

- **361 packages** are selected by `cargo tree --frozen --workspace --target
  x86_64-unknown-linux-gnu --edges normal,build`. Every single one of those 361
  in-build-tree crates has permissive SPDX declarations (checked by
  [scripts/licence-check.py](../scripts/licence-check.py)) and shipped license
  notice files, including the 7 nested third-party notices in `aws-lc-sys
  0.45.0`, `regex-syntax 0.8.11`, `ring 0.17.14` and `tracing-core 0.1.36`
  ([distribution.md](distribution.md#reviewing-bundled-rpm-sources)).
- **93 packages** in `Cargo.lock` sit **outside** the `x86_64-unknown-linux-gnu`
  normal and build graph (zero lines compiled into `cirrove`, `cirroved`,
  `cirrove-desktop` or `cirrove-tray`).
- All **15 notice-less crates** belong to that unused 93-package set. Their
  upstream licenses, `Cargo.lock` parents, target gates and prebuilt-artifact
  findings are audited below:

| Crate & version | Declared `Cargo.toml` license | `Cargo.lock` direct parent | Why excluded on `x86_64-unknown-linux-gnu` | Upstream repository & prebuilt-file findings |
| --- | --- | --- | --- | --- |
| `block 0.1.6` | `MIT` | `objc-foundation 0.1.1` | `cfg(target_os = "macos")` via `gettext-rs -> locale_config` | `SSheldon/rust-block` (MIT in upstream repo/README; pure Rust source) |
| `malloc_buf 0.0.6` | `MIT` | `objc 0.2.7` | `cfg(target_os = "macos")` via `gettext-rs -> locale_config` | `SSheldon/malloc_buf` (MIT in upstream repo; pure Rust source) |
| `objc-foundation 0.1.1` | `MIT` | `locale_config 0.3.0` | `cfg(target_os = "macos")` via `gettext-rs` | `SSheldon/rust-objc-foundation` (MIT in upstream repo; pure Rust source) |
| `objc_id 0.1.1` | `MIT` | `objc-foundation 0.1.1` | `cfg(target_os = "macos")` via `gettext-rs -> locale_config` | `SSheldon/rust-objc-id` (MIT in upstream repo; pure Rust source) |
| `jni 0.22.4` | `MIT OR Apache-2.0` | `rustls-platform-verifier 0.7.0` | `cfg(target_os = "android")` | `jni-rs/jni-rs` (workspace root `LICENSE-MIT` / `LICENSE-APACHE` omitted from subcrate tarball) |
| `jni-macros 0.22.4` | `MIT OR Apache-2.0` | `jni 0.22.4` | `cfg(target_os = "android")` | `jni-rs/jni-rs` (same workspace subcrate omission) |
| `jni-sys-macros 0.4.1` | `MIT OR Apache-2.0` | `jni-sys 0.4.1` | `cfg(target_os = "android")` | `jni-rs/jni-sys` (workspace root `LICENSE-MIT` / `LICENSE-APACHE` omitted from subcrate tarball) |
| `rustls-platform-verifier-android 0.1.1` | `MIT OR Apache-2.0` | `rustls-platform-verifier 0.7.0` | `cfg(target_os = "android")` | `rustls/rustls-platform-verifier` — **contains 1 prebuilt Android archive (`maven/.../rustls-platform-verifier-0.1.1.aar`)** |
| `winapi-i686-pc-windows-gnu 0.4.0` | `MIT/Apache-2.0` | `winapi 0.3.9` | `i686-pc-windows-gnu` target only (`fs2`, `locale_config`, `page_size`) | `retep998/winapi-rs` — **contains 1,387 prebuilt `lib/libwinapi_*.a` Windows import archives** |
| `winapi-x86_64-pc-windows-gnu 0.4.0` | `MIT/Apache-2.0` | `winapi 0.3.9` | `x86_64-pc-windows-gnu` target only (`fs2`, `locale_config`, `page_size`) | `retep998/winapi-rs` — **contains 1,416 prebuilt `lib/libwinapi_*.a` Windows import archives** |
| `r-efi 5.3.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | `getrandom 0.3.4` | `cfg(target_os = "uefi")` only | `r-efi/r-efi` (permissive `MIT` or `Apache-2.0` choice; pure Rust source) |
| `r-efi 6.0.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | `getrandom 0.4.3` | `cfg(target_os = "uefi")` only | `r-efi/r-efi` (permissive `MIT` or `Apache-2.0` choice; pure Rust source) |
| `defmt-parser 1.0.0` | `MIT OR Apache-2.0` | `defmt-macros 1.1.1` | Unactivated optional `chrono/defmt` feature | `knurling-rs/defmt` (workspace root licenses omitted from subcrate tarball) |
| `rsqlite-vfs 0.2.0` | `MIT` | `sqlite-wasm-rs 0.6.3` | `wasm32-unknown-unknown` target only | `Spxg/sqlite-wasm-rs` (workspace root `LICENSE` omitted from subcrate tarball) |
| `valuable 0.1.1` | `MIT` | `tracing-core 0.1.36` | Unactivated optional `tracing-core/valuable` feature | `tokio-rs/valuable` (`LICENSE` at workspace root; pure Rust source) |

#### Binary files in the Linux build tree

The original 0.5.1 tree selects five package versions with 387 matching
files. The 0.6.0 lockfile selects 352 of 447 third-party versions and
includes the same five. All selected license expressions pass the Cirrove
check in both trees. The unmodified vendor archives fail
`--enforce-copr-policy` because the check covers files shipped inside each
selected crate, including Windows objects and test fixtures, regardless of
linkage.

| Selected crate | Prebuilt files |
| --- | --- |
| `aws-lc-sys 0.45.0` | 26 Windows COFF objects in `builder/prebuilt-nasm/` |
| `ring 0.17.14` | 17 Windows objects in `pregenerated/` |
| `system-deps 7.0.8` and `9.0.0` | 3 static library fixtures under `src/tests/` |
| `vcpkg 0.2.15` | 211 import libraries, 120 DLLs and 10 static archives under `test-data/` |

The inventory rejects symbolic links inside unpacked crate trees and records
relative paths ending in `.a`, `.lib`, `.dll`, `.so` (including versioned
`.so.<N>` names), `.dylib`, `.exe`, `.o`, `.obj`, `.wasm` or `.rlib`, as well
as loose files carrying common ELF, `ar`, single-architecture Mach-O, PE,
standard COFF or core WebAssembly headers. Another
2,815 matches in 11 unselected packages remain visible in both inventories.
These include the two `winapi` target packages, eight `windows_*` crates and
`wit-bindgen`. Compressed archives inside crates are not unpacked by the loose
file scan (including the unselected Android `.aar` above, three test archives
holding `libtest.a` in `system-deps 9.0.0`, and `gettext-1.0.tar.xz` in
`gettext-sys 0.27.0`, which Fedora builds bypass in favor of system `gettext`
and which carries upstream `.exe`/`.class` test fixtures). Review all bundled
sources, nested archives and notices separately before public COPR submission.

### 3.4 Optional offline vendor tarball pruning

#### Approach A (Prepare the reviewed Linux x86_64 sources)

Use `scripts/build-rpm-package.sh --offline-srpm --copr NEW_OUTPUT_DIR`.
The extra option omits the files in the table from the fresh vendor tree.
It preserves each registry package checksum and all remaining file checksums.
The exclusions apply only to those specific versions. A new dependency
version that ships objects requires review. Plain `--offline-srpm` keeps
the full vendor archive for comparison.

Run the policy check in Section 3.5 against the actual unpacked SRPM.
Without `--enforce-copr-policy` the same command writes the full inventory
for investigating failures. Both modes require a complete lockfile inventory
when comparing to unfiltered Cargo metadata.

#### Approach B (Full platform directory pruning with `cargo-vendor-filterer`)

If full removal of unselected crate directories (including all 15
notice-less crates) is desired in a future packaging commit:

1. Generate the vendor archive with
   `cargo vendor-filterer --locked --versioned-dirs --platform=x86_64-unknown-linux-gnu vendor-crates`.
2. Update `scripts/build-rpm-package.sh` to validate with
   `cargo metadata --format-version 1 --frozen --filter-platform x86_64-unknown-linux-gnu`.
3. Add `--filter-platform` / build-tree-only mode to
   `scripts/rpm-source-inventory.py` (and `scripts/test-rpm-source-inventory.py`)
   so `expected` matches the platform-filtered resolution rather than every
   target entry in `Cargo.lock`.

### 3.5 COPR project creation and offline SRPM submission

Authenticate `copr-cli` using an API token from
`https://copr.fedorainfracloud.org/api/` stored in `~/.config/copr` (`chmod 0600
~/.config/copr`; never commit or log it).

#### One-time COPR project setup (`x86_64` only, network disabled)

```bash
set -euo pipefail
OWNER="<copr-username>"

copr-cli create cirrove \
  --chroot fedora-43-x86_64 \
  --chroot fedora-44-x86_64 \
  --enable-net off \
  --appstream on \
  --description "Cirrove mounts cloud drives (OneDrive, Google Drive, Dropbox, Nextcloud and experimental iCloud Drive) as ordinary Linux folders with on-demand reads and a durable local edit journal." \
  --instructions "sudo dnf copr enable ${OWNER}/cirrove && sudo dnf install cirrove cirrove-desktop   # Optional KDE Dolphin integration: sudo dnf install cirrove-dolphin" \
  --homepage "https://github.com/Dandiccf/cirrove" \
  --contact "https://github.com/Dandiccf/cirrove/issues"

# Note: Fedora 43 and Fedora 44 already ship rust/cargo >= 1.98 natively.
# Attach an external Rust >= 1.98 toolchain repo only if adding an older chroot
# whose base Fedora updates have not yet reached rust/cargo 1.98 (Section 3.1):
# copr-cli edit-chroot "${OWNER}/cirrove/<chroot>" \
#   --repos "copr://@${OWNER}/cirrove-rust-toolchain"
```

#### Per-release offline SRPM build, local Mock verification and COPR upload

Always build from a clean detached checkout of the signed release tag (`vX.Y.Z`)
on a btrfs/ext4 working directory outside `/tmp` and outside any FUSE mount:

```bash
set -euo pipefail

TAG="<release-tag-with-copr-support>"
OWNER="<copr-username>"
WORK="/var/tmp/cirrove-copr-${TAG}"   # verify: findmnt -no FSTYPE -T /var/tmp != tmpfs
[[ "$(findmnt -no FSTYPE -T "$(dirname "$WORK")")" != "tmpfs" ]]
mkdir -p "$WORK"

git clone --branch "$TAG" --depth 1 https://github.com/Dandiccf/cirrove.git "$WORK/src"
cd "$WORK/src"

# 1. Confirm no build-time secrets or overrides are exported into the public SRPM environment.
unset CIRROVE_GOOGLE_DESKTOP_CLIENT_SECRET CIRROVE_DROPBOX_APP_KEY CIRROVE_MICROSOFT_CLIENT_ID

# 2. Build the offline SRPM (Source0 + deterministic Source1 vendor tarball).
scripts/build-rpm-package.sh --offline-srpm --copr "$WORK/srpm"
SRPM=$(ls "$WORK"/srpm/cirrove-*.src.rpm)
sha256sum "$SRPM" | tee "$WORK/srpm.sha256"

# 3. Unpack and run the bundled-source inventory gate against an empty Cargo home.
rpmbuild -rp --nodeps --define "_topdir $WORK/unpack" "$SRPM"
trees=("$WORK"/unpack/BUILD/cirrove-*-build/cirrove-*)
[[ ${#trees[@]} == 1 && -f ${trees[0]}/Cargo.lock ]]
UNPACKED=${trees[0]}
(
  cd "$UNPACKED"
  export CARGO_HOME="$WORK/empty-cargo"
  cargo metadata --format-version 1 --frozen > "$WORK/metadata.json"
  cargo tree --frozen --workspace --target x86_64-unknown-linux-gnu \
    --edges normal,build --prefix none --format '{p}' > "$WORK/build-tree"
)
/usr/bin/python3 scripts/rpm-source-inventory.py "$UNPACKED" \
  --metadata "$WORK/metadata.json" \
  --build-tree "$WORK/build-tree" --enforce-copr-policy > "$WORK/rpm-source-inventory.json"

# 4. Optional local network-isolated Mock rebuild before submitting to COPR:
# mock -r fedora-44-x86_64 --no-network --rebuild "$SRPM" --resultdir "$WORK/mock-out"

# 5. Submit the offline SRPM to Fedora COPR and wait for all x86_64 chroots.
copr-cli build --nowait "${OWNER}/cirrove" "$SRPM" | tee "$WORK/copr-build.txt"
BUILD_ID=$(awk '/Created builds:/ { print $3 }' "$WORK/copr-build.txt")
copr-cli watch-build "$BUILD_ID"
```

After `watch-build` succeeds, download the built RPMs from COPR into a scratch
directory and verify the daemon/desktop split before announcing:

```bash
rpm -qpR "cirrove-${TAG#v}-1.fc"*.x86_64.rpm \
  | (! grep -E '^(gtk4|libadwaita|kf6-|qt6-)|libgtk-4|libadwaita-1|libKF6|libQt6')
```

### 3.6 Fedora SELinux-Enforcing COPR acceptance checklist

Execute on a clean Fedora Workstation VM (`scripts/vm/run.sh fedora`, plus a KDE
Plasma / Dolphin package check for `cirrove-dolphin`), mirroring
[scripts/vm/check.sh](../scripts/vm/check.sh) and
[distribution.md](distribution.md#real-desktops-in-virtual-machines):

- [x] **SELinux baseline:** Confirm `getenforce` outputs `Enforcing` and `/etc/selinux/config` sets `SELINUX=enforcing`.
- [x] **Enable COPR & verify GPG signing:** Run `sudo dnf copr enable -y dandiccf/cirrove`; inspect `/etc/yum.repos.d/_copr:copr.fedorainfracloud.org:dandiccf:cirrove.repo` and confirm `gpgcheck=1` and `repo_gpgcheck=0`/`https://.../pubkey.gpg` over HTTPS.
- [x] **Headless daemon split check:** Install `sudo dnf install -y --setopt=install_weak_deps=False cirrove` first on a headless/minimal Fedora root and confirm `rpm -qa | grep -E 'gtk4|libadwaita|kf6|qt6'` is empty while `fuse3` and `xdg-utils` are present and `cirrove --version` / `cirroved --help` succeed.
- [x] **Desktop & Dolphin installation (`N-1`):** Run `sudo dnf install -y cirrove cirrove-desktop cirrove-dolphin`; verify SELinux labels (`ls -Z /usr/bin/cirrove /usr/bin/cirroved /usr/bin/cirrove-desktop /usr/bin/cirrove-tray /usr/lib/systemd/user/cirroved.service` show `system_u:object_r:bin_t:s0` and `systemd_unit_file_t:s0`), validate desktop files (`desktop-file-validate`) and AppStream metainfo (`appstreamcli validate --no-net`), and confirm both KF6 plugins exist under `/usr/lib64/qt6/plugins/kf6/`.
- [x] **Session startup, keyring, FUSE, reboot & zero AVC denials on `N-1`:** Run `systemctl --user enable --now cirroved.service`, enable GNOME AppIndicator (`gnome-extensions enable appindicatorsupport@rgcjonas.gmail.com`) on GNOME or test native tray on KDE Plasma, connect a test account via browser sign-in (`xdg-open`), confirm keyring storage, read and pin a file through the FUSE mount, reboot the VM, verify `cirroved.service` and `cirrove-tray` start automatically, and confirm `sudo ausearch --input-logs -m AVC,USER_AVC,SELINUX_ERR -ts boot` (or `sudo journalctl -b | grep -i 'avc:.*denied'`) reports **zero** Cirrove denials.
- [x] **Live COPR upgrade `N-1 -> N` with pending local edits:** Queue an offline edit in the mount while provider TCP/443 is blocked, publish `N` to COPR, run `sudo dnf upgrade --refresh -y`, restart `systemctl --user daemon-reload && systemctl --user restart cirroved.service` and `cirrove-tray`, verify `/proc/$(pgrep -x cirroved)/exe` is `/usr/bin/cirroved`, verify pins and credentials survived without reauthentication, unblock TCP/443, and confirm the queued edit uploads and matches on an independent client.
- [x] **Rollback `N -> N-1`:** Run `sudo dnf downgrade -y cirrove cirrove-desktop cirrove-dolphin` (while COPR retains `N-1` or against the cached `N-1` RPMs) and restart `cirroved.service`; confirm clean mount on matching schema or explicit `unsupported database schema version` refusal without data corruption on upgraded schema (recovering cleanly from the pre-upgrade stopped state backup).
- [x] **Clean removal and data preservation:** Run `sudo dnf remove -y cirrove-dolphin cirrove-desktop cirrove && sudo dnf copr remove -y dandiccf/cirrove`; assert `find /usr /etc -iname '*cirrove*' -not -path '*/nautilus-python/__pycache__/*'` outputs nothing while `~/.local/state/cirrove` and keyring grants remain preserved.

---

## 4. Closing the two Milestone 6 checkboxes

Do **not** tick either Milestone 6 checkbox on staging dry-runs alone. Once the
maintainer approves public hosting and key custody and both live channels pass
Sections [2.6](#26-ubuntu-2404-clean-vm-upgrade-and-rollback-acceptance-checklist)
and [3.6](#36-fedora-selinux-enforcing-copr-acceptance-checklist):

1. Commit the registered live-channel acceptance records under `docs/benchmarks/`
   (recording repository URLs, public OpenPGP / COPR key fingerprints, `InRelease`
   and SRPM SHA-256 digests, VM OS versions, `aa-enabled` / `getenforce` outputs,
   upgrade/pending-work/rollback results, and any negative controls).
2. Update [docs/distribution.md](distribution.md), [README.md](../README.md) and
   [docs/user-guide.md](user-guide.md#installing) with the live Ubuntu 24.04 APT
   and Fedora COPR installation commands.
3. Tick `Provide a signed APT update channel.` and `Provide a Fedora COPR update
   channel.` in [docs/product-milestones.md](product-milestones.md#6-installable-onedrive-10)
   and update their two corresponding rows in
   [docs/acceptance-ledger.json](acceptance-ledger.json) (`"done": true`, full
   `"evidence"` summary, and `"asserted_by"` naming the CI channel tests plus
   the daily metadata-validity check).
4. Run `scripts/check.sh`, `cargo audit` and
   `/usr/bin/python3 scripts/licence-check.py` before opening the release PR.
