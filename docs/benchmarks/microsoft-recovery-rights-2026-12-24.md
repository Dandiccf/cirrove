# Recovery copy in a restricted OneDrive folder, 24 December 2026

## Registration

Can the recipient preserve the same export when the original file is
editable but the destination does not allow creation? Use a new folder
under the view-only test share and one new synthetic text file with an
individual Write grant. A and B are separate Business accounts on the
same isolated Cirrove 0.5.1 development service on Linux. A mounts
read-only and uses a separate owner client for fixture changes. B mounts
read-write via the existing shortcut. Use matching daemon and CLI builds.

Verify B can edit the file but cannot add a child. Open it for editing
as B. A conditionally replaces the original. B then saves distinct
bytes through the open handle. Predict a conflict. Require an exact
export, one identifiable refusal, no other pending work and independent
owner verification before using Keep both copies. With no Add, expect
zero queued, unchanged UUID and exact export after restart. Check the
owner's listing and contents before changing any rights.

For the positive control, grant B Write on just the new folder. Require
confirmed Add before the second invocation. Expect one copy queued and
then uploaded, with the original unchanged. Compare both sets of bytes
in A's separate session and both mounts. Stop on any unexpected identity,
other work, byte mismatch, ambiguous action or unverified outcome. No
deletion, broad grant, invitation email or replay of an uncertain write.

## Result

The CLI and daemon came from the same development build. Both accounts
were ready in one isolated service. Both mounts read the 29-byte
baseline. B saw Edit on the file and no Add on its parent. With B's
handle open, A saved a new version using the original ETag. The PUT
returned 200. A downloaded the new version before B saved. The two
edits were deliberately different with the same length of 28 bytes.

B's journal went from empty to one conflict. A independently verified
the online file and a one-file listing. B exported the local edit and
rechecked the parent. With no Add, Keep both copies queued zero of one.
The same UUID exported exactly the same bytes before the command,
afterwards and after restarting both mounts. The conflict was still
the only job. A still saw exactly one file with A's bytes.

A then granted B Write on that new folder alone. B's inquiry reported
Add. B verified the export once more and queued one of one. A's separate
online listing showed exactly two files. The original ID held A's edit
and the new conflict copy held B's edit. Both mounted views matched
both files byte for byte before and after a second restart. The two
journal rows were resolved and uploaded respectively. Both mounts
stopped cleanly.

This tests a conflict on a linked Business folder with an available
permission mask. The negative arm stopped before queueing. It provides
no HTTP result for an attempted creation. It does not establish
Personal recovery, behaviour without a mask or general write access.

## Destination inquiry follow-up, 25 December 2026

Before applying a stricter recovery rule, compare the rights returned
for the two Business drive roots and a document library root with those
of the nested test folder and its shortcut. Use the existing isolated
mounts and item inquiries only. Expect missing rights at the roots and
a known Add value below the library root. Check whether a rule requiring
Add would also prevent recovery at the top level. No cloud writes.

### Live inquiries

The two Business roots and the document library root all returned a
folder scope and the Owner role. All three omitted item rights. The
library owner saw Add, Edit and Delete on the nested folder. The
recipient saw Unknown via the shortcut and all three rights were
explicitly false. The private test services stopped cleanly. The
inquiries used the preceding development build. They did not queue a
copy or exercise the changed recovery code.

### Recovery rule

Two loopback regressions reproduced a queue decision of one out of
one with an omitted PermMask on a linked parent. One was a failed
create, the other a failed replacement. Requiring Add everywhere
then blocked the configured root in a separate control. The live
inquiries above show why that would affect these accounts.

On Business and document library mounts, require explicit Add before
resolving a failed save into a copy outside the configured drive root.
Keep the existing fallback for an omitted mask only when the drive and
root IDs both match the mounted account. An explicit denial still wins.
A queued copy can still fail remotely. Export before requesting recovery.

The [manager tests](../../crates/cirrove-service/src/manager/recovery_tests.rs)
checked that both refused saves remained exportable by their original
IDs with only one journal entry. Both accepted a later Add-only mask.
The configured root refused a mask without Add and accepted an omitted
mask. The same root ID in a linked collection with no mask queued
nothing. These are synthetic queue decisions, not delivery results.

