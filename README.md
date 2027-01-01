<p align="center">
  <img src="docs/assets/cirrove-github-hero.svg" alt="Cirrove connects five cloud services to your Linux folders." width="100%">
</p>

<p align="center">
  <a href="https://cirrove.org"><strong>Website</strong></a> ·
  <a href="https://github.com/Dandiccf/cirrove/releases/latest"><strong>Download Cirrove</strong></a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#install-cirrove">Install and update</a> ·
  <a href="#cloud-services">Cloud services</a> ·
  <a href="#file-manager-plugins">File managers</a> ·
  <a href="#external-provider-plugins--coding-agent-specification">Plugins</a> ·
  <a href="docs/user-guide.md">User guide</a> ·
  <a href="docs/compatibility.md">Compatibility</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

Cirrove mounts your cloud drives as ordinary folders on Linux. Browse from a
local index, open files in your usual apps, and keep selected files or folders
available offline. A native settings window and tray put your connections and
transfers in one place.

## Screenshots

Rendered directly from the native GTK4/Libadwaita, Folio 4.6, Yazi/Foot and
Quickshell toolkits at `@2x` HiDPI using synthetic sample drives
(`scripts/render-screenshots.py`).

| Native GTK4 multi-cloud overview & live transfers | Offline pins & ETag conflict preservation |
| --- | --- |
| ![Cirrove GTK4 overview showing five mounted drives and recent activity](site/assets/screenshots/gtk4-drives-overview.png) | ![Expanded Cirrove drive card showing Keep both copies conflict recovery and Keep Offline progress](site/assets/screenshots/gtk4-conflict-recovery.png) |
| **Declarative GTK4 external plugin setup (`manifest.json`)** | **Confirmed cloud sharing dialog (`cirrove share --dialog`)** |
| ![Cirrove Connect a drive wizard showing WebDAV plugin fields](site/assets/screenshots/gtk4-plugin-wizard.png) | ![Cirrove Manage Sharing dialog showing confirmed link creation](site/assets/screenshots/gtk4-manage-sharing.png) |
| **Folio 4.6 on Omarchy (Cirrove sidebar & availability)** | **Yazi terminal & headless SSH (`cirrove.yazi`)** |
| ![Folio 4.6 file manager showing Cirrove sidebar drives and cached availability](site/assets/screenshots/folio-omarchy-files.png) | ![Yazi terminal file manager showing Kept, Fetching and On demand badges](site/assets/screenshots/yazi-terminal-cloud.png) |

## Cloud services

Cirrove 0.9.3 includes five built-in services. Connections start read-only
unless you opt in to changes. The [compatibility matrix](docs/compatibility.md)
separates bounded live trials from synthetic tests. OneDrive folder moves,
non-iWork iCloud `package_token` bundle guards, writes to Dropbox shares and
Nextcloud group folders, and native sharing links have fixture coverage only.

