# Replacements under existing folder grants, 25 December 2026

Use the isolated A writer and the two read-only connections from the
[source recheck](microsoft-revision-2026-12-25.md). Connect a separate
private writable B profile. Verify the four earlier test folders under
the same linked parent and compare roles, Add and item rights. Expect
two folders with Add and two without. Do not change any grants.

A creates a unique disposable text file in each verified folder. Check
the original bytes from B, compare Edit and Delete to the parent grant
and record the inheritance marker separately. Attempt one equal-length
replacement per file from B. Predict local refusal without Edit and
delivery with Edit. Record each result, confirm independent owner bytes
and versions on the same IDs and recheck after restart. Stop for unexpected
identities or an uncertain change. No retries, cleanup or edits of old files.

## Results

The development binaries matched the source recheck. Three private
services mounted four views, a writable and a read-only view per user,
with separate state, keyrings and btrfs temporary storage. The new
B connection matched the recipient's read-only identity and drive.
A saw Owner on all four folders. Both users resolved each folder to
A's collection. A used exclusive creation for four 46-byte files.
All four views matched the original bytes before B opened each file.
No grant was applied directly to a new file during this comparison.

| Attempt order | Folder | B folder Add | B file role | B Edit and Delete | Result | Owner version |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 2 | No | Unknown | No | Open refused locally | Original |
| 2 | 1 | Yes | Write | Yes | Replacement delivered | Changed |
| 3 | 3 | No | Unknown | No | Open refused locally | Original |
| 4 | 4 | Yes | Write | Yes | Replacement delivered | Changed |

B's item inquiries reported no inheritance marker on any file. The
folder assignments were controlled separately. A direct Write report
therefore does not prove that the file itself received a grant.

The owner observed the same four item identities. Only the two accepted
edits changed versions. The four mounts returned the exact expected
bytes after each attempt and after all three services restarted. The
four final versions matched the pre-restart observations. B's writable
journal contained exactly two completed 46-byte uploads with zero failed
attempts, no working files and no namespace mutations both times. All
feeds returned to ready. The CLI with group lookup and the current
parent correctly reported missing Edit and Delete on both controls and
withheld permanent deletion. For both successful files it reported Edit
but left delivery unverified. No deletion prompt was requested.

The test mounts detached cleanly. The four files remain in the test
tenant. The earlier failed submissions were not retried. Two successful
folder-grant replacements cannot explain the historical failures on
different files with individual grants. The two local refusals sent no
replacement through the mounted file handles and supply no HTTP status.

## Creator comparison registration

Does creating a file as the recipient change its reported permissions
or the ability to replace it in a writable shared folder? Use the same
two accounts and folders 1 and 4. In each folder create two new files
exclusively, one per account. Reverse creator order for the second
folder. Replace each once as the other account and once more as its
creator. Use equal-length synthetic bytes. Limit writes to these fresh
items and make no permission changes. Predict the owner retains Owner
and the recipient Write with Edit and Delete regardless of creator.
Expect all replacements to advance the version on the original ID.

Verify account and drive identities, journal baselines, mount modes,
folder rights, both read-only views and both writable views. Compare
file rights and bytes per stage and after private service restart. Check
the two restricted siblings from the preceding trial without writing.
Stop on unexpected identity, permission loss, ambiguous delivery or
divergent content. Do not retry mutations. Record each step privately
before writing. No permanent deletion or cleanup.

## Creator comparison results

Three private services mounted two read-only views and one writable
view per account. The same Business drive was reached directly by A
and through B's shortcut. B had Add on folders 1 and 4 and lacked it
on folders 2 and 3. Both restricted files retained their original bytes
in all four views. B still lacked Edit and Delete on both.

| Folder | Creator | First replacement | Second replacement | Role for A | Role for B |
| --- | --- | --- | --- | --- | --- |
| 1 | A | B | A | Owner | Write |
| 1 | B | A | B | Owner | Write |
| 4 | B | A | B | Owner | Write |
| 4 | A | B | A | Owner | Write |

All four exclusive creations and eight replacements were delivered.
Both readers reported Edit and Delete at all three stages and after
restart. Neither reported an inheritance marker. For each stage the
four views agreed on all 46 bytes per file. Each replacement kept
the file ID and changed the version. The recipient creating a file
did not confer the reported Owner role in these two folders.

Each writer recorded six new completed transfers with zero failed
attempts. A journal sample during the final uploads was premature
because work was still in progress. Once the files converged, neither
writer had working files or namespace mutations. After restarting all
three services the four final IDs, versions, roles and contents matched.
All feeds were ready. The twelve journal digests matched their expected
bytes and the recorded remote IDs and versions matched both readers.
All eight replacement intents used the preceding observed version.
The same receipt checks passed after detaching all four test mounts.

The four new files remain in the isolated tenant. No sharing setting
changed. This comparison covers small sequential replacements under
two writable folder grants. It does not test concurrent edits, infer
inheritance from an absent marker, establish the right to delete, or
explain the earlier failures under individual grants.