### Recovery messages

The service reports separate save counts for a verified destination
without Add and a verified destination without a mask that prevented
queueing. The [mixed manager test](../../crates/cirrove-service/src/manager/recovery_tests.rs)
varied the response for five failed saves in the same folder. Two
reported no Add, one omitted rights, one lookup returned 403 and one
reported Add. One copy queued, four original IDs still allowed export,
and the two rights counters were two and one. A failed lookup
contributed to neither count.

The [CLI test](../../crates/cirrove-service/tests/local_export_cli.rs)
first failed to find the reason in the output. It now checks the
mixed counts and an older reply with totals only. The [GTK account
actions scenario](../../crates/cirrove-desktop/tests/window.rs)
first timed out waiting for the explanation. With the new dialog the
unknown-rights case displayed the count and export guidance, left the
save available and allowed closing the dialog before a subsequent
successful response. These tests use synthetic sockets and an isolated
GTK Broadway display. They do not establish live write rights.

## Restricted library root, 25 December 2026

Connect B directly to the registered document library from the
[nested shortcut trial](microsoft-nested-refresh-2026-12-25.md).
Use private profiles and sockets on disk. Check tenant, user, drive
and root against the previous connections. Compare root inquiries
for A and B. Expect both to omit the rights mask, only A to report
Owner and B to see an empty root. Stop on any unexpected visibility.

If both mounts match, have B attempt one exclusive creation of a new
synthetic file at the library root. Expect no delivery. Verify the
owner listing and the recipient's journal. If refused, preserve the
original save and verify its local export. Do not retry or discard it.
If successful, verify both copies and leave the test file in place.
No permission change or modification of existing cloud files.

### Creation result and next check

The directly connected users matched the registered identities, drive
and root. A saw Owner and three entries. B saw Unknown for both direct
and group roles and zero entries. Both omitted item rights. A read the
exact original nested marker. B's exclusive local creation closed
successfully. The journal reached Failed with one failed attempt and
zero bytes acknowledged. The 39-byte local export matched. The name
was absent from A's listing. The journal did not record an HTTP status,
so this cannot identify a specific rejection or its cause.

A loopback test then reproduced the problem with recovery. A root
listing another user as Owner still let Keep both queue one of one.
The revised fallback requires a direct Owner role for the signed-in
account when the configured root omits its mask. An owner observation
does not establish Add or guarantee delivery.

Restart the private recipient with the revised service and check the
same failed save, ID and export. If the owner still sees no file and
the roles and masks match, invoke Keep both once on that isolated
connection. Predict zero queued and one unknown-rights indication.
Check the original ID, failed-attempt count, owner listing and bytes
again after restarting. Do not retry the failed upload.

### Restricted root recovery result

The revised service and CLI ran from the same development build on the
two private profiles. The initial local export and all three further
exports matched the same 39 bytes. Both feeds were ready before the
single selected-mount request. B still reported Unknown with no mask.
A still reported Owner with no mask. The service considered one save,
queued zero, counted zero explicit denials and one unknown Add right.
The original export ID, one failed attempt and zero acknowledged bytes
were unchanged.

After restarting both isolated services, the first check found the owner
still indexing. Once both feeds were ready, the same ID exported exactly
again. Only B's local view showed the synthetic file. A's three-entry
root still excluded that name. Both services detached cleanly and the
failed save remains in B's isolated journal. No second upload, explicit
retry or change of permissions was requested.

This supersedes the earlier unrestricted fallback for a configured root.
The loopback tests also withheld recovery for another owner, an
unavailable role, and Write without an Add mask. They allowed the
current direct Owner on the exact configured root when the mask was
missing. Explicit lack of Add still prevented queuing. This positive
fallback was tested synthetically. The live comparison confirms the
negative branch only. It does not prove that the owner can always
create a file, or that B's first failure was a permission response.

## Owner control at the library root, 25 December 2026

