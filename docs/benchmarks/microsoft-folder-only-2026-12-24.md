# Microsoft folder-only access, 24 December 2026

Can recipient B read and pin a single linked folder without being able
to list owner A's root? Predict that B can enumerate its own drive but
cannot enumerate A's root or read A's unshared sibling. Test those
controls before and after a separately authorised folder grant. Distinguish
a denied root listing from a failed delta request and from a filtered
success. Use the same user and drive IDs from the two-account trial.

Require a fresh read-only Cirrove mount, the expected linked folder and
known bytes, no unrelated source siblings, the appropriate linked refresh
status, and a completed local pin surviving a network-isolated restart.
Compare B's own same-name file separately. Stop on unexpected scope,
unapproved access, a wrong mount or a byte mismatch. Record only aliases,
status codes and comparison results. Never infer a grant from cached bytes.

### Before sharing

The delegated read-only Graph client verified B's user ID in the test
tenant. Listing B's own root succeeded with one entry. Listing A's root,
fetching metadata for A's unshared sibling and listing the proposed
folder each returned HTTP 403. No grant was present for the trial yet.

As a separate control, attempt a normal read-only Cirrove connection
as B to the known source drive. Expect a refused drive or root lookup
and no saved account. If the root itself resolves, stop before mounting.
This control cannot establish folder access or the result after sharing.

Cirrove 0.5.1 development returned access denied and exited with status
1. The isolated settings check reported zero configured accounts and
the recipient's mount path was not mounted. The test used a private bus,
keyring and state on Hyprland with Btrfs temporary storage. The private
manifest records digests. The positive folder grant and offline pin
phases remain open.

### Direct folder grant and recipient shortcut

A granted B edit access directly on the synthetic folder alone, with
notification disabled. B added a shortcut under My files. After the
grant, Graph returned HTTP 200 on the source root listing, with only
the shared folder. After adding the shortcut, the source delta also
returned HTTP 200, with three entries including the folder and child.
Neither response contained the private sibling. Its metadata returned
404. The shared folder listed exactly the expected child ID. These
were complete responses without another page. The source root was
filtered, so this trial does not establish a denied root or delta.

The recipient's fresh read-only Cirrove mount had exactly the shortcut
and B's own control. Both feeds became ready. The only linked child
matched A's 25 bytes and the other file matched B's distinct 24 bytes.
After pinning the child, the CLI reported 25/25 pinned and 24/24
resident but unpinned respectively. With the isolated daemon stopped,
a new daemon in a network namespace with only loopback mounted the
same state read-only. Both byte sequences and pin states matched again.
After an online restart both feeds returned to ready and both comparisons
passed. No unavailable-feed warning was expected for these successful
requests. The existing denied-root fixture remains necessary.

### Change the containing folder's role

The recipient's item inquiry on the child reported Write with unknown
inheritance and a read-only mount. Change only the folder grant to
view. Predict the child inquiry will report Read with unknown inheritance
and the mount will stay read-only. Check the owner-independent control,
the link, both byte sequences and pin states after refresh. A missing
shortcut is a separate outcome. No write operation through Cirrove.

OneDrive confirmed the direct change to Can view. Before and after a
restart, the child role was **Unknown**, with unknown inheritance.
The recipient's own file still reported Owner. Both feeds became ready.
The shortcut, comparisons and pin states survived. The private sibling
still returned 404 and the root listing and delta remained filtered
successes. These resident bytes alone cannot prove a fresh download.

An independent read-only Graph check as B using the adapter's permission
field selection returned HTTP 200 on both folder and child. Each result
had one permission and no next page. Both identified an owner other
than B. Only the child's entry included inheritedFrom. Neither response
reported B's read grant. Assigning the owner's role or inheritance to B
would be incorrect. The mount blocked changes throughout.

Repeat from empty state with a separate keyring and the same recipient
and drive. Expect the shortcut and both controls to download without
the earlier cache despite the missing recipient grant.

The fresh mount reported 0/25 and 0/24 bytes before opening either
file. With both feeds ready the linked child again reported Unknown
and B's control Owner. Reads matched the respective 25 and 24 bytes,
then both reported full residency without a pin. Thus B could download
the child with view access even though the permission collection did
not identify B. This does not establish an effective write decision or
an individual revocation. Both isolated services stopped and unmounted.
The direct view grant and shortcut remain for subsequent trials.

