# Binding SharePoint rights to the selected list, 25 December 2026

## Question and prediction

Can the expanded list entry contradict its drive item despite matching
local item number and leaf name? In synthetic replies vary the tenant,
list, site, web, local item number and unique item ID independently.
Expect the previous decoder to accept each contradiction. Require
the revised decoder to reject them before reporting rights.

Compare the existing and revised queries on two simultaneous read-only
Business mounts. Use the same four synthetic folders under the owner's
grant and the recipient's shortcut. Predict the owner has Add, Edit
and Delete on all four. Expect the recipient to have all three on the
first and fourth, none on the second and third. Check scope, role and
mount policy. Do not retain response bodies or identifiers. A matching
result alone cannot prove optional fields were present. Do not change
files, grants or journals. Stop on any unexpected mount or selection.

## Presence control

The first two arms agreed on all eight inquiries. To distinguish an
omitted expansion from a match, repeat with a temporary local build
that refuses masks unless both representations contain all six identifiers.
Expect the same eight results if Graph supplies all six. If the check
fails, record the missing evidence without printing identifiers.
This stricter presence condition is for the comparison only.

With the presence control running, check the last replacement from
the [group trial](microsoft-group-revision-2026-12-25.md) through
both accounts. Expect the same item and revision as the delivered
upload and positive Edit and Delete under both accounts.

## Results

The decoder test first failed on a contradictory list ID with matching
number, drive, name and tenant. The revised Business request selects
`sharepointIds` on the expanded list item in the same request. The
decoder rejects a mismatched local item number or an expanded tenant,
site, web, list or unique item ID that cannot be matched to the drive
item. GUID letter case does not change the comparison. A missing
expansion supplies no additional evidence.

All three read-only runs produced the following results. Each used a
private daemon, two simultaneously mounted accounts and Btrfs temporary
storage. The first run waited for indexing before making inquiries.

| Folder | Owner | Recipient through shortcut |
| --- | --- | --- |
| First | Owner, all three bits | Write, all three bits |
| Second | Owner, all three bits | Unknown, no bits |
| Third | Owner, all three bits | Unknown, no bits |
| Fourth | Owner, all three bits | Write, all three bits |

The bits are Add, Edit and Delete. The presence control verified all
six identifiers in both representations for all eight folder inquiries.
Both file inquiries with the control also matched the last delivered
item ID and revision and showed Edit and Delete. The control was
removed after the test. Both mounts detached after each run. The two
separate upload journals retained 29 and 19 entries. No provider
mutation was attempted.

These observations apply to the selected Business folders and file.
They do not resolve missing masks at library roots, prove that all
tenants supply the identifiers or establish permission to complete
a particular operation.

The simulated service test `sharepoint_item_rights_veto_confirmation_and_rechecked_delete`
rechecked a previously eligible deletion against a positive mask from
another list and a matching entry without Delete. Neither reached the
test deletion provider. All 51 OneDrive scope tests and 153 adapter
tests passed. The deletion check used no live provider.

## Missing mask and conflicting identity

In the simulated deletion recheck, remove only the mask from the
conflicting entry. Predict that the previous adapter treats this as
missing information and allows dispatch to the test deletion provider.
Require refusal with or without the mask. Separately vary the local
number, filename and expanded IDs without a mask. A missing expansion
or a consistent entry without a mask should still yield unknown rights.

### Read-only control after changing the decoder

Use a fresh private profile for both Business accounts and repeat
the eight folder inquiries above. Also check each personal work
drive root and the linked named folder and file used in the pin
trial. Expect no list mask at either drive root, the previous eight
role and mask combinations, and unchanged route and file bytes.
No live deletion, sharing change or upload is part of this check.

### Missing mask result

Before the change the adapter accepted a mismatched item number
without a mask and the simulated service deletion reached the test
provider on a mismatched list without a mask. After the change neither
mismatched list response reached that provider. A matching entry
without Delete still stopped dispatch. A consistent entry without
a mask still yielded unknown rights. All 153 adapter, 51 OneDrive
scope and 28 enabled mutation tests passed. One mutation test was
ignored.

Both Business mounts were read-only and all eight feeds were ready.
All eight inquiries reproduced the table above. Both work drive
roots returned no mask. The recipient's linked folder and file had
the expected shortcut route and the 47 bytes matched the reference.
Both mounts detached. The inconsistent response was simulated and
no real deletion was attempted.

## Loss of a previously reported Delete bit

Simulate an unchanged file, direct Write role and unchanged list
identity between inquiry and dispatch. Remove the entire mask on
the second read. Expect the previous service to dispatch to the
test provider. Require refusal when a previously observed Delete
bit can no longer be verified. Retain a positive control with an
unchanged mask and existing coverage for files with no mask on
either read. Test the selection binding through the clients. Use
read-only live inquiries for the two work accounts, with a writable
folder and a view-only folder for the recipient. Predict a bound
target for the owner and for the recipient where Delete is reported,
and no target for the restricted file. Never dispatch a live deletion.

### Delete recheck result

The first simulated dispatch reached the test deletion provider when
the previously positive mask disappeared. Files also accepted an
unbound selection with a reported Delete bit. The revised service
requires Delete again for such a selection. The simulated missing mask,
both mismatched list responses and an explicit denial stopped before
dispatch. The unchanged mask reached the test provider exactly once
with the selected version. The CLI socket fixture checked one selection
with the requirement and one without. Files and the Rust clients
refused inconsistent bindings. The GTK confirmation callback sent the
requirement to the test socket for the unchanged selection.

The two read-only Business mounts had eight ready feeds. For four
existing synthetic files the owner saw Delete four times. The recipient
saw it on the first and fourth files. All six positive responses carried
the recheck requirement and the current connection ID. Both negative
responses withheld the target. Each file had identical bytes in both
views. Both mounts detached. No live deletion was attempted. Loss of
the mask was simulated, and the live observations do not establish that
a deletion would succeed.
