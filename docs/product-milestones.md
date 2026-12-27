# Product milestones

Milestones 1–6 cover OneDrive 1.0. Milestone 7 covers bounded iCloud acceptance.
See the [current roadmap](roadmap.md) for outstanding work across providers.
The checkboxes and [acceptance ledger](acceptance-ledger.json) are the single
source of truth for current acceptance status (`python3 scripts/acceptance-ledger.py --blockers`).
Detailed per-criterion audit history lives in the ledger and the linked
measurement reports; keep private account measurements local.

## Reading progress on 26 December 2026

**79 of 83 acceptance criteria met.** Each box counts once, when all
required evidence is available. The ledger lists zero open release
blockers. This describes the checklist only; it does not establish
that a particular build has shipped or been installed.

| Scope or group | Accepted | Remaining criteria |
| --- | ---: | --- |
| M1 Read-only foundation | 9/9 | None |
| M2 Safe file changes | 9/9 | None |
| M3 Offline availability | 5/5 | None |
| M4 Complete OneDrive coverage | 16/18 | 2 live Microsoft sharing/permission trials ([denied-root folder share](#shortcuts-and-shared-folders), [effective item permissions](#item-permissions)) |
| M5 Polished desktop experience | 20/20 | None ([independent visual and keyboard review](desktop-visual-review-2026-12-22.md#cross-provider-independent-visual-and-keyboard-review-25-december-2026) completed) |
| M6 Installable OneDrive 1.0 | 14/16 | 2 out-of-agreed-scope public update repositories (signed APT, Fedora COPR); [guide](guide-review-2026-12-22.md#cross-provider-independent-review-and-isolated-walkthrough-25-december-2026) and [security](security-review-2026-12-25.md) reviews completed |
| M7 Full iCloud release acceptance (separate experimental scope) | 6/6 | None within bounded scenarios; installed delivery remains on HOLD |

All **62/62** OneDrive 1.0 release-scoped criteria and all **3/3** independent
reviews (visual/keyboard accessibility, user guide/support policy/diagnostics
and security) are complete, plus live OneDrive Personal (`consumers`) sign-in,
mounted I/O and conflict recovery (**79/83**). Closing the two remaining
[live Microsoft SharePoint trials](onedrive-live-validation.md#required-observations)
would bring in-scope acceptance to **81/83**. The two public update channels
(signed APT and Fedora COPR) sit outside the agreed initial release scope and
require an operational hosting and key-custody decision before publication
(**83/83**). If a tenant policy prevents a required Microsoft setup, keep that
criterion open and record the constraint.

### External requirements checked on 26 December 2026

On 24 December, [two licensed Business test users](validation.md#microsoft-test-account-readiness-24-december-2026)
ran concurrently on separate read-only mounts and passed the
[live file comparison](benchmarks/microsoft-account-isolation-2026-12-22.md#live-file-comparison-24-december-2026)
and [offline keyring status check](benchmarks/microsoft-offline-status-2026-12-24.md#results-with-one-business-account),
and on 26 December an isolated
[Microsoft Personal (`consumers`) trial](benchmarks/microsoft-personal-live-2026-12-26.md)
verified live sign-in, mounted reads, offline writes, `export-save`, same-size
`412` conflict detection and `keep-both` recovery across daemon restart.
The [historical connections](validation.md#historical-microsoft-connections-23-december-2026)
share one business identity and primary drive and must not be reused as
isolated test accounts. Only the four criteria below remain open across the
entire checklist:

| Open criterion | Verified so far | External input or evidence still required |
| --- | --- | --- |
| M4 Folder-only share with denied drive root | [Private site, nested link, group folder and `ViewFormPagesLockDown` broken-inheritance grants](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance) all returned empty HTTP 200 roots after sharing; [simulated HTTP 403 root kernel tests](benchmarks/microsoft-folder-only-2026-12-24.md#kernel-results-with-a-denied-linked-root) passed | Live SharePoint/OneDrive grant that explicitly refuses root enumeration (`HTTP 403`) while permitting the shared subfolder |
| M4 Effective item permissions before restricted actions | [Mounted SharePoint rights, checkout, list-identity, nameless move/rename and root-signal trials](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation) across two Business users, plus synthetic kernel-FUSE move-rights and maskless-root recovery regressions | Resolve operation-specific prediction gaps across named-link and root-without-mask grants ([matrix below](#item-permissions)) |
| M6 Signed APT update channel *(out of agreed scope)* | [Local signed-index, `N`/`N-1` rollback-pair retention, key-rotation and expiry tests](distribution.md#local-apt-channel-test) using disposable keys | Scope approval, public repository hosting, production signing-key custody and live client upgrade/rollback trial |
| M6 Fedora COPR update channel *(out of agreed scope)* | [Offline Fedora 42 SRPM rebuild, 352-crate permissive-licence check and zero-prebuilt-binary `--copr` preparation](distribution.md#offline-fedora-source-rpm) | Scope approval, public COPR project build and clean Fedora client install/upgrade trial |

## 1. Reliable read-only foundation

- [x] Installable user service, login startup and clean intentional shutdown.
- [x] Recovery after process failure, suspend/resume and loss of network access.
- [x] Real token expiry/refresh and visible reauthentication when consent expires.
- [x] Responsive navigation during initial indexing and competing downloads.
- [x] Remove Graph metadata checks per cache block from the validated read-session
      fast path; implement and measure shared session setup, bounded sequential
      windows and safe renewal as specified in [read-session efficiency](adr/0004-read-session-efficiency.md).
- [x] Push-triggered metadata updates, reconnection/catch-up and periodic recovery checks, with provider delivery and local reaction latency measured separately.
- [x] Bounded memory and background work with large libraries and long sessions.
- [x] Reclaim inactive namespace views with correct FUSE lifetimes; pass the
      500,000-file traversal, invalidation and 24-hour churn memory gates in
      [namespace memory](adr/0005-namespace-memory.md). Content-cache limits do not
      satisfy this requirement.
- [x] Real restart/outage checks and at least 24 hours of sustained operation.

**Accepted evidence and scope boundaries.** All nine M1 criteria are closed by
registered kernel, transport and live-account measurements:

- **Lifecycle and sustained operation:** [Service lifecycle and suspend](benchmarks/service-lifecycle-and-suspend.json),
  [deep suspend beyond token lifetime](benchmarks/deep-suspend-beyond-token-lifetime.json),
  [revoked grant and reauthentication](benchmarks/revoked-grant-and-reauthentication.json)
  and the [24-hour sustained run](benchmarks/sustained-operation.json).
- **Read-session and notification efficiency:** Shared conditional read
  sessions and bounded disk-staged windows reduce a 1 GiB read from 512 Graph
  metadata calls to 2 setup requests ([ADR 0004](adr/0004-read-session-efficiency.md)).
  Graph Socket.IO push hints and bounded directory revalidation separate
  upstream notification delay from local reaction time
  ([ADR 0003](adr/0003-change-notifications.md)).
- **Namespace memory and giant directories:** Reference-counted FUSE view
  retirement, indexed SQLite name lookups ([11.06 ms for 17 lookups in 500k files](benchmarks/indexed-name-lookups.json)),
  paged disk-backed `OPENDIR` snapshots with [4.33–5.23 ms early prefix publication](benchmarks/early-directory-prefix.json),
  [targeted invalidation](benchmarks/targeted-invalidation.json),
  [compact shared payloads](benchmarks/compact-namespace-churn.json) and idle
  glibc arena trimming (`benchmarks/namespace-malloc-trim.json`) satisfy
  [ADR 0005](adr/0005-namespace-memory.md). One cached-navigation round in the
  full capacity suite spiked to 618.75 ms over the 500 ms target before
  passing three isolated reruns at 29.21–46.03 ms and a full rebuild
  ([retest record](benchmarks/namespace-navigation-retest-2026-12-22.json)).

## 2. Safe file changes

- [x] Provide create, update, rename, move and regular-file deletion contracts.
- [x] Refuse populated or unsettled folders and remove observed-empty OneDrive folders.
- [x] Durable local file contents and journal before local-save acknowledgement.
- [x] Persisted upload progress, resumable transfers and idempotent recovery.
- [x] Version-conditional changes and preservation of both sides of conflicts.
- [x] Distinct local-save, pending-upload, uploading, uploaded and failure states.
- [x] Correct application save patterns, truncation and atomic replacement.
- [x] Crash/fault tests at every durable transition and concurrent remote edits.
- [x] Opt-in write consent and live tests in a dedicated Cirrove test folder.

**Accepted evidence and scope boundaries.** The [local edit journal](adr/0002-durable-local-edits.md)
separates mutable working files from sealed save generations, orders uploads,
moves, replacements and deletions through confirmed receipts, and retains
uncertain or conflicted saves for offline/active export (`cirrove export-save`).
Crash and power-loss transitions are covered by fault injection and the
[power-cut measurement](benchmarks/journal-under-power-cut.json); writable FUSE
namespace retirement is verified in a 20,021-view mount fixture.

Writes remain strictly opt-in (`--write-access` / **Allow changes**). Populated
or unsettled folder removals are refused, OneDrive folder rename/move remains
disabled in regular builds ([compatibility.md](compatibility.md)), and bounded
test-folder mutations do not claim arbitrary production-drive reliability.

## 3. Offline availability

- [x] Persistent per-file and recursive-folder pinning with storage reservations.
- [x] Clear unpin/free-space behavior and accurate availability status.
- [x] Offline access and editing of pinned content, including across restart.
- [x] Unsent changes excluded from cache eviction and connection cleanup.
- [x] Disk-full recovery preserves edited data and explains required action.

**Accepted evidence.** [Pinning tests](../crates/cirrove-service/src/engine/pinning.rs)
account for stream staging and one ordinary read block across seven cache
budgets, enforce the file-size reservation floor, preserve unsent saves across
eviction, `disable` and `forget`, and retain multi-alias pin ownership in
metadata schema 9 ([overlapping pins](benchmarks/microsoft-overlapping-pins-2026-12-25.md)).

## 4. Complete OneDrive coverage

**16 of 18 criteria accepted.** The **2** remaining open boxes require
[live Microsoft sharing or permission setups](onedrive-live-validation.md#required-observations)
that cannot be substituted by synthetic HTTP fixtures. See
[compatibility.md](compatibility.md#onedrive-selection-and-identity-checks) for
the documented selection, shortcut and permission rules.

### Microsoft accounts

- [x] Use a Business account on a live mount and complete browser reauthentication from the window.
- [x] Exercise the Personal replacement commit and conflict path in an HTTP fixture.
- [x] Verify Personal sign-in, mounted reads, writes and conflict recovery on a real account.
- [x] Run two Microsoft accounts concurrently and verify account isolation.

[Two licensed Business accounts](benchmarks/microsoft-account-isolation-2026-12-22.md#live-file-comparison-24-december-2026)
ran concurrently on separate mounts, rejected cross-account reauthentication
and preserved isolated bytes, roles and pins across offline restarts. Personal
(`--tenant consumers`, `driveType: "personal"`) sign-in, mounted reads, offline
pinning, offline writes, `export-save` before and after a same-size `HTTP 412`
conflict, `keep-both` conflict-copy upload and post-restart readback passed on a
[live Microsoft Personal account](benchmarks/microsoft-personal-live-2026-12-26.md),
complementing the
[lost-commit journal fixtures](validation.md#onedrive-personal-lost-commit-response-22-december-2026)
and [kernel-FUSE Personal conflict suite](validation.md#personal-conflict-copy-readback-25-december-2026).

### Drive selection and SharePoint

- [x] Present drive choices and accept an explicit drive selection in the CLI.
- [x] Select a non-default drive from multiple Microsoft drives during sign-in.
- [x] Connect a SharePoint document library as an independent drive and verify its mount.

All three criteria passed in [live Business tenant trials](benchmarks/microsoft-drive-selection-2026-12-22.md):
direct SharePoint library mounting by drive ID, collaborator updates across
service restart, and [site-assisted CLI selection](benchmarks/microsoft-drive-selection-2026-12-22.md#site-assisted-list-trial-24-december-2026)
among duplicate display names with root verification across reauthentication.

### Shortcuts and shared folders

- [x] Read and pin existing content, then write and remove a disposable file through a linked library on a Business account.
- [x] Handle deleted Graph shortcuts and bound cyclic discovery in fixtures.
- [x] Check duplicate shortcuts to one target and cycles on real shares.
- [x] Check moved or deleted shortcuts and targets across real drives.
- [ ] Verify a folder-only share without permission to enumerate the drive root.

[Live shortcut trials](benchmarks/microsoft-shortcuts-2026-12-24.md) verified
moving and deleting shortcuts and targets, feed retirement, queued edits across
link removal, refusal of permanent deletion when two aliases resolve to one
target, and cycle bounding across restarts. Across
[folder-only shares, private SharePoint libraries, personal view links and nested group grants](benchmarks/microsoft-folder-only-2026-12-24.md),
[nested shortcut refresh](benchmarks/microsoft-nested-refresh-2026-12-25.md) and
[broken-inheritance libraries under active SharePoint `ViewFormPagesLockDown`](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance),
Graph changed pre-share `HTTP 403` roots into empty `HTTP 200` filtered roots. Kernel
tests with [simulated `HTTP 403` root refusals](benchmarks/microsoft-folder-only-2026-12-24.md#kernel-results-with-a-denied-linked-root)
pass warning display, dual-alias offline pinning and online recovery, leaving
only a live `HTTP 403` denied-root observation open.

### Item permissions

- [ ] Determine effective item permissions before offering restricted operations.
- [x] Verify read-only items inside a writable drive with a restricted account.
- [x] Revoke access to one item and check listing, cached reads and pending edits.

Read-only siblings inside a writable shared folder
([sibling trial](benchmarks/microsoft-folder-only-2026-12-24.md#sibling-result))
and live access revocation across cached files, unopened files and pending
edits ([revocation trial](benchmarks/microsoft-item-revocation-2026-12-24.md))
are closed. Permanent deletion and `keep-both --check` bind confirmations to
account, drive, item identity, version, parent location, checkout state,
retention fields and direct/group role expiry
([checkout](benchmarks/microsoft-checkout-2026-12-24.md),
[retention](benchmarks/microsoft-retention-2026-12-24.md),
[list identity](benchmarks/microsoft-list-identity-2026-12-25.md),
[preview drift](benchmarks/microsoft-preview-drift-2026-12-25.md),
[atomic replacement rights](benchmarks/microsoft-atomic-rights-2026-12-25.md)).

The first box remains open because SharePoint/Graph metadata does not yet
predict every write outcome across grant types:

| Operation | Live Business observation | Remaining question |
| --- | --- | --- |
| Create | [Restricted subfolders](benchmarks/microsoft-move-rights-2026-12-24.md#local-creation-check-result) stopped locally (`EACCES`). At library roots that omit a rights mask, creation succeeded on a [team library](benchmarks/microsoft-recovery-rights-2026-12-24.md#team-library-result) and failed on a [restricted root](benchmarks/microsoft-creation-failure-2026-12-25.md#results) while keeping local exports. [Root probes](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-3-results--sharepoint-library-root-add-preflight-signals) confirmed Graph v1.0 exposes no list-root mask and SharePoint REST rejects Graph-audience tokens (`401`). | Requires a separate SharePoint-audience grant or post-dispatch handling when a library root omits `listItem`. |
| Keep both copies | [Owner](benchmarks/microsoft-recovery-rights-2026-12-24.md#owner-recovery-result) delivered both copies; [restricted recipient](benchmarks/microsoft-recovery-rights-2026-12-24.md#restricted-root-recovery-result) kept the original export UUID; [stale previews](benchmarks/microsoft-preview-drift-2026-12-25.md#results) refused dispatch. | Non-owners granted access via SharePoint site groups at a mask-less library root remain `Add: Unknown` under Graph-only tokens ([root probes](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-3-results--sharepoint-library-root-add-preflight-signals)). |
| Replace | [Conditional saves across direct, group and named-link grants](benchmarks/microsoft-conditional-content-2026-12-24.md#boundary-results) and [inherited folder comparisons](benchmarks/microsoft-inherited-replace-2026-12-25.md#results) succeeded; restricted opens stopped locally. | Why did [three earlier saves](benchmarks/microsoft-move-rights-2026-12-24.md#file-level-result-and-conflicting-observations) fail despite positive Edit flags ([archive check](benchmarks/microsoft-replacement-history-2026-12-25.md#archive-findings))? |
| Rename or move a file | [Twenty conditional renames](benchmarks/microsoft-rename-bits-2026-12-24.md#conditional-request-results), [cross-folder moves](benchmarks/microsoft-folder-relocation-2026-12-24.md#mounted-cross-parent-result) and [nameless `PATCH` + read-only-parent isolation](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation) matched file `Edit + Delete` plus destination `Add` (`Delete` without `Edit` returned `403` even omitting `"name"`). | Cross-tenant replication beyond the isolated M365 test tenant. |
| Rename or move a folder | [Experimental folder rename/move](benchmarks/microsoft-folder-relocation-2026-12-24.md#separate-grants-result) matched source `Edit + Delete` plus destination `Add`. | Disabled in regular builds until folder-level recovery and tenant coverage are settled. |
| Recycle | [Verified across direct, group and link grants](benchmarks/microsoft-move-rights-2026-12-24.md#independent-repeat-result); missing `Delete` blocked files and empty folders locally ([recycle check](benchmarks/microsoft-recycle-rights-2026-12-24.md#mounted-result)). | Live restrictive retention label behaviour when `Delete` is still reported (Business Basic lacked label creation). |
| Permanently delete | [Checkout](benchmarks/microsoft-checkout-2026-12-24.md#mounted-result), duplicate alias paths and missing masks withheld confirmation; [group selection substitutions](benchmarks/microsoft-group-selection-2026-12-25.md#results) were all refused. | Live restrictive retention label withholding deletion confirmation for an owner. |

### Mounted behavior

- [x] Remote creates, edits, moves and deletions update mounted views correctly.
- [x] Defined filename, package/notebook and unsupported-operation behavior.
- [x] Deletion defined end to end: the provider's recycle bin as the default for
  every file manager without an extension, no local wastebasket created inside
  the user's drive, permanent deletion reachable only as an explicit second
  gesture that the window offers too, and both gated on a per-provider capability
  so a provider without a recycle bin is never presented as recoverable.
  See [ADR 0008](adr/0008-deletion-and-the-recycle-bin.md).

Unsupported Microsoft features (such as OneNote package writeback) are
documented in [compatibility.md](compatibility.md) rather than silently emulated.

## 5. Polished desktop experience

- [x] GTK4/libadwaita setup and settings without a terminal in ordinary flows.
- [x] Account picker, mount controls, reconnect, connection removal and cleanup.
- [x] Tray status and actions using the daemon as the source of truth.
- [x] Nautilus badges, pin/unpin actions and consistent status refresh.
- [x] Actionable errors, progress, cancellation and conflict resolution.
- [x] Provide keyboard focus, accessible control labels and English/German desktop localization.
- [x] Exercise keyboard navigation with Orca and document the results.
- [x] Review high contrast and large text and obtain an independent visual check.
- [x] Verify a declared session matrix covering native Wayland and X11, and GNOME
      and KDE Plasma: windows, dialogs, system dark-style preference and
      portal-backed folder opening, including cancellation and missing-portal
      behavior. Record the actual backend and supported session combinations;
      Xwayland is not native Wayland coverage. Current CI uses Xvfb (X11) only
      and does not exercise a complete GNOME or Plasma session.
- [x] One application identity across the desktop entry, installed application
      icon, AppStream metainfo, desktop application's D-Bus name and Wayland
      `app_id`. Verify launcher/window association, including X11, on every
      declared shell; naming consistency alone is not a runtime check.
- [x] Ship scalable and symbolic Cirrove icons in standard theme locations.
- [x] Verify presentation in the dock, launcher and software centre, including symbolic recoloring.
- [x] Redraw the mark itself, on three counts the old one failed. **Size:**
      the cloud occupied 50% of its canvas by 39%, centred 11px below the
      canvas centre, so every launcher and panel scaled mostly empty space.
      Done: the mark fills 93% of its box, the application icon is a tile that
      fills the canvas, and `scripts/test-icon-geometry.py` holds every icon to
      82% of each dimension, centred within a tenth.
      **Monochrome:** done -- the tray icons are white with a dark rim, which
      reads on a dark panel and survives a light one without asking the host to
      recolor anything (a symbolic icon would, and Quickshell does not). **The cloud
      itself:** it is the most used shape in the category and says nothing
      about what this program does differently. The mark should be its own,
      and should carry the idea that the whole drive is visible while almost
      none of it is on the computer.
- [x] Publish StatusNotifierItem over D-Bus, document GNOME requirements and report a missing tray host.
- [x] Verify every account action is available from the window without a tray host.
- [x] Query changes after the baseline and local save states separately from file opens. Show them in the window and a short tray menu.
- [x] Show an activity count in the tooltip without exposing filenames.
- [x] Allow users to disable activity listings in both the window and tray.
- [x] Publish a supported file-manager list beyond the initial Nautilus target,
      with an explicit Dolphin decision and a shared daemon status contract
      behind each integration. Unsupported managers must still access mounted
      files; badge/control availability must be explained. The original
      no-plugin decision was revisited on 2026-09-20: Dolphin now has KF6 badge
      and context-menu plugins over the same daemon contract
      ([ADR 0010](adr/0010-file-managers-and-dolphin.md)). The supported list,
      access guarantee and remaining column/properties difference are in
      [Desktop](desktop.md) and the [user guide](user-guide.md).
- [x] Preserve actionable, sanitized error causes in the window. Unreadable or
      invalid settings, an unreachable service and an incompatible service remain
      distinguishable, with recovery actions and diagnostic detail appropriate
      to the failure. Never expose credentials or raw provider responses.

**Accepted evidence (20/20).** The window exposes every account, mount,
pinning, permanent-deletion and active/offline local-recovery control without
requiring a tray host or file-manager plugin ([desktop.md](desktop.md),
[Orca and icon checks](desktop.md#keyboard-and-icon-checks)). GNOME Files
(`packaging/nautilus/cirrove.py`) and KDE Dolphin (`packaging/dolphin/`) share
the daemon's JSON status contract while all POSIX file managers read mounted
files directly. A seven-round
[cross-provider visual, high-contrast, large-text and keyboard review](desktop-visual-review-2026-12-22.md#cross-provider-independent-visual-and-keyboard-review-25-december-2026)
(`Claude Opus 5.6`, 1,913 isolated Wayland/Sway runs across 96 DPI, 150% CSS +
HighContrast and 144 DPI + HighContrast in English and German) resolved twenty
focus, wrapping, hyphenation, German localization and toast-accessibility
findings before closing Milestone 5. Post-1.0 browser and sharing actions are
tracked in the [desktop roadmap](roadmap.md#5--desktop-experience-and-distribution).

## 6. Installable OneDrive 1.0

- [x] Native Arch/AUR, Debian/Ubuntu `.deb` and Fedora `.rpm` packages from the same
      release, with the clean-system checks in [Distribution](distribution.md).
- [x] Offer newer regular packages and verify downloads before installation.
- [ ] Provide a signed APT update channel.
- [ ] Provide a Fedora COPR update channel.
- [x] Measure binary reproducibility from the published source and locked inputs.
- [x] Fresh installation through sign-in and reboot verified outside development.
      Validate this on each declared distribution family, including Fedora with
      SELinux enabled; an Ubuntu CI build is not an installation check.
- [x] Upgrade/migration rollback protects settings, credentials and pending work.
- [x] Clean uninstall and explicit retention/removal choices for local data.
      Measured on a machine with a live account and 2.6 GB of state
      ([the record](benchmarks/clean-uninstall.json)): nothing packaged
      survives, the person's data and their keyring grant are left alone, and
      the mount unmounts cleanly when the session ends. The choice is now the
      program's rather than the documentation's -- `cirrove local-data` reports
      what is kept and `--discard-removed` reclaims what an earlier removal set
      aside, which nothing had ever listed again.
- [x] Redact account identifiers and credentials from diagnostic bundles.
- [x] Independently review the user guide, support policy and diagnostic instructions.
- [x] Run dependency and licence checks in CI and track open release decisions.
- [x] Complete an independent security review.
- [x] Record extended testing beyond the current suites and registered trials.
- [x] Validate the desktop entry, installed icons and AppStream metainfo in CI,
      then compare their identity with the running window and application bus
      name in the supported desktop sessions. Current desktop-file validation
      alone does not satisfy this gate.
- [x] Build and install the daemon and CLI without GTK4/libadwaita present, with
      separate desktop packaging. The root's default members now exclude the
      desktop; explicit `--workspace` builds and full contributor checks still
      include it. A package installation on a clean headless host remains required;
      headless buildability does not imply unattended browser/keyring setup.
- [x] Tagged release and verified installation from the published artifacts.

**Accepted evidence (14/16) and deferred channels.** Native packages for Arch,
Ubuntu 24.04 and Fedora pass clean-VM installation, sign-in, SELinux Enforcing,
reboot, upgrade with queued writes and clean-uninstall trials
([distribution.md](distribution.md), [upgrade record](benchmarks/upgrade-and-rollback.json),
[clean uninstall](benchmarks/clean-uninstall.json),
[locked rebuild comparison](benchmarks/release-binary-rebuild-2026-12-22.json),
[48-transition tray session](benchmarks/tray-session-2026-12-22.json)).

Both independent Milestone 6 reviews closed on 25 December 2026:
- The four-round [independent user guide, support policy and diagnostics review](guide-review-2026-12-22.md#cross-provider-independent-review-and-isolated-walkthrough-25-december-2026)
  verified command and flag behavior across packaged `0.5.0-1`, `v0.4.0`/`v0.5.0`
  sources and `0.5.1`, hardened `forget` unsent-work counting (`28/28` cases)
  and verified offline recovery before removal (`11/11` exports).
- The three-round [independent security review](security-review-2026-12-25.md)
  audited all eleven workspace crates, packaging and extensions and verified
  fixes for set-aside disposal containment (`48/48` `bwrap` scenarios), private
  `0600` SQLite files with preserved POSIX `fcntl` locks, expanded diagnostic
  token redaction and `cirrove-allocator` `unsafe_code` disclosure.

The two remaining boxes (managed signed APT and Fedora COPR repositories) have
[local preparation evidence](distribution.md#local-apt-channel-test) and
[offline Fedora SRPM inventories](distribution.md#offline-fedora-source-rpm),
and remain explicitly outside the initial release scope.

## Platform integration constraints

These architectural constraints shape Milestones 5 and 6 for Cirrove's host
service and native package delivery model:

- **Host mount namespace:** Bubblewrap and Flatpak create separate mount
  namespaces; a FUSE filesystem mounted inside an application sandbox does not
  export a general host mount ([Bubblewrap](https://github.com/containers/bubblewrap#usage),
  [Documents and FUSE](https://flatpak.github.io/xdg-desktop-portal/docs/documents-and-fuse.html)).
  Cirrove therefore runs `cirroved` as a host user service.
- **`NO_NEW_PRIVS` and FUSE abort:** Sandboxes that set `NO_NEW_PRIVS` prevent
  setuid `fusermount3` privilege elevation, and clean shutdown with open handles
  requires access to `/sys/fs/fuse/connections/.../abort`
  ([kernel `no_new_privs`](https://docs.kernel.org/userspace-api/no_new_privs.html),
  [Flatpak permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html)).
- **Optional UI surfaces and toolkit floor:** `cirroved`, Secret Service keyring
  access and host file-manager plugins live in native packages (`cirrove`,
  `cirrove-desktop`, `cirrove-dolphin`), with `Cargo.toml` excluding GTK crates
  from headless default builds. GTK4 targets a 4.14 / libadwaita 1.5 minimum,
  the tray uses D-Bus `StatusNotifierItem`, and typed, sanitized error models
  ([model.rs](../crates/cirrove-desktop/src/model.rs),
  [local-recovery-export.md](local-recovery-export.md)) keep every control
  usable from the window and CLI when no tray or file-manager plugin is active.
- **Canonical roadmap:** [docs/roadmap.md](roadmap.md) tracks cross-provider
  engineering stages alongside this milestone checklist.

## Provider extensibility throughout

Account lifecycle, FUSE projection, block cache, edit journal and desktop
status are provider-neutral; provider specifics stay inside each adapter.
Completion of OneDrive 1.0 does not claim general production readiness for
additional providers:

- **Google Drive ([google-drive.md](google-drive.md)):** Validates shared
  metadata, cache, journal and writable My Drive / selected Shared Drive
  boundaries (using `headRevisionId` content lineage and pre-generated item
  IDs) plus bounded on-demand read-only exports (`.docx`, `.xlsx`, `.pptx`,
  `.odt`, `.ods`, `.odp`, `.pdf`, including 22–38 MB large-Sheet streaming).
  Restricted roles, sustained sessions, native Google Docs/Sheets writeback and
  public OAuth verification ([google-release-gate.json](google-release-gate.json))
  remain open.
- **Dropbox ([dropbox.md](dropbox.md)) and Nextcloud ([nextcloud.md](nextcloud.md)):**
  Bounded Personal home and Nextcloud 34.0.7 read/write/conflict/restart trials
  and fixture-tested read-only Dropbox mounted shares are recorded; broader
  server/Business matrices and app review remain open on the [roadmap](roadmap.md#6--additional-providers).
- **iCloud Drive ([icloud-write-integration.md](icloud-write-integration.md)):**
  Tracked under its own experimental release scope in Milestone 7 below.

<!-- acceptance-release-scope: full-icloud -->
## 7. Full iCloud release acceptance

The [final acceptance record](benchmarks/icloud-full-integration-acceptance-2026-10-10.json)
closes all six criteria below under the separate `full-icloud` ledger scope.
iCloud support uses an undocumented native transport and remains experimental
(connections default to read-only, writes require explicit opt-in, and
installed deployment changes stay on HOLD).

- [x] Finish corrected public Pages import through CLI and desktop UI, verified completion and publication on the original public mount, independent semantic readback and Apple Pages open of the exact new owned document.
- [x] Implement and validate existing native-document editing/replacement and recoverable removal, with exact old/new identity and revision binding, preserved original bytes, conflict refusal, durable restart and uncertain-outcome recovery without mutation replay.
- [x] Complete owned Pages, Numbers and Keynote application acceptance across actual Data and Package representations, ordinary local saves and atomic replacement, reopen/remount and supported export fidelity; document unsupported format limits explicitly.
- [x] Validate installed iCloud read-only connection, explicit write opt-in, same-account reauthentication and downgrade with retained sealed/dirty-byte recovery, preserving existing accounts and rejecting unsupported permanent deletion.
- [x] Preserve the working Strata integration during iCloud deployment: paths-cached capability, conditional direct/inherited pin menus, branded kept/fetching badges and stable event refresh, with installed provider artifacts and default file-manager settings unchanged.
- [x] Close remaining iCloud reliability boundaries with registered evidence for in-flight replacement/namespace uncertainty, retained failed fixtures, expired sessions and slow links, bounded storage/staging and recovery; define tested size/format limits and safe abandoned-staging handling.

### Summary of accepted iCloud evidence and experimental boundaries

| Criterion | Authoritative acceptance artifacts | Verified scope and remaining experimental limits |
| --- | --- | --- |
| 1. Public Pages import | [Desktop378](benchmarks/icloud-pages-live-desktop-import-owned-focus-2026-10-06.json), [CLIab963](benchmarks/icloud-pages-fresh-cli-import-2026-10-06.json) | Public CLI and desktop import, warm-mount publication, independent semantic readback and Apple Pages open of the new document |
| 2. Native replacement and Trash | [Numbers](benchmarks/icloud-native-final-remount-before-apple-corrected-2026-10-06.json), [Keynote](benchmarks/icloud-keynote-genuine-replacement-2026-10-07-3d901c2b.json), [Pages](benchmarks/icloud-pages-direct-flat-replacement-2026-10-07-ab8555d8.json), [native Trash](benchmarks/icloud-native-trash-fresh-receipt-loss-2026-10-06.json), [selection refusal](benchmarks/icloud-native-replacement-mismatched-selection-fresh-2026-10-06.json), [competing-name conflict](benchmarks/icloud-native-pre-trash-recovery-name-occupant-fresh-2026-10-07.json) | Exact old-in-Trash / new-current V2 verification and process-loss recovery without mutation replay ([workflow contract](native-document-replacement.md)) |
| 3. Owned iWork application workflows | [12-arm Data/Package acceptance](benchmarks/icloud-iwork-application-acceptance-2026-10-08.json) | Ordinary and atomic archive-copy workflows, read-only remounts, Apple reopen/reload and DOCX/PPTX/XLSX exports (Linux editors remain import-only; export copies do not write back to native iWork sources) |
| 4. Installed lifecycle and recovery | [Installed lifecycle record](benchmarks/icloud-installed-lifecycle-acceptance-2026-10-09.json) | Attested package upgrade, same-account read-only downgrade, active 44/52-byte recovery, cold-cache readback and unsupported permanent-delete refusal |
| 5. Strata file-manager preservation | [7dc061c Strata trial](benchmarks/icloud-installed-bundled-2026-10-09-432da505-cb17-4658-8982-15a75dc67588.json) | Direct/inherited Keep/Stop menus, Fetching/kept badges, generation refresh and byte-identical 8 MiB FUSE vs Web readback |
| 6. Reliability, staging and session boundaries | [Joined acceptance record](benchmarks/icloud-full-integration-acceptance-2026-10-10.json), [ENOSPC export](benchmarks/icloud-full-device-export-2026-10-01.md) | Competing import conflict, retained-B recovery export, scoped session rejection/reauth and bounded staging. Natural Apple TTL expiry, arbitrary document fidelity, global quota and automatic remote stage cleanup remain unproved |
