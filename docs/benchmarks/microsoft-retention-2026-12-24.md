# OneDrive retention response checks, 24 December 2026

## Available controls

The isolated tenant's license list showed Business Basic EEA without
Teams. The signed-in administrator saw loaded, empty lists for retention
labels, label policies and retention policies in Microsoft Purview.
This describes what was visible to that role. The [Microsoft licensing
guide](https://learn.microsoft.com/en-us/office365/servicedescriptions/microsoft-365-service-descriptions/microsoft-365-tenantlevel-services-licensing-guidance/microsoft-purview-service-description#licensing-for-retention-labels)
distinguishes label creation from publishing to a location. Business
Basic is not listed for creation. No trial, license change, new policy
or label assignment was made.

## Registration

Read the two restart controls and their shared parent using A and B
independently. Verify identities, file IDs, names, locations and bytes.
Compare the wire response shape with the Cirrove adapter for each
resource. Expect HTTP 200 with only a matching resource context and
four unknown policy flags. No new permissions or cloud changes.
Record only categories. This cannot prove enforcement of a real label.

## Read-only result

Both accounts matched the expected tenant, user, owning drive and
parent. Both files matched by ID, name, location and downloaded bytes
for each user. Each user read the label endpoint independently of the
adapter for both files and the folder. All six responses were HTTP 200
with just the matching resource context. The development adapter
reported unknown for deletion, content update, metadata update and
record lock in all six cases. Neither user changed cloud data.

These are two views of three resources. They establish the response
shape under the delegated read grant. They do not establish that no
policy applies, that a write will succeed or that Cirrove recognises
an enforced restriction on a labelled file.

## Synthetic regression

Before the fix, fixtures could supply settings for a different drive
or item and still get a policy result or a deletion prompt. Replacement
and mutation checks failed to report the unavailable policy. The
adapter now checks any supplied context even with populated settings.
A separate service test changes the returned item after confirmation.
The second check stops dispatch before a permanent delete request.
No live file was deleted for these checks.

## Mounted admission on 25 December 2026

Can an explicit item restriction stop a local operation before the worker
runs? Compare the same synthetic FUSE tests before and after the admission
change. Allow item rights or omit the mask. Vary only the relevant policy
field. Expect the original mount to accept a forbidden operation and the
changed mount to return EACCES with both files intact, no working copy
and empty upload and mutation queues. A read should need no policy lookup.
This cannot establish how a live labelled item behaves.

All three original cases failed at the first prohibited action (open
for update, rename, unlink). After the change all three passed, including
truncate, write-open and both sides of replacement. The selected item
had no rights mask. Reads made no retention request. After each case,
opening the target for editing succeeded both with only metadata and
deletion blocked and with the policy service unavailable.

Reproduce with a kernel FUSE device and a disk-backed temporary directory.

```sh
cargo test --locked -p cirrove-service --test writable_session real_onedrive_retention -- --ignored --test-threads=1
```
