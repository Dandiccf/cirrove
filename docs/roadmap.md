# Roadmap

## Product status in the development tree

The [product checklist](product-milestones.md) and [acceptance ledger](acceptance-ledger.json)
track two release scopes. Run `python3 scripts/acceptance-ledger.py --blockers`
for the decisions and reasons. The engineering stages below group work differently.

The [acceptance breakdown](product-milestones.md#reading-progress-on-27-december-2026)
separates the current release checklist from the work needed for all 83
criteria. It also tracks locally verified progress on pending trials.

The [external requirements](product-milestones.md#external-requirements-checked-on-27-december-2026)
identify the remaining trial evidence and publication decisions.
Historical validation grants share the active business drive.

[Two Microsoft test users](validation.md#microsoft-test-account-readiness-24-december-2026)
ran concurrently on separate read-only OneDrive mounts. The [live file comparison](benchmarks/microsoft-account-isolation-2026-12-22.md#live-file-comparison-24-december-2026)
passed with each account pinned in turn, including offline restarts.
A separate [Microsoft Personal trial](benchmarks/microsoft-personal-live-2026-12-26.md) passed
on 26 December in one disposable folder.

Counts describe individual checks. A fixture verifies the stated code path.
See the [compatibility matrix](compatibility.md) for real-account evidence and
the [OneDrive live trial plan](onedrive-live-validation.md) for missing evidence. The split of combined
criteria changes the denominator, so these counts do not measure feature completeness.

| Product milestone | Accepted | Evidence and remaining work |
| --- | ---: | --- |
| M1 Read-only foundation | 9/9 | [24-hour run](benchmarks/sustained-operation.json), outages and recovery. [Cached navigation](benchmarks/namespace-navigation-retest-2026-12-22.json) exceeded 500 ms once in the capacity suite. Three isolated repeats and a subsequent full check passed. |
| M2 Safe changes | 9/9 | Observed-empty folder removal, [one power cut](benchmarks/journal-under-power-cut.json). Concurrent folder additions and torn writes remain limitations. |
| M3 Offline availability | 5/5 | Recorded pin, restart and storage scenarios. [Pin limits](architecture.md#offline-pin-downloads) account for stream staging and one ordinary block in local tests. |
| [M4 Microsoft accounts](product-milestones.md#microsoft-accounts) | 4/4 | Business live. [File manager status](validation.md#account-isolation-for-file-manager-status-22-december-2026) checks the selected mount in fixtures. [Recovery selection](validation.md#onedrive-recovery-selection-22-december-2026) covers stale desktop actions and denied or moved linked files locally. [Personal recovery](validation.md#onedrive-personal-lost-commit-response-22-december-2026) covers a lost response and same-size conflict after reopening a synthetic journal. Two engines with matching IDs and versions kept distinct roles, bytes and pins in [offline restart tests](validation.md#onedrive-account-isolation-across-offline-restarts-22-december-2026). [Adapter sharing](validation.md#onedrive-dispatch-and-shared-retry-intervals-22-december-2026) tested within each connection across writer reopens. [Offline menu tests](validation.md#offline-menus-and-account-changes-22-december-2026) cover stale and ambiguous mounts. New [desktop pins](validation.md#selected-mount-for-offline-files-22-december-2026) carry the selected account and mount. [Two live Business mounts](validation.md#microsoft-test-account-readiness-24-december-2026) passed concurrent empty listings. Both live file arms passed. A bounded [live Personal trial](benchmarks/microsoft-personal-live-2026-12-26.md#measured-results-26-december-2026) passed sign-in, mounted reads, an offline pin, an offline save with export, a same-size conflict, the uploaded recovery copy and a daemon restart. |
| [M4 Drive selection and SharePoint](product-milestones.md#drive-selection-and-sharepoint) | 3/3 | The development window and CLI accept a library drive ID. Fixtures cover the form, direct lookup, paged selection, choosing between identically named libraries and checking the saved root on reauthentication. [Direct team library mounting](benchmarks/microsoft-drive-selection-2026-12-22.md#observations-from-the-direct-mount) passed with a collaborator update, a separate primary control and fresh Graph downloads. [Non-default CLI selection](benchmarks/microsoft-drive-selection-2026-12-22.md#site-assisted-list-trial-24-december-2026) passed with two identically named entries and reauthentication. |
| [M4 Shortcuts and shared folders](product-milestones.md#shortcuts-and-shared-folders) | 4/5 | One linked library live. [Two synthetic shortcuts](validation.md#onedrive-shortcut-target-changes-22-december-2026) follow a moved folder and stop after target deletion while a pending edit stays on its original drive. Fixtures cover duplicate links, duplicate deletion targets, removal and relinking, a changed shortcut before deletion, late status reports, ancestor cycles, direct shortcut chains and folder-only reads through restart. [Live folder reads and offline pin](benchmarks/microsoft-folder-only-2026-12-24.md) passed with filtered root access. [Live moves and removals](benchmarks/microsoft-shortcuts-2026-12-24.md#source-and-recipient-results) covered both links and targets, including feed retirement. [Four queued edits](benchmarks/microsoft-shortcuts-2026-12-24.md#pending-edit-results) produced three verified uploads and one recoverable conflict. [Two real paths to one file](benchmarks/microsoft-shortcuts-2026-12-24.md#overlapping-share-result) were rejected together before deletion confirmation. [Two direct aliases and a cycle](benchmarks/microsoft-shortcuts-2026-12-24.md#direct-duplicate-result) passed across restart. A [private SharePoint site](benchmarks/microsoft-folder-only-2026-12-24.md#private-library-result) also returned filtered root access. With [SharePoint lockdown active and root inheritance broken](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance), sharing one nested folder turned `HTTP 403` roots into empty `HTTP 200` ones. A live denied root alongside a readable share remains open. |
| [M4 Item permissions](product-milestones.md#item-permissions) | 2/3 | [Local checks](#onedrive-permission-evidence) cover replacement, recycling and recovery. The [live sibling comparison](benchmarks/microsoft-folder-only-2026-12-24.md#sibling-result) passed. [Pending edit withdrawal](benchmarks/microsoft-item-revocation-2026-12-24.md#pending-edit-result) passed. [Local refusals](benchmarks/microsoft-move-rights-2026-12-24.md#existing-item-results) and [nine acknowledged operations](benchmarks/microsoft-move-rights-2026-12-24.md#independent-repeat-result) passed. Three earlier replacements failed despite positive flags. [Nameless moves](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation) still needed Edit with Delete, and files left a read-only parent when the destination allowed Add. [Library roots](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-3-results--sharepoint-library-root-add-preflight-signals) expose no rights mask to a Graph token. Predicting every restricted operation remains open. |
| [M4 Mounted behavior](product-milestones.md#mounted-behavior) | 3/3 | Remote changes, naming and packages, deletion within the [documented limits](compatibility.md) |
| M5 Desktop | 20/20 | [Long recovery filenames](desktop-visual-review-2026-12-22.md#recovery-versions-with-long-filenames) checked at 150% text in English and [German](desktop-visual-review-2026-12-22.md#german-recovery-picker). [Orca and icons checked](desktop.md#keyboard-and-icon-checks). [Large text and high contrast](benchmarks/desktop-linked-warning-2026-12-22.json) checked on the account warning. [Narrow retest](benchmarks/desktop-narrow-warning-2026-12-22.json) shows both warnings at 640 pixels. GTK focus traversal revealed all five activity rows. All 14 English demo labels fit in both narrow runs. [Simulated Tab and Shift+Tab](benchmarks/desktop-activity-keys-2026-12-22.json) traversed the activity list in both directions. [Account keyboard tests](benchmarks/desktop-account-keys-2026-12-22.json) reached three actions and closed the row. [Long drive IDs](desktop-visual-review-2026-12-22.md#drive-selection-with-long-ids) remained distinguishable in both modes. Simulated Tab and Return selected the second library in both. [Independent visual and keyboard review](desktop-visual-review-2026-12-22.md#cross-provider-independent-visual-and-keyboard-review-25-december-2026) passed after seven re-check rounds plus follow-up `N15`/`N16` verification. |
| M6 Installation | 16/16 | [Release instructions](guide-review-2026-12-22.md#release-instructions-follow-up) distinguish manual and daily updates. [Diagnostic instructions](user-guide.md#diagnostics) checked with a synthetic journal. A [status fixture](validation.md#integrated-development-check-and-diagnostic-follow-up-22-december-2026) verified masking of pin paths and job names. Local checks cover [APT snapshot and signer transitions, expiry and candidate selection](distribution.md#local-apt-channel-test) and [Fedora source packaging](distribution.md#offline-fedora-source-rpm) with [454 bundled sources and 361 external build inputs](distribution.md#reviewing-bundled-rpm-sources). [Live signed Ubuntu 24.04 APT and offline Fedora COPR channels](benchmarks/apt-and-copr-live-channels-2026-12-27.md) passed clean-VM AppArmor/SELinux-Enforcing install, reboot, offline pending-edit upgrade, rollback and uninstall checks on 27 December 2026. [Independent guide, support policy and diagnostics review](guide-review-2026-12-22.md#cross-provider-independent-review-and-isolated-walkthrough-25-december-2026) passed across packaged 0.5.0-1 and development 0.5.1 builds. [Independent security review](security-review-2026-12-25.md) passed across all five required areas after four re-check rounds. [Reporting instructions](../SECURITY.md) match the support and diagnostic guidance. |
| M7 iCloud (separate scope) | 6/6 | [Bounded acceptance](benchmarks/icloud-full-integration-acceptance-2026-10-10.json) with experimental support |

Of 83 criteria, 81 are accepted. The ledger lists no open release blocker for
OneDrive 1.0 or for the bounded iCloud scope. All three independent reviews
closed on 25 December 2026:
[visual and keyboard accessibility](desktop-visual-review-2026-12-22.md#cross-provider-independent-visual-and-keyboard-review-25-december-2026),
[user guide, support policy and diagnostics](guide-review-2026-12-22.md#cross-provider-independent-review-and-isolated-walkthrough-25-december-2026),
and [security](security-review-2026-12-25.md).

Two criteria remain open and neither blocks OneDrive 1.0:

- Two [live M4 observations](onedrive-live-validation.md#required-observations):
  a folder-only share whose drive root is refused, and effective permissions
  before every restricted operation. Both sit outside the agreed 1.0 account
  and permission matrix. Passing both would bring the count to 83.

The ledger groups open requirements by release separately from historical
notes. The [compatibility matrix](compatibility.md) records provider boundaries,
[distribution](distribution.md) tracks published packages and
[validation](validation.md) records individual trials.

[Isolated write validation](validation.md#isolated-write-validation-account-selection-22-december-2026)
requires a disabled test connection. Local checks cover account selection
and competing changes. The mounted [Personal trial](benchmarks/microsoft-personal-live-2026-12-26.md)
used its own isolated profile and passed.

### What 1.0 covers

OneDrive 1.0 is the scope of milestones 1–6. No open blocker means its agreed
checklist is met. It does not mean that a 1.0 build has been released, or that
every tenant, policy or long session has been tried. The other four built-in
providers ship in the same packages. Their trials and the external plugin
platform are outside the OneDrive count.

| Provider | Standing for 1.0 | Next evidence needed |
| --- | --- | --- |
| OneDrive | In scope, zero open blockers. Business has the broadest live use. Personal has one bounded trial. | The two M4 observations above, plus longer Personal use |
| Google Drive | Preview outside the 1.0 count, under its own [release gate](google-release-gate.json) with four blocking items | Public restricted-scope OAuth decision, restricted roles, longer sessions |
| Dropbox | Outside the 1.0 count. Home drive checked live. Mounted shares have fixture coverage only. | Real mounted shares, Business namespaces, production app review |
| Nextcloud | Outside the 1.0 count. One server version checked live. | More server versions and account policies |
| iCloud Drive | Experimental, separate 6/6 bounded scope on an undocumented transport | Natural session expiry, broader document fidelity |
| External plugins | S3 and v1 shipped in 0.9.0. GTK4 setup and WebDAV shipped in 0.9.2, outside the 1.0 count. | Endpoint-specific trials and distribution sandbox checks |

The [provider comparison](compatibility.md#provider-maturity-at-a-glance) lists
what is implemented, what only fixtures cover and what is refused.

### OneDrive permission evidence

The CLI reports [permission page counts](validation.md#onedrive-permission-page-counts-22-december-2026)
for completed inquiries. These observations come from local tests. The [live matrix](onedrive-live-validation.md#effective-permissions) is only partly covered.

The [Business comparison](benchmarks/microsoft-conditional-content-2026-12-24.md#mounted-rights-result)
matched the caller's edit rights to eight earlier replacement outcomes.
The CLI and Files now distinguish reported rights from direct roles.
A missing delete right blocks permanent deletion even after confirmation.
The provider can still refuse an operation when the right is present.

On 26 December, [ten synthetic files](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation)
in one Business tenant isolated the rights a move needs. Leaving the name out of
the request did not help a file with Delete but no Edit (`HTTP 403` twice).
Files with direct Write left a folder that only allowed reading once the
destination allowed Add. Renaming such a file in place failed because that
folder lacked Add. At [document library roots](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-3-results--sharepoint-library-root-add-preflight-signals),
Graph omitted the list item in all four user and library views, and SharePoint
REST answered the Graph token with `HTTP 401`. Cirrove therefore reports the
right to create there as unknown. Reading it would need a separate SharePoint
consent, which Cirrove does not request.

#### Retention and write checks

[Rename and move checks](validation.md#onedrive-rename-and-move-policy-22-december-2026)
cover metadata restrictions on files and folders, with a synthetic
linked-drive rename after restart. The live [rename](benchmarks/microsoft-rename-bits-2026-12-24.md#mounted-result)
and [move](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation) trials
cover item rights in one tenant. A live metadata restriction remains unverified.

[Recycle bin checks](validation.md#onedrive-recycle-bin-policy-22-december-2026)
cover file and folder removal and retry after restart. [Replacement policy
checks](validation.md#onedrive-retention-before-replacement-22-december-2026) cover
resumed bytes and commit. Live label access remains unverified. [Write
checks](validation.md#onedrive-tenant-checks-before-writes-22-december-2026) reject
contradictory tenant IDs in synthetic trials. [Folder
creation](validation.md#onedrive-folder-creation-inquiry-22-december-2026) stays
unverified even for direct owners. [Refused conflict
copies](validation.md#onedrive-refused-copy-export-22-december-2026) remain
exportable after a simulated folder write refusal.

#### Selection and confirmation

[Pending online content updates](validation.md#onedrive-pending-content-updates-22-december-2026)
block permanent deletion at inquiry and dispatch in local fixtures.
Whether the tenant reports this state remains unverified.

[Local rename fixtures](validation.md#onedrive-local-renames-during-access-checks-22-december-2026)
cover a missing path and a replacement with an identical version during
the final OneDrive metadata check. The old selection yielded neither a
role nor a simulated permanent deletion.

Direct roles (including [grants without
expiry](compatibility.md#interpreting-onedrive-permissions)) and fresh versions
checked before confirmation and dispatch. [Local CLI, Files and GTK
tests](validation.md#onedrive-selection-across-confirmation-22-december-2026) reject
a changed mount during deletion. Files also rejects newly overlaid paths and checks
the [mount and
path](validation.md#onedrive-selection-before-inquiry-22-december-2026) on read-only
inquiries. CLI deletion checks include the user and tenant. [Deletion
inquiries](validation.md#onedrive-selection-before-permanent-deletion-22-december-2026)
carry the selected mount in all three clients. Files checks remaining locations
before dispatch. The [dispatch
deadline](validation.md#onedrive-dispatch-and-shared-retry-intervals-22-december-2026)
also covers token refresh. A restarted connection invalidates earlier confirmations.

#### Source and destination

The [destination
check](validation.md#onedrive-destination-inquiry-on-the-source-connection-22-december-2026)
rejects a changed connection before lookup. The CLI verifies both returned paths,
compares roles and shortcut paths, checks source and destination locations including
[paired ancestor checks](compatibility.md#interpreting-onedrive-permissions) and the
mount root and compares inheritance references by drive and item. Unknown tenant
identity stops the retention check and permanent deletion in local tests. File
shortcuts, [malformed file
metadata](validation.md#onedrive-item-type-checks-22-december-2026), incomplete
identities and ambiguous versions cannot reach deletion confirmation.

#### Group membership and expiry

Optional `--groups` checks [up to 100 eligible
groups](validation.md#onedrive-group-batches-22-december-2026) for same-tenant Entra
grants within the direct grant expiry window before the final location check.
Fixtures cover mixed principals and conflicting user and group tenants. [Link
recipient lists](validation.md#onedrive-link-recipient-lists-22-december-2026)
exclude ambiguous grants from both roles. [Expiry across
inquiries](validation.md#onedrive-expiry-across-inquiries-22-december-2026) stops
stale comparisons and deletion prompts in local tests. [Client
tests](validation.md#onedrive-expiry-after-confirmation-22-december-2026) also stop
expired confirmations before each request. [Repeated permission
IDs](validation.md#onedrive-permission-changes-between-pages-22-december-2026)
invalidate the listing even if a later page downgrades Write to Read. Both roles
use the [same evidence](validation.md#onedrive-combined-role-inquiry-22-december-2026).
A [second traversal](validation.md#onedrive-paged-role-recheck-22-december-2026)
catches a removed grant without a duplicate ID in paged fixtures.
The [inheritance source check](validation.md#onedrive-inheritance-source-recheck-24-december-2026)
also catches a change of ancestor drive or item for the same grant.

#### Checkout and replacement

Checkout, retention prohibitions and failed policy checks suppress deletion targets
while preserving role comparisons. The CLI separates record lock, metadata and
content restrictions and eligibility for the deletion prompt. [Conflicting checkout
fields](validation.md#onedrive-inconsistent-checkout-metadata-22-december-2026) stop
the inquiry and deletion. [Replacement
fixtures](validation.md#onedrive-replacement-during-checkout-22-december-2026) hold
uploads during another user's checkout and preserve local edits for retry. [Files
and terminal
checks](validation.md#onedrive-access-in-files-and-the-terminal-22-december-2026)
show checkout holds on demand without opening a deletion prompt. [Replacement
summaries](validation.md#onedrive-replacement-and-deletion-summaries-22-december-2026)
distinguish a missing direct grant from a read-only mount and separate content
restrictions from deletion checks. A [live checkout](benchmarks/microsoft-checkout-2026-12-24.md#mounted-result)
held writable opens and withheld deletion confirmation. A live restrictive retention label remains open.

#### Recovery and offline reads

[Pending save tests](validation.md#onedrive-pending-saves-and-permanent-deletion-22-december-2026)
cover local edits during a role inquiry, during deletion checks and
after a failed replacement on a linked drive. The live trial remains open.

Failed-save recovery and offline pin release keep identical IDs on separate drives
distinct in fixtures. Synthetic 403 and 404 retries preserve local edits, including
[resumed
replacements](validation.md#onedrive-replacement-session-access-22-december-2026).
[Session write
refusals](validation.md#onedrive-refused-session-writes-22-december-2026) wait for
explicit retry in local tests. [Recovery
tests](validation.md#onedrive-replacement-recovery-and-group-membership-22-december-2026)
cover target changes after session loss and group lookup after a 401. Offline checks
distinguish cached and unopened files from an unaffected control and exclude
wrong-length blocks. A failed pin keeps completed ranges in [local
tests](compatibility.md#onedrive-selection-and-identity-checks). Empty replacements
check the target and recovery requires explicit file size.

#### Creation, moves and linked items

[Location
checks](validation.md#onedrive-roles-without-a-usable-file-version-22-december-2026)
include packages, [linked package
ancestors](validation.md#onedrive-linked-packages-22-december-2026) and files
without usable versions. [New files and
folders](validation.md#onedrive-creation-under-a-restricted-parent-22-december-2026)
require readable destination metadata. [File creation
retries](validation.md#onedrive-unsent-file-creation-22-december-2026) preserve
conflicts after denied folder checks. [Cancellation
tests](validation.md#onedrive-interrupted-creation-22-december-2026) distinguish a
pending folder read from a dispatched write. The CLI flags [blocked trash
destinations](validation.md#onedrive-trash-destinations-22-december-2026). [Queued
moves](validation.md#onedrive-move-and-recycle-checks-22-december-2026) now check
readable source and destination metadata before dispatch. [Restart
tests](validation.md#onedrive-folder-changes-after-refusal-22-december-2026) reject
a notebook in place of a folder after a refused move or removal. [File tenant and
range tests](validation.md#onedrive-file-tenant-and-checked-reads-22-december-2026)
reject an explicit tenant mismatch and discard a range after a final 403. [Folder
and mount
tests](validation.md#onedrive-folder-tenant-and-mount-changes-22-december-2026)
reject a different destination tenant and stop deletion after a reported unmount.
[Live read-only revocation](benchmarks/microsoft-item-revocation-2026-12-24.md) covered cached and unopened
files after refresh and restart. The [pending edit](benchmarks/microsoft-item-revocation-2026-12-24.md#pending-edit-result) remained exportable after restart. [Mixed-grant moves](benchmarks/microsoft-move-rights-2026-12-24.md) stayed local while the
writable control moved online. A [group recipient](benchmarks/microsoft-move-rights-2026-12-24.md#fresh-group-result)
could update the file via direct PUT. Three Cirrove saves failed.
[Session creation](benchmarks/microsoft-move-rights-2026-12-24.md#protocol-result) returned HTTP 403.
[Small conditional replacements](benchmarks/microsoft-conditional-content-2026-12-24.md) then succeeded
on all three linked files. Both offline conflicts preserved the local
and remote versions. At and just above 320 KiB, direct, group and
named-link edits reached the owner. Two restricted edits remained
exportable after restart. The [group inquiry](benchmarks/microsoft-conditional-content-2026-12-24.md#group-identity-correction)
now recognises the matching SharePoint security claim and legacy
identity on both group files. The [CLI](benchmarks/microsoft-conditional-content-2026-12-24.md#named-edit-link-diagnostic)
reports named edit links separately. The [Files dialog](benchmarks/microsoft-conditional-content-2026-12-24.md#files-access-dialog)
also shows the link and offers an optional group check. Effective write
rights remain open.

## 0 — Foundation

- [x] Independent Apache-2.0 Rust workspace and provider boundaries.
- [x] Graph adapter, atomic staged indexes and resumable checkpoints.
- [x] Private status service, CLI, tests and systemd template.
- [x] Publish the repository and observe successful initial GitHub CI.

## 1 — Accounts and authentication

- [x] Browser OAuth with PKCE, state/nonce and signed OIDC identity validation.
- [x] Serialized token refresh, rotation storage and stale-401 protection.
- [x] Desktop Secret Service credentials and atomic non-secret settings.
- [x] Own app registration, visible account/tenant/drive selection and reauthentication.
- [x] Real Microsoft consent and refresh with an [operator registration](onedrive-setup.md) and a [reauthentication trial](benchmarks/revoked-grant-and-reauthentication.json).

Cirrove bundles its own public Microsoft Entra desktop registration
(`801c6e3b-330d-4798-bf3d-2cd04f7c683e`, verified publisher domain `cirrove.org`,
default authority `common`) for personal OneDrive accounts and
administrator-approved work or school tenants, while retaining optional
`--client-id` and `--tenant` overrides (and build-time
`CIRROVE_MICROSOFT_CLIENT_ID`). Another project's client ID is never
substituted. External workforce tenants that block unapproved third-party apps
or require Microsoft Partner Network (MPN) verified-publisher attestation still
need tenant administrator approval or a tenant-specific app registration.

## 2 — Persistent metadata service

- [x] Per-account worker ownership, per-drive delta cursors and structured status.
- [x] Bounded retry/cooldown, cancellation and persisted last-success state.
- [x] Linked-drive discovery, projected shortcut identities and bounded traversal.
- [x] Cached browsing, foreground cold-directory fetches and kernel invalidation.
- [ ] Verify linked-library deletion, duplicates, cycles and revoked permissions
      across real OneDrive/SharePoint tenants, including folder-only sharing.
      [Duplicate shortcuts and cycles](benchmarks/microsoft-shortcuts-2026-12-24.md#direct-duplicate-result) passed in one tenant.
      [SharePoint lockdown](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance)
      did not produce a denied root beside a readable share. That case remains open.
- [x] [24-hour real-account operation](benchmarks/sustained-operation.json), network loss and restart.
      [Credential expiry](benchmarks/deep-suspend-beyond-token-lifetime.json) was checked separately.

## 3 — Read-only filesystem

- [x] Linux FUSE adapter with stable directory/content-version inodes and independent
      metadata/content capacity, including bounded content-read admission.
- [x] Version-checked ranged reads, request coalescing and bounded disk block cache.
- [x] Checksum verification, eviction and interrupted cache-publication recovery.
- [x] Real local FUSE reads, large offsets, offline restart, read-only enforcement
      and ejection/remount against synthetic data; shared/private mappings and
      isolation of old/new open file revisions.
- [x] Synthetic cold/warm latency and 96-reader thumbnail burst measurements.
- [x] Replace independent per-block Graph validation with shared version-bound
      read sessions and bounded transfer windows. Prove representation identity,
      renewal safety and measured request reduction in the [recorded trials](validation.md).
      See [read-session efficiency](adr/0004-read-session-efficiency.md).
- [ ] Record reproducible cold/warm p50/p95 latency, API requests, peak memory and
      thumbnail-storm behavior. Separate local fixtures from real-provider results.
- [x] Open mounted files in real [desktop applications](compatibility.md#files-and-changes).
- [ ] Validate long-lived open handles on real data.
- [x] Bound namespace residency independently of the content cache: implement
      reference-aware reclamation, paged directory snapshots and targeted
      invalidation; pass the [500k-file / long-session memory gate](adr/0005-namespace-memory.md).

## 4 — Safe writes and offline controls

- [x] Explicit local durability and cloud-acknowledgement states.
- [x] Persistent upload journal, fsync ordering and atomic cache publication.
- [x] Conditional writes, resumable uploads, conflicts and idempotent retries.
- [ ] Verify rename, deletion and content replacement with restricted permissions and revoked access. Ordinary saves are covered by M2.
      [File moves and renames](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation)
      matched the reported rights in one tenant. Other grants and tenants remain open.
- [x] Pin/unpin policy, cache reservations and offline availability semantics.
- [x] Fault injection at every journal transition; verify original and edited bytes.
- [x] In 0.9.0, add the GTK4 SharePoint site
      URL row to the discovery already available via `--sharepoint-site`
      in 0.8.0. Add `keep-both --check` for Personal accounts (synthetic).
- [x] In the same release, add mounted OneDrive ordinary-folder rename and
      cross-parent move within a drive.
      [Synthetic kernel tests](../crates/cirrove-service/tests/onedrive_folder_relocation.rs)
      cover restart, conditional conflicts and a lost PATCH response.
- [ ] Check this mounted folder path and GTK4 SharePoint site discovery on
      real accounts, separately from the earlier CLI and file-move trials.

## 5 — Desktop experience and distribution

- [x] Initial GTK4/libadwaita saved-account overview, service status and mount controls.
- [x] Native setup and settings, daemon-backed tray actions and [Nautilus integration](desktop.md).
- [x] Offer all account actions without a tray host. Show a count in the tray
      tooltip and let users hide the activity list in both places.
- [x] Finish the [remaining desktop checks](product-milestones.md#5-polished-desktop-experience)
      with an independent high-contrast and large-text review.
- [x] Complete the [independent user guide, support policy and diagnostics review](guide-review-2026-12-22.md#cross-provider-independent-review-and-isolated-walkthrough-25-december-2026)
      and the [independent security review](security-review-2026-12-25.md).
- [x] Clear connection removal, cache cleanup and recovery guidance.
- [x] Arch, Ubuntu and Fedora packages and the [0.5.0 package updater](distribution.md).
- [x] Measure [locked binary rebuilds](distribution.md#locked-rebuild-comparison) on one host.
- [x] [Signed APT and COPR channels](benchmarks/apt-and-copr-live-channels-2026-12-27.md).

### [Cloud file actions in desktop file managers](https://github.com/Dandiccf/cirrove/milestone/1)

These GitHub issues extend the desktop beyond the historical M5 checklist.

- [x] [#117 Open in browser](https://github.com/Dandiccf/cirrove/issues/117) in
      Folio, GNOME Files, Dolphin and the CLI. Resolve one selection through the
      daemon to account, collection and item ID. Covers OneDrive, Google Drive,
      Dropbox and Nextcloud, including linked collections, moves, encoded names
      and local files awaiting an ID, while preserving permissions.
- [x] [#118 Manage sharing](https://github.com/Dandiccf/cirrove/issues/118) builds
      on #117. Prefer a verified sharing view or open the exact item. Native
      grants need provider capability checks and explicit user confirmation.

## 6 — Additional providers

Checked items passed within the stated scope. Unchecked items are plans or
missing evidence, and nothing here promises them for 1.0.

The following sections include earlier trial results alongside additions in 0.9.0
and 0.9.2. The
[synthetic coverage table](compatibility.md#development-coverage)
identifies which checks use kernel FUSE and which use an adapter or subprocess
alone. They do not change the historical acceptance totals.

<a id="external-provider-plugins-and-s3"></a>

### External provider plugins, S3 and WebDAV

- [x] Define the [v1 protocol and Rust SDK](plugin-authoring.md), publish the
      [coding-agent specification](PLUGIN_AGENT_SPEC.md) in the site source and
      add local verification for the 0.9.0 external provider plugin platform.
- [x] Exercise the out-of-process host with a synthetic SDK provider and
      register the S3 kernel mount suite. Bundle [`ext.cirrove.s3`](../crates/cirrove-s3)
      in the Arch, Ubuntu and Fedora core package recipes.
- [x] Add the [generic RFC 4918 WebDAV plugin](webdav.md)
      (`ext.cirrove.webdav`) to those recipes for 0.9.2. Exercise it with
      loopback HTTPS and Bubblewrap.
- [x] Deliver [GTK4 plugin setup and management](desktop.md#external-provider-plugins)
      in 0.9.2. The window supports installation, collection selection,
      credential rotation and switching between read-only and **Allow changes**
      for supported `fields` plugins. Coverage is synthetic. Verification stays
      on the CLI and plugin `oauth2_pkce` sign-in remains unavailable.
- [ ] Qualify individual WebDAV endpoints for exact ranges, strong ETags,
      failed preconditions and collection changes during folder deletion.
- [ ] Check sandbox availability, trust renewal on upgrade and removal on
      clean installations. Qualify AWS S3, Cloudflare R2, Backblaze B2,
      Hetzner Object Storage and MinIO independently, starting read-only.
      Verify server-enforced conditions before considering write support for
      any endpoint. Mounted relocation needs an identity-change design.

### Dropbox

- [x] [Personal home](dropbox.md) passed bounded live reads, writes, conflict,
      offline restart and notification checks. Folder deletion is refused.
- [x] Add opt-in writes to separately mounted shares (kernel fixtures) and
      confirmed native view-only links with browser fallback when sharing scopes
      are absent (loopback). Both additions shipped in 0.9.0.
- [ ] Validate mounted shares, sharing grants and Business namespaces on real accounts.
- [ ] Complete production review for the Cirrove app.

### Nextcloud

- [x] [Nextcloud 34.0.7](nextcloud.md) passed isolated sign-in, write opt-in
      and downgrade, ordinary saves, offline restart, conflict and trash checks.
- [x] Add the fast root ETag watch and check `<oc:permissions>` before writes in
      received shares and group folders (0.9.0 kernel fixtures). Test the
      `NextcloudProvider::with_index_php_urls` adapter option and allow
      `/index.php/f/<id>` in the client URL allowlist. There is no automatic
      fallback or UI toggle.
- [ ] Exercise change hints, varying permission masks and URL rewrites on
      additional live servers. Keep share deletion and folder moves disabled.

### Google Drive

- [x] [My Drive and a selected Shared Drive](google-drive.md) passed bounded live
      ordinary-file operations, conflicts and restart checks.
- [x] Verify read-only Docs and Sheets exports on selected documents, including
      [individual large formats on demand](product-milestones.md#provider-extensibility-throughout).
- [x] In 0.8.0, project read-only shortcuts and check all child pages before
      conditionally trashing an observed-empty folder.
- [x] In 0.9.0, protect mounted shortcuts against writes,
      export Drawings (`.gdraw`) and resolve the strong ETag after the
      empty-folder scan. Workspace domain sharing targets `allowFileDiscovery: false`.
- [ ] Check these workflows, restricted roles, longer sessions and broader export fidelity.
      Native writeback remains disabled.
- [ ] Complete public OAuth verification and clean-package sign-in.
      The [Google 0.2.0 checklist](google-release-gate.json) records nine closed,
      four blocking and two deferred items for its own scope: `cirrove.org` is
      published and Google Brand Verification is approved, while restricted-scope
      data-access verification (`drive.readonly`, `drive`) was submitted on
      2026-12-29 and awaits Google's review decision. The
      [regular release](changelog.md#020--2026-12-20) alone does not establish
      public onboarding or installation evidence for those exact packages.

### iCloud Drive

- [x] iCloud Drive passed the direct Linux read feasibility check and
      [six bounded criteria](benchmarks/icloud-full-integration-acceptance-2026-10-10.json).
      Native sign-in uses an undocumented transport. New connections default
      to read-only and ordinary writes require explicit opt-in.
- [x] Check 0.9.0 Open in Browser against a synthetic active-item lookup and the
      exact Drive landing page. Item-specific web links remain unsupported.
- [ ] Extend iCloud evidence beyond the recorded session rejection scenarios
      to naturally elapsed sessions and broader document fidelity. See the
      [experimental support limits](../README.md#icloud-integration-progress).
