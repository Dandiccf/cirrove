# Overlapping Business saves and recovery, 25 December 2026

Use the four private views from the [creator trial](microsoft-inherited-replace-2026-12-25.md#creator-comparison-results).
Check identities, writable folders 1 and 4 and journals. Use exclusive
creation for two new files, one per folder. Both writers open each
original before either changes it. On file 1 A saves first, on file 2
B saves first. Verify both readers see the changed version before
writing the stale handle. Expect the first version to survive, the
second edit to remain exportable and no unrelated work to appear.

Compare IDs, versions, content, journal and export bytes. Restart the
three private services, check both exports again and preview the
selection for each profile. Expect one eligible copy per writer.
Only if the sole pending recovery matches the new test file and the
export matches the stale bytes, confirm once using its fresh bound
preview. Verify the original and the distinct copy independently
through both readers and after restart. Stop on ambiguous outcomes,
unexpected identities or unexpected pending work. Never retry a write.
Make no permission changes or deletions. Use private Btrfs temporary
storage and record binary hashes before the run.

## Results

The development service ran three private instances on Btrfs.
The two read-only views and the two writable mounts matched the
expected account and drive identities. B reached A's folders through
a shortcut. Both users had Add on each folder. Both could read each
new 46-byte file and reported Edit and Delete. Both handles read the
same original bytes before the first write. Both read-only connections
verified the first replacement on the original ID with a changed
version before the second handle wrote its distinct 46 bytes.

| Folder | Creator and first writer | Stale writer | Original after both closes | Recovered sibling |
| --- | --- | --- | --- | --- |
| 1 | A | B | A's replacement | B's edit |
| 4 | B | A | B's replacement | A's edit |

The first audit timed out because the helper expected zero working
files. The conflict had already been recorded. The corrected audit
required a single clean working file bound to that conflict's operation
ID in each affected profile. Inspection resumed without repeating a
write. Both stale saves retained the starting item ID and version,
one failed attempt and the expected payload digest. Four independent
local exports matched the stale bytes, one per save before and after
restarting all three test services.

Each selected preview considered one save and passed one, with no
owner fallback. Both revisions changed across the restart. Each
fresh preview was confirmed once over the desktop service protocol.
Both confirmations queued exactly one copy. Each copy uploaded with
zero failed attempts and its own item ID in the original folder.
Both readers verified each copy's version against the upload receipt.
The first replacements retained their exact versions and contents.

After a second restart all four views returned the expected original
and sibling bytes. Both readers confirmed all four IDs and versions.
Both selected previews were empty. Each writer had three new uploaded
jobs, one resolved conflict, no working files and no namespace mutations.
All four mounts detached. The two originals and two siblings remain
in the test tenant. No permission was changed.

This exercises the service protocol with valid confirmations, not
desktop clicks or a live denial between preview and confirmation.
It covers ordered closes on small Business files with folder Add.
It does not establish simultaneous commit ordering, large upload
behavior or Personal account support.
