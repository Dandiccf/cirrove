# Conditional OneDrive content replacement, 24 December 2026

Does an item-ID content PUT protect a competing edit on the same
Business drive used for the [group trial](microsoft-move-rights-2026-12-24.md#protocol-result)?
Test exclusively on new synthetic siblings in the existing isolated
view-only folder. Leave existing items, links and grants alone.

Use independent files for stale and matching ETags in three pairs.

| Pair | Writer | Payload |
| --- | --- | --- |
| 1, 2 | Owner | Empty, as in the existing empty replacement path |
| 3, 4 | B with direct file Write | Unique nonempty marker |
| 5, 6 | B with group Write only | Unique nonempty marker |

A creates all six with collision refusal. Use authenticated grants
without notifications for the four recipient cases. After granting,
verify identities, permissions and original bytes. Record the original
ETag privately. A then writes a distinct competing version, using
the original ETag, and verifies its bytes and changed ETag. Require
each writer to see the competing bytes, ETag and original location
before attempting a write. Use the original ETag on odd files and the
current one on even files. Only on these disposable files, a successful
stale write may overwrite the synthetic competing marker.

Predict 412 with unchanged content and ETag for each stale request,
200 with the new bytes and a changed ETag for its control. A permission
error alone does not establish version protection. Require independent
fresh reads by A of all locations, bytes and versions. Stop on unknown
content, wrong identity, uncertain responses or mismatched setup.
Never repeat an uncertain mutation. No automatic fallback or production
mount changes. One observation per condition cannot establish general
reliability.

## Result

A verified all six original contents and the changed ETags after the
competing writes. B's membership check succeeded. Both writers then
verified the competing versions immediately before their requests.
A new owner login checked all six IDs, parents, grants, versions and
downloads independently.

| Case | Stale request | Matching request |
| --- | --- | --- |
| Empty owner replacement | 412, competing 47 bytes and version intact | 200, empty file, new version |
| Direct recipient Write | 412, competing 47 bytes and version intact | 200, exact 45 bytes, new version |
| Group recipient Write | 412, competing 47 bytes and version intact | 200, exact 45 bytes, new version |

The recipient metadata projection used by the adapter reported
Business and the expected tenant on both linked stale controls. This
result covers conditional requests made by the test client on one
date and tenant. It does not show what a mount does after a lost reply.

## Mounted comparison

For fresh, nonempty linked replacements up to one 320 KiB fragment
unit, try a conditional content PUT when the item identifies a Business
drive and the configured tenant. Predict that a writable recipient
profile can replace files 4 and 6 through the same shared folder.
Keep files 3 and 5 as competing-version controls. Check the original
view-only marker, direct sibling, feed state and both parent identities.
Before each edit require the expected bytes and item ID. Verify a
changed version and exact content independently as A. Record failed
exports separately. No retries through a different transport.

The first mounted test should also include a new version of the
previously refused group file, conditional on its owner-confirmed
60-byte version. Keep its three earlier failed journals offline.

### Mounted result

Files 3 and 4 reported direct Write. Files 5, 6 and the prior group
file reported direct Read and unknown group access. All showed unknown
inheritance. All versions and bytes matched before editing. The fresh
writable mount uploaded three different 71-byte replacements. Each
journal record identified the intended item on A's drive and the
original ETag, with no session key. A independently verified all
three new versions and exact downloads. Files 3 and 5 retained their
competing versions. The unrelated markers matched and the three edits
remained uploaded after restart. The previously refused group file
now contained the intended replacement. Earlier journals were not
retried. This does not turn an observed Read role into a write grant.

## Offline competing edits through the mount

After the above controls passed, use files 3 and 5 for a separate
competition trial. Keep files 4, 6 and the previous group file
unchanged. Start only the isolated recipient profile in a namespace
without external connectivity. Require both originals to be readable
and verify their versions. Queue distinct local edits and export both.
As A advance just files 3 and 5 using their confirmed ETags and check
the new versions and bytes. Restart B online. Expect two conflicts
rather than silent overwrites. Verify exact export and independent
owner reads after reconnect and check both records across restart.
No explicit retry, conflict resolution or deletion.

### Offline result

The isolated network namespace had only loopback and both feeds
reported offline. Each 46-byte local replacement retained the intended
drive, item and base ETag. The first export command returned an error
without a destination file. The reason was not captured. The private
offline service stopped. Both journal entries were present in
verification. Reopening offline without repeating either save produced
two exact exports. A independently advanced the two files and verified
the new 55-byte versions before B reconnected.

During retry backoff both exports matched again. The two operations
then became conflicts with the original operation identities. A still
read both competing versions and all three previous controls. After
a service restart B exported both local edits exactly again. No
operation was retried manually. This tests offline recovery and
reconciliation. It does not establish that either queued edit reached
a PUT. The separate stale requests above test that endpoint directly.

## Regression coverage

- `small_linked_business_replacement_uses_one_conditional_content_put`
  initially observed the session request instead of a content PUT.
  It exercises the worker, real journal and adapter on loopback with
  success, conflict, permission refusal and an uncertain 202 response.
- `direct_linked_put_requires_a_changed_version_at_the_original_location`
  initially accepted a receipt with the original ETag. Missing or
  unchanged versions, moved files and renamed files now require
  reconciliation.
- `linked_payload_selection_is_bounded_and_excludes_creates_and_primary_items`
  checks both size boundaries and rejects a different payload digest.
- `linked_replacement_keeps_sessions_without_business_evidence_and_respects_policy`
  covers missing metadata, library and Personal drive types, a policy
  block, tenant mismatch and version conflict.
- `lost_linked_put_response_reconciles_contents_without_another_write`
  drops the reply after receiving the body. The next requests are
  reads only. Equal-length differing content yields a conflict.

## Size boundary and recipient-specific edit links

Use eight more new files under the unchanged view-only folder.
For each grant, edit one file to exactly 327,680 bytes and a separate
file to 327,681 bytes. Keep distinct source and replacement markers.
A verifies each ID, version, byte sequence and grant before B starts.

| Files | Additional grant | Prediction at 320 KiB | Prediction one byte above |
| --- | --- | --- | --- |
| 1, 2 | Direct file Write for B | Uploaded | Uploaded |
| 3, 4 | Group Write including B | Uploaded | Session may be refused |
| 5, 6 | Edit link limited to B | May require redemption | May require redemption |
| 7, 8 | None | Refused | Refused |

For test setup only, use the [Microsoft Graph beta createLink request](https://learn.microsoft.com/en-us/graph/api/driveitem-createlink?view=graph-rest-beta)
with users scope, only B as recipient and notifications off. No link
redemption, public or organisation link, invitation email or tenant
setting change. Do not retain or print link URLs. Validate the returned
scope and recipient evidence before treating the setup as established.
Cirrove itself uses its normal Graph endpoints. A link grant must not
be silently counted as a direct role.

Use a new private writable B profile. Require matching account, drive,
shortcut, identities, bytes and versions. Compare direct and optional
group roles before trying one in-place edit per file. Require unchanged
unrelated controls. Compare all journal entries, exact private exports
of unsuccessful edits and independent owner downloads. Observe the
outcomes across restart. Keep mixed or unexpected outcomes explicit.
No automatic transport change. This comparison tests outcomes at a
boundary, not performance or reliability across tenants.

### Boundary results

A confirmed the expected grants on all eight siblings before and after
the trial. B opened each file through the same mounted shortcut, wrote
once and closed successfully. The group inquiry returned Unknown on all
eight. Every inheritance marker was unknown. The direct role below is
what B saw before saving. Outcomes come from the journal and A's
independent downloads, not the local close.

| Additional grant | B direct role | 327,680 bytes, conditional PUT | 327,681 bytes, session path |
| --- | --- | --- | --- |
| Direct Write | Write | Uploaded | Uploaded |
| Group Write | Read | Uploaded | Uploaded |
| Edit link for B | Read | Uploaded | Uploaded |
| None | Unknown | Failed at begin | Failed at begin |

A received six exact replacements with changed versions. Only the three
larger successful saves recorded session keys. The two controls kept
their original 47 bytes and versions. Each recorded one failed attempt,
zero transferred bytes and no session key. Both local edits exported
byte for byte before and after restarting B's isolated daemon. All eight
journal outcomes and mounted edits survived restart. Unrelated controls
matched throughout.

The larger group save succeeded on this sibling despite the earlier
[HTTP 403 on a different file](microsoft-move-rights-2026-12-24.md#protocol-result).
The cause of that difference is unresolved. Both named-link saves worked
without a separate redemption step. These observations cannot identify
which grant authorised a request, establish inheritance or predict moves
and deletions. A direct Read report alone would have missed four successful
saves. Each cell represents one file in one Business tenant.

### Recipient visibility after the boundary trial

Before querying, predict that B will see both direct writers but not
both indirect grant types. Compare unprojected permissions with the
client's selected fields, using a fresh read-only login. Check identity,
parent, content and version against the owner observations. Count only
visible grant shapes. Check for continuations. A visible role after the
save cannot establish the exact permission used during the save.

Both listings agreed for all eight files. B saw direct Write on 1 and
2, direct Read plus group Write on 3 and 4, direct Read plus a named
edit link on 5 and 6, and only one row without a matching user or
group on each control. No continuation appeared. The prediction about
missing indirect grants was wrong. The group and link entries were
visible in both representations. This observation was after the saves.
It cannot establish what Graph returned before them.

### Group identity correction

Both group entries had a V2 group, a numeric site principal with a
security claim matching that group's UUID, and a legacy user carrying
the same UUID. The item, drive and tenant matched. Cirrove discarded
the combined identity before asking about membership. The regression
test `sharepoint_security_group_requires_matching_claim_legacy_id_and_membership`
first failed because the expected membership query never arrived.

The adapter now checks that exact combination before considering the
V2 group for membership lookup. A mismatched claim, legacy identifier,
reported group or alias tenant, or missing membership cannot establish
the role. The direct role path and the operation checks are unchanged.

A fresh isolated B mount with the corrected build verified identity,
contents and version changes for all eight files. The optional group
inquiry reported Write on 3 and 4 only. Both still showed direct Read
and unavailable permanent deletion confirmation. The older group
sibling now also showed direct Read and group Write. Its earlier
owner-only listings are historical evidence. No edit was submitted in
this retest. Both personal links remained separate from direct and
group Write. Link-specific reporting and effective access per operation
remain open.

### Named edit link diagnostic

Before retesting, expect only 5 and 6 to report a named edit link.
Check all eight identities, versions and bytes in a fresh B profile
with and without the optional group request. Expect direct Read and
unavailable permanent deletion confirmation on 5 and 6. Check that the
other six files retain their previous roles. No edits or redemption.

The test `named_edit_link_is_separate_from_direct_access` initially
missed the positive link. The adapter now checks the users scope,
edit type, Write role, V2 recipient ID and expiry separately. A
reported recipient tenant must match. A view link, an anonymous or
organisation link, a different recipient and an expired link produced
no hint in fixtures. The link URL is neither retained nor opened.

On the fresh mount all 16 inquiries matched the prediction. Both
variants reported the named link on 5 and 6 only. Direct Read remained
unchanged and deletion confirmation unavailable on both. Only 3 and 4
reported group Write with the option enabled. No role was promoted and
no file was changed during the diagnostic. This is a CLI observation.
It does not prove that the link will authorise a particular operation.

### Files access dialog

Use the same eight Business files, a fresh B profile and the previously
checked service binaries. Load the development Files extension with its
German catalogue on a private X display. Activate the real menu item
using a synthetic selection object pointing at each mounted file.
Inspect the GTK labels. Expect no group inquiry until explicit activation,
group Write on 3 and 4 only and the named link on 5 and 6 only. Require
unchanged direct roles, unavailable deletion confirmation on 3 through
8 and no change request. Check closing the first dialog separately.
This checks the extension and service together, outside the installed
Files process. No file edits or link redemption.

The initial dialog and the eight pairs displayed the expected German
direct roles. Only 3 and 4 displayed group Write after the second
activation. Only 5 and 6 showed the link in both dialogs. Closing the
first dialog for 3 sent no group query. The two snapshots each used
status, item-access and status. Both upload and mutation queues stayed
empty. No installed daemon or file manager was restarted.

For an additional automated layout check, repeat on files 1, 3, 5 and
7 at 144 DPI in GTK HighContrast on the 1450 × 1050 display. Expect
the named link and long title to require wrapping. Check the mapped
labels for Pango ellipses and sizes beyond their allocation, and
compare window size to the screen. This cannot replace independent
visual review.

Two initial readings observed zero allocations before GTK finished
layout. The first run also reported Adwaita in GTK settings despite
the environment override. Exclude that run from the layout result.
The repeat explicitly set and read back HighContrast and 147456
units of 1/1024 DPI, then waited for mapped windows of positive size.
The eight dialogs each used 725 pixels in width. Heights were 379
and 406 for each direct, group and restricted pair and 432 and 459
for the link pair. No mapped label reported Pango ellipsis or a text
size exceeding its allocation by more than one pixel. This checks
geometry at one screen size, not contrast ratios or keyboard usability.
The isolated service and X server were stopped and the mount released.

## Per-item fields under the existing delegated grant

Can the current read-only connection distinguish previously writable
and restricted items from fields in their SharePoint list items?
Use B's read-only connection without adding permissions. Verify all
eight boundary identities plus the common team marker and the new
read-only library marker. Request only the item ID and selected
[fields](https://learn.microsoft.com/en-us/graph/api/resources/fieldvalueset?view=graph-rest-1.0)
through the drive item. Include a filename control. Compare availability
of PermMask and EffectiveBasePermissions, treating neither as promised
by Graph. Predict the filename may be available but the other values
will be absent or access will be refused. A missing field, a failed
lookup and a reported denial are different observations. Do not use
undocumented values to enable any operation.

### Field presence and next comparison

The first prediction was wrong. B received the matching list item ID,
filename and a PermMask value on all ten files, with no
EffectiveBasePermissions value. A second check confirmed ten
hexadecimal-prefixed strings. Test both accounts on the same IDs.
Using the [Microsoft WSS rights mask](https://learn.microsoft.com/en-us/openspecs/sharepoint_protocols/ms-wssfo/e301f73a-002c-40a0-a24d-25a43784e840),
predict B's EditListItems bit is set on 1–6 and 9 and absent on
7, 8 and 10. Predict A sees EditListItems on all its personal items.
Record ViewListItems, AddListItems, EditListItems and DeleteListItems
as flags only. Compare the same file with different callers to rule
out a static item property. Do not equate any flag with provider
acceptance, permanent deletion rights or the OAuth write scope.

### Caller comparison

All ten item IDs and names matched on each account. View was present
throughout. B had add, edit and delete on 1–6 and 9 and none of these
three on 7, 8 and 10. A had all three on all ten items. This matched
the predicted differences. The check used read-only access. The flags
therefore describe the user's rights separately from the token's scope.

A second query expanded listItem and its selected fields on the drive
item. B's ten outer versions matched the immediately preceding item
lookups and the flags agreed. The actual metadata selection, including
publication and pending operations, returned no mask for B's drive
root. It reported edit on the shortcut itself even though its target
folder was view-only. A folder check must resolve the target. List
item ETags did not provide an exact pair with the drive item ETags.
Use the outer drive item for the version check, compare tenant and
drive, and check the nested list item ID and filename.

### Mounted rights prediction

Using B and the same ten files in a fresh writable development mount,
expect the eight replacement results to align with the observed edit
flags. Check the two library markers, including the view-only folder
behind an editable shortcut. Keep group and named-link evidence
separate. No positive bit should relax deletion confirmation.
Compare the original two refused [mixed-grant moves](microsoft-move-rights-2026-12-24.md)
and an inquiry in the reverse direction for the previously successful
move, with no move dispatched. Expect a missing destination add right
and a missing source delete right respectively, and both flags on
the reverse control. Verify no queued edits, and repeat after restart.

### Mounted rights result

All four feeds were ready. The ten byte comparisons and rights checks
passed. The first CLI build reported the missing destination add right
but refused the second comparison twice as if the source had no version.
The service had correctly withheld the deletion target. The CLI needed
to use the separate source path and scope. Reproducing the service
reply in the CLI test failed before the fix.

The corrected build passed the whole sequence twice, including after
a service restart. Each pass found edit, add and delete on seven files
and none on three. Only 1, 2 and 9 passed local permanent deletion checks.
The private and team folder inquiries reported different add rights
despite both being shortcuts. Group Write appeared only for 3 and 4,
named edit links only for 5 and 6. The move comparisons identified
the missing destination add right, the missing source delete right
and both reported rights for the reverse control. No move or deletion
was attempted. Upload and mutation queues were empty before and after.
The flags agree with the earlier eight replacement outcomes. They do
not predict session availability or verify permanent deletion.

### Updated Files dialog prediction

Repeat the 144 DPI German HighContrast check above on 1, 3, 5 and 7.
Expect the replacement and recycle summaries to report edit and delete
rights on the first three and neither right on 7, with or without the
group lookup. Retain the same geometry limits and request checks.

### Updated Files dialog result

All eight dialogs matched the predictions. At 725 pixels wide, the
heights before and after the group lookup were 432 and 459 for 1
and 3, 486 and 512 for 5, and 406 and 432 for 7. No mapped label
exceeded the allocation tolerance or reported ellipsis. Neither
journal contained work. This was an automated GTK check against
the isolated service. Independent accessibility review remains open.
