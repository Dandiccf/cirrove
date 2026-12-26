# Source and destination rights, 24 December 2026

Can the inquiry distinguish a missing source grant from a missing
destination grant on one shortcut route? Use the existing synthetic
view-only folder in A's Business drive. Create four distinct subfolders
as A. Keep the parent and existing children unchanged. Give B direct
Write only on folders 1 and 4, with sign-in required and notifications
off. Leave folders 2 and 3 under the parent view grant. Create three
distinct markers as A, two in folder 1 and one in folder 2. Require
exclusive names, known IDs, versions, parent locations and exact bytes.

| File | From | To | Prediction |
| --- | --- | --- | --- |
| 1 | 1, Write | 3, view | Destination refuses |
| 2 | 2, view | 4, Write | Source refuses |
| 3 | 1, Write | 4, Write | Same-drive move succeeds |

On a new private writable B profile verify both feeds, the drive, root,
original marker and recipient control before comparing the folder and
paired file inquiries. Record roles, inheritance flags, page counts,
creation and move guidance. Do not equate an omitted role with denial.
Try one non-replacing rename per new file through the mount. Compare
immediate and settled paths, journal state and restart. Verify all
three files independently as A. Record failed preconditions separately
from provider refusals. If a move never reached the provider, compare
against a separate conditional move only after verifying no outstanding
retry, original version and destination absence. No deletion, overwrite
or change to unrelated shares. Stop on mismatching identity or bytes.

## Mounted result and independent request

All folders had the expected parent and recipient grants. The three
files matched the owner-side bytes, IDs and versions. B's primary and
linked feeds were ready. The unrelated controls matched. Inquiries
reported a single page for each resource, unknown inheritance throughout,
and no continuity or path warning. The four standalone folder roles in
order were Write, Unknown, Unknown and Write.

| File | Source role | Destination role | Creation at destination | Journal after restart | Independent owner read |
| --- | --- | --- | --- | --- | --- |
| 1 | Write | Unknown | No direct write grant reported | Failed | Original location and version |
| 2 | Unknown | Write | Permission unverified | Failed | Original location and version |
| 3 | Write | Write | Permission unverified | Applied | New location and version |

Rename or move was unverified for all three. Every local non-replacing
rename returned success. The mounted view showed only the new paths
with exact bytes, including after a private service restart. A's three
downloads also matched the original bytes. Only file 3 had an applied
receipt. The other two journal records retained one failure each and
the original collection, item and parent identities. Status reported
two stuck changes and zero failed uploads. Neither retried on restart.

The journal alone does not establish whether the two failed operations
reached Graph. After stopping B's private daemon and verifying detachment,
compare only files 1 and 2 as B directly. Require the exact source
identity, original version, bytes and parent, a verified destination
under the same shared folder, and an unoccupied destination name.
Use the original ETag as a condition, refuse collisions, record the
HTTP status only and never retry an uncertain result. Expect refusal
on both. Verify all three locations independently again as A.

Both independent conditional moves returned HTTP 403. A new owner
check again found files 1 and 2 at their original locations with the
original versions. File 3 kept its new location. All bytes matched.
These responses apply to the independent requests. The failed journal
entries do not identify the provider's HTTP response.

## Repeat the inquiries on a new profile

With a new profile and an empty journal, test the proposed move
summary without sending any more changes. File 1 should flag the
destination and file 2 the source. Compare file 3 from folder 4 back
to folder 1, predicting unverified permission. Compare file 2 to
folder 3 to check the case where neither end reports a direct write
grant. Check the original owner-confirmed bytes and paths first.

### Summary result

The initial synthetic CLI comparison failed because the proposed move
summary was absent. The updated
`proposed_move_reports_missing_direct_grants_without_treating_roles_as_permission`
covers missing source, destination and both grants, two write roles,
an owner, group Write and source retention precedence.

A new writable B profile had the expected owner-confirmed bytes and
locations. The new CLI indicated the missing destination grant for file
1, missing source grant for file 2, and both missing grants for file 2
towards folder 3. File 3 towards folder 1 showed unverified permission.
No upload or mutation was present before or after these inquiries.
The private mount detached cleanly.

This result applies to one Business tenant and folder grants. Neither
a missing direct role nor an observed 403 establishes why all future
moves would fail. Group, link and broader operation coverage remain open.

## Group grant on a single sibling

The isolated administrator created an ordinary security group with
only B as a member. No license, directory role or public link. A will
create a new unique marker in the existing view-only shared folder
and grant the group Write on that file only, with sign-in required
and no invitation email. Verify the group object and absence of an
individual Write grant to B in the owner listing. Record whether
Graph reports a directory group or only a site principal. Compare
the original view control and direct Write sibling with the new file
in a fresh B profile, both with and without group lookup. Expect
Write only in the optional group result if the group is exposed and
membership can be confirmed. Otherwise expect Unknown. After verifying
identity, version and bytes, try one replacement of the new file from
B. Predict success. Compare bytes independently as A. No deletion,
change of existing grants or edits to either control.

### Initial group result and retry plan

