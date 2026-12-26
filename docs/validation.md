# Validation record

## Malformed SharePoint rights, 25 December 2026

A loopback Graph fixture supplied an array in place of the destination
folder’s `listItem`. Before correction the fixture received a GET followed
by a POST, which it refused. A separate replacement test also failed to
report a protocol error when `fields` was an array.

The provider now rejects malformed containers before using the fallback
for unavailable rights. `malformed_rights_containers_stop_creation_before_dispatch`
checked a list item array, a fields array and a boolean fields value.
Each case returned a protocol error marked as unsent after one metadata
read. `replacement_rechecks_access_before_resumed_bytes_and_final_commit`
checked a fields array before a resumed range and before finalization for
three simulated drive types. Each stopped with a protocol error. Absent
or null expansions and an object without a mask still convey unknown
rights. A reported mask still requires a matching file name and list
item ID. No real Microsoft account participated in these tests.

## OneDrive mount write status, 24 December 2026

Before the change, a synthetic read-only status still exposed the Files
deletion check and let the CLI proceed to the item inquiry. The desktop
model also allowed deletion with a saved write grant. The regressions
now pass, including changes during selection and confirmation. Older
status replies still require the file inquiry. The status flag alone
cannot authorize deletion.

Two explicit kernel FUSE tests used synthetic providers.
`real_manager_remounts_enabled_drives_and_keeps_disabled_drives_unmounted`
reported false on read-only, disabled and obstructed mounts and after
restart. `real_recovery_export_uses_the_service_without_replaying_a_failed_save`
reported true with an active writer. Neither test establishes effective
Microsoft rights or performs permanent cloud deletion.

## SharePoint cross-folder moves, 24 December 2026