## Writable recipient preflight, 24 December 2026

Use a fresh private bus, keyring and state for B only. Request delegated
write access for the isolated tenant test client. Expect that existing
read consent alone will not suffice. Verify the registration, recipient
and primary drive against the independent baseline before mounting.
Stop before issuing any write if the connection is unavailable, the
intended read-only control is absent or the target is ambiguous.
The existing view-only shortcut supplies a preliminary restricted
path. A separate writable sibling and an independent owner-side check
are needed for acceptance. Keep other connections unchanged.

The isolated CLI requested the test registration's delegated
Files.ReadWrite.All scope. Microsoft displayed “Need admin approval”.
The active browser offered only the two ordinary test users for Azure.
Returning without consent gave exit status 1 and no saved account.
No writable mount started. The existing read-only grant is insufficient
for the writable sibling, refused save and pending edit trials.

## Writable recipient retry, 24 December 2026

After matching the test application and directory IDs, the administrator
granted delegated Files.ReadWrite.All alongside Files.Read.All and
User.Read. The portal showed consent for all three. A fresh private
0.5.1 CLI profile connected B with a writable grant. Registration,
user and primary drive matched the baseline. Existing profiles were
left alone.

Compare B's own marker and the same-named child under A's view-only
shortcut. Require a writable FUSE mount, the original root, two ready
feeds and both original byte sequences before any edit. Predict Owner
on B's file and no direct write evidence for the linked file. Check
the folder separately. Repeat after a restart. No removal or change
to the sharing grant. A role inquiry alone cannot establish whether
a save would succeed.

The initial mount was writable with both feeds ready. The original
read-only fixture expected mode 0500 and stopped. The writable root
had mode 0700 and the expected owner. After correcting that preflight,
the 24-byte primary control reported Owner. The linked folder and
25-byte child reported Unknown. Both files reported an unknown retention
policy and withheld permanent deletion. The primary control explicitly
reported a failed policy lookup. No edit was attempted. The private
service stopped cleanly.

### Fresh file control

After restart, repeat the comparison and create one uniquely named
synthetic file in B's root with exclusive create. Keep both original
controls unchanged. Expect creation to succeed because replacement
policy applies to an existing file. Require an independent remote read
before attempting replacement. Predict that a failed retention inquiry
may prevent replacement even for Owner. If a local save fails to
upload, compare a private export with the edited bytes and check remote
bytes independently. Stop on any account or content mismatch. Leave
the new fixture and any outstanding operation in the isolated profile.

Both feeds became ready after restart. An earlier check during refresh
stopped before creating anything. Both original markers and roles passed
again. B created a new 43-byte file at the root. The journal reported
uploaded and a second read-only connection with a fresh profile and
keyring downloaded the same 43 bytes. The writable inquiry reported
Owner on the new file.

B saved 50 distinct bytes in place. The local close succeeded. The
journal reported failed and the new operation appeared under saves
that never reached the cloud. An export matched the edited bytes.
A third profile, first connected after failure, downloaded the original
43 bytes. A new export of the failed save after restarting the writable
service matched all 50 edited bytes again. The failed operation remains
in the isolated journal. No control file was changed.

The new file also reported a failed retention inquiry. The saved
journal state alone cannot distinguish a lookup failure from a refusal.
This is a successful creation and recovery trial, with no successful
replacement on the owner control. It does not settle the restricted
sibling comparison.

### Diagnostic retry

Add an event for the specific unavailable-policy result. Predict one
such failure for the only failed operation when explicitly retried.
Require unchanged drive and root, primary control bytes, a matching
export and no other failed or pending operation before retry. Compare
the state, event category and recovered bytes after retry. Never log
a file name, account, provider response or operation identifier.

The original transfer test failed the new diagnostic assertion.
All 59 transfer tests then passed, including distinct results for
a blocked update and unavailable policy. The retry used matching CLI
and daemon builds with the diagnostic change in the same private
profile. The journal held exactly one uploaded create, one failed
replacement and zero namespace changes. Both feeds were ready. The
original markers and prior export matched. One explicit retry produced
one unavailable-policy event and a failed save. Another export matched
the 50 edited bytes. The event is a constant string. No provider body
or item details were retained in it.