A saw the exact group ID under the directory group field with Write,
no invitation or link, and no direct user Write. B's personal and
linked feeds were ready. The 25-byte view control and 44-byte direct
sibling remained readable. The latter reported direct Write. The new
51-byte file reported Unknown or Read for B across repeated checks,
unknown inheritance and Unknown for the optional group role. The
60-byte replacement closed locally but failed. Its export matched.
The owner still saw the original version and bytes. A separate B
membership query confirmed membership, but three B permission listings
each showed only the owner. None exposed the group ID to check.

Reauthenticate B to allow for delayed membership propagation. Confirm
a single failed operation, original identity and version, and export
again before an explicit retry. If still refused, stop the test daemon
before a separate conditional replacement as B. Use only the same
synthetic edit, original ETag and file ID after checking the original
bytes, folder, drive and account. Record HTTP status and check the owner
again. A successful direct request would leave the original local
failure isolated for recovery. Never retry a successful or uncertain
request.

### Independent group replacement

The matching export and the single operation's original item, drive
and ETag were confirmed after reauthentication. The explicit retry
still ended in failure. With that isolated mount detached, a separate
B login confirmed membership again, the original version and bytes,
and equality of the submitted bytes with the export. Conditional
content PUT returned HTTP 200. A saw a new version, the exact edited
60 bytes, no individual Write grant for B and the original group grant.
The 25-byte control was unchanged. Do not retry the old journal.
Cirrove uses an upload session for nonempty replacements. The simple
PUT cannot identify whether timing, the request type or a client
precondition explains the different outcomes.

## Fresh group replacement

Read the new owner version independently and use another empty B
profile. Confirm the same controls, exact 60 bytes and version.
Compare direct and group roles once more. Save distinct bytes once
through the mount, capture the journal state and compare A's fresh
read. Expect group visibility may still be missing. If unsuccessful,
check for a policy failure and export the operation. Do not replace
the file through another method in this trial.

### Fresh group result

A confirmed the new version and the 60 bytes before B started. The
fresh profile matched them and both unrelated controls. The direct role
on the group file again varied between Read and Unknown. The group
result remained Unknown. B closed the new 64-byte replacement. The
journal reported failure, a session reference and zero recorded transfer
bytes. Export matched all 64 bytes. The capture of the specific
unavailable-retention warning was empty. These observations cannot
locate the failed request or prove that no bytes went over the network.

A's fresh check found the same 60-byte version instead of the expected
64-byte version. A separate download matched the 60 bytes exactly.
The group Write grant and lack of direct recipient Write persisted.
The private daemon stopped, the mount detached and the second failed
save remains isolated. The original viewer control was unchanged.

The member lookup, recipient permission listing, conditional content
PUT and Cirrove upload session are distinct checks. A successful
membership lookup cannot recover a group ID absent from the recipient
listing. A successful simple PUT does not authorize an automatic
fallback after a failed upload session.

## Locate a group replacement failure

A journal state and transfer counter do not identify a failed stage.
Use a development service that reports only the execution stage of a
OneDrive replacement permission error. In an empty recipient profile,
check the same owner version and both controls before one distinct
synthetic replacement. Collect only fixed stage names or the existing
retention warning. Expect a range-stage permission error because the
last attempt recorded a session and zero progress. The range stage
includes target and policy rechecks. It cannot prove a particular HTTP
status or request. Compare the journal with the export on failure and
an independent owner read. Do not retry either earlier journal.

### Stage result and protocol comparison

The refused-range fixture failed the new stage assertion before
instrumentation. All 59 transfer tests then passed. In a third fresh
writable profile, the controls, 60-byte file and version matched.
B's new 58-byte edit failed with one permission event during **begin**,
contrary to the predicted range stage. There was no saved session key
or recorded progress. The 58-byte export matched and A confirmed the
same version and exact 60 bytes. The event covers the target checks
and initial provider request together. The earlier attempts were not
instrumented and cannot be assigned this stage retroactively.

As B, verify the same identity, location, original version for this
trial and known 60 bytes. Then compare a single conditional deferred
session creation against the earlier simple PUT. Predict a refusal
despite successful item metadata reads. Record statuses only. Never
send a range, commit, persist or display the session response. Any
unused session must expire without a write.

### Protocol result

B's independent membership check returned HTTP 200 and confirmed the
group. Item metadata, the 60 bytes and their version matched. The
retention label endpoint returned HTTP 200. The conditional deferred
session creation returned **HTTP 403**. No range or commit was sent.

This reproduces a refusal at session creation separately from the
instrumented Cirrove run. The two requests used the same target and
version. The earlier conditional content PUT was on an earlier version.
The difference does not establish a general group restriction, prove
the cause of every failure or establish stale-version protection for
simple PUT. No automatic fallback was enabled.

## Creation with reported folder rights

Use the original folder 1 (Write) and folder 2 (view only) and
the licensed identities in a new private service. Mount A read-only
and B writable. Require the original parent and folder IDs, routing,
recipient marker bytes and consistent child listings. Check B's folder
creation summaries before acting. Predict add on 1 and no add on 2.

