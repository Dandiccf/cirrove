# OneDrive permission changes between editor saves, 25 December 2026

## Question and prediction

When a local replacement has taken a document's name but the worker
has not yet published it, which item does the next open check? Use
a private FUSE mount and synthetic Business account. Hold publication,
replace a document with an existing file, then remove Edit on the
document only. Expect the previous service to allow a writable open
using the source's grant. Require a refusal and a lookup of the
document. Restore Edit, deny Edit on the old source and repeat the
save with a new local temporary file. Deny Edit on the document again.
Require the same refusal through both pending replacements, unchanged
local content and original provider bytes. Reads must stay available.
No real grant or file changes.

## Results

Before the fix, the mounted fixture failed on the first writable reopen
after `os.replace("source.txt", "document.txt")`: `Writeback::check_right`
inspected `NamespaceObject.remote`, which still held the unacknowledged
source identity (`source`) or `None` for a new local temporary file, and
therefore allowed the writable open despite revoked `Edit` on `target`.

`UploadJournal::target_remote_id` now follows `object.latest` across
unresolved `WriteBase` predecessors to the resolved target operation
(`UploadIntent::Replace` or prior confirmed receipt) while leaving truly
new unuploaded `Create` chains without a remote lookup. `WriteAdmission`
records and rechecks that resolved target identity before committing the
local operation.

Across three consecutive isolated kernel FUSE runs on Btrfs temporary
storage (`TMPDIR` and `SQLITE_TMPDIR` under `/home` on
`/dev/mapper/root[/@home]`, `btrfs`, verified with `findmnt`;
`0.32 s` per run, zero spread across the three runs):

- Revoking `Edit` on the replaced document (`target`) while publication
  remained held caused `open("document.txt", "r+b")` to fail locally
  with `EACCES` (`PermissionError`) after querying `target` alone.
- Restoring `Edit` on `target` while revoking `Edit` on the retired
  source (`source`) allowed reopening `document.txt` and replacing it a
  second time through a newly created local temporary file (`.save`).
- Revoking `Edit` on `target` again produced the same `EACCES` refusal
  and `target` lookup through both pending replacements, leaving the
  mounted bytes (`next`) readable and the provider's original bytes
  (`old`) unchanged.

All eight mounted OneDrive rights tests in `tests/writable_session.rs`
and the journal lineage unit test
`pending_replacement_lineage_resolves_destination_remote_identity`
(covering multi-hop replacements, local temporary files, in-place edits
and renames) passed. These results come from synthetic Business fixtures
on private FUSE mounts; no live Microsoft account, sharing grant or
cloud file was modified.
