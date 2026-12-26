# OneDrive folder relocation, 24 December 2026

## Conditional Graph requests — registration

B creates one fresh test subtree in the isolated rename library. Only
A receives direct Write on that subtree. Each of six child folders
contains a different synthetic marker. Keep source and destination
under the same grant and in the same drive. Check the original IDs,
parent IDs and marker contents on both sides. Use ordinary folders
only, require an unused destination name and keep conflict behaviour
fail. Do not retry a dispatched PATCH. Stop on ambiguous outcomes.

For 1 and 2, B renames each source before A uses the original version.
Predict HTTP 412 for both a rename in place and a move to a sibling
folder with that old version. For 3 and 4 use the current version for
the same two operations and expect HTTP 200 with a changed version and
the original folder ID. B verifies the four resulting locations and all
marker identities and bytes. Reserve 5 and 6 for the mount. No deletion,
public links, external recipients or notification mail. These checks do
not establish behaviour on personal drives or across different grants.

## Graph result

B created the subtree, destination and six sources with six markers
(14 responses with HTTP 201). The direct grant returned HTTP 200.
B changed the first two names before A's attempts. A's conditional
PATCH returned 412 for both stale versions and 200 for both current
versions. B then verified all six names, locations, folder and child
IDs, one child per folder and exact downloaded bytes. Versions changed
for 1–4 only. This is one observation per condition under a shared
grant with Edit, Delete and Add present. It establishes no minimum
permission set.

## Mounted checks — registration

Use a private build with the two folder capability flags enabled only
for this experiment. Keep the distributed adapter unchanged. Use two
new isolated mounts of the same library, A writable and B read-only.
Predict one applied journal entry per operation, no upload jobs, stable
folder and child IDs and identical marker bytes after A renames 5 in
place and moves 6 under Destination with a new name. Require unused
targets. Observe B independently and check both mounts again after
restarting only the private service. Stop on ambiguity without replay.

## Mounted result

Both accounts indexed 40 items each. A renamed Folder-5 to After-5.
The journal showed applied while both stored metadata snapshots still
had the old name. Both mounted directory listings subsequently showed
After-5. After a private service restart and catch-up, both snapshots
and both paths passed the identity and content checks. No rename was
repeated. A then moved Folder-6 to Destination/After-6. Both mounted
listings showed the new location and no old entry before a second
private restart. B independently checked all six folders and downloaded
the six matching markers through Graph. All six versions differed from
their original versions.

After the second restart both mounts and their stored metadata agreed
on the two new paths, original folder and marker IDs, changed folder
versions and exact marker contents. The journal contained two applied
entries with receipts and zero failed attempts, and no uploads. Both
private mounts were detached. This does not measure propagation time.

The experimental build changed only the two OneDrive folder capability
flags. Both operations had a common grant. Separate source and parent
restrictions, changes of grant and other drive types remain untested
here. Leave both capabilities disabled in the regular build.

## Separate grants — registration

B creates a second subtree under the library's existing Read grant.
Give A direct Write on each of six ordinary source folders with a
unique marker and on one destination. Leave the source parent and a
second destination read-only. Check the three parent masks, source
masks, identities, original versions and bytes before using conditional
PATCH once per source. Predict 403 for both in-place renames (1–2),
200 for moves with new names to the writable destination (3–4), and
403 for moves with new names to the read-only destination (5–6).
B independently checks actual names, parents, versions, IDs and marker
bytes. Abort on ambiguous responses and never replay. This comparison
varies the destination grant as a whole, not a single bit.

## Separate grants result

B created nine folders and six markers (201) and granted A direct
Write on the six sources and one destination (seven responses with
200). A observed Add, Edit and Delete on each source and the writable
destination, and none of those three on the enclosing folder or the
read-only destination. All six source versions matched before dispatch.

| Operation | Target | HTTP responses | Versions changed |
| --- | --- | --- | --- |
| Rename in place | Read-only parent | 403, 403 | 0 of 2 |
| Move and rename | Writable sibling | 200, 200 | 2 of 2 |
| Move and rename | Read-only sibling | 403, 403 | 0 of 2 |

B verified all six paths, parent IDs, folder and marker IDs, versions,
child counts and exact marker bytes. A read-only source parent did not
prevent the two moves to a writable sibling. Checking the destination
also matters for an in-place rename. The grants varied several rights
together, so this does not isolate Add from Edit or Delete. These were
Graph requests. The regular mount still declines both folder actions.

## Individual rename rights — registration

