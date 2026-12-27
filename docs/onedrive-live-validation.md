# OneDrive live acceptance

These are trial requirements for [milestone 4](product-milestones.md#4-complete-onedrive-coverage).
The [compatibility matrix](compatibility.md#drives-and-libraries) records what
already ran. A row marked as passed links to its result. No row is permission
to operate on an account.

## Before a trial

Use an isolated test desktop with its own keyring, daemon, state and empty
mount directories. Use connections created for the trial. A second connection
to the production drive would still act on production data. Obtain explicit
approval for the test accounts and each planned cloud change, including edits
by a collaborator, access changes, moves and cleanup. Use only disposable
files with known contents. Keep the originals and recovery exports on local
storage outside every mount. Never perform recursive cleanup through a mount.

Before running, register the question, comparison, prediction, endpoints and
stop conditions in a dated record under `docs/benchmarks/`. Identify the build,
desktop, account types and local access modes. Record whether the daemon and
client match. Use aliases for accounts, drives and files. Compare actual IDs
privately and record only equality or difference. Keep raw status, paths,
operation IDs and account details private. Exclude credentials, signed URLs,
cursor URLs and provider response bodies from logs and records.

## Required observations

| Scenario | Test arrangement | Evidence needed |
| --- | --- | --- |
| [Personal, bounded trial passed 26 December](benchmarks/microsoft-personal-live-2026-12-26.md) | Personal Microsoft account and a second editor for one test file | Complete browser sign-in, read known bytes through the mount and save an approved replacement through the writable mount. Verify its complete bytes from a second session. Check an authorised edit in the opposite direction before racing two versions separately. Follow the [Personal conflict trial](#personal-conflict-recovery) to check both versions. |
| [Two accounts, passed 24 December](benchmarks/microsoft-account-isolation-2026-12-22.md#live-file-comparison-24-december-2026) | Two distinct Microsoft identities mounted simultaneously, with different bytes at the same relative path | Verify distinct accounts and storage, read both files concurrently and pin one. Check both roles, byte sequences and pin states before and after signing back into the first. Keep both folders visible and compare each badge and availability menu with its own pin state after refresh. Compare offline reads after restarting the isolated service. Record which IDs and versions actually matched without disclosing them. |
| [Non-default drive, passed 24 December](benchmarks/microsoft-drive-selection-2026-12-22.md#site-assisted-list-trial-24-december-2026) | One identity offered at least two drives at sign-in | Select a non-default row in the window or enter its number in the CLI. For duplicate names compare the displayed ID with the intended drive before selecting. Check its unique marker, drive and root against the intended choice after mounting and reauthentication. Direct ID lookup skips this selection. |
| [Independent SharePoint library, passed 24 December](benchmarks/microsoft-drive-selection-2026-12-22.md#live-result) | A library with a known Graph drive ID and permission to list its root | Use [direct selection](onedrive-setup.md#select-a-sharepoint-document-library-directly). Verify an independent mount, root listing, known file bytes and a collaborator's approved update without traversing a shortcut. |
| [Direct duplicates and cycles, passed 24 December](benchmarks/microsoft-shortcuts-2026-12-24.md#direct-duplicate-result) | Two real aliases of the same target and a separate cyclic reference | Compare identity and contents through both aliases. For an eligible file, cancel each individual deletion prompt. Select both paths together in the CLI without `--yes` and expect refusal before confirmation. Never approve a deletion. Verify bounded traversal and continued access to unrelated files. If the tenant disallows a cycle, record that limitation and leave the cycle check open. |
| [Moved and deleted links and targets, passed 24 December](benchmarks/microsoft-shortcuts-2026-12-24.md#pending-edit-results) | Separate disposable shortcuts and targets across drives | Observe a moved link, removed link, moved target and removed target separately. Check old and new paths after refresh, the remaining alias, pending edits and whether obsolete feeds retire. |
| [Folder-only share, denied root still open after filtered roots on Business and SharePoint](benchmarks/microsoft-folder-only-2026-12-24.md#private-library-result) | A user with access to one linked folder and no right to enumerate the source drive root | Establish the restriction separately. Verify listing and known bytes inside the share, no unrelated siblings, the linked refresh warning when applicable, and pinned bytes after an offline restart on the test desktop. |
| [Effective item permissions, open after conflicting runs](benchmarks/microsoft-move-rights-2026-12-24.md#file-level-result-and-conflicting-observations) | Known direct, inherited, group and link grants, a restricted item and an unrestricted control | Compare the [operation checks](#effective-permissions) with what the client offers. Record the provider outcome separately for each authorised action. Cancel deletion prompts. |
| [Read-only file, passed 24 December](benchmarks/microsoft-folder-only-2026-12-24.md#sibling-result) | A writable mount with a readable restricted file and a writable sibling | Compare both direct roles, available actions and actual outcomes. Confirm a permitted save on the sibling. For an approved refused edit, verify unchanged remote bytes, visible failure and local recovery. |
| [Item revocation, all three cases passed](benchmarks/microsoft-item-revocation-2026-12-24.md) | An owner and recipient with three separately granted disposable files and an unaffected control | Follow the sequence below. Revoking the app's consent tests a different condition. |

For the folder-only case, a [named view link](benchmarks/microsoft-folder-only-2026-12-24.md#fresh-site-result)
changed a denied root to an empty successful listing on a fresh site.
Before preparing another mount, check the recipient can list the
shared folder and read its marker while both root enumeration forms
still refuse access. Record empty listings separately. A 404 for the
intermediate folder does not establish a denied root.

[SharePoint lockdown](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance)
does not produce this case either. On 26 December, a fresh library with broken
inheritance refused its root before sharing. With the feature active, sharing a
folder two levels down changed the root, listing and delta to HTTP 200 with no
visible children. Do not repeat that arrangement to close this row. It needs a
grant that keeps refusing the root while the shared folder stays readable.

If the recipient previously had full access, record the last completed
linked checkpoint separately from the current feed state. After the
restriction takes effect, have the owner add a new marker in the granted
folder. A previous listing could explain the old names. Check that the
new name appears through the shortcut, survives an offline restart and
does not expose the private sibling. Compare with the [synthetic restart
sequence](benchmarks/microsoft-folder-only-2026-12-24.md#loss-of-root-access-after-a-completed-feed-25-december-2026).

## Personal conflict recovery

This sequence [passed on 26 December 2026](benchmarks/microsoft-personal-live-2026-12-26.md#step-by-step-outcomes)
on one Personal account, with 48-byte files in one disposable folder. A blocked
proxy stood in for a disconnected network, and the competing edit was made
online. The save was exported before and after the conflict, and both versions
matched through the mount and online after a daemon restart.

The record does not separately show an uncontested replacement of an existing
file, a collaborator's edit arriving in the running mount, large files or a
long unattended session. Use the steps below for a repeat or for those cases.

Use a dedicated **enabled** connection on the isolated test desktop for
this mounted trial. The [developer validators](write-validation.md#disable-the-test-connection-before-validation)
use their own **disabled** connection and cannot substitute for the
two-session comparison below. Keep the two states separate.

1. Use a disposable file and an isolated Personal connection with no other
   pending or refused saves. Preserve the baseline and two distinct edits
   of equal length outside all mounts. Confirm the baseline bytes in the
   mount and an independent online session.
2. Disconnect only the test desktop from the network. Save the first edit
   through the mount. Follow the [export steps](user-guide.md#when-the-cloud-refuses-a-change)
   and compare the export byte for byte with that edit. Stop if the
   intended save cannot be identified and verified.
3. With approval, have the second editor replace the same file with the
   other edit. Independently confirm its new version and complete contents
   online before reconnecting the test desktop.
4. Reconnect and check for a conflict. Verify the second edit is still
   online and the first remains exportable. A pending transfer, an
   access refusal or a timeout leaves the conflict trial unverified.
   Stop on an unexpected overwrite or a missing recovery copy.
5. Only with approval for creating the conflict copy, check that no
   unrelated saves could be affected and run `cirrove keep-both --label work`
   with the test label. On a Personal drive, skip `keep-both --check`. It
   exits with status 1 because its folder checks cover work and school drives,
   and it leaves the conflict unchanged. The original save UUID ceases to be exportable
   when resolved. Wait for upload completion. Read both files independently
   online and compare the original with the second edit and the conflict
   copy with the first. Record byte equality, operation states and any
   discrepancy without saving account details, paths or operation IDs.

For a separate approved negative trial, keep the original folder writable
and revoke access to the individual file after exporting the refused
edit. Confirm denial independently. With explicit permission for the
account-wide action, try **Keep both copies**. Check that the edit is
still exportable under the same UUID, no copy was queued and no new
file appears in the former folder. Stop if any unrelated save is present.
Record whether the index still held the old location at the time of the
request. Repeat with a move before the index catches up, if authorized.

For a separate trial of a readable folder that denies creation, use a
disposable file with a pending conflict. Independently confirm the folder
restriction and keep the original export. With approval for a possible
cloud creation and no unrelated refusals, choose **Keep both copies**.
If a copy is queued and then refused, record its state separately from
the resolved original. After restarting the isolated daemon, check for
unexpected replay. Find the new UUID under **Saves that never reached
the cloud** and export it to a new local file. Compare both exports and
independently check the remote original and folder. If no copy was queued,
record the earlier refusal separately. Never include UUIDs in shared evidence.

## Revocation with an outstanding edit

Use distinct nonempty files with separate item grants. Use an isolated test
mount without previews, indexers or automatic pinning. Repeat the sequence
for each case with the other grants unchanged. Revoke only one item at a
time. Always keep an unaffected control available.

1. Prepare three observations. Read the cached file completely without
   editing it. List the uncached file without opening it. Read the edit
   candidate before disconnecting. Use `cirrove paths --label work PATH`
   with the test label and each relative path to check pinning and resident
   bytes. Require full residency for the cached file and zero for the
   uncached one. The byte counts check block lengths. Verify the cached
   file against the expected bytes offline before revocation. Keep the
   uncached file unopened. Recheck the counts before each trial. Record roles privately with
   `cirrove item-access work --path PATH`.
2. Isolate only the recipient test desktop from the network. In the edit
   trial save distinct bytes through the mount. Identify the pending save
   with `cirrove recent work`. Use the running test service to export it with
   `cirrove export-save --label work --operation UUID --destination LOCAL_FILE`.
   Use a new private destination outside the mount and state directory.
   Compare the export with the edited bytes.
3. Have the owner withdraw that item's grant. Verify loss of access from
   an independent recipient session before reconnecting. Stop if group
   or link access still works. Verify continued access to the control.
4. Reconnect and record listing, role inquiry and cache residency before
   opening the file. Compare the read with the original and edited bytes.
   Local pending edits can hide the cached original. A local read alone
   cannot establish current remote access. Record upload state and owner
   observations separately. Restart only the test daemon and repeat.
5. Verify the owner still sees the original bytes. In the edit trial,
   export the same UUID again to a different new file and compare both
   exports byte for byte. Stop on any unexpected upload, lost recovery
   copy, false success or cross-account change. Preserve evidence before
   retry or cleanup.

For a separately authorised interrupted replacement, compare withdrawal
of all access with withdrawal of write access alone. Use a disposable
file larger than 5 MiB. Record whether a session had opened and a range
had finished before withdrawal. If ordering cannot be established, leave
the timing unverified. After resuming, record whether the metadata read
was denied, the provider refused a write or the upload completed. Compare
the local export and the owner's remote copy separately. Never record
the session URL or raw HTTP messages.

If the provider refuses a session write, check the failed save and export
after restart before any retry. Record any unexpected automatic attempt.
Only with approval for restoring access and completing the write, retry
on the isolated connection and compare the resulting remote bytes with
the export. Record an expired session separately from a resumed transfer.
For an expired replacement session, compare the original parent and
filename with their current values. With separate approval for a move
or rename in a test drive, check that a changed target prevents replay
and the original edit remains exportable. Record whether the ETag changed.
A 403 alone cannot establish that the owner withdrew the write grant.

## Effective permissions

The [linked Business recovery trial](benchmarks/microsoft-recovery-rights-2026-12-24.md#result)
compared the same conflict before and after the destination gained
Add. The earlier refusal preserved the export. The later upload
delivered both versions. The [Personal trial](benchmarks/microsoft-personal-live-2026-12-26.md#step-by-step-outcomes)
covers conflict recovery there, without a restricted folder.

At a directly mounted SharePoint root, both test users lacked a rights
mask. The [restricted connection](benchmarks/microsoft-recovery-rights-2026-12-24.md#restricted-root-recovery-result)
kept its original export ID. The [owner control](benchmarks/microsoft-recovery-rights-2026-12-24.md#owner-recovery-result)
delivered the conflict copy. Compare these as separate recovery scenarios.
The former began with a failed creation and the latter with a conflicting
replacement. The two cases do not isolate the effect of the role alone.

The [team library control](benchmarks/microsoft-recovery-rights-2026-12-24.md#team-library-result)
compared ordinary creation by the same recipient at two library roots.
Both omitted item rights and reported Unknown for direct and group
roles. Only the team library creation reached the other account.
A [follow-up on 26 December](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-3-results--sharepoint-library-root-add-preflight-signals)
found no usable signal for this case. Graph omitted the list item at the root
in all four user and library views, and SharePoint REST refused the Graph token
with HTTP 401. Expect **Create files or folders** to stay unknown at such a
root, and judge creation by the provider's response.
Record the site assignment separately. Do not infer the parent’s Add
right from a file or from a successful read.

The [folder trial](benchmarks/microsoft-move-rights-2026-12-24.md#existing-item-results)
and [file-level repeat](benchmarks/microsoft-move-rights-2026-12-24.md#independent-repeat-result)
now cover direct, group and named-link grants and known parent assignments.
For a fresh comparison, record role visibility immediately before the save,
the operation stage if available and independent owner bytes. Preserve
any failed edits. The earlier three failed saves have no recorded request
stage. Do not assign them an HTTP status from another trial.

The [original sibling comparison](benchmarks/microsoft-move-rights-2026-12-24.md#untouched-sibling-results)
confirmed delivery on files 2, 4 and 6 with the current client. Those
files now have new versions and 47-byte contents. The other five retain
their original versions and 51-byte contents. Use new disposable items
for further writes. Check both indexes and the owner's actual bytes
after an acknowledgement and after restart before counting delivery.

For a [downgrade while a file is open](benchmarks/microsoft-move-rights-2026-12-24.md#local-edit-hold-and-restoration-result),
compare the local Edit diagnostic against a generic permission failure.
Match the save ID in both recent lists. Verify the same export and
failure detail after restart. Before a separately authorised retry,
confirm the restored grant and the owner's unchanged first edit.
Check which saves would be retried. Use an isolated profile with only
the intended failure. After retry, compare the remote bytes, cleared
diagnostic and both mounts again after restart.

For each restricted operation, compare what Cirrove offers before the action
with the owner-configured rights and the provider's actual decision. Include
direct, group, link and inherited access. In the
[group trial](benchmarks/microsoft-move-rights-2026-12-24.md#group-grant-on-a-single-sibling),
confirmed membership and successful content PUT did not predict
upload session success. The [conditional replacement trial](benchmarks/microsoft-conditional-content-2026-12-24.md)
covers small linked Business files. Compare sizes on either side of
320 KiB and record the transport separately from any grant.
In the [eight-file comparison](benchmarks/microsoft-conditional-content-2026-12-24.md#boundary-results),
both sizes worked with each of three grants. The two controls failed
at begin. The [recipient retest](benchmarks/microsoft-conditional-content-2026-12-24.md#group-identity-correction)
identified both group writers. Compare the direct and group columns
separately. Check the [named edit link notice](benchmarks/microsoft-conditional-content-2026-12-24.md#named-edit-link-diagnostic)
with and without the group option. It must leave the direct role and
deletion decision unchanged. In [Files](benchmarks/microsoft-conditional-content-2026-12-24.md#files-access-dialog),
close the first result and confirm no group check ran. Reopen, select
**Check group access**, and compare the refreshed roles with the CLI.
Repeat with independent files before generalising.
For a versioned file with Edit and Delete in each of two folders with different
Add rights, choose **Check current folder** in Files. Compare the warning
with the CLI using the current folder as the destination. Check the
[German dialog results](benchmarks/microsoft-move-rights-2026-12-24.md#files-current-folder-result)
for the expected inquiries and the limits of this comparison.
With the development service, check the file and its current folder on
two connections. Compare the [folder identity results](benchmarks/microsoft-rename-bits-2026-12-24.md#current-folder-identity-25-december-2026).
In a simulated reply, replace the parent while preserving its path,
drive and shortcut route. Neither client should combine the two results.
Keep the connection-local comparison values out of the report.
If a file omits its rights while its parent reports no Add right, repeat
the comparison. Distinguish an omitted mask from an unavailable request.
Verify that the rename fails locally, the original is readable and the
queue remains unchanged. An omitted parent mask is a separate case.

Compare a file with a known parent
grant and one with an assignment on the file. Record the inheritance marker
for each. For a linked file, compare the result through its original path
and the shortcut where both are accessible. If the origin is available,
record whether its drive and item IDs match the target separately, without
recording the IDs. Allow for [omitted origin information](compatibility.md#interpreting-onedrive-permissions).
Where a test tenant supports time-limited grants, compare a direct
assignment and an eligible group assignment with different expiry times.
Use a separate nonexpiring Read grant as a control. Check the test
desktop clock first. Compare the results before and after each expiry,
including a fresh inquiry after a refused comparison. Record separately
whether expiry fell between the source and destination responses or
during selection of multiple files. Without evidence of the ordering,
keep those timing cases unverified. If a prompt stays open through expiry,
cancel it and repeat the inquiry. This tests the refreshed role only.
[Dispatch after confirmation](validation.md#onedrive-expiry-after-confirmation-22-december-2026)
has synthetic coverage. Cancel any confirmation prompt.
Do not infer revocation from expiry or from a timeout.

If the trial includes a paged permission listing, compare the role
before and after an approved downgrade with a fresh inquiry each time.
Record any interrupted inquiry separately from a confirmed Read result.
Compare a stable paged control with an approved grant removal that
leaves the item readable through a separate grant. On an isolated test
connection, record the numbers printed by `cirrove item-access` for
**Item permission pages** and, when comparing locations, **Destination
folder permission pages**. Record the initial and recheck counts separately.
A single page requires no repeat. Missing counts on older services or
a failed inquiry leave traversal counts unknown. Record throttling only
when independently observed. Check for an unavailable result
if the grants differed. Repeat after the change settles and compare the
remaining direct and group roles separately. Never capture page URLs,
permission IDs or raw responses. Leave changes during pagination
unverified unless the timing can be demonstrated.

In the [Business destination trial](benchmarks/microsoft-shortcuts-2026-12-24.md#destination-results),
five standalone folder inquiries agreed with their paired destination
inquiries. The view-only grant returned Unknown. No move was submitted.
A [separate trial](benchmarks/microsoft-move-rights-2026-12-24.md) exercised actual mixed-grant
moves and a writable control on one shortcut route. Independent checks
confirmed two refusals and one completed move.

In development builds compare the [reported item rights](benchmarks/microsoft-conditional-content-2026-12-24.md#mounted-rights-result)
with the earlier operation results. Check the target folder separately
from its shortcut. Record missing rights information separately from
a reported denial. Test the same item as owner and recipient where
possible. Keep sharing roles and upload session outcomes separate.
Do not record raw field values or provider responses.

For moves, use an ordinary versioned source and an accessible destination
folder on the same drive and shortcut route. A cross-drive or route refusal
would obscure the permission result. Test a writable source
with a read-only destination and the reverse. For an ordinary file within
a subfolder of the mounted drive, compare `--destination-folder .` against
a separate `--path .` inquiry. Check the root of the configured library,
including a non-default drive. If a connection restarts between inquiries,
record the interruption separately and repeat the comparison on the same
running connection. Record a continuity warning or an unconfirmed pair of paths from an
older service as unverified. With matching clients, check a normal folder
and the mount root separately and record whether a comparison was refused
before either role appeared. Record denial, unknown and
confirmed outcomes separately. A direct Write role, a writable mount and a
successful read cannot establish all operation rights. Keep this criterion
open until the implementation and evidence cover those differences.

Record **Create files or folders** for the test mount root
(`cirrove item-access work --path .`, substituting the test account label)
and for the linked folder. Compare **Create in destination folder** in a
move inquiry with the same destination. Independently record the owner's
configured grant. An unverified response is neither approval nor denial.

The [two-folder trial](benchmarks/microsoft-move-rights-2026-12-24.md#creation-result)
compared the add right with six actual creations through one shortcut.
The recipient saw all six entries locally. Only three appeared for
the owner. Keep local acceptance separate from provider delivery.

For creation, compare an ordinary writable folder with a linked folder
whose drive root the recipient cannot list. Where available, add a
drop location that permits submission without metadata access. Record
parent readability separately from the owner's configured create rights.
Check a new empty file, a multi-fragment upload and a new subfolder only
with explicit approval for each change. Distinguish a refused parent read
before dispatch from a refused write or an uncertain result. Verify the
actual contents from the owner's side before approving any retry.

For an approved interruption trial, distinguish loss of the parent
read from loss of the response to a file PUT, session POST or folder
POST. Use only a test connection and record the request phase without
URLs or bodies. Compare the pending or verification state, any subsequent
dispatch and the independently observed cloud contents. Record unknown
ordering when the phase cannot be established. A server throttle after
dispatch cannot prove that the request was never sent.

During an independently approved collaborator update, compare an
ordinary published control with a disposable versioned file. If the
service reports a pending online content update, record whether the
direct role stays visible and permanent deletion confirmation is
unavailable. Compare again after the update completes and the mount
refreshes. Cancel any prompts. Record an unobserved transition as
unverified. A pending local upload exercises a separate condition.

For a location change, use a disposable versioned file under the approved
trial plan. Record the initial role and whether the file has a known parent.
After an owner rename or move, repeat the inquiry at the old path before
and after refresh. Record whether the version changed independently of the
location. Check that the old selection cannot reach confirmation and that the
new path resolves to the intended file. Repeat with a rename or move of
a grandparent folder while leaving the file and its immediate parent
unchanged. Check both the old file path and the old destination folder
path. Record a timeout separately from a confirmed location change.
Do not confirm a deletion for this test.

If the test library contains a package or a file without a usable version,
compare the reported role before and after an approved move or access
change. Check that the old path cannot return a stale role and that no
permanent deletion prompt appears. When available, compare a file under
a linked package with one under a linked ordinary folder. Check that the
package path stops the inquiry even when the shortcut is unchanged.
Record unavailable cases separately.

For direct grants, compare a same-tenant user with a guest on a linked
library. Record whether the user tenant was omitted, matched or differed
when this is independently known. Record the SharePoint item tenant comparison separately using the
same categories. Include both a versioned file and a destination folder.
Where available, repeat with an unversioned file and a package.
Compare an ordinary path with a linked path. Record separately any
reported tenant mismatch on a parent folder or the shortcut itself,
including cases where the selected item omits its tenant.
A reported mismatch should stop the inquiry even when the grant omits
the user tenant. Otherwise record unknown where evidence is missing. Keep account
and tenant IDs and raw responses out of the report. Compare the direct
role and confirmation availability without confirming deletion. A guest
may have access that a direct user match cannot establish.

For separately approved writes on disposable items, compare a same-tenant
control with the guest case. Record whether Cirrove stopped at the source
or destination check, whether a write was sent and what the owner saw.
For a held replacement, compare the export after restarting the isolated
service with the original local edit. A local refusal does not establish
a provider denial. Keep inconclusive tenant observations separate.

Compare the [two site group listings](benchmarks/microsoft-recovery-rights-2026-12-24.md#group-projection-result)
with an empty listing. Check that the site group notice is specific to
the selected item or destination, even when a direct owner is present.
Record site groups separately from verified Entra memberships.

For group access, compare the ordinary inquiry with `item-access --groups`
on the same item. Use known direct Read and Entra group Write assignments,
then repeat with a group-only grant and no direct role. Keep the positive
control within 20 candidate Entra groups in the same tenant. On a
development build, if an existing fixture has 21 to 100 eligible groups,
compare an assignment outside the first batch with the owner's expected
role. At 101 eligible groups expect an unknown group role. Record counts
without identifying the groups. Check a
nonmember, a nested group and a linked library in a different tenant
separately. Check the source and destination separately. Record only
the roles and whether the expected tenant matched. A group-only Write must
never enable permanent deletion. Record missing origin or membership
information as unknown even when the owner knows the assignment exists.
When assignments change, compare a fresh combined inquiry with the
owner's observations before and after the change. A paginated listing
can span the change. Record unknown timing separately. If Graph imposes
a retry interval, respect it and record whether the final location
check was possible. Do not induce throttling for this trial.

For an approved rename during a group inquiry, record the old and new
path results separately. Distinguish an unavailable group result with a
verified direct role from a refused location check. If a temporary group
grant is available, compare it with a longer-lived assignment on the same
file. Do not infer the order of remote events from a timeout.

For deletion prompt comparisons use a versioned, ordinary file on a writable
test mount with direct Write or Owner access. Verify an unrestricted control
can reach the prompt with the same client and service. Cancel the prompt
and never pass `--yes` for these checks.

On a writable test connection, compare the unrestricted control with
a readable file that has a separately approved, refused replacement.
Preserve the edit outside the mount. If its direct role remains visible,
check the local change warning, the unavailable permanent deletion prompt
and the exported bytes before and after restarting only the test service.
A refused role query cannot isolate the effect of the pending save.
Cancel all prompts. Do not retry the replacement without approval.

Compare the control through a shortcut to a different drive in Files,
the Cirrove window and the CLI. Keep the primary mount fixed and record
whether the resolved file belongs to the expected linked drive. For an
approved rename during a Files inquiry, record separately when the new
name becomes visible and whether the old selection reaches a prompt.
Distinguish a local rename visible on the test mount from one already
observed by the owner online. With separate approval for both renames,
put a different disposable file at the old path during the inquiry.
Compare a fresh inquiry there with the second file's known grant.
Use a sibling-only rename as the control. If ordering is unclear,
leave the timing case open. Cancel every prompt.
Changes after confirmation and partial deletion batches are covered
only by [synthetic tests](validation.md#onedrive-selection-before-permanent-deletion-22-december-2026).

Compare the replacement summary for a restricted file and its writable
sibling on the same mount. With a read-only test mount, repeat the
inquiry for a file with a known Write grant. Record the direct role,
mount mode, replacement message and deletion prompt eligibility separately.
A message about missing direct rights cannot establish a provider denial.

For publication status, use a library with a known published document
and a checked-out control. Compare the terminal report with **Check
OneDrive access…** in Files. Record the reported hold, match or unknown
separately from actual write permission. Compare the owner and another user without
recording identities. Compare the reported status with the library view.
Verify that an active checkout prevents Cirrove from offering permanent
deletion even when it reports Write. Repeat on a drive where publication
information is unavailable. Distinguish an omitted status from a failed
metadata request. If the recipient sees Published alongside a checkout
user, compare the [Business trial](benchmarks/microsoft-checkout-2026-12-24.md#mounted-result).
Check for a hold even with Edit, successful reads, refused writable
opens and no queued edits. Distinguish a hold from a failed inquiry.
Do not record the holder's identity. No check-in or deletion is needed
for this comparison.

Only with separate approval for replacement writes on disposable items,
compare a published control, your own checkout and another user's checkout.
Check the remote revision independently of the editor's local save.
For a blocked upload verify the edit can be exported after reopening
the journal. Record whether a manual retry while still checked out
remains blocked. After the owner releases the checkout and with approval
to complete the save, distinguish a new version conflict from a completed
upload. A missing holder is inconclusive about actual ownership.
Compare the [mounted recovery](benchmarks/microsoft-checkout-2026-12-24.md#late-checkout-result)
with the [two session stages](benchmarks/microsoft-checkout-2026-12-24.md#in-flight-checkout-result).
Record acknowledged bytes separately from a committed replacement.
For a persisted session, verify export after restarting the daemon
and distinguish a resumed session from a new allocation. Compare the
[worker process trial](benchmarks/microsoft-checkout-2026-12-24.md#worker-process-restart-result).
Match the journal operation, acknowledged offset, next range reported
by Microsoft and exact bytes downloaded independently. Report whether
the keyring stayed available and whether sign-in was repeated.

For approved recycling trials, compare a disposable file and an empty
folder on the primary drive and in a linked library. Use a deletion
prohibition, a content-only restriction and an unlabelled control.
Record whether the label was readable for each kind, the recycle
summary, any queued failure and the independent owner's observations
of the original location and online recycle bin. Keep the folder empty
throughout. Verify that a refused operation has no receipt after restart.
Only retry with separate permission for a possible deletion. Record any
policy change separately. Do not select permanent deletion in this trial.

For approved replacement trials, compare a permitted file, a file with
content updates prohibited, and a file with only deletion prohibited.
Test both an empty replacement and a multi-fragment upload. Check
whether the current grant can read the policy before attempting any
write. Record a refused label lookup separately from an explicit block.
Where separately authorised, change the rule after session creation
and before a resumed fragment or final commit. Record the last completed
phase, whether any later bytes were sent, independent remote contents,
and the exported local bytes after restarting the isolated service.
Recheck on explicit retry only with permission for the resulting write.
Record extra request counts and throttling without request URLs.

When SharePoint reports item rights, compare **Rename** and **Move to
another folder** separately. Use the current parent as a destination
to check the missing Add warning. The [paired file trial](benchmarks/microsoft-move-rights-2026-12-24.md#current-folder-diagnostic-result)
distinguished both outcomes after the requests. To isolate the parent
right, hold the file grant constant across a folder permission change.
Check the file's rights again before each operation.
Compare the [individual rights](benchmarks/microsoft-rename-bits-2026-12-24.md#conditional-request-results)
and [mounted outcomes](benchmarks/microsoft-rename-bits-2026-12-24.md#mounted-result). Wait for the intended
mask on both items before dispatch. Record local refusal separately
from a queued change and a remote response. Check whether a completed
receipt precedes the updated index.

For [cross-parent moves](benchmarks/microsoft-folder-relocation-2026-12-24.md#cross-parent-results)
check the source's Edit and Delete rights separately against a writable
destination. Keep the current name in one request and change it in a
second request on a fresh item. Check for local refusal without queued
work when either right is missing. Test missing Add independently on
the target. Record the source parent's rights separately to distinguish
inherited permissions from item-specific ones.

The [26 December trial](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation)
covered these cases with direct Graph requests on ten files in one tenant:

| File rights | Folder rights | Request | Result |
| --- | --- | --- | --- |
| Delete without Edit | Destination allows Add | Move, name omitted | Refused twice with 403 |
| Edit and Delete | Destination allows Add | Move, name omitted | Moved twice |
| Direct Write | Source is read-only, destination allows Add | Move, name omitted | Moved twice |
| Direct Write | Read-only | Rename in place | Refused twice with 403 |
| Read | Source is read-only, destination allows Add | Move, name omitted | Refused twice with 403 |

A repeat in the same tenant adds little. Another tenant or a named-link grant
would extend the evidence.

The OneDrive mount currently refuses folder renames and moves. Confirm
that the folder inquiry identifies this limit even for an owner.

For **Rename or move**, compare a source with a metadata restriction
against an unlabelled control on a writable test mount. Test a file
within the same parent and separately across parents. Keep any direct
provider folder trial separate from mounted acceptance.
Obtain approval for each operation. Compare the CLI and Files summary,
the local queue and the name and parent seen by an independent owner.
Distinguish a local hold before dispatch from an actual provider refusal.
Record failed label reads separately. For any explicitly approved retry
after a policy change, verify the original item and both parents first.
Check for a single resulting item and no automatic replay after restart.

The [read-only comparison](benchmarks/microsoft-retention-2026-12-24.md#read-only-result)
covers context-only responses. For the restrictive arm, first confirm
that an existing test label is available or the tenant is licensed
to create one. Use disposable files with independently known label
settings and an unlabelled control. Compare the read-only and writable
connections separately. Record deletion, content and metadata restrictions,
record lock, checkout status and the local confirmation result separately.
Compare an authorised title change with a content edit on disposable files
only when both operations have explicit approval. Record any failed lookup. The CLI cannot distinguish a missing flag from HTTP 404, or
identify the exact cause of a failed lookup. Report an HTTP status only
with a separately approved, sanitised provider observation. In particular, check the
writable grant without adding consent. Compare the actual item and its
linked alias. A deletion prohibition must suppress confirmation even for
an owner. An update prohibition alone does not establish a deletion
prohibition. Test a policy change between confirmation and dispatch only
with explicit approval for both the policy change and potential permanent
deletion. Record whether the old and new clients and service agree.