The event identifies the retry's failure category. It cannot distinguish
a refused label request from an unusable response. The cold remote read
preceded this retry. No provider rejection of a content write was
established. All test services stopped and their mounts detached.

### Label endpoint comparison

For the owner fixture and the original primary marker, compare fresh
read-only and writable logins by B. Check the user and tenant first.
Read metadata, then the label by item ID. Predict either a refusal
specific to the writable scope or a successful response without the
expected settings on both grants. Record only response status, presence
of known fields and structural checks. No cloud writes in this comparison.

Both grants returned HTTP 200 on both files. The read-only control
had one field. With the writable grant the only field was the Graph
v1.0 OData context for the exact drive, item and retentionLabel entity.
The drive exclamation mark was percent encoded. There was no label name,
settings or error. This is a local observation, not a guarantee about
other libraries or about the reason for an omitted label.

### Corrected replacement and restricted comparison

Treat only the exact context-only object as unknown policy, like a
missing label. Require the existing matching version, checkout, tenant
and operation checks. Repeat the one failed save using a matched build
and compare a new cold download to the retained 50 bytes. Stop if the
journal has any other unresolved operation or if the original control
markers, account, root, drive or mount differ. Expect successful upload.

Only after independent verification, attempt a distinct synthetic edit
to the existing 25-byte view-only marker under A's shared folder via
B's writable mount. Require the original bytes and view-only setup.
Predict a local save followed by failure. Compare the export before
and after restart, fresh remote bytes and the unaffected owner control.
Stop on an unexpected upload or identity change. No deletion, permission
change or retry of a restricted save.

The corrected private build uploaded the retained owner save. A new
read-only profile confirmed all 50 edited bytes. The view-only linked
file remained readable with Unknown role, no direct write grant reported
and no permanent deletion prompt eligibility. Saving 44 bytes locally
succeeded but upload failed. The private export matched before and
after a writable restart. A second cold profile confirmed the original
25 linked bytes and both primary controls, including the 50-byte edit.
The controls in this comparison were in different directories.

### Two siblings under the same linked folder

Create one unique synthetic sibling as A, retaining the view-only
folder. Give only B direct Write on the new file without notification
or public link. Verify the parent ID, recipient, role and original bytes.
Compare both children in a new writable B profile. Predict a successful
replacement on the new sibling and a failed save on the original. Check
both roles, replacement advice and deletion eligibility without invoking
deletion. Check B's export after restart and both remote versions from A.
Repeat the inquiries in a fresh read-only B profile. Stop on an unexpected
identity, grant, content or scope. Keep both files for further trials.

#### Sibling result

Passed in the isolated Business tenant on Hyprland with matching
development 0.5.1 binaries, private buses and keyrings, Btrfs temporary
storage and separate FUSE profiles. A created the 36-byte sibling.
Graph confirmed a direct recipient Write grant only on the new file.
Both owner-side downloads matched their originals. Both parent IDs
matched the previously recorded shared folder. B's drive and root
matched the independent baseline. Both feeds became ready.

| B's mount and file | Direct role | Replacement summary | Permanent deletion confirmation |
| --- | --- | --- | --- |
| Writable, original | Unknown | No direct write grant reported | Unavailable |
| Writable, sibling | Write | Write permission unverified | Local file checks passed |
| Read-only, original | Unknown | Read-only mount | Unavailable |
| Read-only, sibling | Write | Read-only mount | Unavailable |

On the writable mount the sibling replacement closed and uploaded.
The original file's local edit closed but appeared under saves that
never reached the cloud. The 48-byte export matched exactly before and
after a private service restart. Separate fresh downloads by A confirmed
the unchanged original 25 bytes and the new 44 bytes on its sibling.
A fresh read-only B profile verified both byte sequences and the two
roles again. Both mounts detached. No deletion prompt was invoked.
The grant and fixtures remain in the test folder. The failed edit stays
in the isolated journal.

This establishes the restricted-file comparison. Unknown did not mean
unreadable. The failure does not identify a particular Graph error or
establish effective access for groups, links or other operations.

## Private SharePoint library