Use the dedicated test level from the [file comparison](microsoft-rename-bits-2026-12-24.md)
on the same isolated library. Create a fresh parent and ten ordinary
folders with distinct markers. Only 1–4 get direct Write for A.
Keep the other Read bits fixed. For 1–2 set the parent to Add alone
among the three tested rights, for 3–4 Edit and Delete without Add.
For 5–6 give parent and source Add and Edit, for 7–8 Add and Delete,
and for 9–10 all three. Predict 200 for 1–2 and 9–10, otherwise 403,
by analogy with files. Observe each effective mask, parent, original
version and marker before one conditional rename with an unused name.
Stop on ambiguity and do not replay requests. Restore the dedicated
level to Read and verify as A. Have B confirm every path, identity,
version change and marker. No deletions or changes to built-in levels.

## Individual rename rights result

A observed these combinations before dispatch. The table shows only
the three variable rights. The other parent bits matched the earlier
file comparison. The four direct grants had the same complete source
mask. Each inherited source matched its parent's full mask.

| Folders | Source | Current parent | Both responses |
| --- | --- | --- | --- |
| 1–2 | Direct Write | Add | 200 |
| 3–4 | Direct Write | Edit, Delete | 403 |
| 5–6 | Add, Edit | Add, Edit | 403 |
| 7–8 | Add, Delete | Add, Delete | 403 |
| 9–10 | Add, Edit, Delete | Add, Edit, Delete | 200 |

After a change the previous rights sometimes remained visible. No
request to rename was sent until the expected rights appeared. All
ten requests included the existing parent ID and current version.
The comparison supports checking parent Add and source Edit and Delete
when reported. In the inherited cases, source and parent vary together.
This does not isolate a possible additional dependency on source Add,
or establish the rules for a move to a different parent.

B checked all ten folder and child identities, paths, counts and exact
marker bytes. Only 1, 2, 9 and 10 had new names and versions. After
restoring the test level to Read, A observed the original Read mask
on the parent. The four direct test grants remain on synthetic folders.

The combined file and folder regression test failed before the worker
checked folder Delete. It now covers both item types under five mask
combinations each, including explicit refusal before any write and a
successful conditional PATCH. Mounted OneDrive folder operations
remain disabled.

## Cross-parent moves — registration

B creates a new test subtree with two children. One inherits the
library role, the other gives A direct Write. For each of four levels
on the inherited side (Add only, Delete only, Edit and Delete, all
three) use eight new items. In each direction move two files and two
non-empty folders, one of each with its existing name and one with a
new name. Always include name and parent in the conditional PATCH, as
Cirrove does. Require unused targets and original versions. Compare
the full source, source parent and target masks before dispatch,
verify bytes and IDs, and never retry a dispatched request.

The current rule predicts success for Direct to Inherited with Add,
and for Inherited to Direct with Delete, regardless of name or kind.
Expect 403 otherwise. The Delete-only arm tests whether changing a
name also requires Edit. B checks all final paths, identities and
bytes after restoring the test role to Read. One request per cell
is exploratory. Use new items for confirmation of unexpected results.

## Cross-parent confirmation — registration

The first Delete-only sources failed even when the name was unchanged,
whereas Edit plus Delete succeeded. Use a fresh subtree, fresh markers
and the same direct Write destination. Run Edit plus Delete first,
then Delete alone, then Edit alone. Each arm uses one unchanged and
one renamed file and the same two operations on non-empty folders.
Predict four 200 responses followed by eight 403 responses. Keep all
Read bits fixed. Check each original version, mask and marker before
the conditional request. B checks all final identities, contents and
paths after restoring Read. Do not retry dispatched operations.

## Cross-parent results

Each cell represents four PATCH requests, one file and one non-empty
folder each with a retained name and a changed name. All requests in
each cell agreed. Direct means a folder with direct Write for A.
The source and its parent had the same complete mask in every case.

| Variable rights on inherited side | Direct to inherited | Inherited to direct |
| --- | --- | --- |
| Add | 4 × 200 | 4 × 403 |
| Delete | 4 × 403 | 4 × 403 |
| Edit and Delete | 4 × 403 | 4 × 200 |
| Add, Edit and Delete | 4 × 200 | 4 × 200 |

B checked all 32 locations and names, original IDs, child counts,
marker identities and bytes. All 16 successes changed version.
All 16 refusals preserved the original version. A verified Read
again on the inherited parent after the role was restored.

The Delete-only arm contradicted the prediction. Even keeping the
name, a source with Delete but no Edit was refused. The request
still included the name. A PATCH omitting name was not tested.

