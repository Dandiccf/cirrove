# SharePoint recycle rights, 24 December 2026

## Registration

Use the dedicated library role and two isolated mounts. B creates a
fresh test parent with two synthetic files and two empty test folders.
Check IDs, paths, versions, file bytes, empty listings and the exact
reported rights before acting. With Add and Edit but no Delete, expect
A's ordinary unlink and rmdir to fail locally without journal entries.
With Delete alone among the three bits, predict both actions on a
second pair will succeed. Only use ordinary recycle operations on
these four new items. No recursive local operation, permanent deletion,
public links or mail. Stop on ambiguity and do not replay requests.

Compare CLI advice, local outcomes, journal, B's independent Graph
observations and both mounts after private service restart. Restore
Read on the dedicated role. Absence from the library does not establish
recycle bin recovery. The [retention comparison](microsoft-retention-2026-12-24.md)
is separate. These permissions are not a retention policy.

## Mounted result

Both mounts started with 160 indexed items. A separately verified
the expected masks on each pair and its parent. B and A checked
the original IDs, versions, contents and empty folder listings.

| Source rights among the three tested | File unlink | Empty folder rmdir |
| --- | --- | --- |
| Add and Edit | EACCES, no journal entry | EACCES, no journal entry |
| Delete | Applied, no failed attempt | Applied, no failed attempt |

In the first pair the CLI reported no Delete and withheld permanent
deletion confirmation on the file despite its Edit right. In the
second it reported Delete and left recycling unverified. It reported
no Edit for replacement. No permanent deletion was requested.

The first sample after both receipts showed only the retained pair
for A and all four entries for B. Both listings subsequently agreed.
After restoring the dedicated level, A verified the inherited Read
mask. B checked the two retained IDs and original versions, exact file
bytes and empty folder. Both removed IDs returned 404 to B, and the
parent listing had exactly the two retained entries. After restarting
the private service, both mounts had 158 indexed items and agreed
with B. Exactly two applied receipts remained, with no upload jobs.
Both mounts detached cleanly.

This supplies a live negative control for the item Delete right. It
does not exercise a retention prohibition, permanent deletion or
restoration from the recycle bin. There was one item per cell.
