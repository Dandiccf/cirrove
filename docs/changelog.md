# Changelog

What a user notices, in the user's words. The milestone rows a change closes
are in the [ledger](acceptance-ledger.json); the engineering is in git.

## Unreleased

## 0.9.3 — 2026-12-31

- **Omarchy Marketplace bar panel & [Folio 4.6](folio.md) packaging.**
  `cirrove-desktop` now packages the Folio 4.6 file-manager plugin under
  `/usr/share/folio/plugins/cirrove` alongside the upgraded Omarchy Quickshell
  bar panel (`io.github.dandiccf.cirrove`), which is also available directly
  from the standalone [Omarchy plugin repository](https://github.com/Dandiccf/omarchy-cirrove).
  - Folio 4.6 gains mounted drive entries in the sidebar, live cloud and
    offline status badges, **Keep Offline** / **Stop Keeping Offline**,
    **Open in Browser**, **Manage Sharing…** and translations in English,
    German, Spanish, French, Japanese, Brazilian Portuguese and Simplified
    Chinese. Omarchy 4.0–4.5 continues to use the GNOME Files (`nautilus-python`)
    extension.
  - The Omarchy bar panel adds full keyboard navigation, active upload and
    change counts, seven language catalogs matching Omarchy and Folio, and
    explicit opt-in controls for user-level Folio synchronization and hiding
    the duplicate tray icon. Hiding and restoring the tray tracks exact
    ownership receipts across asynchronous `FileView` saves so pre-existing
    user-hidden tray items remain untouched, and
    `/usr/lib/cirrove/cirrove-omarchy-panel` migrates earlier `cirrove.tray`
    placements while preserving section, position and update-check settings.
- **Ubuntu 26.04 LTS & Fedora 45 distribution targets.** The signed APT
  staging pipeline now publishes both `noble` (Ubuntu 24.04 LTS) and
  `resolute` (Ubuntu 26.04 LTS) suites from a shared package pool while
  retaining independent `by-hash` indexes for clean upgrades. CI builds RPM
  packages on Fedora 45 and verifies `.deb` installation on both Ubuntu 24.04
  and Ubuntu 26.04 LTS, alongside Fedora COPR builds for Fedora 43, 44 and 45.

## 0.9.2 — 2026-12-31

- **Connect external drives in the [GTK4 window](desktop.md#external-provider-plugins).**
  In **Connect a drive**, choose a bundled plugin or use **Install plugin
  folder…** to register a reviewed folder in place. Keep the folder there.
  Cirrove builds the credential form from the plugin’s `fields` declaration.
  If the plugin offers several collections, choose the one to mount.
  On a saved drive, use **Sign in again** to update credentials and **Access**
  to switch between read-only and **Allow changes** where supported.
  All 652 messages are translated into German. Plugin verification stays on
  the [command line](plugin-authoring.md#verify-install-and-connect).
  Plugin OAuth sign-in (`oauth2_pkce`) remains unavailable in both GTK4 and
  the CLI.
- **Mount [WebDAV storage](webdav.md) over HTTPS.** The core `cirrove`
  package now includes the pure-Rust `ext.cirrove.webdav` plugin alongside
  S3. Browse a collection or subfolder, open files on demand and keep them
  offline. Reads require byte ranges and strong ETags. The plugin runs
  under Bubblewrap when available. If the namespace check fails, it runs
  with your filesystem access.
  - Start read-only. With **Allow changes**, you can create files and
    folders. Replacing or deleting a file requires a matching strong ETag.
    If an upload succeeds without returning a strong ETag, Cirrove reads
    the file back and checks its size and SHA-256. File deletion may be
    irreversible.
  - Generic RFC 4918 WebDAV deletes folders recursively, so Cirrove refuses
    even empty-folder deletion (`empty_folder_remove: false`). Renaming or
    moving an item would change its ID, so the plugin disables both actions
    (`file_relocate: false`, `folder_rename: false`, `folder_move: false`).
    Editors that save by renaming a temporary file may need a local copy.
  - The new setup and WebDAV workflows have synthetic test coverage only.
    Check your server’s range support and rejection of stale writes on a
    test collection before enabling changes on your files.
- **Existing file manager integrations work automatically.** Mounted
  plugins inherit the installed integrations for GNOME Files, KDE Dolphin,
  Nemo, Xfce Thunar, Folio, Strata and Yazi. Available actions depend on
  the plugin and your access.
- **Account changes and startup.** Cirrove rechecks that the same compatible
  daemon still owns the service when saving a new plugin connection or
  updated credentials. At startup it checks that the saved credentials are
  still current before mounting the drive.

## 0.9.1 — 2026-12-30

- **Nemo, Xfce Thunar & Yazi.** Cirrove now integrates with seven file
  managers. [Nemo](nemo.md), [Thunar](thunar.md) and [Yazi](yazi.md) join
  GNOME Files, KDE Dolphin, Folio and Strata. The three new integrations
  cache metadata asynchronously so you can keep browsing while status
  updates arrive. Use **Keep Offline**, **Stop Keeping Offline**, **Open in
  Browser** and **Manage Sharing…** where the selection and provider allow.
  Mounted `ext.<vendor>.<name>` providers inherit these integrations
  automatically. The new integrations have synthetic test coverage. Live
  file-manager sessions and cloud accounts still need separate validation.
  - The native GTK 3 extensions for Nemo and Thunar add a **Cirrove** tab
    to Properties, include complete German translations and open **Manage
    Sharing…** in a separate GTK 4 process. Nemo also shows availability
    badges and a **Cirrove** column. Thunar shows availability in Properties.
  - The official `cirrove.yazi` plugin adds a status bar badge and optional
    per-file labels. Over SSH without a display, you can check offline
    status, see verified browser URLs and inspect sharing options in the
    terminal without creating a link.
- **Packaging and release checks.** The `cirrove-desktop` package installs
  `/usr/share/nemo-python/extensions/cirrove.py` and
  `/usr/share/thunarx-python/extensions/cirrove.py`. Debian, Ubuntu and
  Fedora packages suggest the optional `nemo-python` and `thunarx-python`
  loaders. The core `cirrove` package includes the Yazi plugin and its
  opt-in installer. Run `/usr/lib/cirrove/cirrove-yazi-plugin enable` as
  your user, then [configure Yazi](yazi.md#configure-yazi).
  Developer installation, cleanup when switching to packages and
  file-manager translation lookup now honor custom `XDG_DATA_HOME` paths.
  After tagging, `scripts/verify-release-recipe.sh` checks that cirrove.org
  and `README.md` link to the same release as the Arch recipe.

## 0.9.0 — 2026-12-30

- **OneDrive & SharePoint:** Rename and move ordinary folders across parents on
  writable OneDrive and SharePoint mounts with conditional `If-Match` metadata
  checks and lost-response reconciliation, preview destination folders on
  personal OneDrive drives with `cirrove keep-both --check` and revision-bound
  desktop confirmation, and discover SharePoint libraries directly by pasting a
  `https://<tenant>.sharepoint.com/sites/...` or `/teams/...` site address in
  the **Connect a drive** window.
- **Google Drive:** Open Google Drawings as read-only `.gdraw` export packages
  (`SVG`, `PNG`, `PDF` and `Open in Google.url`) without cold export fetches
  during browser or sharing lookups, create explicitly confirmed organization
  (`domain`) view/edit links on Google Workspace accounts verified through a
  signed OIDC `hd` claim with `allowFileDiscovery: false` enforcement, refuse
  writes and namespace mutations through mounted Drive shortcut routes, and
  enforce emptiness checks before strong-ETag empty-folder removal.
- **Dropbox:** Create explicitly confirmed view-only Dropbox sharing links
  (`anyone` or `organization` on team accounts, optional UTC `YYYY-MM-DD`
  expiration) when signed in with write access while keeping legacy four-scope
  write tokens working with browser fallback, and optionally enable write access
  on mounted shared folders (`--shared-folder --write-access` or **Allow
  changes** in the desktop window) with namespace-scoped uploads and file/folder
  moves.
- **Nextcloud & iCloud Drive:** Wake active mounted Nextcloud folders promptly
  via an O(1) root `oc:etag` watcher (`PROPFIND Depth: 0`) that respects active
  leases and `Retry-After` backoff, enforce operation-specific WebDAV
  `<oc:permissions>` (`W`/`C`/`N`/`V`/`D`) with synchronous `EACCES` refusal
  before creating local working copies when content-write `W` is absent, and
  open mounted iCloud Drive files and folders on `https://www.icloud.com/iclouddrive/`
  from **Open in Browser** across GNOME Files, KDE Dolphin, Folio, Strata and
  `cirrove open-in-browser`.
- **External provider plugin platform (`v1`) & S3 reference plugin (`ext.cirrove.s3`):**
  Extend Cirrove with out-of-process external cloud-provider plugins speaking
  length-prefixed binary RPC over `stdin`/`stdout` (`cirrove-plugin-protocol`,
  `cirrove-plugin-sdk`, `cirrove-plugin-host`), isolated with `env_clear()` and
  Bubblewrap (`bwrap`), pinned SHA-256 executables, Secret Service vault
  credentials, origin allowlists, and a 33-check conformance and Canary-leak
  verifier (`cirrove plugin list|install|verify|remove`,
  `cirrove connect-plugin`). Includes the packaged pure-Rust S3-compatible
  reference plugin `cirrove-provider-s3` (`/usr/lib/cirrove/plugins/ext.cirrove.s3`)
  for AWS S3, Cloudflare R2, Backblaze B2, Hetzner Object Storage and MinIO
  (synthetic validation), together with the developer guide, JSON Schema,
  `https://cirrove.org/plugins.html`, and the standalone coding-agent
  specification `PLUGIN_AGENT_SPEC.md`.

## 0.8.0 — 2026-12-29

- **Manage cloud file sharing:** Choose **Manage Sharing…** in GNOME Files, KDE
  Dolphin, Folio and Strata, or run `cirrove share` (`--status`, `--status --json`,
  `--dialog`, `--print-only`, `--create-link`) to inspect sharing capabilities,
  open verified cloud sharing pages, or create explicitly confirmed view/edit
  sharing links on writable OneDrive (anyone or organization scope, optional
  future UTC `YYYY-MM-DD` expiration) and Google Drive (`anyone` links without
  materializing cold exports) mounts. Nextcloud (`/f/<id>`) and Dropbox provide
  verified browser sharing handoffs without unguarded path-based grant creation,
  and two-phase revision, mount, active-edit and replacement fences protect
  against sharing stale or locally dirty content.
- **Built-in Microsoft OneDrive sign-in:** Connect personal OneDrive accounts
  and administrator-approved work or school tenants directly using Cirrove's
  built-in public Microsoft Entra desktop registration (`cirrove.org`, default
  authority `common`) without registering your own Entra application.
  Organizations that restrict external applications can still supply their own
  **Application (client) ID (optional)** and **Tenant (optional)** in the
  window or `--client-id` and `--tenant` on `cirrove connect` (as well as
  `CIRROVE_MICROSOFT_CLIENT_ID` for custom builds).
- **Public documentation, privacy disclosures & localization:** Launched
  `https://cirrove.org/` with Cirrove's public Google user-data privacy policy,
  four-step data-removal guide and terms, completed German localization for
  cloud sharing and Microsoft sign-in, and aligned standalone dialog capability
  checks and browser URL refusal reporting.

## 0.7.0 — 2026-12-28

- **Open in Browser:** Open any mounted cloud file or folder on its provider's
  website from **Open in Browser** in Folio, GNOME Files, KDE Dolphin and
  Strata, or with `cirrove open-in-browser` (`--print-only` prints the verified
  HTTPS address without launching a browser). Works for OneDrive, Google Drive,
  Nextcloud and Dropbox, preserves existing sharing permissions, and never
  generates uncached Google exports.
- **Google Drive:** Google Slides presentations now appear as read-only
  `.gslides` export packages (`PPTX`, `PDF`, `ODP` and `Open in Google.url`),
  and writable Google Drive mounts support renaming and moving ordinary folders
  across parents while preserving raw Drive titles.
- **Dropbox:** Writable Dropbox home drives now support nested folder creation
  (`mkdir -p`), two-step case-only file and folder renames (such as `report.txt`
  to `Report.txt`), and mounted ordinary-folder rename and cross-parent move.
- **Nextcloud:** New files larger than `10 MiB` now upload through Nextcloud
  chunked upload v2 (`10 MiB` chunks with pre-assembly recovery across temporary
  locks and throttling). File replacements stay on conditional WebDAV `PUT`, and
  folder `MOVE`/`DELETE` remain refused where SabreDAV rejects `If-Match` on
  collections.
- **iCloud Drive & root moves:** Writable iCloud mounts now support ordinary
  folder rename, cross-parent move and combined move+rename, including moving
  nested folders back into the mounted drive root and trashing emptied folders
  immediately after removing or moving their children.
- **Omarchy panel, updates & recovery hardening:** The native Omarchy bar panel
  now displays available updates, launches package updates directly and aligns
  its header version badge. Public signed Ubuntu 24.04 APT (`N`/`N-1` retention)
  and offline Fedora COPR (`--enable-net off`) channels are live, and
  cross-provider journal, WAL snapshot, lease-fenced post-update restart and
  UTF-8 file-manager IPC paths have been hardened.

## 0.6.0 — 2026-12-26

- Package updates now switch to the newly installed version automatically when
  no files or folders are open on Cirrove drives and no transfers are running
  (restarting `cirroved.service` and reloading `cirrove-tray` and the Cirrove
  window in place). When open files or transfers are active, Cirrove keeps the
  drives undisturbed and adds a **Restart now** button to the update banner.
- Fixed the `org.kde.StatusNotifierItem` `NewStatus(s)` D-Bus signal so strict
  Qt and Quickshell tray hosts update Cirrove's visibility immediately after
  startup. On Arch and Omarchy desktops, `cirrove-desktop` also ships an
  opt-in native Omarchy bar panel (`/usr/lib/cirrove/cirrove-omarchy-panel enable`)
  built on Omarchy's `Panel`, `PanelHero`, `PanelKeyCatcher` and
  `CursorSurface` kit components.
- Two-step sign-in and re-authentication dialogs keep their progress spinner
  rotating across the trusted-device verification step on GTK 4.24 / libadwaita
  1.10, and iCloud sign-in reports each verification, drive-access and
  mount-reconnection step as it runs.
- Browser OAuth callbacks bind both IPv4 (`127.0.0.1`) and IPv6 (`[::1]`)
  loopback addresses and keep the local listener open for 30 minutes so
  multi-factor sign-ins complete cleanly. Live OneDrive Personal (`consumers`)
  sign-in, mounted reads and writes, offline edits and `keep-both` conflict
  recovery across daemon restarts are now verified.
- The systemd user service (`cirroved.service`) now uses `%S/cirrove` so its
  state directory follows `$XDG_STATE_HOME` directly, matching the `cirrove`
  command line and desktop app.
- Set-aside local-data disposal (`cirrove local-data --discard-removed`) uses
  kernel `openat2` mount-crossing and containment flags where supported,
  existing SQLite `-wal` and `-shm` files are tightened to private `0600`
  permissions on startup without interrupting database locks, and the D-Bus /
  keyring stack is updated to `secret-service` 6.0 and `zbus` 6.9.
- Closing desktop confirmation and inspection dialogs restores keyboard focus
  to the button that opened them, overflowing dialog lists in Cirrove and
  GNOME Files scroll with the `Up`, `Down`, `Home` and `End` keys, and
  `cirrove diagnose` preserves unit names and diagnostic text after redacted
  file paths.

## 0.5.1 — 2026-12-26

- The Cirrove title is larger, the drive heading is smaller, and provider setup
  guides open from a menu in the header.
- **Check for updates** is a labeled button. Open the arrow beside it to enable
  daily update checks while the Cirrove tray process is running. Cirrove
  announces each new release once and asks for confirmation before installing it.
- Hide recent activity in both the window and tray from the menu beside
  **Check for updates**. The tray tooltip counts visible entries per drive.
  Failed saves and recovery actions remain available when activity is hidden.
- Connect to a known SharePoint library with `cirrove connect --drive-id`
  without listing personal drives, release pins by drive with
  `cirrove unpin --drive-id`, and preview conflict copies before queueing them
  with `cirrove keep-both --check`. Overlapping offline pins retain their bytes
  until every covering pin is released.
- Inspect the named OneDrive sharing role with `cirrove item-access LABEL --path PATH`.
  Cirrove refuses permanent OneDrive deletion when it cannot verify a direct
  Write or Owner role (including group-only access) or when the file version is
  missing or ambiguous.
- Safer connection removal and local cleanup: `cirrove forget` now refuses when
  failed saves, unapplied folder changes or unsent working files remain (even in
  journals past 1,000 entries); `cirrove local-data --discard-removed` refuses
  symlinks and active mounts beneath `removed/`; and a broken external mount
  symlink on one saved drive no longer blocks other drives or `forget`.
- Improved high-contrast, large-text and keyboard navigation across desktop
  dialogs and notifications, completed German desktop localization, fixed
  AppStream icon preview, tray menu XML and GNOME Files extension loading on
  Ubuntu 24.04 (`Nautilus 4.0`), translated iCloud sign-in HTTP
  status errors, and expanded token and path redaction in `cirrove diagnose`.

## 0.5.0 — 2026-12-21

- The desktop shows mount status and provider identity at a glance. Connection
  dialogs make the next step easier to find, and the window header displays
  the running desktop version.
- Check for newer regular releases from the desktop. On supported package
  installations, Cirrove downloads and verifies the update and asks before
  running the system package manager.
- The browser confirmation tells you when Cirrove received your sign-in and
  where to continue. It uses English or German according to the browser's
  preference.

## 0.4.0 — 2026-12-21

- Nextcloud connections can opt in to ordinary-file writes through the shared
  journal. Cirrove verifies uploads and retains recoverable local edits when
  the server reports a conflict. Regular files in personal storage can be
  renamed, moved and sent to the trash. [Nextcloud setup](nextcloud.md)
- Dropbox notifications wake the home index after changes. Mounted Dropbox
  shares can be connected individually in read-only mode. [Dropbox setup](dropbox.md)
- The offline action resolves the current file revision after a confirmed
  save or move, even while the directory index still holds the previous one.

## 0.3.0 — 2026-12-21

- Connect your personal Dropbox drive with browser sign-in. Open files on
  demand, keep them offline and turn on **Allow changes** for ordinary-file
  saves, moves and recoverable file deletion. Cirrove keeps local copies of
  conflicting saves. [Dropbox setup and limitations](dropbox.md)
- Connect your Nextcloud home files with the browser login on your HTTPS
  server. Open files on demand and keep selected files and folders available
  offline. [Nextcloud preview](nextcloud.md)

## 0.2.0 — 2026-12-20

- Existing installations can update in place. The regular release accepts
  retained account state and checks the package storage formats and service
  routes before switching from a developer installation.
- Includes the OneDrive refresh repair, Folio integration for Omarchy, and
  dependency updates from Canary 3. Native iCloud support remains experimental.

## 0.2.0 Canary 3 — 2026-12-20

Published [testing snapshot `v0.2.0-canary.3`](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.3)
from main commit `a470dea`. The packages cover Arch, Ubuntu 24.04 and Fedora 42.
[Main CI run 50635999303](https://github.com/Dandiccf/cirrove/actions/runs/50635999303)
provides their build provenance. Use a fresh, isolated installation under the
[retained-state upgrade policy](development.md#flat-numbers-source-journal-schema21-held-prerelease-policy).

- OneDrive continues syncing when Microsoft Graph reports a deleted shortcut
  with incomplete target metadata. Live shortcuts still require a valid target.
- The optional [Folio integration](folio.md) shows file availability in Columns
  view and adds offline actions inside Cirrove drives on Omarchy 4.6. Open the
  drives through Folio's existing Cloud location.
- A malformed declaration in an inactive iCloud test record no longer blocks
  the installation preflight. The [retained-state upgrade hold](development.md#flat-numbers-source-journal-schema21-held-prerelease-policy)
  still applies.
- Updated compatible runtime dependencies following the release audit.

## 0.2.0 Canary 2 — 2026-10-10

Published [testing snapshot `v0.2.0-canary.2`](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2)
from main commit `cab2051`. Nine Linux x86_64 packages cover Arch, Ubuntu 24.04
and Fedora 42, with checksums, build metadata and verified package attestations.
All seven [main CI jobs](https://github.com/Dandiccf/cirrove/actions/runs/38053590436)
passed. This is an opt-in preview; 0.1.0 remains the regular release.
Use a fresh isolated test installation; the retained-state upgrade hold remains
in force. See [distribution details](distribution.md#canary-2-published-snapshot).

- **Experimental iCloud preview under validation:** native Linux sign-in,
  on-demand reads, explicit ordinary-file write opt-in and scoped iWork
  archive-copy/recovery workflows. Twelve bounded application workflows and
  installed account/Strata trials are recorded. All six registered integration
  criteria are complete within [documented limits](benchmarks/icloud-full-integration-acceptance-2026-10-10.json),
  including conflict preservation and exact local recovery export. Native Linux
  iWork saving, general fidelity and provider reliability are unclaimed;
  retained-state deployment remains on HOLD.
- **Clearer provider setup:** documentation covers the available OneDrive,
  Google Drive and iCloud previews, own Microsoft/Google OAuth registration,
  upcoming providers and ways to contribute. Google's public OAuth verification
  and broader stable-release gates remain open.

- Developer installs and switches to packages rebuild user icon caches without
  requiring `index.theme`, including stale caches whose icon files are already
  gone. This prevents missing Cirrove badges after switching installations.
  The Files refresh also uses the system Python rather than a version manager.
- Files no longer crashes when its last window closes after showing a Cirrove
  folder. The extension kept each finished badge request, and with it an object
  Files owns, until Python's last garbage collection; Files 51 had freed its
  list of those objects by then and segfaulted on the way out. Nothing was
  lost, but every exit left a crash report.

## 0.2.0 Canary 1 — 2026-10-02

Testing snapshot `v0.2.0-canary.1` from main commit `a9e2429`. Packages retain
the development version and commit suffix; this is not the stable 0.2.0 release.
Google remains limited to approved testers or an own Desktop OAuth app. Native
Docs/Sheets are read-only exports, restricted Shared Drive roles remain unclaimed,
and iCloud is not included. Exact-package clean-desktop sign-in, production OAuth
verification and broader provider acceptance remain open.

- **A fresh desktop no longer needs manual keyring setup.** On the first
  connection Cirrove creates the normal Login keyring through the desktop and
  lets the desktop ask for its password before browser sign-in. The empty
  first-launch window is now a compact connection card with a crisp system
  icon instead of an oversized or missing application image.
- **Google Drive no longer needs a developer-supplied client file.** Official
  packages carry Cirrove's Desktop OAuth registration, so a normal connection
  starts in the browser and each Google account grants access for itself. A
  custom client JSON remains an optional development path.
- **Google My Drive can be used as a writable Linux folder.** Read-only remains
  the default; turning on **Allow changes** enables ordinary-file creation,
  saves, editor-style atomic replacement, folder creation, rename, move and
  recoverable removal. Durable operations use exact Google identities and
  version checks so a stale save becomes a visible conflict instead of silently
  replacing someone else's change.
- **More than one Google account can stay connected.** Each account has its own
  mount, metadata, cache, journal and grant. A bounded release-closure run
  repeated the same mounted create, replace, rename, move and cleanup workflow
  on two simultaneous accounts with no failed or stuck change.
- **Shared Drives can be selected explicitly.** Their listings, change cursors,
  cache and writes stay inside the selected collection. Live validation covered
  an administrator-owned drive; restricted-role behavior remains outside the
  current claim.
- **Google Docs and Sheets open as export packages.** A Doc offers DOCX, PDF and
  ODT; a Sheet offers XLSX, PDF and ODS. Formats materialize only when opened,
  including Google's longer-running export path for larger artifacts. Native
  packages are read-only because the available import path did not preserve a
  stale-write conflict safely.
- **Files and Dolphin use the same provider-neutral controls for Google.** Mount
  status, offline badges, Keep offline and release actions come from Cirrove's
  daemon, alongside the existing OneDrive connections.
- **Google's full Drive scope is now declared for opt-in write mode.** The app
  still needs its public operator site and Google's production verification
  before accounts outside the test-user list can sign in.

## 0.1.0 — 2026-09-18

- **Your desktop's search no longer reports your files as damaged.** GNOME
  indexes your home folder, and because a Cirrove drive looks like an ordinary
  disk to it, it walks the whole drive -- which is the point: your cloud files
  turn up in desktop search without being downloaded. But when thousands of
  files arrived at once Cirrove answered *try again* instead of making the
  caller wait, and nothing outside Cirrove reads that as *wait*: one crawl of a
  160,000-file drive produced 7,892 failures reading **PDF document is
  damaged** about files that opened perfectly the moment the machine was quiet.
  Cirrove now waits rather than turning anyone away, in every place it used to
  refuse.
- **Opening a folder reads the index seven times less.** Cirrove's index of your
  drive had grown to 564 MB and was being read through a 2 MB window, a system
  call at a time: 82 reads to open one directory, and 875,000 reads a second
  while the desktop was crawling. It is 11 reads and about 2,000 a second now.
  You notice it as a machine that stays responsive while something walks your
  drive in the background.
- **Cirrove's memory no longer grows with the size of your drive.** Something
  that walks every file -- a desktop indexer, a backup, a search -- used to
  leave Cirrove holding about **490 MB** by the end of half a million files,
  because it remembered every file the system had asked about and nothing ever
  told the system it could forget them. It now holds at most **150 MB** however
  large the drive is, letting go of what has not been touched for longest, and
  the walk is not slower for it -- 94.7 seconds against 96. On a machine with a
  gigabyte to spare that is the difference between working and not.

- **Taking away Cirrove's access now has a measured answer.** Revoke the app's
  consent in your directory and Cirrove keeps working for up to an hour -- the
  pass it holds has its own expiry and Microsoft does not re-check consent on
  every request -- then says **Sign in again**. Measured end to end on a real
  tenant: 66 minutes to notice, and signing in again restored the connection
  with its whole index intact, 184,080 items, no reindex.
- **A sign-in is no longer thrown away at the end.** Cirrove keeps your grant in
  the desktop's keyring, and it used to discover that there was no keyring --
  or that it was locked -- only after you had signed in with Microsoft and
  chosen a drive. Minutes of your attention, gone, with an error about D-Bus.
  It now asks before opening the browser, offers a locked keyring to the desktop
  to unlock, and says which package to install when there is none.
- **Signing in works on a machine without a desktop's extras.** `xdg-utils` was
  an optional dependency described as being for the command line. It is neither:
  connecting an account opens your browser through `xdg-open`, from the window
  as much as from the terminal, so on a distribution that does not install
  optional dependencies a fresh install could not connect an account at all --
  the Sign in button said "could not start the browser: No such file or
  directory". It is required now, and if it is ever missing the message names
  the package.
- **Keeping a folder offline no longer reports failure for work that
  succeeded.** It used to run inside the request the command line and the
  window make, and both give up after three seconds -- so any folder worth
  keeping said "Cirrove pin timed out" while Cirrove went on keeping every file
  of it. It now answers at once and reports its progress: the connection's
  **Kept offline** section shows what is arriving, how many files and how much
  of it, and a **Stop** button. Stopping releases the pin -- you asked for the
  folder, not for part of it -- and a download that fails keeps what it managed
  and says why. `cirrove pin` still waits and prints how far it has got;
  `cirrove jobs` and `cirrove stop` are there for the same thing.
- **Changes the cloud refused can be tried again.** Until now the only thing
  you could do with one was discard it, which is right for a change the cloud
  decided about and throws away work for one that merely failed -- a quota, a
  permission, a connection that went away. The window tells the two apart and
  offers **Try again** beside **Discard**, greyed out when every refusal is the
  kind that would act on whatever is in the cloud now. `cirrove retry-stuck`
  does the same from the command line.
- **Badges in Files stay right.** Files asks about a file once and keeps the
  answer, so keeping something offline from the Cirrove window left an open
  Files window showing "On demand" for a file that was already on the computer,
  until something made it re-list. It now refreshes itself.
- **The badges in Files are flat and monochrome.** A white mark on a dark disc
  with a light rim -- no brand colour in your file list, and still readable
  over a thumbnail of any colour.
- **A save on its way up says how far it has got.** "Uploading" on its own
  cannot tell a transfer that is moving from one that is stuck; the number was
  recorded all along and never shown.
- **Releasing a pin works everywhere.** Files kept offline from a SharePoint
  library could not be released from the window at all -- the button reported
  that the item did not exist. What is kept is a local record, and releasing it
  no longer asks the cloud for permission.
- **Recent activity says when.** Every line now carries how long ago it
  happened -- just now, 25 minutes ago, yesterday. Saves had no time recorded
  at all, so the list could tell you what you had saved and never when, which
  mattered most right after a restart: the cloud side of the list starts empty
  by design, leaving a column of saves against nothing.
- **Cirrove speaks German.** The window, its dialogs, the connection states and
  the activity list are translated; anything not translated stays in English
  rather than going blank, so a language with no catalogue loses nothing. It
  follows the language your desktop is already set to, with no setting of its
  own -- an Austrian or Swiss desktop gets the German catalogue too. A check
  now refuses a release where a string in the program has no entry to
  translate, or where a translation has dropped one of the values its sentence
  was built to carry.
- **A diagnostics bundle can no longer carry a token.** The bundle is made to
  be sent to someone else, and its redaction replaced account names, folders,
  file names and ids but went straight past anything shaped like a credential:
  a JSON Web Token passed through untouched. It now removes tokens and long
  opaque secrets, and still leaves the things a bundle is for -- versions,
  states, counts, error codes -- exactly as they were.
- **You can see what Cirrove keeps on this computer, and get some of it back.**
  `cirrove local-data` lists each connection's cache and index, anything an
  earlier removal set aside, and the total. Removing a connection has always
  moved its data aside rather than deleting it, which is right -- but nothing
  ever listed it again, so it sat there for good, and the only documented way
  to reclaim it was to delete a directory by hand. `cirrove local-data
  --discard-removed` does it properly and says how much it freed. It cannot
  touch a drive you are still using.
- **Cirrove tells you when an update has been installed but is not running
  yet.** Upgrading the package replaces the files, but Linux leaves the running
  program on the old ones, so until you log out you are still using the version
  you just replaced -- and nothing said so. The clearest way to notice used to
  be that the update appeared to change nothing at all. The window now says it
  plainly, with what to do about it.
- **Cirrove has its own mark, and it is not a cloud.** A ring broken at the
  upper right, with what is happening in the middle: a dot when everything is
  quiet, an arrow while something is moving, an exclamation when you have to
  act. In the panel it is white with a dark rim, so it belongs beside the
  shell's own icons instead of shouting in colour, and it still reads on a
  light panel. The old blue cloud was the most used shape in the category, and
  it drew as a smudge at tray size because the drawing filled only 39% of its
  canvas and sat low in it -- panels scale the canvas, so no setting could have
  made it bigger. The new one fills its frame at every size, and a check now
  measures that for every icon so it cannot quietly shrink again.
- **The window says when a desktop has no tray**, instead of only writing it to
  the system log: a line naming what to install, on GNOME the AppIndicator
  extension. It appears only when the session really has no tray, never because
  the check itself failed.
- **A drive's read or write access is changed from the window.** The Access row
  offers the other direction: **Allow changes** where the drive is read-only,
  **Make read-only** where it can write. Microsoft's own consent screen still
  does the granting. This was the last thing an ordinary user had to open a
  terminal for. Making a drive read-only stops Cirrove changing anything in it;
  withdrawing the permission itself is done in your Microsoft account, and the
  window says so rather than implying the button does it.
- **What you keep offline is in the window.** Each connection lists what it
  keeps, named by where it is in the drive rather than by a provider id, with
  how much of it is really on this computer and how much of the cache pinning
  has claimed. **Stop keeping** releases one. **Keep a file or folder offline**
  opens a chooser in the drive. Until now this existed only on the command line
  and in the Files context menu, so there was nowhere to see what the cache was
  spent on.
- **A pin that reserved space but has not downloaded yet says so** rather than
  reporting the space as filled. It is the difference between a file that will
  open on a train and one that will not.
- **The badges in Files are Cirrove's own.** A check for kept and here, a down
  arrow while the content arrives, both on a disc with a rim so they read over a
  thumbnail of any colour. They were the desktop's generic tick and circular
  arrow, which said nothing and did not match anything else. Where the icons are not installed the generic ones are still used,
  because a name no theme provides draws nothing at all.
- **A file that is on this computer but not kept offline says so.** The
  properties dialog used to read "Availability: On demand" beside "On this
  computer: all 66.2 KB", which says nothing about whether the copy will still
  be there tomorrow. It now reads "all 66.2 KB, until the space is needed". A
  pinned file still says "all 66.2 KB", because there the promise is real.
- **`cirrove --help` names the right command.** `diagnose` described itself as
  the way to abandon changes the cloud refused, which is `discard-stuck` --
  and `discard-stuck` had no description at all, so the one command that fixes
  a stuck change was the one the help would not explain. `enable` and
  `disable` now say what they do too.
- **The diagnostics file no longer carries the drive's id.** It was replaced
  everywhere the daemon reports it as a field, but a log line naming it in
  passing got through.
- **Cirrove works on KDE Plasma as well as GNOME.** The tray appears there with
  nothing installed alongside it, where GNOME needs an extension, and the window
  follows the system's dark style.
- **File properties in Files** (Alt+Enter) gain a Cirrove section: availability,
  how much is on this computer, the pin, and the cloud location.
- **Files shows what is kept offline.** A check on pinned files and folders
  whose content is on disk, the synchronising emblem while it arrives, a
  "Cirrove" column with the words, and **Keep offline** / **Stop keeping
  offline** in the context menu. Needs `nautilus-python`.
- **Everything about an account is in the window.** Connect a drive (browser
  sign-in, then pick the drive), sign in again when a grant stopped working,
  discard changes the cloud refused, remove a connection -- each offered only
  where it applies, and removal asks differently when changes never reached
  the cloud.
- **Cirrove has an icon.** A cloud over a drive in launchers; in the tray, a
  colored cloud -- blue with a check when everything is up to date, blue with an
  up arrow while a save is on its way, amber with an exclamation when something
  needs a person -- so it reads on any panel, including shells that do not
  recolor symbolic icons, and the three tell each other apart at the size a
  panel actually draws them. The tray draws it whether or not the icon set is
  installed.
- **Packages.** Arch (`cirrove`, `cirrove-desktop`), Ubuntu 24.04 `.deb` and
  Fedora `.rpm`, each built and installed on a clean system by CI on every
  push and downloadable from the run. No release yet; see
  [distribution](distribution.md).
- **Recent activity.** The window lists what changed lately -- in the cloud,
  and saved here with where it is on its way -- the tray shows the last five
  under each connection, and `cirrove recent` prints them.
- **`cirrove diagnose`** writes a diagnostics file with account names,
  folders, file names, addresses, ids and the machine's name replaced, for
  sharing.
- Names OneDrive refuses (a colon, a trailing period, `CON`, ...) are refused
  when you choose them rather than failing to upload later.
- **`cirrove paths`** shows, for any paths in a drive, what they are, which
  pin covers them and how much of their content is on disk.
- Pinning a folder without `--recursive` is now refused in words instead of
  dropping the connection; `unpin` no longer reports "pinned".
- A revoked grant is shown as "sign in required" rather than as being
  offline, and the journal says when a collection stops updating and when it
  resumes.
- The journal of pending uploads survives the machine losing power mid-write,
  verified by pulling the plug.