Use the same library as the restricted root comparison and two
independent sessions of A with separate state, keyrings and mounts.
Check both account identities, library IDs, root IDs, ready feeds and
direct Owner observations with no mask. The first session creates one
exclusive synthetic file. Require matching bytes and item version in
both mounts. With a write handle open in the second session, replace
the first session's copy with different equal-length bytes, verify
delivery, then save a third equal-length payload via the open handle.
Expect a conflict and an exact local export in the second session.

With no other unresolved work, invoke Keep both once on that session.
Expect one copy queued and then uploaded. Verify both contents,
distinct item IDs and the original's unchanged post-edit version from
the first session and after restart. Leave the two synthetic files as
controls. Stop on any ambiguous operation or identity mismatch. Do not
retry the previous B save, change any grants or touch existing files.

### Cold control

After both reopened profiles match, use a third read-only owner
connection with a new state directory and keyring. Expect an empty
initial cache and the same two IDs, versions and exact byte sequences.
Use only metadata and downloads. This checks that the two writable
profiles did not merely return locally retained versions.

### Owner recovery result

The two writable profiles and the fresh read-only control used the same
isolated development binaries as the restricted root recovery check.
The executable SHA-256 values were
`5e28a4c9a5fda99da4dbaab70dd087a819ffca679f613ae77ea78c6ca39fa6bd`
for the CLI and
`c7d80a921084ae477e4fe8f8fbcfec90ae74e767059a1b4fbeff926aba674db0`
for the daemon. Both writable sessions identified the intended owner
and library root. Both reported Owner without an item rights mask.
Their feeds were ready and their three initial names agreed.

Both sessions read the same new 43-byte file at the same item ID and
version. While the second handle was open, the first session delivered
a different 43-byte version under the same ID. The second session's
43-byte edit conflicted. Its export matched exactly while the first
session still read its own edit. The conflict was the only upload
record in the second session.

One selected-mount Keep both request considered one save and queued
one copy. Both rights counters were zero. The second journal showed
one resolved conflict and one uploaded copy with zero failed attempts.
Both mounts now listed five entries. The original retained its first
edit and post-edit version. The conflict copy had a distinct ID and
contained the exported edit. Both sessions agreed on IDs, versions
and bytes. The first restart check preceded readiness. After both
feeds reached ready, the same comparison passed again.

After both writable mounts detached, a third, read-only sign-in for
the same owner used a new profile with no cache database. It listed
five entries and independently downloaded both exact 43-byte versions
with their expected IDs in the registered collection. B's earlier
failed creation was absent. All three test mounts detached. The two
new files remain in this library. This confirms one owner recovery at
a root without a mask. It does not establish a general Add right or
test a Personal account.

## Team library control, 25 December 2026