[Two library trials](benchmarks/microsoft-folder-relocation-2026-12-24.md#cross-parent-results)
found that Delete without Edit failed even for a move preserving the
name. Before the correction a kernel test moved a file locally with
these rights. The worker test failed to stop at the source, and both
the CLI and Files pointed to destination Add despite missing source
Edit. All four regressions now pass. The kernel fixture checks both
names, original bytes and absence of queued work. In a [separate mounted
comparison](benchmarks/microsoft-folder-relocation-2026-12-24.md#mounted-cross-parent-result)
two local refusals left the journal empty. Two deliveries matched the
owner's independent Graph check and both mounts after restart.

## OneDrive folder actions in access inquiries, 24 December 2026

The OneDrive adapter leaves both folder relocation capabilities off.
The CLI and Files tests first reproduced generic permission advice
for an operation the mount cannot start. Both clients now report this
limit on ordinary folders, independently of creation and recycling.
The adapter test checks both capability flags. No new folder mutation
was enabled.

## SharePoint file rename checks, 24 December 2026

The [library comparison](benchmarks/microsoft-rename-bits-2026-12-24.md#conditional-request-results)
isolated parent Add across ten directly writable files. A separate
[mounted trial](benchmarks/microsoft-rename-bits-2026-12-24.md#mounted-result)
confirmed three local refusals and one delivered rename. The FUSE
fixture previously allowed a same-folder file rename without Delete.
The adapter test missed the pre-dispatch veto. The CLI and Files
checks initially failed to distinguish the new restrictions. The
updated tests check file Delete independently of content editing,
parent Add and the continued use of retention and conditional PATCH.
These checks cover ordinary file renames to unused names. They do
not establish the behaviour of folder renames or replacement by rename.

## OneDrive local Edit refusal, 24 December 2026

A loopback transfer originally persisted the same permission failure
for a missing Edit right and for a refused request. The CLI test also
failed to distinguish the two. The revised tests check the separate
diagnostic after reopening the journal, byte-exact export, no automatic
retry, a second hold and eventual completion after explicit retry.
Adapter checks cover empty and direct PUT, session start, range and
commit. An HTTP refusal and a tenant mismatch stay generic.

The [original files](benchmarks/microsoft-move-rights-2026-12-24.md#original-eight-files-with-read-access--result)
still matched their original versions and contents. The recipient
reported the same rights in [both connection modes](benchmarks/microsoft-move-rights-2026-12-24.md#writable-connection-comparison-result).
No new upload was attempted on those eight files.

A [fresh Business file](benchmarks/microsoft-move-rights-2026-12-24.md#local-edit-hold-and-restoration-result)
confirmed the local Edit diagnostic in the live worker and CLI. The
owner independently verified 45 bytes during the hold and 53 bytes
after restoration and retry. The two CLI sections described the same
failed operation.

## Desktop replacement warnings, 24 December 2026

The activity model test initially showed the generic upload failure
for all four known holds. The window and tray now share the failure
label. The model distinguishes missing Edit, checkout, a content
restriction and an unavailable retention check. An unclassified refusal
retains the generic label. A stale failure cannot override an uploaded
state. All 82 non-display desktop tests passed. The separate English and German
[window tests](desktop-visual-review-2026-12-22.md#replacement-warning)
used synthetic data. No live desktop or tray sign-off is implied.

## OneDrive retention response identity, 24 December 2026

[Both accounts](benchmarks/microsoft-retention-2026-12-24.md#read-only-result)
observed context alone for the same two files and folder. All four
policy flags stayed unknown. Synthetic checks reject a conflicting
resource even with populated settings, including a change between
confirmation and deletion. A live restrictive label remains untested.

## OneDrive worker restart with a partial upload, 24 December 2026

The [live restart comparison](benchmarks/microsoft-checkout-2026-12-24.md#worker-process-restart-result)
used the desktop vault and a fresh worker process for each resume.
The [transfer suite](../crates/cirrove-service/tests/transfers.rs)
passed all 62 tests. The new interrupted replacement case drops the
worker before the second part, reopens the journal, requires session
inspection and checks the exact tail range and bytes. A second arm
reports a published file with a checkout holder at that probe. It
requires a checkout failure at range, unchanged acknowledged length,
no automatic retry and an exact local export. The fixture uses a
320 KiB first fragment and an in-memory vault. The live comparison
used 5 MiB and kept the isolated Secret Service running.

## OneDrive late checkout and conflict recovery, 24 December 2026

The [mounted trial](benchmarks/microsoft-checkout-2026-12-24.md#late-checkout-result)
verified local preservation across daemon restart, an explicit retry
during checkout, a version conflict after check-in and a separate
recovered copy. The [worker trials](benchmarks/microsoft-checkout-2026-12-24.md#in-flight-checkout-result)
verified checkout failures at range and commit with exact exports.
The [transfer suite](../crates/cirrove-service/tests/transfers.rs)
passed all 61 cases. Its new staged checkout scenario reopens the
journal, checks the complete acknowledged length without a receipt,
rechecks the holder on explicit retry and expects a conflict on the
changed version. It verifies the local edit again after that conflict.
Session resumption in this last scenario uses synthetic responses.

## OneDrive checkout before local changes, 24 December 2026

A [Business checkout comparison](benchmarks/microsoft-checkout-2026-12-24.md)
reproduced a failed recipient inquiry and EIO on writable open. The
recipient saw Published with a checkout user. With that combination,
the new inquiry fixture first failed on metadata. A separate kernel
test with explicit foreign checkout admitted a writable handle and the
namespace adapter test failed to stop a queued rename at the first
probe. The CLI and Files tests missed the namespace hold.

The revised checks passed 147 adapter tests, 50 service scope tests,
three OneDrive kernel cases, 12 CLI comparisons, 64 Files tests and
four translation checks. Further controls verified refusal at permanent
deletion dispatch, empty and nonempty replacements, and that matching
checkout does not override missing Edit. The live recipient saw EACCES
during checkout and a successful writable open after check-in. No file
contents were changed in the mounted comparison.

## Files current folder check, 24 December 2026

Before adding the folder action, twelve cases failed on the missing
button. The new test exercises sixteen cases including root and linked
paths, stale selection, changed identity, mismatched route, refusal
and unknown Add. All 64 extension tests and four translation tests
passed. The [live GTK comparison](benchmarks/microsoft-move-rights-2026-12-24.md#files-current-folder-result)
confirmed the warning across eight files. The check is optional.
It does not authorize or queue an operation.

## OneDrive rename and move summaries, 24 December 2026

The CLI and GNOME Files previously used Edit for a combined rename
and move summary. Eight file and folder cases in the Files test
failed to distinguish Edit from Delete. The CLI comparison failed
on separate rights and treated the current folder as a new destination.
After splitting the summaries, the CLI still missed the parent
warning in a test based on the [live rename comparison](benchmarks/microsoft-move-rights-2026-12-24.md#conditional-rename-result).
With the warning in place, all 12 CLI comparisons, 63 extension tests
and four translation checks passed. The permission display changes
neither queue admission nor the conditional request.
A [separate four-file control](benchmarks/microsoft-move-rights-2026-12-24.md#rename-with-fixed-file-grants-result)
preserved direct grant IDs while changing the folder role. The owner
confirmed both refusals and both successes by ID, name and content.

## OneDrive recovery destination, 24 December 2026

Two [manager tests](../crates/cirrove-service/src/manager/recovery_tests.rs)
reproduced a queued copy despite a missing Add right on the linked
parent. One used a failed creation with a known parent, the other a
failed replacement with an indexed source. Each returned one queued
out of one considered before the change. Both now leave the original
save exportable and queue zero until the folder reports Add. The new
file case also covers a refused read and a file in place of the folder.
All 20 recovery manager tests passed.

## OneDrive dispatch rights, 24 December 2026

Four adapter checks failed before the worker requested list item
rights on its existing metadata reads. With the change all 146 adapter
tests passed, as did 60 service transfer tests. The synthetic checks
cover a negative Edit bit before a direct PUT, empty PUT, session
creation, resumed range and commit. They also cover missing Add on
creation or a move destination, missing Delete for a move source or
recycle, and missing Edit for a same-parent rename. An Edit-only
positive control reached its conditional PUT. The earlier live
downgrade predates this dispatch check.

## OneDrive replacement failure details, 24 December 2026

Three [earlier failed replacements](benchmarks/microsoft-move-rights-2026-12-24.md#file-level-result-and-conflicting-observations)
had no recorded cause. In synthetic tests, reopening the journal lost
the reason and stage, and the CLI omitted the diagnostic from both the
recent list and the separate refused saves list. Each check failed
before its corresponding change. All 60 transfer tests and both local
export CLI tests then passed. They cover reopening, exact export,
explicit retry with a new classification, older saves and legacy rows.

The journal stores two fixed categories for recognised OneDrive
replacement failures. The offline `recovery-saves` listing exposes them
as `replacement_failure.reason` and `replacement_failure.stage`.
A stage can include metadata checks. It does not identify a particular
HTTP request. The earlier failures remain unexplained.

## OneDrive sibling replacement, 24 December 2026

The [label comparison](benchmarks/microsoft-folder-only-2026-12-24.md#label-endpoint-comparison)
found an HTTP 200 response containing only the resource context.
The context-only adapter test failed with an invalid resource and
the replacement fixture timed out awaiting the conditional write.
After correction all 136 adapter tests passed. A fresh profile read
the retained replacement from Microsoft. The [sibling comparison](benchmarks/microsoft-folder-only-2026-12-24.md#sibling-result)
then verified a failed restricted save, recovery and an independent
successful replacement in the same folder.

## OneDrive writable control, 24 December 2026

A [Business recipient](benchmarks/microsoft-folder-only-2026-12-24.md#writable-recipient-retry-24-december-2026)
created a 43-byte file. Separate cold profiles verified the original
before and after a failed 50-byte replacement. The replacement remained
exportable after restart. A diagnostic retry isolated an unavailable
retention policy. The same file reported Owner. A linked view-only
child remained readable with Unknown role. Effective permission by operation remains open.

## OneDrive path tenant checks, 24 December 2026

Before correction, a shortcut with an unchanged target but a conflicting
SharePoint tenant reached the simulated deletion provider in
`retargeted_shortcut_invalidates_item_inquiry_and_confirmed_delete`.
The target file omitted its tenant. The same test now rejects a mismatch
on either the shortcut or its target folder during inquiry and dispatch.
A stable path still reaches the simulated provider.

`ordinary_ancestor_changes_stop_inquiry_and_dispatch_even_if_the_file_is_unchanged`
also covers a grandparent that reports a matching or different tenant.
Both source and destination inquiries reject the mismatch. The simulated
provider receives no deletion. A matching or absent tenant passes with
the other checks intact. The fixtures require the existing path reads
to request SharePoint IDs, including both concurrent folder requests.

All 48 service tests in `engine::onedrive_scope` passed. This is synthetic
coverage. It does not establish a guest's effective access in Microsoft 365.

## Individual OneDrive access withdrawal, 24 December 2026

The [two-user trial](benchmarks/microsoft-item-revocation-2026-12-24.md) verified each withdrawal independently
before reconnecting Cirrove. Neither withdrawn path could be opened
after refresh or restart. The previously opened file's cached bytes
remained on disk. A separate control remained accessible throughout.
The [writable trial](benchmarks/microsoft-item-revocation-2026-12-24.md#pending-edit-result) verified an offline edit, independent withdrawal and exact exports before reconnection, after conflict and after restart.

## Inheritance in Files, 24 December 2026

The OneDrive role inquiry already returned an inheritance marker, but
the Files access dialog omitted it. All twelve cases in
`test_inheritance_requires_positive_evidence_for_the_reported_role`
failed before the change. The file and shortcut-folder summaries now
report inheritance only for an identified role with an explicit true
marker. An absent, false or malformed marker leaves the origin unknown.
An optional group writer cannot change the displayed direct role or
enable a deletion prompt.

All 59 Files extension tests, five file manager documentation checks,
four translation tests and the provider test
`permission_inquiry_reports_only_current_inheritance_for_the_winning_role`
passed. Both German messages were checked using the compiled catalogue.
This tests the summary function. No installed window or new live grant
was used to verify an inherited permission.

## SharePoint site selection, 24 December 2026

The [CLI list trial](benchmarks/microsoft-drive-selection-2026-12-22.md#site-assisted-list-trial-24-december-2026)
passed on a test tenant. The optional site URL adds libraries to the
personal drive choices using the existing Graph connection. The CLI
rejects combining this option with a direct drive ID. The adapter test
`selection_sharepoint_site_adds_libraries_after_personal_drives`
first failed with only the primary drive. It now covers deduplication
and a second page of site libraries. A separate test rejects a next
page belonging to another site. All 134 OneDrive adapter tests passed.

## Independent SharePoint library, 24 December 2026

The [direct library trial](benchmarks/microsoft-drive-selection-2026-12-22.md#live-result) passed with two live read-only mounts, a browser update by a second user and independent Graph downloads. The [role observations](benchmarks/microsoft-drive-selection-2026-12-22.md#role-observations) cover an owner and an unknown team role. Effective rights remain open.

## Microsoft test account readiness, 24 December 2026

The Microsoft 365 admin center for a separate test tenant confirmed two
new ordinary users with Business Basic and SharePoint Plan 1 enabled.
Neither had administrator access. The separate global administrator
retained its role without a product license. The license overview showed
two assignments. Neither user's OneDrive settings were available at the
initial inspection. Later that day, each test user signed in separately
in the browser. OneDrive reported readiness and loaded the My files
grid under the expected identity for each user. The first user signed
out before the second signed in.

The tenant now has a single-tenant public desktop registration configured
for localhost. Entra listed delegated User.Read and Files.Read.All.
Both initial Cirrove sign-ins required administrator approval. With
explicit approval, the test tenant administrator granted these two
delegated permissions tenant-wide for this registration. No application
permission or write scope was added.

A local offline build produced matching 0.5.1 development binaries.
A separate session bus, state directory and socket returned zero accounts,
mounts, feeds and items before a clean test shutdown. A separate disposable
keyring passed synthetic write, read and removal. A private settings check
accepted a synthetic read-only pair and rejected six substitutions involving
write mode, duplicate drive, duplicate user, authority, mount and tenant.
None of these checks signed in to a Microsoft account.

The [read-only readiness check](benchmarks/microsoft-account-isolation-2026-12-22.md#read-only-readiness-check-24-december-2026)
then used both real accounts. Each CLI sign-in offered one Business drive.
The isolated service mounted both concurrently. The saved users, drives
and roots were distinct. Both empty roots could be listed concurrently
after sign-in, same-account reauthentication, an online service restart
and rejection of a different account in the sign-in picker.

After upload approval, both arms of the [live file trial](benchmarks/microsoft-account-isolation-2026-12-22.md#live-file-comparison-24-december-2026)
passed. Equal-length files at identical paths retained different bytes
and independent pins. Both users owned their own files. Offline mounts
reported sign-in required but served the expected bytes. Reconnection
restored both accounts without interactive sign-in.
A later [single-account comparison](benchmarks/microsoft-offline-status-2026-12-24.md#results-with-one-business-account)
reproduced the prompt with an unreachable keyring. After correction both
feeds reported offline in that case and still required sign-in with an
empty keyring. IP isolation alone gave offline status in both builds.

The same checkout passed 48 service tests in `engine::onedrive_scope`,
four account tests covering drive choice and reauthentication, and all
131 OneDrive adapter library tests. These used synthetic data, including
the same-path byte, role and pin comparisons after reopening. A separate
[kernel comparison](benchmarks/microsoft-account-isolation-2026-12-22.md#kernel-observations)
checked simultaneous FUSE reads with alternating pins and two offline
providers after engine restart.

## Historical Microsoft connections, 23 December 2026

A local comparison of the active settings and the two historical
validation locations found four connection records for one Microsoft
business identity and one primary drive. The comparison used the tenant,
signed-in user and drive together. Legacy settings use the Microsoft
registration described in [Settings::load](../crates/cirrove-service/src/accounts.rs).
No credentials, provider requests or mounts were needed. Separate state
directories provide no second identity or disposable cloud storage.
This check says nothing about other machines or access to other libraries.

The [write setup](write-validation.md#connect-a-separate-test-grant) now
creates a fresh directory per trial. Two isolated Bash runs with the
build and sign-in stubbed left an existing directory untouched, created
distinct mode 0700 directories and passed the same state path to all
eight commands within each run. Each command stopped before invocation
with the variable unset or empty. The development CLI then repeated
the five refusal checks below with synthetic settings and a held account
operation lock. No sign-in or live acceptance is claimed.

## Isolated write validation account selection, 22 December 2026

The [connection code](../crates/cirrove-service/src/accounts.rs) saves
new Microsoft connections enabled. The earlier [validation instructions](write-validation.md#disable-the-test-connection-before-validation)
assumed they started disabled. The corrected procedure disables only
the new test label in its separate state directory.

A synthetic Personal configuration with no credentials exercised the
development CLI. The five documented OneDrive validators for uploads,
namespace changes, notifications, freshness and mounted writes all
refused the enabled account. After the documented disable command,
only the enabled flag changed. With a competing operation lock held,
all five reached that lock and stopped before fixture creation. The
test used a private directory and no desktop bus. It did not perform
browser sign-in, contact Microsoft or test the mounted workflow.

The [service test](../crates/cirrove-service/src/validation.rs)
`validation_refuses_legacy_grants_enabled_accounts_and_competing_owners`
initially accepted a selection while another settings operation held
the lock. Selection now holds settings through acquisition of the
account operation lock. The test verifies that settings are available
again while re-enabling the selected account and competing validation
remain excluded. The same helper serves Google write checks.

## OneDrive pending content updates, 22 December 2026

The [service regression](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`pending_content_update_stops_confirmation_and_dispatch` failed twice
before the correction. With the inquiry first, the caller could ask to
delete the file. With dispatch first, the synthetic deletion provider
received a request. Both arms use a published file with a current
Write grant, unchanged version and a simulated pending content update.

The fresh metadata request now includes `pendingOperations`. Both arms
pass. The inquiry preserves the role and source for destination comparison,
omits the deletion target and returns only a boolean for the pending
update. The dispatch check independently refuses deletion. It cannot
exclude a later change after that observation.

The [Files tests](../scripts/test-nautilus-extension.py) initially showed
local checks passing and a mixed selection reaching confirmation. The
extension now refuses both cases. The CLI fixtures cover a destination
comparison and an inconsistent reply containing both a pending update
and a deletion target. The GTK warning shares the translated wording
with Files. The [live comparison](onedrive-live-validation.md#effective-permissions)
remains open. No Microsoft operation was performed.

## OneDrive permission page counts, 22 December 2026

The [service fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`writable_mount_keeps_shared_folder_role_separate_from_source_file`
first failed because the reply omitted both counts. A synthetic listing
now reports two pages followed by one page with the same grants in
reverse order. The selected user still has Read despite another user's
Owner grant. The writable control reports one page without a repeat.
Removing the optional field reproduces the older reply format and
preserves the existing expiry checks.

The [CLI test](../crates/cirrove-service/tests/onedrive_move_access_cli.rs)
uses a private synthetic socket. It checks separate source and destination
counts, no counts for older replies and empty output on a connection
mismatch. Counts come from completed Graph page traversals already used
for the role check. They exclude membership queries and convey neither
the number of grants nor the number of HTTP attempts. Interrupted
inquiries provide no partial counts. The [live comparison](onedrive-live-validation.md#effective-permissions)
remains open.

## OneDrive pending saves and permanent deletion, 22 December 2026

Two [service tests](../crates/cirrove-service/src/engine/onedrive_scope.rs)
failed for both a dirty working file and a sealed upload before the fix.
`pending_local_saves_withhold_deletion_but_preserve_the_role` observed
confirmation eligibility. In `pending_local_saves_stop_checked_dispatch`
the simulated provider received the deletion request. The edits arrived
during the last metadata read. The remote version and path stayed fixed.

After the fix, the direct Write role and location for comparing moves
remained available. The response omitted the checked target and the
simulated provider received no deletion. Both tests read back the local
edit. A clean working file and an edit to a sibling left the selection
eligible. A separate journal test reopened a failed replacement on a
linked drive, checked the hold through verification and cleared it with
a synthetic receipt. An identical item ID on the primary drive remained
unaffected.

The CLI and Files tests first lacked the local change warning. The
updated tests cover a pending flag alongside an otherwise eligible
target, a Files selection of two items and a CLI comparison without a
deletion target. The GTK window uses the same warning. No display trial
or real provider operation is claimed. The [live plan](onedrive-live-validation.md#effective-permissions)
requires a separate comparison and cancellation of all prompts.

## OneDrive local renames during access checks, 22 December 2026

Two [service tests](../crates/cirrove-service/src/engine/onedrive_scope.rs)
failed before the fix. In `local_rename_during_role_check_withholds_the_old_paths_role`
the manager returned a Write role eligible for confirmation at a path
already hidden by a local rename. In
`local_rename_during_delete_preflight_withholds_dispatch` the simulated
provider received a permanent deletion request for the original item.

The fixture publishes the journal rename while the loopback server holds
the final metadata reply. The remote ID, name and version stay unchanged.
Both tests passed after the manager began checking the writable view
again. They also pass when a second file with the same ETag takes the old
name. Renaming a sibling alone leaves the original selection usable.
No real provider, mounted user directory or cloud deletion was involved.

This covers a change already visible during the check. It cannot exclude
a later change after the final comparison. The [live trial](onedrive-live-validation.md#effective-permissions)
stops before confirming any deletion.

## OneDrive inheritance source recheck, 24 December 2026

The [adapter regression](../crates/cirrove-onedrive/src/lib.rs)
`permission_recheck_compares_inheritance_source` initially accepted
a different parent on the second traversal. The permission ID, user,
role and inheritance marker had stayed the same. Comparing just the
marker lost the change of source.

The adapter now checks the reported ancestor drive and item within
the same account. The test exercises direct and group grants, changing
either identifier separately. A renamed parent is accepted when the
first response omits the drive and the second names the current one.
The source IDs do not appear in client replies. All 135 adapter tests
passed. This is a local Graph simulation. It cannot supply an origin
that Microsoft omits or establish effective write access.

With the source comparison disabled, the extended [service fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`permanent_delete_checks_the_current_role_even_after_a_write_grant`
continued past the grant check and made an unexpected request. With the
comparison enabled it refused the changed source before the retention
lookup. The simulated deletion provider received no request in that
case. The final stable control still reached it. All 48 tests in
`engine::onedrive_scope` passed.

## OneDrive paged role recheck, 22 December 2026

The [adapter test](../crates/cirrove-onedrive/src/lib.rs)
`permission_inquiry_rechecks_paged_grants_before_returning_roles`
initially returned Write after a simulated removal on page one. The
original listing contained no duplicate. The [service test](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`permanent_delete_checks_the_current_role_even_after_a_write_grant`
advanced past the role check when the fixture expected a fresh listing.

Both checks passed with a second traversal for paged results. The
adapter rejects a missing grant, downgrade, changed inheritance marker,
changed expiry, reassigned group, duplicate or absent ID and a refusal
on either the first or final page of the second traversal. The final
refusal matters even when all expected rows already matched. Reordered
grants distributed over fewer pages still return the direct role and
a pending group lookup. In the service fixture the simulated deletion
provider received no request after the grant disappeared.

This updates the [combined role inquiry](#onedrive-combined-role-inquiry-22-december-2026).
Both roles still use the same evidence. Only a paged result requires a
second traversal. Two consistent observations cannot prove continuous
access. Real grant changes and the additional request cost remain
[untested on Microsoft accounts](onedrive-live-validation.md#effective-permissions).

## OneDrive rename and move policy, 22 December 2026

Before the change the [adapter test](../crates/cirrove-onedrive/src/upload/tests.rs)
`relocation_checks_metadata_policy_for_files_and_folders` observed a
request other than the expected source label lookup. The [worker test](../crates/cirrove-service/tests/mutations.rs)
`onedrive_rename_rechecks_retention_after_restart_and_explicit_retry`
observed an unexpected request and a result requiring verification.

With the change, a synthetic metadata prohibition, a refused policy read
and a malformed flag stopped the request before PATCH for files and
folders, both within one directory and across directories. A missing
label or a metadata flag permitting updates left the conditional PATCH
subject to provider refusal. Content and deletion flags were independent.
On a linked drive, the worker retained the failed rename across restart,
waited for explicit retry, stopped on a policy read refusal and applied
the rename only on a further retry with a fresh policy and receipt.

Three CLI tests and eight Files subcases initially failed to find the
operation summary. Both clients now report the mount or metadata
restriction separately from recycling and replacement. They omit the
summary for the mount root and selected shortcuts. These checks cover
Cirrove's conservative policy for queued changes. They do not prove
which moves Microsoft would accept, or prevent a file manager from
offering an action before the worker runs. The [live comparison](onedrive-live-validation.md#effective-permissions)
remains pending.

## Account isolation for file manager status, 22 December 2026

Three synthetic service checks failed before the change. A loopback
OneDrive request returned state after a drive change, the event stream
missed that change under a stable label, and the control socket refused
the new request. All three passed with the selected lookup. The private
socket test covers ordinary and cached lookups, malformed relative paths,
mismatched identities and a child mount covering the selected file.

Files and Dolphin now request status with the selected mount. The
Dolphin plugin test holds back the first account's reply while switching
the same path to another account. Only the second badge appears. The
test also exposed Qt reporting peer closure before the client consumed
a complete reply. The client now drains the socket on disconnect.
Strata and Folio require the cached variant, including for availability
on recovery-only mounts. Older daemons lack these lookups and the new
integrations omit those results.

These fixtures do not establish [live isolation](benchmarks/microsoft-account-isolation-2026-12-22.md).
Two distinct Microsoft identities must still be mounted together.

## OneDrive recycle bin policy, 22 December 2026

Before the change the [adapter test](../crates/cirrove-onedrive/src/upload/tests.rs)
`recycle_checks_deletion_policy_before_file_or_empty_folder_removal`
observed a request other than the expected label lookup. The
[worker test](../crates/cirrove-service/tests/mutations.rs)
`onedrive_recycling_rechecks_retention_after_restart_and_explicit_retry`
also failed when the simulated provider received the unexpected request.

The adapter now checks the resolved drive and item before recycling.
The folder emptiness check remains the final read. A content restriction
alone still allows the original conditional DELETE in the fixture.
The linked-drive worker test starts with deletion prohibited. The journal
reopens with no receipt and no automatic replay. On explicit retry the
worker verifies the unchanged file and stops again on a refused label read.
On a second retry, only an allowed deletion followed by HTTP 204 produces
a removal receipt. Parent and version checks still apply.

The folder inquiry, CLI and Files tests first failed without the policy
observation or summary. A folder restriction leaves the creation role
visible and cannot produce a permanent deletion target. The German GTK
dialog in isolated Xvfb showed a blocked recycle action and unverified
creation together and closed without dispatch. All replies were synthetic.

Passed 129 OneDrive adapter tests, 27 namespace tests (one child entry
point ignored by the parent), 59 transfers, 41 service scope tests, 20
CLI tests, 55 Files tests and four translation tests. The earlier real
recycle-bin observation predates these checks. [Live trials](onedrive-live-validation.md#effective-permissions)
still need to establish label access and actual outcomes for files and
folders with the current delegated grant.

## OneDrive retention before replacement, 22 December 2026

Two [adapter tests](../crates/cirrove-onedrive/src/upload/tests.rs)
first observed a write where the simulated provider expected a label
lookup. After the change, `replacement_checks_retention_before_empty_put_or_session_creation`
distinguishes an explicit content restriction from a denied or malformed
policy lookup. `replacement_rechecks_access_before_resumed_bytes_and_final_commit`
checks the next range and each commit route under a configured work
identity. A separate control verifies the Personal tenant bypass,
an invalid tenant, a missing label, unrelated restrictions and throttling.
The worker uses its existing request budget and cancellation deadline.

In [the transfer fixture](../crates/cirrove-service/tests/transfers.rs),
`onedrive_retention_after_session_creation_keeps_export_across_resume`
changes the response after allocating a session on a linked drive.
Both a content restriction and HTTP 403 on the label request stop the
next range. After journal reopen there is no automatic replay. Export
preserves the exact edit. The first explicit retry still fails and a
second resumes once the content rule permits the edit, even though
deletion remains prohibited.

Passed locally with 128 adapter tests, 59 transfer tests, 40 service
scope tests and 20 CLI tests. [Live verification](onedrive-live-validation.md#effective-permissions)
still needs policy access under the existing grant, observed write
outcomes and request overhead. No real account or policy was changed.

## OneDrive tenant checks before writes, 22 December 2026

Three synthetic adapter tests initially failed to get a permission
refusal for conflicting SharePoint tenant metadata. A connection with a
configured identity now checks the reported tenant even without checkout.
The metadata read already needed before a move or recycle explicitly asks
for SharePoint IDs. The write URL remains unchanged. Destination checks
still address only the selected folder. Missing tenant information is
inconclusive. A missing field differs from a present null or malformed ID.

The [adapter suite](../crates/cirrove-onedrive/src/upload/tests.rs)
passed 126 tests. The two `tenant_change_stops_` tests exercise source
and destination mismatches, recycling, empty and nonempty replacements
and new files. A refused fresh create reports that nothing was sent.
`replacement_rechecks_access_before_resumed_bytes_and_final_commit`
covers the next range and Personal, Business and library commits.

The [transfer suite](../crates/cirrove-service/tests/transfers.rs)
passed 58 tests. In
`onedrive_changed_tenant_after_session_creation_keeps_export_across_resume`
a matching tenant changed after session creation. The failed edit
remained exportable byte for byte after reopening the journal. An
explicit retry still failed while the mismatch persisted. A later
retry with matching metadata resumed the upload. The namespace suite
passed 26 tests with the child-process entry point ignored in the
parent. These tests use local responses. Legitimate guest access may
also be stopped. No real guest rights or provider outcomes were verified.

## OneDrive folder creation inquiry, 22 December 2026

Synthetic socket and Files tests first reproduced missing creation guidance
and ambiguous file and folder replies that could offer confirmation.
The CLI now separates creation at the root, in linked folders and at a
proposed move destination from replacement of a file. Files reports the
same folder distinction. A direct writer or owner on a writable mount
still sees unverified creation rights. A group role alone supplies no
direct grant. Both clients reject conflicting file and folder identities.
Files also suppresses the result when the returned type contradicts the
selection, covered by two initially failing same-path scenarios.

The CLI move/access and delete suites passed (11 and 9 tests), as did
54 Files tests and four translation tests. An isolated German GTK dialog
showed the unverified creation message for a linked folder and closed
after two status checks and one simulated inquiry. No provider operation
was attempted. [Live comparisons](onedrive-live-validation.md#required-observations)
with owner-configured grants and actual outcomes remain outstanding.

## OneDrive refused copy export, 22 December 2026

The [transfer test](../crates/cirrove-service/tests/transfers.rs)
`onedrive_denied_conflict_copy_exports_under_its_own_id_after_restart`
exercised the existing journal and OneDrive adapter. A synthetic
replacement conflict on a linked drive was resolved into a new file.
The loopback server returned folder metadata but refused session
creation with HTTP 403. The POST requested failure on name collision.
After reopening the journal, the worker issued no automatic retry.
Only the new operation was listed as failed. It exported the exact
original edit. The resolved UUID could no longer be exported.

Four regression cases failed before the history change and passed after it.

- The writable manager returned the newer same-name save in a one-entry
  history but omitted the older failed save’s ID from the refusal list.
  The read-only manager also lacked IDs for retained failures. Both now
  include operation, sequence and byte count for failed saves.
- The [CLI](../crates/cirrove-service/tests/local_export_cli.rs) prints
  the failed operation's own ID and byte count. Older rows still display
  without an invented identifier.
- The [active picker](../crates/cirrove-desktop/tests/recovery.rs) now
  includes the older zero-byte failure and shows an overlapping operation
  only once. The limit is 200 per list. The test rejects 201 failure rows.

These cases cover local retrieval and a simulated refusal. They do not
establish how a specific Microsoft tenant grants create access.

## OneDrive recovery selection, 22 December 2026

The [manager tests](../crates/cirrove-service/src/manager/recovery_tests.rs)
reproduced two incorrect queue decisions before the fixes. A changed
mount root passed the label check. A cached linked item could also
cause a copy to be queued without asking the server about that item.

- `refused_linked_save_keeps_its_drive_in_history_and_keep_both` checks
  all six selection fields for Keep both, Retry and Discard. OneDrive
  returned 403, then a different parent, then the original location on
  the linked drive. Only the last request queued a copy. Both refusals
  left the original exportable. The primary drive held the same item ID.
- `recovery_verbs_require_the_complete_selected_mount` exercises the
  control socket with missing and extra fields and no account manager.
- The [window tests](../crates/cirrove-desktop/tests/window.rs) reproduced
  a label-only request and a visible Discard action in recovery mode.
  The three actions now send the displayed mount and never retry by
  label after a refusal. A stored write grant cannot override recovery.
- The [tray tests](../crates/cirrove-desktop/src/tray/menu.rs) reproduced
  a stale Discard click following a menu position. Replacement, reordering
  and disconnect invalidate the old selection.

These are isolated desktop, journal and loopback tests. The item check
compares current metadata with the index at queue time. It cannot
establish folder write access or exclude changes after the check.
The [two-user withdrawal trial](benchmarks/microsoft-item-revocation-2026-12-24.md) covered read-only paths. [Recovery of a pending save](benchmarks/microsoft-item-revocation-2026-12-24.md#pending-edit-result) passed separately.

## OneDrive Personal lost commit response, 22 December 2026

The [transfer test](../crates/cirrove-service/tests/transfers.rs)
`onedrive_personal_lost_commit_rechecks_bytes_after_journal_reopen`
exercised existing behavior. A loopback server received the complete
conditional Personal PUT and closed the connection without replying.
Both saves entered `VerifyRequired`. After reopening the journal with
a fresh adapter and the same test vault, the test requested verification.
The upload session returned 404. The worker checked the new version and
read the ten remote bytes back. Neither case sent a second PUT or
opened another upload session.

- Matching bytes led to `Uploaded` with the new ETag.
- A one-byte difference at the same size led to `Conflict`. Exporting
  the original save recovered the local bytes. The local keep-both
  operation queued a new file in the same drive, preserving those bytes.
  The original UUID was then resolved and unavailable for a new export.
  The original 22 December run stopped before uploading that copy.

This used synthetic HTTP, a temporary journal and a test vault. No process
or system restart, real sign-in, mounted Personal drive or live conflict
was tested. The [live procedure](onedrive-live-validation.md#personal-conflict-recovery)
requires an independent online check of both versions.

### Personal conflict copy readback, 25 December 2026

The extended loopback scenario reopens the journal before delivering
the pending copy. The server requires a new upload session with the
conflict behaviour set to fail, a checked parent and the complete ten
bytes. After reopening again, a fresh adapter reads each item by ID,
checks its parent, name, size and version, and compares its full contents.

- HTTP 201 left the original operation resolved and the new operation
  uploaded. The original contained the second edit. The copy returned
  the bytes actually received from the upload worker. The completed
  checkpoint was absent from the test vault. The journal can retain
  its reference, so an empty reference would be the wrong assertion.
- HTTP 409 on the final range simulated another file taking the intended
  name after session creation. The new operation remained in conflict.
  Its own export reproduced the local edit. The original and competing
  file returned their distinct expected contents.

Neither branch replayed an upload after reopening. All 63 transfer tests
passed. The real Microsoft 365 test connections are Business drives or
document libraries. No consumer sign-in or live Personal readback occurred.

The full `scripts/check.sh` run passed for the destination inquiry changes,
including kernel mounts. The Personal test was added after the transfer
suite ran. The updated suite passed all 56 tests and its Clippy check.
Two chooser tests and 24 window scenarios passed on an isolated display.

## OneDrive destination inquiry on the source connection, 22 December 2026

The [CLI socket test](../crates/cirrove-service/tests/onedrive_move_access_cli.rs)
first accepted a different destination path on the same connection.
A separate case accepted a destination reported as both a folder and
a versioned file. A source file with a different connection ID also
reached the second lookup. The CLI now checks both returned inquiries,
including the group option. Once the service confirms the source inquiry,
the CLI sends its engine ID with the destination path and requires a
matching response. No IDs are printed. Older services that omit both
inquiries get a warning. A missing second confirmation stops the comparison.

The [service test](../crates/cirrove-service/src/engine/onedrive_scope.rs)
initially rejected the new request even for the correct connection.
The loopback fixture now accepts a matching request for the drive root.
A stale or all-zero ID is refused before lookup. The fixture checks
the order of Graph requests and that the following valid inquiry works.
All 40 service scope and 17 CLI tests passed. These checks cover separate
observations of two paths. They cannot establish simultaneous permissions
or demonstrate a successful move on a real account.

## OneDrive permission changes between pages, 22 December 2026

A [loopback Graph test](../crates/cirrove-onedrive/src/lib.rs) first
returned Write and then Read for the same permission ID. The adapter
accepted that listing. The [service fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs)
advanced past the role check during a simulated permanent deletion.
A [group test](../crates/cirrove-onedrive/src/group_tests.rs) also
observed an unexpected membership request for two groups sharing one
permission ID on a single page.

The adapter now checks permission IDs before filtering. The repeated
ID stops all three paths. The simulated deletion never reaches the
provider, and a fresh consistent inquiry can still succeed. Distinct
permissions for the same user remain valid. All 124 adapter tests and
40 service scope tests passed. A further run of nine permission tests
also covered a second page returning 403 or 404 after a Write grant.
These tests cannot detect every concurrent change, including withdrawal
without a repeated row or error. Live revocation remains unverified.

The full `scripts/check.sh` run passed, including kernel mounts. Both GTK
chooser tests and 24 window scenarios passed on a separate isolated
display. Those UI tests use synthetic services and do not exercise Graph
pagination themselves.

## OneDrive replacement and deletion summaries, 22 December 2026

Ten [Files cases](../scripts/test-nautilus-extension.py) and two
[CLI tests](../crates/cirrove-service/tests/onedrive_move_access_cli.rs)
first failed because the replacement summary was missing. The tests now
distinguish a direct Read grant on a writable mount from a Write grant
on a read-only mount. Even an Owner grant leaves the upload decision
unverified. A policy can block content updates while the local checks
for a deletion prompt pass, or block deletion alone. Files separately
reports a locked record. A group Write result does not substitute for
the direct role required by the deletion prompt.

All 53 extension tests, 16 CLI tests and four translation tests passed.
A German GTK dialog on an isolated display showed the content restriction
and unavailable confirmation. Closing the separate deletion dialog sent
no request. These synthetic replies test presentation. No provider write
was attempted and no live effective permission was established.

## OneDrive selection before permanent deletion, 22 December 2026

The [Files tests](../scripts/test-nautilus-extension.py) reproduced a
confirmation after an unbound reply. The [CLI fixture](../crates/cirrove-service/tests/onedrive_delete_cli.rs)
saw the CLI proceed to the next status check after the same omission.
Files, GTK and the CLI now send the selected mount with each OneDrive
deletion inquiry. A successful response must identify that same inquiry.
The linked file can still have a different collection from the mount.
All nine deletion and seven role comparison CLI tests passed, including
the refusal messages for retention, checkout and file shortcuts.

Three further Files cases initially proceeded after a rename, a lost
location or the disappearance of a remaining file during a batch.
Checking the pending selection again stopped each case. The control
completed both requests when only the first, successfully removed file
disappeared. All 52 extension tests passed. An isolated German GTK
dialog run with a mock service also closed without dispatch.

The [native window scenario](../crates/cirrove-desktop/tests/window.rs)
rejected a changed primary drive, then displayed a confirmation for a
linked file on the original mount. The first refusal left the busy
message visible until refresh. After redrawing on completion the same
scenario passed, including cancellation of the valid prompt. These are
local socket and UI checks. They cannot detect an unreported replacement
before the first lookup or prove effective rights on a live account.

The full `scripts/check.sh` run passed, including the kernel mount and
script tests. Both separate GTK chooser tests and all 24 native window
scenarios passed on the isolated display. No live account, installation
or independent visual review was involved.

## OneDrive shortcut target changes, 22 December 2026

The [local Graph test](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`unchanged_aliases_follow_a_moved_folder_and_stop_at_its_deletion`
passed with existing behavior. Two shortcuts in the primary drive point
to one folder in a shared drive. A delta moves and renames the target.
Both paths still resolve to the shared file, and the old parent loses
the folder. A second delta deletes only the target. Both shortcuts
remain indexed, but cached status, writable cached lookup and online
resolution can no longer reach the file. The online lookups receive
404. A primary-drive file with identical IDs stays reachable with its
own version. The pending replacement keeps its shared scope, expected
version and original bytes throughout. No upload worker ran. The [live Business trial](benchmarks/microsoft-shortcuts-2026-12-24.md#source-and-recipient-results)
confirmed the dangling shortcut behavior with one alias and no pending
save. A second, unrelated alias remained readable. The [reverse trial](benchmarks/microsoft-shortcuts-2026-12-24.md#feed-result)
confirmed retirement of the last linked feed across restart.
In the [writable trial](benchmarks/microsoft-shortcuts-2026-12-24.md#pending-edit-results),
three pending edits reached the original items. Removing a shortcut
left its grant intact. Recycling the source left an exportable conflict.
Fresh profiles initially missed the child of the moved folder. A
completed filtered feed omitted the folder itself. The store now requests
a directory listing for a folder seen only by ID before treating it as
empty. [Both mount modes](benchmarks/microsoft-shortcuts-2026-12-24.md#first-open-results)
read the exact edit on first open after the change.

## OneDrive selection before inquiry, 22 December 2026

Three synthetic [Files cases](../scripts/test-nautilus-extension.py) initially
displayed a role for another folder, another account on an unversioned
file or an answer without the original selection. All 51 tests passed
after requiring the service to confirm the same inquiry. An isolated
GTK run with a mock service displayed the six expected German labels.
Closing the separate deletion dialog dispatched nothing.

The [mount root test](../crates/cirrove-service/src/engine/onedrive_scope.rs)
initially failed because the service rejected a valid bound inquiry.
It now rejects a changed account, drive, root or mount before the first
Graph request, confirms the exact selection on success and still accepts
the older request format. All 39 scope tests in that run passed.

Two [CLI tests](../crates/cirrove-service/tests/onedrive_delete_cli.rs)
initially observed a deletion request after the reported user or tenant
changed. All nine passed after checking both values. The [desktop test](../crates/cirrove-desktop/src/ui.rs)
reproduced a different selection problem. A filename ending in byte
0xff became a valid filename ending in U+FFFD. The chooser now rejects
invalid UTF-8 before inquiry or confirmation and keeps a literal U+FFFD.
The desktop library run passed 33 tests with two ignored. These local
checks establish neither live effective permissions nor stable item
identity across replacement at the same path.

With both changes above, `scripts/check.sh` passed including kernel
mounts. A separate isolated display session passed both chooser tests
and all 24 window scenarios. This was an automated run without an
independent visual review or installation on a running desktop.

## OneDrive access in Files and the terminal, 22 December 2026

The [service test](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`checkout_inquiry_explains_the_replacement_hold_without_exposing_the_holder`
reproduced a missing decision on a checked-out file. It now distinguishes
a matching user from a different, missing or inconsistent holder. The
adapter uses the same checkout decision for replacement and inquiry.
The serialized reply contains no holder details. Even a matching holder
receives no deletion target. The [CLI test](../crates/cirrove-service/tests/onedrive_move_access_cli.rs)
initially showed only the publication state. It now covers a matching
checkout, a held replacement and an older reply lacking the comparison.
The targeted runs passed 122 adapter, 39 service scope, 14 CLI and
55 transfer tests.

The [Files tests](../scripts/test-nautilus-extension.py) reproduced a
missing inquiry action and then stale results for a different account
or path. The corrected action rejects these replies and changes of
mount, selection or expiry. A Nautilus menu item activated against a
private Unix socket sent only status, item-access and status. It released
the selected object after the final response with garbage collection
disabled. All 51 extension and four translation tests passed.

An isolated X11 run exposed a missing Python binding for the variadic
`Gtk.AlertDialog.new` constructor. The extension now uses the message
property for access, confirmation and error dialogs. A second run with
real GTK and simulated service replies verified six visible German
strings, including the upload hold and content restriction. Closing the
German deletion dialog sent no request. A follow-up with a GTK application
window reproduced missing transient parents. After the fix, both dialogs
used the active application window as their transient parent and the
cancellation check passed again. No installed Files process, real
provider, or independent visual review was involved.

The full `scripts/check.sh` run passed, including the kernel mount suite.
The separate X11 desktop run passed 24 window scenarios and two GTK
library tests.

## OneDrive replacement during checkout, 22 December 2026

The [adapter test](../crates/cirrove-onedrive/src/upload/tests.rs)
`replacement_requires_a_matching_checkout_holder_before_writing`
initially observed a write after the metadata GET identified another
checkout holder. It now covers empty and nonempty replacements. Missing,
mixed and different holders, mismatched user and file tenants, and a
holder on a published document stop before the write. A matching holder
and a published control reach a simulated 412, preserving conflict handling.
`replacement_rechecks_access_before_resumed_bytes_and_final_commit`
also checks checkout before a resumed range and a Personal, Business
or document library commit.

In the [worker test](../crates/cirrove-service/tests/transfers.rs)
`onedrive_checkout_after_session_creation_keeps_export_across_resume`
a linked file became checked out after session creation. The original
worker attempted a range and entered verification when the fixture
refused the unexpected request. The corrected worker marks the transfer
failed, retains the session and leaves the edit available for export
after the journal reopens. The exported bytes match the original edit.
The worker stays idle until an explicit retry. The first retry encounters
the same checkout. The next retry sees an ordinary file again, sends
the missing range and obtains a simulated commit receipt.

All 122 OneDrive adapter tests and ten OneDrive transfer tests passed
locally. The full `scripts/check.sh` run also passed, including kernel
mounts. Desktop display checks are separate. The checkout tests use
synthetic provider responses. They do not prove live checkout behavior or establish all effective rights before a local save.

## OneDrive folder tenant and mount changes, 22 December 2026

Two [loopback tests](../crates/cirrove-service/src/engine/onedrive_scope.rs)
reproduced a direct Write result despite a different SharePoint tenant
on a destination folder and an unversioned file.
`destination_role_requires_the_same_current_folder_location` now
accepts a matching tenant and rejects the conflicting one.
`role_only_items_require_current_location_without_becoming_deletion_targets`
also rejects a null tenant on a package. These checks use the existing
final metadata request. An omitted tenant still leaves the comparison
unavailable. The tests do not establish guest permissions.

`child_mount_hides_the_original_folder_during_a_role_inquiry` added a
nested account during permission lookup. The service originally returned
a role on the hidden folder. It now refuses the result and withholds the
folder scope. `withdrawn_mount_stops_a_checked_delete_after_the_final_metadata_read`
changed the mount status while the final metadata response was pending.
Before the correction the synthetic writer received one deletion. After
the correction the unchanged control gets one request and the withdrawn
mount gets none. All 46 selected manager and OneDrive scope tests passed.
The subsequent full `scripts/check.sh` run passed, including the kernel
mount suite. Desktop display scenarios are separate.
These tests change local status in memory. They do not measure detection
latency for actual mount changes or cover events after provider handoff.

## OneDrive file tenant and checked reads, 22 December 2026

A [synthetic service](../crates/cirrove-service/src/engine/onedrive_scope.rs)
reported a direct Write grant without a user tenant and a different
SharePoint tenant on the same versioned file. Before the fix,
`versioned_file_role_checks_the_reported_sharepoint_tenant` accepted
the inquiry and `changed_source_location_stops_dispatch_even_with_the_same_version`
reached the simulated deletion provider. Both now refuse a different,
null, malformed or all-zero file tenant. A matching tenant still allows
a prompt and does not appear in the serialized reply. Existing fixtures
also cover omitted tenant information. This comparison uses the final
file metadata GET at inquiry and again at dispatch.

The [adapter test](../crates/cirrove-onedrive/src/lib.rs)
`checked_range_requires_an_ordinary_accessible_file_on_both_sides`
reproduced a byte range returned despite an initial `file: false`.
That case now stops before content transfer. A malformed file field,
a package or a shortcut in the second response prevents returning the
range even with the same size, ETag and content tag. A 403 after transfer
already returned a permission error and remains a separate control.

All 121 adapter tests and 36 OneDrive scope tests passed locally.
The subsequent full `scripts/check.sh` run passed, including the kernel
mount suite. This run excludes desktop display scenarios.
These loopback trials do not establish guest permissions, live revocation,
invalidation of existing disk blocks or immediate detection during a
conditional read session.

## Offline menus and account changes, 22 December 2026

The [Files tests](../scripts/test-nautilus-extension.py) reproduced a
request after a label changed hands. All 48 tests passed with Nautilus
introspection, including simulated pin and release for five providers.
The [Dolphin check](../scripts/check-dolphin.sh) reproduced a label-only
request and actions on ambiguous selections. Both tests passed twice
with the loaded KF6 plugin and a local test socket. The action test
covers ten requests across five providers and 23 invalid selections.

The Folio and Strata protocol tests use synthetic status and path
responses. They reproduced label-only requests and now check the
identity returned at activation. No live GUI run was performed for
these changes. The account could have changed since menu opening.

The [manager test](../crates/cirrove-service/src/manager.rs)
`pin_after_a_confirmed_move_fetches_the_current_remote_revision`
first accepted a withdrawn mount, then a path covered by a new child
mount. Both actions now refuse those selections, a recovery mount,
changed root or mount path and duplicate account IDs. A matching
release succeeds offline without another provider lookup. The test
calls the control handler directly. These checks cover mount identity,
not replacement of a file at the same path or concurrent live accounts.

The first full run stopped in the CLI parity check because it could
not identify the new menu verbs. The check now reads production plugin
sources separately from test code and verifies both menus use the
mount-bound variants of CLI pin and unpin. All five parity cases and
the complete repeat of `scripts/check.sh` passed, including kernel
mounts. A separate isolated X11 run passed 24 window scenarios and
two GTK library tests. No installed service was changed.

## Selected mount for offline files, 22 December 2026

The [window test](../crates/cirrove-desktop/tests/window.rs)
`the_window_shows_what_is_kept_offline_and_can_release_it` originally
saw a label-only pin request. With the new verb, two simulated accounts
send the same relative path with their respective labels, account IDs,
providers, drive IDs, roots and mount paths. Both receive the expected
pin. This X11 test calls the selection handler with synthetic paths.
It does not drive the native file chooser.

The [manager test](../crates/cirrove-service/src/manager.rs)
`pin_after_a_confirmed_move_fetches_the_current_remote_revision`
checks eight mismatched or invalid selections. None reserves space
or reaches the provider. A matching selection fetches the latest
revision through the writable view. The existing CLI route reuses
the same cached content offline. The test uses the control handler
directly. The window uses a simulated socket service.

The ambiguous-account test reproduced a suggestion to pass `--label`
to a command taking a positional label. The [CLI test](../crates/cirrove-service/tests/cli_help.rs)
`pin_help_explains_the_drive_boundary` reproduced missing guidance on
linked libraries. Both tests now pass.

The full `scripts/check.sh` run including kernel mounts passed after
the engine isolation changes. After the subsequent desktop and service
protocol update, `scripts/check.sh --fast` passed, all four CLI help
tests passed, and `cargo test --workspace --lib --locked` reported
1,340 passed and 33 ignored. A separate isolated X11 run passed 24
window scenarios and two desktop library tests. The kernel suite
preceded the new desktop request.

## OneDrive account isolation across offline restarts, 22 December 2026

Two [service tests](../crates/cirrove-service/src/engine/onedrive_scope.rs)
failed before the change. `cached_views_refuse_misplaced_account_and_provider_rows`
read a foreign row through the internal cached status lookup.
`offline_registry_rejects_foreign_reservations_and_releases` could
record a pin for another account in the local registry. These cases
inject a mismatched scope directly. They do not demonstrate a way to
supply that scope through a client.

The engine now checks ownership on cached lookups, subtree planning,
path status, recovery names, pin reservation, materialisation and release.
The tests also exercise a different provider under the same account.
A foreign pin inserted directly into the store is omitted from status
and preserved on disk. Existing reservations still count toward the
store budget. No repair or deletion of old rows is attempted.

`simultaneous_accounts_keep_same_path_bytes_pins_and_roles_separate_after_reopen`
runs two Graph fixtures against the same state root. Both return the same
path, drive ID, item ID, ETag, size and permission listing. Each returns
different bytes. The two signed-in user IDs in the fixture select Read
and Write respectively. Both connections are read-only. Only the first
file is pinned. After both servers stop, each engine reopens while the
other reads cached data. Both retain their respective bytes and pin state.
Releasing the first pin leaves both cached versions readable. All 35
OneDrive scope tests passed. No live sign-in, reauthentication or kernel
mount was involved in this two-account scenario.

## OneDrive inconsistent checkout metadata, 22 December 2026

Before the fix, `inconsistent_checkout_stops_confirmation` returned a
role and `changed_source_location_stops_dispatch_even_with_the_same_version`
reached the simulated deletion provider when a checkout holder was
present without a level. The [service fixtures](../crates/cirrove-service/src/engine/onedrive_scope.rs)
originally rejected a non-null holder paired with an absent, published
or unrecognized level at both checks. A published document with an
explicit null holder still reports Published. An explicit checkout
prevents deletion even if the holder is absent.

The [24 December comparison](benchmarks/microsoft-checkout-2026-12-24.md)
identified a real recipient view that needs a specific diagnosis.
A published ordinary file with a checkout user UUID now reports a
hold and withholds the deletion target. Other inconsistent cases still
stop the inquiry. The adapter compares holder information in memory.
No holder identity goes into the reply or the index.

## OneDrive group batches, 22 December 2026

Before the change both lookup paths skipped membership for 21 groups.
The single-batch fixture also returned Owner for a response carrying
a continuation. The [loopback tests](../crates/cirrove-onedrive/src/group_tests.rs)
now require the exact candidate IDs per request at 20, 21 and 100
groups. The strongest role comes from the last batch in the latter
two cases. Above 100 groups no membership request is sent. A missing
result, continuation, duplicate or ID from another batch invalidates
the group role.

`combined_lookup_keeps_direct_read_and_discards_partial_group_results`
confirms a first-batch Write after a single token refresh. A successful
empty second batch preserves Write. A second-batch 401, 403, 429 or 503
returns an error from the membership lookup. Direct Read remains
available at the adapter. Throttling can still prevent the service from
validating the final location. The 120 adapter tests passed. These
fixtures cannot establish live tenant rights or a single snapshot
across requests.

## Account keyboard traversal and verification, 22 December 2026

All 54 service transfer tests and the complete `scripts/check.sh` run
passed after the OneDrive recovery and membership changes. After adding
the optional [account action trial](benchmarks/desktop-account-keys-2026-12-22.json),
both control and both expanded keyboard runs passed. The separate
isolated display suite passed all 24 window scenarios and two library
tests. Physical input and independent visual review remain open.

## OneDrive replacement recovery and group membership, 22 December 2026

Before the fix, `onedrive_lost_session_retains_original_replacement_target`
returned Pending for a moved file after a denied range, restart, denied
inspection and missing session. With the fix, moving or renaming the
file with the same item ID and ETag yields Conflict. The test reopens
the journal and exports the original edit. It also covers a move between
reconciliation and opening a second session. The unchanged control
uploads the edit to the new session and receives the new version.
`expired_replacement_retains_location_but_never_reuses_transport` covers
local expiry, incomplete and malformed checkpoints, missing credentials
and an uncertain inspection.

Before the group lookup fix,
`membership_refreshes_once_only_after_unauthorized` missed the expected
second query. A 401 now permits one token refresh and the same membership
query. A second 401 stops. A 403, 429 or 503 gets no retry. A shared
retry interval can still prevent the final location check and leave
the combined inquiry unavailable. All 118 OneDrive library tests passed.
These loopback fixtures establish neither live rights nor revocation.

## Verification after the combined role changes, 22 December 2026

The repeat of `scripts/check.sh` passed, including the kernel mount
groups, script tests, acceptance ledger and workspace documentation.
The initial capacity failure is recorded below. A separate network-isolated
Xvfb session with Openbox and a private D-Bus ran the matching test
binaries against synthetic data. All 24 window scenarios passed, as did
the native import filter and same-name drive selection tests. These runs
leave independent visual review and live Microsoft trials open.

## Cached navigation during changes, 22 December 2026

The [local FUSE test](benchmarks/namespace-navigation-retest-2026-12-22.json)
took 618.75 ms in the third round of the capacity suite, over the 500 ms
limit for cached navigation during changes. Three isolated runs of the
same binary passed with maxima of 29.21–46.03 ms (spread 16.82 ms).
All twelve capacity tests passed after rebuilding. The cause of the
initial delay remains unknown. The live M1 trial measured first visits
during indexing and competing downloads separately.

The timer includes the tree update, cached lookups and waiting for the changed inode.

## OneDrive combined role inquiry, 22 December 2026

The [service fixture](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`role_comparison_never_combines_two_permission_listings` changes the
grants between successive permission listings. The first gives the
user Write and the group Read. The second removes the direct grant
and gives the group Write. The original inquiry reported Write for
both. It now makes one listing and one membership request and returns
direct Write and group Read. A separate file fixture confirms that
group Write cannot enable a deletion prompt.

The [adapter fixture](../crates/cirrove-onedrive/src/lib.rs)
`group_candidates_cannot_hide_a_later_direct_grant_or_start_early`
places a direct Read on page two after 0, 1, 20, 21, 100 or 101 groups.
Read survives every case. The original limit was 20. With the new
batch limit, only 0 and 101 suppress the pending membership check. Cancelling it before its first poll sends no request.
The service fixture
`deferred_group_lookup_has_its_own_timeout_without_a_service_budget`
stalls the tenant response and advances the test clock. The deferred
lookup previously remained pending after nine seconds. It now shares
the standalone eight-second limit. The [membership test](../crates/cirrove-onedrive/src/group_tests.rs)
`membership_respects_cooldown_started_during_token_refresh` previously
observed an extra request. The adapter now checks the shared retry
interval again after token acquisition and stops before the POST.
These synthetic checks cannot establish a consistent snapshot across
pages or verify real tenant membership and effective rights.

## Activity list keyboard traversal, 22 December 2026

The [X11 trial](benchmarks/desktop-activity-keys-2026-12-22.json)
passed twice with GTK focus movement and twice with simulated X11
keys. The [review notes](desktop-visual-review-2026-12-22.md#what-remains-to-check)
describe the route, text measurements and outstanding physical checks.

## OneDrive dispatch and shared retry intervals, 22 December 2026

The [manager test](../crates/cirrove-service/src/manager/write_budget.rs)
`configured_onedrive_shares_one_adapter_per_engine_across_writer_reopens`
initially found separate read and write adapters. It now checks the
same allocation for the reader and two successive write contexts on
each of two synthetic accounts. The accounts use different adapters.
The test constructs configured providers without starting them, opening
a cloud session or mounting a filesystem. Separate controls cover a
read-only account, an absent write factory and injected providers.

The [adapter tests](../crates/cirrove-onedrive/src/upload/tests.rs) use a
local HTTP endpoint. Before the changes a move and a metadata query
missed an account retry interval that began during token acquisition.
The same check now covers file recycling, an empty replacement and upload
session creation. When the interval begins during the last metadata
response, a resumed range and the final replacement commit return
Throttled. The commit cases include Personal, Business and document
library fixtures. These tests do not establish live write rights.

In `permanent_delete_deadline_covers_token_wait_and_retry_but_not_the_reply`
the server originally saw a POST after the deadline. The test supplies
a 400 ms dispatch window. A delayed first credential now yields zero
requests. A delayed refresh after a 401 yields only the original request.
A control sends one request in time and receives a successful 204 after
the deadline. The [engine test](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`permanent_delete_checks_the_current_role_even_after_a_write_grant`
checks that the adapter receives the original deadline unchanged.
A separate fixture got an uncertain result on 429 and 503. The next
metadata call previously missed the retry interval and now reports
Throttled. No live deletion was attempted.

The complete `scripts/check.sh` run passed. The local kernel tests
included recovery after a disconnected mount and remounting enabled
drives with injected providers. The matching desktop binaries passed
24 window scenarios and two individual dialog tests on isolated X11.
Neither exercise verifies Microsoft account isolation on real mounts.

## OneDrive item type checks, 22 December 2026

The [service tests](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`changed_source_location_invalidates_role_even_with_the_same_version`
and `changed_source_location_stops_dispatch_even_with_the_same_version`
supplied a matching ID, parent, name and ETag, but a boolean `file`
field. The first run returned a role and the simulated deletion provider
received a request. The direct lookup now rejects that response before
returning the role or dispatching deletion. The stored node stays unchanged.

Four [adapter tests](../crates/cirrove-onedrive/src/upload/tests.rs) also
failed before the type check. An array or boolean in the folder field now
causes a conflict during creation or move checks. A boolean in the file
field stops a resumed replacement at the range or commit check. A string
in that field invalidates either observation during empty upload recovery.
An ordinary item requires exactly one file or folder object. The tests
accept empty objects and leave the separate shortcut, package and
tombstone handling in place. These malformed responses were synthetic.

After the item type and confirmation changes, `scripts/check.sh` passed
including all twelve kernel capacity tests. The matching desktop binaries
also passed the 24 window scenarios and two dialog tests on a private X11
display without network access.

## OneDrive expiry after confirmation, 22 December 2026

Three synthetic clients previously sent a checked deletion request to
a local test service after a reported direct role expired. The service
also checks the current grant. No test establishes a remote deletion.

- The [CLI tests](../crates/cirrove-service/tests/onedrive_delete_cli.rs)
  delay the mount status response by 500 ms for a role with 400 ms
  remaining. After an interactive yes, the listener receives no deletion.
  With `--yes`, a delayed status check after the first simulated success
  stops the second request and the CLI reports one removal.
- The [Files test](../scripts/test-nautilus-extension.py)
  advances the local clock to the second file's deadline at each status
  reply. The extension sends zero or one request according to which
  reply reaches the deadline. The control sends both.
- The [GTK test](../crates/cirrove-desktop/tests/window.rs)
  supplies an expired deadline to the confirmation dialog. Accepting
  it no longer sends the request. The control without a deadline
  still sends the checked linked file. All 24 window scenarios and both
  separate dialog tests passed under isolated Xvfb.

The selection uses the earliest reported direct deadline even if it
belongs to an earlier file. The deadline stays local. A missing deadline
does not guarantee the grant is current. Live permission testing remains open.

## OneDrive expiry across inquiries, 22 December 2026

A [loopback Graph inquiry](../crates/cirrove-service/src/engine/onedrive_scope.rs)
initially lost both deadlines before replying to the client. The
[move inquiry](../crates/cirrove-service/tests/onedrive_move_access_cli.rs)
displayed an expired source role after waiting for the destination.
The [deletion CLI](../crates/cirrove-service/tests/onedrive_delete_cli.rs)
still asked for confirmation after the status check outlasted the grant.
Both socket fixtures supply a 400 ms remaining lifetime and delay the
second response by 500 ms. They exercise client handling of a short
remaining lifetime independently of the service's 2.5 second filter.

The service now reports separate finite deadlines for the chosen direct
and group roles. A [membership test](../crates/cirrove-onedrive/src/group_tests.rs)
reverses the order of two confirmed groups. The longer Write grant wins
in both orders. An unconfirmed group and an unlimited Read do not extend
its deadline. The move inquiry stops before printing stale results
for either deadline. The CLI and [Files extension](../scripts/test-nautilus-extension.py)
check the earliest direct deadline before the deletion question. The
Files fixture also covers malformed deadlines, absent fields and
multiple files. Neither deadline goes into the checked deletion request.
The provider check before dispatch remains necessary for early revocation.
These are synthetic checks. Live expiration and revocation remain open.

## Integrated check follow-up, 22 December 2026

The workspace tests passed. In the subsequent kernel tests,
`real_keep_both_rescues_atomic_save_and_delays_temporary_cleanup`
timed out waiting five seconds for the synthetic provider to enter
the replacement upload. The preceding temporary file had reached
Uploaded and the rename had returned. All ten isolated reruns of
the same executable passed. The cause remains undetermined. The
timeout and assertions are unchanged.

After the additional early cancellation and cooldown checks below,
a full rerun of `scripts/check.sh` passed, including this kernel
case, the remaining writable tests, script tests, ledger and docs.
The [narrow GTK activity checks](desktop-visual-review-2026-12-22.md#extended-automated-coverage)
ran separately. This rerun does not explain the earlier timeout.

## OneDrive link recipient lists, 22 December 2026

A [synthetic direct grant](../crates/cirrove-onedrive/src/lib.rs)
with a matching user and a populated link recipient list initially
produced Owner instead of the separate Read grant. The
[group fixture](../crates/cirrove-onedrive/src/group_tests.rs)
also observed an unexpected membership request. The adapter now
requests both recipient fields and ignores ambiguous grants for
both inquiries. A separate direct Read with an empty list remains
eligible. The [service test](../crates/cirrove-service/src/engine/onedrive_scope.rs)
`direct_grants_respect_user_tenant_at_inquiry_and_dispatch` sees
only Read with mixed recipient records. It refuses both a permanent
deletion prompt and the final permission check. The tests omit the
link facet deliberately. They do not
establish that a tenant will return this combination or that the
user can exercise the permissions of a link.

## OneDrive interrupted creation, 22 December 2026

The [file worker](../crates/cirrove-service/tests/transfers.rs) and
[folder worker](../crates/cirrove-service/tests/mutations.rs) initially
recorded VerifyRequired on cancellation with only a destination GET
on the loopback server. This could trigger a search for a file that
Cirrove had never sent or require review of an unsent folder.

The tests hold the connection open and cancel the real worker while
it waits for a response. An interrupted GET now leaves a pending
operation. After the server receives the empty file PUT, the upload
session POST or the folder POST, cancellation still requires verification.
The file tests reopen the journal and compare the retained bytes. They
also advance the Tokio clock by 126 seconds with the socket open,
checking both sides of the dispatch boundary. These tests cover
cooperative interruption. A process crash cannot save a new observation
about dispatch. No real account or installed service participated.

The [adapter control](../crates/cirrove-onedrive/src/upload/tests.rs)
`shared_cooldown_before_create_differs_from_throttled_write_response`
simulates another request starting a cooldown during the folder read.
An empty file initially missed that throttle. The adapter now checks
the shared cooldown again before sending a create. For all three
operations a cooldown before dispatch leaves only a GET in the trace.
A 429 returned by the write itself never supplies evidence that the
request was unsent.

In two further worker tests, cancellation after a journal claim or
folder preparation initially requested verification even though the
worker had never polled the creation future. Both now preserve Pending.
A separate adapter test sets a cooldown during authentication refresh
after a 401. The adapter initially attempted another PUT. It now honors
the cooldown and retains uncertainty about the dispatched operation.

## OneDrive trash destinations, 22 December 2026

The [CLI test](../crates/cirrove-service/tests/onedrive_move_access_cli.rs)
`move_inquiry_checks_both_ends_and_rejects_reassigned_accounts` first
missed the warning for `.Trash`. With two simulated Write roles, the
inquiry now reports the local move restriction for `.Trash` and
`.Trash-1000/files`. The mount root, `docs/.Trash-1000` and
`.Trash-letters` do not trigger it. This checks the command against
synthetic service replies. It performs no move and establishes no
OneDrive grant.

## OneDrive unsent file creation, 22 December 2026

The [transfer test](../crates/cirrove-service/tests/transfers.rs)
`onedrive_unsent_create_never_adopts_an_identical_file_after_restart`
first reported Uploaded for an unrelated empty file after the initial
parent read failed. No create had reached the server. With the fix,
a 403 or 404 survives journal restart as a failed attempt. Explicit
retry reads the folder again and requests creation with conflict
handling set to fail. A 409 leaves the local bytes available for
export and the journal has no remote receipt. A 500 on the first
read delays the next attempt.

The [adapter throttling test](../crates/cirrove-onedrive/src/upload/tests.rs)
first observed an ordinary throttling error on a new file during an
existing cooldown. That error would have triggered verification despite
no write. Both empty and nonempty creates now report that dispatch never
started. A replacement still returns the ordinary throttling error.
The range request that triggered the cooldown remains distinct from
these later attempts.

In the control, the server accepts the retried PUT but drops its reply.
The worker requires verification and reads the file by path and ID
without sending another PUT. These loopback tests cannot establish
who created an identical file after an ambiguous response or confirm
real account permissions.

## OneDrive creation under a restricted parent, 22 December 2026

The [adapter tests](../crates/cirrove-onedrive/src/upload/tests.rs)
initially saw a folder POST and a resumed range PUT before any parent
check. New folders, empty files and session uploads now first read
the parent in the selected drive. The loopback server tests 403, 404,
a different folder or drive, a file, a shortcut, a package and a deleted
item. A resumed range checks the linked parent without listing the root.
A successful two-fragment upload checks the folder before opening the
session and again before each fragment.

In the [worker fixture](../crates/cirrove-service/tests/mutations.rs),
an explicit retry after a refused parent read initially became NeedsReview
even though no POST had been sent. The journal now distinguishes that
case across restart. The worker remains idle until an explicit retry,
then checks the folder again. A successful POST completes the operation.
Losing the response instead requires review on retry. A separate 500
during the parent read leaves the operation pending with a delay.
These are synthetic checks. Live write-only shares and the latency of
the extra metadata reads remain unverified.

## OneDrive folder changes after refusal, 22 December 2026

The [journal and worker tests](../crates/cirrove-service/tests/mutations.rs)
use a loopback Graph server. It first rejects a move or an observed-empty
folder removal with 403. Reopening the journal causes no automatic replay.
The first explicit retry encounters a second 403 during verification.
On the next retry, the server reports the same ID and ETag. Before the
fix, a notebook at the requested destination was marked Applied.

A package at either the old or the new location now yields Conflict.
An ordinary folder still at its original location leaves the change
Pending for a conditional attempt. Seeing the same ordinary folder
at the requested destination completes the move without another PATCH.
Neither a refused removal nor a change of folder type proves deletion.

The [adapter tests](../crates/cirrove-onedrive/src/upload/tests.rs) also
reproduced acceptance of a package in creation and move responses and
acceptance of an item without its drive ID during reconciliation.
A package or a simultaneous file and folder response now leaves the
write outcome uncertain. Missing drive evidence on a later read requires
review. The run covered 106 adapter tests, 23 mutation tests and 48 transfer
tests. These are synthetic observations only.

## OneDrive refused session writes, 22 December 2026

The [transfer worker tests](../crates/cirrove-service/tests/transfers.rs)
`onedrive_readable_file_with_refused_range_waits_for_explicit_retry` and
`onedrive_readable_file_with_refused_commit_waits_for_explicit_retry`
initially produced VerifyRequired after HTTP 403. The linked file remained
readable. The server denied either the fragment PUT or the document
library's final POST. Both cases now produce Failed and access denied.
After reopening the journal, the worker finds no automatic work and the
export matches the original local edit byte for byte.

The first explicit retry gets 403 during session inspection. The worker
keeps the edit and stops again. On the second explicit retry the loopback
server reports the missing range or a fully staged session. The former
receives the range again. The latter proceeds to commit without another
fragment. Both record the simulated v2 receipt. The [adapter test](../crates/cirrove-onedrive/src/upload/tests.rs)
`session_inspection_distinguishes_forbidden_from_missing` separately
checks the 401, 403, 404 and 410 responses. These fixtures simulate
refusal and recovery. They cannot identify the cause of a live denial
or prove that a real session remains usable after access changes.

## OneDrive replacement session access, 22 December 2026

Before correction the [loopback adapter](../crates/cirrove-onedrive/src/upload/tests.rs)
sent a resumed range and, in a separate Personal case, a final PUT
without first checking current item access. The revised tests exercise
a resumed range and Personal, Business and document library commits.
A 403 or 404, changed ETag, rename, move, changed or absent drive ID
or package conversion stops the request. Unchanged targets still reach
conditional commit. A simulated 412 still produces a conflict.

The [worker test](../crates/cirrove-service/tests/transfers.rs) opens
a session on a linked drive, then denies the item read before the first
fragment. The real journal reopens without automatic replay. On two
explicit retries the session still requests bytes but the item reads
return 403 and 404. The worker sends no file data and exports the same
local edit before and after the retries.

Each replacement fragment now costs one additional Graph read, plus
one at commit. Live latency and throttling remain unmeasured. Changes
after the last read can still race the request. Read access cannot
establish write access, and already staged bytes are outside this check.
These synthetic results do not establish live revocation or conditional
commit behavior.

## OneDrive move and recycle checks, 22 December 2026

The loopback [adapter tests](../crates/cirrove-onedrive/src/upload/tests.rs)
first reproduced a PATCH as the first request, an unverified destination
and failure to reject a renamed source with an unchanged ETag before
recycling. The revised worker checks current source metadata before
rename, move and ordinary removal, plus the receiving folder for a move
between folders. A 403 at either read now stops dispatch. Another fixture
allows both reads and returns 403 at PATCH. The adapter reports that
refusal. A same-folder rename needs only one metadata read. A lost
PATCH response still requires reconciliation by identity and location.

An empty first children page with a continuation also failed the initial
folder test. It now produces a conflict, as does a listed child. Only a
complete empty page in this fixture reaches conditional DELETE. A child
added after the check can still race removal. No real account was used.
These tests cover dispatch after local queueing. They do not prove
effective write rights when a user selects an action.

After these changes, 101 OneDrive adapter tests, 29 service OneDrive
tests, 21 mutation tests, four file manager documentation tests and
seven ledger tests passed. The mutation suite skips its subprocess
entry point in the normal test list. Formatting and adapter Clippy
passed. The full workspace run below predates these adapter changes.

## OneDrive linked packages, 22 December 2026

Before correction, a file with a direct Write grant and a stable version
inside a linked package reached the simulated deletion provider. In
`retargeted_shortcut_invalidates_item_inquiry_and_confirmed_delete`, the
loopback Graph server now supplies metadata for the traversed folder
in the linked drive. Both an existing package and an ordinary folder
changing to a package stop the inquiry and dispatch. A stable ordinary
folder still permits one simulated deletion. The writable overlay test
`writable_mount_keeps_shared_folder_role_separate_from_source_file`
also expects a fresh target folder lookup before the alias check.

The Files fixture reproduced misleading role messages for an earlier
development service and a connection restart between selected files.
It now checks for update and reselection guidance respectively. GTK uses
the same update message. These are local checks only.

The full `scripts/check.sh` run passed. Rust reported 2,566 passing test
executions across configurations, including 104 in the kernel mount phase.
The Python suites reported 164 passing tests. Counts include repeated
coverage across builds. The separate isolated X11 window run passed
`permanent_delete_rechecks_capability_before_sending_a_request` with
23 other window scenarios filtered out. It exercised the confirmation
callback, not the appearance of the update notice.

Seven ledger tests passed, including separation of independent reviews
from live-account requirements and exclusion of completed work from the
open counts. The release decisions and the 68 accepted criteria are unchanged.

## OneDrive confirmation across an engine restart, 22 December 2026

A local Graph fixture restarted the account engine with the same account,
drive, indexed file, name and version. Before correction a confirmation
from the first engine reached the simulated mutation provider. The new
engine refused it and accepted exactly one freshly checked selection.
The check compares engine IDs in addition to the file identity. It does
not replace role, retention or metadata checks.

The Files fixture initially combined replies from different connections.
The revised Files and CLI tests reject that selection before confirmation,
including the CLI's `--yes` case. A separate isolated GTK test verified
that the request carries the original engine ID through the dialog.
No cloud file was deleted and the installed service was not restarted.

## OneDrive connection changes during inquiry, 22 December 2026

A synthetic Unix socket initially let the CLI compare identical account,
drive, shortcut route and write mode across two different engine instances.
A separate loopback test removed the connection from the manager's status
during a permission request. The service initially returned the direct role.
Both cases now refuse the result. Restarting a local engine against the
same saved account and index produced a different comparison ID while
the root scope and role stayed equal. The CLI warns when both replies
lack IDs and refuses a mixed pair. No comparison ID appears in the CLI
output in the socket test.

All 28 OneDrive service scope tests and 11 move and deletion CLI tests
passed. Workspace formatting and all-target Clippy passed. These checks
used synthetic connections and do not establish live account isolation.

## Group inquiry timing and location, 22 December 2026

A local Graph server renamed a file during the tenant lookup and refused
that lookup. The service initially returned the previous direct role.
After moving the location check after group diagnosis, the same sequence
refused the inquiry. A second run held the directory response open and
kept the file unchanged. The service returned direct Write and group
Unknown within the inquiry deadline. The requests remain separate
observations and a later change is still possible.

The adapter initially reported Owner for a grant expiring in 30 seconds
when the test required validity for a minute. It now reports the remaining
Read grant and skips membership lookup entirely when only that temporary
grant exists. The longer test interval avoids a sleep. The service uses
its existing 2.5-second grant window for both roles.

The targeted run passed 13 core, 96 OneDrive, 26 service scope and 11 CLI
tests. Workspace formatting and all-target Clippy passed. These synthetic
observations do not establish group access on a Microsoft tenant.

## OneDrive roles without a usable file version, 22 December 2026

A loopback Graph test reproduced a Write role at the old name after an
unversioned file was renamed. The updated service checks fresh metadata
even when the selection cannot supply a deletion target. Ten cases
covered renames, moves, drive and type mismatches, HTTP 403 and 404,
a package becoming an ordinary folder and unchanged controls.
A separate read-only test observed a new version and then lost access
to the item. The indexed node and completed cursor stayed unchanged.

All 25 OneDrive service scope tests and 11 deletion and move CLI tests
passed, along with workspace formatting and service Clippy. These tests
did not use a Microsoft account or establish effective permissions.

## OneDrive retention details and local confirmation, 22 December 2026

A loopback Graph test initially received no record lock in the service
reply. Five CLI scenarios also failed on the missing diagnostics. The
updated service reports the record lock and metadata restriction from
the same policy response. A synthetic metadata prohibition alone left
the deletion flag unknown. The CLI showed unknown for the new fields
when the simulated service omitted them. It reported the local prompt
as unavailable for a read-only mount, a selected file shortcut, a
checked-out document or a direct Read grant with group Write.

The targeted run passed 13 core, 95 OneDrive, 23 service scope and 11
CLI tests, plus 42 Files, six ledger and four file-manager documentation
tests. Workspace formatting and all-target Clippy passed. The integrated
run below predates these changes. No actual provider operation or
independent policy review formed part of this follow-up.

## OneDrive inheritance and retention, 22 December 2026

After the integrated run below, two local tests reproduced a missing
inheritance marker when the origin and file shared an item ID across
different drives. A third reproduced deletion eligibility for a Write
grant when the saved tenant ID was empty. The corrected service keeps
the Write role visible but withholds the target and refuses an already
confirmed selection for missing, malformed and all-zero tenant IDs.
A synthetic Personal account with the same role reaches the mutation
recorder once. These observations concern the local decision only.

The follow-up passed 95 OneDrive adapter tests, 23 service tests in
`engine::onedrive_scope`, four deletion CLI tests and seven move and
access CLI tests. Workspace formatting and all-target Clippy for the
adapter and service passed. No live inheritance or policy trial ran.

## OneDrive selection across confirmation, 22 December 2026

A local CLI socket reproduced a confirmation after the selected drive
changed. The Files extension also accepted a changed root and dispatched
with stale cached status. A simulated desktop service received a request
after the mount path changed while the GTK question was open. After the
corrections, the [CLI](../crates/cirrove-service/tests/onedrive_delete_cli.rs)
and [Files](../scripts/test-nautilus-extension.py) tests refused the changed
selection. They also stopped a duplicate file reached through two paths,
including two different revisions. Equal item IDs on separate drives
remained distinct.

Two additional Files cases reproduced a confirmation and a simulated
deletion request for a path hidden by a newly mounted child account.
The extension checks which mount owns each selected path in both cached
and refreshed status before prompting and before each request. Both
cases now stop. This check is local to Files and cannot detect a change
after the last status response.

The [window test](../crates/cirrove-desktop/tests/window.rs) changed the
path and root separately with the question open. Only the unchanged
connection dispatched a request for the linked file. All 24 scenarios
and the two standalone GTK checks passed under isolated X11 both at
normal size and with 150% GTK text and high contrast. These checks used
the workspace test executables and simulated services. Independent visual
review remains open.

The initial integrated run failed a deletion test whose positive control
used a generic provider. The same test failed in isolation. Its
[replacement](../crates/cirrove-service/src/engine/onedrive_scope.rs)
uses a local Graph delta, Write grant, retention lookup and version check.
It rejects changes to the account, provider, drive, item, path and indexed
version. The mutation recorder receives exactly one unchanged file at v1.
No provider account or installed service participated in these tests.

The subsequent full `scripts/check.sh` run exited 0 on the uncommitted
tree based on `52503d4144843879b5f1641b08ff43f0a83edc26`. The workspace
and feature groups reported 2,454 passes across 87 invocations. The six
kernel groups reported 24, 4, 1, 12, 6 and 56 passes (103 total, excluding
one nested result). These are execution counts. The script tests, ledger
and documentation build passed. The SHA-256 digest of the checksum list
for sorted tracked and non-ignored untracked paths under `crates`, `scripts`,
`packaging`, `Cargo.toml` and `Cargo.lock` was
`37bbf157b43749a67fa93f0127a1cf379334873c6be680eaa9a4a361d4500210`
during the workspace tests and again during the documentation build.

## Integrated development check and diagnostic follow-up, 22 December 2026

The full local `scripts/check.sh` run on the uncommitted tree based on
`52503d4144843879b5f1641b08ff43f0a83edc26` exited 0. The workspace and
feature groups reported 2,436 passes in 87 invocations. Six kernel mount
groups passed 24, 4, 1, 12, 6 and 56 tests respectively, totalling 103
after excluding a nested child result. These are execution counts.
The script checks included 41 Files tests with introspection required,
10 RPM inventory tests and two Dolphin tests. The SHA-256 digest of the
sorted tracked and non-ignored untracked checksum list under `crates`,
`scripts`, `packaging`, `Cargo.toml` and `Cargo.lock` was
`0fd6937024588fcf4ff55f6fc309399bac11825486286d1bbfb09b58691b2534`
before and after the run. The ledger passed after refreshing 56 line
references. No acceptance decisions changed. The 24 window scenarios,
import chooser and library selection were checked separately under
[isolated X11](desktop-visual-review-2026-12-22.md).

After that run, a synthetic Unix socket supplied status to the local
`cirrove diagnose --stdout` with no system commands on its search path.
Before correction the report included a relative pin path and a job
filename. After correction both were absent while the connection label,
resident bytes and job file count remained. The new
`bundle_masks_pin_paths_job_names_and_nested_receipts` regression also
failed before correction and passed afterwards. The follow-up included
nine diagnostic tests, three CLI help tests, workspace formatting and
service Clippy with all targets. The full run above predates this fix.
No live accounts, production logs or installed packages were used for
the diagnostic check. An independent packaged walkthrough remains open.

## Move comparison during checkout, 22 December 2026

The original CLI stopped before querying the destination when checkout
suppressed the deletion target. The service test reproduced the missing
source location. A separate path and scope now support the comparison
without an item ID or version. The CLI test covers a linked destination,
group roles, a stale path and a reassigned account. The earlier service
response still stops the comparison. All 17 scope tests, six deletion
tests and eight CLI tests passed. This is a local diagnostic check only.


## OneDrive publication status, 22 December 2026

Before the change a synthetic checkout with a direct Write role qualified
for confirmation. The CLI did not report the status and Files accepted
a checked-out item with a target. The updated loopback test checks the
selected metadata fields, omission of the holder's identity, suppression
of the target and refusal before a simulated deletion. Separate cases
cover published, missing and unfamiliar states and a checkout without
a named holder.

Targeted runs passed 13 core and 92 OneDrive library tests, 17 service
scope tests, six deletion tests, seven CLI tests, 41 Files tests with
introspection required and four translation tests. Formatting and Clippy
passed for the affected code. The full workspace and X11 runs below
preceded this change. Live publication checks remain open.


## OneDrive source location and integrated checks, 22 December 2026

Both `changed_source_location` tests failed before the change. The service
returned a role for an old path and passed the file to the simulated deletion
provider. The loopback tests hold the ID and ETag fixed while changing the
name or immediate parent or omitting the previously known parent. They cover
Read and Write inquiries on both mount modes, unchanged indexed metadata
and refusal before dispatch. They do not establish which changes affect
an ETag in a real tenant.

The full local `scripts/check.sh` run on the uncommitted tree based on
`52503d4144843879b5f1641b08ff43f0a83edc26` exited 0. The workspace and
feature tests reported 2,427 passes in 87 invocations. Six FUSE groups
added 103 passes after excluding a nested child result. These are execution
counts. The run included the pin identity, shortcut and source location
changes, all 40 Files tests and both Dolphin tests. The SHA-256 digest of
the sorted tracked and non-ignored untracked file checksum list under
`crates`, `scripts`, `packaging` and the root Cargo manifest and lockfile was
`343e43064b3498fca79856ec5085990a3644af8560138c309e3914aa9ffa72ba`
before and after the run.

Separately, the same build passed all 24 window scenarios and the native
import chooser test with an isolated X11 display, local session bus and
synthetic accounts. This normal-contrast run does not satisfy the independent
visual review. No live Microsoft trial, installation or release took place.

## Selected shortcut versus a linked parent, 22 December 2026

A simulated direct Write grant previously qualified a selected file shortcut
for the deletion prompt. The writable filesystem test now checks the
absence of a checked target and refusal of a direct dispatch. The
retargeting test now uses a file under a linked directory and includes
an unchanged route as a positive control for both inquiry and dispatch.
Only the simulated mutation provider receives the control call.
Two CLI tests reproduced missing diagnostics for selected links, distinct
routes to the same drive and a read-only mount. Both passed after the change.
All 40 Files tests passed with Nautilus introspection enabled, including
refusal of a shortcut marked as having a checked deletion target.

## OneDrive shortcut identity during access checks, 22 December 2026

Before the fix, `retargeted_shortcut_invalidates_item_inquiry_and_confirmed_delete`
reached the simulated deletion provider for the old target. The target still
had Write and the same ETag. Only the shortcut's destination drive changed.
The fixed service rejects both the inquiry and the operation. The writable
filesystem test also covers a 403 on an intermediate shortcut after the
target file passed its role, policy and version checks. All 12 tests in
`engine::onedrive_scope` passed against loopback responses. The filesystem
test uses the writable overlay and journal without a kernel mount.
No live Microsoft permission change was exercised.

## Offline selection across drives, 22 December 2026

Before the change an ambiguous item ID removed both test reservations and
a linked file named by the primary root ID produced an empty path. Both CLI
tests also failed. After the change 26 pin tests, four path tests and both
CLI tests passed. The managed socket test
`a_pin_from_the_command_line_reaches_the_daemon_and_keeps_the_bytes`
checks the registry immediately after CLI release and waits for the periodic
account snapshot separately. The isolated GTK tests
`the_window_shows_what_is_kept_offline_and_can_release_it` and
`a_fetch_in_flight_shows_its_progress_and_can_be_stopped` passed.
These targeted tests use synthetic data. The full run below predates this
change. Microsoft access revocation remains unverified.

## OneDrive development tree check, 22 December 2026

The full `scripts/check.sh` run after the group and retention changes
exited 0. It recorded 2,417 workspace and feature passes across 86
invocations and another 103 passes in six kernel groups. The scope tests
included an owner with a deletion prohibition, a changed policy before
dispatch, an unavailable policy and separate group evidence. The 40
Files tests and four translation tests passed. The source inventory
digest before and after the run was
`872e8558fe1ab3517dcf81d3a5212c521823acdf0770efabf6cfc4e7e933dcd9`.
The methods and exclusions below apply. The label endpoint still needs a
[live trial](onedrive-live-validation.md#effective-permissions) with the
existing Microsoft grants.

### Before retention checks

A second full local run of `scripts/check.sh` on the same base exited 0
with 2,402 workspace and feature passes across 86 invocations and 103
additional kernel passes across six groups. It included the inherited
grant checks and all 40 Files tests. The ledger validator changed before
the script phase and all six ledger tests passed. The post-run source
inventory digest was
`abba2d8fb8b0dbac035b5a802ef1958bbad092c3b768206d6684f3781cbb1fdb`.
This run preceded the destination-folder and diagnostic help changes.
The same exclusions and counting method below apply.

After that run, three tests failed on the old behavior for a moved
destination, the cross-drive move message and the diagnostic sharing
warning. With the changes in place, eight `onedrive_scope` tests, three
`cli_help` tests and both OneDrive CLI integration tests passed. Clippy
passed for all `cirrove-service` targets with warnings denied.

The subsequent optional Entra group inquiry passed all 89 OneDrive
adapter tests, ten service scope tests and three OneDrive CLI tests.
The adapter used synthetic responses, including group membership on
the signed-in user's endpoint. No Microsoft account was queried. See
the [narrow window trial](benchmarks/desktop-narrow-warning-2026-12-22.json)
for the separate desktop checks after the header and wrapping changes.

### Earlier run

The full `scripts/check.sh` completed locally with exit code 0 on the
uncommitted tree based on `52503d4144843879b5f1641b08ff43f0a83edc26`.
The workspace and additional feature runs reported 2,401 passes across
86 test targets and invocations, including repeated feature configurations.
Six additional kernel groups reported 103 passes (24, 4, 1, 12, 6 and 56).
These totals use the final result per invocation and exclude a nested
child result. They count executions and do not imply unique tests.

The run included the OneDrive permission expiry and stale confirmation
regressions, library root checks, failed linked-save recovery, destination
role comparisons and the denied replacement export. All 40 Files tests
ran with Nautilus introspection required. Both Dolphin tests passed.
Formatting, Clippy, the script checks, the acceptance ledger and rustdoc
completed. The initial attempt used a substitute HOME and stopped at the
package switch suite's system home assertion. The successful full rerun
used the system home with private XDG runtime, data, configuration, state
and cache directories. Both temporary directory settings used Btrfs.

This is a local integration check. It excludes the separate desktop display
scenarios, other ignored tests and [Microsoft live trials](onedrive-live-validation.md).
It does not establish an installation, a CI result or independent review.

The post-run source inventory digest was
`13ec9862dfed1e1dd431724df9bafc68c5d0aafe15a33406bb2d42ae3ae9b2e0`.
Reproduce the inventory from the repository root with GNU tools.

```sh
git ls-files -co --exclude-standard -z -- crates scripts packaging po Cargo.toml Cargo.lock rust-toolchain.toml |
  LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum
```

## Canary 2 release checkpoint — 10 October 2026

[Canary 2](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2)
is published with the experimental native iCloud preview. Its
[complete local check](benchmarks/icloud-final-release-check-2026-10-10.json),
[seven successful main CI jobs](https://github.com/Dandiccf/cirrove/actions/runs/38053590436)
and [package verification record](distribution.md#canary-2-published-snapshot)
are separate from the [six bounded iCloud acceptance criteria](benchmarks/icloud-full-integration-acceptance-2026-10-10.json).
This checkpoint preceded the change to the regular-release upgrade policy in
0.2.0. Its documented provider and format limits remain applicable.

The sections below preserve historical checks and their original scope. Dates,
test counts and open gates belong to those checkpoints, not the current release.

## Historical baseline — 6 September 2026

Date: 2026-09-06. Local environment: Arch Linux, kernel 7.1.9-arch1-2,
Rust 1.98.1, FUSE 3.18.2.
This is evidence for a **read-only development preview**, not completed real-provider
acceptance for roadmap stages 1–3.

## Local checks

- Formatting and strict Clippy cover all crates and test targets.
- Default workspace suite at this checkpoint: **356 tests passed**, with 75 ignored. CI runs 58
  of those 75 separately through kernel-FUSE and desktop steps; the remaining 17 are
  subprocess fixture entry points, capacity benchmarks and one host-keyring test,
  each excused by name in `scripts/ci-coverage.py`, which fails the build if an
  ignored test is neither run nor excused.
- Built both binaries and generated workspace Rustdoc.
- Executable smoke test passed: synthetic staging, status, competing ownership,
  recovery after SIGKILL, SIGTERM and socket cleanup. Two observer-script tests pass.
- The systemd user-unit template was verified with the locally built daemon path.
  Actual desktop installation and live account evidence are tracked privately.
- Real desktop Secret Service test passed: 64 updates to one uniquely named
  synthetic checkpoint, independent reads through fresh encrypted sessions, and
  removal. Run it explicitly with
  `cargo test -p cirrove-auth --test desktop_vault --locked -- --ignored`.
  No existing credentials are read or changed by this fixture.

## Authentication and Graph transport

Synthetic OIDC tests require a valid RSA signature, issuer, audience, nonce and
expiry. Callback tests reject wrong state, host, method and duplicate parameters.
A 32-caller expiry test causes exactly one refresh, persists the rotated grant and
keeps a delayed old-token 401 from expiring the newer token. A keyring-save failure
prevents publishing the replacement grant. The RSA fixture key is intentionally
public and used only for offline tests.

Local HTTP fixtures test delta translation, tombstones and linked-drive identities;
410 recovery signalling; 429 cooldown; stalled-request cancellation; rejected
foreign continuations and authenticated redirects. Content checks verify exact
ranges, reject version changes and oversized/incorrect bodies, and assert that
Graph bearer headers never reach signed-content requests. Download throttling is
shared with metadata calls. Package fixtures verify that OneNote-style and future
package types do not abort a delta or children listing. cTag tests allow metadata-only
changes during a download and reject changed content, retaining eTag fallback coverage.

These fixtures do not authenticate to Microsoft or establish real token-refresh,
consent-policy, CDN or SharePoint behavior.

## Storage and actual filesystem tests

Storage checks preserve old indexes until a staged refresh finishes, reopen
interrupted pagination, isolate accounts, apply final occurrences/tombstones and
reject out-of-order pages. Foreground observations newer than a feed round survive
that round and yield to the next one. Stable inode batches survive database reopen.
Shortcut ancestry queries exclude unrelated subtrees and terminate parent cycles.

The content tests check 32-reader coalescing, offsets beyond 2 GiB in a synthetic
3 GiB file, offline cache reuse after restart, corruption recovery, interrupted
publication cleanup, quota enforcement and shared-failure retry suppression.

The read-only baseline ran against **real kernel FUSE mounts** in temporary directories:

- Normal file reads, linked-library projection, duplicate-alias inodes, deep
  traversal, large seeks, EROFS on writes, stable inodes/cache after restart,
  ejection/remount and folder navigation during 96 stalled application reads, all
  released by shutdown with ENODEV.
- The actual account manager's automatic remount, persisted disable/enable,
  refusal to obscure a new local file, shutdown cleanup and restart.
- Refusal to claim another account's mount at the same path.
- Recovery after killing a synthetic mount process, with matching account UUID
  ownership and readable content through a newly started manager.
- Shared read-only and private copy-on-write Python mappings; a private modification
  does not change shared bytes. A synthetic 3 GiB mapping can read beyond 2 GiB while
  the application process's peak RSS stays below 128 MiB.
- A content change through the provider exposes a new regular-file inode, including
  file shortcuts, while open old mappings retain their bytes. A following rename
  with the same cTag reuses both inode and cached content with no new range request.
- A burst of 96 simultaneous 64 KiB reads from distinct 3,100,000-byte files completes
  while cached folder listings retain independent capacity. The fixture adds 250 ms
  per content request and the cache makes 96 range calls, without retries.
- Provider change hints expose a new file and subsequent rename through actual
  mounted paths, including a previously cached negative lookup. The timer is set
  to one hour so polling cannot satisfy the test.

An early stalled-read run exposed an EINTR retry loop during shutdown. The stopped
mount now returns ENODEV; the corrected test passed. Its old fixture process and
mount were cleaned up. No existing cloud mounts or data were changed.

Regression evidence before these fixes: shared mmap returned ENODEV; a package
aborted its containing listing; 64 of 96 burst reads returned EAGAIN. All three
corrected cases passed. The burst's 20 cached directory listings measured p50
1.10 ms and p95 3.00 ms locally. This is simulated thumbnail-style I/O, not a run of
Nautilus's actual thumbnailers or a real-provider performance claim. The sample
directory contains one entry; the separate benchmark below covers 525 entries.
The repeat command and measurements are in
[synthetic-thumbnail-burst.json](synthetic-thumbnail-burst.json).

The optional metadata content-tag field is backward-readable from prior preview
databases. The revised cache/inode keys can cause a one-time cold cache and changed
regular-file inodes on upgrade. Old cache blocks remain quota-accounted and evictable;
no cloud data is written. Mappings still cannot demand an uncached historical version
after it changes remotely; see [FUSE semantics](architecture.md#fuse-and-lifecycle).

## Local performance fixture

The isolated debug-build benchmark performs 20 cold/warm reads of 3,100,000-byte
files and 20 listings of a 525-entry cached directory. Its synthetic provider adds
50 ms latency; it performs no Graph, OAuth or internet traffic.

| Operation | p50 | p95 |
| --- | ---: | ---: |
| Cold content read, metadata already indexed | 123.07 ms | 142.97 ms |
| Warm content read | 1.45 ms | 1.96 ms |
| Cached directory listing | 10.16 ms | 11.12 ms |

There were 20 provider range calls for the cold reads and zero for warm reads.
Process peak RSS was 76,616 KiB, including fixture generation and the FUSE service
in one process. This is not an isolated daemon-memory measurement. The native Graph
adapter additionally checks metadata before and after uncached blocks, so these
figures must not be presented as real OneDrive latency.

Machine-readable evidence and the repeat command are in
[synthetic-performance.json](synthetic-performance.json).

## GitHub CI

The [foundation CI run](https://github.com/Dandiccf/cirrove/actions/runs/34014890227)
passed at `fa22f21`. The [read-only preview CI run](https://github.com/Dandiccf/cirrove/actions/runs/34018513735)
passed on Ubuntu 24.04 at `c4a877eb17e1539c42d4199ac78cebcf035b8e3b`.
Formatting, strict Clippy, all 37 default tests, both explicit kernel-FUSE lifecycle
tests, binary builds, executable smoke and Rustdoc completed successfully. The
keyring check and benchmark remain separate local checks described above.

The [mapping and concurrent-read CI run](https://github.com/Dandiccf/cirrove/actions/runs/34020162248)
passed on Ubuntu 24.04 at `1e301dc541ecad23622409ab4d9aed524628a7d1`.
All 39 default tests and five explicit kernel-FUSE tests passed, including the
memory-mapping and 96-reader cases. Formatting, strict Clippy, builds, executable
smoke and Rustdoc also passed. The kernel advertised direct-I/O mmap support on
both the local Arch session and this Ubuntu runner.

## Upload components under development

The default suite now includes ten local HTTP upload fixtures, eleven journal
tests and eight transfer-worker tests. They cover exact ranges, private session
checkpoints, name collisions, conditional commit conflicts, zero-byte files,
content-hash reconciliation, persisted backoff, cancellation and secret-store
failures. Empty or malformed saved checkpoints trigger remote-content reconciliation
instead of repeated parsing failures. An old journal schema migrates while retaining
pending bytes and ordering.

Opt-in write-consent tests verify that existing grants remain read-only and that
refresh preserves the chosen permission mode. The developer write command rejects
read-only grants, enabled accounts and competing account owners before cloud access.
See [isolated write validation](write-validation.md) for the prepared live workflow.
These synthetic results do not establish Microsoft final-commit semantics or
writable FUSE correctness. An isolated business-drive run additionally passed
the basic write command with generated files: upload/readback, name collision,
empty file, conditional replacement, stale revision, and a competing edit before
final commit. The competing edit remained intact and the staged upload became a
conflict. This is limited fixture evidence, not a general concurrency guarantee;
personal-drive commits and broader real recovery checks remain unverified.
Account identifiers and live logs are retained privately. Ordinary mounts remain
read-only.

## Namespace components under development

Five additional HTTP fixtures cover conditional PATCH/DELETE, Unicode names,
collision/stale ETag rejection, lost responses, remote type checks and conservative
missing-item reconciliation. Seven journal/worker tests cover shared upload ordering,
schema migration, stale attempts, retained indeterminate outcomes, cancellation and
actual child-process SIGKILL before/after acknowledgement. The crash tests exposed
and fixed a receipt serialization ambiguity before live validation.

An isolated business-drive fixture passed folder creation, file rename/move with
byte readback, name collision, stale rename, confirmed file removal and stale-delete
protection. A following run also passed folder rename and move while retaining
and reading back an existing child. Account identities, real item IDs and logs
remain private. These checks
do not establish writable FUSE save semantics or the full provider matrix.

## Change notification implementation

Five transport fixtures cover signed endpoint parsing, Graph bearer isolation,
background permit release, real loopback WebSocket handshakes, Socket.IO namespace
acknowledgement, event ACKs, heartbeat expiry, oversized messages, renewal and
cancellation. Three service fixtures cover push-triggered deltas, retained hints
during active work, burst coalescing, Retry-After, reconnect catch-up and stable
polling for adapters without notifications. The actual FUSE check above verifies
that these changes reach mounted paths.

An isolated business-drive test subscribed through the official Graph Socket.IO
endpoint and observed its uniquely generated folder, then two conditional renames,
in deltas requested because of notifications. The test uses no polling to satisfy
that condition. Provider
delivery can still be delayed; this result is not a low-latency guarantee. Further
personal-account, linked-library and long-session checks remain open. Actual
identifiers and timings remain in private local evidence. See
[the notification decision](adr/0003-change-notifications.md) for the acceptance
plan and repeat command.

## Recently used directory freshness

Eight additional default tests cover bounded activity leases, scheduling fairness,
error backoff, cached and cold navigation while another listing stalls, activity
that cannot bypass throttling, and fresh observations surviving empty/unrelated
deltas. Repeated identical observations do not emit another filesystem reload.

The initial activity commit passed one CI run but failed the concurrent cold-listing
fixture in another. A four-writer store regression reproduced SQLITE_BUSY during
the new metadata comparison's deferred read-to-write transaction upgrade. Directory
observation and delta staging now start immediate transactions before their
read/modify/write work, so writer admission uses the bounded busy timeout. The
regression passes, including mixed observation/delta writers, and verifies every
worker's final listing. Network work remains outside the transaction.

A ninth kernel-FUSE test verifies new, renamed (including Unicode) and deleted
entries while a content read remains blocked. It disables push and sets the delta
timer to one hour; the bounded directory worker must make each change visible.
The existing push test stalls the activity listing so push remains its only route
to fresh metadata. Both mechanisms therefore have independent mounted-path checks.

One full local FUSE run encountered a transient busy mount in the existing
ejection fixture; its isolated repetition passed. The fixture now requires an
ordinary unmount within two seconds, retrying only EBUSY and never forcing a detach.
The full nine-test run then passed. The source of the transient busy state was not
established; this is not proof of a fixed production mount-lifecycle defect.

A subsequent CI run passed the metadata tests but encountered Busy when an existing
upload-journal fixture reopened after dropping its owner. Parallel crash tests can
briefly retain inherited flock descriptions between fork and exec. The test-only
reopen helper permits up to one second for Busy; other errors return immediately,
and held-owner exclusion remains an immediate assertion. This does not change
production ownership or prove a process trace of that CI failure.

An isolated business-drive check additionally passed actual Graph listings through
a kernel mount: creation of one generated child folder and two conditional Unicode
renames appeared in the mounted directory. A validation-only root baseline and
disabled push excluded Graph delta/notifications from satisfying the check. Each
sample followed an already completed directory listing; acknowledgement-to-mount
visibility and page counts are recorded privately. The temporary mount stopped
cleanly after success and the generated fixture was retained. The installed daemon
and its ordinary read-only mount were not changed.

This establishes only the small generated-folder case on the selected business
drive. Graph listing-to-desktop latency, multiple large active directories, request
cost, content reads and indefinitely visible windows remain separate validation
gates. No installed-runtime upgrade is implied by building or merging these changes.
See [the repeat command](write-validation.md#check-directory-freshness-through-an-actual-mount).

## Open application handles during shutdown

A mounted desktop upgrade detached its read-only filesystem but the daemon did
not exit before the service stop timeout. A new kernel regression reproduced that
behavior by retaining both an application file descriptor and a directory
descriptor: the old session join finished only after those descriptors closed.
The original process's exact retained descriptors were not traced.

The session now retains its own FUSE connection-control descriptor when mounting,
unmounts before disconnecting the connection and joins its request threads. Missing
control access rejects the mount explicitly. The regression passes with handles
still open and checks that a second mount with the same account identity remains
readable. A separate subprocess test sends SIGTERM to a synthetic account manager
while the parent retains both handles; the whole child process exits successfully,
the mount disappears and the account state can be owned again.

All eleven local kernel-FUSE tests pass, including read/mmap consistency, lazy
ejection recovery, thumbnail contention and the two new lifecycle checks. These
are synthetic fixtures with no cloud credentials. They do not prove every possible
shutdown failure, writable-save draining, or a successful installed desktop upgrade.

## Actual notification renewal

An isolated business-drive run of the notification validator with `--check-renewal`
completed its real approximately 50-minute renewal, established the replacement
connection, and observed a subsequent generated-fixture rename through a fresh
notification-triggered delta. All four generated changes passed and the test
process exited successfully. Event details and provider timings remain private.
This closes that particular business-drive renewal check, not the wider personal
account, suspend/outage, delivery-latency or 24-hour acceptance matrix.

## Experimental local application saves

The generation journal and initial writable FUSE API now pass 118 default workspace
tests and fourteen actual kernel-FUSE checks on the local development system.
Formatting, strict workspace clippy, build, service smoke checks, two observer tests
and Rust documentation also pass. The three new kernel checks use only generated
local fixtures, without cloud credentials or changes to installed mounts.

The writable checks cover create, partial overwrite of an existing version,
truncate, repeated fsync, immutable generations during an outstanding upload,
and offline remount. A blocked hydration leaves cached directory browsing and an
independent local save operational. Closing a read-only preview cannot seal an
unfinished write; a regression first reproduced that behavior, then passed after
restricting save sealing to write handles. A subprocess test kills the synthetic
filesystem daemon while a separate application holds a write handle, then checks
both the sealed generation and newer dirty bytes through an offline remount.

Additional journal tests inject metadata and queue-commit failures, exceed storage
quota, reject incomplete hydrated sources, and kill a process after a saved version
and subsequent unsealed edits. A synthetic upload worker resumes an interrupted
first generation and then uploads its successor with the predecessor's confirmed
identity and ETag. Generation eligibility also retains ordering against namespace
operations when remote creation assigns a new item ID.

This is initial mounted-write integration, not completion of milestone 2. The
normal daemon still mounts read-only. Atomic replacement, writable folder/name
operations, conflicts in the desktop UI and broader live-provider application-save
validation remain open. Writable mmap and metadata
changes are explicitly unsupported. Process kills and injected storage failures do
not establish physical power-loss or physical disk-full behavior.

## Automatic uploads and writable-session shutdown

The experimental session now owns its upload workers and stops mutating callback
admission before draining local edits. The updated code passes 121 default workspace
tests and eighteen actual synthetic kernel-FUSE checks. Formatting, strict Clippy,
workspace build, service smoke, two observer tests and Rust documentation pass.

Four additional mounted tests verify:

- Consecutive application saves upload automatically in order; an unsealed edit
  on an open handle is sealed by shutdown and uploaded after restart.
- Stalled provider and keyring futures that ignore cancellation cannot indefinitely
  block shutdown; local snapshots remain exact and require remote reconciliation.
- Shutdown waits for a previously accepted write blocked on local journal storage,
  then preserves its exact bytes before detaching the mount.
- Insufficient snapshot quota returns a shutdown error while retaining the dirty
  working file and releasing the temporary mount.

A generated-folder business-drive run also passed two application saves through an
actual writable mount. A separate application process wrote and fsynced two versions
of a Unicode-named file; both generations uploaded automatically, their size/hash
matched the application reports, and independent Graph content readback matched the
final snapshot. The temporary mount shut down successfully. The test used only a
new run-owned folder and retained its synthetic cloud file and private evidence.
Its guarded adapter did not index the account or expose existing files for mutation.
This is one small business-drive fixture, not a latency distribution, large-file
benchmark, personal-account check or desktop-application save matrix.
Atomic replacement, folder operations, physical disk failure and the ordinary
application compatibility matrix remain open.

### Kernel test isolation and memory measurement

The first CI pair for the writable-session change had one passing run and one
failure in existing read-only tests: an application-memory assertion and the
thumbnail-burst deadline. A controlled child-process experiment reproduced a
measurement defect: `ru_maxrss` could include inherited memory before exec even
when the Python application's own address space remained small. The mmap test now
uses that application's `/proc/self/status` `VmHWM`, retaining the 128 MiB limit
and all byte/mapping assertions.

The original CI log did not separate thumbnail file opening from active reads, so
the exact phase responsible for its timeout is unknown. Setup and the subsequent
96-reader burst now each have a bounded deadline; cached-directory requests still
must finish within 500 ms and no content request may fail or be retried. Independent
kernel fixtures run sequentially in CI to avoid competing with these latency
checks. Internal request/account concurrency remains tested. The pre-change suite
also passed a local two-CPU run; that pass does not explain the CI timeout or
establish a runtime performance fix.
The corrected fourteen-test read-only kernel suite passed with two CPUs and
sequential fixtures. The 121 default workspace tests and strict Clippy passed again;
these corrections change the validation harness, not the live-tested runtime.

A later push run at `db9bfe3` timed out during the active burst with 93 of 96
provider reads started; its parallel PR run passed. A local two-CPU reproduction
passed in 7.97 seconds, with 6.34 seconds of user CPU time. This does not establish
the cause of the CI host's delay. Each 64 KiB application read loads a distinct
3,100,000-byte cache block, so this fixture generates and durably caches nearly
300 MB, including eviction under its 16 MiB quota.

The burst now has a 60-second completion bound, allowing the separate bounded
queue and provider phases, without treating 20 seconds of aggregate disk throughput
as a product requirement. Every cached directory request must still finish within
500 ms. Navigation is sampled throughout the entire burst, including later queued
waves and eviction, rather than only at its start. Every read must return correct
bytes without failures or provider retries. Output includes elapsed time, sample
count and maximum navigation latency; the containing sequential CI suite has a
150-second bound. This is a validation correction, not a runtime performance fix
or real-provider latency claim.

## Required before calling stages 1–3 complete

- Cirrove's own Microsoft app registration, real consent and verified work-account,
  tenant and drive selection.
- Real access-token expiry/refresh, revoked consent, keyring locking/unlocking and
  recovery across a desktop/service restart.
- Linked SharePoint folders, folder-only permissions, duplicate shortcuts, removed
  links and revoked targets on real accounts.
- At least 24 hours of read-only operation, including a controlled network outage
  and recovery. No completed soak test is claimed.
- Real-provider cold/warm p50/p95, request counts and ordinary application previews;
  synthetic performance does not satisfy that gate.
- Repeat the recovery checks on another supported system; CI covers the synthetic
  Linux path, while real-account behavior still needs desktop validation.

Writes, pinning, conflict recovery, desktop badges/settings, Google Drive and iCloud
remain later milestones. Unit tests and orderly reopen tests do not simulate actual
power loss, hardware failure or every application behavior.


## Save/rename/save lineage and shutdown follow-up

Nine journal fixtures exercise operation chains across uploads and namespace
changes, including restart after a lost rename response, conflicting edits,
cross-kind successor exclusion, schema-5 migration, rollback of a local rename
when its intent transaction fails, and rebinding more than one claim batch.
A worker regression additionally verifies that a reconciled rename containing
another actor's newer file content becomes a conflict and retains the next local
save. A controlled run against the former unconditional acknowledgement failed
that regression; the corrected journal and worker passed. Unknown content lineage
requires review instead of allowing a later upload to adopt it as a safe base.
These are synthetic journal/worker checks. Mounted rename, atomic replacement and
real-provider save/rename/save validation remain outstanding.

A repeated writable-session run exposed a test synchronization error: unrelated
FLUSH callbacks were counted as admission of the intended blocked write. The test
now keeps the application descriptor in a separate Python process and gates its
write after the initial fsync callback drains. Its original shutdown deadline,
retained-byte assertion and requirement to finish with the application's handle
still open remain. Another assertion now permits the retained upload to be pending
or require verification: an early FLUSH can legitimately let the worker claim it
before cancellation. Both cases must retain the exact bytes and resume to the
correct cloud content.

The same investigation exposed intermittent EACCES on the first file creation.
A controlled temporary fault injection invalidated the root inode while its initial
GETATTR response was outstanding and reproduced the failure. Skipping invalidation
of the mount's fixed, synthetic root attributes passed that same injected ordering.
Child entry invalidations remain active; directory handles do not enable kernel
readdir caching. Diagnostic delays and logging were removed afterward. Twenty
consecutive runs of the final four-test writable suite passed (80 test executions).
This is bounded local synthetic evidence, not sustained real-provider acceptance.


## Sparse namespace and actual mounted file relocation

Thirteen additional default fixtures cover metadata-only identity, name/intent
rollback, local collisions, explicit foreign-name conflicts, collection isolation,
case policies, attachment after an old name is reused, stale hydration, zero-byte
truncation, receipt/remote-alias atomicity, schema-6 migration and delayed memory
publication. A renamed 500 GiB metadata object reserves no working bytes under a
1 KiB quota. The projection regression publishes newer snapshots before older
callbacks and checks that both the final name and assigned remote alias survive.

Two additional actual synthetic FUSE tests exercise separate Python applications:

- A 500 GiB online-only file is renamed and moved under a 1 MiB spool quota, with
  stable inode and zero content reads. An occupied destination is preserved. The
  session is shut down with a stalled mutation and its journal is reopened. A lost
  retry response is reconciled without replaying the move, after which a mounted
  truncate/write/fsync follows the confirmed move's ETag and uploads correctly.
- A lost move response is followed by another actor's content change. The next
  mounted save stays pending behind the resulting conflict; local bytes remain
  readable and retained after shutdown, and the foreign cloud content is preserved.

The first mounted truncation attempt failed with ENOSPC because Linux stripped
O_TRUNC from OPEN before a later SETATTR. Requiring FUSE_ATOMIC_O_TRUNC made the same
large-file test pass without hydration. A parallel fixture's immediate journal
reopen also saw Busy while another test fork briefly retained its lease descriptor;
the test now retries only Busy for at most two seconds, without displacing any owner.

These checks cover regular-file relocation in isolated synthetic mounts. The
ordinary manager remains read-only. Writable directories, open-unlinked handles,
atomic replacement, clean-object retirement, later remote-edit rebasing, full
application compatibility and real-provider mounted rename/save acceptance remain
outstanding. No installed daemon or existing cloud document was changed by these
checks.

The completed local verification run passed 144 default workspace tests, all 20
actual synthetic kernel-FUSE checks, formatting, strict Clippy, workspace build,
executable service smoke, two observer tests and Rustdoc. These counts include the
previous lineage and lifecycle cases; they do not establish real-provider readiness.

## Ordered metadata observations

Two controlled regressions failed before this fix: a held directory response
returned an old name after a newer listing committed, and a held item response
restored an older content revision and size. Both now use the newer committed
metadata, even when the provider goes offline before releasing the old response.
A third engine fixture verifies a bounded retry when the newer observation has
not established a complete directory view.

Thirteen store fixtures cover moves across parents, unrelated scopes, unknown-parent
deletions, empty deltas, replacement baselines, request ordering across paginated
feeds, transaction rollback, schema-3 migration, database-bound tickets, unchanged
observations, coherent cached listings and negative observations. Foreground absence
preserves the committed delta baseline and yields to a later-started feed.

An additional actual kernel-FUSE fixture holds a cold directory response while a
newer delta renames its child. A separate Python application's listing sees only
the new name after the old response is released, with zero content reads. All 160
default tests and 21 actual synthetic FUSE tests passed, including existing navigation
under load and writable-session recovery. Formatting, strict Clippy, workspace build,
executable smoke, two observer checks and Rustdoc also passed. These tests use synthetic providers;
they do not establish real-provider latency or complete the outstanding clean-object
retirement and remote-edit rebasing work in experimental writable mounts.

The PR CI passed this increment, while its parallel push CI found account-lock
contention during immediate synthetic session restart. A local concurrent rerun
reproduced it in a second restart fixture. Both fixtures now assert that the old
Engine has no remaining owner, then permit only WouldBlock for at most two seconds
while forked helpers release inherited lock descriptors at exec. Production locking
is unchanged. The corrected six-test concurrent suite passed ten consecutive runs
(60 executions), and the full 160-test default suite also passed again.

## Releasing acknowledged working copies and following remote changes

A synthetic kernel-mount regression against the preceding implementation reproduced
permanent retention of a closed, acknowledged working copy. The current mount
fixture verifies that acknowledged upload payloads are collected while an open
application still retains its working bytes. After the last handle closes, working
storage is released and a foreign remote edit/rename becomes visible with the same
local inode. A subsequent mounted save uses that newer remote ETag and uploads
successfully. Restart, a further metadata-only rename with no hydration, and remote
deletion also pass. A second deletion case removes the remote file before its last
local handle closes; an ordered NotFound observation removes the cached entry and
permits cleanup without leaving a ghost file.

Eight journal fixtures cover the acknowledged frontier, dirty/pending/in-flight
retention, stable aliases, reactivation, failed detach transactions, interrupted
cleanup and schema-7 migration to journal schema 8. Cleanup refuses symlink targets,
retains unknown spool files and retries acknowledged-payload removal after a failed
metadata checkpoint. Four service unit fixtures cover new access and edits during
a held metadata request, cancellation of an uncooperative provider, failed local
publication and delayed callbacks, and per-object backoff across idle passes.
Three store fixtures and one engine fixture check ordered NotFound publication,
rollback and supersession by newer positive metadata or complete parent listings.

The final local run passed 176 default workspace tests and all 22 actual synthetic
kernel-FUSE tests, plus formatting, strict Clippy, workspace build, executable service
smoke, two observer checks and Rustdoc. These tests do not access live cloud accounts
or replace the installed service. Full application atomic-save behavior,
open-unlinked files, writable directories, alias/history retention at scale and
real-provider mounted acceptance remain open.

## Regular-file unlink and retained open streams

Six additional journal fixtures exercise deleting an online-only file without
reserving its contents, name reuse with independent streams, create/delete ordering,
later descriptor writes, transaction rollback, conflict/uncertainty retention,
schema-8 migration and recovery of a previous process's local-reader barriers.
The deletion still waits for its confirmed remote predecessor; releasing a local
reader barrier cannot bypass that receipt dependency or remove retained bytes.

Five additional actual synthetic FUSE tests cover open-handle reads and truncation
after unlink, zero link counts, name reuse, absence of later orphan uploads, restart,
zero-hydration deletion of a 500 GiB virtual file, a held range request, spool quota
failure, and shutdown with a provider that ignores cancellation. The held-read fixture
initially blocked another application's sibling-file create because preservation
ran inside unlink. Moving preservation behind a persisted background barrier made
the same scenario pass: local unlink and the independent save finish while the
provider read stays held, but the cloud DELETE remains ineligible until readers are
safe. Quota failure keeps the cloud content until the last reader closes; shutdown
cancels an uncooperative range request and restart resumes the retained deletion.

The full local run passed 182 default workspace tests and all 27 actual synthetic
kernel-FUSE tests, formatting, strict Clippy, workspace build, executable smoke,
two observer checks and Rustdoc. No live cloud documents or installed services were
changed. Atomic replacement of open files, detached-data recovery and cleanup,
restoration of the same remote identity and broader provider/application acceptance
remain open.

## Separate local identities and provider lookups

A journal regression now refuses provider metadata whose opaque ID equals an
unrelated, unacknowledged local ID, retaining the local name, bytes and revision
across restart. Created-file receipt checks assert that a provider ID does not
resolve through the local-identity query, and vice versa, before and after restart.
A projection fixture models two identity domains with equal strings, checks that
their working streams remain distinct after a binding update and a delayed callback,
and still rejects two owners of one provider identity. That fixture isolates the
lookup boundary; it does not perform a durable binding transfer or FUSE replacement.

The full local run passed 184 default workspace tests and all 27 actual synthetic
kernel-FUSE tests, plus formatting, strict Clippy, workspace build, executable smoke,
two observer checks and Rustdoc. Existing mounted rename, handoff, unlink and restart
fixtures pass with the separated lookup paths. The journal schema remains 9, and
no live cloud documents or installed service state were changed. Joint binding
transfer, multi-object operation prerequisites and atomic application replacement
remain open.

## Two-object replacement in the journal

Six completion-prerequisite fixtures distinguish the target's content/ETag base
from prior source operations and guarded cleanup. They cover an uncertain target
publication across restart, failed/conflicted prerequisites, independent-file
progress, namespace prerequisites, explicit verification, validation before source
reads, transaction rollback and schema-9 migration. Ordering dependencies never
supply another file's identity or consume its linear content successor.

Nine additional journal fixtures exercise atomic local path takeover with retained
victim streams, later writes to detached bytes, active-binding transfer with upload
acknowledgement, later saves/renames, two pending creates, source cleanup and conflicts.
They also cover rollback after local path changes and after all binding changes,
reconciliation after restart, consecutive pending replacements, snapshot-quota failure,
a 500 GiB victim without local hydration, process-local reader barriers, already
cached source/target files and schema-10 migration. The owner-index check confirms
indexed lookup and refusal of a second active provider binding for one object.

The full local run passed 199 default workspace tests and all 27 existing actual
synthetic kernel-FUSE tests, plus formatting, strict Clippy, workspace build,
executable smoke, two observer checks and Rustdoc. The FUSE checks are regression
coverage for existing mounted behavior; **they do not exercise mounted replacement**.
FUSE still refuses replacement of an occupied path. Atomic in-memory publication,
background preservation of old readers, uncached-source preparation and actual
application/provider replacement acceptance remain open. No live cloud documents
or installed service state were changed.

## Atomic publication of local namespace changes

Journal schema 12 records one coalesced change marker per local object. The mount
publishes the complete changed set at a committed database frontier, including all
sides of ownership transfers. Four journal fixtures exercise repeated writes with
128 unchanged objects, indexed incremental reads, actual schema-11 migration,
restart, missing publication structures, transaction rollback and clock exhaustion.
Four projection fixtures exercise target-binding transfer in adversarial object
order, chained replacements with delayed callbacks, rejected incomplete/corrupt
batches and acknowledgement rollback followed by successful retry. Old, intermediate
and current local streams retain their separate bytes.

The final local run passed 207 default workspace tests and all 27 existing actual
synthetic kernel-FUSE checks, plus formatting, strict Clippy, build, executable
smoke, two observer checks and Rustdoc. SQLite snapshot reads and decoding leave
cached projection lookups available; final index publication holds the projection
lock. These checks do not establish a new latency bound or large-library capacity.

The ordinary service remains read-only, and experimental FUSE rename still refuses
an occupied destination. Replacement-specific reader preservation, deferred
preparation of uncached sources and actual mounted application-save acceptance
remain open. The 10,000-object namespace limit bounds a publication batch; removing
that limit requires bounded transaction groups and retained-history cleanup.
No installed service, credentials or cloud files were changed.

## Mounted regular-file replacement and deferred source capture

Experimental FUSE rename now replaces an occupied regular-file path, including
when its source exists only online. Local namespace acceptance does not wait for
source downloads. Journal schema 13 retains a `Preparing` operation until the
original source version has a complete immutable snapshot. Target publication
and guarded source cleanup remain behind separate receipt and reader barriers.

Nine journal fixtures exercise source/target identity separation, newer edits
during preparation, source-move receipts, quota failure, blocked conflicts with
independent-file progress, schema-12 migration and refusal of missing/future
schemas. They also check attempt fencing, ownership across asynchronous downloads,
restart reader gates, reclamation of identified capture temporaries, adoption after
failed final SQL publication, same-length corruption detection using the durable
checksum, and refusal of delayed hydration after provider-binding transfer.

Four additional actual synthetic kernel-FUSE tests use separate application
processes. They cover two consecutive atomic saves with retained old descriptors,
replacement of an online-only source while its download is held, a held old-target
range read while independent saves continue, and shutdown/remount during source
capture. Old descriptors retain their own bytes and zero link counts. Conditional
source cleanup waits until readers are safe and target publication is acknowledged;
writes through detached descriptors remain local recovery data.

The final local run passed 216 default workspace tests and all 31 actual synthetic
kernel-FUSE checks (15 read-only-suite checks and 16 writable-session checks), plus
formatting, strict Clippy, workspace build, executable smoke, two observer checks
and Rustdoc. The nested helper result in the read-only suite is not counted twice.
These checks use synthetic providers and do not change installed services or live
cloud documents. Writable directories, ordinary editor/office acceptance, live
Graph replacement and cleanup, physical fault testing, detached-data recovery and
bounded retained history remain release gates. Ordinary mounts stay read-only;
all six product milestones remain open.

## Expanded mounted OneDrive acceptance command

The developer-only `validate-onedrive-writable` sequence now includes two
temporary-file atomic replacements and another replacement using a retired,
online-only source after reopening the engine and journal. It demands eight
upload receipts and three conditional source-cleanup receipts, independent
destination-content and source-absence checks, and a complete final listing of
the fresh test folder. Local rename time is separate from cloud completion.

Two new local fixtures check the separate application's old-descriptor/inode/byte
assertions and its reuse of the temporary name, and refusal of foreign scope,
foreign identity, folders, linked targets, root targets, missing/wildcard ETags,
outside-root relocation and mismatched cleanup receipts. The application fixture
uses ordinary local files; it does not establish Graph behavior. All 218 default
workspace tests and the existing 31 actual synthetic kernel-FUSE checks passed,
with formatting, strict Clippy, build, smoke, two observer checks and Rustdoc.

The expanded live sequence had **not yet been executed** when this increment was
written. It was authorized and run on 2026-09-09; see the live provider run at the
end of this document for what it proved and what it left open. The paragraph below
is kept as written, because the state it records is what the increment shipped. Earlier live evidence remains
limited to the already recorded operations and two basic mounted saves. This
increment does not close the application/provider acceptance matrix or any of
the six release milestones.


## Pending local directories (2026-09-07)

Seven synthetic journal tests cover nested folders and sibling creates, preservation
after an uncertain parent across restart, destination-name ordering after binding,
transaction rollback, migration from schema 13 and refusal of missing/future schema,
rejection of unrelated folder receipts, and both arrival orders of a file's source
upload and destination-folder confirmation.

Two additional actual kernel FUSE fixtures use an in-memory provider that refuses
unknown or nonfolder parent IDs. A held folder creation does not block nested mkdir,
file writes, fsync, reads or an independent root upload. After confirmation, children
have the correct provider parents. Folder inode identity survives cleanup and remount;
a remotely added child can then be read, appended and moved through local folder
aliases. An interrupted folder request enters review after restart, retaining nested
local bytes while an independent file uploads. File/directory name collisions are
refused. The cleanup assertion allows the existing two-second per-object maintenance
interval and its later physical-removal pass; production timing was not changed.

These are synthetic service/filesystem checks, not live OneDrive directory evidence.
Folder rename, safe folder removal, broader application saves, provider concurrency,
physical faults and bounded history/recovery remain acceptance gaps. All six product
milestones remain open, and ordinary mounted drives remain read-only.

The final local run passed 225 default workspace tests, 15 read-only/lifecycle
kernel fixtures and 18 writable-session kernel fixtures, plus formatting, strict
Clippy, build, smoke, two observer-script checks and Rustdoc.


## Retained routes to local changes (2026-09-07)

A journal reproduction first demonstrated that a remotely absent, already handed-off
folder could hide a later local child. Four synthetic journal checks now exercise
that case; source-link/target-collection routes, restart and release after confirmed
child handoff; name reuse, bounded capture and transaction rollback; and preservation
of foreign name occupants as explicit collisions. Captures create no provider intents.

Two added actual kernel fixtures cover existing native folders, a SharePoint-style
link to another collection, and a file link whose target has a different local and
provider ID. They remove the synthetic provider's items, commit a complete replacement
metadata baseline, and verify local bytes and directory traversal before and after
reopening both engine and journal. File-link edits address the target's current local
owner. It also rejects new opens through a dangling link after local target removal,
while an existing descriptor retains its bytes. No automatic cloud recreation is
queued. The provider fixture uses only generated local
data, so these checks do not establish real OneDrive/SharePoint compatibility.

Ancestor routes remain until the associated local objects hand off to remote metadata.
They do not redirect failed uploads, implement a recovery UI, supply content that was
never downloaded, or recover vanished paths absent from older journal records. Folder
rename/removal, large-library retention, live provider/application acceptance and the
other product milestones remain open.

Final local validation passed 229 default workspace tests and 35 actual synthetic
FUSE fixtures (15 read-only/lifecycle and 20 writable-session), plus formatting,
strict Clippy, build, smoke, two observer checks and Rustdoc.


## Namespace capacity baseline

A generated provider and actual temporary FUSE mount measured 500,000 zero-byte
file metadata entries across 500 directories. Metadata arrived in 1,000-entry
pages through the normal refresh/index path; no provider kept a 500k-node in-memory
fixture map. The service was indexed before the first memory baseline. Three
traversals changed every file's content revision between passes. No file contents,
real accounts or keyring credentials were used. Each sample was taken after all
application directory handles had closed.

| Sample | Retained views | Process RSS (MiB) | Open files/directories |
| --- | ---: | ---: | ---: |
| Indexed, before traversal | 1 | 20.6 | 0 / 0 |
| After revision 1 | 500,501 | 896.5 | 0 / 0 |
| After revision 2 | 1,000,501 | 1,763.6 | 0 / 0 |
| After revision 3 | 1,500,501 | 2,071.4 | 0 / 0 |

Peak process RSS reached 2,287.2 MiB. Indexed traversal made no foreground provider
metadata requests and no content reads. The complete debug-build fixture took
111.15 seconds locally. Runtime source was `5b1128e`; the added fixture is compiled
only into service tests. [Raw synthetic measurements](benchmarks/namespace-baseline.json)
include PSS, map capacity and per-phase timings.

This confirms the namespace-retention weakness and **does not pass** the proposed
memory gate. Closed application handles are not a measurement of kernel lookup
references; the later reference-lifetime correction is tested separately below. These numbers depend
on this fixture's names, directory shape, allocator and build. The run does not
measure real Graph latency, one huge directory, deep/duplicate aliases, held
mappings or a 24-hour session. The 10,000-file pilot also showed accumulation
(10,011, 20,011 and 30,011 views across revisions), before the full-size run.

See [reproduction](development.md#namespace-capacity-baseline) and the
[namespace lifetime decision](adr/0005-namespace-memory.md) for the next correctness,
reclamation and capacity checks. No installed service was replaced by this test.


## Directory-listing lifetime correction

Plain READDIR projections now stay in their directory handle's snapshot and are
not duplicated into the mount-wide resolved-view map. Kernel lookup references
are established by LOOKUP/create, not by returning names from plain READDIR.
This initial correction kept resolved views and old open-file versions retained. The dedicated
3,000-file kernel regression checks the retained-view bound after enumeration,
then keeps an old file open across a remote revision and verifies a distinct new
inode without overwriting the old view. This check also runs in CI.

Repeating the exact 500,000-file, three-revision workload above produced:

| Sample | Retained views | Process RSS (MiB) | Open files/directories |
| --- | ---: | ---: | ---: |
| Indexed, before traversal | 1 | 20.9 | 0 / 0 |
| After revision 1 | 501 | 30.8 | 0 / 0 |
| After revision 2 | 501 | 40.8 | 0 / 0 |
| After revision 3 | 501 | 49.9 | 0 / 0 |

The complete debug fixture took 110.66 seconds. No content or foreground provider
requests occurred. [Raw correction measurements](benchmarks/namespace-listing-lifetime.json)
record the same fields as the baseline. This is a reduction from 2,071.4 to 49.9 MiB
at the final sample for this workload, not a general memory bound or an API-speed
claim. Retained views plateau here, while RSS still increases across revisions;
allocator/SQLite/persistent-index effects need longer-session investigation.

A byte budget, directory reclamation, large-directory paging, scoped invalidation
and 24-hour churn remain open. A file manager that stats or opens every file
exercises a different lifetime from this name-enumeration workload. The subsequent
regular-file reference correction is tested separately below. These RSS results
belong to the listing-only correction, not a new measurement of later changes.
The OneDrive-1.0 namespace memory gate remains open.

## Regular-file reference lifetime

Five focused unit tests cover partial and final FORGET, shared operation/open-file
leases, replacement of an existing inode's path, stale collector generations,
checked underflow/overflow and bounded collection without discarding directory
ancestry. The actual-kernel fixture stats 300 generated files, retains one open
file and publishes another remote revision. All other regular-file views retire
after invalidation. A newly opened revision receives a different inode, while the
old descriptor still sees its original identity. Closing both descriptors and
invalidating their dentries allows the remaining file views to retire.

The fixture uses only generated metadata and a temporary mount, with zero content
reads or foreground provider requests. CI runs it alongside the 3,000-file
listing regression. This does not establish byte-budget compliance, complete
directory lifetimes, interrupted reply delivery or long-session capacity.

The unchanged 500,000-file name-enumeration benchmark was also repeated at
`e779209` after this correction. Resident views were 1 after indexing and 501
after each traversal; RSS was 21.0, 31.3, 41.3 and 50.4 MiB. The full debug fixture
took 113.22 seconds and made no foreground provider/content requests.
[Raw reference-lifetime measurements](benchmarks/namespace-reference-lifetime.json)
record the exact commit and PSS/peak fields. This checks that adding reference
accounting preserves the earlier listing improvement; the benchmark itself does
not exercise mass file lookups or close the memory gate.

At this revision, formatting, strict workspace Clippy, 239 default tests, 37
synthetic actual-kernel mount tests, workspace build, daemon smoke and Rustdoc
passed locally. The actual mount coverage includes old/new memory mappings,
in-flight reads, local saves, unlink, replacement, ancestor recovery and shutdown.

## Streamed foreground directory publication (2026-09-07)

First-time listings and active-directory refreshes now use bounded SQLite TEMP
staging per provider page, followed by one atomic main-database transaction. Store
fixtures compare staged publication with the legacy path through repeated moves
and absence, and exercise duplicate identities/names, invalid parents, repeated
cursors, scope isolation, stale responses, pending baselines and legacy default
fields. Failure during final insertion rolls back visible entries, absence and
supersession markers. An injected cancellation during bulk SQL exercises the
production progress hook and leaves the writer usable. A paused final transaction
allows another connection to read the previous listing within 500 ms.

Tests force TEMP storage beyond its page cache, check private/unlinked descriptors,
verify close cleanup, exhaust its page limit and verify autocommit between pages.
An abandoned Engine fetch discards its pages; a new request starts from the first
page and completes, followed by offline lookup. Actual kernel FUSE tests enumerate
a cold directory, release its anonymous snapshot, revisit offline and remount
without a completed delta baseline or additional provider/content requests.

Separate release processes measure a 500,000-file mounted cold listing and three
500,000-row Store publications (cold, unchanged, changed). Raw measurements and
resource exclusions are in [directory-publication.json](benchmarks/directory-publication.json).
These synthetic checks do not validate provider completeness, real Graph latency,
physical power loss, long-session memory, or writable local-overlay scalability.
The first-entry latency and overall namespace acceptance gates remain open.

The checked source passed formatting, strict workspace Clippy, 321 regular tests,
46 actual-kernel regressions, the workspace build, Rustdoc and service smoke/observer
checks. Builds used the worktree-specific target directory; expected nonzero
filtered test counts were verified.

## Targeted namespace invalidation (2026-09-07)

Metadata schema 6 adds a covering revision index. Tests page committed marks while
another connection replaces rows or resets a scope, without retaining a SQLite read
transaction between pages. Wrong-database positions are rejected. Migration failure
preserves the old version and rows, and large identities trigger the page-byte bound.
Query checks verify index use without full scans or sorts.

Live projection indexes retain both source and target identities for shortcuts,
including distinct aliases, accounts and content revisions. Unit tests cover updates,
retirement during paging and full/scope selection. A watch generation preserves wakes
received during work; local namespace changes explicitly request a full sweep.
Experimental writable mounts also use full sweeps for remote metadata because
their local IDs may differ from provider IDs. Writable handoff and retained-route
fixtures now signal actual metadata changes through that path.

An actual mounted 500,000-file index resolves 3,000 files and holds an old descriptor.
One changed file produces two metadata marks and two notified views, preserving
unrelated cached views and the old descriptor's size. A 100-file delta burst produces
201 marks and 101 notified views while 16 warm metadata calls satisfy the existing
500 ms navigation bound. Those calls may hit kernel caches. Another kernel fixture
checks duplicate shortcut targets, source-link rename, held old versions and target
scope reset. Full recovery releases unused views through actual kernel FORGET.
[Raw measurements](benchmarks/targeted-invalidation.json) include source hashes and
scope limits. These checks do not establish a resident byte budget or close the
combined large-library/24-hour acceptance gate.

The final source passed formatting, strict workspace Clippy, 328 regular tests,
48 actual-kernel regressions, the workspace build, Rustdoc and service smoke/observer
checks. The separate release 500k fixture and focused writable identity-handoff
regression also passed. Every build used the worktree-specific target directory,
and filtered commands were checked for the expected nonzero test counts.

## Shared projection metadata (2026-09-07)

Resolved views now share immutable metadata and route vectors; file siblings reuse
unchanged parent scopes, aliases and ancestry. The reverse index shares target
scopes and bounded notification batches share names. Replacing or detaching a
payload preserves older views; residency and parent leases retain their existing
independent ownership. Tests check unchanged serialized inode keys for ordinary
files, writable identity and shortcuts, distinct aliases, and old content revisions
after a detached edit. Existing retirement and invalidation tests exercise index
ordering by identity value rather than allocation address.

A release representation fixture measures 50,000 live views on three 12-level
routes, plus 32 held clones, with the production projection/index/residency code.
The owned baseline and shared version run in separate processes using the same
fixture. A larger 500k run measures the shared version separately. Both check
retirement to the root; process RSS remains higher afterward and is not a logical
allocation or eviction budget. The fixture does not mount FUSE or use SQLite.
[Raw measurements](benchmarks/shared-projection-payloads.json) include exact source
and fixture hashes, process memory and scope limits.

The final source passed formatting, strict workspace Clippy, 329 regular tests,
48 actual-kernel regressions, workspace build, Rustdoc and smoke/observer checks.
Separate release processes passed the 50k/500k representation fixtures and the
500k-index targeted-invalidation fixture. Builds used the dedicated worktree target,
and filtered commands were verified against their expected nonzero counts.

## Combined namespace workload runner (2026-09-07)

The synthetic kernel runner splits indexed files between primary and shared scopes,
projects the shared tree through two aliases, and traverses 12-level routes. It
keeps 24 old descriptors and three directory snapshots while changing eight file
versions and renaming another entry per collection. Every projected file is statted
in each of three passes, using eight workers and a 128-entry application queue.
Old descriptors retain their inodes, continued snapshots retain the old unbuffered
name, directory/alias inodes remain distinct and stable, and offline remount sees
the committed names without provider calls. Normal kernel invalidation/FORGET
releases all views except the root after each full pass.

An optional timed phase repeats changes and stats in a fixed active group, allowing
normal targeted invalidation to operate without a full sweep after every round.
The initial 65-second trial validates this control path, not a 24-hour gate. The
runner measures reference/index/candidate counts, snapshot storage, RSS/PSS and
metadata database/WAL/inode growth separately. These are not payload-byte accounting
or an allocator/SQLite buffer breakdown. Zero-length files exclude content/mapping
coverage. [Recorded small/short results](benchmarks/namespace-churn-fixture.json)
include exact source hashes and scope limits; large-library and sustained acceptance
remain open. The CI suite's outer timeout accommodates the added full traversal;
the individual 500 ms update/navigation bound remains unchanged.

During the preceding shared-metadata CI, one conservative sequential-read workload
exceeded the unchanged 500 ms cached-navigation limit. The duplicate PR job and
one targeted rerun passed; three fresh local runs of the same release binary
also passed with maximum samples below 3.4 ms. The cause remains unestablished.
The [original CI run](https://github.com/Dandiccf/cirrove/actions/runs/34152465330/attempts/1)
is retained as evidence for the open read-only latency acceptance work; successful
reruns do not establish sustained reliability.

The final runner source passed formatting, strict workspace Clippy, 329 regular
tests, 49 actual-kernel regressions, the workspace build, Rustdoc and smoke/observer
checks. Separate release-small and 65-second debug sustained runs also passed.
Builds used the dedicated worktree target, and filtered tests were checked against
their expected nonzero counts. These checks do not close the large-library gates.

## Compact resident metadata candidate (2026-09-07)

The resident inode map now also supplies ordered full invalidation traversal,
removing the duplicate inode index. Uncommon link targets are boxed, and exactly
equal live alias metadata can share payloads through a bounded search of the
existing identity index. This adds no cache, database state or payload storage.
Tests verify distinct alias lifetimes/inode keys, separation across accounts and
content versions, and unchanged serialized node data.

The measured Rust source passed formatting, strict workspace Clippy, 331 regular
tests, 49 actual-kernel regressions, workspace build, Rustdoc and smoke/observer
checks. Builds used the dedicated worktree target; filtered kernel commands were
checked for 15 read-only, eight capacity, six streamed-window and 20 experimental
write tests. The nested crash-recovery subprocess is not counted twice.

Fresh release processes compare the same representation fixture in three 50k
pairs and one 500k pair. At 500k, populated RSS falls from 457304 to 366124 KiB,
while population time rises from 622.87 to 692.47 ms in that pair. Both processes
retire to one root view but retain high RSS. The fixture excludes kernel, SQLite
and provider work. [Raw samples and source/executable hashes](benchmarks/compact-resident-metadata.json)
record the measured scope. Large combined kernel runs, resident byte accounting
and sustained/provider acceptance remain separate open gates.

## Interrupted namespace clients (2026-09-07)

An actual-kernel fixture pauses a synthetic provider at a known page during cold
LOOKUP or OPENDIR, sends SIGKILL only to the requesting Python client, then permits
the server to complete its original request. Both scenarios return all request
permits, release directory snapshots and retire lookup references to the root alone
through normal kernel cleanup. Completed metadata remains readable offline without
further page or content requests. The existing abandoned-fetch cancellation test
still passes. No production reference rollback or additional state was introduced.

The [CI log](https://github.com/Dandiccf/cirrove/actions/runs/34156972146/job/101850760978)
for Rust source `6307fbce9f6537c12699064e133ca8509b5b5b49` records both scenario
outputs, 331 regular tests and 50 actual-kernel regressions (15 read-only, nine
namespace, six streamed-window and 20 experimental-write tests). Formatting, strict
workspace Clippy, the native-window test, workspace build, smoke/observer checks and
Rustdoc also pass. The nested crash subprocess is not counted twice.

This is narrow signal-interruption coverage on the Ubuntu CI runner. It does not
inject a failed FUSE reply write, interrupt experimental CREATE, or establish
content/mapping integrity under combined large-library load. Those gates remain open.

## Content mappings during namespace churn (2026-09-07)

The content variant of the combined churn fixture passed on source
`24ceedf5cc742e13c18ff9a7bfd336f534b6eee5`. Two 8 KiB files are projected through
three routes. Six old/new memory mappings retain their kernel file lifetimes after
the original descriptors close, while the fixture stats every metadata file. It
compares all bytes, preserves distinct alias/version inodes, and reopens current
paths. Four content versions require eight range fetches; offline remount uses
the same inodes and disk-cached content with zero additional provider calls.

The [Linux CI log](https://github.com/Dandiccf/cirrove/actions/runs/34158229286/job/101854395944)
records 331 regular and 51 kernel tests, plus native-window, formatting, strict
Clippy, build, smoke/observer and Rustdoc checks. This is the small synthetic
fixture; large/sustained mappings, cache-eviction faults, private/COW mappings and
real-provider behavior remain separate gates.

The separate [conservative sequential-read workload](https://github.com/Dandiccf/cirrove/actions/runs/34158229286/job/101854396082)
exceeded its unchanged 500 ms cached-navigation bound. The duplicate push run
passed. This repeats the unresolved earlier navigation failure; it is not explained
by the content fixture passing in a different CI job.

A test-only diagnostic helper at `ce9c298d1d482fcf7d4f5b2da68a992e81169ef0` records
blocking-worker start, directory-open return, enumeration and metadata completion.
A failed check briefly observes the same worker without retrying or accepting late
completion. Aggregate transfer/staging counts and host pressure provide context,
not causal attribution. An explicit wall-clock check also prevents a ready worker
from bypassing the existing bound after delayed timer polling.

All four CI jobs passed for that helper: [Linux checks](https://github.com/Dandiccf/cirrove/actions/runs/34159190419/job/101857258108)
record 331 regular and 51 kernel tests, and the [PR workload job](https://github.com/Dandiccf/cirrove/actions/runs/34159190419/job/101857258236)
and [push workload job](https://github.com/Dandiccf/cirrove/actions/runs/34159106827/job/101857010854)
ran twelve successful mode/delay scenarios in total. Maximum sampled navigation
was 35.033 ms. These passes validate instrumentation; they do not establish a
root cause or a production fix for the earlier stalls.

## Directory prefixes before construction completes (2026-09-07)

Source `82d22db3fb6ee3973b0bb7d8a2d0162bc8d5ca35` publishes a flushed directory
prefix while later inode batches are still being constructed. In the synthetic
actual-kernel fixture, only the first 128 inode mappings are cached and a separate
SQLite writer blocks allocation for the remaining entries. The first meaningful
entry arrives in 4.642 ms and 4.448 ms in the two cases, while that writer is still
held; the unchanged bound is 500 ms. A committed rename cannot change the old
listing, while a fresh listing sees it. Closing during construction cancels the
producer after its blocked batch returns. Both cases retire all views except the
root and release all snapshot storage.

Unit tests verify that unpublished bytes cannot appear, waiting readers wake on
prefix/completion changes, and errors at either file's flush remain errors rather
than false EOF. Abandoned producers wake readers; the last reader closing cancels
further publication, while the writer keeps its reservation until its files close.

The [push Linux job](https://github.com/Dandiccf/cirrove/actions/runs/34160218749/job/101860272100)
passes 334 regular and 52 actual-kernel tests (15 read-only, 11 namespace, six
streamed-window, 20 experimental-write), native window, formatting, strict Clippy,
build, smoke/observer and Rustdoc checks. Both separate workload jobs pass all six
mode/delay scenarios, with maximum navigation 13.063 ms and 8.272 ms.

The [PR Linux job](https://github.com/Dandiccf/cirrove/actions/runs/34160221911/job/101860283655)
failed the existing three-second `ready(engine)` helper in
`real_active_directory_refreshes_during_a_stalled_read_without_push_or_delta`,
before constructing or mounting CloudFs. It passed 334 regular tests and 14 other
read-only tests. The missing ready-feed state was not recorded, so the startup
cause remains unresolved. The passing duplicate is not a cause or repair.
Large-directory first-entry/throughput measurements, sustained construction and
full capacity/provider acceptance remain open; the small kernel fixture establishes
the publication, consistency and close behavior, not those larger gates.

## Compact representation under combined 500k churn (2026-09-07)

Frozen release binaries at baseline `dba5ac8fd218813e3890510a0de2bdaf0eb109cb` and
compact `57752c2ac3c8168283f41a996ad11f44f76c3c1a` each complete three traversals
of 500,000 indexed files projected as 750,000 paths. Every path is statted. The
fixture includes deep paths, duplicate shared aliases, 24 held old descriptors,
three held directory snapshots, version changes/renames and offline remount.
Every completed release and final remount returns to the root view alone, with
zero kernel references, quarantined views or snapshot reservations.

| Topology | Pass | Baseline released RSS (MiB) | Compact released RSS (MiB) | Baseline traversal (s) | Compact traversal (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 2,000 files/directory | 1 | 599.0 | 488.2 | 389.41 | 399.44 |
| 2,000 files/directory | 2 | 743.8 | 637.3 | 390.63 | 406.73 |
| 2,000 files/directory | 3 | 770.7 | 651.9 | 410.46 | 408.01 |
| 250,000 files/directory | 1 | 583.9 | 476.2 | 559.03 | 541.88 |
| 250,000 files/directory | 2 | 610.5 | 497.9 | 561.15 | 540.24 |
| 250,000 files/directory | 3 | 613.8 | 498.9 | 541.93 | 541.78 |

Final released RSS is about 15 percent lower with many directories and 18.7 percent
lower with giant directories. All navigation samples remain below the unchanged
500 ms bound: the largest is 8.591 ms for the many-directory pair and 69.482 ms for
the giant pair. Offline remount samples are reported separately in
[the full artifact](benchmarks/compact-namespace-churn.json), alongside source,
executable/log hashes, every memory/reference sample and measurement limits.

The giant pair ran sequentially, with explicit TMPDIR and SQLITE_TMPDIR on Btrfs
verified in the live processes; local builds and competing kernel benchmarks were
kept off the pair. The earlier many-directory compact process used tmpfs, verified
while live; the old baseline's temporary backing was not independently recorded,
and source compilation overlapped later parts of that baseline. Its timing
differences are observational. Comparisons across topologies/filesystems are not
controlled, and one pair does not establish a general speedup.

These are zero-byte metadata fixtures and use binaries from before the mapped-content
variant and early-prefix publication. Process RSS/PSS omit additional kernel/page
cache storage. The remaining high RSS is not proof of live-view leakage or of
reclaimable allocator memory; three passes do not establish a memory plateau.
Resident byte accounting/budgets, sustained 24-hour churn, large mapped-content and
real-provider acceptance remain open.

## Giant-directory first entry with prefix publication (2026-09-08)

A frozen release binary built from `7f64f57ecc8f6da185d74befd78ec3253cc260c5`
(SHA256 `996d4ae4d6f0f6e0ac8290eb76bd5afc859261524b1d8035d7215d05d2ae5ad3`,
Rust sources unchanged since `82d22db`) runs the actual-kernel
`filesystem::capacity::namespace_capacity_baseline` fixture with all 500,000
generated files in a single directory, over three changed-revision passes.

The first entry of that directory arrives in 4.076, 4.918 and 4.369 ms, against
the unchanged 500 ms bound. At that moment the published prefix holds 130 of
500,002 entries and 8,493 logical bytes, so the reader starts while the remaining
entries are still being produced. Each pass ends with every snapshot reservation
released, only the root view retained after invalidation, and no foreground
metadata or content request to the provider.

A controlled pair then measured the same fixture directly. Two frozen release
binaries, differing only in the directory path and built from `ce9c298` and this
source, ran alternately in one session on an idle machine, in the order
baseline / new / new / baseline / baseline / new. The measured fixture is
byte-identical in both sources.

| Measurement | Pre-change `ce9c298` | Prefix publication |
| --- | ---: | ---: |
| First entry, nine samples | 8,802-10,755 ms | 4.33-5.23 ms |
| First entry, median | 10,398 ms | 4.73 ms |
| Whole traversal, median | 10.585 s | 10.232 s |
| Indexing baseline, median | 6.272 s | 6.300 s |

The first-entry distributions do not overlap at any sample, and the median ratio
is 2,199. Whole-pass traversal is unchanged, a ratio of 0.967 with fully
overlapping ranges, so publication of the prefix costs no measurable throughput.
The unrelated indexing baseline agrees within 0.5 percent, which is what makes the
pairing usable at all. The slower traversal seconds against the earlier
[2026-09-07 artifact](benchmarks/directory-snapshot-pages.json) were therefore a
session difference, not streaming overhead; that earlier comparison was never
controlled and is retained only as context.

Post-invalidation RSS still rises across passes, 18.3 / 33.9 / 43.4 MiB, so this
run establishes neither a memory plateau nor the capacity gate. Mapped content,
writable overlays, desktop applications, real-provider acceptance and 24-hour
operation are all untested here.
See [the machine-readable results](benchmarks/early-directory-prefix.json).

## Startup readiness and linked-drive discovery (2026-09-08)

The [PR Linux job](https://github.com/Dandiccf/cirrove/actions/runs/34160221911/job/101860283655)
that failed `real_active_directory_refreshes_during_a_stalled_read_without_push_or_delta`
recorded nothing about the feeds behind its three-second timeout. The helper now
reports the last observed states instead of an anonymous `Elapsed`; the bound is
unchanged.

The recorded log narrows the conditions without settling the cause. That job was
not broadly slow: its whole kernel suite finished in 57.26 s against 59.45 s for
the passing job, and individual tests match within a few tenths of a second, except
the deliberately load-heavy thumbnail burst at 17.91 s against 10.27 s. The failure
happened 4.03 s into the test binary, in the first test of the step, about one
second after a 37.9 s build step ended. Store commits use `synchronous=FULL`, so an
fsync behind a fresh build's writeback is a plausible stall, but no measurement
proves it. Twelve local repetitions of the whole kernel suite on an idle machine
produced no failure.

The investigation did expose an independent recovery gap, now fixed. Discovery
errors were discarded and the worker then waited for another notification, which
only a successful feed poll sends. One transient store failure therefore left a
linked drive unsubscribed for a whole poll interval, an hour in that test account,
and permanently once the feed stopped succeeding. A unit fixture holds a real SQLite
writer until every discovery write exhausts the store's busy timeout, releases it,
and then requires the linked drive to appear with no further notification, while
asserting the sleeping feed never polled again. Without the retry the fixture fails
with the primary feed alone and its next attempt an hour away.

Measuring the bound's slack then made the host-stall explanation implausible.
The helper was temporarily instrumented to report how long the wait actually takes,
and reverted afterwards. On an idle machine both feeds are ready in 10.99 ms median,
11.76 ms worst; pinned to two cores against three competing spinners and two
continuous fsync loops, that rises only to 23.08 ms median and 27.70 ms worst. Heavy
load costs a factor of two, and the worst loaded sample still leaves the bound 108
times of headroom. A runner would have to be about 108 times slower than that
deliberately overloaded configuration for the three seconds to expire, while the same
job's other kernel tests matched the passing job within tenths of a second.

A discarded discovery error instead produces an unbounded wait, because the only feed
then sleeps for an hour. That matches a clean three-second timeout on an otherwise
healthy runner. Three stochastic reproductions found no failure: twelve idle runs of
the whole kernel suite, eight under twelve spinners and two fsync loops, and nine of
the failing test alone pinned to two loaded cores.

This is strong circumstantial evidence, not proof. The feed states at the moment of
the failure were never recorded, so the original failure is retained as a finding
rather than reclassified; the helper now reports them and a recurrence settles it.
See [the margin measurements](benchmarks/startup-readiness-margin.json).

## Cause of the cached-navigation stalls (2026-09-08)

The two recorded workload failures share the conservative mode and the sequential
phase, the only phase that downloads and durably publishes a gibibyte in 256
separate blocks. The failure-only stage diagnostic never fired again, so the
measurement was inverted: every navigation sample was temporarily reported by
stage, then the OPENDIR stage was split further. Both instrumentations were
reverted; no bound or production path was changed for them.

Two earlier reproduction attempts could not have worked. The three local rechecks
recorded as passing all ran with `synthetic_request_delay_ms` 0, while the later CI
failure occurred in the delay-20 iteration. More decisively, `/tmp` on the
development machine is tmpfs, so the fixture placed the database, the content cache
and the snapshot files in RAM; no local run had a filesystem in the path at all.

| Condition | Worst navigation sample |
| --- | ---: |
| tmpfs, no congestion | 3.894 ms |
| Btrfs, no congestion | 5.399 ms |
| Btrfs, four competing fsync writers | 182.998 ms |

Under that congestion the OPENDIR stage dominates: 96.484 ms worst against 2.900 ms
for enumeration, 9.565 ms for metadata and 2.748 ms for the reply. Splitting OPENDIR
separates the components cleanly.

| Component inside OPENDIR | Quiet filesystem | Congested filesystem | Factor |
| --- | ---: | ---: | ---: |
| SQLite connection open | 0.207 ms | 2.453 ms | 12 |
| Snapshot file creation | 0.058 ms | 51.269 ms | 884 |

The navigation path touches the filesystem that the content cache is saturating, and
that contention is what the tail follows. File creation is the component with the
largest amplification: every cached OPENDIR created two anonymous snapshot files even
for a directory holding one entry, and creating them is a filesystem metadata
operation that queues behind the congested transaction. It is not the only touch,
though, and removing it alone does not move the tail; see the
[paired measurement](#resident-directory-listings-and-what-they-do-not-fix-2026-09-08).
Filesystem contention matches every property of the recorded failures: the phase, the
mode, the intermittency, and one failure landing in the first test immediately after a
build step whose writeback was still in flight.

This is not proof. No local run reached 500 ms; the worst was 183.0 ms on a fast
local NVMe, and CI runners use slower shared storage. No CI stall has been captured
since the diagnostic landed, so the attribution rests on the mechanism and its
scaling rather than on a recorded failure. The original failures stay findings. See
[the measurements](benchmarks/navigation-stall-cause.json).

## Resident directory listings, and what they do not fix (2026-09-08)

An ordinary cached listing no longer touches the filesystem. A listing stays
resident until its data and index reach 64 KiB and spills to anonymous files only
beyond that, so a mount holds at most 16 MiB across its 256 snapshots. Readers share
the backing, so a spill stays visible to a handle that already published positions,
while the producer keeps independent writer handles. Byte accounting, the reader
frontier, error semantics and anonymity are unchanged. Starting a listing performs no
filesystem operation, so an unusable state directory is now reported when the listing
spills rather than at open, and a small listing keeps working without one.

Two new unit tests cover the resident and spilled forms and, in particular, a spill
that happens underneath an open reader that has already published positions.

**This does not fix the stalls.** A controlled pair of frozen release binaries
differing only in this change, run alternately under four competing fsync writers:

| | Worst sequential sample | p95 |
| --- | --- | --- |
| Before | 87.1 / 140.7 / 85.6 ms | 28.8 / 22.0 / 26.4 ms |
| After | 81.1 / 79.7 / 183.4 ms | 23.4 / 27.3 / 20.6 ms |
| Median ratio | 1.07 | 1.13 |

Both ratios sit inside the run-to-run spread, and one post-change run reached
183.4 ms. An uncontrolled single-run comparison had suggested 183 ms falling to
130 ms; the paired measurement does not support that, and it is kept only as a
reminder of why the pair was necessary.

The reason is that file creation was one of several disk touches. Navigation still
opens the metadata database and reads its pages from the same filesystem the content
cache saturates, so removing one touch leaves the tail where it was. Meeting the
bound under congestion needs navigation metadata served without touching that
filesystem, less write pressure from content publication, or separate storage for
the two. That is a design decision rather than a local fix, and the recorded
failures stay open. See [the measurements](benchmarks/navigation-stall-cause.json).

## The write-ahead log kept open, and the stall closed (2026-09-08)

CI captured the stall with the stage diagnostic in place:
[the failing job](https://github.com/Dandiccf/cirrove/actions/runs/34190151083/job/101946380643)
observed 501.763 ms against the 500 ms bound. The decomposition is unambiguous:
0.019 ms to admit the blocking worker, **504.947 ms inside LOOKUP and OPENDIR**,
then 0.157 ms to enumerate and 2.888 ms for the metadata lookup. Host pressure at
that moment was 6.61 percent I/O *full*, 0.00 percent CPU full and 0.00 percent
memory full: every runnable task was blocked on storage, not on CPU or memory. The
stall landed 4.5 seconds after a two-minute-58-second release build finished, while
its writeback was still draining, and 367 MB into the download. That binary already
contained the resident-listing change, so no snapshot file was created.

The cause is the SQLite write-ahead log lifetime. Nothing held a connection to
`metadata.db` open, so every `Store::open` was both the first and the last connection
to a WAL database. SQLite therefore creates `metadata.db-wal` and `-shm` on open and,
on close, checkpoints with two fsyncs and unlinks both files: two file creations, two
fsyncs and two unlinks per connection, at two to three connections per navigation,
inside the blocking task the FUSE reply awaits, on the filesystem the content cache is
saturating. The earlier split measured connection open but never connection close,
which is why 2.453 ms plus 51.269 ms accounted for only 54 ms of the 96.484 ms
OPENDIR stage, and why removing the snapshot files did not move the tail.

Measured in isolation on this Btrfs volume, open-and-drop cycles with and without one
idle connection held:

| | Without keeper | With keeper |
| --- | --- | --- |
| Quiet, p50 / p95 / max | 0.139 / 0.150 / 0.379 ms | 0.044 / 0.049 / 0.331 ms |
| Four fsync writers, p50 / p95 / max | 0.224 / 2.849 / 9.220 ms | 0.049 / 0.057 / 0.262 ms |

The decisive property is not the ratio but the decoupling: with the connection held,
congested is statistically identical to quiet, 0.057 against 0.049 ms at p95.

A controlled pair of frozen release binaries differing only in the keeper, run
alternately under four competing fsync writers:

| | Worst sequential sample | p95 |
| --- | --- | --- |
| Before | 237.9 / 66.4 / 46.9 ms | 15.84 / 13.28 / 13.58 ms |
| After | 19.1 / 10.4 / 25.6 ms | 4.51 / 4.41 / 4.58 ms |
| Median ratio | 3.49 | 3.01 |

The distributions do not overlap: every post-change maximum is below every
pre-change maximum. The p95 spread also collapses, from 13.28-15.84 ms to
4.41-4.58 ms. Headroom against the unchanged 500 ms bound rises from 2.1 to 19.5
times, which is what the requirement of holding on unknown user hardware needs.

`engine::persistence::cached_reads_never_create_or_unlink_the_write_ahead_log` is the
regression gate. It asserts the log and its shared index exist continuously across
cached reads and are retired on shutdown, so it measures the mechanism rather than a
duration and is hardware independent. It fails without the keeper.

The content path remains the source of the congestion: about 2,627 fsyncs per
gibibyte, 256 file creations, 256 renames and roughly 1,781 unlinks. Cache blocks are
re-downloadable, so that durability is not required, and reducing it would widen the
margin further on slow storage. See
[the measurements](benchmarks/navigation-stall-cause.json).

## Acceptance under congestion, and what it does and does not settle (2026-09-08)

Twelve alternating runs of the conservative sequential workload on one machine
under four competing fsync writers on the same Btrfs filesystem, six with the
pre-hardening binary and six with the hardened one:

| | Runs | Bound violations | Worst sample per run |
| --- | ---: | ---: | --- |
| Before | 6 | **3** | 44.8 / 85.1 / 181.3 ms, plus three aborted at the bound |
| After | 6 | **0** | 10.1 / 10.9 / 10.9 / 11.4 / 20.3 / 36.6 ms |

The three failures reproduce the recorded CI stall exactly: everything sits in
LOOKUP and OPENDIR, which returned only after 1,959 ms and 1,763 ms in the two
cases where the two-second diagnostic window caught it, while the enumeration that
followed took 0.05 ms. This is the first local reproduction of the failure, and it
makes the workload usable as an acceptance gate rather than a hope.

**What this does not settle.** A completeness review of the whole investigation
raised three objections that hold up.

First, the failing fixture seeds seven nodes, so its metadata database is a few
hundred kilobytes. Any argument from page-cache eviction or from a warm private
page cache — including the measured 22-fold cost of a foreign commit on a 95 MB
index — applies to a real library, not to this test. The block-index split is
retained for users whose index does not fit comfortably in the page cache, and is
not claimed as a cause of the recorded failures.

Second, all three recorded failures land within seconds of a large build
finishing, so the dominant writer at that moment was the build, not Cirrove, which
had written about 375 MB in 4.2 seconds. Every write-side change reduces Cirrove's
share of a congestion it did not dominate. The connection lifetime is a different
kind of fix, and the one the evidence supports: it removes durable filesystem work
from the read path regardless of who is congesting the device.

Third, FUSE dispatch is single-threaded. `fuser` defaults `n_threads` to one and
the mount never overrides it, so every request is dispatched from one thread, and
`lookup`, `getattr` and `opendir` each take the view lock on it before spawning.
During the sequential phase the application issues 16,384 reads through that same
thread. A single 505 ms block followed three milliseconds later by a 2.888 ms
operation of the same class is as consistent with a queue as with per-operation
cost, and no measurement so far distinguishes them, because every stage timestamp
is taken in the client. A server-side measurement of the handler is in progress.

## Concurrent FUSE dispatch is not yet safe (2026-09-08)

Head-of-line blocking behind bulk reads is a structural risk: `fuser` defaults
`n_threads` to one, so every request is decoded and dispatched from a single
thread while an application read of a gibibyte issues 16,384 of them.

Raising it to four does not work today. With four dispatch threads,
`filesystem::capacity::real_combined_namespace_churn_preserves_mapped_content`
fails with three namespace views still alive after the twelve-second settle
window, where one is expected. Twelve seconds is far past any scheduling wobble,
so the views are genuinely not released: concurrent dispatch reorders requests
against the lookup-count bookkeeping that a view's lifetime depends on, and that
bookkeeping is completed in a spawned task rather than before the reply.

The change is therefore reverted and the reason recorded at the mount site.
Making the reference accounting order-independent is a prerequisite for
addressing head-of-line blocking, and it is a change to kernel-facing lifetime
semantics that must not be rushed. Until then, a single slow handler can still
delay every request behind it, which bounds how much the per-operation work
removed elsewhere can guarantee.

A server-side measurement of the OPENDIR handler under four competing fsync
writers, six runs per variant, shows what that work costs today:

| | Handler maximum | Samples above 20 ms per run |
| --- | ---: | ---: |
| Before the hardening | 39.8-85.1 ms | 16-26 |
| After | 21.1-26.2 ms | 0-2 |

Neither variant produced a bound violation during those instrumented runs, so
this measures handler cost, not the extreme tail. Whether a 500 ms event is
handler work or queueing remains unsettled, because no instrumented run captured
one.

## Final acceptance of the complete hardening (2026-09-08)

Twelve alternating runs of the conservative sequential workload under four bounded
competing fsync writers on the same Btrfs filesystem, frozen binaries, six with the
pre-hardening source and six with the complete hardening.

| | Worst sample per run | Median of maxima | Median p95 | Headroom to the bound |
| --- | --- | ---: | ---: | ---: |
| Before | 110.5 / 120.0 / 135.6 / 159.7 / 185.9 / 371.7 ms | 147.7 ms | 38.11 ms | 1.3x |
| After | 7.9 / 10.5 / 12.3 / 12.4 / 13.1 / 18.1 ms | 12.4 ms | 5.02 ms | **27.6x** |

The distributions do not overlap: every hardened run is below every pre-hardening
run, by a factor of six to twenty. That is the number the product requirement turns
on. A machine twenty times slower than this one still holds the 500 ms bound with
the hardening, and does not without it — the pre-hardening worst sample already sat
at 1.3 times the bound on a fast encrypted NVMe.

Neither variant violated the bound in this round. An earlier round of the same
shape produced three violations in six pre-hardening runs and none in six hardened
runs, which remains the sharper result; this one measures the margin rather than
the failure rate.

## A store write-contention fragility, found while landing the stack (2026-09-08)

Updating pull request #30 against the moved `main` produced a red `linux` check on
`cirrove-store`'s `concurrent_observations_and_delta_commits_preserve_all_completed_listings`,
with `SQLITE_BUSY`, "database is locked". The duplicate job for the same commit on
another runner passed, so this is load sensitivity rather than a logic error, and it
is not caused by anything in this branch: pull request #30 predates the hardening.

The mechanism is the same class this branch has been working on. The test runs four
threads, each committing a hundred write transactions to one database at
`synchronous=FULL`, so four hundred fsyncing commits serialise behind SQLite's single
writer while a three-second busy timeout runs. On a congested runner one waiter
exhausts that timeout.

It matters beyond the test. `observe_directory` and the delta commit path return that
error to callers, which map it to `ProviderError::Unavailable` and therefore to an
I/O error at the kernel boundary, so a user writing heavily could see a spurious
failure on a namespace operation rather than a slow success. The test's expectation —
that every concurrent writer succeeds within the busy timeout — is stronger than
SQLite guarantees.

This is recorded as an open finding rather than repaired here, because it predates
this work and its repair changes error semantics across the store. The pull request
was unblocked by re-running the failed job, which does not explain or fix anything.

## The same defect in a second test (2026-09-08)

While landing the stack, pull request #33 — which predates the fix — failed
`filesystem::capacity::real_indexed_name_lookup_avoids_materializing_the_directory`
with `indexed lookup exceeded the cached navigation bound`. Seventeen indexed
lookups in a 50,000-file directory took **1,071.754 ms** against the same unchanged
500 ms bound, in a debug build, with zero provider requests and zero content reads.

This is the write-ahead log lifetime again, in an operation with no directory
snapshot at all: each lookup opens two to three connections, and each of those
created `-wal` and `-shm`, checkpointed with two fsyncs and unlinked them. It is
the strongest independent corroboration available that the cause is per-connection
and not specific to OPENDIR, because this test never builds a snapshot.

The duplicate job for the same commit passed, matching the intermittency recorded
throughout. The pull request was unblocked by re-running, which explains nothing;
the repair lands with pull request #35 later in the same series.

## Store write contention: a queue instead of a race (2026-09-08)

The recorded fragility was `SQLITE_BUSY`, "database is locked", reaching an
application as an I/O error at the kernel boundary — a heavy writer saw a spurious
failure where it should have seen a slow success.

The cause is not that three seconds is too short. **SQLite's busy handler has no
queue**: a blocked writer sleeps and retries, and nothing orders the waiters, so
under sustained contention one of them can lose repeatedly. Measured here with four
writers of a hundred transactions each against one database at `synchronous=FULL`:

| | Busy errors | p50 | p99 | Worst wait |
| --- | ---: | ---: | ---: | ---: |
| Quiet, no queue | 0 | 0.40 ms | 1.06 ms | **180.0 ms** |
| Quiet, in-process queue | 0 | 1.88 ms | 2.42 ms | **2.8 ms** |
| Congested, no queue | 0 | 0.72 ms | 24.17 ms | **1,144.6 ms** |
| Congested, in-process queue | 0 | 9.96 ms | 362.79 ms | **366.3 ms** |

A median of 0.4 ms beside a worst case of 180 ms on an idle filesystem is the
signature of unfairness, not of slowness.

Writers to one database now queue in this process. That is legitimate rather than a
workaround, because exactly one process writes an account's databases: `account_lock`
holds an exclusive lock on `owner.lock`. Between our own writers the error therefore
becomes structurally impossible rather than merely rarer. Eleven write-transaction
sites take the queue; every read path is untouched, and `Store::inodes` still takes
it only on the allocation path, so a cached navigation that finds its mappings never
queues at all. The registry of queues is read-mostly, because `Store::open` runs on
the navigation path and must not become a process-wide write lock per open.

`a_writer_blocked_past_the_busy_timeout_waits_instead_of_failing` is the regression
gate: it holds the write lock past the busy timeout and requires the second writer to
wait it out and succeed. Without the queue it fails with exactly the recorded error,
`Database(SqliteFailure(Error { code: DatabaseBusy, extended_code: 5 }, Some("database is locked")))`.

**Two honest negatives.** A stress test of eight writers and two hundred
transactions each — four times the recorded contention — passed six runs of six both
with and without the queue under four competing fsync writers, so it does not
discriminate and is not offered as evidence; it is kept for the correctness of its
final listings. And the CI failure itself could not be reproduced on this machine at
all: the worst wait measured here is 1,144.6 ms against a three-second timeout, so
the runner's storage must be substantially slower than a local encrypted NVMe.

Latency was re-measured rather than assumed. Frozen binaries of `main` and this
change, four alternating runs each under congestion: median p95 5.05 against 4.90 ms,
no bound violation in either, headroom 42.2 against 28.3 times. The p95 reproduces
tightly and is unchanged; the difference in maxima sits inside the run-to-run spread
recorded earlier, where identical code produced maxima from 17 to 112 ms.

This does not make writes faster, and it cannot order writers in another process.

## Live provider run (2026-09-09)

Five live validators were run end to end against a real Microsoft business drive
(`goodguysai-my.sharepoint.com`, `driveType: business`) from a frozen
`--release` build of `fix/namespace-memory-attribution`. Reads used the ordinary
read-only grant; every mutation used the separate `Files.ReadWrite.All` grant in
its own state directory, whose account is `enabled: false`, so no ordinary mount
could reach it. Item identifiers and folder names stay in private local evidence.

This section exists partly to correct a claim. `docs/authorization-request.md`
said "nothing in the repository has ever contacted" a real account. That was
written about the automated suites and was read as a statement about the product;
live evidence has existed since 2026-09-06. What had genuinely never run is the
*expanded* write sequence, and it has now run.

### Conservative read path — GET only, no mutation

Five preconditions against one 161,826-byte file, real Graph:

| condition | status | meaning |
| --- | ---: | --- |
| `range` | 206 | exact range honoured, identity encoding |
| `if_match_mismatch` | 412 | a stale ETag is refused, not silently served |
| `if_range_mismatch` | 200 | full representation, correctly not a partial one |
| `if_match_same` | 206 | bytes matched the initial read |
| `if_range_same` | 206 | bytes matched the initial read |

Two metadata operations and five content operations; metadata unchanged across
the run. Strong ETags throughout, and no redirect on any sample.

### Read-session efficiency — measured, and two parts not exercised

Five bounded samples of the same file, optimized session against conservative
comparison reads, `all_samples_match: true`:

| path | Graph GETs | content GETs | wall clock |
| --- | ---: | ---: | ---: |
| optimized session | 3 | 5 | 271 ms for four ranges after a 578 ms first range |
| conservative | 13 | 10 | 2,166 ms |

**What this does not show, and why the zeros are not what they look like.** The
report's own counters read `conditional_windows: 0` and `renewals: 0`; only
`conditional_ranges` was exercised (4). The first reading of that was that two of
[ADR 0004](adr/0004-read-session-efficiency.md)'s three claims have no live
evidence. That reading is wrong, and the reason matters more than the numbers.

The window path at `content/sessions.rs:200` runs only when staging is present,
and staging comes from the content cache, which `content.rs:61` always builds for
a mount. This validator talks to the adapter directly, with no cache at all, so it
**cannot reach the window path by construction** -- it would report zero windows
against a mount serving nothing but windows. `SESSION_LEASE` is 60 seconds, so
renewal is likewise unreachable inside a two-second check while being routine on
any real mount.

So the zeros measure the harness, not the code. What they exposed is a genuine
gap of a different kind: nothing reported these counters from a running daemon,
so the optimized read path was unobservable on real data. `cirrove status` now
carries them per account. The acceptance box stays open until they are read off a
live mount, which needs a daemon built after this change.

### Directory freshness through a real mount

Three folder changes, Unicode names, observed through an actual read-only kernel
FUSE mount with Graph delta and push deliberately excluded, so this isolates
directory refresh from notification:

| sample | provider ack | visible after ack | total |
| ---: | ---: | ---: | ---: |
| 0 | 293 ms | 4,871 ms | 5,164 ms |
| 1 | 2,910 ms | 2,182 ms | 5,093 ms |
| 2 | 381 ms | 4,768 ms | 5,149 ms |

One directory page each. The totals are far tighter than their parts, which is
what a fixed refresh cadence looks like rather than a race.

### Push notifications — delivery and reaction measured separately

Subscribed through the official Graph Socket.IO endpoint, no polling. Three
changes, each observed in a delta requested *because of* a notification:

| sample | provider ack | notification delivered | local reaction |
| ---: | ---: | ---: | ---: |
| 0 | 318 ms | 30,023 ms | 287 ms |
| 1 | 430 ms | 31,029 ms | 169 ms |
| 2 | 596 ms | 31,352 ms | 174 ms |

**Delivery is about thirty seconds and the spread is 1.3 seconds across three
samples.** That tightness is the finding: it reads as a fixed batching interval
on the provider's side, not as variable latency. Local reaction is under
300 ms in every case. The acceptance box asks for these two measured
separately, and they now are — but it also asks for reconnection, catch-up and
periodic recovery on a live account, which remain covered only synthetically,
so the box stays open.

### One notification was never delivered

The `--check-renewal` run failed on its first sample with `no matching
notification-triggered delta within deadline`, against a 90-second deadline and a
typical delivery of 30 seconds. The change itself was acknowledged by the provider
in 277 ms, so the write happened and the notification did not arrive.

A discriminating retry was pre-registered before it was run: if the plain
three-sample check failed too, immediately afterwards and with the same
back-to-back subscription pattern, the cause would be subscription interference
rather than delivery. **It passed, all three samples.** The interference
hypothesis is refuted and the miss stands unexplained.

The final tally is one lost notification in eleven live samples. That is a real
rate on a small sample, not a bound, and it is recorded rather than retried away.
What it argues for is the clause the acceptance box already contains: push cannot
be the only refresh mechanism, and periodic recovery is not belt-and-braces. In
the shipped daemon it is not, because the account polls every 30 seconds, so a
dropped notification costs bounded staleness rather than a stale mount. The
validator disables polling on purpose, which is why it fails hard where the
product would not.

### Uploads in a dedicated folder

Multi-part upload with independent readback; a create refused against an
existing name (`Conflict`); an empty file; a conditional replacement of the
run's own fixture; an old revision refused (`Conflict`); and a competing edit
introduced after all replacement bytes were staged but before final commit,
which produced `VerifyRequired` and then `Conflict` rather than a lost update.

### Namespace mutations in a dedicated folder

Durable folder creation; Unicode rename then move with byte readback; a
colliding rename that preserved both files; a stale rename refused; conditional
removal of a run-created file; a stale delete that preserved the newer revision;
and folder rename plus move with an existing child read back intact.

### Writable mount — real application saves

A separate application process wrote through the mount into a run-owned folder,
including a name with spaces and umlauts:

| generation | size | local save | note |
| ---: | ---: | ---: | --- |
| 1 | 131,071 B | 7.0 ms | direct save, `fsync` |
| 2 | 262,177 B | 6.6 ms | direct save, `fsync` |
| 3 | 65,537 B | 6.7 ms | **in-place shrinking truncation**, `fsync` |
| 4 | 196,613 B | 506 ms | atomic replacement, old descriptor preserved |
| 5 | 229,379 B | 463 ms | atomic replacement, old descriptor preserved |
| 6 | 294,911 B | 752 ms | replacement of an online-only source after remount |

Rename cost 5.6 to 6.5 ms. Nine upload receipts, three conditional source
cleanups, independent cloud checks matched, and the fixture survived a remount
with reopened metadata and journal.

**Truncation was named by the box and covered by nothing.** The first run of this
sequence exposed it: the application script wrote each generation from offset
zero and then called `truncate(size)` at exactly the size just written, so the
call was a no-op every time, and the one generation that shrinks did so by
*atomic replacement* — a different path that never reaches `setattr`.

Generation 3 above now shrinks the file in place, 262,177 to 65,537 bytes, on an
open descriptor followed by `fsync`. It went through `setattr`'s `fh` branch into
writeback, uploaded, and `readback_verified` confirmed 65,537 bytes by an
independent cloud read. Removing the `truncate()` makes the fixture fail;
restoring it passes.

The first attempt at this failed, and the cause was mine rather than the
product's: the two application scripts share one generation numbering, and adding
a direct save collided with the replacement sequence's `data(generation-1)`
assertion. The failure is worth recording because of what it proved on the way
past — the three direct saves, the shrink among them, had already uploaded and
verified before the replacement stage aborted.

### What this run changes, and what it does not

Proven live: the conservative read preconditions, shared read-session setup,
directory freshness through a mount, push delivery separated from local
reaction, subscription renewal at the real 50-minute boundary, the upload
conflict matrix, the namespace conflict matrix, and application saves with
in-place truncation and atomic replacement across a remount.

Still open on this account: bounded sequential windows and session renewal read
off a live mount rather than a direct-to-adapter check, live reconnection and
catch-up, consent expiry with visible reauthentication, and the 24-hour
sustained run. Token *refresh* is separately evidenced by the installed daemon,
which has refreshed hourly for a day and a half without intervention; consent
*expiry* is a different event and has not been observed.

### Subscription renewal at the real boundary

The `--check-renewal` run held one Socket.IO subscription for
**2,999,973 ms — 49 minutes 60 seconds —** then reconnected through the renewed
subscription and observed a fresh change in a notification-triggered delta
30,441 ms later. Its three pre-renewal samples delivered in 32,680, 30,942 and
32,330 ms.

Across every live sample in this run, delivery sits between 30.0 and 32.7
seconds. Eleven samples is not a distribution, but nothing in them looks like
variable latency; it looks like a fixed cadence with one drop.

## A folder's eTag ignores its children (2026-09-09)

Measured before designing `rmdir`, because it decides whether the feature can be
built safely at all. Graph's DELETE on a folder is **recursive**: it removes
whatever the folder contains. POSIX `rmdir` promises the opposite, refusing a
non-empty directory, so offering that promise over Graph means checking emptiness
and then deleting under a precondition that fails if the folder changed in
between.

The prediction recorded before the run was that a folder's eTag *does* move when
a child is added, because `childCount` is part of the folder item. **It was
wrong.** Two runs, one folder each, reading the parent before a child was created,
immediately after, and again sixty seconds later:

| reading | eTag | mtime |
| --- | --- | ---: |
| empty | `{1AB03CEF-…},2` | 1788930707 |
| immediately after a child | `{1AB03CEF-…},2` | 1788930707 |
| sixty seconds after | `{1AB03CEF-…},2` | 1788930707 |

Byte-identical in all three, and the children listing confirms the child exists.
The first run showed the same on a different folder.

**The consequence is the useful part.** `If-Match` on a folder's eTag cannot close
the window between an emptiness check and a recursive DELETE. A *delayed* update
would not rescue it either — it would let the precondition pass at exactly the
moment it needs to fail. Any `rmdir` built on Graph therefore carries a residual
window in which a concurrently created child is destroyed by a delete that
believed the folder was empty.

That window can be narrowed to a single round trip and the loss can be detected
afterwards through the delta feed, with OneDrive's recycle bin as the recovery
path. It cannot be closed with a precondition, and the design must not be written
as though it can. `folder_etag_and_mtime_ignore_their_children` asserts the
measured behaviour so that a provider change is noticed rather than silently
making the hazard obsolete — or the design unsound.

It also bears on change detection more generally: a mount cannot learn that a
directory's contents changed by watching the directory's own item.

### Read-session behaviour on a live mount — two of three claims, and one that stayed at zero

The previous read-session entry above recorded `conditional_windows: 0` and
`renewals: 0` and argued that neither number measured the code: the
adapter-level validator has no content cache, so staging never exists and the
window path cannot run, and it finishes long before a 60 s lease could expire.
The acceptance box was left open for exactly that reason. This run reads the
counters off a live mount of the real business drive, where both conditions
exist. Registered beforehand in
[`benchmarks/live-read-session-counters.json`](benchmarks/live-read-session-counters.json).

| counter | arm A, path off | arm B, path on |
| --- | ---: | ---: |
| `setups` | 0 | 1 |
| `conditional_ranges` | 0 | 1 |
| `conditional_windows` | 0 | **3** |
| `renewals` | 0 | **0** |
| `fallback_ranges` | 0 | 0 |

Both arms read 48 MiB of a 663 MiB file — a 32 MiB sequential prefix, an interior
range, then a 70 s pause with the handle open, then a range near the end. The two
arms read *different* files of byte-identical size, because a single file would
have left arm B reading blocks arm A had already cached, issuing no provider
requests at all. Arm B's cache grew by 13 blocks and 50.7 MiB against 48 MiB
requested, which is how the counters are attributable to the workload rather than
to a cache hit.

**The bounded-window path runs.** `conditional_windows: 3`, one per read phase,
is the first observation of that path anywhere. The zero in the earlier entry was
a property of that harness, and this confirms the reading given there rather than
overturning it.

**Renewal did not happen, and the reason is not yet established.** The pause
outlived `SESSION_LEASE` by ten seconds with the file still open. `setups` stayed
at 1, so no second session was opened, and the read after the pause did reach the
provider: 798 ms to first byte against 5.7 ms for the prefix. Two explanations
survive. Either the window path serves ranges without passing through the
bind/renew accounting at `read_sessions.rs:189` and `:267`, so a renewal happens
uncounted; or no renewal was needed, because `SESSION_LEASE` is a local 60 s bound
while a Graph signed URL ordinarily outlives it, in which case the workload never
reached the condition and the code is not at fault. Separating them needs a pause
longer than the provider URL's own lifetime, plus instrumentation of whether the
post-pause request carried a re-bound URL. Neither has been done.

**On speed, this run says almost nothing.** Subtracting the 70 s pause leaves
about 11.8 s of reading in arm A against about 4.7 s in arm B for the same 48 MiB.
That is one run per arm, on two different files, against a provider whose
throughput is not controlled. It is a direction and not a result, and it is
recorded here only so that it is not later mistaken for a measurement. The 8x
figure in the entry above remains an adapter-level number.

**The box stays open.** The registered rule required shared setup, bounded windows
and safe renewal together. Two now have live evidence; the third has a zero whose
meaning is unknown, which is not the same as evidence of absence and is certainly
not evidence of presence.

Two corrections to this run's own method, recorded because the artifact is the
place for them. The registration said both arms would read the same file, which
would have made the comparison meaningless for the reason given above; the
two-file design replaced it, and with it the registered byte-identity check, which
two different files cannot satisfy. This run therefore adds no mount-level
byte-correctness evidence — that still rests on the adapter-level
`all_samples_match`. The registration also predicted a `graph_get_attempts`
difference, which `cirrove status` does not report; that prediction was
unmeasurable as written.

The optimized path remains off by default. It is selected here only by an explicit
opt-in that `accounts::provider` reads, so that this measurement was possible
without changing what the daemon does for anyone who has not asked for it.

### The renewal zero was the workload, and the counters could not have said so

The entry above left `renewals: 0` with two candidate explanations and no way to
choose between them. Both were wrong, and more usefully, the counters as they
stood could not have distinguished them from a third possibility. Two holes:
`window()`'s `State::Fallback` arm served windows without touching any counter,
and reads served outside the session paths were outside `read_path` altogether.
A zero meant "no renewal", "a renewal nobody counted" or "a read the session
never saw", with nothing to separate them.

`fallback_windows` now covers the first hole, and the adapter's `graph_gets` and
`content_gets` are surfaced through `cirrove status` for the second.
`a_fallback_session_reports_the_windows_it_serves` fails 0 against 2 without the
increment.

| counter | arm C, idle pause | arm D, continuous |
| --- | ---: | ---: |
| `setups` | 1 | 1 |
| `renewals` | 0 | **1** |
| `conditional_ranges` | 1 | 1 |
| `conditional_windows` | 3 | 8 |
| `fallback_windows` | 0 | 0 |
| `content_gets` | 5 | 11 |

Arm C repeats the earlier workload on a third cold file with the counters in
place. `fallback_windows: 0` **refutes the reading taken from the code**, which
was that the session had degraded to fallback and could therefore never re-bind.
It had not. But `content_gets` rose by 5 against four session operations, so a
fifth read reached the provider through a path no session counter covers. That is
the read after the pause. The session was never asked for those bytes, so its
expired lease was never consulted, so nothing renewed.

Arm D replaced the idle pause with 90 seconds of continuous paced reading, 312
reads, on a fourth cold file. `renewals: 1`. Renewal was never broken, and
`SESSION_LEASE` was never the obstacle; an idle handle was. The lease is a local
bound the code checks itself, so had the session been asked for bytes after it
expired, it would have re-bound whatever the provider URL's own lifetime was —
which is why that second candidate explanation was never as plausible as it read.

A smaller correction falls out of the unit test. `setups` counts the attempt made
from `Cold`, not a binding that succeeded: a session that immediately falls back
still reports `setups: 1`. The claim that shared setup is established rests on
`conditional_windows`, which requires `State::Bound`, and not on `setups`.

**The box still does not close.** All three of ADR 0004's behaviours now have
live-mount evidence, which is new. But the registered rule also required a
byte-correctness check on the mount, which the two-file design made unsatisfiable
and which no run has since supplied; and the box's first clause, that per-cache-block
Graph metadata checks are gone from the fast path, is not established by a
`graph_gets` figure that also counts unrelated adapter traffic. Two specific
things are missing, and they are the two things to do next.

### Catch-up after a reconnection, and the periodic recovery refresh

The push entry above ends by naming what it could not show: catch-up of changes
made while disconnected, and periodic recovery checks. Its renewal sample made
its change *after* reconnecting, so no run had yet made a change during a gap.
Both mechanisms are in the code — `ChangeHintSender::connected` bumps the
generation, and the engine polls every `poll_seconds` — and neither had been
observed. Registered beforehand in
[`benchmarks/live-catchup-and-recovery.json`](benchmarks/live-catchup-and-recovery.json).

| phase | mechanism enabled | delta after enabling | entry listed after delta | connects | listings before delta |
| --- | --- | ---: | ---: | ---: | ---: |
| reconnect | subscription connects; poll set to 3600 s | **408 ms** | 206 ms | 1 | 0 |
| periodic | nothing connects; poll at the shipped 30 s | **29,421 ms** | 307 ms | 0 | 0 |

Each phase disables the other, and each ran against a fixture folder changed
through Graph while the mount was idle. Catch-up is a delta request a
reconnection triggers rather than a wait for a delivery, and it shows: 408 ms
against the 30.0–32.7 s the provider takes to deliver a push. The periodic figure
is one poll interval, which is what a 30-second poll should look like when it is
the only thing running.

**Two designs failed before this one, and the second is worth keeping.** The
first held the change invisible by listing the mount every 200 ms; the folder
appeared during the hold with nothing connected and the poll an hour away. That
reads as an unknown third refresh path until the cause becomes clear — the reads
themselves. An actively viewed directory revalidates, which is what the freshness
entry above exists to measure, so the observation produced exactly what it was
meant to exclude.

The second removed the reads and asserted only that no delta ran. It failed with
zero deltas and **eleven directory listings in sixty seconds**, on a mount nobody
was touching. `activity.rs` sets `LEASE` to 60 s and `INTERVAL` to 5 s: a
directory stays active for a minute after it is used and is refetched every five
seconds throughout. Twelve refreshes in a sixty-second window is that mechanism,
exactly.

That is a fact about the product rather than about the fixture, and it is the
more useful of the two: **for a directory somebody is looking at, a remote change
is found within about five seconds**, long before catch-up or the poll would
matter. Neither of those two mechanisms is what a person watching a folder
actually experiences. The run now waits for `directory_freshness().active` to
reach zero before changing anything, and attributes a discovery to the provider
call that produced it rather than to visibility, which all three paths can cause.

**The box does not close here.** Its push clause still carries the one
notification in eleven that was never delivered and remains unexplained. What
this run adds is a measured bound on that miss: with no subscription connected at
all, the periodic refresh found an untold change in 29.4 seconds.

### The same file through two cold mounts, with the path off and on

Two things were still missing after the counters were read off a live mount. The
two-file design there made the registered byte-identity check unsatisfiable, so
no mount-level byte evidence existed; and its `graph_gets` figure counted the
adapter's lifetime traffic, which cannot speak to a clause about per-cache-block
checks. Both are answered by giving each arm its own engine directory, and so its
own empty content cache, and its own adapter sampled around the read alone.
Registered beforehand in
[`benchmarks/mount-level-read-bytes.json`](benchmarks/mount-level-read-bytes.json).

| file | arm | content GETs | Graph metadata GETs | wall clock |
| --- | --- | ---: | ---: | ---: |
| 41,918,278 B | conservative | 10 | 22 | 10.1 s |
| 41,918,278 B | optimized | 4 | **4** | 2.9 s |
| 9,402,197 B | conservative | 3 | 7 | 3.2 s |
| 9,402,197 B | optimized | 2 | **3** | 1.6 s |

SHA-256 identical between the arms at both sizes, read end to end through the
kernel mount. The optimized arm established a bound session and served bounded
windows; the conservative arm did neither, which is asserted rather than assumed,
because a byte match between two arms that took the same route would say nothing.

The second size was not in the registration and is the reason this says anything
about cache blocks. One size cannot separate "per block" from "more work for a
bigger file". Conservative Graph metadata requests track content requests at
about two per block — 22 against 10, and 7 against 3, both close to `2n`. The
optimized path does not: 4 against 4, and 3 against 2. The conservative cost
grows with the number of blocks and the optimized cost does not, which is the
clause stated as the box states it.

Timing is recorded and claims little: one run per arm against an uncontrolled
provider is a direction. The request counts are the durable part, being
structural rather than timing-dependent, and they reproduce across a four-fold
difference in size.

**Every clause of this box now has live evidence, and it still does not close.**
Not for want of a measurement: `conditional_reads` is `false` by default, so a
shipped daemon still performs exactly the per-block checks measured absent above.
What remains is the decision to turn it on, and that is not a measurement's to
make.

> **Closed on 2026-09-10.** The owner made that decision on this evidence and the
> default is now `true`. `an_adapter_built_the_ordinary_way_takes_the_session_path`
> asserts it against the constructor rather than the builder, and fails with the
> old default. The fixture that every other read-session test uses no longer asks
> for the path by name, so a regression in the default cannot hide behind them.
> `CIRROVE_CONSERVATIVE_READS=1` is the route back, and
> `accounts::conservative_read_provider` keeps the control arm nameable so future
> A/B runs do not inherit whatever the default has become.

**One finding outside the box.** The first attempt failed with "remote item not
found" because the fixture built its scope from `account.drive.id`. This account
holds 42 nodes in its own drive and 183,960 in a linked collection, so a check
that silently assumes the selected drive addresses 0.02 percent of what is
mounted. The fixture now takes the collection explicitly. Milestone 4 carries a
box for linked folders; this account is already an instance of it, and any
measurement written against the account drive alone will keep missing it.

### Navigating a real collection while it is being indexed

The evidence for this box was a fixture asserting that cached navigation stays
under 500 ms while committed changes are applied. That is true and narrow: it is
a claim about navigation that is already cached, in a fixture's library. This
run mounts the linked collection holding this account's 184,000 items with an
empty engine directory, so the index really is built from nothing while the
directory tree is walked. Registered, with its own irregularity recorded, in
[`benchmarks/live-navigation-during-indexing.json`](benchmarks/live-navigation-during-indexing.json).

| phase | directories | p50 | p95 | max | over 500 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| indexing only | 132 | 192.1 ms | 317.0 ms | 523.3 ms | 1 |
| indexing and a competing download | 243 | 210.5 ms | 435.3 ms | 834.5 ms | 6 |

All 375 samples were taken while the collection was still indexing, on 375
directories none of which had been visited before, with no failed listing.

**A companion run reported p50 1.3 ms, and it is not evidence for this box.** It
re-listed the mount root every 250 ms. A directory listed that often stays
active, and an active directory is refetched in the background every five
seconds, so that loop measured a hot directory rather than navigation. The gap
between those two numbers is a factor of 150, and the box's wording — responsive
navigation *during initial indexing* — is about the larger one. The first design
was written before that was obvious; recording it is cheaper than someone
rediscovering it.

**The box stays open, and now for a stated reason.** The median is comfortable.
The tail is not: one sample in 132 crosses the 500 ms the existing fixture
asserts against, and six in 243 do once a download competes. The competing
transfer moves p95 by a factor of 1.37 and the maximum from 523 ms to 834 ms, so
it degrades excursions rather than the median. Anyone working on this should be
measuring the tail under a competing transfer.

Two notes on method. The exploratory run measured p50 192.081 ms over 99
directories and this one 192.12 ms over 132, on independent cold mounts, which is
closer agreement than a single run would justify claiming. And these runs were
made before anything was registered, which is not the discipline this repository
asks for; the registration says so rather than presenting derived predictions as
foresight.

### A mounted view following remote creates, moves and deletions

Provider-level mutations were already covered. Whether the filesystem somebody is
looking at follows them is a different claim, and one a provider-level check
cannot make: a provider can accept a rename the mount never reflects, and nothing
in that check would notice.

| remote operation | visible in the mounted view after |
| --- | ---: |
| create a folder | 5,058 ms |
| rename it | 4,654 ms |
| delete it | 4,254 ms |

All three land within four to five seconds, which is not a coincidence and not
the notification path: it is the five-second activity revalidation interval from
`activity.rs`, reached because the fixture is watching that directory and so
keeps it active. A directory nobody is looking at would follow the same changes
by catch-up or the thirty-second poll instead, both measured separately in the
entry above.

The rename check requires both halves — the new name present *and* the old one
gone. A view that shows the new name and keeps the old has followed nothing; it
has added.

**Not covered: edits.** The box names creates, edits, moves and deletions, and a
content change to an existing file goes through the upload path rather than a
namespace mutation. Three of four is what this run establishes.

One method note. The first attempt failed with `remote item or destination
changed`, because the rename's precondition used the node returned by creation.
A conditional mutation against a validator that has since moved on is refused as
a conflict that never happened, so the precondition now comes from a fresh read
taken immediately beforehand.

## A save on a filesystem with no free block

`docs/benchmarks/full-disk-journal-errors.json`, 2026-09-10, on a 64 MiB
loop-backed ext4 with reserved blocks set to zero. Root was needed once, to
attach the loop device and mount it.

The journal was driven directly, with no provider and no credentials. A working
file was sealed while there was still room, the filesystem was then filled to
its last block, and an ordinary edit was attempted. That the filesystem was
genuinely full is asserted outside the journal: a 64 KiB write to a new file on
the mount fails with `errno 28` before any journal error is trusted.

The edit failed at `write_working`, and it failed as `JournalError::Storage` --
*"local upload storage is unavailable"*. That names no action. The `DeviceFull`
variant, added precisely so a full disk would not be confused with a full
budget, was never reached, because `write_working` persists metadata through
SQLite before it writes a byte and `From<rusqlite::Error>` mapped every SQLite
failure, `SQLITE_FULL` included, to `Storage`. The mapping from `ENOSPC` to
`DeviceFull` existed and was correct; nothing on a real filesystem arrived at
it.

`journal.rs` now recognises `SQLITE_FULL`, and the two SQLite I/O reports for a
store that could not take the bytes, as `DeviceFull`. The same run then reports
*"the disk holding Cirrove's local state is full; unsent changes are kept, but
nothing can be saved until space is freed on that filesystem"*. The trade is
recorded in the artifact: an I/O error carries no errno, so a write failure that
is not about space is now also reported as a full disk.

Preservation held on the same device, before and after the change: the payload
sealed before the disk filled read back byte for byte, the working copy was
still marked dirty, and both were readable while the filesystem was still full.

What is not covered: this is the journal's save path. Whether the message
reaches a person through the daemon's own reporting was not measured.

## Whether a refused save can be explained by anything but the kernel

Same day, following the run above. `writeback.rs` mapped both no-space
refusals to `ENOSPC` with a comment saying the difference "is reported through
status, where it can say which one it is". `AccountStatus` had no such field
and no code path filled one. The comment described an intention.

`ENOSPC` is the right answer to give an application -- it is what an
application can act on -- and it is also everything the application learns. A
full budget and a full disk have opposite remedies: one clears itself as
uploads drain, the other never does. "No space left on device" on a filesystem
with gigabytes free reads as a defect in Cirrove.

The refusal is now recorded where every save already passes:
`Writeback::local`, one choke point rather than the twenty `map_err(error)`
sites around it. It is kept on the `Engine`, which survives a remount, and not
on the write workers, which do not -- failing saves can themselves provoke the
remount that would otherwise erase the answer. `cirrove status` reports it per
account as `save_refusal`, with `kind` being `budget` or `device` so a caller
decides on a word rather than by parsing prose.

`real_a_refused_save_is_reported_as_a_budget_and_not_only_as_enospc` drives a
real mount into its budget through the kernel: it asserts the write still
fails with `ENOSPC`, that at least one earlier write was accepted -- a mount
refusing everything would otherwise satisfy the rest for the wrong reason --
and that the engine names the budget. It fails without the recorder.

What is not covered: no run has driven a mount on a physically full
filesystem. The device case shares the choke point, the recorder and the
classification, and `only_the_two_no_space_refusals_are_recorded_and_they_stay_distinct`
covers the mapping, but the journey is proven for the budget only.

## An acceptance assertion that fails about one run in eight

`docs/benchmarks/strong-workload-rss-flake.json` and, superseding most of it,
`docs/benchmarks/rss-flake-under-load.json`. 2026-09-10. Found while checking
that two branches worked together, not looked for.

`real_mounted_strong_read_workload` fails intermittently on
`whole-file-sized service RSS growth`, the assertion that the service's
resident memory grows by less than 256 MiB across a workload that reads a
256 MiB file sparsely and 1 GiB sequentially.

It is not caused by recent work. The same rate appears on the branch
combination, on plain `main`, and on the commit before the read-session
default flip.

**The first explanation was wrong, and backwards.** Thirty runs taken while
the machine was compiling gave three failures; twenty taken while it was idle
gave none, and load sensitivity went into the record as a suggestion. Ninety
further runs across three arms say the opposite: sixteen CPU-bound processes
took the failure rate from 8 in 60 to **0 in 30**, and p95 from 272-289 MiB
down to 202 MiB. Load suppresses it. The earlier zero needs no explanation
beyond chance -- twenty draws of a one-in-eight event come up empty about
seven percent of the time.

**tmpfs was a real violation and a false lead.** `TMPDIR` was unset and `/tmp`
here is a 31 GiB tmpfs, which this repository's discipline forbids for exactly
this kind of measurement; the fixture mounts, caches and stages under its
tempdir. Predicted before running: tmpfs fails, disk does not. Disk failed
too, 3 of 30 against 5 of 30, and tmpfs's median was the *lower* of the two.

**What it actually is.** Peak growth over ninety runs spans 127 to 301 MiB
with a median of 162. The limit sits inside the natural spread of the
measurement, in its upper tail. This is not an external condition intruding on
a stable number; the number itself varies by a factor of 2.4.

Two things were fixed along the way, both in the measuring rather than the
measured. A failing run printed no figures at all, because the report is built
after the assertions -- so the first distributions described passing runs only,
and their "nothing reached the limit" line was censoring, not a finding. The
assertion now states how far over it went, which also means a red CI build
stops saying `whole-file-sized service RSS growth` and nothing else. And a
striking gap between the highest pass (255.4 MiB) and the lowest failure
(261.2 MiB) was nearly written up as bimodality; it is the cutoff itself, since
every run under 256 is recorded as a pass by definition.

Nothing in the code under test was changed and the limit was deliberately not
moved. What remains is a choice, and it is not a measurement's to make: treat
the 2.4-fold variance as the defect and find what holds buffers live, or set
the limit from the observed distribution with a stated margin. Raising the
number until the red goes away, without saying which, would be worse than
either.

A mechanism the data supports without establishing: `peak` is sampled every
50 ms, so a slower run is sampled *more* and should catch more high moments --
yet loaded runs peak lower. That points at real memory behaviour rather than
sampling luck. The concurrent phase opens 32 readers at once, and under
contention those serialise with fewer 4 MiB buffers live together. Nothing
here instruments what is resident, so that stays a candidate.

## The memory assertion was measuring glibc

`docs/benchmarks/rss-variance-by-phase.json` and
`docs/benchmarks/rss-allocator-arenas.json`, 2026-09-10, following the two
artifacts above.

The intermittent `whole-file-sized service RSS growth` failure is not a
property of the code under test. It is glibc malloc holding freed read
buffers.

Two steps got there. The first localised the variance: across sixty
instrumented runs the peak is owned by the 1 GiB sequential phase in **all**
of them, passing and failing alike, and every other phase is flat to within
1.6 MiB. That killed the explanation I had been carrying -- 32 concurrent
readers overlapping -- since the concurrent phase is the second most stable
in the workload.

It also took away every remaining candidate, because the service does the
same thing every run: 20 content GETs, 18 validated windows, a 64 MiB
staging peak, identical in all sixty. Work identical, memory not.

The second step tested what was left. The crate uses the system allocator,
and glibc creates up to eight arenas per core -- 128 on this machine. A block
freed by one thread returns to that thread's arena rather than to the OS, so
the same work leaves a different amount resident depending on how a
work-stealing runtime spread it. `MALLOC_ARENA_MAX` tests that without
touching a line of code:

| | default | `MALLOC_ARENA_MAX=1` |
|---|---|---|
| failures | 7 / 40 | **0 / 40** |
| sequential median | 166.4 MiB | **45.2 MiB** |
| sequential max | 302.4 MiB | 47.3 MiB |
| **spread** | **169.2 MiB** | **3.0 MiB** |

Both arms report the same 20 content GETs, 18 validated windows and 64 MiB
staging peak in every one of the eighty runs. Capping arenas changed nothing
the service does.

The prediction that failed is the informative one. I expected retention to
cost mainly at the tail. It costs 121 MiB at the **median**: this workload
needs about 45 MiB and the default allocator holds three to seven times that
in every single run, not only in unlucky ones.

**The part that is not about the test.** `cirroved` links the same allocator,
runs the same multi-threaded runtime, and nothing caps its arenas. If the
mechanism carries, a daemon reading large files holds several times the
memory it needs, and milestone 3's bounded-memory box is asking a question
this fixture was never able to answer.

What this cannot show: `rss_bytes()` reads `/proc/self/status`, so every
figure covers the test process as a whole -- service, loopback HTTP server
and the runtime under both. Which of them owns the retained blocks is not
established, and a shipped daemon has no loopback server in its address
space. The mechanism transfers; the numbers do not.

Nothing was changed and the limit was not moved.

## The daemon has it too, and it accumulates

`docs/benchmarks/daemon-allocator-arenas.json`, 2026-09-10, on the user's own
account with their standing permission for read testing. Four files, 475 MB,
read through the real mount and served entirely from the on-disk cache —
zero provider content requests in all six passes.

Both daemons restarted, then an identical unmeasured warm-up, then two
measured passes each:

| | default arenas | `MALLOC_ARENA_MAX=1` |
|---|---|---|
| resting after warm-up | 182.4 MiB | **104.6 MiB** |
| pass 1: growth / residue | +11.0 / +11.0 | +0.0 / +0.0 |
| pass 2: growth / residue | +20.4 / +17.8 | +3.3 / +3.3 |
| resting after both | 211.3 MiB | **107.9 MiB** |

The default daemon grows with read work and **returns essentially none of
it**. Peak and residue are the same number in almost every pass, which is
why the prediction that they would differ holds only degenerately: there is
nothing to separate.

The user's own daemon, running since their restart rather than freshly
warmed, sat at 288.9 MiB and went to 338.4 on a single pass, keeping all of
it.

**Both registered magnitudes were wrong.** I predicted a per-pass residue of
at least 100 MiB in the default arm and a per-pass difference of at least 50
MiB between arms; the real per-pass figures are 11-20 MiB and 11-15 MiB. The
effect is cumulative, not per-pass, and describing it that way is both more
accurate and more concerning: 77.8 MiB apart after a warm-up, 103.4 MiB
apart two passes later, on a daemon that runs for days.

What this does not settle: every read came from cache, so nothing here
speaks to memory while downloading. The resting difference after warm-up
conflates retention with whatever else differs between two fresh daemons;
only the per-pass growth is a clean paired comparison. And
`MALLOC_ARENA_MAX=1` is not obviously the right cap — one arena serialises
allocation across every runtime thread, and no measurement here asked what
that costs in throughput.

Nothing was changed. The drop-in was removed and the daemon restarted;
`/proc/<pid>/environ` carries no `MALLOC_*` and the account reports ready,
mounted, 184,011 items.

The consequence for milestone 3 is not optional: the same daemon doing the
same work rests at 108 MiB or 211 MiB depending on a setting nobody has
chosen, so a bounded-memory box cannot be answered without naming the
allocator.

## Pinning on a real drive, and a renewal the provider performed

`docs/benchmarks/live-offline-pinning.json`, 2026-09-11, on an isolated
validation connection to the user's business drive with their permission.

Every pinning test uses a fixture provider, and a fixture cannot produce what
a real drive does: content revisions that change block keys, a linked
collection whose scope is not the account's own drive, a size the index and
the provider disagree about. So the five milestone 3 rows all carried the
same last clause — no measured evidence on a real account.

One fixture folder, two generated files, one of them pinned through the same
request path `cirrove pin` uses:

| | |
|---|---|
| reserved | 9,000,096 bytes |
| resident | 9,000,096 bytes |
| blocks | 3 |
| provider content requests for the pinned read | **0** |
| for the unpinned control | **1** |

`reserved` equals `resident` exactly, and both are the file's 9,000,000 bytes
plus three block digests at 32 each. That is the reservation correction made
the day before — reservations were made in logical bytes while the cache
stores a SHA-256 per block — arriving at the right answer on a real drive.

Offline is established by counting rather than by severing the connection: a
read that makes no provider request cannot depend on one. The unpinned
control is what makes that mean something; without it a warm cache would look
identical.

**The subscription renewal, separately.** The notification validator held a
real Socket.IO subscription for its full lifetime, Microsoft renewed it, and a
change made afterwards arrived through the renewed connection. That is a
renewal the provider performed rather than one a fixture simulated, and it is
what the milestone 1 push row had never had.

What none of this closes: recursive folder pinning is still fixture-only,
behaviour as the cache budget fills is not built, and the one notification in
eleven that was never delivered is still unexplained.

## A CI failure that did not reproduce

`cached_navigation_survives_stalled_reads_and_metadata_restart` failed once in
CI on 2026-09-11 with `Resource temporarily unavailable` at the point where the
test drops an engine and rebuilds one on the same state directory — the owner
lock still held.

It is recorded because a single red run is easy to wave away and this one sat
on a branch that had changed engine lifetime handling, which is exactly the
shape of thing that would cause it.

It did not reproduce: 0 of 10 runs of that test alone locally, 0 of 6 runs of
the whole target in parallel, and 0 occurrences across four subsequent CI runs
of the same branch. It had never failed on `main` in the preceding eight runs
either. One occurrence in five is not enough to act on and not enough to
dismiss, so it is written down rather than decided.

## A folder's eTag moves right after it is created, and a fix relied on it not moving

Found while verifying a fix on the user's live drive, after that fix was committed
with a green suite and installed on a running daemon. It was wrong, and the way it
was wrong is the useful part.

The change let a folder removal be queued behind its own creation, with the real
identity and ETag substituted from the creation's receipt before the DELETE goes
out. That machinery already existed for file relocation and file removal; folder
removal had simply never been listed. Adding it made `mkdir` followed quickly by
`rmdir` stop answering `EINVAL`.

It also stopped the deletions from happening.

**The measurement.** A sweep of create-then-remove at fixed delays through the
mount, three runs per delay, then the mutation journal read afterwards:

| chained to its own creation | outcome |
| --- | ---: |
| yes | 14 of 14 `Conflict` |
| no | 5 of 5 `Applied` |

Every chained removal lost. `rmdir` had already returned success to the caller, so
fourteen empty folders stayed in the account while the mount showed them gone.

**The cause, read off the store rather than assumed.** The creation receipt and
the settled item, same folder:

```
receipt    "{B229781C-A6AB-467E-B6C9-E7E4778B3B91},1"
delta feed "{B229781C-A6AB-467E-B6C9-E7E4778B3B91},2"
```

Same GUID, version bumped. OneDrive moves a folder's eTag immediately after
creation, so a DELETE conditioned on the create response loses its precondition.

This does not contradict `folder_etag_and_mtime_ignore_their_children`, which
measured that a folder's eTag does *not* move when a child is added. Both are
true and they constrain different things: a folder's eTag is useless as a
precondition against its contents, and stale as a precondition from its creation.

**Why the suite did not catch it.** The synthetic provider echoed the create
receipt's eTag straight back into its stored node, so it accepted exactly what a
live drive rejects. It now stores a moved eTag, and the test that would have
caught this asserts the outcome rather than the errno: after the dust settles the
folder is gone from the provider and nothing sits in `Conflict`. Re-chaining makes
it fail on precisely that.

**What shipped instead.** `Writeback::rmdir` refuses the whole unsettled window
with `EBUSY` -- not now, try again -- and builds the removal from the object's
current remote node once the creation has settled. `EINVAL` is gone either way; it
is gone by refusing honestly rather than by succeeding falsely.

**The second finding.** Fourteen namespace changes sat terminally stuck in a live
journal and no status field said so: a conflict hid the directory locally, left it
remotely, and reported nothing. `AccountStatus` now carries `stuck_changes`, and
the daemon on that drive reported `14`.

**And the way out, measured on the same fourteen.** `cirrove discard-stuck`
abandons a removal the provider never took. It discards rather than retries: a
conflict means the remote moved, and re-sending a delete against whatever is
there now is how a stale intent destroys someone else's change. Run against the
live drive:

| step | result |
| --- | --- |
| `discard-stuck` | abandoned 14; `stuck_changes` 14 → 0 |
| folders back in the mount | 14 of 14 |
| second `rmdir` | 10 applied, 4 conflicted again |
| their local ETags | `,1` while the delta feed already held `,2` |
| `discard-stuck` again, then `rmdir` | 4 of 4 applied |

So a discard restores *visibility*, not *freshness*. The restored object keeps
the ETag it held when the removal was built, and a second attempt made before the
delta feed catches up is refused for the original reason -- and is itself
discardable. Making the discard follow the remote was tried and does not help:
the node it would follow is the one this journal stored, which is the stale one.
Refreshing from the provider is the feed's job, and doing it inside a discard
would be a second, worse copy of it.

Final state of that drive: no leftovers, 192 mutations, all applied.

## A linked folder into a second drive, on the real account

**2026-09-16, the owner's account, developer install on Arch.** This was never
arranged: the account's `Dokumente` folder turned out to be a `shortcut` node
whose target is a second collection's root, so every day's work has been going
through a linked folder into another drive without anybody writing it down. The
matrix called that row *fixture*.

Checked through the link, with the owner at the machine:

- **Traversal and read.** `Dokumente/Unternehmen/Umlaufbeschlüsse/20220408
  Umlaufbeschluss goodguys.pdf` reads back `%PDF-`, 139,703 bytes, in a file
  manager and from the shell.
- **Keeping offline.** Kept from the Files context menu; the daemon recorded one
  pin of 139,735 reserved bytes and `kept_generation` moved to 2. The badge
  appeared and the menu switched to its un-keep wording.
- **Write.** A 48-byte throwaway file created inside the linked folder was
  uploaded, and the provider reported it back through the delta feed.
- **Delete.** Removed through the link; gone from the mount, no failed uploads
  and nothing stuck. Nothing of the owner's own data was touched.

**It found a defect, which is the reason to write this down rather than tick a
box.** `relative_path` walked a node's ancestors until it reached the account's
configured root, and this account has two. Every item in the linked drive walked
up to a parentless node that did not match and resolved to no path at all, so
`cirrove pins` named the file `01YQR2QYPXJNXJZ7LXENA2KXH77S2VBEFB`, and refused
changes and failed saves in that drive would have been just as nameless. A node
without a parent is a drive root, whichever drive it is; fixed with four tests,
two of which fail without it. Recorded because a row that reads *real* should
say what became real and what broke on the way.

**Still fixture, and not claimed:** duplicate links to one target, a link whose
target moves, a link whose target is deleted, folder-only access, and per-item
permissions. One linked folder that works is not the row.

## A pin that said "database is locked", and the lock upgrade behind it

**2026-09-16.** `real_a_recursive_pin_keeps_the_files_under_a_folder_readable_offline`
failed inside a full `scripts/check.sh`, twice in five runs, and would not fail
on demand: not alone, and not four times in its group under the environment
`check.sh` gives it. It was tempting to record it as a one-in-five and move on.

**The error said nothing, and that was the first thing to fix.** The job read
`issue: Some("metadata database error")`, because `StoreError::Database` threw
SQLite's own words away. With those words restored the second sighting read
`database is locked`, and the hunt took minutes instead of runs.

**The cause is a lock upgrade, and connection pooling only changed the timing.**
`Pins::protect_blocks` opened a DEFERRED transaction, read the pin, and then
deleted its rows. A deferred transaction that reads first holds a read lock and
must upgrade to write, and SQLite answers an upgrade that collides with another
writer by returning `SQLITE_BUSY` **immediately, bypassing the busy handler** --
the same behaviour `initial_wal` has documented in this file for journal-mode
changes since it was written. So a writer that should have waited its three
seconds failed at once, and a person keeping a folder offline was told the
database was locked halfway through the fetch.

It is now IMMEDIATE, which takes the write lock up front so the handler applies,
and so is `unpin` -- which writes first and was safe, but is one statement away
from not being. `protecting_blocks_waits_for_a_writer_instead_of_failing_at_once`
reproduces the old failure deterministically: without the change it panics with
`DatabaseBusy, "database is locked"`, the same words the intermittent run gave.

**The pool was suspected and cleared.** Two full checks with pooling disabled
were green, which was consistent with the pool being at fault and would have
been enough to blame it. The four other deferred transactions in the store were
then read rather than guessed at: `children`, `child`, `with_children`,
`visit_children` and `metadata_changes` write nothing, and the directory
staging transaction writes only temp tables. None of them needs IMMEDIATE, and
giving it to a reader would take write locks for reads.

Two other failures seen the same evening were **not** this, and are recorded so
nobody chases them twice. Running the group by hand fails
`real_reclamation_reaches_a_mount_that_only_reads` -- it says so itself, naming
the floor it needs -- and `real_unpinned_blocks_stop_being_protected_from_
eviction`, which needs the serial `--test-threads=1` the script gives it. Both
are the invocation, not the code.

## The 0.1.0 release, 2026-09-18

Steps 11 and 12 of [the release procedure](release-procedure.md), against the
packages CI built from the tagged commit `1543bab` in run 35376209146.

**Every package carries the release version and nothing else.**
`cirrove-0.1.0-1`, `cirrove-desktop-0.1.0-1`, `cirrove-debug-0.1.0-1` for Arch,
`cirrove_0.1.0-1_amd64` and `cirrove-desktop_0.1.0-1_amd64` for Debian,
`cirrove-0.1.0-1.fc42` and `cirrove-desktop-0.1.0-1.fc42` for RPM. The first
attempt produced `0.1.0.r532.gf6ada29` in all three families, because no build
script implemented the procedure's own sentence about a release version
carrying no suffix; `scripts/test-package-versions.py` holds them to it now.

**All seven attestations verify, and all seven name commit `1543bab`** — which
is what `v0.1.0` points at, so the chain from tag to artefact is closed:

```
gh attestation verify cirrove-0.1.0-1-x86_64.pkg.tar.zst --repo Dandiccf/cirrove
```

**Step 11, installation on a clean machine of each family.**

| | install | session | reboot | removal |
| --- | --- | --- | --- | --- |
| Fedora 44, SELinux Enforcing | ok, dependencies pulled in by the packages | tray on the bus, Files extension loaded, no denials naming cirrove | *not judged* — see below | clean, state directory kept |
| Ubuntu 24.04 | ok | tray on the bus as `io.github.Dandiccf.Cirrove-attention` | tray back from the packaged autostart, pid 1723 | purge clean, state kept |
| Arch | ok | tray on the bus | tray back, pid 569 | `pacman -Rns` clean, state kept |

The Fedora reboot is *not judged* rather than passed, and that distinction is
new. The check used to report the reboot rather than assert it — every probe
ended in `|| true` — so a tray that never came back printed a line and the run
still finished saying done, while the acceptance row claimed the check failed on
exactly that. On this run `graphical-session.target` was inactive and **no**
`app-*@autostart.service` unit existed at all, so nothing autostarted, ours
included: the VM's session, not the package. The step now tells those two cases
apart, which is why Ubuntu and Arch above are assertions and Fedora is a
skip with its reason.

**Step 12, reproducibility: no, and here is what differed.** The Arch package
was built a second time from the tag on the development machine and compared
against CI's file by file.

- Same compiler both sides: rustc 1.98.1 (48a229cea).
- **Every data file is identical** — 3 of 5 in `cirrove`, 13 of 16 in
  `cirrove-desktop`: the unit, the desktop entries, the icons, the metainfo,
  the catalogues, the licence.
- The four binaries differ, and they embed the build path: CI builds as the
  user `builder` and carries `/home/builder/.cargo/registry/...`, the local
  build carries `/home/dandiccf/.cargo/registry/...`.
- `.PKGINFO` differs in `builddate`, which is expected, and in `size`:
  41,931,347 against 41,357,203. The two sides also disagree about makepkg's
  `debug` option — CI's container splits a `-debug` package and the local build
  did not — which is the likelier source of half a megabyte than path strings
  are.

So the packages are not bit-identical, and the causes are the embedded
`CARGO_HOME` path and a differing makepkg option rather than anything
non-deterministic in the build itself. What would close it is
`--remap-path-prefix` over the registry and the cargo target, and pinning the
same makepkg options on both sides. Recorded as a known limit of 0.1.0 rather
than claimed: **a lockfile is not reproducibility, and neither is a matching
compiler version.**

## A second provider through the same engine, 2026-09-19

The read-only Google Drive implementation and exact acceptance boundary are in
[Google Drive](google-drive.md#validation-and-boundary-findings-2026-09-20).
Synthetic HTTP scenarios exercise both real adapters in the same metadata store
and content cache with deliberately identical IDs and version tags. The Google
kernel scenario reads duplicate filenames, rejects a write open and remounts
cached bytes offline with stable inodes. No Google credentials or cloud mutations
participated. This is proof of shared plumbing under those scenarios, not real
Google-service reliability or completion of shared-drive/document-export scope.

The adapter also implements the shared bounded read-session path. Its synthetic
transport test streams a window and checks the Google version again after the
last byte; the unchanged arm succeeds and the changed arm returns
`VersionChanged`, leaving publication to the cache only on success.

A separate synthetic create transport pre-generates and persists the destination
ID before mutation, validates resumable offsets and receipts, rejects foreign
session URLs, follows Google's non-throttle `4xx` restart rule and hashes the
exact remote object during reconciliation. Negative controls show that the worker
test fails without pre-session persistence, the restart test fails with the old
narrow status mapping and the range test fails if a reply may advance beyond the
bytes submitted. An explicit disabled-account validator can now request
`drive.file`, create and persist an isolated folder identity through the shared
mutation worker, create a
multipart file and an empty file through the shared worker, then read each exact
identity back and compare SHA-256. It now also persists an exact plan for the
multipart file, applies a metadata rename with the current strong HTTP ETag and
reuses that stale value for a second rename. It repeats the sequence with two
small content payloads and reads the winner back by exact ID and SHA-256. It then
does the same with aligned 8 MiB-plus resumable payloads. Three synthetic arms
for each metadata and small-content path distinguish a 412 rejection, an ignored
stale header and a metadata response without a strong ETag; the last arms perform
no PATCH. Four resumable arms cover rejection when the session starts, rejection
when its final range commits, an accepted stale replacement and no session when
there is no strong ETag. Five adapter cases then exercise `UploadIntent::Replace`
through the durable-worker contract: target preparation before mutation,
conditional session creation, pre-session conflict, finalization conflict and
exact-hash reconciliation after a lost success, while invalid preconditions and
empty replacements issue no network request. The live validator follows its
capability probes with one worker replacement and a stale worker conflict.
It then creates an exact-ID destination folder through the same mutation worker
and routes a rename and move through it before requiring a stale relocation to
conflict. It also creates an exact-ID archive folder, snapshots the nested
folder with a strong HTTP ETag, moves that nonempty folder into the archive,
checks the created child by exact identity and requires reuse of the stale folder
snapshot to conflict. The validator-only adapter scans its private destination for a
case-folded collision but does not claim Google's missing atomic collision rule.
Session URLs and ETags do not enter the evidence log.
The generic mutation worker stores a provider-prepared item identity before the
first mutation. A synthetic restart test removes the worker, reopens the journal
and reconciles the exact prepared folder without generating a second identity.
Removing only that journal write made the test fail because the durable record
contained no prepared item; restoration passed.
The resulting complete `scripts/check.sh` passed with 662 Rust test executions,
all kernel mount groups, script tests, the acceptance ledger and docs. No Google
write grant or live mutation participated.
The validator has not been run, so no
Google write scope or mutation participated in the evidence recorded here; the
writable namespace and replacement rules remain open.

Each successful metadata and small-content precondition test was also run once
with only its `If-Match` header removed. Exactly one test executed in each run
and failed at the synthetic server's required-header assertion. Restoring the
header made each exact test pass. Removing only `If-Match` from the resumable
session initializer likewise made its exact success test fail at the server's
required-header assertion; restoring it passed. Removing `If-Match` from the
shared-worker session initializer made its exact replacement test fail at the
same boundary and restoration passed. Removing `If-Match` from the exact
validation-move PATCH likewise made its single positive test fail at the server's
required-header assertion; restoration passed. Six mutation-adapter cases also
cover a changed source before destination lookup, an occupied destination,
exact-ID applied and uncommitted reconciliation, and a weak ETag rejected before
network access. These controls show that the tests depend on the outgoing
preconditions rather than scripted status alone.

Three additional validation-adapter cases exercise recoverable file removal:
the exact item is patched to `trashed=true` with its strong ETag, reconciliation
accepts the exact trashed identity, and a 404 remains indeterminate. Removing
only the trash PATCH's `If-Match` header made its single positive test fail at
the server assertion; restoration passed. The live validator does not invoke
this path, so no delete or trash operation is authorized or recorded here.

Four further synthetic cases exercise folder namespace operations through the
same adapter: exact-ID conditional relocation, refusal to trash a folder whose
child listing is nonempty, conditional trash after an empty listing and
reconciliation of the exact trashed folder. The relocate and empty-folder tests
each failed when only the outgoing `If-Match` was removed. The nonempty case
failed when only the child scan was bypassed. Restoration passed all three
controls. This does not establish atomic `rmdir`: a child can appear after the
listing and before Google's PATCH. The live validator does not invoke folder
trash, and no cloud mutation participated. The complete `scripts/check.sh`
passed with 666 Rust test executions, all kernel mount groups, script tests, the
acceptance ledger and docs.

The not-yet-run live validator now also obtains an exact strong-ETag snapshot of
its run-owned nonempty folder before relocating it through the shared worker. A
new synthetic HTTP case failed when only that response ETag was removed and
passed after restoration. The complete `scripts/check.sh` then passed with 667
Rust test executions, all kernel mount groups, script tests, the acceptance
ledger and docs. No Google mutation participated.

Two additional synthetic cases cover namespace recovery and the destructive
edge: a moved folder reconciles by exact identity after a lost response, and a
child present only on the second listing page still blocks folder trash.
Removing folder decoding made the first exact case fail; making the guard ignore
page two made the second exact case attempt PATCH and fail. Restoration passed
both controls. The complete `scripts/check.sh` then passed with 669 Rust test
executions, all kernel mount groups, script tests, the acceptance ledger and
docs. No Google mutation participated.

The first authorized live write-validation attempt created its pre-generated
folder identity, then found no strong HTTP ETag on either the POST response or
the exact-ID reconciliation GET. The mutation worker retained `VerifyRequired`
and the command stopped at its 180-second deadline after seven bounded attempts;
no file upload or later mutation began. The run-owned folder and private journal
were retained. Creation is already idempotent through the persisted provider ID,
so the candidate correction lets a create-folder receipt omit a future-edit
ETag while keeping strong ETags mandatory for relocation and removal. A fixture
matching the two live no-ETag responses fails under the old rule and passes with
the correction. The next live run was registered before starting it in
`docs/benchmarks/google-drive-write-validation.json`. The complete
`scripts/check.sh` passed with 669 Rust test executions, all kernel mount groups,
script tests, the acceptance ledger and docs.

The registered rerun confirmed the folder receipt correction and reached
`Applied`. Its 8,388,621-byte resumable file was also present at the exact
prepared ID with the requested name, parent, size and SHA-256, but Google had
classified the repeated `0x47` payload as `video/mp2t`. The session initializer
declared `application/octet-stream`; each content PUT lacked its own
`Content-Type`. The adapter refused the mismatched receipt, retained the local
bytes in `VerifyRequired` through eight bounded attempts and stopped at 300
seconds before the empty file or any later mutation. Adding the media type to
every nonempty session PUT makes the exact create test pass; removing only that
header makes it fail at the synthetic server. The run-owned cloud and local
artifacts remain. The third run is registered before execution in
`docs/benchmarks/google-drive-write-validation.json`. The complete
`scripts/check.sh` passed with 669 Rust test executions, all kernel mount groups,
script tests, the acceptance ledger and docs.

The focused OAuth test was also run with `drive.file` removed from the requested
write scopes and failed because the grant no longer satisfied `ReadWrite`;
restoring the scope passed. The prepared-folder test was run with the create body
using a different ID and failed on the exact JSON request before the response
could be accepted; restoring the generated ID passed. These negative controls
exercise the two new safety boundaries rather than only their success paths.

A subsequent [first real-account connection](google-drive.md#first-real-account-connection-2026-09-19)
completed after correcting the callback's Microsoft-only host check. The new
regression was shown to fail without the fix. The account presented 1,350 entries
on a read-only mount and served three small files and a browser link. A later
GET-only validator matched three non-link files (925 bytes) between direct adapter
reads and the mount. Its only shortcut target returned not found directly from
Google, so the remaining `ENOENT` is a dangling target rather than an unexplained
index omission. Comparison with a separate Google client, long sessions and live
offline/restart acceptance remain open.

### Rename without a file mask

On 24 December 2026 a synthetic Business account returned metadata
without file rights but reported no Add right on the current folder.
The first fixture accidentally changed its provider ID and returned
EIO. That result is excluded. With provider identity held constant,
the old admission rule allowed the rename. The corrected kernel FUSE
test in `writable_session` observed the source and parent inquiries in
order, EACCES, intact bytes at the original path, and empty upload,
mutation and working-file lists.

In the Graph loopback test
`relocation_checks_edit_delete_and_parent_add_for_files_and_folders`,
the old rule skipped the expected parent GET. The corrected Business
adapter checks the folder by ID even when the source mask is absent.
The denial arm sent only GETs. The Add control reached the conditional
PATCH after retention checks. The simulated move and folder variants
also passed. Regular builds still disable folder relocation.

The CLI previously reported an unverified rename for that denial and
Files omitted the folder check. The CLI now describes the block and
Files offers the opt-in inquiry. An omitted mask alone establishes no
grant. These tests cover a successful source lookup with missing rights,
not an offline lookup or a live Microsoft refusal.

### Missing rights with unavailable retention settings

Compare the CLI and Files using synthetic access replies before and after
changing how they display a failed policy lookup. Predict that a failed
lookup hides missing Edit, Delete or destination Add rights. Require the
operation summary to retain each known refusal. A positive mask must still
leave the policy unknown and permanent deletion unavailable. No provider
requests or cloud changes are needed.

On 25 December 2026 the original CLI returned “Source retention policy
unknown” for a source without Delete. Files hid three combinations of
missing Edit and Delete. A separate Files control found that the folder
check was absent even when the file reported both rights.

After correction, all 12 tests in `onedrive_move_access_cli` and 68 in
`scripts/test-nautilus-extension.py` with system Python passed. Even for an owner,
the reported refusal remains visible when the policy check fails.
The CLI checks destination Add independently. Files can compare the
parent after explicit selection and rechecks the source. Both retain the
policy warning and withhold permanent deletion. This tests presentation
with synthetic replies. It establishes no additional live permissions.

### Rechecking a move source after the folder inquiry

Compare the same simulated access inquiries before and after the change.
Keep the account, collection, path and shortcut route constant. Change
the source revision or revoke Edit during the folder check. Expect the
original CLI to reuse the first result and Files to miss a replacement
when only a location was returned. Require no combined result for a
changed revision and the latest refusal for unchanged content. Verify
that a withheld deletion target stays withheld.

On 25 December 2026 the old CLI returned success for a changed source.
Files displayed the folder comparison for a different file under the
same path when the service withheld the deletion target. A separate
control found that Files offered this check even with only a legacy
location. The original service lacked a revision for comparison.

The updated service reports a connection-specific digest of the scoped
item and version. The location-only move source still carries neither
the provider item ID nor the version. No write request accepts the digest.
The CLI checks the source again with the same connection and group option
when the service supplies this value. A replacement, changed route or
revision change with no deletion target suppressed the comparison. A
revoked Edit right appeared in the final report. Files rejected a changed
revision and omitted the check with only a legacy location. Older CLI
service replies without the digest retain the two-request diagnostic.

Passed 68 Files tests, 13 move and 10 deletion CLI tests, 51 OneDrive
scope tests and a separate identity test. This is a sequence of synthetic
observations. It does not guarantee a consistent snapshot across Graph
requests or establish the result of a live move.