A later B inquiry on A's personal drive returned HTTP 200 with the
same five filtered entries through root/children and items/{root-id}/children.
Neither showed the private sibling, whose metadata returned 404.
The delta returned 200 with a continuation. The direct grant on the
personal drive still does not demonstrate a denied enumeration.

Use a new blank communication site in the isolated tenant under A.
Add no site members. Use the existing delegated Cirrove registration.
Establish the default library and root under A, create an unshared
sibling control and a single test folder with its own marker. Check
B's identity and compare root metadata, both root enumeration forms,
delta, the sibling and the folder before and after direct access to
that folder alone. Do not retain response bodies, links or cursors.

Predict an initial denial and a possible filtered success after the
grant as on the personal drive. Only an independently denied root
enumeration with a readable shared folder is eligible. If achieved,
check the recipient shortcut, fresh mount, exact bytes, unrelated
controls, feed status, pin, offline restart and reconnection.

### Private library result

A created a blank communication site without adding members. A verified
the empty, distinct library and created a private root file and a
folder containing one 46-byte control. B had no shortcut yet. A then
granted B Read on the folder alone, retaining inherited permissions
and sending no invitation. B later added the shortcut in SharePoint.

| B's delegated read-only request | Before grant | After grant | After shortcut |
| --- | --- | --- | --- |
| Root metadata | 403 | 200 | 200 |
| Root children, by root path | 403 | 200, shared folder only | 200, shared folder only |
| Root children, by root ID | 403 | 200, shared folder only | 200, shared folder only |
| Initial delta | 403 | 200, three rows | 200, three rows |
| Private sibling metadata | 403 | 404 | 404 |
| Folder children | 403 | 200, marker only | 200, marker only |
| Marker metadata | 403 | 200 | 200 |

Both post-grant listings and deltas were complete. Neither exposed the
private sibling. B independently downloaded the exact bytes both times.
B's primary delta identified one alias to that library and folder.

A fresh read-only mount initially reported zero entries during startup.
No pin request had run. After all four feeds became ready it returned
the exact 46 bytes, listed only the marker and had no private sibling
ID in its index. A single pin completed. With only loopback available
in an isolated network namespace, all four feeds reported offline.
After restarting in that namespace, the pinned marker matched 46/46,
and the separate primary control remained resident and unpinned at
24/24. Both comparisons passed after online restart with four ready
feeds. Each isolated daemon unmounted cleanly.

This repeats filtered enumeration on a separate SharePoint library.
The initial 403s occurred **before** folder access existed. The live
denied-root criterion remains open.

## Named recipient link in a nested folder — registration

Use a fresh document library in the existing isolated communication
site. Keep site membership unchanged. A owns the fixture and B already
has limited access through a separate library. A creates one private
root sibling and a folder with a nested folder containing one marker.
Compare B's delegated reads before and after a users-only view link to
the nested folder naming B alone, without notifications or public access.
Check the owner's assignment and exact control bytes independently.

Predict denial before sharing. After sharing expect the marker to be
readable and the root to be filtered, possibly empty. Check root metadata,
both forms of child enumeration, delta, the intermediate folder,
private sibling, shared folder and exact downloaded marker bytes.
A filtered or empty success cannot demonstrate denied enumeration.
Stop on unexpected membership, library identity, private sibling exposure
or ambiguous mutations. If enumeration is denied while the folder is
readable, verify a shortcut, cold mount, pin and offline restart.

### Named link result

Before sharing this library B received HTTP 200 on root metadata,
both root listings (zero entries) and delta (one entry). The private
sibling, intermediate folder, nested listing and marker all returned
404. The prediction of initial denial failed.

A created one users-only view link. The owner's separate permission
listing confirmed B as the sole recipient with Read. B could then list
the nested folder and download the one exact marker. The intermediate
folder and sibling remained unavailable with 404. Both root listings
were still empty and delta still omitted the nested folder and file.
The personal delta contained zero shortcuts to this target. These
are filtered successes, not denied root listings.

### Cold shortcut follow-up registration

Add one shortcut in B's own OneDrive to this nested folder. Verify
its target and repeat the source queries. Predict that a cold Cirrove
read-only mount can read the marker on first open even if the linked
delta omits the entire route. Check the index for the unshared sibling,
the explicit personal control, the pinned bytes after isolated offline
restart and both files after reconnection. Stop on a wrong route,
unrelated exposure or byte discrepancy. This additional comparison
cannot replace the denied-root criterion.