Under each folder, try a distinct empty file, a 655,361-byte synthetic
file and an empty folder using exclusive creation. No overwrites,
automatic test retries or deletions. Compare local results, journal
outcomes and A's listing after a fresh online restart. Predict the
three children on 1 alone. Compare bytes on A, confirm the child
folder is empty and check whether any refused saves are exportable
on B. Distinguish failures before dispatch from provider refusals
where the evidence allows. A local name alone is inconclusive.

### Creation result

A had three ready feeds and a read-only mount. B had four ready feeds
and a writable mount. The initial local preflight assumed mode 0700
for both mounts. A correctly reported 0500 after mounting. The revised
preflight required that mode only for A's mounted directory. Both
accounts agreed on the original children and marker bytes. A's two
inquiries reported a read-only mount. B saw add rights on 1, with
creation unverified, and no add right on 2.

| B's operation | Local return in both folders | Folder 1 journal and A's view | Folder 2 journal and A's view |
| --- | --- | --- | --- |
| Empty file | Closed | Uploaded, zero bytes | Failed, absent |
| 655,361-byte file | Closed | Uploaded, exact bytes | Failed, absent |
| Empty subfolder | Created | Applied, empty directory | Failed, absent |

The first sample during indexing was excluded. The initial journal
reader needed the nested request for directory operations. No creates
were repeated. With all seven feeds ready, B saw all six entries.
A saw only the three successful additions. After a clean stop and
online restart, all paths, contents and journal states agreed with
the preceding sample. Both failed files exported exactly on each
pass, including the zero-byte file. Both mounts unmounted cleanly.

This confirms the creation prediction for these two folders. The
journal states do not establish the request phase, HTTP status or
number of transferred fragments. Cirrove accepted local changes even
when the inquiry reported no add right. A file manager must distinguish
local creation from completed delivery.

### Local creation check prediction

Use the same two identities and folders with a new isolated profile
and a fresh exclusive prefix. Repeat the three creation attempts per
folder. Predict all three local calls in folder 2 now return EACCES
without an upload, working file, folder mutation or visible entry.
Expect the original three successful outcomes on 1. Check both accounts
after a clean restart. Leave the first trial and its recovery copies
intact. No other edits. This is a functional comparison, not a latency
measurement.

### Local creation check result

The original FUSE test accepted the first creation without add rights.
After the change, the synthetic mount refused both kinds of creation
without an upload, working file or folder mutation. A local child of
an unconfirmed new folder and a file during temporary metadata failure
remained writable.

In a fresh live profile, both mounts agreed on the baseline and the
folder inquiries repeated the prediction. All three attempts in 2
returned EACCES. Neither index showed those names. No working file,
namespace object, upload or mutation appeared for them in the journal.
Both files in 1 were uploaded, with zero and 655,361 matching bytes on
both mounts. The empty folder was applied. All results repeated after
a clean restart with seven ready feeds. The live test covers positive
and negative responses, not a network timeout.

## Existing items before local changes

Use fresh names in the three original folders 1, 2 and 4. In a separate
private profile, let A create only disposable items under the existing
folders. Require a matching listing and exact bytes from B before
editing. Use only ordinary recycle operations on the new controls.
Do not confirm permanent deletion. Record any partial result before
continuing. Do not retry an uncertain change.

Predict B receives EACCES for a writable open, truncation, rename,
removal of a file and an empty folder in 2, moves between 1 and 2 in
either direction, and replacement of a restricted target. Predict
successful edits, rename and recycle on distinct controls in 1, and
a move to 4. Check the names, identities and contents from both sides,
the recipient journal and the result after online restart. Distinguish
a successful local return from a provider acknowledgement. A timeout
or refused prerequisite is inconclusive.

### Existing item results

A created seven files and two folders. The first index read preceded
refresh even though A's journal had acknowledged all nine. After refresh
the IDs, parents, names and contents agreed on both mounts. The CLI
reported edit and delete rights on all seven entries in 1. Neither
entry in 2 reported either right.

| Attempt by B | Local result | Subsequent observations |
| --- | --- | --- |
| Open read-write, truncate, rename or unlink the file in 2 | Four EACCES | Original ID and bytes |
| Remove empty folder in 2 | EACCES | Original empty folder |
| Move 1 to 2, move 2 to 1 | Two EACCES | Original locations |
| Replace file in 2 with source in 1 | EACCES | Both originals preserved |
| Replace contents of a file in 1 | Success | Uploaded, revised bytes, same ID |
| Rename in 1, move 1 to 4 | Two successes | Both applied, same IDs and bytes |
| Recycle file and empty folder in 1 | Two successes | Both applied and absent from both views |

After the eight refusals the recipient had no upload or mutation.
The next five operations produced one uploaded replacement and four
applied mutations. A's first sample still showed the old seven children
in 1. After refresh, both accounts showed four in 1, two in 2 and one
in 4. Every retained ID and byte comparison passed again after online
restart. The test did not inspect the recycle bin or permanently remove
anything. The two account indexes do not update atomically.

### Indirect writable open prediction