| Service and setup | Core features | Features and limits |
| --- | --- | --- |
| [OneDrive](docs/onedrive-setup.md) | Ordinary-file writes, linked libraries and SharePoint discovery via `cirrove connect --sharepoint-site`. | Rename or move ordinary folders within a drive, preview Personal conflict copies with `keep-both --check` and enter a SharePoint site URL in GTK4. |
| [Google Drive](docs/google-drive.md) | Ordinary-file writes and folder moves in My Drive and selected Shared Drives. Read-only shortcuts and Docs, Sheets and Slides exports. | Drawings (`.gdraw` to SVG, PNG or PDF), Workspace domain links with `allowFileDiscovery: false` and mounted shortcut write protection. Conditional folder trash checks the strong ETag after the child scan. A concurrent addition can still race removal. |
| [iCloud Drive](docs/user-guide.md#icloud-development-preview) | Native Apple sign-in (preview) and opt-in ordinary-file writes. See the [tested iWork workflows](#icloud-integration-progress). | **Open in Browser** checks the selection and opens the iCloud Drive landing page. On `main` (`1.0.0-dev`), ordinary `DATA` conflicts also support **Keep both copies** (`keep-both --check`, [live-tested in one disposable folder](docs/benchmarks/icloud-keep-both-vault-and-polling-live-2027-01-01.md)), while non-iWork `package_token` bundle guards have synthetic fixture coverage. |
| [Dropbox](docs/dropbox.md) | Personal home with browser sign-in, opt-in writes and separate shared-folder mounts. | Opt-in writes on eligible mounted shares and confirmed view-only links with both sharing scopes. |
| [Nextcloud](docs/nextcloud.md) | Home files and opt-in ordinary-file writes on your HTTPS server. | Fast root ETag watch (`Depth: 0`, including `oc:etag`) and `<oc:permissions>` checks for shares and group folders. The adapter option `NextcloudProvider::with_index_php_urls` allows `/index.php/f/<id>` without automatic fallback or a UI toggle. |

## External Provider Plugins & Coding-Agent Specification

Cirrove 0.9.2 lets you connect and manage external drives in the
[GTK4 window](docs/desktop.md#external-provider-plugins). In **Connect a drive**,
choose a bundled plugin or use **Install plugin folder…** for a reviewed
third-party bundle. Cirrove builds the form from the plugin’s `fields`
declaration. If the plugin offers several collections, choose one to mount.
On a saved drive, use **Sign in again** to update credentials and **Access**
to switch between read-only and **Allow changes** where supported.
All 652 desktop messages are available in German. The [plugin CLI](docs/plugin-authoring.md#verify-install-and-connect)
also supports installation and connection. Verification stays on the CLI.
Plugin `oauth2_pkce` sign-in remains unavailable.

The official plugins run without desktop libraries in the Arch, Ubuntu and
Fedora core packages. Both have synthetic coverage only. Start read-only
and check conditional writes on each server. Deletion may be irreversible.

| Bundled plugin | What you can connect |
| --- | --- |
| [S3-compatible storage](crates/cirrove-s3) (`ext.cirrove.s3`) | A bucket and optional prefix on AWS S3, Cloudflare R2, Backblaze B2, Hetzner Object Storage or MinIO. |
| [WebDAV storage](docs/webdav.md) (`ext.cirrove.webdav`) | An RFC 4918 HTTPS collection or subfolder. Stream and pin files with byte ranges and strong ETags. Renames and moves change item IDs, so the plugin refuses them. It also refuses folder deletion because RFC 4918 collection `DELETE` is recursive. |

A v1 provider runs in its own process and supplies metadata and file
ranges. Cirrove handles FUSE, the local index, cache, offline pins and
recovery. The host pins the executable’s SHA-256, clears inherited
environment variables and supports a Bubblewrap
(`bwrap`) sandbox. The daemon brokers keyring access.
**Review the publisher before verification.**
A plugin sees the credentials and data you supply. Check that `bwrap` works
first. The CLI and daemon grant the plugin your filesystem access if the
namespace probe fails. Verification runs the executable before reporting
isolation.

**One provider, seven file managers.** A mounted
`ext.<vendor>.<name>` provider automatically inherits the installed
[integrations](#file-manager-plugins) for GNOME Files, KDE Dolphin, Nemo,
Thunar, Folio, Strata and Yazi, plus the Omarchy top-bar panel. Provider
code stays in its own process, outside file managers and desktop and terminal
shells. Implement and declare `browser_url` or `native_sharing` in
`manifest.json` for browser pages or confirmed sharing links, respectively.
The host checks returned URLs against approved HTTPS origins and the client
checks the origin again before opening a page.

1. Follow the [authoring guide](docs/plugin-authoring.md) or give any coding
   agent the [standalone specification](docs/PLUGIN_AGENT_SPEC.md) at
   [cirrove.org/PLUGIN_AGENT_SPEC.md](https://cirrove.org/PLUGIN_AGENT_SPEC.md)
   and name the provider. Start with one read-only collection and synthetic data.
2. Choose an `ext.<vendor>.<name>` ID, check the
   [v1 manifest schema](docs/schemas/plugin-manifest-v1.schema.json) and review
   the [process and trust boundaries](docs/adr/0017-external-provider-plugins.md).
3. Run the twelve loopback cases, review the executable and run
   `cirrove plugin verify ./ext.acme.archive --secret-stdin token` for the
   completed example using a synthetic read-only token. This certifies
   local conformance only. Record live-provider trials separately.
4. Built a storage adapter for Seafile, SFTP, Koofr, pCloud, Azure Blob or
   another `fields`-authenticated service? Submit a pinned 40-character commit
   through the [Cloud Plugin Submission form](https://github.com/Dandiccf/cirrove/issues/new?template=plugin_submission.yml)
   to list your repository on [cirrove.org/plugins.html](https://cirrove.org/plugins.html#directory)
   (any language) or propose an Apache-2.0 Rust adapter for official bundling.

## Install Cirrove

Choose your x86_64 distribution to install Cirrove and get updates through
[Pacman](#omarchy-and-arch-linux), [APT](#ubuntu-2404-and-2604-lts) or
[COPR](#fedora). If Cirrove is already installed, read
[Update Cirrove](#update-cirrove) first.

**For direct downloads only**, get the packages and `SHA256SUMS` from the
[latest regular release](https://github.com/Dandiccf/cirrove/releases/latest).
In the download directory, run the following command and check that every
package you intend to install reports `OK`. The examples below use
[Cirrove 0.9.3](https://github.com/Dandiccf/cirrove/releases/tag/v0.9.3).

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

### Omarchy and Arch Linux

The [signed Cirrove repository](https://github.com/Dandiccf/cirrove-arch)
provides x86_64 packages through `pacman`. If you have a developer installation,
follow the [switching instructions](docs/distribution.md#switching-from-a-developer-install)
to avoid duplicate integrations.

**1. Verify and trust the key.** Local signing gives this key system-wide
trust in Pacman's keyring. Independently confirm the primary fingerprint
`349641EC7A4E5CB5BAC6DFD4683B4518363F0F47` before proceeding.
Run this block in Bash with curl, GnuPG and an initialized Pacman keyring.
Stop if verification fails.

```bash
(
  set -euo pipefail
  expected=349641EC7A4E5CB5BAC6DFD4683B4518363F0F47
  tmp=$(mktemp -d)
  trap 'rm -f -- "$tmp/cirrove.gpg" "$tmp/pubring.kbx" "$tmp/trustdb.gpg"; rmdir "$tmp"' EXIT
  status=$(curl --fail --silent --show-error --proto '=https' --max-filesize 1048576 \
    --output "$tmp/cirrove.gpg" --write-out '%{http_code}' \
    https://dandiccf.github.io/cirrove-arch/cirrove-arch-keyring.gpg)
  test "$status" = 200
  actual=$(
    gpg --homedir "$tmp" --no-options --batch --no-autostart \
      --with-colons --show-keys "$tmp/cirrove.gpg" |
    awk -F: '
      $1 == "pub" { count++; primary=1; if ($2 ~ /[ider]/) bad=1; next }
      $1 == "sub" { primary=0 }
      $1 == "fpr" && primary { print $10; primary=0 }
      END { if (count != 1 || bad) exit 1 }
    '
  )
  test "$actual" = "$expected" || { echo "Cirrove key mismatch" >&2; exit 1; }
  printf 'Verified Cirrove key %s\n' "$actual"
  sudo pacman-key --add "$tmp/cirrove.gpg"
  sudo pacman-key --lsign-key "$expected"
)
```

**2. Enable the repository.** Run `sudoedit /etc/pacman.conf` and append
the following block once, after the distribution repositories. Keep `$arch`
literal. Pacman will require trusted signatures on the database and packages.

```ini
[cirrove]
SigLevel = Required TrustedOnly
Server = https://dandiccf.github.io/cirrove-arch/$arch
```

**3. Install with a full system upgrade.** For KDE Dolphin, append
`cirrove-dolphin` to the command. For just the service and CLI, omit
`cirrove-desktop`.

```bash
sudo pacman -Syu cirrove cirrove-desktop
```

**Direct download alternative.** To install the verified GitHub Release files
without enabling the repository, run the following command. Include
`./cirrove-dolphin-0.9.3-1-x86_64.pkg.tar.zst` in the same transaction if you
use Dolphin.

```bash
sudo pacman -U ./cirrove-0.9.3-1-x86_64.pkg.tar.zst \
  ./cirrove-desktop-0.9.3-1-x86_64.pkg.tar.zst
```

For a fresh CLI-only install, start the service with
`systemctl --user enable --now cirroved.service` and check `cirrove status`.
On Omarchy, open **Cirrove** from the app menu to connect a drive, then open
**Cirrove** or **Cloud** in Folio. To add the [native Quickshell panel](#deep-omarchy-desktop-integration)
to your top bar, run `/usr/lib/cirrove/cirrove-omarchy-panel enable`.

### Ubuntu 24.04 and 26.04 LTS

The signed APT repository uses `noble` for Ubuntu 24.04 and `resolute` for
Ubuntu 26.04. Both suites share the same `amd64` packages. These commands
verify the archive master key fingerprint and select the Ubuntu base suite,
including on derivatives such as Linux Mint.

```bash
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
test "$actual_fpr" = "$EXPECTED_FPR" || { echo "Keyring fingerprint mismatch: got $actual_fpr" >&2; rm -rf "$tmp_dir"; exit 1; }
sudo install -o root -g root -m 0644 "$tmp_dir/keyring.gpg" /usr/share/keyrings/cirrove-archive-keyring.gpg
rm -rf "$tmp_dir"

suite=$(. /etc/os-release && case "${UBUNTU_CODENAME:-${VERSION_CODENAME:-}}" in
  resolute) echo resolute ;;
  noble) echo noble ;;
  *) if [ "$ID" = ubuntu ] && dpkg --compare-versions "$VERSION_ID" ge 26.04; then echo resolute; else echo noble; fi ;;
esac)
sudo tee /etc/apt/sources.list.d/cirrove.sources >/dev/null <<EOF
Types: deb
URIs: https://dandiccf.github.io/cirrove-apt
Suites: $suite
Components: main
Architectures: amd64
Signed-By: /usr/share/keyrings/cirrove-archive-keyring.gpg
EOF

sudo apt update
sudo apt install cirrove cirrove-desktop
```

Or install downloaded release `.deb` files directly after checking `SHA256SUMS`:

```bash
sudo apt install ./cirrove_0.9.3-1_amd64.deb \
  ./cirrove-desktop_0.9.3-1_amd64.deb
```

### Fedora

The [Fedora COPR repository](https://copr.fedorainfracloud.org/coprs/dandiccf/cirrove/)
builds native `x86_64` packages offline for Fedora 44 and 45, plus Fedora 43
during the transition. Enable `dandiccf/cirrove`
(COPR signing key fingerprint `92E2FAA906BDE3EDEA800BD7D97F3B384DE2E8C2`):

```bash
sudo dnf copr enable dandiccf/cirrove
sudo dnf install cirrove cirrove-desktop
```

Add `cirrove-dolphin` if you want KDE Dolphin integration. Public COPR SRPMs
omit bundled Google OAuth secrets, so choose **Use another Google OAuth app**
for Google Drive on COPR builds or install the GitHub Release RPMs instead.

Starting with 0.9.3, GitHub Release RPMs are built on Fedora 45 (0.5.0 through
0.9.2 were built on Fedora 42). Use these filenames for the 0.9.3 download.

```bash
sudo dnf install ./cirrove-0.9.3-1.fc45.x86_64.rpm \
  ./cirrove-desktop-0.9.3-1.fc45.x86_64.rpm
```

For KDE Dolphin, add `./cirrove-dolphin-0.9.3-1.fc45.x86_64.rpm` to the same
command if you want the extension or already have it installed.

After a fresh install, open **Cirrove** from the app menu and
[connect your accounts](#connecting-your-own-accounts).

### Update Cirrove

Before upgrading, close applications using your Cirrove drives and wait for
pending transfers to finish. Your accounts and local recovery data stay in
their current directory.

- With the Arch repository enabled, use `sudo pacman -Syu` for normal updates.
- In the Cirrove window, use **Check for updates** and **Install update…**
  to verify and install GitHub Release packages with your confirmation.
- If you download the files yourself, verify them and use your distribution's
  direct package command with the new filenames. Include Dolphin if installed.

After a manual upgrade, restart the user service and check its status.

```bash
systemctl --user daemon-reload
systemctl --user restart cirroved.service
cirrove status
```

For a source or developer installation, see the
[installation methods](docs/development.md#the-two-ways-to-have-cirrove-installed).

## What you can do

- **Browse and open files on demand.** The local index keeps directory browsing
  responsive. Cirrove downloads file contents as applications request them.
- **Keep work available offline.** Reserve cache space for specific files or
  folders and see which downloads have finished.
- **Open in Browser** (`cirrove open-in-browser`) opens the provider’s page
  without changing permissions. iCloud Drive (preview) opens the Drive landing page.
- **Manage Sharing…** (`cirrove share`) lets you confirm links on eligible
  writable OneDrive, Google Drive and Dropbox connections. Dropbox links are
  view-only. Nextcloud and Dropbox without sharing scopes open a verified
  browser page. iCloud has no sharing action.
- **Save ordinary files on a writable connection.** Opt in to writes, save in
  your editor, and follow uploads and conflicts in Cirrove. A local journal
  retains pending edits and recovery data through interruptions.

### File manager plugins

All seven file manager integrations
support **Keep Offline**, **Stop Keeping Offline**, **Open in Browser** and
**Manage Sharing…** where the provider, account and selection allow them.
A folder badge marks a pin. Check individual files before going offline.

Nemo, Thunar and Yazi have synthetic test coverage. Live file-manager
sessions and cloud accounts still need validation.

| File manager | Availability and details | Sharing | Installation |
| --- | --- | --- | --- |
| [GNOME Files (Nautilus)](docs/desktop.md#files) | Fetching and kept emblems, Cirrove column and Properties (Alt+Enter) | GTK4 dialog | `cirrove-desktop` and the Nautilus Python loader |
| [KDE Dolphin](docs/desktop.md) | Fetching and kept emblems | Qt6 dialog | Two native KF6 C++ plugins in `cirrove-dolphin` on Arch and Fedora |
| [Nemo (Linux Mint / Cinnamon)](docs/nemo.md) | Emblems, Cirrove column and GTK3 Properties tab | Separate GTK4 dialog | `cirrove-desktop` and the Nemo Python loader |
| [Xfce Thunar](docs/thunar.md) | Mount-specific menus and a GTK3 Properties tab. No file-icon emblems in `thunarx-3`. | Separate GTK4 dialog | `cirrove-desktop` and `thunarx-python` |
| [Folio (Omarchy)](docs/folio.md) | Cirrove sidebar, place badges and cached-only details in Columns view | GTK4 or browser | Bundled in `cirrove-desktop` 0.9.3+. Use the widget or `scripts/install-folio.py` for custom paths. |
| [Strata](docs/strata.md) | Custom provider icons, fetching and kept badges, Show availability | GTK4 or browser | Run `scripts/install-strata.py` with a provider-enabled build. Stock 0.20.1 lacks that API. |
| [Yazi (terminal)](docs/yazi.md) | Non-blocking status bar and optional `Linemode:cirrove` labels | GTK4 or sharing status over headless SSH | Core package, Python 3 and Yazi |

GNOME Files also has **Check OneDrive access…** and checked permanent deletion
for eligible files. In Dolphin and other managers, use the CLI commands
`cirrove item-access` and `cirrove delete-permanently` for those operations.

For Yazi on Omarchy, Hyprland or over SSH, run
`/usr/lib/cirrove/cirrove-yazi-plugin enable` as your user, then add the
[setup line and hotkeys](docs/yazi.md#configure-yazi) for `pin`, `unpin`,
`open-in-browser` and `share`. Without a display, Yazi shows the verified
URL or sharing options in the terminal.

### Deep Omarchy Desktop Integration

One native Rust service mounts all seven cloud and storage backends on
demand without full-disk mirroring or `rclone`. Use Folio on Omarchy 4.6+,
Files on 4.0–4.5, Strata or Yazi. The Linux keyring protects credentials,
and **Keep Both** can recover eligible OneDrive edits (and on `1.0.0-dev`,
ordinary iCloud Drive conflicts) as dated conflict copies.

The [Quickshell panel](docs/desktop.md#native-omarchy-bar-panel) shows
drive status, transfers and failed saves. Choose one installation route.
Starting with **0.9.3**, `cirrove-desktop` ships `io.github.dandiccf.cirrove`
and migrates earlier `cirrove.tray` placements from 0.9.2 or older. Enable
the panel supplied by your desktop package with
`/usr/lib/cirrove/cirrove-omarchy-panel enable`.

Or install the standalone Marketplace widget directly:

```sh
omarchy plugin add https://github.com/Dandiccf/omarchy-cirrove.git --enable
```

<p align="center">
  <img src="site/assets/screenshots/omarchy-bar-panel.png" alt="Cirrove native Quickshell top-bar panel on Omarchy" width="88%">
</p>

Both the Marketplace widget and the 0.9.3 desktop packages support English
(`en`), German (`de`), Spanish (`es`), French (`fr`), Brazilian Portuguese
(`pt-BR`), Japanese (`ja`) and Simplified Chinese (`zh-CN`). On Omarchy 4.6,
`cirrove-desktop` 0.9.3 installs the system Folio plugin, or you can choose
**Integrations → Folio → Enable** in the Marketplace widget. It adds
a **Cirrove** sidebar section, place status badges, **Share → Manage Sharing…**
and cached availability details in Columns view. Folio’s own **Cloud**
location also lists drives under `~/Cloud`. On Omarchy 4.0–4.5, Files uses
the `nautilus-python` extension. Automatic Folio sync and hiding the duplicate
tray icon are opt-in.

One click on **Install update…** starts `cirrove update` in a terminal for
confirmation. It uses `pacman -U`, so Omarchy’s configured pre- and
post-transaction hooks, including `limine-snapper-sync` where enabled, run
as usual. Cirrove automatically restarts the running `cirroved` service
when it can confirm the drives are idle.

The [compatibility matrix](docs/compatibility.md) and [validation record](docs/validation.md)
show which workflows have been checked on real accounts and in synthetic tests.

## Connecting your own accounts

- **OneDrive** includes Cirrove's built-in Microsoft desktop registration
  (`cirrove.org`) for personal OneDrive accounts and administrator-approved
  work or school tenants. You can also supply your own Microsoft Entra
  application ID (**Application (client) ID (optional)** / `--client-id`) when
  your organization requires a tenant-specific registration; see
  [OneDrive setup](docs/onedrive-setup.md) and the
  [personal-account developer setup guide](docs/microsoft-developer-setup.md).
- **Google Drive** uses the bundled app for approved testers. Choose
  **Use another Google OAuth app** in Cirrove to use your own Desktop app client.
- **iCloud Drive** starts with a read-only connection.
  The [user guide](docs/user-guide.md#icloud-development-preview) covers access
  and the additional write opt-in.
- **Dropbox** uses browser sign-in through the Cirrove Dropbox app. It starts
  read-only unless you choose **Allow changes**. See [Dropbox setup](docs/dropbox.md).
- **Nextcloud** uses the browser login on your HTTPS server. See
  [Nextcloud setup](docs/nextcloud.md) for connection and file-operation details.

## Build and try

Use the pinned Rust toolchain, a C/C++ toolchain, CMake and pkg-config. The desktop
build also needs GTK 4.14+ and libadwaita 1.5+ development packages.

```sh
git clone https://github.com/Dandiccf/cirrove.git
cd cirrove
cargo build --workspace --locked
./target/debug/cirrove demo --state-dir "$(mktemp -d)"
```

The demo uses synthetic metadata and needs no cloud account. A plain
`cargo build --locked` builds the service, CLI and both S3 and WebDAV plugins.
The [development guide](docs/development.md)
covers FUSE requirements, installing from source, and running `scripts/check.sh`.

## iCloud integration progress

Cirrove includes the iCloud Drive preview adapter. The
[validation record](docs/benchmarks/icloud-full-integration-acceptance-2026-10-10.json)
covers native sign-in, on-demand reads, ordinary-file operations, retained-byte
recovery and selected Pages, Numbers, and Keynote archive-copy workflows.
The [integration notes](docs/icloud-write-integration.md) document what was tested,
including document fidelity, conflict recovery and account lifecycle limits.

## Architecture and contributing

Help test a provider, improve desktop integration, or propose a new adapter.
Start with [Contributing](CONTRIBUTING.md), the [architecture](docs/architecture.md),
and the [roadmap](docs/roadmap.md). Packaging and update channels are tracked in
[Distribution](docs/distribution.md). Report bugs through
[GitHub Issues](https://github.com/Dandiccf/cirrove/issues).

## License

[Apache License 2.0](LICENSE). Copyright 2026 Cirrove contributors.