### Cold shortcut result

B added one shortcut. The personal delta identified exactly one alias
in B's root with the expected library and nested folder IDs. Repeating
the source requests gave the same empty root listings, one-row delta,
two private 404s and exact marker download.

A new isolated read-only profile with matching 0.5.1 development
binaries had five ready feeds. Neither the target folder nor the file
was in its initial node index. The first open through the shortcut
returned the exact 47 bytes and the listing contained only the marker.
Neither private ID appeared in the initial index. The explicit pin was
complete at 47/47 and the separate primary file remained unpinned at
24/24 bytes. After a restart in a network namespace with only loopback,
all five feeds reported offline. Both reads and availability checks
passed. They passed again after reconnecting with five ready feeds.
All three isolated mounts stopped cleanly.

This is evidence for foreground access with an empty root listing and
a delta missing the entire route. No enumeration request was denied.

## Named link without existing site access — registration

The previous empty listing was already present before sharing, so it
cannot show whether a named link alone changes denied root enumeration.
Reverse the accounts on a new blank communication site owned by B.
Add no site members. Use the same nested layout in its default library
and name only A in a view link. Require an initial denial on both root
listings, root metadata, delta and the four item checks before issuing
the grant. Compare the same eight queries after sharing and verify the
marker bytes independently. Predict filtered success again, with an
empty root rather than a 403. Stop on any broader exposure or incorrect
identity. A denied listing plus readable marker requires follow-up on
a fresh mount and offline pin.

### Fresh site result

A received 403 on all eight requests before the grant. B independently
verified the nested marker and issued one named view link. The owner's
permission listing showed Read for A alone on that link. No site members
were added and no shortcut was needed to make the direct comparisons.

| A's request | Before | After |
| --- | --- | --- |
| Root metadata | 403 | 200 |
| Root children by path | 403 | 200, empty |
| Root children by ID | 403 | 200, empty |
| Initial delta | 403 | 200, one row |
| Private sibling | 403 | 404 |
| Intermediate folder listing | 403 | 404 |
| Nested folder listing | 403 | 200, marker only |
| Marker metadata | 403 | 200, download matched 47 bytes |

Neither listing nor delta had a continuation. None returned the
intermediate folder, the nested folder, the marker or the private
sibling. The same empty root behaviour therefore occurred without
pre-existing access in this second site. Neither named-link trial
provided a denied root while the marker was readable. A new trial
needs a recipient who can read the target but still receives a refusal
on the root children request. A missing intermediate folder is a
different condition.

## Group-only nested folder — registration

Use a fresh nested folder under a private parent in the library from
the named recipient comparison. B has access to a different nested
folder there. Check the original named folder as an independent control.
Verify B's membership in the existing dedicated test group. A grants
only this group Read on the new folder, without mail or links. Verify
the assignment from A and test B before and after the grant with the
same delegated scopes. Compare root by path and ID, delta, parent,
private sibling, folder listing and exact marker download. Expect an
empty root rather than denial and no visibility of the private sibling.
Stop on unexpected access or ambiguous dispatch. This cannot test a
recipient with no prior site access.

### Group-only nested folder result

A created a separate parent, nested folder and 46-byte marker. B's
membership check and the original named-folder control passed before
and after sharing. The owner observed no group grant before the
assignment and one Read assignment to the test group afterwards.
There was no named B grant or link on the new folder.

| B's read | Before | After |
| --- | --- | --- |
| Root metadata | 200 | 200 |
| Root listing by path and by ID | Both 200, empty | Both 200, empty |
| Initial delta | 200, one row | 200, one row |
| Unshared sibling and intermediate listing | Both 404 | Both 404 |
| New folder listing | 404 | 200, one marker |
| Marker metadata | 404 | 200, downloaded bytes matched |

No continuation was present. The newly readable folder and file were
absent from both root listings and delta. The denied-root condition
was not met, so no additional mount was started for this trial.

### Recipient diagnostics — registration

