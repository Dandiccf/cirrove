# OneDrive group access across edits on 25 December 2026

## Question and prediction

Does an older group inquiry still resolve when an editor replaces
the content without changing the file name, size or provider item ID?
The first comparison used different objects. Here A creates one new
synthetic file in the existing writable shared folder. A replaces it
once and B replaces it once through the shortcut. Each version must
reach both read-only views and the two isolated writable mounts before
the next phase. No permission changes, deletes or other files.

Record the original direct inquiry and a matching group follow-up on
each read-only view. After each save, require a matching upload receipt,
unchanged item ID, new version and exact content. For both accounts
expect a refusal using the preceding file selection and success with
the fresh selection. Expect the original containing folder selection
to stay usable despite child edits. All requests stay on the original
connection. Check whether the Edit and Delete reports still agree
across the two accounts. Do not infer Delete from successful edits.
This is a functional comparison, not a latency or reliability estimate.

## Extension after the two successful saves

A and B each replaced the file once. All four views converged on each
version. To separate a permission change from a path change, now move
only this new file as A to the existing restricted sibling, preserving
its name and content. Predict the same provider ID for A, a withheld
deletion target and missing Edit and Delete for B, and refusal of the
old group comparison on the moved path. Create a second file exclusively
at the original vacant path with exactly the same bytes. Predict a
different ID and refusal of the original comparison even with the same
name, parent, bytes and reported rights. Confirm the new selection works
on each account, and the original remains readable in its new folder.
Do not attempt a deletion or change any sharing settings.

## Local writable open comparison

After the move and the exclusive recreation both read-only views rejected
the earlier selection and accepted the replacement. Compare the recipient's
two files using a fresh bound group inquiry on each read-only path and
an O_WRONLY open without truncation on each writable path. Close any
descriptor without writing. Predict that B can open only the replacement
for writing and A can open both. Check that no upload or namespace record
is added and all four views retain the same bytes. This tests local open
admission, not upload success.

## Results

The three private development services ran with btrfs temporary
storage. A and B had independent writable profiles and shared a
separate service with two read-only accounts. B used a shortcut.
The service socket received the Files inquiry format directly.
No installed file manager was involved.

- The initial creation and the subsequent saves by A and B returned
  three matching upload receipts with zero failed attempts. Both saves
  used the preceding version as their precondition. The provider item
  ID stayed constant. All four views returned the expected bytes after
  each save. Both accounts reported Edit and Delete throughout.
- Both readers refused the preceding file selection after each edit
  (4/4). All six matching group follow-ups succeeded. The original
  folder selections remained usable through both edits.
- The move applied once with the same provider ID. Both readers refused
  the pre-move comparison on the new path. B's direct role changed
  from Write to Unknown and both Edit and Delete disappeared. B still
  read the file. The service withheld B's checked deletion target.
- The second exclusive creation produced another ID and a matching
  upload receipt without a failed attempt. Both accounts refused the
  old selection at the reused path, accepted the new comparison and
  retained the parent comparison. Both files remain in the tenant.

| Account | File after the move | Reported Edit / Delete | Group role | Write-only open |
| --- | --- | --- | --- | --- |
| A | Original in restricted sibling | Yes / Yes | Unknown | Opened |
| A | New file at original path | Yes / Yes | Unknown | Opened |
| B | Original in restricted sibling | No / No | Unknown | EACCES |
| B | New file at original path | Yes / Yes | Unknown | Opened |

No open changed the bytes or added an upload or namespace operation.
All four test mounts detached. The group role alone did not distinguish
these outcomes. This comparison covers a resolved item rights mask
after convergence. It does not cover an absent library root mask,
permission changes during a save, or the cause of earlier failed uploads.
