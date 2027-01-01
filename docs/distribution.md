# Distribution and installation plan

[Cirrove 0.9.3](https://github.com/Dandiccf/cirrove/releases/tag/v0.9.3) packages
the [Folio 4.6 plugin](folio.md), upgrades the
[Omarchy bar panel](desktop.md#native-omarchy-bar-panel) to `io.github.dandiccf.cirrove`,
and builds dual-suite Ubuntu 24.04/26.04 APT and Fedora 45 packages on top of
the 0.9.2 [GTK4 plugin setup](desktop.md#external-provider-plugins)
and bundled [WebDAV storage](webdav.md). Plugin setup and WebDAV workflows have
synthetic coverage only.

The Arch, Ubuntu and Fedora core packages include the
[v1 provider plugin platform](plugin-authoring.md) and both plugins without
desktop dependencies. Each directory under `/usr/lib/cirrove/plugins/` contains a
root-owned executable (0755) and `manifest.json` (0644).

| Directory | Executable |
| --- | --- |
| `ext.cirrove.s3` | `cirrove-provider-s3` |
| `ext.cirrove.webdav` | `cirrove-provider-webdav` |

Install `cirrove-desktop` alongside the matching core package for the
[0.9.2 GTK4 setup and account controls](desktop.md#external-provider-plugins).
Both bundles and reviewed third-party `fields` plugins support graphical
connection, credential rotation and access changes where available. CLI
installation and connection remain available without GTK4. Verification
requires the CLI.
Check Bubblewrap and Linux namespace support on the target machine.
Both official plugins need [endpoint-specific trials](compatibility.md#development-coverage).

Cirrove supports [seven file manager integrations](desktop.md#seven-file-manager-integrations).
The desktop package installs the [Nemo](nemo.md) and [Xfce Thunar](thunar.md)
extensions. The core package includes the [Yazi](yazi.md) plugin and its
opt-in installer. These three integrations have synthetic test coverage.
Live sessions and cloud accounts still need separate validation.

The 0.9.3 release page provides Linux x86_64 packages built on Arch,
Ubuntu 24.04 (validated on Ubuntu 24.04 and 26.04 LTS) and Fedora 45.
For current Pacman, APT and COPR targets, see
[Installing](user-guide.md#installing).

## Canary 3 published snapshot

The [release page](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.3)
lists the verified Arch, Ubuntu 24.04 and Fedora 42 packages and their
installation commands. `BUILD-INFO.json` records the source commit, CI run and
package hashes. This historical snapshot was published for fresh, isolated
installations under the prerelease upgrade policy.

## Canary 2 published snapshot

Download packages and follow the exact installation commands on the
[Canary 2 release page](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2).
This historical snapshot was published for fresh, isolated iCloud testing
under the prerelease upgrade policy.

| Build target | Published packages | Package metadata version |
| --- | --- | --- |
| Arch, x86_64 | Core, desktop, Dolphin and optional debug symbols | `0.2.0dev.r1024.gcab2051-1` |
| Ubuntu 24.04, amd64 | Core and desktop | `0.2.0~dev.r1024.gcab2051-1` |
| Fedora 42, x86_64 | Core, desktop and Dolphin | `0.2.0~dev.r1024.gcab2051-1.fc42` |

The nine packages come unchanged from commit
`cab20511fc80276fe96d68acb3adf01b0fa4e0a9` and
[main CI run 38053590436](https://github.com/Dandiccf/cirrove/actions/runs/38053590436),
with all seven jobs successful. Before publication, all eleven release assets
were independently redownloaded and hash-matched, and each package's GitHub
artifact attestation was verified against that exact source commit, `main` ref
and CI workflow. The annotated `v0.2.0-canary.2` tag points to that commit.

`SHA256SUMS` covers the nine packages; `BUILD-INFO.json` records filenames,
versions, hashes and source/CI provenance. These two informational files are
unsigned; package attestations establish provenance. GitHub asset filenames use
`.` where DEB/RPM version metadata contains `~`; the package bytes and internal
versions are unchanged. The release page provides checksum and attestation
verification commands.

Publication does not establish a general existing-state upgrade, natural Apple
session-expiry recovery, full document fidelity or broad desktop acceptance.
See [iCloud's bounded acceptance](benchmarks/icloud-full-integration-acceptance-2026-10-10.json)
and the [compatibility matrix](compatibility.md). At publication, 0.1.0 remained
GitHub's regular release. Updates are distributed as GitHub release packages.

## Distribution scope

Cirrove is a Linux application, not an Omarchy-specific service. The current
development machine uses Arch. CI builds the shared Debian packages on
Ubuntu 24.04 and checks core installation, desktop integration and purge
in both `ubuntu:24.04` and `ubuntu:26.04`. The `rpm-package` job builds,
installs and removes RPMs in `fedora:45`. These containers have no desktop
login session.

Distribution coverage and desktop coverage are separate release gates. Follow the
[cross-desktop checks](product-milestones.md#5-polished-desktop-experience) for
GNOME/Plasma, Wayland/X11, portals, tray and file-manager integration, and the
[platform constraints](product-milestones.md#platform-integration-constraints)
for the native host-service delivery model.

## Release targets

The [signed Pacman repository](#signed-pacman-repository) serves x86_64 Arch
Linux and Omarchy. Pacman checks signatures on both indexes and packages.

The signed APT repository at `https://dandiccf.github.io/cirrove-apt` targets
Ubuntu 24.04 LTS (`noble`) and 26.04 LTS (`resolute`). The archive master
key fingerprint is `D97F2D9EBE1D724CD4594B5A39DF0708C1C8EFCE`. Fedora COPR
(`dandiccf/cirrove`, signing fingerprint
`92E2FAA906BDE3EDEA800BD7D97F3B384DE2E8C2`) builds offline for
`fedora-44-x86_64` and `fedora-45-x86_64`, with `fedora-43-x86_64` active
during the transition. See the
[live channel validation record](benchmarks/apt-and-copr-live-channels-2026-12-27.md)
and [publication runbook](apt-and-copr-publication-plan.md). See
[supported versions](#supported-versions) for current platform coverage.

| Target | Native package and update route | Validation status |
| --- | --- | --- |
| Arch / Omarchy | Signed `[cirrove]` repository, direct packages and PKGBUILD | [Live signed downloads](#signed-pacman-repository) verified in an Arch container. [Desktop VM tests](#real-desktops-in-virtual-machines) used CI packages. |
| Ubuntu 24.04 and 26.04 LTS | `.deb`, Debian packaging source and signed APT update channel (`https://dandiccf.github.io/cirrove-apt`) | Ubuntu 24.04 LTS Desktop VM AppArmor, `N-1 -> N` pending-edit upgrade, `N -> N-1` rollback and purge verified ([record](benchmarks/apt-and-copr-live-channels-2026-12-27.md)) |
| Fedora 44 and 45 | `.rpm`, spec/source RPM and COPR build/update channel (`dandiccf/cirrove`) | Fedora 44 Workstation SELinux-Enforcing VM install, `N-1 -> N` pending-edit upgrade, `N -> N-1` rollback and removal verified ([record](benchmarks/apt-and-copr-live-channels-2026-12-27.md)) |

Start with x86_64 across those families. Additional architectures and distributions
require their own build and runtime evidence; do not label an untested generic
binary as supported. Pin the actual release versions in the packaging matrix before
release. Respect the GTK 4.14/libadwaita 1.5 minimum and required FUSE kernel capability;
unsupported older distributions need an explicit explanation, not a silently broken
package or an ad-hoc replacement of system libraries.

Keep daemon/CLI packaging separable from the GTK desktop. Core package builds and
installations must not require desktop libraries: plain root
`cargo build --locked` now selects the non-GTK crates; explicit `--workspace`
still builds the desktop too. Clean package installation remains a release gate.
Native packages must resolve FUSE helpers, keyring and optional GTK/libadwaita
dependencies for the component being installed. Use
standard binary, desktop-entry and systemd user-unit locations. Package scripts
must not assume Omarchy, a particular shell, a logged-in user's home directory or
access to their session D-Bus. Avoid root-running account services.

Both the signed Ubuntu 24.04 APT channel (`https://dandiccf.github.io/cirrove-apt`)
and the offline Fedora COPR channel (`https://copr.fedorainfracloud.org/coprs/dandiccf/cirrove/`,
`--enable-net off`) have published `0.8.0-1` and `0.9.0-1` following initial
validation with `0.5.1-1` and `0.6.0-1`. See
[apt-and-copr-publication-plan.md](apt-and-copr-publication-plan.md)
and [apt-and-copr-live-channels-2026-12-27.md](benchmarks/apt-and-copr-live-channels-2026-12-27.md).
COPR is a Fedora community build/update service, not inclusion in Fedora's
official package repositories. The comparison motivating this work is
supported by [onedriver's installation documentation](https://github.com/jstaf/onedriver#quick-start),
which describes COPR and Debian/Ubuntu package-manager installation through OBS.
Its documentation alone does not verify every listed distribution's current builds.

## Offline Fedora source RPM

On a Fedora builder with rpm-build, Git, GNU tar, gzip and the pinned Rust
toolchain, choose a new directory outside any cloud mount. Source preparation
can download crates. Set `CARGO_NET_OFFLINE=true` to require a populated
local cache instead.

```sh
work=$(mktemp -d)
scripts/build-rpm-package.sh --offline-srpm "$work/source"
rpm -qpR "$work"/source/*.src.rpm
```

The [builder](../scripts/build-rpm-package.sh) archives HEAD and its locked
registry dependencies separately. The spec comes from the working tree.
Use a clean checkout for release preparation. The Fedora CI job checks
that the packaged archives unpack and resolve with an empty Cargo cache.
It keeps the source RPM outside the binary release artifacts.

On an isolated Fedora builder with the printed requirements installed, disable
network access and run the following with the same source RPM.

```sh
rpmbuild --rebuild --define "_topdir $work/rebuild" "$work"/source/*.src.rpm
```

On 22 December 2026 the local Fedora 42 container lacked the RPMs for
`cargo >= 1.98` and `rust >= 1.98`. The normal rebuild stopped at that check.
With Rust 1.98.1 mounted read-only and `--nodeps` for this local trial,
the source RPM from `52503d41` and the working spec built all three
`0.5.1-1.fc42` x86_64 packages without a network. The package file checks
passed. The core had no desktop dependencies. Desktop required the exact
core version and Dolphin required the exact desktop version. The build
excluded uncommitted application changes and production OAuth input.
No packages were installed.

On 27 December 2026, pruned `--offline-srpm --copr` source RPMs for `0.5.1-1`
and `0.6.0-1` passed `--enforce-copr-policy` (`0` prebuilt binaries in the
selected Linux build tree), built completely offline (`--enable-net off`) on
Fedora COPR (`dandiccf/cirrove`, chroots `fedora-43-x86_64` and
`fedora-44-x86_64`), and passed clean SELinux-Enforcing Fedora 44 Workstation
VM installation, reboot, offline pending-edit upgrade, `dnf downgrade` rollback
and clean uninstall checks
([record](benchmarks/apt-and-copr-live-channels-2026-12-27.md)).

### Reviewing bundled RPM sources

The Fedora job is configured to create a separate `rpm-source-review`
artifact after RPM preparation. To reproduce it with Python 3.11 or newer,
set `work` to a new absolute private directory and `tree` to the unpacked
project after `rpmbuild -rp`. Run from the development checkout.

```sh
(
  cd "$tree" || exit 1
  export CARGO_HOME="$work/empty-cargo"
  cargo metadata --format-version 1 --frozen > "$work/metadata.json" &&
  cargo tree --frozen --workspace --target x86_64-unknown-linux-gnu \
    --edges normal,build --prefix none --format '{p}' > "$work/build-tree"
) &&
python3 scripts/rpm-source-inventory.py "$tree" --metadata "$work/metadata.json" \
  --build-tree "$work/build-tree" > "$work/inventory.json"
```

The [inventory](../scripts/rpm-source-inventory.py) compares directory
names, manifest identities and declared registry package checksums against
Cargo.lock. It compares all non-workspace names and versions with Cargo's
resolution. It records the manifest license expression or license file and
relative paths to matching notices and prebuilt binaries (by filename or common
binary header, rejecting symbolic links) at any depth.
It does not recompute the original crate archives or inspect the contents of license texts. Build, test and
platform-specific sources are included regardless of which binaries use them.

On 22 December 2026 both tarballs matched the contents of the local
`cirrove-0.5.1-1.fc42.src.rpm` built from `52503d41`. All 453 registry
packages and the local `vendor/srp` dependency matched the offline resolution.
The inventory contained 28 distinct license declaration strings.
Two runs produced identical output. The SHA-256 digests were
`f5c65f6ae9ff52c3c2f393f198b85ea0cdcd12d670c6c180e06ef807f6c19ba5`
for the SRPM and
`f0bfa50667554aae6f166a33bdd23b5ee7389229e64ce3d5ffddbd7e8646b6dc`
for the original top-level inventory. The expanded inventory, including
nested notices and `in_build_tree`, reproduced twice with SHA-256
`175b728af445f9023c17e63c4a63e69d96e347b3b353559246cab458906fba28`.

The x86_64 Linux normal and build dependency tree selected 361 of the
454 third-party versions. Together with 11 workspace crates, the names
and versions exactly matched all 372 distinct compilation entries in the
local Fedora 42 rebuild log. This is a build input check. It includes
build tools and does not establish which components reached each binary.

The recursive scan found seven additional notices in four selected packages.

| Package | Additional notice paths |
| --- | --- |
| aws-lc-sys 0.45.0 | `aws-lc/LICENSE`, `aws-lc/third_party/fiat/LICENSE` |
| regex-syntax 0.8.11 | `src/unicode_tables/LICENSE-UNICODE` |
| ring 0.17.14 | `src/polyfill/once_cell/LICENSE-APACHE`, `src/polyfill/once_cell/LICENSE-MIT`, `third_party/fiat/LICENSE` |
| tracing-core 0.1.36 | `src/spin/LICENSE` |

Fifteen package versions had a license declaration but no matching
filename at any depth beginning with LICENSE, LICENCE, COPYING, COPYRIGHT, NOTICE or
UNLICENSE. All 15 were outside this build tree but remain in the SRPM.
Check their upstream terms during source review. This filename check alone cannot determine compliance.

`block 0.1.6`, `defmt-parser 1.0.0`, `jni 0.22.4`, `jni-macros 0.22.4`, `jni-sys-macros 0.4.1`, `malloc_buf 0.0.6`, `objc-foundation 0.1.1`, `objc_id 0.1.1`, `r-efi 5.3.0`, `r-efi 6.0.0`, `rsqlite-vfs 0.2.0`, `rustls-platform-verifier-android 0.1.1`, `valuable 0.1.1`, `winapi-i686-pc-windows-gnu 0.4.0`, `winapi-x86_64-pc-windows-gnu 0.4.0`.

Before a COPR submission, review the actual shipped components and
required notices against the intended source and binary packages.
For a Linux x86_64 COPR candidate, build with
`scripts/build-rpm-package.sh --offline-srpm --copr "$work/srpm"`, then add
`--enforce-copr-policy` to the inventory command above. It requires the
[permissive license policy](../scripts/licence_policy.py) and an empty
`prebuilt_binaries` list for every selected version, including build tools.
Omit the flag for a full inventory even when the policy fails. See the
[reviewed exclusions and remaining sources](apt-and-copr-publication-plan.md#34-optional-offline-vendor-tarball-pruning).

## Local APT channel test

The development tree stages Ubuntu 24.04 and 26.04 LTS amd64 snapshots for
local verification and the signed HTTPS repository at
`https://dandiccf.github.io/cirrove-apt` ([live validation record](benchmarks/apt-and-copr-live-channels-2026-12-27.md)).
[stage-apt.sh](../scripts/stage-apt.sh)
requires matching core and desktop packages, including the desktop's exact
dependency on the core version. One shared pool feeds identical package
indexes under `dists/noble` and `dists/resolute`. Each suite has its own
by-hash directory and unsigned Release with a seven-day `Valid-Until`.
Sign both suites, refresh every 72 hours and monitor expiry daily ([apt-and-copr-publication-plan.md](apt-and-copr-publication-plan.md#23-seven-day-valid-until-metadata-refresh-automation)).

To retain downloads for clients that already have a previous index, supply
each trusted, still-supported snapshot explicitly. Use a new directory for
each release. The source snapshots must come from the same staging process.

```sh
scripts/stage-apt.sh --previous "$old" "$new" "$core_deb" "$desktop_deb"
```

Repeat `--previous` for every earlier version that must remain available.
The script checks each older package against its index and each index
against its suite's Release file. A previous snapshot must include `noble`.
When `resolute` is absent, staging creates it with just the current indexes.
When present, its plain and compressed indexes must agree with `noble`
after decompression. Staging retains each suite's previous indexes by hash.
It does not authenticate the input snapshots.
The new Packages index advertises each supplied pair and the newest pair
from each named snapshot. To start from verified packages alone, pass
additional core/desktop pairs after the first. Each pair must have a unique
regular release version (`X.Y.Z-R`). Only test fixtures use `--allow-prerelease`.

For clients midway through an update, staging also retains the named snapshots'
plain and compressed indexes [by hash](https://manpages.debian.org/bookworm/apt/sources.list.5.en.html#THE_DEB_AND_DEB-SRC_TYPES:_OPTIONS)
and all packages they reference. Passing just the immediately preceding
snapshot advertises N and N-1 while keeping N-2 downloadable through its
old index for the transition. Old signatures stay behind.

Run the [channel test](../scripts/test-apt-channel.sh) as an unprivileged user
with APT, dpkg-dev and GnuPG on an isolated Ubuntu builder. Use a fresh private
directory outside any cloud mount. The directory retains two disposable test
keys and must never be published or used for production signing.

```sh
work=$(mktemp -d)
scripts/test-apt-channel.sh all "$work" target/deb/cirrove_*.deb target/deb/cirrove-desktop_*.deb
```

For each suite the test simulates an upgrade and a pinned downgrade between two
empty package pairs using one signed index. After the switch it verifies
the supplied candidates and downloads, models that pair as installed, then
resolves and downloads the retained pair from the new index.

On 22 December 2026 the local test used the archived Canary 2 package pair
`0.2.0~dev.r1024.gcab2051-1` and APT 2.8.4 in a network-isolated Ubuntu 24.04
container. GnuPG ran separately on the host with a fresh test home and
two one-day test keys. The test rejected a core package supplied as the desktop.
APT rejected the unsigned file repository. After signing InRelease, a
separate APT client using [Signed-By](https://manpages.ubuntu.com/manpages/noble/en/man5/sources.list.5.html)
selected both candidates over simulated installed versions `0.0.1-1`.
Both downloads matched the input packages byte for byte. No package was
installed. The Debian CI job now includes this check for its own pair.
A local Canary fixture provides no approval to distribute a prerelease
on the regular channel.

The two-snapshot test reproduced a missing package after a local switch.
With retention enabled, APT read the older signed InRelease while only the
new snapshot's by-hash directory was accessible for index downloads. It
selected `0.0.2-1` and retrieved both empty test packages from the new
snapshot after a symlink switch. The same client refreshed its lists and
downloaded the archived Canary pair. All four downloads matched their
inputs. Staging rejected a previous snapshot with the same version as the
new one. This test exercises a local file repository and simulated installed
state. It does not exercise HTTP caches or run package installation scripts.

### Local signing key transition

The 22 December 2026 test used separate signers for the earlier and current
snapshots. The original single-signer test accepted the second snapshot
with the first key alone, so it could not demonstrate a key transition.
With two signers the isolated clients produced the following results.

| Client keyring | Earlier snapshot | Current snapshot |
| --- | --- | --- |
| Earlier key only | Selected both earlier packages | Rejected the signer and kept both earlier candidates |
| Both keys | Selected both earlier packages | Updated both candidates and downloaded matching packages |
| Successor only | Rejected the retired signer | Selected both current packages |

The negative cases required APT's missing-key diagnostic. The successful
retry used the same client lists and a replacement test keyring. Separate
fresh clients checked the successor and the retired signer. This simulates
key distribution by copying public keys into private fixture directories.
It does not exercise production key delivery or revocation.

The test also checked the seven-day validity interval. A fresh client
accepted the current Release and another with the same trusted signer
rejected a copy whose Date and Valid-Until were eight days earlier.
The package indexes were identical. APT explicitly reported expired
metadata. The host clock was unchanged.

Before publishing, choose the host and signing custodians, verify the release
artifacts and provenance, and approve a production key distribution, rotation
and revocation procedure. Validate metadata refresh before expiry and atomic
publication, including retention of packages referenced by older indexes.
Exercise a real supported-version upgrade, rollback and key transition on a
clean client. Record that evidence separately for each supported distribution.

## Arch

### Signed Pacman repository

The [Cirrove Arch repository](https://github.com/Dandiccf/cirrove-arch)
publishes the three x86_64 packages from GitHub Releases. Follow the
[key verification instructions](../README.md#omarchy-and-arch-linux) before
enabling it. Check the primary fingerprint independently. Locally signing
the primary with [pacman-key](https://man.archlinux.org/man/pacman-key.8.en)
grants trust across Pacman's system keyring.

| Ed25519 key | Fingerprint | Scheduled expiry (UTC) |
| --- | --- | --- |
| Certification primary | `349641EC7A4E5CB5BAC6DFD4683B4518363F0F47` | 2029-12-31 |
| Signing subkey | `2BECE70530E4BE2C885429AFCE9E4E517595688B` | 2028-01-01 |

The public key is available in [binary](https://dandiccf.github.io/cirrove-arch/cirrove-arch-keyring.gpg)
and [ASCII-armored](https://dandiccf.github.io/cirrove-arch/cirrove-arch-keyring.asc)
form. After verifying and locally signing it, append this section once after
the distribution repositories in `/etc/pacman.conf`. Leave `$arch` literal.

```ini
[cirrove]
SigLevel = Required TrustedOnly
Server = https://dandiccf.github.io/cirrove-arch/$arch
```

Run `sudo pacman -Syu cirrove cirrove-desktop` for the desktop and tray.
Add `cirrove-dolphin` to that command for KDE Dolphin, or use
`sudo pacman -Syu cirrove` for the service and CLI alone. Subsequent
`sudo pacman -Syu` upgrades include Cirrove. Follow the
[service restart instructions](../README.md#update-cirrove) after upgrading.
If verification fails, keep the [signature requirements](https://man.archlinux.org/man/pacman.conf.5.en)
enabled and check the [key rotation and recovery instructions](https://github.com/Dandiccf/cirrove-arch/blob/main/SECURITY.md).

The [publication run](https://github.com/Dandiccf/cirrove-arch/actions/runs/53127937730)
indexed `0.9.3-1` and retained `0.9.2-1` files for clients with the previous
database. The [live monitor](https://github.com/Dandiccf/cirrove-arch/actions/runs/53128076016)
checked the HTTPS repository. An Arch container verified signed downloads of
all three packages. The [local channel test](#local-signed-pacman-channel-test)
uses synthetic packages for installation and upgrades. A full desktop upgrade
and rollback through this channel remain unverified. CachyOS and EndeavourOS
are [untested](compatibility.md#desktops-and-distributions).

### Direct packages and local builds

For a direct installation, verify the [GitHub Release packages](../README.md#install-cirrove)
and use `sudo pacman -U` with the exact paths. The
[cirrove and cirrove-bin recipes](https://github.com/Dandiccf/cirrove-arch/tree/main/aur)
are available for AUR maintainers to adopt. They are hosted on GitHub and
do not require an AUR account to build locally.

`packaging/arch/PKGBUILD` builds three packages from one source, because a
headless host should be able to install the daemon without a desktop library:

| Package | Contents | Depends on |
| --- | --- | --- |
| `cirrove` | `/usr/bin/cirroved`, `/usr/bin/cirrove`, `/usr/lib/systemd/user/cirroved.service`, S3 and WebDAV bundles under `/usr/lib/cirrove/plugins/`, optional Yazi plugin, licence | `fuse3` for mounting and `xdg-utils` for browser sign-in. Optional extras include a Secret Service keyring, Bubblewrap for plugin isolation, and Yazi with Python 3. |
| `cirrove-desktop` | `/usr/bin/cirrove-desktop`, `/usr/bin/cirrove-tray`, desktop and `/etc/xdg/autostart` entries, hicolor icons, translations, AppStream metainfo, Files extension under `/usr/share/nautilus-python/extensions/`, Nemo and Thunar extensions, optional Omarchy bar panel, licence | `cirrove`, `gtk4` and `libadwaita`. Optional extras include GNOME AppIndicator, `nautilus-python`, `nemo-python`, `thunarx-python` and Python 3 for the panel installer. |
| `cirrove-dolphin` | KF6 context-menu and overlay-icon plugins under Qt's plugin directory, licence | `cirrove-desktop` for the shared icons and translations, plus Qt 6, KIO and KI18n; optional unless Dolphin integration is wanted |

The optional integrations use these package paths.

- `cirrove` ships the [Yazi](yazi.md) installer at
  `/usr/lib/cirrove/cirrove-yazi-plugin` and the plugin sources under
  `/usr/share/cirrove/yazi/cirrove.yazi/`.
- `cirrove-desktop` installs the [Nemo](nemo.md) and
  [Thunar](thunar.md) extensions at `/usr/share/nemo-python/extensions/cirrove.py`
  and `/usr/share/thunarx-python/extensions/cirrove.py`, respectively.
- The Arch desktop package installs [Folio](folio.md) at
  `/usr/share/folio/plugins/cirrove/`.
- `cirrove-desktop` ships the [Omarchy bar panel](desktop.md#native-omarchy-bar-panel)
  under `/usr/share/cirrove/omarchy/io.github.dandiccf.cirrove/`. Enable it as your user with
  `/usr/lib/cirrove/cirrove-omarchy-panel enable`.

The PKGBUILD is written for a tagged release and downloads the tarball by
version. For development, `scripts/build-arch-package.sh` builds HEAD: it
reads `pkgver` from `HEAD:packaging/arch/PKGBUILD` (appending
`.r<commits>.g<hash>` when `pkgver` ends in `dev`, or keeping the plain
`X.Y.Z` version otherwise -- so when `PKGBUILD` carries a plain version such
as `0.5.1`, the resulting filename is not distinguishable from a release build
by version string alone), archives the commit under the name the source line
expects, rewrites the archive SHA-256 in a temporary `PKGBUILD`, and points
makepkg at the archive.
It then lists each package and fails if a file is missing or the daemon package
has acquired a desktop dependency. It builds the commit, not the working copy;
uncommitted edits are not in the package, and it says so.

```sh
scripts/build-arch-package.sh
# Install the exact package paths printed at the end of the build (avoid
# wildcards, which also match -debug packages and older builds in target/arch/):
sudo pacman -U target/arch/cirrove-<ver>-1-x86_64.pkg.tar.zst \
  target/arch/cirrove-desktop-<ver>-1-x86_64.pkg.tar.zst
# For a fresh install only. For a developer install, see below.
systemctl --user enable --now cirroved.service
cirrove status
```

### Switching from a developer install

Switching to the packaged service temporarily unmounts your drives.
Close files on those drives and let transfers finish first. After installing
the packages through the repository or with `sudo pacman -U`, run
`scripts/switch-to-package.sh` from the checkout as your user in place of
the `systemctl` command above, then check `cirrove status`. The script
checks compatibility, removes developer files that shadow the packages
(including entries in both `$XDG_DATA_HOME` and `~/.local/share`) and starts
the packaged unit with `/usr/bin/cirroved`. It retains accounts, credentials
and the journal under `~/.local/state/cirrove`.

For a developer install with a custom `XDG_DATA_HOME`, launch the translated
window with `CIRROVE_LOCALE_DIR="$XDG_DATA_HOME/locale" cirrove-desktop`.
The packaged window finds its translations under `/usr/share/locale` automatically.

### Removal and CI checks

`pacman -R cirrove-dolphin cirrove-desktop cirrove` removes only package-owned files. The state
directory, the keyring entries and any unsent bytes in the journal stay, which
is the retention the milestone asks for; removing an account from settings
(`cirrove forget` per disabled account) moves its account directory aside
under `removed/` without touching keyring entries, and `cirrove local-data
--discard-removed` permanently deletes all set-aside directories in that state
root. Never delete local state through a mounted path.

CI's `arch-package` job does the build in an `archlinux:base-devel` container as
an unprivileged user with the distribution's rust, installs all three packages,
runs the binaries, validates the desktop entries and metainfo from their
installed locations, removes the packages, and checks nothing package-owned
survived. A container has no login session: it shows the packages are correct,
not that the service starts at login.

### Local signed Pacman channel test

On an x86_64 host with Podman and a cached `docker.io/library/archlinux:base-devel`
image containing Python 3, run [the channel test](../scripts/test-arch-channel.sh)
separately from `scripts/check.sh`, which checks the two scripts' Bash syntax.

```bash
scripts/test-arch-channel.sh
# Optionally also verify downloads of the original 0.9.3 release artifacts.
scripts/test-arch-channel.sh ./cirrove{,-desktop,-dolphin}-0.9.3-1-x86_64.pkg.tar.zst
```

The test uses `--pull=never --network=none` and serves HTTP on container
loopback. Disposable Pacman roots trust locally certified Ed25519 keys with
`SigLevel = Required`. Only synthetic packages are installed. Tests cover
upgrades, a client with a cached database, signer rotation, missing signatures
and altered bytes. The optional release inputs are mounted read-only and
compared byte for byte after download. This exercises no public channel.

To stage a snapshot on Arch, first verify the release artifacts' provenance
and authenticate each previous snapshot. Use a dedicated `GNUPGHOME` containing
only the exported signing subkey and a `sec#` primary stub.

```bash
scripts/stage-arch-repo.sh --sign-key "$SUBKEY_FPR" --previous "$old" \
  "$new" "$core" "$desktop" "$dolphin"
(cd "$new/x86_64" && sha256sum --check SHA256SUMS)
```

[Staging](../scripts/stage-arch-repo.sh) requires a new directory. Omit
`--sign-key` for an unsigned dry run. The two indexes advertise only the
new triplet. Repeat `--previous` for each still-supported snapshot to retain
the three packages and signatures referenced by its database. Omit it for
the first snapshot. Each retained package must match its database entry
and be strictly older. The output uses regular files for the short database
names and their signatures so a static host can serve them directly.

The recipe pins desktop to core and Dolphin to desktop at exactly
`pkgver-pkgrel`. Supply `--allow-unpinned-legacy-depends` only when staging or
retaining verified older releases such as 0.9.3 that declared those dependencies
without versions. The flag still rejects missing, conflicting and incorrect
pins. Reserve `--allow-prerelease` for development snapshots.

## Real desktops, in virtual machines

CI's containers prove the packages; they have no login session, no display
manager, no shell to show a tray in. For that there are throwaway desktop
machines on the development host, installed without a hand on them and
checked by a script, so the run is the same each time and a person's
attention goes to the screenshots rather than the clicking.

- `scripts/vm/run.sh <ubuntu|fedora|arch> install` installs Ubuntu 24.04 Desktop
  (Subiquity autoinstall) or Fedora Workstation (anaconda kickstart) into a
  QEMU/KVM machine: nothing needs root, the installer's answers are served
  over HTTP on the address the guest sees as its gateway, the kernel and
  initrd come out of the ISO with `bsdtar` so no boot menu is ever driven.
  The test account logs in automatically and can sudo without a password;
  the machine is not meant to be kept. Arch is the third, and the odd one:
  archiso has no kickstart and no autoinstall, and its `script=` boot
  parameter is the only unattended hook there is -- `scripts/vm/arch/install.sh`
  is what it runs.
- `scripts/vm/check.sh <ubuntu|fedora|arch>` boots it, installs the packages CI
  built,
  starts the service as the user, starts the tray the way the autostart
  entry will and reads it back from the shell's StatusNotifierWatcher, opens
  Files with the extension, reboots and looks again, removes the packages and
  checks nothing package-owned survived -- a screenshot at each stage,
  under `~/Work/cirrove-vms/<distro>/checks/`. It clears the machine's package
  directory before downloading, because one checked before still holds the
  previous run's packages: `pacman -U ./pkgs/*` refuses the lot as duplicate
  targets, and apt and dnf would silently install the newest rather than what
  was just fetched.
- `scripts/vm/qmp.py` is the hand on the machine: a screenshot, a key, a
  click, the power button, through QEMU's monitor socket.

What the checks cannot do is sign in: that is a person's browser and
credentials. Run the machine with a window (`CIRROVE_VM_DISPLAY=gtk
scripts/vm/run.sh <distro> boot`), sign in there, and the tray -- Passive
without an account, which a shell hides -- gets its icon. One thing the
first attempt found: the test account logs in automatically, so no keyring
is ever unlocked and there is no default one to keep the grant in --
`echo -n cirrove | gnome-keyring-daemon --unlock` in the session creates it
for this unattended VM fixture; on a real desktop with automatic login, the
session prompts to create or unlock the keyring when Cirrove connects.

**Fedora 44 Workstation, 2026-09-13:** everything above passed on a clean
machine: the fc42-built rpms install on 44, the service runs as the user,
the tray registers with GNOME's watcher through the AppIndicator extension
(installed by the package's recommendation, enabled by the user -- or here,
by the check in the user's place), Files loads the extension, the tray comes
back after a reboot from the packaged autostart entry, `dnf remove` leaves
the state directory and nothing else. Not seen: an icon in the top bar,
for want of an account. Fedora 44 is what "current Fedora" meant on the day;
CI's container was 42, and the packages built there installed on 44 without
complaint.

**What the Arch machine itself lacked, 2026-09-15:** applications. It was
pacstrapped with a shell, a file manager and a terminal, which is enough to
install a package and read a tray icon and not enough to use a drive: the owner
signed in, reached a mounted OneDrive and could not open a text file. A cloud
filesystem is judged by what opens out of it, so the fixture now installs a text
editor, an image and a document viewer and LibreOffice. Not xdg-utils, which the
package under test must bring itself.

**What the Arch sign-in found, 2026-09-15:** `xdg-utils` was an `optdepends`
here and a `Recommends` on the other two, described as being "for the command
line". It is neither optional nor only for the command line: connecting an
account opens the provider's sign-in in a browser, and `xdg-open` is how both
the window and the CLI do that. On Arch, which does not install optional
dependencies, that made a fresh install unable to connect an account at all --
the window's Sign in with Microsoft button answered "could not start the
browser: No such file or directory (os error 2)", which names neither the
program nor the package. It is a hard dependency in all three families now, and
the message names `xdg-utils`. Fedora and Debian pull it in with any desktop,
which is why two clean-machine runs and a year of development never showed it:
the one distribution that does not install what it merely recommends is the one
that found it, in the hands of a person pressing a button.

**Arch, 2026-09-15:** the same again on a clean Arch machine, this time from a
script rather than by hand: the CI-built packages install with pacman, both
desktop entries and the metainfo validate, the service runs as the user, the
tray names its own icon, all of it is back after a reboot from the packaged
autostart alone, and `pacman -Rns` leaves nothing named cirrove under `/usr` or
`/etc`. The two desktop dependencies are `optdepends` here and are absent before
and after, which is the distribution's convention -- pacman prints them at
install time -- and is now visible in every run rather than in one person's
notes.

**Ubuntu 24.04.4 Desktop, 2026-09-13:** the same, on a clean machine
installed by autoinstall: the CI-built debs install with apt, the service
runs as the user, the tray registers with the watcher Ubuntu's own
AppIndicator extension provides (enabled in the Ubuntu session by default,
so nothing to enable), Files loads the extension, the tray comes back after
a reboot, `apt purge` leaves the state directory and nothing else. The tray
was Passive throughout, again for want of an account.

## Dependency and security review

What is reviewed, and where the review is repeated so it does not go stale:

- **Advisories.** The [CI job](../.github/workflows/ci.yml)
  `dependency-audit` runs `cargo audit`. On 26 December 2026, after upgrading
  `secret-service` to 6.0.0 and `zbus` to 6.9.0 (eliminating the `zbus` 5.x
  unmaintained notices), the [audit configuration](../.cargo/audit.toml) lists
  two entries — `RUSTSEC-2023-0071` (`rsa` private-key timing side channel;
  Cirrove uses `openidconnect` 4.1.0 for public-key ID-token signature
  verification only) and `RUSTSEC-2026-0543` (`chrono` informational
  unmaintained notice, pending upstream `openidconnect` and `oauth2` 5.0.0
  migration) — and records the reason and when to revisit each.
  The development [lockfile](../Cargo.lock) lists a single `crypto-bigint`
  version, 0.7.11, and a single `zbus` version, 6.9.0.
- **Licences.** On 26 December 2026 the offline
  [licence check](../scripts/licence-check.py) accepted the declared
  licence expressions of 446 packages outside the workspace in locked
  Cargo metadata. CI repeats this check. The count covers the development
  checkout. Review bundled sources for distribution separately.

- **Unsafe code.** `unsafe_code = "forbid"` across ten of the eleven workspace
  crates; [`cirrove-allocator`](../crates/cirrove-allocator/src/lib.rs) sets
  `deny` and allows three audited glibc `libc::mallinfo2` and
  `libc::malloc_trim` calls to return freed arena pages after large
  traversals. The FUSE, SQLite and TLS surfaces are reached through external
  crates that carry their own unsafe.
- **Local storage.** [OAuth grants](../crates/cirrove-auth/src/lib.rs) use
  the desktop Secret Service. [Native iCloud sessions](../crates/cirrove-icloud/src/sealed_session.rs)
  and [iCloud upload checkpoints](../crates/cirrove-service/src/manager.rs)
  use sealed files with keys in the keyring. The service defaults to a
  control socket under `$XDG_RUNTIME_DIR` and uses private directories
  for the socket and state. The packaged daemon runs as the user and
  uses the distribution's `fusermount3`.

The [reporting policy](../SECURITY.md) describes the data to keep private.
On 25 December 2026 a cross-provider [independent security review](security-review-2026-12-25.md)
(`Claude Opus 5.6`, base commit `52503d41` plus working-tree fixes) audited
all eleven workspace crates, package definitions and file-manager extensions
and exercised isolated `bwrap` probes across sign-in, storage of local data,
mounted writes and control-socket boundaries, diagnostic output and package
updates. It records the binary and 666-file source-manifest digests, resolved
findings (`F1`–`F4`, `N1`–`N3`, `I2`, `I3`, `I8`), accepted informational notes
(`I1`, `I4`–`I7`) and scope exclusions. Sensitive probe logs remain in private
local storage. The
[local APT tests](#local-apt-channel-test) exercise test keys. They cannot
establish production signing or an independent review of a public channel.

## What blocks the first release, and what does not

Every open row in the [acceptance ledger](acceptance-ledger.json) carries a
decision -- `blocks_release` is `yes` or `no`, and a `no` carries its reason --
so "is it ready" has one answer rather than fifty-four, and the answer cannot
go stale. `scripts/acceptance-ledger.py --blockers` prints both lists, and the
script refuses an open row with no decision and a `no` with no reason. This
paragraph used to be the list itself, written by hand, and it had already
drifted: it named localization and the recent-activity view as not blocking
after both were done.

**The test is not "is this unfinished"** -- everything open is -- **but "would
a person reasonably say you shipped 1.0 with this broken".** A row blocks when
the core job needs a capability that is not there: connecting a drive, seeing
and opening files, keeping some offline, being told the truth about what has
and has not reached the cloud, installing and removing cleanly on a declared
platform. A row does not block when the capability exists and is asserted and
only an outside verification is missing, when it is breadth beyond the agreed
scope, or when its absence is honestly written down where a user will meet it.

See [M6](product-milestones.md#6-installable-onedrive-10) for the current
acceptance decisions. The original September counts predate the installation
trials and the split into individual checks.

## Supported versions

0.9.3 is the current regular release. Cirrove supports the previous release,
0.9.2, for one release cycle. The x86_64 targets are Ubuntu 24.04 and
26.04 LTS, Fedora 44 and 45, and current Arch. The desktop minimum remains
GTK 4.14 and libadwaita 1.5. See the
[user guide](user-guide.md#supported-versions).

Starting with 0.9.3, GitHub Release RPMs are built on Fedora 45 (RPMs from
0.5.0 through 0.9.2 were built on Fedora 42). The
[desktop trials](#real-desktops-in-virtual-machines) record the actual
systems tested. For example, the September 2026 Fedora 44 installation
trial used earlier RPMs built on Fedora 42. That trial predates 0.5.0.

## Locked rebuild comparison

On 2026-12-22 two fresh extractions of the published `v0.5.0` tag built with
`cargo build --frozen --release --workspace` produced byte-identical copies of
`cirrove`, `cirroved`, `cirrove-desktop` and `cirrove-tray`
([2026-12-22 comparison](benchmarks/release-binary-rebuild-2026-12-22.json)).
On 2026-12-26 the same exclusive two-arm comparison on Btrfs repeated across two
independent extractions of the published `v0.5.1.tar.gz` archive under distinct
source, `TMPDIR`/`SQLITE_TMPDIR` and `CARGO_TARGET_DIR` paths, again producing
byte-identical copies of all four release executables
([2026-12-26 comparison](benchmarks/release-binary-rebuild-2026-12-26.json)).
Both runs record the source archive, lockfile, compiler, environment and SHA-256
digests, sharing the host, Cargo registry cache and system libraries.

The [earlier Arch comparison](validation.md) found differences between CI and
local packages with different registry paths and debug settings. This run leaves
that cross-builder question open. It did not compare published binaries, package
archives or Dolphin plugins.

## Milestone-6 acceptance gates

The [product checklist](product-milestones.md#6-installable-onedrive-10) owns
M6 status. The following checks apply again to each new release. Prior VM
runs cover the versions listed in the [compatibility matrix](compatibility.md#desktops-and-distributions).

- Build from the same tag and locked inputs. Publish source, checksums and
  provenance. Record independent rebuild comparisons separately.
- Check dependencies and file ownership with native package tools. Installation
  must work without a compiler.
- On clean Arch, Ubuntu and Fedora desktops, verify sign-in, keyring, FUSE,
  file access, service startup and reboot with system protections enabled.
- Upgrade from the previous supported release. Check interrupted writes,
  schema compatibility and rollback before enabling updates.
- Verify artifact delivery and the supported-version policy. Check repository
  signing and key rotation when deploying Pacman, APT or COPR channels (see the
  [Arch signing policy](https://github.com/Dandiccf/cirrove-arch/blob/main/SECURITY.md),
  [APT and COPR publication plan](apt-and-copr-publication-plan.md) and the
  [OneDrive 1.0 release-readiness runbook](onedrive-1.0-release-readiness.md)).
- Verify removal retains accounts, credentials and unsent bytes unless the
  user explicitly chooses removal. Package scripts must never delete through a mount.
- Publish installation, upgrade, diagnostic and removal instructions for the
  tag and identify unsupported versions and architectures.

Arch remains a development target, not the sole release gate. General Linux
OneDrive 1.0 requires the declared native-package matrix to pass. Portable desktop
formats can be evaluated later, but do not replace validating a host FUSE daemon,
its user service and file-manager integration.
