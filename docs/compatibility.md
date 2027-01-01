# Compatibility

What has been checked against a real account, what only against fixtures,
and what not at all. A row says "real" only where a live run is recorded in
[validation](validation.md), [write validation](write-validation.md) or
[the benchmarks](benchmarks/); "fixture" means the code path is exercised by
tests against a synthetic provider and has never met the real service;
"no" means nothing claims it. Updated when a row changes hands.

## Provider maturity at a glance

Live evidence here means bounded trials on specific accounts. It is not a
reliability guarantee for any provider. The last column is not a promise.
Planned work is on the [roadmap](roadmap.md#6--additional-providers).
See [synthetic coverage](#development-coverage) for the new features
and the limits of each test.

| Provider | Implemented and checked live | Implemented, fixtures only | Refused, missing or not yet shown |
| --- | --- | --- | --- |
| OneDrive | Business drives and linked libraries for reads, offline pins, ordinary-file writes and conflicts. SharePoint libraries mounted by ID for reads, one [file creation and one conflict recovery](benchmarks/microsoft-recovery-rights-2026-12-24.md#team-library-result). One [Personal account](benchmarks/microsoft-personal-live-2026-12-26.md) in a disposable folder. | Mounted ordinary-folder rename and move. GTK4 site selection. Permanent deletion of single files. Item sharing inquiry and confirmed sharing-link creation (`item-sharing` / `create-share-link`, view/edit, organization/anyone, optional expiration). A linked folder whose drive root is refused with `HTTP 403`. | Changes inside OneNote packages are refused. Restricted operations cannot all be predicted from the reported rights. Live restrictive retention labels and long Personal use are untested. |
| Google Drive (preview) | My Drive and one administrator-owned Shared Drive for reads, ordinary-file writes and conflicts. Read-only Docs, Sheets and [Slides (`.gslides`)](benchmarks/non-onedrive-expansions-and-browser-live-2026-12-27.md#arm-2--isolated-google-drive-google-personal--cirrove-calista-workspace-pass) exports on selected documents, mounted ordinary-folder rename and cross-parent move on two My Drive accounts, and opening an item in the browser. | Shortcuts, Drawings exports, Workspace domain links and paginated empty-folder checks. Large-presentation `files.download` fallback for Slides. Item sharing inquiry and confirmed `anyone` view/edit sharing-link creation (including `.gdoc`/`.gsheet`/`.gslides` source documents without cold exports). See the [Google record](google-drive.md) for individual controls. | Native Docs, Sheets, Slides and Drawings writeback is disabled. Restricted Shared Drive roles are untested. Sign-in with the bundled app is limited to approved testers until [public verification](google-oauth-verification-prep.md) is complete. |
| Dropbox | [Home drive](dropbox.md) on two accounts for reads, ordinary-file writes, one conflict, an offline pin across restart, change notifications, [ID-bound nested folder creation, case-only file and folder renames, mounted folder rename and cross-parent move, and opening an item in the browser](benchmarks/non-onedrive-expansions-and-browser-live-2026-12-27.md#arm-4--isolated-dropbox-home-cirrove-connect-dropbox---write-access-pass). | Separate connections to mounted shared folders with optional writes, confirmed native view links, browser handoff when sharing scopes are missing and rejected-staging `.cirrove-mkdir-…` retention on collision. | Folder removal and native edit links are refused. Team spaces and shares not added to the account are outside the setup. Production app review is open. |
| Nextcloud | [Home files](nextcloud.md) on one isolated 34.0.7 server for reads, ordinary-file writes, [chunked new-file uploads (> 10 MiB) and opening an item in the browser](benchmarks/non-onedrive-expansions-and-browser-live-2026-12-27.md#arm-1--isolated-podman-nextcloud-3407-34072-pass), one conflict, an offline pin across restart and Deleted files. | Chunked upload resume, root ETag watch, permission-checked share and group folder writes, and verified `/f/<id>` or `/index.php/f/<id>` browser handoff. | Folder rename, folder move and folder removal are refused (Nextcloud's SabreDAV rejects `If-Match` on collections). Direct OCS sharing-link creation is refused (Nextcloud OCS addresses shares by mutable path without `oc:fileid` or `If-Match`). Deletion and occupied-file replacement by rename require personal storage. Other server versions are untested. |
| iCloud Drive (preview) | [Six bounded criteria](benchmarks/icloud-full-integration-acceptance-2026-10-10.json) for native sign-in, reads, opt-in ordinary-file writes, recovery and explicit iWork archive copies; [mounted ordinary-folder rename, cross-parent move (including into the drive root) and post-child-removal folder Trash](benchmarks/non-onedrive-expansions-and-browser-live-2026-12-27.md#arm-3--isolated-icloud-drive-icloud-pass-after-folder-trash-etag-fix); and [ordinary-file **Keep both copies** (`keep-both` and `keep-both --check`, including two-identity CloudDocs replacements), `owner.lock`-verified `.icloud-session.pending` self-healing on live `Set-Cookie` rotation, idle root-polling quiescence, **Open in Browser** item/folder checks, and pre-dispatch session-rejection folder mutation retry](benchmarks/icloud-keep-both-vault-and-polling-live-2027-01-01.md). | Universal non-iWork `package_token` read/pin/write protection (including `.rtfd`, `.band`, extensionless and zero-byte bundles), `HTTP 429` `Retry-After` throttling, positive root-poll directory hints, **Open in Browser** unwrapping for cached iWork package entries, and local cookie `Max-Age` expiry handling (live session-rejection trials used deliberate rejection rather than multi-day natural expiry). | Linux applications cannot save native iWork formats. Permanent deletion, item-specific deep links and cloud sharing actions are unsupported. Multi-day natural Apple session expiry and arbitrary document fidelity are unproved. The transport is undocumented. |
| [S3 reference plugin](../crates/cirrove-s3) and external providers | No live trial recorded. | Protocol v1 subprocess, host checks, synthetic mounts and S3 loopback tests. | S3 mounted relocation and native sharing are unsupported. No provider-wide write guarantee. |
| [WebDAV storage](webdav.md) (`ext.cirrove.webdav`, bundled in 0.9.2) | No live trial recorded. | HTTPS snapshots, range reads, conditional writes, browser URLs and Bubblewrap conformance on loopback. | No mounted rename, move, folder removal or native sharing. Weak or missing ETags prevent range reads, overwrites and file deletion. |

New connections start read-only unless you choose **Allow changes** or
`--write-access`. Ordinary folders can move within one writable OneDrive,
Google Drive, Dropbox or iCloud Drive collection. Nextcloud, S3 and WebDAV
refuse folder relocation. Document packages stay protected.

<a id="development-coverage"></a>
<a id="synthetic-coverage-for-090"></a>

## Synthetic coverage for 0.9.0 and 0.9.2

The [0.9.2 GTK4 window](desktop.md#external-provider-plugins) supports connection,
collection selection, credential rotation and access controls for `fields` plugins, including
S3, WebDAV and reviewed third-party bundles. Verification remains CLI-only.
Plugin `oauth2_pkce` sign-in is unavailable.

The [WebDAV fixtures](../crates/cirrove-webdav/tests/plugin.rs)
check exact ranges, ETags, conditional upload read-back and lost replies.
The [mount test](../crates/cirrove-service/tests/webdav_plugin_end_to_end.rs)
checks that removing an empty directory returns `EOPNOTSUPP` without a
collection `DELETE`. RFC 4918 makes that operation recursive, and a new
child may leave the collection ETag unchanged.

Version 0.8.0 already includes CLI SharePoint discovery (`--sharepoint-site`),
read-only Google Drive shortcut projection, paginated empty-folder checks
and conditional folder trash. The table covers additions in 0.9.0.

A kernel FUSE fixture uses a real Linux mount backed by synthetic data.
A loopback test can exercise the HTTP adapter or plugin
without mounting anything. Neither supplies live-account evidence.

| 0.9.0 feature | Synthetic coverage and limits |
| --- | --- |
| OneDrive and SharePoint | [Kernel FUSE](../crates/cirrove-service/tests/onedrive_folder_relocation.rs) covers child identity across same-drive folder moves and restart, stale ETags, loss of a PATCH response and pre-queue rights refusals. The GTK4 site URL row uses [site discovery](../crates/cirrove-onedrive/src/lib.rs). The [Personal `keep-both --check` fixture](../crates/cirrove-service/src/manager.rs) checks the parent without SharePoint rights masks. |
| Google Drive | [Loopback and kernel tests](../crates/cirrove-service/tests/google_shortcuts_drawings_and_sharing.rs) cover mounted shortcut write protection and read-only `.gdraw` exports (SVG, PNG, PDF). Workspace `domain` grants target `allowFileDiscovery: false`. Mounted `rmdir` now resolves the strong v2 ETag after scanning the last child page. A new child can still race the final trash request. |
| Dropbox | [Loopback](../crates/cirrove-service/tests/dropbox_native_sharing_and_shares.rs) checks confirmed view links for anyone or eligible team members. Missing `sharing.read` or `sharing.write` leaves browser handoff available. Kernel FUSE covers nested creation, case changes, conditional updates, deletion and recovery after conflicts or access loss on mounted shares. |
| Nextcloud | [Kernel FUSE](../crates/cirrove-service/tests/nextcloud_fast_poll_and_permissions.rs) covers the fast root ETag watch (`Depth: 0`), active listings, `<oc:permissions>` denials and conditional file operations in shares and group folders. [Adapter fixtures](../crates/cirrove-nextcloud/src/tests.rs) exercise `oc:etag` fallback. The client allows both file page forms on the configured HTTPS origin and installation prefix. `/index.php/f/<id>` requires a tested adapter option, with no automatic fallback or UI toggle. |
| iCloud Drive | [Adapter and kernel FUSE fixtures](../crates/cirrove-service/tests/icloud_mounted_folders.rs) cover scope, active item identity, the Drive landing page, ordinary-file `keep-both` / `keep-both --check` recovery with strict native `PACKAGE` exclusion, `owner.lock`-verified `.icloud-session.pending` quarantine, universal `package_token` refusal across range/empty reads and writes, `HTTP 429` throttling, positive root-poll directory refresh hints, and pre-dispatch session-expiry mutation retry. No browser session with Apple is established by these tests. |
| External plugins | [Host tests](../crates/cirrove-plugin-host/tests/platform.rs) check tampering, cancellation, respawn and rejected replies. The [SDK fixture](../crates/cirrove-service/tests/external_plugin_mount.rs) mounts a memory provider through kernel FUSE for offline pins, read-only enforcement, uploads, conflict export and keeping both copies. |
| S3 | [Executable tests](../crates/cirrove-s3/tests/plugin.rs) exercise `ext.cirrove.s3` against loopback storage, including pagination, range reads and conditional uploads. The `s3_plugin_end_to_end` kernel fixture covers offline pins, multipart upload, conflict export, marker removal and subprocess restart through the host. AWS S3, Cloudflare R2, Backblaze B2, Hetzner Object Storage and MinIO each need independent endpoint trials. |

The [v1 authoring guide](plugin-authoring.md) distinguishes local
verification from endpoint qualification. S3 copy-and-delete changes object identity and deletion may be irreversible.
Keep mounted moves disabled and start with read-only credentials.

## Accounts and sign-in

| | Status | Where it is recorded |
| --- | --- | --- |
| Microsoft work/school account (Entra tenant), single-tenant app registration | real -- the development account, in daily use | validation.md, the benchmarks |
| Personal Microsoft account (`--tenant consumers`, drive type `personal`) | real, one bounded trial on 26 December 2026 in a disposable folder with 48-byte files. Sign-in with write access, a mounted read, an offline pin, an offline save and its export passed. A same-size remote edit became a conflict and was not overwritten. **Keep both copies** uploaded the local version, and both files matched after a daemon restart. Long sessions, large files and sustained use remain unverified. [Lost response recovery](validation.md#onedrive-personal-lost-commit-response-22-december-2026) and the [collision control](validation.md#personal-conflict-copy-readback-25-december-2026) have synthetic coverage. | [Live record](benchmarks/microsoft-personal-live-2026-12-26.md#measured-results-26-december-2026), [setup](onedrive-setup.md), [HTTP fixture](../crates/cirrove-onedrive/src/upload/tests.rs) |
| Two simultaneous Microsoft accounts | Two synthetic Graph clients with identical item and drive IDs keep separate metadata, roles and [offline content and pins](validation.md#onedrive-account-isolation-across-offline-restarts-22-december-2026). [Two real Business mounts](validation.md#microsoft-test-account-readiness-24-december-2026) passed parallel same-path file comparisons, reauthentication and offline restart with alternating pins. | [Account isolation](../crates/cirrove-service/src/engine/onedrive_scope.rs) |
| Multiple accounts mounted at once | real -- OneDrive, personal Google My Drive and Workspace My Drive remained mounted together during the isolated Shared Drive runs | benchmarks/google-shared-drive-live.json; manager and window tests |
| Browser sign-in with PKCE, token refresh at the token's lifetime | real | validation.md |
| Consent disabled and re-enabled by an administrator | real -- shown as sign-in required, not as offline; recovery on re-enable | benchmarks/revoked-grant-and-reauthentication.json |
| Microsoft reauthentication from the window | real on the second consent-revocation trial. The browser flow completed and the index survived. [CLI reauthentication](validation.md#microsoft-test-account-readiness-24-december-2026) also passed on a separate Business account without revocation. | [Trial record](benchmarks/revoked-grant-and-reauthentication.json) |
| Keyring locked at daemon start | real -- a fresh Fedora 44 that logs in automatically had no keyring at all (the directory empty, only a transient session collection), so a sign-in would have failed at the moment it stored the token; logging in once with a password created and unlocked it, which is what the user guide prescribes | benchmarks/fresh-fedora-installation.json |

## Drives and libraries

| | Status | Where |
| --- | --- | --- |
| The account's own OneDrive (drive type `business`) | real | everything |
| The account's own OneDrive (drive type `personal`) | real, one bounded trial. `keep-both` worked in that trial. The Personal preview (`keep-both --check`) was unavailable then and has synthetic coverage only in 0.9.0. | [Personal trial](benchmarks/microsoft-personal-live-2026-12-26.md#prediction-corrections-and-operational-observations) |
| Dropbox Home and notification-driven updates | real | [Dropbox setup and validation](dropbox.md) |
| Dropbox mounted shared folders | fixture, separate connections, read-only by default with opt-in writes in 0.9.0 | [Dropbox setup and validation](dropbox.md) |
| Nextcloud home files and ordinary-file writes | real, isolated Nextcloud 34.0.7 with local opt-in | [Nextcloud setup and validation](nextcloud.md) |
| Choosing among several drives at connection time | Primary and [non-default CLI selection](benchmarks/microsoft-drive-selection-2026-12-22.md#site-assisted-list-trial-24-december-2026) live. The CLI has accepted `--sharepoint-site` since 0.8.0. The GTK4 site URL field in 0.9.0 has fixture coverage only. | [Account selection](../crates/cirrove-service/src/accounts.rs) |
| SharePoint document libraries as separate drives | [Real read-only team library](benchmarks/microsoft-drive-selection-2026-12-22.md#observations-from-the-direct-mount) mounted by ID with matching root after reauthentication. [File comparisons](benchmarks/microsoft-drive-selection-2026-12-22.md#live-result) passed after a collaborator update and restart. | [Connection code](../crates/cirrove-service/src/accounts.rs) |
| A linked folder into another drive | real -- the development account's `Dokumente` is a shortcut to a second collection's root, so every recorded run has gone through one; traversed, read, kept offline, written to and deleted through the link on 2026-09-16 | validation.md § a linked folder into a second drive |
| Duplicate links, moved or deleted links, link cycles | Live moves and removals of shortcuts and targets. Three pending saves reached their original files. A recycled target left an exportable local conflict. [Fresh mounts after the fix](benchmarks/microsoft-shortcuts-2026-12-24.md#first-open-results) read the moved child on first open in both modes. [Two direct aliases and a cycle](benchmarks/microsoft-shortcuts-2026-12-24.md#direct-duplicate-result) passed across restart. A forced lookup of the hidden cyclic return produced EIO. | [Two Business drives and SharePoint](benchmarks/microsoft-shortcuts-2026-12-24.md) |
| Folder-only access | Synthetic Graph refused both drive delta and root listing. A shortcut led to a folder listing, a first file download and an offline read after restart. [Live](benchmarks/microsoft-folder-only-2026-12-24.md) reads and offline pin passed with a filtered root and delta. Active [SharePoint lockdown with broken root inheritance](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance) also returned an empty `HTTP 200` root and delta once a nested folder was shared. Live denial of root enumeration remains open. | [Service fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs) |
| Per-item restricted permissions, revoked access to one item | A [live sibling comparison](benchmarks/microsoft-folder-only-2026-12-24.md#sibling-result) verified a permitted replacement, a failed view-only save, remote bytes and local export after restart. [Live withdrawals](benchmarks/microsoft-item-revocation-2026-12-24.md) removed cached and unopened paths after refresh. [Pending edit withdrawal](benchmarks/microsoft-item-revocation-2026-12-24.md#pending-edit-result) preserved an exportable conflict. [File moves and renames](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation) matched the reported rights in one tenant. Predicting every restricted write remains open. | [Service fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs). Account-wide consent is a separate trial. |

See the [live acceptance plan](onedrive-live-validation.md) for the account
arrangements and observations still required.

### OneDrive selection and identity checks

The [Graph tests](../crates/cirrove-onedrive/src/lib.rs) exercise a paged list
with two drives named Documents. The home drive stays first, its duplicate
is skipped and the second drive resolves to its own root. Explicit
`--drive-id` requests bypass the listing. Mismatched drive IDs, non-folder
roots, simultaneous file and folder facets on a root, and contradictory
directory parents fail before publication. The 1,000-drive limit includes
the home drive and applies to the final page. Duplicate IDs count once.
The window and terminal show IDs for repeated names or missing usable
web addresses. Displayed HTTPS addresses omit query strings and fragments.
An isolated [GTK test](../crates/cirrove-desktop/src/ui/connect.rs)
activates the second of two identically named libraries and then the same
library after rebuilding the list with only one choice. Both activations
return the library ID. The test stops before saving an account.

The window and CLI share the direct Microsoft lookup.
The isolated [window test](../crates/cirrove-desktop/tests/window.rs)
checks the optional field, a rejected URL and switching providers.
The [adapter test](../crates/cirrove-onedrive/src/lib.rs) separately checks
that direct lookup skips the home drive. Neither test runs a real sign-in.

The [account tests](../crates/cirrove-service/src/accounts.rs) check two
points during reauthentication. A settings change before suspension leaves
the changed connection untouched and creates no restore marker. A loopback
Graph response for the saved library must return the saved root ID before
Cirrove can replace credentials. A matching display name and drive ID alone
are insufficient. These tests use no browser, desktop keyring or live mount.

The [service tests](../crates/cirrove-service/src/engine/onedrive_scope.rs)
use loopback HTTP and temporary SQLite stores. Removing one of two links
and renaming the other keeps the target. A later deletion attributed to
another drive fails and leaves the visible link and completed cursor intact.
A separate [discovery test](../crates/cirrove-service/src/engine/discovery.rs)
applies incremental link changes. Two aliases share one worker. Removing the
last alias retires it. A late response from that worker cannot revive the
warning or overwrite the replacement worker's status after relinking.

The folder-only fixture resolves a shortcut from the primary drive's delta
even though the linked drive refuses its own delta and root listing. The
first file passes metadata checks before and after the ranged download.
For a second file, the content server returns bytes but Graph refuses the
final metadata check. The caller receives a permission error. A third
file is listed but never opened before the denial. Its initial metadata
request fails with 403 before any content request. An unaffected fourth
file downloads successfully. All four have the same size and ETag but
distinct IDs. Only the first and fourth files have resident bytes before
and after offline restart, and each reads back its own bytes. The
primary cursor survives and the
linked drive acquires no completed cursor. This exercises foreground path
resolution and the service cache. A [real FUSE test with a synthetic
provider](benchmarks/microsoft-folder-only-2026-12-24.md#kernel-results-with-a-denied-linked-root)
also verifies the manager warning, offline pin through a second alias
and a ready state after restoring library access on restart.
[Concurrent requests](benchmarks/microsoft-folder-only-2026-12-24.md#concurrent-request-result)
through two shortcuts to the same target start only one download.
Separate tests cover the
[account summary](../crates/cirrove-service/src/manager.rs), the window model
and tray recovery when linked updates are unavailable. In a [group-only comparison](benchmarks/microsoft-folder-only-2026-12-24.md#group-only-nested-folder-result)
the recipient could read the marker with an empty permission list.
The owner saw the group grant. An empty listing cannot establish
denial. Live sharing and background subscription behaviour with
a denied root remain unverified.

On 26 December a [SharePoint lockdown trial](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance)
tried to produce that denied root. A fresh library with broken inheritance
returned HTTP 403 for its root, listing and delta before anything was shared.
After the owner shared one nested folder, all three returned HTTP 200. The
listing was empty and the delta held only the root. The private sibling and
the unshared outer folder returned 404, and the shared marker downloaded
intact. An empty root therefore does not mean an empty library, and SharePoint
lockdown does not provide a live test of the denied-root path. These were
direct Graph requests and did not use a Cirrove mount.

In the [two-user withdrawal trial](benchmarks/microsoft-item-revocation-2026-12-24.md#local-retention-and-limits),
the recipient received 404 for withdrawn files. A successful refresh
removed their paths. The opened file's bytes remained on local disk.

A 403 on a single item is reported as a permission failure and leaves indexed
metadata intact. After reopening offline, the cached bytes for the original
version remain readable. The same bytes cannot satisfy a read for a newer
version. A denied refresh alone does not establish that access was revoked
and does not purge a local copy. During a [checked range read](validation.md#onedrive-file-tenant-and-checked-reads-22-december-2026)
the adapter requires an ordinary file in both metadata responses. A
403 in the second response prevents returning the newly fetched range.

The [offline status fixture](../crates/cirrove-service/src/engine/pinning.rs)
adds or removes one byte from the final cache block of a two-block file.
After restart the first block reads offline and the last one fails. Path
status compares each block length with the expected length for that file
revision. Pin status compares it with the recorded block size including
the digest. A mismatch contributes zero bytes for that block. Neither
status reads the block contents. Damage that preserves length can still
escape detection until a read verifies the digest.

A [transfer test](../crates/cirrove-service/tests/transfers.rs)
queues a local replacement, receives 403 on the Graph metadata lookup and
reopens the journal. The failed edit is exportable byte for byte and is not
replayed automatically. Two explicit retries encounter another 403 and
then a 404. Only metadata GETs reach the loopback server. The save becomes
a conflict and a second journal reopen still permits an identical export.

A [separate fixture](validation.md#onedrive-replacement-session-access-22-december-2026)
opens a replacement session before the first denial. The saved session
reports a missing range on retry, but a fresh item read returns 403 and
later 404. The worker keeps the save as failed and exportable without
sending that range. This covers loss of read access. If only write access
is withdrawn, a metadata read may still succeed. The provider must decide
whether to accept the replacement.

The worker uses a conditional content PUT for fresh
nonempty replacements up to 320 KiB on a linked Business drive with
a confirmed matching tenant. It chooses the transport before sending
the edit. In [one Business tenant](benchmarks/microsoft-conditional-content-2026-12-24.md), three stale
PUTs returned HTTP 412 and the competing bytes survived. Three
mounted replacements succeeded, including one where session creation
had failed. Two offline edits remained exportable as conflicts.
Primary-drive files, larger files and already staged sessions retain
their existing paths. These observations do not establish group access
for another operation or tenant.

In the adapter, HTTP 403 from the upload session stops
automatic attempts. This includes session inspection, fragment transfer
and final commit. A denied session does not establish which permission
changed. The [local retry test](validation.md#onedrive-refused-session-writes-22-december-2026)
keeps the edit exportable and uses the reported missing ranges on
explicit retry. Session responses 401, 404 and 410 still follow the
unavailable-session recovery path. For a replacement with an unchanged
version, [recovery](validation.md#onedrive-replacement-recovery-and-group-membership-22-december-2026)
checks the original parent ID and filename before reopening a session.
A missing recorded location prevents automatic restart.

[Write checks](validation.md#onedrive-tenant-checks-before-writes-22-december-2026)
compare a reported SharePoint tenant ID with the configured connection
during replacement, creation, relocation and recycling. A mismatch can
stop a legitimate guest operation. An omitted ID establishes no rights.
Real cross-tenant behavior remains unverified.

Before creating a folder or file, the [adapter](validation.md#onedrive-creation-under-a-restricted-parent-22-december-2026)
checks the destination folder by ID. It also checks that folder before
each new file fragment. This requires metadata access to the folder,
including for a write-only drop location. Cirrove does not enumerate
the drive root for this check. A successful read cannot establish create
rights or detect a move of an ordinary folder that retains its ID.
If the journal records that a failed folder check prevented a file
create, [retry after restart](validation.md#onedrive-unsent-file-creation-22-december-2026)
treats an existing file as a conflict even when its contents match.
[Cancellation during the folder read](validation.md#onedrive-interrupted-creation-22-december-2026)
leaves a new file or folder pending when the worker can save that
outcome. After dispatch, a lost response requires verification.

The [adapter fixtures](../crates/cirrove-onedrive/src/upload/tests.rs)
reject a foreign drive or shortcut before opening a replacement upload
session or issuing a zero-byte replacement PUT. The conditional PUT
still checks the ETag. Recovery after a lost response checks the drive,
ordinary file type, explicit size and version before and after read-back.
Creates also check the requested parent and name. Replacements bind the
existing item ID. A missing size previously counted as zero and could
produce a false success for an empty file. Missing size or drive evidence
now leaves the result uncertain. These are synthetic checks.
Two [writable recovery tests](../crates/cirrove-service/src/manager/recovery_tests.rs)
put the same item ID in the primary drive and a linked library. History and
Keep both copies use the failed save's account, drive and item. Only the
library's name and parent reach the local upload queue. Without a library
index entry or reachable provider, the failed save remains available for
export and no copy is queued. A library-relative path omits the shortcut
prefix, so history shows the name or item ID instead. The tests inspect
the journal locally. After [live revocation](benchmarks/microsoft-item-revocation-2026-12-24.md#pending-edit-result) the edit remained visible locally and exportable by save ID.
A separate [linked Business conflict](benchmarks/microsoft-recovery-rights-2026-12-24.md#result)
retained the original export ID without Add. Once the owner granted
folder Write, both accounts verified delivery of the recovery copy.
With [two overlapping Business saves](benchmarks/microsoft-overlap-2026-12-25.md#results)
the first writer's version survived in either order. The stale edit
remained exportable across restart. Confirming a fresh preview through
the development service created a separate copy in each folder.
Both folders allowed new files.
A [two-save comparison](benchmarks/microsoft-preview-drift-2026-12-25.md#results)
also confirmed that a previous preview could no longer queue copies
after one original moved into a folder without Add. The baseline
index table could still show the old parent after the new path opened.
A [separate live check](benchmarks/microsoft-preview-drift-2026-12-25.md#live-location-diagnostic-results)
also checked local observations and confirmed that the preview can
report a location mismatch until the new parent is visible. After a
rename, the recovered copy used the current file name.

A [Business shortcut trial](benchmarks/microsoft-pin-revision-2026-12-25.md)
showed how an ordinary read after a replacement can cache a file
without protecting its new version against eviction. The service reports
this difference to the CLI, Files and Dolphin. Repeating
the pin protected the new version. Both online restarts read it without
another content GET on the pinned connection.

The [synthetic pin tests](../crates/cirrove-service/src/engine/pinning.rs)
deny the second range of a two-block file. The failed job records zero
completed files. The first block survives restart and reads offline.
Once the fixture permits access, a retry fetches only the last range.
Another fixture originally retained four of seven blocks despite reporting
completion. The corrected download reads all seven offline after restart.
A memory-only hit also restores its disk copy. Separate
[eviction tests](../crates/cirrove-service/src/content/tests.rs) check
that a partially filled reservation does not displace unrelated content
that fits. Six [read-only FUSE tests](../crates/cirrove-service/tests/read_only.rs)
passed for file and folder pins, budget display and refusal, release and
restart under pressure. The [writable mount test](../crates/cirrove-service/tests/writable_session.rs)
also preserved a pinned original and an offline edit. All seven used
local providers. The mid-file denial was tested in the engine only.

A local pin can outlive access to its remote item. The window and CLI use
the account ID, drive and item recorded by the service to release it.
A synthetic [pin registry test](../crates/cirrove-service/src/engine/pinning.rs)
checks that a duplicate item ID alone releases neither reservation. Selecting
the library leaves the primary reservation intact. This is a local cache
operation. It neither tests Microsoft revocation nor guarantees immediate
erasure of cached bytes.

### Interpreting OneDrive permissions

In the [view-only trial](benchmarks/microsoft-folder-only-2026-12-24.md#change-the-containing-folders-role),
Graph showed the recipient only the owner's permission. Cirrove reported
Unknown for the recipient and downloaded the shared file from an empty
cache. Unknown alone establishes neither denial nor write access.

The [Graph permissions collection](https://learn.microsoft.com/en-us/graph/api/driveitem-list-permissions?view=graph-rest-1.0)
varies with the caller. An owner may see grants to other people. A non-owner
may see only applicable sharing grants. A [sharing role](https://learn.microsoft.com/en-us/graph/api/resources/permission?view=graph-rest-1.0)
describes the grant and cannot by itself authorize a particular rename,
move or permanent deletion by the signed-in user. Cirrove must keep an
unknown result distinct from confirmed write access. In particular, a write
grant on a source does not establish access to a destination folder.

Microsoft's [pendingOperations](https://learn.microsoft.com/en-us/graph/api/resources/pendingoperations?view=graph-rest-1.0)
can report a pending content update. The service requests
this field on explicit access checks and before permanent deletion.
A reported update [withholds the deletion target](validation.md#onedrive-pending-content-updates-22-december-2026)
even when the version still matches. This is a Cirrove precaution.
It establishes no Microsoft permission or lock. An older service may
omit the check. Ordinary browsing does not perform this inquiry.

For the Files access dialog and OneDrive permanent deletion checks in
Files, GTK and the CLI, the `item-access` request field
`selection` identifies the account, primary drive, root and mount path.
The service checks these before resolving the relative path and includes
the checked request as `inquiry` on success. A linked item's collection
can differ from that primary drive. These clients require a matching
reply and never retry without the selection. An older service that
cannot confirm the mount cannot supply a deletion prompt to them.
The standalone CLI diagnostic still accepts unbound inquiries.

Cirrove exposes [item-access](user-guide.md) on demand. The
[adapter](../crates/cirrove-onedrive/src/permissions.rs) checks the selected
account, drive and item, follows at most 16 pages per traversal on that item's endpoint,
and matches the signed-in Graph user ID. Direct here describes the named
principal. The result excludes group, link, invitation and expired grants.

For a work or school identity, Cirrove requests the related
[list item fields](https://learn.microsoft.com/en-us/graph/api/listitem-get?view=graph-rest-1.0)
in the same drive item inquiry. The [observed field](benchmarks/microsoft-conditional-content-2026-12-24.md#caller-comparison)
`PermMask` is optional. SharePoint [library roots omitted the whole list item](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-3-results--sharepoint-library-root-add-preflight-signals)
in all four user and library views tested on 26 December. Graph rejected the
rights field on the list itself with HTTP 400, and SharePoint REST refused the
Graph token with HTTP 401. The site group rows looked the same to a reader
and a writer. At such a root the right to add files stays unknown. Cirrove
neither claims nor denies it, and the provider decides after dispatch.
Availability across other libraries is unverified.
The adapter matches the tenant, drive, list item ID and filename and
retains only the [add, edit and delete bits](https://learn.microsoft.com/en-us/openspecs/sharepoint_protocols/ms-wssfo/e301f73a-002c-40a0-a24d-25a43784e840)
as `item_rights`. A malformed mask or mismatched binding stops the inquiry.
The adapter checks the supplied list entry number, filename and
expanded identifiers [even when the mask is missing](benchmarks/microsoft-list-identity-2026-12-25.md#missing-mask-result).
An entry number that cannot be matched to the drive item stops the
check. An absent list entry still leaves the rights unknown.
Shortcut rights cannot stand in for the target. A reported lack of delete
rights withholds the deletion target and blocks dispatch even after
confirmation. A versioned source can still supply its path and scope
for a move comparison. Positive flags confer no new authority.

[Microsoft Graph](https://learn.microsoft.com/en-us/graph/api/resources/permission?view=graph-rest-1.0#properties)
defines a permission ID within one item. Cirrove requests this field
and rejects a repeated ID anywhere in the listing, even for an expired
or otherwise ineligible grant. Multi-page responses require a nonblank
ID on every row. A single page may omit IDs. Separate grants can still
name the same user or group. The adapter discards the IDs after the
inquiry. [Local tests](validation.md#onedrive-permission-changes-between-pages-22-december-2026)
cover a changed role and a denied or missing second page.

For a paged result the adapter [repeats the listing](validation.md#onedrive-paged-role-recheck-22-december-2026)
from the initial endpoint before reporting a direct role or starting
membership queries. The second traversal must complete within the
existing deadline. It compares permission IDs, expiry, the signed-in
user's role and [inheritance source](validation.md#onedrive-inheritance-source-recheck-24-december-2026) and, when requested, eligible
directory groups and their roles. A changed ancestor ID or drive
invalidates a paged result even when both observations report inheritance.
Order, ancestor names and page boundaries may differ.
A discrepancy withholds both roles. A one-page result needs no extra
request. The comparison cannot establish an atomic snapshot or detect
a later revocation.

[Microsoft Graph](https://learn.microsoft.com/en-us/graph/api/resources/permission?view=graph-rest-1.0#properties)
distinguishes a named user from the recipients of a link. Cirrove
excludes grants with a nonempty `grantedToIdentitiesV2` or legacy
`grantedToIdentities` list from both direct and group checks, even
when the link field is absent. It discards the recipient details.
The adapter checks both `grantedToV2` and the older `grantedTo` when
present. If either user object includes `tenantId`, the value must be a
valid nonzero UUID matching the signed-in tenant. A different, malformed
or null value excludes that grant at inquiry and again before permanent
deletion. An omitted tenant field still allows a user ID match. That match
alone cannot verify the tenant of a linked library or establish guest rights.
For item inquiries and permanent deletion, Cirrove also requests
`sharepointIds` with the checkout metadata. An explicit `tenantId` must
be a nonzero UUID matching the account. A disagreement, null or malformed
value stops the inquiry or dispatch even if the user grant omits its tenant.
An absent field leaves this comparison unavailable. No tenant ID is sent
to the client. [Local checks](validation.md#onedrive-folder-tenant-and-mount-changes-22-december-2026)
include the selected destination folder, files without a usable version
and packages. The [path checks](validation.md#onedrive-path-tenant-checks-24-december-2026)
also compare reported tenants on intermediate folders and shortcuts
during inquiry and permanent deletion. The mount root is checked as a
selected item when requested explicitly. An omitted tenant remains unknown.
A user entry mixed with a group, application or device is
ambiguous and contributes no direct user role. A companion `siteUser` may describe
the same user, but its local ID cannot establish the match. Other
unambiguous grants remain eligible.
The CLI and the [Files access dialog](validation.md#inheritance-in-files-24-december-2026)
report inheritance when at least one current grant for the strongest
role identifies an ancestor in `inheritedFrom`. Otherwise the origin
remains unknown. A reference with the same item ID is distinct only when it
also names a different drive. An explicit null, blank or non-string
`driveId` cannot establish the origin. An omitted drive and the
current drive are equivalent for the source comparison. [Microsoft documents](https://learn.microsoft.com/en-us/graph/api/resources/permission?view=graph-rest-1.0)
that OneDrive for Business and SharePoint libraries omit this field.
An inherited Read does not label a stronger Write as inherited. The
service sends only the marker to the client and discards the ancestor ID.
The [Graph permission resource](https://learn.microsoft.com/en-us/graph/api/resources/permission?view=graph-rest-1.0#properties)
defines `DateTime.MinValue` as no expiry. Cirrove treats the UTC value
`0001-01-01T00:00:00Z` and its zero-fraction UTC equivalents like an
omitted expiration time. The [adapter fixture](../crates/cirrove-onedrive/src/lib.rs)
reproduced a permanent Write grant being dropped in favour of Read. It
also checks that a nonzero fraction, an invalid date or an unrelated
owner cannot confer Write.
Cirrove checks expiry after the last page arrives. If Write expires during
pagination, a still-valid Read grant remains visible. The result is a snapshot.
The service reports a finite deadline for the winning direct role and
inheritance marker and a separate one for the strongest confirmed group
role. Equal group roles use the latest expiry among matching memberships.
The [CLI comparison](validation.md#onedrive-expiry-across-inquiries-22-december-2026)
refuses a result if either role expires while waiting for the other path.
Clients compare Unix milliseconds against the local clock. Earlier
development services omit these fields. A missing deadline provides
no assurance of continued access.
Neither a missing role nor a denied query proves a person lacks access.

The optional `item-access --groups` diagnostic reports a separate group
role. For work and school accounts the adapter compares the resolved
drive and item IDs and the [target tenant](https://learn.microsoft.com/en-us/graph/api/resources/sharepointids?view=graph-rest-1.0)
with the signed-in tenant. This applies to linked libraries too. It uses
only Entra group IDs from `grantedToV2.group` on that item and excludes
links, invitations and expired grants. It asks
[checkMemberGroups](https://learn.microsoft.com/en-us/graph/api/directoryobject-checkmembergroups?view=graph-rest-1.0)
about the signed-in user. This read-only POST can confirm transitive
membership with the existing delegated User.Read permission.
In the [Business retest](benchmarks/microsoft-conditional-content-2026-12-24.md#group-identity-correction),
Graph also represented a security group as a site principal and a
legacy user. Cirrove accepts that combination for membership lookup
only when the numeric site principal carries the matching security
claim and the legacy user ID matches the V2 group UUID. The group
result does not enable permanent deletion.

The [Files dialog](benchmarks/microsoft-conditional-content-2026-12-24.md#files-access-dialog)
offers a fresh inquiry with group membership after the initial result.
The service returns an opaque `item_identity` for the
resolved selection. Files sends it back as `expected_item` together
with the original connection and mount. Before requesting grants or
membership the service compares the account, drive, item, path,
parent, shortcut route and file version when available. It ignores
ordinary folder version changes because a child can change them.
Files also checks the returned identity before displaying the result.
Older services without this comparison get no group follow-up from
Files. Closing the first dialog skips the group lookup.

Files and the CLI also [report a named edit link](benchmarks/microsoft-conditional-content-2026-12-24.md#named-edit-link-diagnostic)
when a current users-scoped edit link with a Write role lists the
signed-in work or school account. It checks the V2 recipient ID and
any reported recipient tenant. It does not open the link. The notice
is separate from direct and group roles, including for a destination
folder. Missing evidence leaves link access unknown.

In a [Business group trial](benchmarks/microsoft-move-rights-2026-12-24.md#group-grant-on-a-single-sibling),
the owner saw the group Write grant. Three recipient listings showed
only the owner, though a separate lookup confirmed membership. Cirrove
reported an unknown group role. A conditional content PUT succeeded
between two failed Cirrove replacements. Both local edits exported
exactly. A third Cirrove replacement failed at startup. An
[independent deferred session request](benchmarks/microsoft-move-rights-2026-12-24.md#protocol-result)
returned HTTP 403 for the same version despite successful metadata
and label reads. No automatic fallback to content PUT is enabled.
A [later group session](benchmarks/microsoft-conditional-content-2026-12-24.md#boundary-results)
succeeded on a different sibling. The recipient saw direct Read and
unknown group access on both group and named-link files, yet all four
replacements succeeded. The displayed roles cannot predict this outcome.

The [loopback tests](../crates/cirrove-onedrive/src/group_tests.rs)
cover [up to 100 distinct groups](validation.md#onedrive-group-batches-22-december-2026)
per item. A 101st candidate suppresses the membership
query. A missing batch, unexpected continuation or an ID repeated
or returned for another batch invalidates the entire group result.
Unmatched tenants, unconfirmed membership and unexpected response
IDs leave the result unknown. SharePoint site groups are excluded.
Both identity fields must agree on the group ID when present. Any
reported group tenant must match the target tenant. An entry that mixes
a group with a user, application or device supplies no membership candidate.
The directory request runs only on explicit inquiry. The adapter excludes
group grants that expire before or at the direct inquiry cutoff. An
expiring Owner grant cannot hide a longer-lived Read grant. If there are
no remaining candidates the adapter skips the membership POST.

For confirmed group memberships, the strongest current role wins. For
equal roles, the latest expiry wins. Only a grant matching both can
supply the group inheritance marker. Older services omit the marker.
The [two-account comparison](benchmarks/microsoft-move-rights-2026-12-24.md#group-grant-origin-results)
found group Write without a reported origin on two files. Positive
group origin reporting has loopback coverage only.

The optional lookup uses at most half the remaining group budget. The
service checks current metadata and the route afterwards, even when
the group lookup fails. A timeout can leave the group role unknown
while the direct result remains available for an unchanged location.
A failed location check withholds both results. This includes a shared
Graph retry interval that prevents the final location check. No group IDs
are sent to the CLI. Membership evidence cannot qualify a file for
permanent deletion. Direct and group evidence use the
[same checked listing](validation.md#onedrive-combined-role-inquiry-22-december-2026).
The directory lookup runs separately. Membership or permissions can
change between requests, including between pages. Graph can omit grants. Live group and operation checks remain open.

The service accepts a single dot for the root in `item-access`.
It uses the configured drive and root IDs and requires an ordinary folder.
It reads the role and verifies the folder again, including on a writable
mount. The root has no shortcut route and yields no deletion target.
A dot within a longer path and parent traversal remain invalid.

A writable folder inquiry checks the local upload journal for
[unresolved creation permission failures](benchmarks/microsoft-root-fields-2026-12-25.md#previous-creation-failures-in-the-selected-folder)
in the resolved account, provider, drive and folder. Only a failed
creation with a recorded permission reason supplies the warning.
This includes local refusals before dispatch. The reply carries a
boolean without names or operation IDs. A read-only connection has no
active writer for this comparison. The observation changes neither
the reported Add bit nor admission or retry policy.

Path resolution tracks ancestor folders by drive and item within one account.
Separate links can reach the same folder. A second link inside that folder
can lead to another ordinary folder, even on the first drive. A link back
to an ancestor or a link whose immediate target is another shortcut stops
the lookup before the role query. The filesystem omits known direct chains
from directory snapshots. A cold entry may appear until lookup checks its
target. Listing alone does not fetch target metadata. The regression uses
two local Graph feeds and in-process filesystem operations. It does not
exercise a kernel mount or live Microsoft shares.

For a proposed file move, `item-access --destination-folder` queries each
endpoint separately, checks that the account and mount mode agree, and
reports a change of drive. [Graph's move action](https://learn.microsoft.com/en-us/graph/api/driveitem-move?view=graph-rest-1.0)
cannot move an item across drives. The two inquiries are independent snapshots.

The service rechecks the connection label, running account and writer
after the network requests. It includes a comparison ID generated when
the account engine starts. On current builds the CLI checks the echoed
label, relative path and group option on both responses and sends
`expected_engine` with the destination request. A mismatch stops the
[second lookup](validation.md#onedrive-destination-inquiry-on-the-source-connection-22-december-2026)
before any destination Graph request. A missing or mismatched second echo
stops the comparison. If neither reply echoes the inquiry, the CLI warns
that the service could not confirm the requested paths.
The CLI withholds both roles if the two IDs
differ, only one reply includes an ID or the ID is all zeros. If neither
reply includes an ID, the CLI warns that continuity is unknown and
retains the older account and mode checks. The CLI does not print this
ID. It is not a credential and cannot authorise an operation. A matching
ID cannot rule out changes at the provider between requests.

After reading the role for an ordinary folder, the service fetches the
resolved folder again. A changed name, immediate parent, ID or kind,
loss of access or a missing folder stops the inquiry. An ETag change
alone is fine because children may change. For an item inquiry and again before
permanent deletion, the service reads each shortcut in its source drive.
It compares the shortcut's ID, name, immediate parent, kind and target
(including the destination drive) with the route it followed. An unreadable
or changed shortcut stops the check even if the old target still grants Write.
The service also reads each ordinary folder named on the path below
the mount root, starting with the nearest parent. A changed folder name,
parent ID, item ID or kind, a package or a failed lookup stops the check.
Folder ETags can change when unrelated children change. They do not
identify a change of location. The mount root has no visible parent entry.
When descending through a shortcut, the service checks the linked folder
in its own drive as well as the visible alias. The folder must still be an
ordinary folder, even when the alias and file version are unchanged.
The service does not enumerate the target drive root or walk the linked
folder's parents outside the mount.

Each named folder adds a metadata read within the existing 2.5-second
budget. The service checks up to two ordinary ancestors concurrently
per inquiry, within the account's four interactive request slots. Both
must match before it starts another pair. A refusal drops the other
pending read. Shortcut checks follow separately. A deep or slow path
can still time out. These checks do not run for directory listings or
badges. The individual reads and the provider
operation are separate requests, so changes can still race them.
The [folder fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs)
reproduced a Write result for a moved folder at its old path. For a
three-folder path the local server waits for two requests before either
response. It also denies one request while withholding the other response
and checks that the client closes the pending connection. This exercises
concurrency and cancellation without estimating live Graph latency.
The [CLI test](../crates/cirrove-service/tests/onedrive_move_access_cli.rs)
covers a read-only destination, two write grants, a different drive, a
reassigned account label and a destination that is not a folder. The
diagnostic makes no changes to the mount's move policy.

Writable mounts apply [operation-specific checks](architecture.md)
before local changes on Business and document library connections. A
[repeated trial](benchmarks/microsoft-move-rights-2026-12-24.md#local-creation-check-result)
refused three restricted creations before they could enter the queue.
[File-level grants](benchmarks/microsoft-move-rights-2026-12-24.md#independent-repeat-result)
supported three moves, three replacements and three ordinary removals
in one run. In another run, direct roles became unknown while the
flags remained positive. Three saves failed and exported after restart.
The mode bits and generic file manager menus still reflect the mount.
No positive flag guarantees delivery. In a [mounted recycle
comparison](benchmarks/microsoft-recycle-rights-2026-12-24.md#mounted-result),
Edit without Delete left a file and an empty folder in place.
Delete without Edit allowed ordinary recycling in the same library.
The test did not cover retention rules or permanent deletion.

The OneDrive worker independently [checks current metadata
before dispatch](validation.md#onedrive-move-and-recycle-checks-22-december-2026).
An unreadable source or destination stops a queued move. For a
[cross-folder move](benchmarks/microsoft-folder-relocation-2026-12-24.md#cross-parent-results),
the mount and worker check reported Edit and Delete rights on the
source and Add on the destination. In one library Delete alone failed
even when the file kept its name. [Leaving the name out](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation)
of the request made no difference. In the same trial, files with direct Write
moved out of a read-only folder into one that allowed Add. Renaming them in
place failed because the read-only folder lacked Add. These ten files in one
tenant do not establish the rule elsewhere. A readable destination can still
refuse the write. For [file renames](benchmarks/microsoft-rename-bits-2026-12-24.md#mounted-result),
a reported SharePoint mask triggers checks for Edit and Delete on
the file and Add on its current parent during admission and again at
dispatch. The worker reads the parent by ID without listing children.
An inaccessible parent can therefore hold a queued rename even when
the file is accessible. Workers on organizational connections
configured for rights checks also read the current parent when the source
mask is missing. The checks do not establish
effective permissions before a file manager offers its actions.

For a queued [rename or move](validation.md#onedrive-rename-and-move-policy-22-december-2026),
the worker also checks the source metadata update rule on organisational
connections with a configured identity. A prohibition, unreadable policy
or malformed response stops dispatch. HTTP 404 leaves the conditional
write subject to the other checks. Personal accounts skip this lookup.
In a [Business comparison](benchmarks/microsoft-move-rights-2026-12-24.md), three moves
appeared locally. Only the move between writable folders reached the
new location online. Separate conditional requests returned HTTP 403
for the view-only source and destination cases. The CLI now identifies
which end lacks a reported direct write grant on comparable paths.
This information does not override group or link access.

After a refused move or removal, [synthetic restart checks](validation.md#onedrive-folder-changes-after-refusal-22-december-2026)
show that a notebook with the same ID and ETag cannot be treated as
the original ordinary folder. A missing drive ID during reconciliation
leaves the change for review. A failed operation stays local until an
explicit retry or another applicable recovery action.

Cirrove 0.9.0 supports renaming and moving ordinary folders within a
single writable OneDrive collection, subject to the source and parent
checks above. A positive mask cannot authorize a move across drives or
turn a shortcut or notebook into an ordinary folder.

The [mounted rename implementation](../crates/cirrove-service/src/filesystem.rs)
requires identical shortcut routes for the two parents. The CLI compares
the ordered source drive and shortcut ID pairs for both paths without
printing them. An older service may omit this information. In that case
the CLI reports that it could not compare the paths.

Selecting a file shortcut directly returns the target's role for information.
The service withholds the checked deletion target and refuses dispatch even
when a client supplies the resolved file identity. This is separate from
selecting a file inside a linked folder. The latter remains eligible for
the normal checks as long as the shortcut still points to the same folder.

The versioned file check explicitly selects
[publication](https://learn.microsoft.com/en-us/graph/api/resources/driveitem?view=graph-rest-1.0#properties)
in the same Graph request as the fresh version and location. The
[publication facet](https://learn.microsoft.com/en-us/graph/api/resources/publicationfacet?view=graph-rest-1.0)
can report a published document or a checkout. A
[checkout](https://learn.microsoft.com/en-us/graph/api/driveitem-checkout?view=graph-rest-1.0)
can prevent other people from editing. The adapter returns only the state,
without the checkout holder's identity. For a checked-out file,
[Files and the CLI](validation.md#onedrive-access-in-files-and-the-terminal-22-december-2026)
also show whether the checkout would hold a replacement. A missing
`checkout_blocks_replacement` field on an older reply leaves that decision
unknown. Missing and unfamiliar levels remain
unknown when there is no holder. In a [live Business trial](benchmarks/microsoft-checkout-2026-12-24.md#mounted-result)
the recipient saw `published` with a checkout holder while the owner
saw `checkout`. For an ordinary file, a nonzero directory user ID in
`checkedOutBy` alongside `published` causes a checkout hold. This
combination never establishes ownership. Other inconsistent holder
reports and failed metadata requests still stop the check.

Cirrove withholds the deletion target for a checked-out document and
checks again before dispatch. To compare roles for a proposed move the
service supplies the source path, provider, account and drive separately.
This record omits the item ID and version required for a deletion request.
An older service without this location cannot supply the comparison.
The deletion precaution applies regardless
of who has the checkout. It makes no prediction about Microsoft's deletion
decision. Published and unknown states confer no rights and leave existing
checks in place. Directory listings do not request this information.

Cirrove requests publication and SharePoint IDs in the existing
metadata GET before replacing file contents. For an explicit checkout,
the [replacement check](validation.md#onedrive-replacement-during-checkout-22-december-2026)
requires the holder's Graph user ID to match the connection. A reported
tenant on that user or the item must match the configured tenant. A
missing holder, conflicting principal or inconsistent checkout state
stops the upload and leaves the local edit available for explicit retry.
An omitted publication status without a holder leaves the existing
version and location checks in force. A matching checkout does not grant
write permission. The service does not check the file in or out.
The live trial covered writable opens during and after checkout.
A separate [live worker comparison](benchmarks/microsoft-checkout-2026-12-24.md#in-flight-checkout-result)
stopped a replacement before the first part and another before final
commit. Both exports survived reopening the local journal. The test
used an in-memory vault. A [separate restart trial](benchmarks/microsoft-checkout-2026-12-24.md#worker-process-restart-result)
used the desktop vault with an isolated Secret Service. After a worker
process exit, a new process inspected the same session and completed
the remaining 513 bytes. A checkout during interruption stopped the
other upload before the tail. The keyring stayed available throughout.

For versioned files and ordinary folders other than the mount root
and selected folder shortcuts, the service also queries the resolved item's
[retention label](https://learn.microsoft.com/en-us/graph/api/driveitem-getretentionlabel?view=graph-rest-1.0)
on work and school accounts. The [policy flags](https://learn.microsoft.com/en-us/graph/api/resources/retentionlabelsettings?view=graph-rest-1.0)
describe document restrictions separately for deletion, content updates
and metadata updates. Files reports a locked record separately from checkout. The CLI
also distinguishes unlocked and unknown records. The [replacement summary](validation.md#onedrive-replacement-and-deletion-summaries-22-december-2026)
in both clients distinguishes a read-only mount, a content restriction,
a checkout hold and a missing direct write grant. Positive policy flags
and sharing roles leave actual upload permission unverified. A missing flag, including one omitted by an older service,
appears as unknown. These settings cannot establish a user's rights.
The diagnostic uses the same file eligibility check as the confirmation
dialog and compares the requested path. It does not confirm the entire
selection, decide move permissions or reserve access for later. No label name or other
compliance metadata is returned to the client. The query runs on demand
and again before permanent deletion. Browsing and badges do not query labels.

[Replacement uploads](validation.md#onedrive-retention-before-replacement-22-december-2026)
in the service check the label on the resolved drive and item
after verifying the file and its recorded location. A configured work or
school connection makes one additional Graph read before a content PUT
or session creation, each fragment and the final commit. There is no
cross-step cache. A content prohibition, an invalid tenant, a refused
lookup or an invalid policy response stops the upload. A missing label
(404), an omitted content flag or a recognised Personal account leaves
the other checks in effect. Deletion or metadata restrictions alone
do not establish a content prohibition. New files have no existing item
label to query. A successful check cannot exclude later policy changes.

[Recycling](validation.md#onedrive-recycle-bin-policy-22-december-2026)
checks the deletion flag before sending a conditional DELETE for a
file or folder. A prohibited deletion or a denied or malformed label
lookup leaves the queued change failed. Retry verifies the original
item and checks the policy again before dispatch. The final children
check for folder removal is unchanged. The earlier live observation
of recycling does not cover this additional request.

For permanent deletion, an explicit prohibition stops confirmation and dispatch. A
failed lookup, including HTTP 403 or an invalid response, also stops
permanent deletion. In both cases the service withholds the deletion
target even from older clients. The CLI can still compare roles using
the separate source location and reports a failed check separately. Cirrove
treats a 404 on the label endpoint as unknown and still checks the
file itself before deletion. An omitted flag and a skipped Personal
lookup also leave the respective restriction unknown. Only the recognised
Personal tenant qualifies for this exception. A missing, malformed or
all-zero tenant ID fails the check locally and stops both confirmation
and dispatch. The existing
role, mount and version checks still apply. The adapter does not request
additional consent. Microsoft's delegated permissions table lists
`Files.Read.All` and `Sites.Read.All` for the label endpoint. In one [Business trial](benchmarks/microsoft-folder-only-2026-12-24.md#diagnostic-retry)
with delegated `Files.ReadWrite.All`, creation succeeded but an owner
replacement retry stopped because the policy was unavailable. The [follow-up](benchmarks/microsoft-folder-only-2026-12-24.md#label-endpoint-comparison)
found HTTP 200 with only the exact Graph retention label context.
The adapter treats that response as unknown policy, like
a missing label. The drive and item must match. A partial label, null
settings or a mismatched context fails even if the response contains
otherwise valid policy flags. [Two users](benchmarks/microsoft-retention-2026-12-24.md#read-only-result)
confirmed the context-only result for two files and their folder.
The corrected build uploaded the replacement. Explicit policy blocks
remain in force.
A refused lookup can therefore prevent replacement, recycling and permanent deletion
on a writable drive, including an otherwise legitimate save. Verify label
access with the actual grant before deployment. Request overhead and
throttling during large replacements remain unmeasured.
The [adapter fixtures](../crates/cirrove-onedrive/src/retention_tests.rs)
and [service fixtures](../crates/cirrove-service/src/engine/onedrive_scope.rs)
cover synthetic responses only.

For irreversible deletion, Cirrove requires evidence of a current Write or
Owner role as a conservative local prerequisite. A group-only grant, an owner
absent from the returned list or an unavailable service can therefore prevent
the action. The [service fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs)
exercises a linked target and a changed role before dispatch.
In `stale_writable_file_cannot_reach_the_permanent_delete_prompt`, the
mounted file has version v1, the signed-in user has Write and the server
returns v2. The old inquiry allowed a prompt. The updated inquiry checks
fresh metadata before returning the target, so that prompt is suppressed.
The service now compares the resolved name and immediate parent as well
as the version. This applies to every versioned file inquiry, including
Read grants and read-only mounts, and again before dispatch. A shortcut
alias may differ from the target's name. If the index knows the parent
but the fresh response omits it, the service cannot verify the location.
When neither observation contains a parent, the comparison cannot
establish ancestry. The metadata read leaves the index and cursor alone.

Packages and files without a usable version also require a fresh location
check before returning a role. A changed item type, package status, name
or parent, a contradictory drive ID or a denied metadata request stops
the inquiry. A newly observed version cannot turn that selection into a
deletion target. The [service tests](validation.md#onedrive-roles-without-a-usable-file-version-22-december-2026)
cover simulated Graph responses. The grant must last through the
2.5-second inquiry window. Ordinary editing,
moving and recycle-bin operations still rely on the provider's response.

When the initial inquiry reports Delete, the checked file carries
`require_delete_right: true`. The current clients require this field to
agree with the inquiry before asking for confirmation. The service
[refuses dispatch if the mask disappears](benchmarks/microsoft-list-identity-2026-12-25.md#delete-recheck-result)
on such a target. When no mask was available initially, the flag is
omitted and an explicit denial on recheck still stops dispatch.
Older clients with strict decoding can reject the additional field.
This comparison adds a restriction and cannot grant access.

The window, Files and CLI carry the checked path, account, drive, item ID,
version and running connection ID through confirmation. The ID in the
target must match the one in the inquiry reply. The service compares it
again with its running engine before resolving the deletion. An earlier
confirmation cannot follow the same file into a restarted connection.
The service checks which active mount owns the path before and after the
role inquiry. For a confirmed deletion it checks again before path lookup
and after the provider checks, before handing the request to the writer.
A nested mount covering the selected path stops the operation once the
service sees it. Status updates and provider dispatch are not atomic.
The client and service should be updated together. The current client
can read role information from an older reply without the ID but withholds
the deletion prompt. Older Rust clients with strict target decoding can
reject a reply containing the new field. The Rust clients share a check for nonempty
OneDrive account, collection and item IDs, a mount-relative file path and
one concrete version. Files applies the same checks before asking. A
single quoted version can include a comma. A wildcard or a list of
versions cannot identify the selected revision. The
[CLI test](../crates/cirrove-service/tests/onedrive_delete_cli.rs) uses a
local socket and closes standard input without confirming. It reproduced
the prompt for an empty item ID and now checks refusal before the prompt.
The [Files menu tests](../scripts/test-nautilus-extension.py)
also bind a selection to its original mount and reject a reassigned label.
Files and the CLI reject the entire selection before confirmation if two
paths resolve to the same account, drive and item ID, even across versions.
They also refuse to combine targets from different engine instances.
The CLI checks this with `--yes` too. Equal item IDs on different drives
remain distinct.
The mounted drive can differ from a file's target drive through a shortcut.
Files and the CLI compare the original connection label, account, drive,
root and mount path with a fresh local status before prompting and again
before sending each confirmed request. With `--yes` the first check also
covers the first request. The CLI and Files check the earliest reported
direct role expiry again after each status response before dispatch.
The window checks the selected role when the person confirms.
[Local tests](validation.md#onedrive-expiry-after-confirmation-22-december-2026)
cover expiry before the first request and between files. The desktop compares the selected connection
with the latest displayed account at each dialog transition. In an
[isolated GTK test](../crates/cirrove-desktop/tests/window.rs), a changed
mount path or root during confirmation stopped dispatch. An unchanged
mount allowed the simulated request for a linked file. These client checks
cannot detect changes that the service has yet to report.
The writable service checks for
[pending local changes](validation.md#onedrive-pending-saves-and-permanent-deletion-22-december-2026)
after the remote inquiry and again during checked deletion. An unsaved
working revision or unfinished operation for the resolved account,
drive and item suppresses the confirmation target. The role and move
comparison can remain available. An older client receives no target.
An older service may omit this check. A local change after the final
check can still race dispatch.

The service refuses path-only OneDrive requests,
compares the visible and indexed targets, rechecks role and retention and fetches
current metadata before dispatch. The [ordinary item check](validation.md#onedrive-item-type-checks-22-december-2026)
requires one file or folder object in direct metadata. A malformed field
cannot confirm a file type even with a matching ETag.
A [local rename](validation.md#onedrive-local-renames-during-access-checks-22-december-2026)
published during these checks can invalidate the selection before the
provider sees the new name. The manager checks the writable view again
after a local publication, including when another file with the same
ETag takes the old path. An incomplete local comparison withholds the
role or stops deletion. A changed version stops the request even
when the local index is stale. During this check, a grant must remain valid
through the dispatch deadline. The [adapter test](../crates/cirrove-onedrive/src/lib.rs)
covers expiry just before, at and after that deadline. If the checks exceed
2.5 seconds, the service refuses to start the deletion. The same
[deadline](validation.md#onedrive-dispatch-and-shared-retry-intervals-22-december-2026)
applies during token refresh and before retrying after HTTP 401.
It governs submission to the HTTP client. A client timeout after dispatch leaves the
outcome uncertain. A change after that last read can still race
the request. The [Graph action reference](https://learn.microsoft.com/en-us/graph/api/driveitem-permanentdelete?view=graph-rest-1.0)
does not document an If-Match guarantee for this action. The fixture checks
what Cirrove sends. Server-side enforcement remains unverified. Only the
documented HTTP 204 confirms permanent deletion. A missing item (404),
an unexpected 200 or an accepted request (202) leaves the outcome uncertain.
Check the drive before trying again.

## Files and changes

| | Status | Where |
| --- | --- | --- |
| Reading: listing, opening, streaming large files, cache eviction | real | validation.md, benchmarks |
| Opening the mount folder from the window | real -- Fedora 44 GNOME Wayland with the account signed in, 2026-09-14: the Open in Files button opens Files at the mount, and with xdg-desktop-portal, -gnome and -gtk all stopped and masked it still does, through GTK's fallback. Cancellation is covered on the flow that has a chooser -- Kept offline, + , Folder... raises the portal folder chooser rooted inside the mount, and Escape leaves the pins unchanged and the window running | benchmarks/session-matrix.json |
| Opening a file in an application | real -- in the Ubuntu VM GNOME session: a text editor and a spreadsheet open a mount file from Files, and a headless LibreOffice conversion opens a .docx; confirmed by the account owner double-clicking in the window | vm-recovery-and-real-desktop.json |
| Remote creates, edits, moves and deletions reaching the mount | real -- and now also driven server-side through Graph rather than by Cirrove: folder create visible in 4 s, file create 6 s, a 31 to 111 byte edit 16.4 s with stat's size and the bytes read agreeing at every sample, rename and delete under 2 s, move 16 s | validation.md § change notification, benchmarks/remote-change-propagation.json |
| Saving, renaming, moving, creating and deleting from the mount | real -- 192 changes applied on the live account, zero stuck at last count | write-validation.md |
| Deletion into the provider's recycle bin | Earlier live behavior. The [new label checks](validation.md#onedrive-recycle-bin-policy-22-december-2026) have synthetic coverage only. | ADR 0008 |
| Permanent deletion as a second gesture | fixture for confirmed individual files on writable OneDrive. Folders refused. Cirrove also refuses missing or ambiguous versions locally. The mount defaults to the recycle bin. | [Service checks](../crates/cirrove-service/src/engine/deletion.rs), [OneDrive](../crates/cirrove-onedrive/src/mutation.rs) |
| Cloud sharing inquiry and confirmed link creation (**Manage Sharing…**, `cirrove-desktop --share`, `cirrove share`) | fixture -- confirmed `create-share-link` on eligible writable OneDrive, Google Drive and Dropbox mounts (view-only links on Dropbox). Browser handoff on Nextcloud and Dropbox. No native grants on iCloud or read-only connections | [Service sharing](../crates/cirrove-service/src/sharing.rs), [Desktop dialog](../crates/cirrove-desktop/tests/window.rs), file-manager plugin tests |
| OneDrive folder removal | live for observed-empty folders. Unsettled folders are refused. A concurrent addition can race the provider deletion. | [Live trials](validation.md#a-folders-etag-moves-right-after-it-is-created-and-a-fix-relied-on-it-not-moving) |
| Conflict: a change the cloud refused, discarded from the window or CLI | real -- fourteen folder removals stranded by a chaining fault, cleared with `discard-stuck` | ADR 0005 correction, mutations tests |
| Conflict: two versions of one OneDrive file, both kept | real on linked Business files and in one Personal trial with equal file sizes | [Business](benchmarks/microsoft-recovery-rights-2026-12-24.md#result), [Personal](benchmarks/microsoft-personal-live-2026-12-26.md#step-by-step-outcomes) |
| Names the provider refuses (`:`, trailing `.`, `CON`, `~$`, 256 characters) | fixture -- the rules are Microsoft's published ones, enforced at the mount and tested there; no live attempt recorded | onedrive naming tests, writable_session |
| OneNote notebooks and other packages | decided and enforced -- a package is shown as a folder so its contents can be listed and copied, and every change inside it is refused with `EOPNOTSUPP` at the mount, at any depth: a section file is written by OneNote alone, and letting a text editor save over one offers to corrupt a notebook. Refused before anything is journalled, so it cannot become a stuck change. Fixture-tested end to end through a real mount | writable_session real_a_package_is_readable_and_refuses_every_change_inside_it |
| Offline pinning, per file and per folder, reads with the network gone | real | benchmarks/live-offline-pinning.json, benchmarks/offline-pinning-reachability.json |
| Power loss mid-write | real -- the plug pulled, the journal recovered | benchmarks/journal-under-power-cut.json |
| Deep suspend past the token lifetime | real -- 90 minutes of S3 on the Fedora VM, 2026-09-14: the same process comes back with its mount intact, refreshes its Microsoft grant unprompted, renews both lapsed subscriptions, and receives a change made afterwards in 6 s | benchmarks/deep-suspend-beyond-token-lifetime.json |
| 24 hours of operation | real -- 24.0 hours in the Ubuntu VM, 2026-09-13 15:56 to 2026-09-14 15:55: the mount present in all 1440 samples, memory flat at 43 MiB peak, the index steady, the slowest root listing of the day 7 ms, and unattended recovery from both a deliberate restart and a five-minute link outage | benchmarks/sustained-operation.json |

## Unsupported operations

What the mount answers when asked for something it does not do. Each is a
deliberate answer, not an accident, and the errno is the one a local
filesystem gives in the same situation.

| Operation | Answer |
| --- | --- |
| Hard links, symbolic links, device and special files | not implemented: `ENOSYS` from the FUSE layer |
| Reading extended attributes | none: `ENODATA`, and an empty list |
| Setting extended attributes | not implemented: `ENOSYS` |
| Changing mode, owner or group | `EOPNOTSUPP`: the provider has no such thing, and pretending would lie to the next `stat` |
| Non-regular mode in FUSE CREATE (directories use MKDIR) | `EOPNOTSUPP` |
| A `.Trash` folder in the drive's root, or moving into one | `EOPNOTSUPP` (the provider's recycle bin is the wastebasket) |
| A name the provider would refuse | `EINVAL`; `ENAMETOOLONG` past the limit |
| Renaming with flags other than `RENAME_NOREPLACE` | `EOPNOTSUPP` |
| Renaming or moving a folder without the corresponding provider capability | `EOPNOTSUPP` on Nextcloud, S3 and WebDAV, also on OneDrive in 0.8.0 |
| Any change inside a provider package (a OneNote notebook and what is under it) | `EOPNOTSUPP`: the contents are readable and copyable, and only the application that writes that format can change them safely |
| Shared, writable memory mapping (`mmap` `MAP_SHARED`) | `ENODEV`: files open with `FOPEN_DIRECT_IO`, and the kernel permits only private (`MAP_PRIVATE`) mappings on a direct-I/O file even with `FUSE_DIRECT_IO_ALLOW_MMAP`. Read and private mmap work, so ordinary applications -- text editors, LibreOffice -- open files; a program that requires a shared mapping does not. |

## Desktops and distributions

The [signed Pacman repository](distribution.md#signed-pacman-repository)
targets x86_64 Arch Linux and Omarchy. An Arch container verified the live
repository signatures and all three 0.9.3 package downloads. The Arch VM
trials below used CI packages directly. CachyOS and EndeavourOS are untested.

The signed APT repository targets Ubuntu 24.04 LTS (`noble`) and 26.04 LTS
(`resolute`). CI checks the same core and desktop packages in `ubuntu:24.04`
and `ubuntu:26.04`. Offline COPR builds target Fedora 44 and 45 with Fedora
43 retained during the transition (`fedora-43-x86_64`, `fedora-44-x86_64`,
`fedora-45-x86_64`). The `rpm-package` job uses `fedora:45`. GitHub Release
RPMs from 0.5.0 through 0.9.2 were built on Fedora 42.

Desktop reboot evidence below covers Ubuntu 24.04 and Fedora 44.
Ubuntu 26.04 and Fedora 45 have no recorded desktop VM trial here.

| | Status |
| --- | --- |
| Arch, Hyprland (Omarchy), Quickshell tray, Nautilus 50 | real -- the development machine |
| GNOME session (Wayland), AppIndicator tray, Files | real -- Fedora 44 and Ubuntu 24.04 in VMs: the tray registers with the shell and survives a reboot, Files loads the extension, and with an account signed in the icon is drawn in the top bar (Ubuntu 2026-09-13, Fedora 2026-09-14 -- the latter also showing the mount in the Files sidebar and the kept-offline badge on a pinned file) |
| KDE Plasma 6 session (Wayland), tray, window | real -- Fedora 44 VM, 2026-09-13: the packaged autostart starts the tray, it registers with KDE's own StatusNotifierWatcher and appears in the tray with nothing installed alongside it, the window renders under KWin as a native Wayland client with its own icon in the task bar, and it follows the system dark-style preference. Portal folder opening is untested here for want of an account. See [the record](benchmarks/plasma-session-coverage.json) |
| X11 session, either desktop | real -- Ubuntu 24.04 VM, 2026-09-14, with the account signed in: GNOME on Xorg and Plasma on X11, the window rendering, the tray registered and the drive mounted in both. This is where the X11 application identity defect was found: the window's WM_CLASS was the binary name, so no shell could match it to its desktop entry | benchmarks/session-matrix.json |
| KDE Plasma 5.27 session on Ubuntu (Wayland and X11) | real -- Plasma 5.27 added alongside GNOME on the Ubuntu VM, 2026-09-14, both session types with a real account: native Wayland without falling back, the tray on KDE's own watcher, and the portal reporting a dark preference where GNOME reports none | benchmarks/session-matrix.json |
| Ubuntu 24.04 packages installed on a clean system | real -- CI runner and an Ubuntu 24.04.4 Desktop VM through a reboot and purge |
| Fedora packages installed on a clean system | real -- the then-current Fedora 42 CI container and a Fedora 44 Workstation VM reinstalled 2026-09-14 with nothing Cirrove needs pre-installed: the two rpms alone pulled in nautilus-python and the GNOME appindicator extension, SELinux stayed enforcing with no denial, the tray and Files came back after a reboot from the packaged autostart, and removal left no file named cirrove under /usr or /etc. A sign-in the same morning closed the rest: the drive mounts under SELinux enforcing with zero AVC denials of any kind, a 67 KB file reads end to end through FUSE, the tray goes Active and the shell draws it, Files shows the mount and the branded badge, and all of it survives a reboot with nothing started by hand. See [the record](benchmarks/fresh-fedora-installation.json) |
| Debian stable | not claimed: older than the desktop floor |
| Uninstall with a live account | real -- Fedora 44 VM, 2026-09-14, packages removed with the drive mounted and 2.6 GB of state: nothing packaged survived under /usr or /etc, the state directory and the keyring grant were left alone, and stopping the service unmounted cleanly with no stale handle. The removal does leave the daemon running from a deleted binary still serving the mount until the session ends. `cirrove local-data` now reports what is kept and `--discard-removed` reclaims what an earlier removal set aside | benchmarks/clean-uninstall.json |
| Arch packages installed on a clean system | real -- an Arch 2026.09.01 VM installed unattended on 2026-09-14, packages from CI: every file where it belongs including the German catalogue, service and tray back after a reboot from the packaged autostart alone, the window German from the package, and pacman -Rns leaving nothing named cirrove behind. Note that Arch does not install the optional Files and tray integration: unlike Fedora's and Debian's Recommends, optdepends are the user's to add. The follow-up on 2026-09-15 verified Microsoft sign-in, indexing and remount on reboot. Automatic login left the keyring locked. Reads succeeded after unlocking it. | [Initial installation](benchmarks/arch-clean-install.json) and [M6 fresh installation evidence](acceptance-ledger.json) |
| Package upgrade under a live account | real -- Fedora 44 VM, 2026-09-14, r409 to r418 and back: the account, the credential in its keyring and a pin survive both directions and exactly one Files extension remains. Neither direction restarts the daemon or the tray, which go on running from deleted binaries, so the person stays on the version they replaced; the window now says so. See [the record](benchmarks/upgrade-and-rollback.json) |

## Google Drive preview

Google My Drive runs through the shared engine, store, cache, journal, pinning and
FUSE mount. Read-only and read-write OAuth grants produce the matching mount mode.
My Drive listing, polled changes, bounded reads, duplicate names, offline cache
reopen and OAuth guards have synthetic coverage. Native Google Docs and Sheets
appear as read-only package folders with bounded DOCX/XLSX exports; one item of
each type was checked live on the original account. PDF and OpenDocument formats
are also exposed. One exact Shared Drive Doc with heading, bold/italic text and
bullets and one Sheet with a frozen bold header, currency formatting, two
formulas and a column chart passed API readback, all six direct exports and all
six repeatable reads through a fresh private mount. Only those two registered
fixtures were then trashed. This is representative structured-content evidence,
not arbitrary-document or native-writeback coverage. Shared Drive discovery and
a separate collection have synthetic and one bounded Workspace live
run: root, folder, binary content, feed recovery after a drive-level change,
restart and small native exports passed in an isolated mount. See the
[live record](benchmarks/google-shared-drive-live.json). Explicitly granted
Shared Drive writes have bounded live create, crash/restart, rename, move,
replacement and trash evidence from one isolated Workspace administrator;
the reviewed branch also passed a separate no-bypass writable FUSE create and
independent exact-ID/hash readback. A separate one-hour private mount completed
61 matching reads with a fresh Shared Drive feed and clean private shutdown.
Another fresh private mount retained an empty content cache for one hour through
one accepted indexing interval, then read an exact uncached 16,777,263-byte
fixture in 5.247 seconds and shut down without changing the installed service.
Restricted roles and longer sessions remain unverified. See
the [mounted record](benchmarks/google-shared-writable-mount-live.json),
[no-bypass record](benchmarks/google-shared-production-gate-live.json) and
[hour record](benchmarks/google-shared-hour-session-live.json), plus the
[large late-read record](benchmarks/google-shared-late-large-uncached-live.json).

A bounded live writable run on one separate account completed binary file create,
in-place edit, editor-style atomic replacement, file and folder rename/move,
regular-file deletion, observed-empty folder removal, conflict preservation and
daemon restart. An existing Google binary file was also pinned until resident and
then unpinned. A broader installed-mount run added a 20 MiB-plus write with direct
Drive hash comparison, LibreOffice ODT and DOCX saves, held-descriptor atomic
replacement, an externally renamed file followed and edited through the mount,
and pin/unpin through the natural path presented by Files and Dolphin. The last
case exposed and corrected a mismatch between FUSE's writable-name overlay and
control-socket path resolution; its negative regression control and installed
live retest are recorded. The September folder rename and move results predate the
per-adapter capability checks. A [December trial](benchmarks/non-onedrive-expansions-and-browser-live-2026-12-27.md#arm-2--isolated-google-drive-google-personal--cirrove-calista-workspace-pass)
exercised the enabled mount on two My Drive accounts. Since 0.8.0, `rmdir` scans every
child page and trashes conditionally. In 0.9.0 it resolves the strong v2
ETag after the scan. These checks have synthetic coverage only.
The list and PATCH remain separate requests. Drive also offers no atomic
sibling-name reservation. See
[Google Drive](google-drive.md), the
[writable mount record](benchmarks/google-drive-writable-mount.json) and the
[broader live record](benchmarks/google-drive-live-acceptance-2.json).

## iCloud development and Linux editor formats

iCloud Drive ships in preview starting in [0.5.0](../README.md#icloud-integration-progress). Its
[validation record](icloud-write-integration.md) distinguishes provider content
verification from application import and save fidelity.

Native iWork Trash and restore verify v2 content under the selected document's
exact archive root. For numbered copies such as `Report 2.numbers`, they also
accept the single explicit `Report.numbers` wrapper that iCloud can retain in
its export. All inner paths and bytes still contribute to the content identity;
extra roots and unrelated names remain refused. Retained v1 operations and the
strict archive-comparison API keep their original root requirements. This
[focused regression record](benchmarks/icloud-numbered-copy-trash-2026-10-11.json)
separates synthetic coverage from installed real-account verification.

| Format and workflow | Observed scope | Remaining limit |
| --- | --- | --- |
| Native Numbers file opened read-only in LibreOffice Calc | One actual iCloud Numbers archive opened in a visible Calc session with A2=11, B2=3 and C2=14; the original archive stayed unchanged. | C2 imported as a numeric VALUE, with `getFormula()` returning `14`, rather than the SUM formula shown in Apple Numbers. Formula-preserving native Numbers editing is not established. |
| XLSX created and edited in LibreOffice Calc | One local file was created, reopened, saved once and reopened again with `SUM(A2:B2)` preserved and values changing from 7/3/10 to 11/3/14. An independent OOXML inspection confirmed both snapshots. | This local application trial does not establish iCloud upload, atomic replacement, remount or installed acceptance. |
| Historical isolated iCloud mount trial, 5 October | One actual Calc save and reopen retained 7/3/SUM=10; its source and sealed content stayed preserved after the trial stopped. A separate fresh read-only mount verified the owned folder, but did not list the final XLSX. | This individual trial's cloud save remains unconfirmed, and its second save was not attempted. The initiating refusal remains unexplained; later successful trials do not retroactively confirm this one. |
| Historical Calc temporary-file cleanup controls | Diagnostics reproduced a local journal refusal. The correction passed a regression that failed before the change, retained-byte/restart checks, and three matrices of 40 hostile identity/dependency controls. | These synthetic controls alone establish no actual cloud save. The separate 6 October trial below supplies bounded provider evidence. |
| Two Calc XLSX saves through a fresh isolated iCloud mount, 6 October | Calc saved and reopened 7/3/SUM=10, then 11/3/SUM=14. Independent DATA reads matched both source byte streams; a separate normal read-only remount matched all 5,612 B bytes. A subsequent independent Trash reader matched all 5,281 original A bytes. | One bounded ordinary XLSX workflow, with UNO observations and no human GUI witness. The Trash CLI succeeded, while its controller retained a reporting exit 1. Restoration, native iWork fidelity, repeatability and installed acceptance are not established. |
| Genuine edited Numbers B imported into Calc and exported once as XLSX, 6 October | A fresh headless, network-isolated Calc session read the genuine Apple-edited export, preserved cached 17/3/20, exported one XLSX copy and reopened it with the same measured cells. The Numbers source stayed unchanged. | Import and reopen both exposed C2 as VALUE with `getFormula()` returning `20`, not SUM. The conversion workflow completed but formula fidelity failed; no native Numbers save or GUI acceptance was tested. |
| [Genuine Pages B imported into Writer and exported once as DOCX, 7 October](benchmarks/icloud-pages-writer-private-library-2026-10-07-2f2fec37-6b7c-40aa-b8db-49fa98d5192c.json) | A headless, network-isolated session with a verified private `libwpg` capsule imported Pages read-only and reopened its one DOCX export read-only. Both retained the exact 93-byte text as one paragraph; independent ZIP CRC/OOXML checks agreed and the source stayed unchanged. | Text-only conversion. Fonts, layout, media, native Pages save and general format fidelity remain unproved. The host dependency remained absent; no system package repair, GUI or installed acceptance was tested. |
| [Two Writer DOCX saves through a fresh isolated iCloud mount, 7 October](benchmarks/icloud-writer-mounted-docx-2026-10-07-f015bd4d-44a1-4676-88ca-a0a0445ed9ab.json) | Writer created and reopened A, then edited, saved and reopened B, preserving the exact registered paragraphs. Independent DATA reads matched all 5,829 A and 5,906 B bytes; a normal read-only remount matched B and a typed Trash observer verified original A. Independent audit passed 29/29; all owned processes and mounts closed. | One headless ordinary DOCX workflow using the genuine Pages-to-DOCX conversion as its seed. Native Pages saving, layout/fonts/media, GUI, repeatability and installed acceptance remain unproved. Application network access was disabled; the mounted daemon performed authorized cloud writes. |
| [Genuine Keynote B imported into Impress and exported once as PPTX, 7 October](benchmarks/icloud-keynote-impress-pptx-2026-10-07-20d21b4e-a918-41db-b7f5-e1a0fb3c593c.json) | A headless, network-isolated session loaded Keynote read-only and reopened one PPTX export read-only with the exact title and subtitle on one slide. Independent ZIP CRC/slide XML and terminal checks passed 28/28; source and tool pins stayed unchanged. | Text-only conversion. Layout, fonts, media, transitions, animations, native Keynote save, GUI and installed acceptance remain unproved. |
| [Two Impress PPTX saves through a fresh isolated iCloud mount, 7 October](benchmarks/icloud-impress-mounted-pptx-2026-10-07-85ee1211-763d-46b7-b7a7-2886e6867e0d.json) | Impress created and reopened A, then edited, saved and reopened B with the exact registered title and subtitle. Independent DATA reads matched all 8,304 A and 8,416 B bytes; a normal read-only remount matched B and a typed Trash observer verified original A. Independent audit passed 24/24; all owned processes and mounts closed. | One headless ordinary PPTX workflow using the genuine Keynote-to-PPTX conversion as its seed. Native Keynote saving, layout/fonts/media/animations, GUI, repeatability and installed acceptance remain unproved. Application network access was disabled; the mounted daemon performed authorized cloud writes. |
| [Genuine Pages DATA create and overwrite through a fresh iCloud mount, 7 October](benchmarks/icloud-pages-data-create-replace-2026-10-07-e5ed45e4-02cd-45e3-8ea1-20568c3e6a3a.json) | Independent actual DATA A verification preceded the sole B overwrite. Current B and exact original A in Trash matched all source bytes; audit passed 53/53. A [separate normal read-only remount](benchmarks/icloud-pages-data-readonly-remount-2026-10-07-e751e06a-51e0-48be-b964-f510b3e78f1b.json) matched the full current B identity and all raw bytes, with audit 37/37. All owned processes/mounts closed without replay. | Genuine Apple-exported Pages archives copied through ordinary FUSE writes. The [subsequent exact-ID Apple open](benchmarks/icloud-pages-data-apple-reopen-2026-10-07-df50f6ee-f23c-4229-860d-0c209fe78821.json) failed with “This document can’t be opened right now.” Audit 28/28 verified the retained failure and owned-tab closure; cause unresolved, no reload or retry. This differs from the successful PACKAGE reopen. Native Linux Pages saving, broader fidelity, reliability and installed acceptance remain unproved. |

A [separate Numbers DATA normal read-only remount](benchmarks/icloud-numbers-data-readonly-remount-2026-10-07-8d791c0c-5902-44e6-b184-d39a2ad5935e.json)
matched the exact current B revision and all 138,943 bytes, with independent audit
49/49. The [subsequent exact-ID Apple Numbers open](benchmarks/icloud-numbers-data-apple-reopen-2026-10-07-d6466c5a-d307-4552-90a1-887a91ff9300.json)
failed with “This spreadsheet can’t be opened right now.” The exact row and
editor UUID were verified; both owned tabs closed, with no reload, edit or retry.
Independent audit 22/22 verified the retained failure and owned-tab closure;
no values or formula were observed. Its cause remains unproved. These DATA
refusals do not replace the separately successful genuine PACKAGE reopen evidence.


These results are specific to the tested files and installed LibreOffice build.
Do not infer general iWork format fidelity from readable cell values. The installed
Numbers, Pages and Keynote LibreOffice filters are import-only; no native iWork
save or export is promised. The same genuine Numbers B has separate
[Apple edit/export evidence](benchmarks/icloud-numbers-edited-b-donor-2026-10-06.json)
and [replacement/recovery evidence](benchmarks/icloud-flat-numbers-native-final-2026-10-06.json);
content preservation there does not establish Linux application formula fidelity.
The broader native editor matrix remains open. Preserve native originals when
testing conversions. See the
[two-save DATA and remount record](benchmarks/icloud-calc-after-metadata-publication-2026-10-06.json),
[original Trash read](benchmarks/icloud-calc-trash-original-2026-10-06.json),
[genuine-B Calc conversion and its retained initial setup refusal](benchmarks/icloud-numbers-calc-genuine-export-2026-10-06.json),
the [registered Calc trial](benchmarks/icloud-calc-editor-2026-10-05.json),
the [partial mounted trial](benchmarks/icloud-calc-mounted-editor-2026-10-05.json),
the [fresh read-only observation](benchmarks/icloud-calc-retained-read-2026-10-05.json),
and [independent Numbers decoding](benchmarks/icloud-numbers-independent-decoder-2026-10-05.json).
