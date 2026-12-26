# Historical replacement evidence, 25 December 2026

Compare the failed three-file series and the independent successful
repeat from 24 December without starting either profile. Verify executable
hashes against the manifests, fixture contents against journal digests,
and the two local exports per failure. Inspect saved transfer, checkpoint,
identity and outcome fields using immutable SQLite reads on closed databases
without WAL files. Expect no saved provider failure stage. Determine
whether the same build and operation shape produced both outcomes.
Exclude any profile with an active owner or unrelated fixture. Do not
replay edits or infer response codes from local state.

## Current read-only cross-check

Restart only the new read-only pair used for the December 25 revision
trial. Match the two identities and primary drives to the archived
profiles. Compare A's current item IDs and versions for the three failed
files against the exact conditional requests recorded in the old journal.
Verify both readers still see the 51-byte originals and compare the
current B roles and Edit flag. Expect unchanged versions, with the three
grant types visible separately. Stop on any mismatch. No old service,
writable connection, grant change or retry.

### Interrupted read

The first two comparisons matched. The concurrent check on the named
link file returned EIO during a mounted read. The exception alone does
not identify the failing account or a provider status. Compare the
same item serially on A and B, recording metadata before reading,
feed states and a second read if the first fails. Stop before any
write. Separate transient errors from byte or version mismatches.

### Additional controls

After serial checks compare the three original files again through
both mounts concurrently. Also compare the five remaining siblings
on their first read of this run. Check item and version equality
where available, use the owner ID for the two restricted controls,
and compare the bytes directly. Expect no content requests on resident
files and one per account on a first read of an uncached sibling.
Record each reader's errno separately. The three edited siblings
should contain 47 bytes and the two restricted controls 51.

## Archive findings

Both closed journals passed SQLite quick_check. Both archived CLI and
daemon pairs and each verification script matched their individual
manifests. The CLI digest was identical across the two trials, as was
the daemon digest. The scripts differed only in fixture directory.
The two profiles matched by Microsoft identity, drive and access mode
for each user. The six provider item IDs were distinct.

| Check | First series | Independent repeat |
| --- | --- | --- |
| Replacement intent with expected pre-edit version | 3/3 | 3/3 |
| Journal digest matches intended 47-byte edit | 3/3 | 3/3 |
| Acknowledged bytes per file | 0 | 47 |
| Failed attempts per file | 1 | 0 |
| Final state | Failed | Uploaded |
| Saved checkpoint reference at inspection | None | None |
| Stored replacement failure detail | None | None |

For each failed file the retained object and both exports matched the
intended edit byte for byte. The successful records carried the original
item ID with a changed version. Both sets of named-link fixtures (5 and
6) had a different version at preflight from initial creation. In both
series the replacement for 5 used the preflight version, as did 1 and
3. No conditional request was recorded against a superseded creation
version. This checks the saved intent only. It cannot establish the
headers sent, whether a request reached the provider, or its response.

The two series therefore do not differ in executable build, configured
identity, access mode, operation type or payload length. This comparison
is distinct from the later sibling test on a newer build. The files,
sessions and times differ. A single failure count and a retry timestamp
do not identify a transport stage. A missing checkpoint in the final
record does not establish which transport ran.

## Current observations

Serial reads on both accounts matched the archived item IDs, preflight
versions and 51-byte originals for 1, 3 and 5. B reported direct Write
for 1, group Write with direct Read for 3 and a named edit link with
direct Read for 5. All three reported Edit and Delete. Both read-only
mounts had ready feeds. The subsequent concurrent comparisons matched
all eight byte sequences, including 47 bytes on 2, 4 and 6. The owner
IDs matched throughout. The three failed files and both restricted
controls retained their preflight versions.

The first EIO did not recur. After the serial checks the service reported
three setups per account and three content attempts for A versus four
for B. The final figures were eight setups each and eight versus nine
attempts. Immediate status samples advanced in batches, so their deltas
cannot reliably identify an individual request. This evidence does not
identify a particular HTTP error or link this read to the failed writes.
Both mounts detached cleanly. The archived profiles stayed offline.

A [four-run comparison with empty caches](microsoft-cold-reads-2026-12-25.md#results)
repeated the three grant types and a restricted control. All 32 first
reads and 32 repeat reads matched. The initial EIO remains unexplained.
