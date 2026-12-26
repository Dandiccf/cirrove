# Individual OneDrive access withdrawal, 24 December 2026

Can two users of the isolated Microsoft 365 test tenant distinguish
an offline cached copy from continuing access after withdrawal of a
single file grant? Use the existing linked folder and control. Add
two distinct nonempty synthetic files with individual permissions.
Require a read-only recipient mount without previews or automatic
pinning. Record each item ID against the owner's baseline privately.
Keep all other grants and the control intact. Only change the new
files. Stop if the browser proposes changing the parent grant, if
the independent recipient can still read a withdrawn item, or if
any control or identity changes.

Expect the opened file to read offline before withdrawal, the unopened
file to have no resident bytes, and the control to remain available.
During network isolation withdraw access to just the opened file.
Verify loss of access independently as the recipient, then reconnect.
Check listings, resident bytes and role inquiries before opening again.
Repeat after restart and then withdraw the unopened file separately.
Expect the refreshed recipient listing to omit each withdrawn file and
the owner to retain both originals. Do not equate inaccessible paths with
physical cache erasure. No pending edit can be tested on a read-only
connection. Record that limitation separately.

## Two read-only trials

The owner added two distinct text files to the existing shared folder
and assigned the recipient Can edit on each file separately. The folder
grant stayed Can view. Neither file was pinned. The two Business users
ran concurrently on Hyprland with separate account state in the same
isolated service. The 0.5.1 development CLI and daemon were built together.
The private manifest records their digests, the private bus and keyring
setup and Btrfs temporary storage. The configured user, drive, root,
kernel mount and read-only flags were verified for both accounts.
The comparison used the owner's item IDs and the recipient's shortcut.

The recipient's initial explicit inquiry returned Write on each new
file and Unknown on the existing control. An independent sign-in as the
recipient checked metadata and the Graph content endpoint. For all
three files metadata returned 200 and content returned a 302 redirect.
The probe did not follow those redirects. The recipient opened only
the first new file and the control through Cirrove. The owner read all
three against the originals. The recipient's counts were checked again
after a restart in a network namespace with only loopback.

| Observation in recipient mount | Opened file | Unopened file | Control |
| --- | --- | --- | --- |
| Before withdrawal, offline | 34/34, exact | 0/39 | 25/25, exact |
| First withdrawal, reconnected and restarted | Absent | 0/39, Write | 25/25, exact |
| Offline before second withdrawal | Absent | 0/39 | 25/25, exact |
| Second withdrawal, reconnected and restarted | Absent | Absent | 25/25, exact |
| Final offline restart | Absent | Absent | 25/25, exact |

For each withdrawal the isolated daemon was offline while the owner
used Stop sharing on the single file in OneDrive. Before reconnecting,
a fresh independent recipient sign-in confirmed 404 on both the metadata
and content endpoints for each withdrawn file. The other files still
returned 200 and 302 respectively while shared. There was no change to
the parent grant. On reconnect the primary and linked feeds completed
successfully. Before fresh opens, the corresponding recipient directory
entry and indexed item were absent, path status reported a missing
remote item and the role inquiry failed. Fresh reads returned ENOENT.
The results persisted through an online restart. Fresh owner downloads
through Graph matched all three original byte sequences at the end.
The two new files remain in the owner's folder. Both mounts detached.

## Local retention and limits

The recipient's private cache still contained one block whose payload
after the 32-byte digest matched all 34 original bytes of the withdrawn
file. The control matched its own block. No such block for the unopened
file was found in the recipient cache. All three matched in the owner
cache. Losing a path after a successful refresh is distinct from erasing
a local copy. No retention duration or immediate remote wipe is implied.

The offline owner mount reported sign-in required while the recipient
reported updating or offline. Both became ready online. The result
concerns fresh opens after refresh. It does not cover already open
handles, a failed refresh, or the interval before the refresh.
Both local journals were empty. The [writable preflight](microsoft-folder-only-2026-12-24.md#writable-recipient-preflight-24-december-2026)
still requires administrator consent. The pending edit, independent
export and refused upload observations remain open.

A later [single-account comparison](microsoft-offline-status-2026-12-24.md#results-with-one-business-account)
separated network loss from keyring failure. The original two-account
run did not isolate these conditions.

A [later writable connection](microsoft-folder-only-2026-12-24.md#writable-recipient-retry-24-december-2026)
succeeded after consent. Its owner replacement retry stopped at the
retention check. This earlier trial still lacks the pending edit.

## Pending edit trial

Use one new synthetic sibling under the existing view-only folder.
Grant B direct Write only on this new item with sign-in required and
notifications off. Leave the established sibling pair untouched.
Use the same isolated tenant and the corrected 0.5.1 build. Require
A's original bytes and B's Write role. Read the file and control into
a fresh B profile and check residency. Stop the private daemon. Restart
it in a network namespace with only loopback and save distinct bytes.
Require a pending operation and matching private export while offline.

Withdraw only the direct file grant while B is isolated. Predict that B
loses remote read and write, the control remains accessible and the edit
cannot upload. Confirm the loss independently before reconnecting. If
read access remains, stop before reconnecting and check inheritance.
Check listings, residency, role, reads and recovery before and after a
private restart. Require an unchanged operation ID, equal exports and
fresh owner downloads matching the originals. Never retry this save.

### Pending edit result

Passed on Hyprland with matching development 0.5.1 binaries, private
state, Btrfs temporary storage and separate sign-ins for both accounts.
A created a 50-byte file with a direct authenticated grant to B and
no notification. The source folder retained its view-only grant.
A confirmed the expected parent, recipient Write and original download.
B's writable mount had two ready feeds. The item matched the owner's
recorded ID. The role was Write and the file went from 0/50 to 50/50
resident bytes without a pin. The separate 25-byte control matched.

After the private service stopped, a new mount in a network namespace
with only loopback reported both feeds offline. B read the original and
saved a 60-byte edit. The mount returned the edited bytes. The operation
was verifying and its private export matched. A verified both original
files again and removed only the non-inherited Write grant belonging to
B on the new item. Graph returned 204. A fresh recipient login confirmed
404 on metadata and content before reconnection. Control metadata and
content still returned 200 and 302. No other grant changed.

| Observation | After reconnection | After private restart |
| --- | --- | --- |
| Both feeds | Ready | Ready |
| Remote index entry | Absent | Absent |
| Directory entry through writable mount | Present | Present |
| Path status before open | Remote item not found | Remote item not found |
| Direct role inquiry | Refused | Refused |
| Fresh local read | 60 edited bytes | 60 edited bytes |
| Settled journal state | Conflict | Conflict |
| Export of original operation | Exact | Exact |

The first observer tried to locate the save by filename. That failed
because the remote index no longer supplied the name. The journal
still held the original operation in verification. Matching on its
recorded UUID found the same operation as a conflict after verification
settled. All three exports matched byte for byte. The journal held just
that one operation after restart. A's fresh downloads confirmed the
original 50 bytes and unchanged 25-byte control. The mounted local edit
does not indicate renewed access. No retry or discard was requested.
The mount detached and the isolated state retains the conflict.

This completes the pending edit arm alongside the two read-only trials.
It does not cover withdrawal during an active multi-range upload, loss
of Write alone or eventual delivery of a recovery copy.