Use Cirrove's OneDrive adapter with delegated read-only access on the
same folder and file. Compare normal direct inquiry and optional group
lookup with A's assignment and B's verified membership. Expect no
direct Write, no Add, Edit or Delete and a group Read result only if
the group is visible in the recipient listing. Compare the earlier
named-link folder and file as controls. Repeat after reauthentication.

### Recipient diagnostics result

Two delegated read-only sessions using the development OneDrive
adapter returned Unknown for both direct inquiries on all four
items, with no eligible group lookup. The file and folder in each
pair reported no Add, Edit or Delete. B's separate permission
listings in the second session returned zero entries on each group
item and one link on each named-link item. No page continued.
Membership and a readable child therefore did not guarantee the
recipient could see the grant. These checks used known IDs, not
a linked mount or a live file manager dialog.

### Empty-list indicator — registration

With the revised adapter and another read-only login, compare the
completed permission listings for both folders and both markers
against the new empty flag on direct and combined inquiries. Expect
true for both group items and false for both named-link controls.
Both direct roles should stay unknown. No extra production request
or change to authorisation is intended.

### Empty-list indicator result

The revised adapter matched all four independent listings for both
types of inquiry. Both group items returned zero entries and both
link items returned one. The direct role remained Unknown for all
four. No item reported Add, Edit or Delete. The new flag describes
the complete listing before filtering expired or unrecognised grants.
An older service omitting the flag retains the generic explanation.

The adapter, CLI and Files regression cases failed before the change.
The updated tests cover a non-empty expired listing, both endpoints
of a proposed move and older replies. The UI checks used synthetic
replies. The live checks used the actual adapter with known IDs.

## Kernel test with a denied linked root — registration

Combine the manager, real Linux FUSE, pin materialisation and a synthetic
provider. The primary feed exposes two aliases for one folder. Refuse
both the linked drive change feed and a separate request to list its
root. Put a private sibling beside the shared folder and a never-opened
file inside it. Expect one linked warning, a working primary feed,
only the two shared children visible through either alias and no linked
drive cursor. Pin one file. Restart the manager offline on the same
state and expect the pinned bytes through the second alias without a
provider content read. The unopened file should fail. Restore just
network availability and expect the linked warning again. This is
a controlled simulation and cannot establish Microsoft behaviour.

### Restoration control — registration

After the first successful three-phase run, add a fourth manager
startup with the full synthetic library available. Expect both feeds
ready and a completed library cursor. Require the previously private
sibling to appear in the library index while remaining outside both
shortcut paths. The original pin must still be present. This tests
restart recovery, not an immediate retry during backoff.

### Kernel results with a denied linked root

The [read-only kernel test](../../crates/cirrove-service/tests/read_only.rs)
`real_folder_only_share_keeps_pinned_bytes_when_linked_root_is_denied`
passed the initial three phases and the extended sequence. Each phase
started a new manager and FUSE session on the same isolated state.

| Phase | Account state | Linked checkpoint | Private sibling in index |
| --- | --- | --- | --- |
| Root listing and delta denied | linked_updates_unavailable | Absent | No |
| Provider offline | updating_or_offline | Absent | No |
| Online again, denials unchanged | linked_updates_unavailable | Absent | No |
| Full library access restored | ready | Present | Yes |

Both aliases listed just the two shared children throughout. The first
online read fetched the expected 29 bytes. A pin on one path appeared
on the other. The offline restart read both paths without a provider
content request. The unopened 19-byte file had zero resident bytes and
could not be read offline. The primary checkpoint survived throughout.
No mount exposed the private sibling at the top level or inside either
alias. The final library listing included that sibling as expected.

The test uses typed permission errors and a synthetic offline switch.
The separate Graph adapter fixture checks HTTP refusals. Neither proves
the live combination of a readable shared folder and a refused root
listing in the Microsoft tenant.

## Recovery without remounting — registration, 25 December 2026

Use the synthetic kernel fixture with both aliases, a restricted linked
library, and push hints. Start a single read-only manager. After a denied
delta, pin the 29-byte child and restore library visibility. Send a burst
of hints. Predict that no new library delta starts during the first 240
seconds of backoff. Advance the Tokio clock another 65 seconds to cross
the 300-second permission retry plus jitter. Do not restart the engine
or force a refresh. Require both feeds ready, a completed linked cursor,
the private sibling indexed but absent from both mounted aliases, and
the original pin readable through both without new content requests.
Repeat twice. The clock is simulated, the Linux FUSE mount is real. This
checks the transition and does not measure wall-clock recovery time.

