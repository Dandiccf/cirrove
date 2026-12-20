<p align="center">
  <img src="docs/assets/cirrove-github-hero.svg" alt="Cirrove. Cloud drives at home on Linux." width="100%">
</p>

<p align="center">
  <a href="https://github.com/Dandiccf/cirrove/releases">Downloads</a> ·
  <a href="docs/user-guide.md">User guide</a> ·
  <a href="docs/compatibility.md">Compatibility</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

Cirrove mounts your cloud drives as ordinary folders on Linux. Browse from a
local index, open files in your usual apps, and keep selected files or folders
available offline. A native settings window and tray put your connections and
transfers in one place.

## Try Cirrove

| Download | Who it is for |
| --- | --- |
| [0.1.0](https://github.com/Dandiccf/cirrove/releases/tag/v0.1.0) | The regular OneDrive-focused release. |
| [0.2.0 Canary 3](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.3) | Opt-in testing of OneDrive, Google Drive, and experimental native iCloud Drive. |

Release pages include Linux x86_64 packages for Arch, Ubuntu 24.04, and Fedora,
with install commands and package verification. Install the core and desktop
packages, then open **Cirrove** from your application menu.

> [!IMPORTANT]
> Use a fresh, isolated installation for the Canary. Existing Cirrove accounts
> are subject to the [retained-state upgrade policy](docs/development.md#flat-numbers-source-journal-schema21-held-prerelease-policy).

## What you can do

- **Browse and open files on demand.** The local index keeps directory browsing
  responsive. Cirrove downloads file contents as applications request them.
- **Keep work available offline.** Reserve cache space for specific files or
  folders and see what's ready. Nautilus and Dolphin add offline actions and
  availability badges where their Cirrove extensions are installed.
- **Browse from Folio on Omarchy.** Open your drives in Folio's Cloud location.
  The optional [Folio integration](docs/folio.md) adds offline actions and file details.
- **Save ordinary files on a writable connection.** Opt in to writes, save in
  your editor, and follow uploads and conflicts in Cirrove. A local journal
  retains pending edits and recovery data through interruptions.

The [compatibility matrix](docs/compatibility.md) and [validation record](docs/validation.md)
show which workflows have been checked on real accounts and in synthetic tests.

## Cloud services and current support

| Provider | Preview scope | Setup |
| --- | --- | --- |
| **Microsoft OneDrive** | On-demand reads, offline pins, ordinary-file writes, and linked SharePoint libraries. Live use has focused on OneDrive for Business. | [OneDrive](docs/onedrive-setup.md) |
| **Google Drive** | My Drive and selected Shared Drives, with ordinary-file writes and offline pins. Google Docs and Sheets appear as read-only export folders. | [Google Drive](docs/google-drive.md) |
| **Apple iCloud Drive** | Experimental native sign-in, on-demand reads, and opt-in ordinary-file writes. Native iWork archive-copy workflows have separate [tested boundaries](#icloud-integration-progress). | [iCloud development preview](docs/user-guide.md#icloud-development-preview) |

## Connecting your own accounts

- **OneDrive** uses your own Microsoft Entra desktop app registration. See the
  [personal-account setup guide](docs/microsoft-developer-setup.md) if you need
  a development directory.
- **Google Drive** uses the bundled app for approved testers. Choose
  **Use another Google OAuth app** in Cirrove to use your own Desktop app client.
- **iCloud Drive** starts with a read-only connection on a fresh isolated Canary.
  The [user guide](docs/user-guide.md#icloud-development-preview) covers access
  and the additional write opt-in.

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
`cargo build --locked` builds the service and CLI. The [development guide](docs/development.md)
covers FUSE requirements, installing from source, and running `scripts/check.sh`.

## iCloud integration progress

Canary 3 includes the experimental adapter. The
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