On the same profiles, check the eight [boundary files](microsoft-conditional-content-2026-12-24.md#boundary-results)
through B's shortcut. Open without truncation or writing. Predict that
the six direct, group and named-link writers can open read-write while
the two restricted files return EACCES. Compare all eight contents
through both accounts and expect no new journal operation.

### Indirect writable open result

All eight comparisons matched the predictions. Group Write appeared
only on files 3 and 4 and the named link only on 5 and 6. The first
six opened read-write without truncation. Both restricted opens failed
with EACCES. All bytes matched on A and B. The 14 journal operation IDs
and states were unchanged. Both test mounts stopped cleanly.

## Operations on file-level grants

A new set of eight synthetic files in the original view-only parent
uses the [boundary trial](microsoft-conditional-content-2026-12-24.md#boundary-results)
grant pattern. Only these new files may change. Compare A's assignment
and downloads with B's combined inquiry and the destination folder
4 on the same route. Expect positive edit and delete rights on
1–6, absent on 7–8. Expect only 1 and 2 eligible for a permanent
deletion question. Cancel prompts. Do not send a permanent deletion.

For the direct, group and named-link pairs, replace the contents on
one file and move it to 4 after independent confirmation of the edit.
Use the other file for an ordinary recycle attempt. Compare with
the two restricted siblings. Predict successful replacement on the
three writable files. Their view-only parent may still prevent a move
or recycle even when the file reports a delete right. Record each
local decision and each remote outcome separately. No replay on
uncertain results. Check both mounts again after restart.

### File-level result and conflicting observations

The first comparison matched all eight assignments. Without changing
a grant, subsequent inquiries on B showed Unknown on all eight, with
and without group lookup on file 1. The item flags still showed edit
and delete on 1–6, absent on 7–8. The CLI refused the permanent deletion
question on all eight. A separate owner check still found both direct
assignments, both group assignments and both named edit links. Versions
and contents had not changed. A diagnostic written for the earlier
boundary test stopped at a mismatched fixture assumption. It provided
no recipient evidence here.

B's opens on 1, 3 and 5 succeeded locally. File 7 returned EACCES.
All three replacements failed. Each journal record showed one failure
and zero acknowledged bytes. No HTTP status or request phase can be
inferred from those fields. A independently verified the unchanged
originals. All three local edits exported byte for byte before and after
restart. The restarted inquiry on 1 again showed direct Write and the
pending edit blocked permanent deletion. The reason for the change in
role visibility is unknown. The move and recycle sequence was withheld
because the edit prerequisite failed. No failed save was retried.

An [offline journal comparison and live read-only recheck](microsoft-replacement-history-2026-12-25.md#archive-findings)
confirmed that the three saved intents used the exact preflight versions.
The independent repeat below used the same executable binaries. The
later sibling test used a different build.

### Independent repeat prediction

Repeat the eight-file design on new items in a new profile. Record
only fixed transfer stage warnings if present. Require a fresh,
matching role inquiry before each series. Compare all edits on A
before any moves. If roles disappear, record the divergence and
keep the positive flags separate from verified delivery.

### Independent repeat result

The new owner-side assignment check matched all eight files. The first
prompt comparison stopped before any prompt while A was indexing. With
both mounts ready, only files 1 and 2 reached a permanent deletion
question. Both received "no". Files 3–6 lacked a direct write role.
Files 7 and 8 lacked a delete right. No permanent deletion was sent.

| Assignment in view-only parent | Edit | Move edited file to 4 | Recycle other file |
| --- | --- | --- | --- |
| Direct Write | 1 uploaded | 1 applied | 2 applied |
| Group Write | 3 uploaded | 3 applied | 4 applied |
| Named edit link | 5 uploaded | 5 applied | 6 applied |
| No additional grant | 7 EACCES | 7 EACCES | 8 EACCES |

A's independent downloads confirmed only 1, 3 and 5 changed, each
from 51 to 47 bytes with a different version. The other five had
unchanged versions and bytes. A still saw the original assignments.
B's combined inquiry before the moves again identified the direct,
group and named-link pairs and missing rights on both controls.
The origin of each direct role was reported as unknown throughout.

The first sample after all nine acknowledgements found updated paths
but old index locations. After refresh and again after restarting, both
indexes showed the same three IDs at the destination with exact edited
bytes. The three recycled items were absent from both locations. The two
restricted files retained their IDs, locations and contents. B's journal
contained three uploaded replacements, three applied relocations and
three applied file removals. No stage warning was captured. Both isolated
mounts stopped cleanly.

This result establishes the observed operation differences for the
second set. It does not explain the earlier [failed replacements](#file-level-result-and-conflicting-observations)
or show that positive flags guarantee delivery. No attempt was made to
confirm permanent deletion, recover from the cloud recycle bin or
generalise to another tenant.

## Revocation during an open edit — registration

Can a new failed replacement be distinguished from the three earlier
unclassified failures after restarting? Use one new synthetic file in
A's test folder. Compare B's initial direct edit grant with withdrawal
of that file's grant while B has an open handle. Leave the folder and
the neighbouring read control alone. Check the original from A, save
distinct bytes through the existing handle, inspect B's journal and
recent list, restart the isolated mounts and export the retained copy.
Predict a refusal during session creation with permission denied or
item missing, the same classification after restart, exact local export
and unchanged remote bytes. A local refusal, a conflict or a successful
upload is a different outcome. Do not retry the replacement manually.

### Withdrawal result

B's four feeds initially reported throttling and then recovered. Both
mounts read the original. B opened it with a direct Write role and
SharePoint edit rights. A removed only that file grant. The access
inquiry failed and the file disappeared from B's listing (87 to 86
items). The driver closed the handle before writing because it could
not confirm a readable file without edit rights. There was no save.
A independently confirmed the original 28 bytes and neighbouring
25-byte control. This arm cannot establish a failure classification.

### Downgrade registration

On a distinct new file, change only the direct file grant from Write
to Read instead of removing it. Expect continued visibility, confirmed
absence of edit rights and a refused replacement through the original
open handle. Keep the same restart, export and owner checks.

### Downgrade result

Both accounts were mounted in a single isolated service. A had a
read-only mount and B a writable one. Both read the 28-byte original.
B opened it with a direct Write role and verified SharePoint edit
rights. A changed the new file's direct grant to Read. The owner
request returned 200. B's direct role became Unknown but SharePoint
reported no edit right. The driver wrote a distinct 43-byte replacement
through the open handle and closed it.

The journal recorded one failed replacement with stage `begin` and
reason `permission`. Both sections of `recent` reported the same
refusal for one save UUID. A separate owner download confirmed
the unchanged original and the neighbouring 25-byte control.
After a clean restart both mounts returned to ready with 82 and
87 indexed items respectively. The same save, reason and stage were
present. Both exports matched the 43 edited bytes exactly. The
filtered log contained one permission warning across both runs.
Both isolated mounts stopped cleanly.

This identifies the phase for this new refusal only. The begin
phase includes provider checks. It does not identify a particular
HTTP request or explain the three earlier failures.

## Recipient permission projection comparison

Use only delegated reads as B. Compare Graph's selected permission
fields with the default list, then repeat the selected request. Use
the downgraded file and the original unchanged direct, group, link and
restricted controls (1, 3, 5, 7). Verify drive, parent, item, name,
tenant and list item binding before reading the three relevant rights
bits. Predict a direct Read on the downgraded file, Write on 1, no
direct Write on the others, and identical projections for each item.
Record only counts and role categories. Stop on pagination, a changed
binding or throttling. This is a new observation, not a reconstruction
of the original failed requests.

### Projection result

All five metadata reads succeeded. Each of the three permission queries
per file returned the same categories. Both current and legacy identity
fields matched B on the direct Write (1), direct Read alongside a group
(3), and direct Read alongside a link (5). These three files showed all
three rights bits. On both restricted files all three bits were clear.
Each had only one permission row and neither row identified B by user
ID. In particular the downgraded file contradicted the direct Read
prediction. Omitting field selection did not restore the expected role.

### Owner comparison registration

Compare the same downgraded file from A and B in fresh read-only
sessions with the same three queries. Predict that A can see a Read
grant matching B and the original permission ID, while B sees only
an owner row. Count role and identity matches without recording any
principal or permission identifier.

### Owner comparison result

With the same file binding, A saw Owner and B's Read role in all
three replies. The Read row matched the original grant ID and both
user identity fields. B saw only A's Owner row in all three replies.
A had all three rights bits and B had none. B's earlier successful
read therefore coexists with an omitted direct grant. Inferring Read
from a successful open would still be incorrect for a group or link.
No direct, group or link assignment was changed for this comparison.

## Worker recheck on one file — registration

Use a fresh file in the same synthetic folder and a new isolated
service with the dispatch checks. With B's direct Write grant, save
one distinct edit and verify its delivery from A before proceeding.
Reopen while still writable, reduce just that file grant to Read,
verify that the edit right is gone, then save different bytes through
the open handle. Predict one successful replacement and one permission
refusal at begin. Compare the owner's download with the first edit.
Check B's failed UUID and exact export before and after restart.
No manual retry, deletion or other assignment. This can establish the
end result. Only the controlled adapter tests distinguish a local veto
from a remote refusal within begin.

### Worker recheck result

On the new build A and B mounted 83 and 88 items in the same service.
Both read the original 27 bytes. B had a direct Write role and
SharePoint edit rights. A separately downloaded B's 41-byte first
save and confirmed the same bytes again immediately before changing
the grant. B had already reopened the file with Write and edit rights.

After A changed the direct role to Read, B's CLI showed Unknown,
explained that OneDrive may omit a role and reported no edit right.
The second save through the open handle failed with a permission
refusal at begin. A still downloaded exactly the first save and
the neighbouring 25-byte control. The journal contained one uploaded
save and one failed save. The failed UUID, stage and reason survived
a clean restart. Both local exports matched the 55-byte second edit
byte for byte. The filtered log recorded one permission warning across
both runs. Both mounts stopped cleanly.

This confirms the outcome of an actual downgrade. It does not show
which subrequest within begin stopped the transfer. Neither the old
unexplained failures nor the permission decisions on other tenants
can be inferred from this result.

## Rename under a view-only parent — registration

Does a file-specific edit grant support a same-folder rename even
when B cannot add new files there? A creates a new text control in
the existing view-only parent and grants only B direct Write on the
file. Use matching development binaries on two isolated Business
mounts. Compare the CLI with the original folder, a different restricted
destination and a writable destination. Check the original read-only
control separately. Predict Edit on the new file, no Add on the
original parent, a same-folder notice, a negative move comparison
with folder 2 and a positive but unverified comparison with folder 4.

Rename only the new file to an unused name within the same parent
through B's mount. Predict a successful rename. Confirm by the original
ID, parent, exact bytes and journal state independently of the local
name. Check both mounts again after restart. No cross-folder move,
overwrite, retry or deletion. Stop on unexpected scope or other work.

### Rename under a view-only parent result

All four diagnostic comparisons matched. The source reported Edit and
the parent lacked Add. The other restricted destination lacked Add
and the writable destination reported Add. The read-only control lacked
Edit and Delete. Both same-parent comparisons identified the existing
folder separately. B's local rename succeeded but the journal recorded
a failed relocation. A still saw the original name, parent, ID and
32 bytes. The control was unchanged. After restart the job remained
failed. The mounted prediction failed. Its journal does not establish
a particular HTTP response. No retry was requested.

### Conditional rename comparison registration

The adapter includes the unchanged parent in a same-folder PATCH.
Compare a name-only update with a name plus the current parent ID on
four new synthetic files in that same folder. A grants B direct Write
on each file. B checks current file identity, Edit, parent Add and
the current version before one conditional PATCH per file, keeping
conflict behaviour fail. Use both, name only, name only, both in order.
Predict that including the parent triggers a move check and refusal
while the name alone succeeds. Compare status and actual name, ID,
parent and bytes independently from A. No retry or alternate dispatch
on any file. Stop on any ambiguous mutation or incorrect binding.

### Conditional rename result

The four file-specific grants each returned Write to A. B confirmed
file Edit and absence of parent Add on every comparison. All four
conditional requests returned HTTP 403, including both requests
omitting the parent. A independently confirmed the four original IDs,
names, parents and contents. Omitting the parent did not explain or
resolve these refusals. These responses cannot identify the original
mounted failure's HTTP status.

### Writable rename control registration

Run the same four requests in the same order against four new files
under writable folder 4. B already has access from that folder. Do
not add another grant. Require file Edit and parent Add on each.
Predict four successful updates, original file IDs and bytes under
new names. A checks each independently. The source of the grant also
changes in this control. It cannot isolate Add as a necessary condition.

### Writable rename control result

The four files in folder 4 each reported Edit to B and the parent
reported Add. Both forms of conditional PATCH returned HTTP 200 on
both attempts with distinct files. A checked all four new names by
original ID, with unchanged parents and exact original bytes. This
differs from four refusals in the view-only folder. The two sets
also differ in grant origin. The observation supports an advisory
about the parent, not a universal rule that Add is required.

### Current folder diagnostic registration

On a fresh profile with matching development daemon and CLI, compare
each of the eight files against its current folder. Expect Edit on
all eight and a warning about missing parent Add only on the four
that remained under the view-only parent. Compare names, identities
and bytes from both mounts. No further cloud changes.

### Current folder diagnostic result

Both fresh mounts showed the same eight IDs, parents, names and
exact contents. All eight recipient inquiries reported Edit on the
file and identified the destination as its current folder. Only the
four files under the view-only parent produced the missing Add warning.
These were retrospective comparisons after the conditional requests.
No further rename was attempted. Both isolated mounts stopped cleanly.

### Rename with fixed file grants registration

A creates a fresh child in the view-only control folder and four
distinct text files, each with a separate direct Write grant for B.
B tries one conditional same-parent rename each on files 1 and 2.
Predict Edit without parent Add and two 403 responses. A verifies all
four IDs, original names, location, bytes and Write grant IDs before
adding B as writer on this child folder alone. Recheck all file grants
and contents. Predict parent Add with Edit and two 200 responses for
identical operations on files 3 and 4. A checks all four files again.
No retries, public links or notifications. This changes a folder role,
not a single permission bit.

### Rename with fixed file grants result

B saw Edit on files 1 and 2 without Add on their parent. Both
conditional PATCH requests returned HTTP 403. A verified all four
original names, file IDs, parents, byte sequences and direct Write
grant IDs before granting folder Write and again after that grant.
B then saw Edit on files 3 and 4 and Add on the same parent. Both
conditional PATCH requests returned HTTP 200. A verified the two
new names and two unchanged names by original ID, the same parent,
exact contents and all four original Write grants.

This holds direct file grants constant across the folder change.
It does not isolate Add from other rights or rule out time or item
differences. Each request targeted a distinct file once. These were
Graph operations, not a second mounted rename trial.

### Files current folder registration

With both accounts mounted in a fresh isolated session, check the German
Files menu for B using the four refused and four successful controls
from the paired comparison. Expect one item inquiry on activation and
two more after explicitly checking the folder, no group queries, a
missing Add warning for only the four refused cases and no journal
work. Inspect visible GTK label allocations in HighContrast at 144 DPI
on a 1450 × 1050 display. Expect no clipping. No provider writes.

### Files current folder result

Both isolated mounts were ready. The owner and recipient saw the
expected IDs, parents, names and bytes on all eight controls. Each
German Files menu activation issued one item inquiry. Selecting
**Aktuellen Ordner prüfen** added two inquiries without group lookup.
The four files with earlier refusals showed the missing Add warning.
The other four showed Add and left rename unverified. No new rename
was attempted.

The first script counted requests after activating the button. The
second checked the journal in the metadata database after all eight
comparisons. The corrected run counted before activation and checked
the separate upload database. All eight comparisons passed together.
The eight initial dialogs measured 855 × 512. The four warning dialogs
measured 725 × 619 and the others 725 × 592. None of the 16 dialogs
had a mapped label with ellipsis or text larger than its allocation.
The upload and mutation tables were empty. Both mounts stopped cleanly.

This exercised the extension with a selection adapter and real GTK
dialogs against the live daemon. It was an automated layout check.
Independent visual review and broader operation coverage remain open.

### Original eight files after the failures — registration

Without retrying the three saves, query the original eight files with
A and B using delegated read access. Verify identity, parent, name,
pre-edit version and downloaded bytes before comparing Cirrove's
metadata, direct and named grant evidence, group inquiry and retention.
Expect Edit for A on eight and for B on 1–6. Predict direct Write for B
on 1–2, group Write on 3–4 and named edit links on 5–6. Expect no
reported content prohibition. Record any differences and stop on
identity or content drift. This can establish whether the access
observations still diverge today, not the cause of an earlier refusal.

### Original eight files with read access — result

The first comparison decoded a saved ETag as JSON and removed its
quotation marks. It stopped on file 1. Comparing the complete stored
string instead matched all eight original versions for both users.
All 16 checks matched ID, name, parent and original bytes. A saw Owner
and Edit on all eight. B saw direct Write on 1–2, Read with group Write
on 3–4, Read with a named edit link on 5–6 and Unknown on 7–8. Edit
was present on 1–6 only for B. Both users saw Published, no pending
content update and unknown content policy throughout.

### Same files under the writable connection — registration

Repeat B's queries in reverse order using the existing delegated write
grant. Make no changes. Expect the same results by ID. Test the requested
connection modes, without inferring the exact token scopes or claiming
that request order, elapsed time or service load have been controlled.

### Writable connection comparison result

All eight original versions, locations and downloads matched again.
B's direct roles, named links, group results, Edit, publication, pending
content and retention observations matched the read-only run by item.
Neither run reproduced the earlier disappearance of all roles. These
are later reads. They cannot reconstruct the failed requests or tell
whether a new upload would succeed. Neither the old worker nor its
saved edits were reopened, and no replacement was retried.

## Local Edit hold and restoration — registration

Use a fresh file in the existing synthetic folder, a new isolated
service profile, A read-only and B writable. Require the exact personal
drives, link target and unchanged controls. A grants B direct Write
only on this file. Confirm B's first edit independently on A, then
downgrade that same grant to Read while B has the file open. Require
absence of Edit before saving. Predict an explicit local missing Edit
hold at begin, one failed record, no automatic retry and exact export
before and after restarting the service. Check A's first edit again.

Restore Write only on the same grant and verify both the new rights and
the absence of automatic replay. Authorise a single explicit retry of
the isolated failed save. Expect delivery if the version still matches,
otherwise a conflict with the export intact. Verify remote bytes through
an independent owner download. Stop on any unexpected identity or
content. No invitation mail, public link or deletion.

### Local Edit hold and restoration result

Both personal mounts were ready in one isolated process with 108 and
115 indexed items. A first readiness check stopped during indexing
before opening the file. B subsequently replaced the 35-byte original.
A independently confirmed the 45-byte first edit twice, including while
B held a second writable handle. Changing the direct grant to Read
returned HTTP 200. B then saw an unknown direct role and no Edit right.

After closing the handle, B's second save had one failure at begin,
zero acknowledged bytes, reason permission and `missing_edit_right`
set to true. The CLI identified a local stop in both recent lists.
The same UUID, failed state and diagnostic survived a service restart.
Both exports matched all 53 bytes. A separately verified the 45-byte
first edit after restart. One local hold warning was recorded.

Restoring the same grant to Write returned HTTP 200. A again saw 45
bytes. B saw Write and Edit with the same pending save still failed.
One explicit retry selected one change. The same UUID reached uploaded,
53 acknowledged bytes and no remaining failure detail. Both mounts
read those bytes before and after a second restart. An independent
owner download matched too. The 25-byte neighbour remained unchanged.
The isolated service stopped cleanly and both mounts were released.

The journal counter advanced from one to two during recovery. Transition
through verification can also increment this counter in the worker.
It cannot count refused requests. No additional manual retry was made.
This is one direct grant in a Business shortcut. The trial does not
explain the three earlier failures under apparently positive rights.

## Untouched siblings in the original set — registration

Can the current mounted client replace the previously untouched
siblings in the same eight-file set as the three failed saves?
Use new isolated profiles for A (owner, read-only) and B (recipient,
writable). Never open the earlier journal for delivery. Verify both
identities, mount modes and the shortcut destination. Require the
eight original IDs, parents, names, pre-edit versions and 51-byte
contents on both mounts. Compare B's direct, group and named-link
evidence and Edit flag before acting. Stop on any drift.

Submit the fixture's distinct 47-byte edit only once per even-numbered
sibling, in order 8, 6, 4, 2. Expect local EACCES on 8, successful
upload through a named link assignment on 6, a group assignment on 4
and a direct grant on 2. These are assignment types, not proof of which
grant Microsoft used. Check the recipient journal for the item and
stage on refusal. Confirm each success by its changed version and exact
bytes on A before continuing. Repeat identity, version and content checks
after restarting only the private service. No moves, removals, permission
changes or retries. Leave odd files as controls. This tests current
delivery and cannot reconstruct the missing historical request stage.

### Untouched sibling results

Both fresh profiles matched the original eight IDs, names, locations,
pre-edit versions and 51-byte contents. A had three ready feeds and
B had five. The shortcut resolved to the expected owner drive and
folder. B saw direct Write only on 1–2, group Write only on 3–4 and
a named edit link only on 5–6. Edit was present on 1–6. Only 1–2
passed the local checks for a permanent deletion question. No deletion
was requested.

| Order | Sibling | Reported Edit | Mounted replacement | Owner observation |
| --- | --- | --- | --- | --- |
| 1 | 8, restricted | No | EACCES, no journal entry | Original version and bytes |
| 2 | 6, named edit link | Yes | Uploaded once | New version, exact 47 bytes |
| 3 | 4, group Write | Yes | Uploaded once | New version, exact 47 bytes |
| 4 | 2, direct Write | Yes | Uploaded once | New version, exact 47 bytes |

For 6, the journal reported completion before A's metadata index
showed the new version. A subsequent comparison still found B's old
indexed version even though both mounted reads returned the edit.
The next edit waited until both indexes agreed. No write was repeated.
The three journal entries each recorded 47 transferred bytes and zero
failed attempts. There were no namespace mutations or captured stage
warnings.

After all edits and again after a private service restart, both mounts
matched all eight IDs, paths, versions and expected contents. The same
role and Edit pattern held. Files 1, 3, 5, 7 and 8 retained the original
versions and contents. Both profiles detached cleanly. The historical
failed edits were never submitted. A future comparison of the original
set must use the changed baseline for 2, 4 and 6.

The earlier failures did not recur on these siblings. The folder and
grant categories therefore do not by themselves predict failure. The
files, sessions, client build and observation times differ. This is
not a controlled attribution of the three historical failures.

## Group grant origin — registration

Mount the two Business accounts read-only in a fresh service. Verify
the original eight files against the post-sibling versions and contents.
For B compare direct Write on 1, group Write on 3 and 4, the named link
on 5 and the restricted control 7. Compare a file granted through its
parent (file 1 in folder 1) with these item assignments. Use the same
destination folder 4 on the linked route. Compare the CLI with bound
Files summaries and ordinary inquiries. Expect separate group Write
only on 3 and 4, with unknown origin unless the matched grant names
an ancestor. Expect no group marker on an ordinary inquiry and no
permanent deletion eligibility. No cloud modifications.

### Group grant origin results

The first preflight expected only A to have a read-only mount directory.
It stopped before inquiry. After checking both mounts against the
read-only mode, all eight IDs, versions, paths and contents matched
the post-sibling record. We compared six selected files through B's
shortcut. The last row uses a separate child from the earlier folder
trial.

| Selection | Direct role | Group role with lookup | Reported origin |
| --- | --- | --- | --- |
| 3 and 4, group Write | Read | Write | Unknown for both roles |
| 1, direct assignment | Write | Unknown | Unknown |
| 5, named edit link | Read | Unknown | Unknown |
| 7, restricted | Unknown | Unknown | Unknown |
| Folder 1 child, known parent grant | Write | Unknown | Unknown |

The direct role was unchanged with group lookup. B saw the expected
named edit link only on 5. All six destination checks reported unknown
group role and origin. Ordinary bound Files inquiries omitted group
evidence. The Files summary function and CLI agreed on the group
results. Neither client offered permanent deletion. Both private mounts
detached cleanly. The run did not exercise a live positive origin marker
or open a graphical dialog.

Loopback tests cover the positive group marker. Before the change the
engine dropped it, and both clients ignored a supplied marker. The
adapter keeps the marker only for a confirmed group with the selected
role and expiry. A weaker role, unconfirmed group or earlier expiry
cannot lend an origin to another grant. The direct role and its origin
stay independent. No extra directory request is required.
