# SharePoint rename rights, 24 December 2026

## Registration

The [earlier paired trial](microsoft-move-rights-2026-12-24.md#rename-with-fixed-file-grants-result)
changed multiple folder rights at once. Can a file be renamed under
Edit without Add or Delete? Use a new isolated document library on
B's synthetic communication site. Create a test permission level from
Read with Edit Items, assigned to A on this library only. Keep the
site defaults and existing grants unchanged. Do not send invitations.
Use pairs of new synthetic files under a test folder and one conditional
PATCH per file with its current parent and an unused name. No retries,
overwrites or deletions. B must confirm names, parents, IDs and bytes.

Compare Edit alone, Edit plus Add, Edit plus Delete, and all three.
Verify the actual mask on the folder and each file before attempting
renames. Keep other bits fixed where the site permits it. Predict that
Edit on both folder and file suffices even without Add or Delete.
A success without Add invalidates an unconditional client-side Add
requirement for same-folder renames. A failure on one configuration
does not establish that it is necessary everywhere. Stop on unrelated
access, identity drift or uncertain dispatch.

## Separating parent and file rights — registration

The first design varies the file mask along with the parent mask. For
a separate comparison use eight additional files, each with a direct
Write assignment to A. Keep the same folder and vary its assigned role
in reverse order. Require the exact same effective file mask on all
eight files, with Edit, Add and Delete. Compare pairs with all three
parent rights, Edit and Delete only, Edit and Add only and Edit alone.
Verify unchanged remaining parent bits, exact bytes and IDs before each
conditional PATCH and recheck all outcomes as B. Expect failure without
parent Add. Predict that missing parent Delete alone will still allow
a rename when the file has Delete. Do not retry failed operations.

## Withholding Edit — registration

The first two series kept Edit on the folder. Compare two further
files under the library grant with Add and Delete but no Edit.
Use the same identity, mask, version, byte and parent checks. Predict
that both conditional renames fail because the file lacks Edit.
Compare two direct Write files with only Add out of the three rights
on the folder. Expect success if parent Add alone suffices.

## Mounted comparison — registration

Mount the isolated library in the development client as A writable
and B read-only. Add four synthetic controls in the same folder. Files
21–22 inherit the library role. Give 23–24 direct Write. With Add and
Edit but no Delete on the folder, predict a local refusal on 21 and
delivery for 23. With Edit and Delete but no Add on the folder, predict
a local refusal on both 22 and 24. Check the CLI and the actual masks
before each pair. Require EACCES, original names and no queued work
for refusals. Verify delivery through the journal, owner download and
both mounts after restart. Never retry a rename on an ambiguous result.

## Conditional request results

B created the isolated library with unique permissions. Only A was
assigned the new test level there. The level kept the Read defaults
and varied the three item permissions. No invitation mail or public
links were used. Each row represents two files with the same outcome.
The table reports only the three variable bits.

| Files | Rights on file | Rights on parent | Both PATCH responses |
| --- | --- | --- | --- |
| 1–2 | Edit | Edit | 403 |
| 3–4 | Edit, Add | Edit, Add | 403 |
| 5–6 | Edit, Delete | Edit, Delete | 403 |
| 7–8 | Edit, Add, Delete | Edit, Add, Delete | 200 |
| 9–10 | Direct Write | Edit, Add, Delete | 200 |
| 11–12 | Direct Write | Edit, Delete | 403 |
| 13–14 | Direct Write | Edit, Add | 200 |
| 15–16 | Direct Write | Edit | 403 |
| 17–18 | Add, Delete | Add, Delete | 403 |
| 19–20 | Direct Write | Add | 200 |

Each direct Write file had the same complete mask, including all
three bits. The other files matched the parent's full mask. Other
parent bits were constant. After changes in the SharePoint UI, Graph
sometimes still returned the previous mask. Those checks stopped or
waited without dispatch until the expected rights appeared. Before
each PATCH, A checked the item, its original bytes and the parent
again. B separately confirmed all 20 IDs, parents, expected names
and contents, including the 12 refusals. Each request used the current
ETag and included the unchanged parent.

Edit alone failed. Holding file rights fixed, all six attempts with
Add on the parent succeeded and all four without it failed. Parent
Delete and Edit were individually dispensable here. With parent Add,
the inherited files lacking either Delete or Edit still failed. These
are observed combinations in one library. They support conservative
checks for file Edit and Delete and folder Add. The service may also
depend on other permissions, grant origin, file state or policy.
These trials say nothing about renaming folders or a name-only PATCH.

## Mounted result

Both isolated mounts were ready with 26 indexed items each. The source
and destination inquiries were delayed until the mask changes were
visible. In particular, the first check on 22 still reported the
previous rights. The driver stopped before trying either rename.

| File | File rights | Parent rights | Local and remote result |
| --- | --- | --- | --- |
| 21 | Edit, Add | Edit, Add | EACCES, no new work |
| 23 | Direct Write | Edit, Add | Applied and confirmed |
| 22 | Edit, Delete | Edit, Delete | EACCES, no new work |
| 24 | Direct Write | Edit, Delete | EACCES, no new work |

The CLI reported missing file Delete for 21 and missing folder Add
for 22 and 24. It left 23 unverified. Only 23 entered the mutation
journal. It had an applied receipt and zero recorded failures.
The local metadata index initially retained the old name after
acknowledgement. Both indexes caught up before the second pair.
B independently downloaded all four files after both pairs. The
original IDs, parent and bytes matched, with only 23 renamed.
After restarting the isolated daemon, both mounts and their indexes
matched all four outcomes and the journal still held one applied
mutation. Both mounts stopped cleanly.

The dedicated role was returned to the permissions of Read. A
subsequent read confirmed the parent lacked all three tested bits.
The private test library, synthetic files and their direct test
assignments remain available. No existing site role was modified.

## Current folder identity, 25 December 2026

Use the [team library controls](microsoft-recovery-rights-2026-12-24.md#team-library-result)
on two simultaneous isolated mounts. A is read-only and B writable.
For each connection compare the current folder with both marker files
by item access inquiry. Predict the same folder comparison value for
both files and the root within a connection. Expect distinct values
between connections, including after a private service restart. Confirm
the CLI accepts the current folder, identifies the read-only restriction
for A and leaves the rename unverified for B. Check the journal before
and after. No changes to files or grants. Do not record comparison
values, item IDs or raw replies.

### Current folder result

On both starts of the isolated service, each connection reported the
same folder identity for the root and the parent of both files. The
four connection instances produced four different comparison values.
All eight CLI checks matched the prediction. A reported a read-only
mount. B recognised the current folder and left the rename unverified.
The journal retained one uploaded operation. Both shutdowns detached
both mounts. Temporary storage used Btrfs. No file or grant was changed.

Before the change the synthetic CLI accepted a different parent under
the same path. The Files tests also failed for a different parent, a
parent change during the second file inquiry and missing identity
information. The updated clients rejected mismatched observations.
The service suite passed 51 OneDrive scope tests, the CLI passed all 13
move inquiry tests and the system Python ran all 68 extension tests
with Nautilus introspection. These are simulated changes. The live
comparison used stable folders. Neither observation authorises a rename.

## Partial outage during rename, 25 December 2026

Use a private kernel mount with an in-memory Business provider.
Return Unavailable only for the source metadata lookup on a rename
within one folder. The parent still reports no Add right. Expect the
previous service to stage the rename without consulting the parent.
Require a local permission error, both lookups in order, unchanged
file bytes and no pending work. Compare a missing source mask and a
fully unavailable provider. The latter must still allow offline staging.

Repeat with a source that never replies before the metadata deadline.
Expect the same folder denial once the source times out.

### Partial outage result

The pre-fix mount accepted the rename when the source returned
Unavailable. On both runs of the revised service the application saw
PermissionError with a missing mask, a temporary source failure and a
source timeout. Each case queried the file and then the parent. The
original path still returned the expected bytes and the journal had
no upload, working file or namespace change. A throttling response
still defers this same-folder check to dispatch.

In two separate controls with both rights inquiries unavailable and
the mutation worker held, the application saw the new name, the journal
held one mutation and the provider still had the old name. The mounted
retention and offline creation controls also passed. All six runs used
private Linux mount and network namespaces on Btrfs. No live outage or
new Microsoft permission was demonstrated.
