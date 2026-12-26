# Microsoft shortcut controls, 24 December 2026

Use the existing synthetic folder from the
[folder trial](microsoft-folder-only-2026-12-24.md). Can the recipient
add a second alias of that same folder in OneDrive? Predict the web
client will offer removal or report a duplicate. Inspect the shared
folder menu and the recipient's files. Do not remove the original.
If a second alias is possible, compare the two paths and the separate
recipient control on an isolated read-only mount. A web restriction
alone cannot verify Cirrove's response to a cycle or duplicate.

OneDrive offered Add shortcut under Shared. Selecting My files again
reported an existing shortcut. My files still showed exactly one
shortcut to that target. This confirms a limitation of that workflow
in this tenant. It does not exclude other ways to create aliases.

## Relocate the recipient shortcut

Prepare an empty destination in B's drive. Verify B's own marker and
the linked child on a fresh isolated read-only mount. Move the shortcut
into the destination through OneDrive. Predict the old path disappears,
the new path returns A's bytes, the original target identity remains
stable and both feeds remain ready. Compare the recipient's root marker
separately. Return the shortcut to its original location and recheck.
Stop if the website proposes moving source data or changing access.

### Result

The private 0.5.1 development daemon mounted the recipient drive
read-only with both feeds ready. The original alias pointed to the
independently recorded source drive and folder. The linked file matched
the owner's 25 bytes and the recipient's root marker matched its own
24 bytes. After the web move, the old path disappeared and the new
listing and both byte checks passed. The first comparison of the
committed nodes table still found the old parent. After an isolated
restart and refresh, the new parent, shortcut ID, target IDs and both
byte sequences matched.

On the return move, the visible path and bytes again updated before
the committed parent. The parent comparison initially failed, then
passed without restarting the daemon. The observed, directory entry
and committed node records all showed the original parent within
one configured 30-second polling interval in this run. Both feeds
were ready. This is a single observation, not a latency bound. The
test mount detached. The empty destination remains in B's drive.
The marker and share were unchanged. Removing an alias, moving or
deleting a target and pending-edit recovery remain separate checks.

## Remove a recipient link and change a separate source target

Use a new synthetic folder in A's drive and the existing shared
control as an independent alias. Predict that removing only B's new
shortcut leaves A's source and B's other alias untouched. Re-add the
shortcut, move the source under an empty private parent in A's drive
and compare both users' views. Expect a stable target identity across
the move. Send only the new synthetic target to A's recycle bin and
check whether B's alias disappears or becomes inaccessible. Check after
refresh and restart. Keep the existing shared control and its source
feed active. Verify unrelated bytes separately. Both mounts are
read-only and have no pending edits, so a pending write cannot be
demonstrated by this run. Record IDs only in private state.

### Source and recipient results

The two test identities and drive roots matched their private baselines
on separate read-only FUSE mounts in one isolated 0.5.1 development
service. A shared a new test folder containing a single nested marker
directory directly with B. Both primary files and both views of the
other shared file matched the expected bytes throughout the checks.

Removing the new shortcut in B's browser removed the alias after refresh.
A's source and child remained intact and B could still open the source
in OneDrive. Adding the shortcut again created a different shortcut ID
pointing to the same drive and target. Moving the source in A's browser
removed the old path. The destination held the same folder and child
IDs. The second shortcut retained its ID and resolved the nested marker.

A sent only the new source folder to the site recycle bin. Before refresh,
B could still list the previously indexed child. After successful refreshes
the target and child IDs were gone from both indexes. The first check
expected the alias record to disappear too and failed. OneDrive itself
still listed the alias in B's files. Cirrove listed that same alias but
stat and traversal returned ENOENT. After a private daemon restart and
refresh the dangling alias still could not reach the deleted target or
child. The independent shared folder remained usable, so the linked
feed was still required. Both journals were empty. No permanent deletion
or recovery of an outstanding write was attempted.

## Last shortcut to a drive

Reverse the direction. Share B's empty synthetic move destination with
A, add a shortcut in A's drive and expect A to acquire a second feed.
Remove only this new shortcut. Expect A to retire that feed and keep
its primary feed. B should retain its original two feeds. Check the
control bytes, both journals and the source directory after restart.

