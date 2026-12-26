# Cold reads across grants, 25 December 2026

Can the [one interrupted read](microsoft-replacement-history-2026-12-25.md#interrupted-read)
be reproduced under parallel access? Use two Business test accounts
and the existing read-only registration in four fresh state directories
on btrfs. Run one daemon at a time with the same binaries, temporary
storage and private keyring. Use concurrent, serial, serial, concurrent
order. Check the original direct, group, named-link and restricted
files (1, 3, 5, 7) in that order. Require ready feeds, independent
accounts, matching scope and current owner version. Check the source,
folder and source again before reading and record errors separately
for each reader. Compare all 51 bytes with the original on each first
read and repeat. Stop on changed content, unexpected identity or stale
metadata. Count provider attempts only at the whole-run level after
status refresh. Predict exact reads on both accounts with four setups
and four content attempts per account. Do not retry any writes or
modify grants. This tests readability, not effective write permissions.

## Results

The initial harness expected both accounts in the first status response.
It stopped before reading a file. That startup is excluded. The revised
harness waited for both mounts and ready feeds and required zero setups
and zero content attempts on both accounts. Each completed run used
a separate empty state directory and the same two read-only account
settings, verified again after shutdown. The development binaries match
the [source recheck](microsoft-revision-2026-12-25.md#restart-result).

| Order | Exact first reads | Exact repeat reads | A setups / attempts | B setups / attempts |
| --- | --- | --- | --- | --- |
| Parallel 1 | 8/8 | 8/8 | 4 / 4 | 4 / 4 |
| Serial 1 | 8/8 | 8/8 | 4 / 4 | 4 / 4 |
| Serial 2 | 8/8 | 8/8 | 4 / 4 | 4 / 4 |
| Parallel 2 | 8/8 | 8/8 | 4 / 4 | 4 / 4 |

In the parallel runs the two readers waited for each other after
comparing the file and parent. In the serial runs A read first.
The earlier interrupted read had no barrier. No open or read returned
an error in these four runs. Each arm had zero spread in exact read
counts and in final attempt counts, sampled six seconds after the last
read. The 64 reads represent four files, two accounts and repeated
access. They include 32 cold reads.

For B the direct writer file reported Write, the group writer file
reported Read plus group Write, and the named link file reported Read
plus the link notice. All three reported Edit. The restricted control
reported Unknown and no Edit, but both readers obtained the same
original bytes. File IDs and versions matched across readers for
the three writable items. The restricted file was checked against
the owner identity and version because B had no deletion target.

This comparison did not reproduce the earlier EIO. It cannot establish
the cause or exclude failures with other request timings. No grant,
file or remote setting changed. Both mounts detached after every run.