In the second subtree all four Edit plus Delete sources moved to the
direct Write destination. All four Delete-only and all four Edit-only
sources returned 403. B verified the twelve final names and parents,
IDs, versions and exact bytes. Only the four successes changed version.
A confirmed the original Read mask after the dedicated level was
restored. The two direct grants on the synthetic test folders remain.

Across both series, 20 requests succeeded and 24 were refused. The
results support checking Edit and Delete on the source and Add on
the target when reported. They do not prove which of the source and
its parent must have Edit, since their masks varied together here.
In the [separate grants result](#separate-grants-result), direct Write
on the source folder allowed moving out of a read-only parent.
Do not infer a requirement for Edit on the source parent or change
the rules for recycling and replacement by rename.

## Mounted cross-parent moves — registration

Use the regular development build with two new private mounts of the
test library. B creates four synthetic files in an inherited folder
and gives A direct Write on a sibling destination. In the first pair
give A Delete without Edit on the source. Predict EACCES with no
journal activity, one file retaining the name and one changing it.
With Edit and Delete on the second pair, predict two applied entries
and no uploads. Confirm masks, CLI advice, IDs and contents before
each pair. Use unused targets and stop on ambiguity without replay.
Restore Read on the dedicated role. B independently verifies all four
outcomes. Recheck both mounts and the journal after restarting only
the private service. Leave the regular mount's folder capabilities off.

## Mounted cross-parent result

Both isolated mounts indexed 155 items. A confirmed the source masks
and direct Write destination independently before each pair. The CLI
reported missing source Edit on files 1–2 and unverified moves with
Edit, Delete and Add present on 3–4. A used the regular development
mount to move each file exactly once.

| File | Name at destination | Source rights tested | Result |
| --- | --- | --- | --- |
| 1 | Unchanged | Delete | EACCES, empty journal |
| 2 | Changed | Delete | EACCES, empty journal |
| 3 | Unchanged | Edit and Delete | Applied, no failed attempt |
| 4 | Changed | Edit and Delete | Applied, no failed attempt |

No upload jobs were created. Both directory listings showed 1–2 in
the original folder and 3–4 at the requested destinations. A confirmed
the inherited parent had returned to Read. B independently verified
the four file IDs, names, parents, versions and bytes via Graph.
Only 3–4 changed version. After a private daemon restart both mounts
and their metadata indexes agreed with B. Exactly two applied receipts
remained. Both mounts detached cleanly. The direct Write grant remains
on the synthetic destination. Folder moves were not enabled.

## Local write status and SharePoint rights — registration

Use fresh isolated sessions for A (write grant) and B (read-only
connection) on the same library. Read only. Check both identities,
kernel mount options, status, four established IDs, locations and
bytes. Compare the CLI with the item-access response for file 1 and
both folders. Expect A to lack Edit and Delete on file 1 and have Add
on folder 2. Expect B, the library owner, to retain Edit and Delete on
file 1 and Add on folder 2 even though Cirrove prohibits local writes.
Expect status and kernel options to agree. Check that the CLI reports
the rights separately from the local restrictions and never offers
permanent deletion for B. No upload, sharing change or deletion.

### Files follow-up — registration

In the same sessions, send the Files extension's bound inquiry on the
file and each folder for each account. Expect all six extension
summaries to agree with the CLI, including the German read-only rights
lines for B. Expect both labels in offline and access selection and only
A in the permanent deletion inquiry list. Call no deletion command.

### Local write status and SharePoint rights — result

Each fresh mount indexed 158 items. Both account and drive identities,
kernel options, service status, four file locations, versions and bytes
matched the expected state. For each item below the service reported
these rights in the same library.

| Account | Local mount | File 1 | Folder 1 | Folder 2 |
| --- | --- | --- | --- | --- |
| A | Read-write | No Edit or Delete | No Add or Delete | Add and Delete |
| B | Read-only | Edit and Delete | Add and Delete | Add and Delete |

The CLI matched the service on both accounts. For B it reported local
read-only restrictions alongside the rights for the file, its parent
and the proposed destination. Neither account qualified for permanent
deletion confirmation on file 1. Both remained selectable for access
and offline actions. Only A was selectable for a deletion inquiry.

The Files extension's summary function agreed on all six bound
inquiries. B's German summaries also showed the reported rights.
This exercised the extension with live replies outside the Files UI.
The CLI and extension regression tests failed before the display
change. Both mounts detached cleanly. The trial issued no cloud
modification and did not verify that a positive right guarantees success.