### Feed result

After B explicitly removed the dangling shortcut, neither the alias
nor the source was present in the corresponding index. A had one
active feed and B retained two. During the reverse trial both users
had two ready feeds. A's new shortcut matched B's source drive and
folder. Removing A's only shortcut to B retired the additional feed
while B's two feeds remained ready. After restarting the test daemon
the same counts, source folder, independent alias and control bytes
were verified again. Neither journal contained a save. Both mounts
detached. B withdrew A's temporary direct grant and the browser showed
only the owner. The earlier read-only share remains in place.

The matching client and daemon were the binaries from the site-selection
trial, verified byte for byte. The two Business mounts used Hyprland,
an isolated bus, keyring and state and Btrfs temporary storage. The
private manifest records digests. Both directions were checked against
the original user, drive and root identities. A live pending edit still
requires a writable test connection. The [writable preflight](microsoft-folder-only-2026-12-24.md#writable-recipient-preflight-24-december-2026)
did not obtain that grant.

A [later writable connection](microsoft-folder-only-2026-12-24.md#writable-recipient-retry-24-december-2026)
succeeded after consent. Its owner replacement retry stopped at the
retention check. This earlier trial still lacks the pending edit.

## Four pending edits on separate routes

Use four new synthetic folders in A's primary drive. Each contains
one distinct marker. Give B authenticated Write on each folder with
notifications disabled. Add a shortcut to each in B's drive. Keep the
existing view-only share and both primary controls unchanged. Record
drive, root, folder, marker and alias identities privately. Require a
fresh writable B mount, both feeds ready, a successful role comparison,
matching bytes and offline availability before saving different bytes
in each file without network access. Export each operation before
reconnection. Stop on any wrong identity, unrelated content, unexpected
grant or unverified move destination.

1. Move only the first alias into B's synthetic destination.
2. Remove only the second alias using OneDrive's shortcut action.
3. Move only the third source folder into a new private folder on A's drive.
4. Send only the fourth source folder to A's recycle bin, never permanently delete it.

Expect moves to preserve target identity. Removing an alias should leave
the original accessible to A. An edit may follow its original item while
the grant and version are still valid, or remain recoverable on refusal.
Expect no write to a substitute or a deleted target. Compare A's bytes
and B's old and new paths after refresh and restart. Require exact
recovery for every failed save. Check the unaffected share and active
feeds. The last-link retirement check is recorded separately above.

### Pending edit results

All four shortcuts pointed at the expected folders on A's drive. B
saw Write on each file and read all 35 bytes of each original. With
only loopback available, four distinct 42-byte replacements entered
verification. All four exports matched their respective edits.

B moved link 1 and removed link 2 in OneDrive. A moved folder 3 and
recycled folder 4. Before reconnecting, independent checks confirmed
the new parents, the absence of link 2 and target 4, and unchanged
originals 1–3. B still had access to target 2.

After reconnecting, both feeds reported ready while all four local
edits still appeared at the old paths. Each was exportable. After
automatic retry, all four operations retained their original IDs and
target collections. A separate owner read verified the remote results.

| Change | B after retry and again after restart | A after retry |
| --- | --- | --- |
| Moved link | Old path absent, edited file under the same link in its new parent | Original item contains edit 1 |
| Removed link | Link absent, upload complete | Original item contains edit 2 |
| Moved folder | Same link and file path, upload complete | Same folder in new parent, original item contains edit 3 |
| Recycled folder | Local conflict at old path, exact export before and after restart | Source absent |

Removing a link did not cancel an already queued edit. The grant
remained in place. The unrelated share and B's primary control kept
their expected contents. Both feeds stayed ready during the online
checks. See the [last-link result](#feed-result) for retirement.

A fresh read-only profile without the upload journal found edit 1
only at its new path. Link 2 was absent. Link 3 was initially listed
without its child and the first open returned ENOENT despite ready
feeds. A later read and listing found edit 3, also after restart.
The writable profile's role inquiry for file 3 was unavailable during
the checks. The fresh profile reported Write once the file appeared.
Link 4 remained listed but opening its child returned ENOENT throughout
the fresh profile checks. Its recoverable bytes belonged to the writable
profile. This single Business trial establishes eventual path and byte
agreement for these changes. It gives no bound on convergence time.

## Destination permission comparisons

Use a fresh writable recipient profile with no queued saves. Compare
the primary root and the existing destination folder using the
recipient's primary control. For each of links 1 and 3, compare the
edited file with the containing shortcut as a proposed destination.
Compare the original view-only share separately. Check standalone
folder roles, proposed destination roles, reported inheritance, page
counts, creation guidance and path continuity. Expect the primary
owner role at the root and consistent results for the same folder
when both inquiries resolve it. A shortcut itself may select a
different item from its target. Record refusals separately. No moves,
deletion confirmations or new saves. This cannot prove move authority.

### Destination results

One fresh writable mount, same process for all five comparisons. Both
feeds were ready. The primary file was already at the root and the
linked files were already in their respective folders. Those pairs
test permission inquiries only. No operation was submitted.

| Proposed folder | Standalone folder | Source file | Destination | Both creation messages |
| --- | --- | --- | --- | --- |
| Primary root | Owner | Owner | Owner | Permission unverified |
| Primary subfolder | Owner | Owner | Owner | Permission unverified |
| Moved shortcut 1 | Write | Write | Write | Permission unverified |
| View-only share | Unknown | Unknown | Unknown | No direct write grant reported |
| Moved target 3 | Write | Write | Write | Permission unverified |

Each result used one permission page, with unknown inheritance and
no continuity or path warning. Standalone shortcut inquiries identified
the target. The owner-configured view grant did not yield an explicit
Read role. No group or link membership was inferred.

The first open of file 3 again failed with ENOENT before its inquiry.
Retry returned the expected edit and allowed the comparison. Both fresh
profiles had a completed linked feed without folder 3 in its baseline.
The folder was present as a separate observation and the child was in
a later directory snapshot. This differs from a denied root request.

## First open after a filtered feed

Reproduce the two fresh profiles above using a build that requires a
directory listing for a separately observed folder omitted by the feed.
Use a new empty state per mount mode. Wait for the primary and linked
feeds to report ready. Check that the linked baseline omits folder 3,
and no previous directory snapshot supplies its child. Before listing
the parent or querying its role, open the child once. Expect the exact
42 edited bytes and a published directory snapshot. Then verify listing,
Write inquiry, the moved link, the two missing children and both controls.
No cloud writes. A successful retry cannot satisfy the first-open check.

### First open results

Two tests failed before the change. The store reported known absence
for a child of a folder seen only by ID. The Graph fixture returned
“remote item not found” on the first path resolution even though direct
listing could supply the child. Both passed after the change.

- `observed_folder_outside_the_feed_needs_a_listing_before_reporting_absence`
  checks name lookup and listing, including an indexed empty control
  and an explicitly listed empty folder.
- `filtered_linked_feed_does_not_hide_a_shared_folder_on_first_open`
  completes both feeds before resolving the shortcut. The only extra
  calls are a folder lookup and its child listing.

With that build, one new writable profile and one new read-only profile
each passed the first open. Both started with zero folder rows in the
linked baseline, zero directory snapshots for the folder and zero
cached directory entries there. The first open read the exact 42 bytes.
Each then had one snapshot with one entry and still no folder row in
the baseline. Both listings included the file and both inquiries
returned Write. Link 1 exposed the edit only in its new location.
Link 2 remained absent and link 4 had no readable child. Both unrelated
controls matched. Both test daemons stopped and unmounted cleanly.

This checks initial access to a folder omitted by a successful filtered
feed. It leaves access with a denied root and the full effective
permission matrix open.

## Second shortcut after moving the first

Link 1 now lives below a recipient subfolder. Its original name is
available at the root. Check the recipient's Shared view for the same
source and try Add shortcut to My files once if offered. Predict the
service checks target identity across locations and refuses a duplicate.
Stop on any request to replace, move, remove or change access. A refusal
only restricts this setup. If allowed, verify both identities and bytes
in a new isolated profile before testing selection.

### Second shortcut result

B selected the original folder 1 shared by A. OneDrive offered Add
shortcut and My files. It reported that B already had a shortcut to
the folder, even though link 1 had moved into a subfolder. The empty
root location did not enable a second alias. No duplicate or cycle
was available for a Cirrove comparison.

## Overlapping folder shares

Can two initially distinct shortcuts lead to the same file after a
source move? Create two new synthetic sibling folders on A with one
different marker each. Grant B Write to each folder only and add a
shortcut to each from B. Check the original drive, folder and marker
identities before using A to move folder 2 inside folder 1 with a
version condition. Do not remove any shortcut or delete a file.

Predict both aliases keep their identities but the owner move may
leave only one visible route. If both survive, compare both routes
to marker 2 through a fresh B mount, including file identity, version
and exact bytes. Cancel both single-file permanent deletion prompts
and require the joint selection to be refused before confirmation.
Check marker 1 and unrelated controls. Recheck after restart. Never
pass automatic confirmation. Distinguish shared descendants from two
aliases pointing directly to one folder. Neither demonstrates a cycle.

### Overlapping share result

The ordinary recipient root listing and delta did not show shortcuts.
With the same AddToOneDrive preference as Cirrove, the initial delta
showed one distinct alias per source folder. Both targets matched A's
drive and original folder IDs. Before the move each path returned its
own 45-byte marker and a direct Write result. The nested path returned
ENOENT. The owner move returned 200. B's independent listing retained
both aliases with their original IDs. Folder 1 now had two children.
Folder 2 retained its one child and had folder 1 as parent.

Both paths to marker 2 worked, contrary to the prediction of a possible
lost route. The live profile, its restart and a fresh profile each
verified both shortcuts, both 45-byte markers and unrelated controls.
The direct and nested path matched on account, drive, item, version and
service instance within each run. Each individual CLI selection reached
the irreversible prompt and received a negative answer. Both orders of
the combined selection failed with the duplicate-file message before
confirmation. This gave six cancellations and six duplicate refusals.
Neither journal had any queued operation. Both feeds stayed ready.

In the fresh profile the Files extension also sent two item inquiries
per order and refused both selections before confirmation. This used
synthetic selection and dialog objects with real GLib socket requests
and a private daemon. The driver allowed only item inquiries during
the selection. Both profiles unmounted cleanly. A independently read
both exact originals and verified the nested location afterward.

These are two real paths to one file through different shared folder
targets. The test did not create two shortcuts pointing directly to
one folder or a cycle. Those cases remain unverified.

## Cycle destination check

Use only the two new overlapping synthetic shares. With the isolated
mounts stopped, select B's shortcut to folder 1 in My files and use
OneDrive's Move to picker. Choose B's shortcut to folder 2 as the
destination. Verify the destination lists marker 2 only. The selected
shortcut refers to its ancestor. Predict a provider restriction on
moving a shortcut to a different drive. Submit the move once through
the standard UI only. Stop on any request to change access, replace
content or move the original folder. Check actual identities from
both accounts afterward. A rejection cannot prove Cirrove handles a
live cycle. If accepted, inspect the resulting item types and parents
before attempting any bounded traversal. Do not recurse into a mount.

### Cycle destination result

OneDrive offered Move here after displaying only the expected 45-byte
marker in folder 2. The single move failed. OneDrive explicitly said
it cannot move shortcuts into other shortcuts or shared libraries.
The recipient delta still showed both original alias IDs at the root
and both original targets. A rechecked both exact files and folder 2
remained inside folder 1. No cycle was created.

## Reciprocal personal folders

For a separate trial, create one new root folder in each test user's
own OneDrive. Each contains one synthetic control and is shared only
with the other test user. Add one shortcut per recipient at the root.
Try to move each shortcut only within its own drive, into the test
user's own new folder. Predict that OneDrive may refuse the first move
into an already shared folder, or hide the inner shortcut from the
other user. Stop at a provider restriction. No change to a sharing
policy, no crossing drives, no use of existing shared content. Verify
identities and recipient visibility before assuming that an actual
cycle exists. If it does, use bounded individual lookups on private
mounts and verify unrelated controls. No recursive traversal.

Both moves succeeded via My files. Both users now independently saw
both markers and one shortcut in each folder, pointing back to the
other folder. The original shortcut IDs persisted in the respective
primary drives. The predicted setup restriction did not occur.
Before mounting, predict two ready feeds, readable first-hop marker,
and refusal of the return path to the original folder. Check a single
directory listing, metadata, one fixed descendant read and a role
inquiry. Verify the unrelated controls again, including after restart.

### Reciprocal result

On the isolated B mount, both aliases matched their original IDs and
target drives. The first hop returned A's exact 48 bytes and reported
a direct Write role. The directory showed only the valid marker. The
return shortcut to B's ancestor was omitted. A direct stat and a fixed
read below it returned EIO. Access inquiries for the return link and
its descendant both failed without offering a deletion target. The
same checks passed after restart. Both feeds stayed ready. The initial
B marker, A marker and unrelated primary and linked controls remained
readable. Both isolated processes stopped with clean unmounts. This is
a real ancestor cycle with an observable error on forced lookup.

## Two shortcuts with one direct folder target

Use one new synthetic folder in the isolated team library previously
verified by A and B. Create one new marker without overwriting existing
content. Keep existing library membership intact. Add a shortcut in
each user's own drive via the standard UI. Move A's shortcut inside
A's new reciprocal folder, within A's drive. Predict B can now see both
its own shortcut and the one under A's shared folder. Each must have
its own alias identity and the exact same library and folder target.

On B, verify the paths separately and together. Require exact original
bytes, target identity, stable version and unchanged unrelated controls.
Use only negative responses to individual deletion prompts and never
enable automatic confirmation. Where direct Write is absent, keep
that case distinct from a duplicate refusal. Repeat after restart and
verify the original independently. Stop on any request to replace
content or grant broader access.

### Library baseline and eligible comparison

Both users added an alias to the new team folder. A moved its own
alias into its personal reciprocal folder. A private B profile loaded
three ready feeds. The two shortcut IDs were distinct and pointed to
the same library and folder. The one-hop and two-hop paths returned
the exact 48 bytes and matched on account, drive, item, version and
service instance. The two individual and the combined CLI selections
all stopped at the missing direct write role. None reached a prompt.
That is insufficient evidence of duplicate refusal.

For the eligible arm, have A add a direct Write assignment for B to the
single new marker only. Retain inherited permissions. Require the exact
same identity, location and content first. Send no invitation and
create no sharing link. Predict the two direct roles will become Write
and the combined selection will then stop before confirmation.

### Direct duplicate result

A's assignment returned HTTP 200 and a single-user Write grant.
B independently saw that direct role. With both real aliases present,
the following checks passed before and after the private daemon restart.

| Observation | Initial | Restart |
| --- | --- | --- |
| Feeds ready | 3 of 3 | 3 of 3 |
| Distinct shortcut IDs to the same library and folder | 2 | 2 |
| Exact marker through one hop and two hops | 48 bytes each | 48 bytes each |
| Account, library, item, version and service instance match within the pair | Yes | Yes |
| Direct Write on both paths | Yes | Yes |
| CLI single selections prompted, answered no | 2 | 2 |
| CLI joint selections refused before prompt, one per order | 2 | 2 |
| Files joint selections refused before prompt, one per order | 2 | 2 |

The Files test used the real extension checks and daemon socket with
synthetic selection and dialog objects. Each order sent two item
inquiries. Neither reached the confirmation callback. The CLI
identified the duplicate explicitly. The mount still listed the
legitimate library shortcut and A's marker while suppressing the
[cyclic return](#reciprocal-result). The fixed return lookups again
failed with EIO. The primary and unrelated linked controls matched.
The queues remained empty. The isolated daemon stopped and unmounted.
Both users verified the exact original bytes independently afterward,
with each alias still in its expected location. No file was deleted.

This verifies two real aliases of a common target on different source
drives in one tenant. The same-drive Add shortcut restriction remains.
The regression tests
`aliases_of_one_file_stop_the_whole_selection_before_confirmation`
and `shortcut_paths_refuse_ancestor_cycles_without_confusing_equal_ids_across_drives`
each ran once and passed. The live observations above provide the
provider evidence for this criterion.
