# Stale recovery confirmation, 25 December 2026

Use the isolated Business profiles from the [overlapping edits trial](microsoft-overlap-2026-12-25.md).
Only touch two fresh synthetic files and their recovery copies. A
creates one in each writable folder and closes the first edit while B
has the original open. B closes a conflicting edit only after both
readers confirm A's replacement. Compare bytes, item IDs, versions,
operation IDs and exports. Check the first preview against two saves
and a two-save preview across a private restart. Predict both old
confirmations are refused with no resolved saves or new jobs.

Then use A's mount to move the second test file into a verified folder
where B lacks Add. Check both reader views by identity and compare
the new folder rights. Expect the previous confirmation to fail and
a fresh preview to report one eligible copy and one Add denial.
Move that single test file back under A's control, check that the
partial preview is stale and use a new preview to recover both edits
if both qualify. Compare all contents and receipts after restart.

Each mutation requires a fresh local marker and an unambiguous source.
Never overwrite a destination, retry an ambiguous operation, modify
grants or remove cloud data. Use private Btrfs storage, log only
aggregate findings and record binary hashes before the runs.

## Results

Both read-only views confirmed the initial bytes and then A's new
versions on the same IDs. Both stale saves became conflicts under B.
The service received four separate confirmations using previously
valid previews. Each returned the changed-check refusal, queued zero
copies and preserved both journal records exactly. Both operation IDs
remained exportable. All ten exports (two initial and eight after
refusals) matched the respective 46-byte edits.

| Change since preview | Previously eligible | Eligible after convergence | Missing Add |
| --- | --- | --- | --- |
| Another conflicting save | 1 | 2 | 0 |
| Private service restart | 2 | 2 | 0 |
| A moved file 2 into folder 2 | 2 | 1 | 1 |
| A returned file 2 to folder 4 | 1 | 2 | 0 |

The two moves used no-replace semantics and produced two applied
receipts. Neither was repeated. File 2 kept its ID. B lost Edit and
Delete in folder 2 and regained both in folder 4. The destination
folder Add check changed in the same direction. No grants changed.

The first sample after each move had one eligible save but no reported
Add denial. The first return check also stopped on that difference.
While both read-only views could already open the returned file, both
of B's local node indexes still identified folder 2 and the previous
version. Two more previews still had one eligible save. After the
indexes showed folder 4 and the current version, two previews passed
both saves. The first outbound sample had no simultaneous index
snapshot, so its precise cause is unknown. A ready feed alone did
not establish that a specific move had reached the index.

One fresh confirmation queued both copies. B's two original conflicts
became resolved. Both new uploads completed with zero failed attempts,
matching payload digests and distinct IDs. All four views returned
the expected contents of both originals and both siblings before
and after another private restart. Both readers matched the expected
versions, the recovery preview was empty and all test mounts detached.
The originals and copies remain in the test tenant.

This checks the selected service protocol. The trial changed the
containing folder and the rights together. It does not isolate a
change to a permission on a stationary item or test desktop clicks.

## Location diagnostic

The live samples above predate this diagnostic. A simulated remote
move and a rename now each produce one location mismatch in the
preview. A refused metadata request produces none. All three checks
kept the original save exportable. The service still withholds the
copy, leaves the local index alone and does not infer a folder denial.
The comparison value includes the mismatch count.

Before the change the service lacked the count. The CLI and window
regressions counted the mismatch as an incomplete check. The revised
CLI accepts replies that omit the new count, rejects overlapping totals
and counts each mismatch once. The window test with
`CIRROVE_TEST_LOCATION_MISMATCH=1` showed the specific reason in
English and German at normal size and at 150% with high contrast.
All four dialogs fit without scrolling. Two further large-text controls
kept the unknown Add message separate. These checks used synthetic
replies on an isolated X display. They supply no independent visual
approval or live observation of the new wording.

## Live location diagnostic registration

Use the revised daemon and CLI, the same private profiles and one new
46-byte file in folder 1. A creates and replaces it. B closes a stale
edit after both readers see the replacement. Verify B's export and
one eligible preview. A renames the original in place, moves it into
folder 2 without recipient Add, then returns it to folder 1, keeping
the new name. Use no-replace operations on this single file only.

For each change sample B's local node, selected preview and CLI check
after the owner's applied receipt. Expect a name or parent mismatch
while B's index still shows the old location, followed by one eligible
save in folder 1 or a reported Add denial in folder 2. A refresh
between observations can remove the opportunity to see a mismatch.
Check the remote identity, reader bytes, journal and export at each
stage. Confirm only a fresh eligible preview after the return. Check
the new name, sibling contents and original on all four views across
a private restart. No permission changes, overwrites of other files,
deletions or repeats of uncertain operations. Use private Btrfs storage
and record binary hashes before testing.

## Live location diagnostic results

A and B read the same initial 46 bytes. Both readers then confirmed
A's replacement before B closed the stale edit. B's original preview
passed one save. The selected service inquiry and a separate CLI
`keep-both --check` agreed on each of the following transitions.

| Change to the same item | During refresh | After refresh |
| --- | --- | --- |
| New file name in folder 1 | Location mismatch | One eligible copy |
| Move to folder 2 | Location mismatch, then incomplete | One Add denial |
| Return under the new name | Location mismatch | One eligible copy |

The first helper incorrectly assumed the baseline `nodes` table was
the whole local index. On the outbound move, two paired samples
showed a mismatch. A subsequent pair reported an incomplete check
while the baseline still held the old parent. The assertion stopped
the helper. Another inquiry stopped on the same assertion. There
was no repeat of the move. Both readers later saw the new location
and the owner confirmed the original ID. B had neither Edit nor
Delete there. Both checks then reported the missing folder Add right.

The index comparison in the earlier two-file trial also inspected
only `nodes`. Those snapshots show the baseline state. They cannot
establish which entry the service used because `Store::node_on`
prefers `observed` and respects `observed_absent`. The precise reason
for the incomplete samples remains unknown.

On return the helper included both overlays. Nine consecutive pairs
of checks reported a mismatch with the old parent visible before,
between and after the checks. The next pair saw the new parent and
one eligible save. These are repeated observations of one transition,
not independent trials. No latency bound follows from them.

All four local exports matched B's edit under its original operation
ID. The new eligible preview had a different revision from the first.
Confirming it once queued and delivered a distinct 46-byte sibling
using the new name. The payload digest, remote ID and version matched.
All four views returned both expected byte sequences before and after
a private restart. The two superseded paths were absent. The preview
was empty and all test mounts detached. Both files remain in the
isolated tenant. This live check exercised the service and terminal.
The desktop wording was checked separately with simulated replies.