### Recovery without remounting result

Both runs of `real_folder_only_share_recovers_without_remounting` passed
on a Btrfs temporary directory with a real read-only FUSE mount. After
32 change hints and a 240-second clock advance there was still exactly
one library request and no linked cursor. After the next 65 seconds
of simulated time the same engine had retried, both feeds reported
ready and the linked cursor and private sibling were present in the
index. Neither alias exposed that sibling. Both read the original 29
bytes with no additional provider content requests. The second alias
still reported a direct pin. Both runs also passed the separate restart
test. The test binary ran both scenarios in 30.69 and 30.68 seconds
(0.01 second spread). This is test duration only. The Microsoft
denied-root comparison remains outstanding.

## Loss of root access after a completed feed, 25 December 2026

Extend the synthetic kernel restart sequence after restoration. Keep
the completed library cursor and cached private sibling. Deny both
root enumeration and library changes again, add a new metadata-only
child under the shared folder and restart. Expect the linked warning,
unchanged checkpoint and foreground convergence on both aliases within
45 seconds. Poll every two seconds. Expect a subsequent offline restart
to retain the refreshed names and pinned content. No private sibling
should appear on either mounted route or at the home root. Repeat twice
on disk-backed temporary storage. A cached index entry is not evidence
of current provider access. This cannot replace the live Microsoft gate.

### Loss of root access result

Both six-phase runs passed on real Linux FUSE mounts with Btrfs temporary
storage. After the fourth phase had completed the linked feed, the fifth
startup reported linked updates unavailable. The synthetic provider
refused root enumeration. The last completed checkpoint and private
sibling remained in the index. Both aliases listed the new child inside
the shared folder alongside the two original files. The home root and
both alias listings excluded the private sibling. The sixth startup was
offline. Both listings retained the three names and the pinned 29 bytes
were readable without a new content request. The new child was checked
by name only.

The two runs including the separate in-place recovery test took 42.89
and 42.83 seconds (spread 0.06 seconds). These are test durations, not
refresh latencies. All mounts detached. Microsoft has yet to return a
denied root listing alongside a readable shared folder in the live test.

## Equal-length replacement under a denied root, 25 December 2026

Extend the six-phase FUSE test by two startups. With root enumeration
and the linked feed still denied, change the pinned child's revision
and all 29 bytes in place. Keep its ID, parent, length and name.
Poll the mounted directory for up to 45 seconds. Require the store's
visible revision to change without advancing the linked checkpoint.
Check current residency before reading the file. Explicitly repeat
Keep offline through the second alias and expect block protection to
follow the new revision. Both aliases must read the new bytes, then
read them again after offline restart without provider content reads.
Check the unpinned negative control and private sibling as before.
Repeat twice with Btrfs temporary storage. This uses a simulated
provider and real kernel mounts. It cannot close the live criterion.

### Pin summary follow-up registration

The first two runs showed no resident current block before explicitly
keeping the file again. A new unit test reproduced a separate status
problem. After an equal-length update the direct pin summary still
counted 61 stored bytes for the old revision. Repeat the two kernel
runs with a check for zero in the summary when the new block is
absent, and 61 stored bytes after explicit fetch and offline restart.
The path state should count 29 payload bytes after fetch. Retain the
previous negative controls.

### Equal-length replacement result

Both initial eight-startup runs detected the new content revision
through foreground directory enumeration. Neither had the new block
before the explicit pin. They took 44.63 and 39.71 seconds (spread
4.92 seconds). These are whole-test durations, not refresh latencies.

The regression `pin_summary_excludes_a_previous_revision_even_at_the_same_length`
reported 61 resident bytes before the fix, though only the previous
version was protected. The revised service checks the first protected
block against the indexed file revision and length. A direct file
fetch publishes its protected prefix together. A metadata-only rename
retained the original count. A change to the content revision brought
the resident count to zero while the reservation and old protection
remained. Explicitly fetching the new version restored the count.
Unindexed pins and recursive folder totals still reflect recorded
blocks. The check cannot establish freshness against an unseen edit.