Use the [previously verified team library](microsoft-drive-selection-2026-12-22.md#live-result)
with A read-only and B writable on fresh isolated profiles. Compare
tenant and user identities, drive, root and the original 24-byte team
marker after B's earlier update. Inspect only synthetic controls.
Compare both root and marker roles and rights. A previously reported
Unknown on the root. B edited an existing file in the browser, which
does not establish the right to create a file.

If identities and marker match, try one exclusive creation by B with
a new random synthetic name. Expect a missing mask on the root and a
delivered file. Require a completed journal row and matching bytes
and item identities in A's independent read-only view. Compare the
new item's rights with the root. Verify after restart and leave the
control in place. If refused, check local recovery instead. No changes
to existing files, grants or memberships. A missing Owner observation
does not prove a specific site role.

### Team library result

The two new connections matched the independent identity, drive and
root records. A was read-only and B writable. Both saw two entries
and the exact 24-byte marker from the earlier team update. The item's
ID matched the original marker. Direct and group role inquiries
returned Unknown at the root and on the marker for both accounts.
Neither root reported an item rights mask. The marker reported Add,
Edit and Delete for both.

B created one new 53-byte file exclusively. Its journal recorded a
single uploaded creation under the expected root with zero failed
attempts. A read the exact bytes from the other account. Both saw the
same new ID and version. Both reported Unknown for direct and group
roles on the new file, but all three item rights were present there.
After the private service restarted, both feeds returned to ready.
Each account saw three entries, the original marker still matched,
and the new file retained its ID, version and exact content. Both
mounts detached. The new control remains in the test library.

The signed-in B session showed a public Microsoft 365 group with one
listed member, an owner other than B. The SharePoint site permissions
panel listed the owners group under full control. The site members
section included Everyone except external users and the members group.
The panel described member access as editing and viewing site content.
This is consistent with B's successful creation. It does not isolate
the assignment that authorized the operation or establish a direct
Write role on the root.

The [restricted root](#creation-result-and-next-check) and this team
root both returned Unknown and omitted rights for B. Their creation
outcomes differed. Unknown cannot justify either a positive grant or
a categorical denial. A successful ordinary creation does not establish
that resolving a failed save into a new upload will succeed. No change
was made to the owner-only fallback for recovery.

## Group projection at two roots, 25 December 2026

Compare the Graph permission fields used by Cirrove on the restricted
root, the team root, the team creation and the existing team marker.
Use separate read-only sign-ins for A and B. Verify tenant, user, drive
and item IDs. Count role and principal categories only, including
directory groups, SharePoint site groups, site users, matching users
and link facets. Predict that B sees either a site-local principal
or no applicable group on the team root. Compare the output with the
site permissions panel before interpreting the earlier Unknown result.
Stop if a page is incomplete. No membership or cloud changes.

### Group projection result

All eight read-only inquiries returned HTTP 200 in one page each.
On the team root and both files, A and B each saw three inherited
SharePoint site group entries, one each for Owner, Write and Read.
No entry matched the signed-in directory user or reported a directory
group or a link. The legacy user field and the two site group fields
on a single permission describe one entry. The site permissions panel
showed broad internal access through the members group, but the item
listing alone does not establish either user's membership.

On the restricted root A saw the same three role categories without
an inheritance source and a separate matching Owner entry with a site
user. B saw zero entries. This distinguishes the two listings for B.
It cannot predict the outcome of an individual operation. The earlier
team upload and restricted refusal remain separate observations.

For a mounted cross-check, expect the site group notice on all six
team inquiries and only A's restricted root. Expect no directory
group role, and a direct Owner role only for A on the restricted root.
Check the upload journals before and after without retrying any save.

### Mounted group comparison

With four simultaneous mounts the service and CLI matched all eight
predictions. Seven listings included site groups. B's restricted root
alone reported an empty listing. Only A on that root had a direct role
(Owner). All eight directory group roles remained unknown. Both team
files separately reported Add, Edit and Delete for both users. Neither
root supplied those flags. The site group notice concerns membership
and cannot replace the separate per-item rights check.

The team journal retained one uploaded operation. The restricted library
journals retained four uploaded operations for A and one failed operation
for B. No save was retried. All three isolated services exited cleanly and
all four mounts detached. Both temporary directory settings used btrfs.

## Recovery preview, 25 December 2026

Use the existing failed root creation on B's isolated writable SharePoint
connection. Compare the journal with the original operation, folder and
name. Confirm one failed attempt and zero transferred bytes. Require A's
independent listing to exclude that name. Check the original local export
before the preview. Run only the new `keep-both --check` inquiry twice on
B and once on A. Predict one unknown Add result for B, no accepted
candidates, no refusal attributed to an explicit Add denial and an empty
result for A. Check both journals, repeat the local export to a fresh
destination and compare all 39 bytes. Restart both private services and
repeat, using new export destinations. Stop on any unexpected state.
No ordinary keep-both command, retry, discard or cloud mutation.

### Recovery preview result

The six CLI inquiries passed. Both before and after the private service
restart, B's two checks each reported one examined save, zero preliminary
passes and one unknown Add result. A had no failed saves on either run.
B retained the original operation and journal record, one failed attempt
and zero transferred bytes. All four exports matched the original 39
bytes. A's directory still lacked the attempted file. The journals
remained at four uploaded operations for A and one failed operation for
B. All four service processes exited cleanly and both mount points were
empty of mounts after each run. Temporary storage used Btrfs.

In the synthetic five-save comparison, two passed preliminary checks,
one lacked Add, one omitted Add and one lookup failed. All five original
saves were still exportable. On the subsequent recovery request, one
of the preliminary passes had lost Add. Only one copy queued and all
four remaining saves were still exportable. Another fixture separated
a direct owner fallback from a reported Add right. The CLI test first
failed before implementation and now requires a separate check verb,
rejecting legacy or inconsistent replies without sending a second request.
A check cannot guarantee delivery or establish the missing root rights.

## Selected recovery preview, 25 December 2026

Use the isolated writable test profile B with one failed creation.
Read the saved mount selection from that profile, compare the account
and root with the registered fixture and verify the original operation.
Send the desktop's selected preview request first with a synthetic
different drive and then with the actual drive. Predict refusal for
the mismatched drive and one unknown Add result for the registered
selection. Repeat in reverse order. Require the same failed record
and exact local export before and after. No ordinary recovery request,
retry or change to the test library.

### Desktop comparison

The synthetic window first sent the queue verb immediately. With the
selected preview it sent a check first. A mismatched drive was refused.
No queue request followed a cancelled preview or a drive change while
the confirmation was open. One confirmation sent one queue request
with the same mount selection. The first large German confirmation
[cut off the button](desktop-copy-before-2026-12-25.png). The [shorter
version](desktop-copy-after-2026-12-25.png) passed the label and viewport
checks. On the synthetic X11 display, English and German at normal size
and 150% high contrast all kept the focus on Cancel. Return closed the
dialog without starting recovery. The [unknown Add case](desktop-copy-unknown-2026-12-25.png)
offered Close and explained local export. These are automated observations.

### Selected preview result

On the isolated writable test mount, both synthetic drive substitutions
were refused. Both selections matching B's actual connection reported
one unknown Add result and zero preliminary passes. The original failed
record was identical after each check. Local exports before and after
matched all 39 bytes. The isolated service stopped and its mount detached.
Both temporary directory settings used Btrfs.

This comparison sent the desktop protocol to a real service. The window
tests used a synthetic service. All 25 window scenarios passed in the
separate X11 suite. The preview describes the latest refused saves on
the selected connection. Confirmation repeats the checks and does not
reserve a particular set of files or guarantee delivery.

## Changed saves after the preview, 25 December 2026

A synthetic replacement exposed a problem with the first desktop
confirmation. One failed save passed the preview. The journal resolved
it and the resulting new copy failed before confirmation. The original
request still queued one copy of the newer save. Both previews reported
one of one, so comparing counts could not detect the change.

The revised desktop sends a separate confirmation bound to the engine,
ordered save plans and copy destinations that passed. The service repeats
the folder checks before comparing. The stale confirmation was refused,
the new save remained exportable and its own confirmation queued one copy.
The ordinary CLI command remains an independent account-wide operation.

For an isolated live check, repeat the selected preview on B's existing
failed creation twice per startup. Expect equal comparison values within
a startup and a different value after restarting only this private service.
Verify the same operation and full 39-byte local export on both sides
of the comparison. Never record the values or send a confirmation on
this live mount. The failed save is expected to remain ineligible.

### Changed selection result

A second synthetic case kept the same five operations and the same
counts. Add moved from the first save to the fourth while the fifth
remained eligible. The selected confirmation refused the changed set.
All five original exports were still available. The separate CLI-style
unbound request then performed its own checks and queued one copy.
The socket rejected malformed confirmation data. The window fixture
received the checked selection and revision only after confirmation.

On B's real test mount, both pairs of inquiries returned the same
comparison value within each startup and a different value across the
two startups. B retained the same single failed operation, with one
failed attempt and no acknowledged bytes. All four exports matched the
original 39 bytes. Both isolated services exited cleanly and the mount
detached each time. Temporary storage used Btrfs. No live confirmation
was sent. The changed-save refusals above used synthetic inputs.

A [later Business trial](microsoft-overlap-2026-12-25.md#results)
confirmed two eligible previews with fresh revisions on separate
profiles and verified both copies after a further restart.