Both extended runs with the revised summary passed in 44.71 and
44.73 seconds (spread 0.02 seconds). Both checked zero current bytes
before repeating Keep offline through the second alias. The protected
key matched the new version after that fetch and on offline restart.
The summary reported 61 bytes including the checksum. Both aliases
read all 29 new payload bytes offline without a content request. The
unopened file remained unavailable. The library checkpoint stayed
unchanged and the private sibling remained outside both aliases.
All mounts detached. The check used real FUSE and a synthetic provider
with the root and change feed denied. No live denial is inferred.

## Overlapping folder and file pins, 25 December 2026

A store test found that releasing the latest of two pins could remove
the only block protection for the remaining pin. Check the mounted
consequence separately with a synthetic denied library root and feed.
Keep the shared folder through one alias and its file through another.
Compare both orders. Release the newer pin, restart offline, verify
the surviving pin's protected 61 bytes, both mounted reads of 29 bytes
and a refused uncached control. Expect the old build to retain the bytes
on disk but lose protection. Require the revised build to keep the
protection until the last release. Verify migration from schema 8 and
rollback on a failed copy separately. No production state or live
account is involved.

### Cache pressure follow-up

With the original budget the first counter included the uncached
control's failed request. Sampling before that control gave the intended
comparison. On the old build the alias reads succeeded, but the
remaining folder pin counted zero stored bytes. Two revised runs passed
both orders. Now reduce the cache budget to one byte before the offline
restart. Expect the only block to survive startup reclamation, then
to disappear after the final unpin. Use the same two orders twice.

The cache correctly rejected the one-byte budget before the second
engine started. Use its minimum valid quota of one block plus checksum
and a file of one block plus 29 bytes instead. Expect both protected
blocks to survive and at least one to be reclaimed after the final
release, leaving no more than one block including checksum.

### Overlapping pin result

Both pressure runs passed in both pin orders. Each reopened the
synthetic account offline after releasing the newer pin. Both aliases
read the same 4,194,333 bytes without a provider range request. The
uncached control failed. The remaining pin protected two blocks on
disk and counted both checksums. Releasing it cleared the protection
set and reclaimed at least one block. The test did not require a live
Microsoft account.

The schema 8 migration test kept a recorded owner, added a second
owner and replaced the first owner's content without dropping the
second owner's block. A malformed legacy key rolled back the attempted
migration, preserving the old table, owner index, rows and version.
No earlier missing ownership record can be reconstructed by copying
the surviving rows. Repeating Keep offline is necessary for affected
older pins. The package switch tests used an isolated filesystem and
stubbed mutations. No installed account was migrated.

Microsoft's [Selected permissions model](https://learn.microsoft.com/en-us/graph/permissions-selected-overview)
can constrain an application to a folder independently of the user's
access. Cirrove's current delegated connections require Files.Read.All
or Files.ReadWrite.All. Restricting only a different application would
not verify the recipient's root access under either supported connection.
The live denied-root condition remains open.

## Concurrent requests through aliases, 25 December 2026

Hold the first fetch open and request the same target again. Expect
the previous service to accept two jobs, with stopping one able to
release the reservation that the other needs. Check both file and
folder requests. Require a second request to leave the first job
and its reservation alone. Identical item IDs on different drives
and a folder and its child must not exclude each other. Check retry
after stopping and after normal completion.

In a kernel fixture deny the linked root. Start a file pin through
one shortcut and request the same file through a second shortcut
before the first fetch finishes. Expect one job, the original budget
and exact bytes through both aliases after an offline restart.
Run in a private mount and network namespace with synthetic data.

### Concurrent request result

Before the fix, the service accepted the second job. Stopping the first
left zero pins while the second job still needed its reservation.
The service now rejects the duplicate before reserving space. The
file and folder tests each verified one job, unchanged reserved bytes
and a successful retry after cancellation and after completion.
A parent folder, its child and an item with the child's ID on another
drive could all download concurrently.

Both isolated runs of `real_folder_only_share_preserves_overlapping_pins`
passed. With the first content request paused, requesting the same
file or folder through the other shortcut returned no second job and
left the original budget intact. After an offline restart both shortcuts
returned the expected bytes and the unpinned control remained unavailable.
The kernel mount was real. The provider and root refusal were simulated.
