# OneDrive checkout before replacement — 24 December 2026

## Registration

In the isolated Business tenant, A creates one unique text file in
the existing shared writable control folder 4. Check the original ID,
parent, name and bytes on both sides. A checks out only this control.
Compare publication, holder match and Edit for A and B before, during
and after checkout. Predict both see Edit and the checkout while only
A matches the holder. A checks the unchanged file back in after the
trial. Use no other files, no notifications and no automatic retries.

If B can see the checkout, compare opening for write without changing
bytes over the recipient mount. Predict the old client admits a writable
handle and the revised client refuses before staging. Require successful
read-back, no uploads or mutations and a successful writable open after
check-in. A matching holder must still satisfy Edit. A missing publication
does not establish a checkout. Do not treat this as retention coverage.

## Initial observation and revised prediction

Both users saw Published with Edit and the original bytes. Checkout
returned 204. A then saw checkout with a matching holder. In two fresh
inquiries B saw Published *with A as checkout holder*, Edit and the
original bytes. The initial prediction of identical levels failed.
Before the mounted trial, predict a generic inquiry failure and EIO on
B's writable open in the original build. Require a specific replacement
hold, withheld permanent deletion and EACCES in the revised build.
Keep original contents unchanged. Recheck publication after check-in.

## Mounted result

After both isolated mounts finished indexing, A's read-only inquiry
matched the checkout. B's inquiry failed without a checkout diagnosis.
Opening the linked file for write without truncation returned EIO.
Both mounts read the original 26 bytes. The journal was empty.

With the revised daemon and CLI on the same isolated profiles, both
mounts still resolved the same item, name and parent and read the
original bytes. A's checkout matched but the mount remained read-only.
B saw a checkout hold for replacement, rename or move and recycling.
Neither side could offer permanent deletion. B's writable open returned
EACCES. No upload or namespace change entered the journal.

A checked the unchanged control back in with a separate Graph client
(204). Both mounted inquiries now showed Published and B could open
the file for writing. The handle was closed without writing. Both
journal tables remained empty. Independent Graph checks on both sides
verified Published, no holder, Edit and exact original bytes. Both
isolated mounts stopped cleanly.

The levels differed during a known checkout. The recipient's published
version carried a directory user in checkedOutBy. This is a reason to
hold a write even when the Edit bit is present. It cannot verify the
recipient as checkout owner. One item in one Business tenant does not
establish how often other libraries return this combination. Upload
recovery during checkout, actual rename, recycling and retention policy
were not exercised in this live comparison.

## Late checkout registration

A creates a different unique text control in writable folder 4. Both
accounts must see the same ID, location and original bytes. B opens it
for editing on the linked mount and holds the handle. Only then does A
check it out. Verify the checkout from B before writing synthetic bytes
to the existing handle. Predict a local save followed by a checkout
failure at begin with zero bytes acknowledged. Check A's original bytes
and version independently. Export by operation ID before and after a
clean isolated daemon restart. Expect no automatic retry. If the only
job is this failed replacement, request one explicit retry while held
and expect another refusal with the same export. After check-in compare
the remote version with the original. Predict a conflict if check-in
changed the version, otherwise a successful conditional replacement
on one explicit retry. Never retry a conflict. Confirm exact contents
and the final status independently. No other document is in scope.

## Late checkout result

Both mounts read the original 26 bytes. B opened the linked file for
editing. A checked it out (204) without changing its version. B saw a
checkout hold before writing 51 bytes to the open handle. The local
close succeeded. The journal recorded a checkout failure at begin,
zero acknowledged bytes and one failed attempt. A's direct lookup
confirmed the original ID, version, name, location and bytes.

A first restart observation stopped while indexing. Once both mounts
were ready the same operation still had one failure. One explicit retry
while held returned to the same checkout failure at begin with zero
acknowledged bytes. The counter rose to three. It counts verification
transitions too, so it is not a count of network writes. A again saw
the unchanged original. Check-in returned 204 and changed the version
without changing the original bytes. B independently confirmed this
before retrying once after release. The save became a conflict with
zero acknowledged bytes. A confirmed the original contents and the
changed version. B still read the edit locally. The initial export,
restart export and exports after each explicit retry all matched the
same 51 bytes under the same operation ID. No conflict was retried.

## Late checkout copy registration

With only that conflict present and all four exports verified, request
Keep both once. Predict one resolved save and one uploaded sibling
with a new ID in the same folder. Require both mounts to read both
versions by distinct IDs and exact bytes after restart. A separate
owner check must show both objects. No overwrites or deletions.

## Late checkout copy result

The single conflict was resolved and one copy uploaded. The first
immediate index observation could not find the new item on A. After
a clean restart and completed indexing, A and B saw both objects with
distinct IDs in the original folder. Each mounted original matched
26 bytes and each copy matched the 51-byte edit. A separate owner
download by both IDs confirmed the names, parent, bytes and Published
state without a holder. Both mounts stopped cleanly.

## In-flight checkout registration

Use two new controls in folder 4, each with a separate private journal,
Cirrove transfer worker and OneDrive adapter. Use a memory-only test
vault and a timing wrapper that pauses at the first upload part on
one file and at the deferred commit on the other. The owner creates
each control. The recipient begins a 327681-byte replacement, one byte
above the direct linked-file limit. Only after reaching the intended
pause, the owner checks the item out. Resume that same call once.
Predict a checkout failure at range with zero acknowledged bytes or at
commit with all 327681 acknowledged, respectively. Neither should
change the visible original. Reopen the journal and compare the exact
export. Independently check owner-visible contents, version, checkout
and final check-in. No retry or session replay. If the provider refuses
session creation or checkout, record that boundary separately. The
in-memory checkpoint cannot test process-level keyring recovery.

## In-flight checkout result

The initial range harness stopped on a relative journal path before
creating a journal or starting a transfer. Both runs used absolute
private paths after this correction. The wrapper paused the real worker
at the registered adapter calls and forwarded each call once. A saw
the original version and bytes immediately before each checkout. Both
checkouts returned 204 without changing that version.

| Pause | Journal state | Stage | Reason | Bytes acknowledged | Exact export after reopen |
| --- | --- | --- | --- | ---: | ---: |
| Before the first part | Failed | Range | Checkout | 0 | 327681 |
| Before deferred commit | Failed | Commit | Checkout | 327681 | 327681 |

In each case A independently read the unchanged original by ID with
the checkout still present. Both check-ins returned 204. A then confirmed
the expected file, parent, original bytes and Published state with a
changed version and no holder. The second session acknowledged all
bytes without replacing the visible file. The two exports also passed
a separate byte comparison against their respective source payloads.

These two runs exercised the live adapter and journal with a timing
wrapper and in-memory vault. They did not restart a desktop keyring,
resume the online sessions or measure how long Microsoft retains
uncommitted parts. The separate mounted case above tested a restart
before any part was sent. The [automated transfer scenario](../../crates/cirrove-service/tests/transfers.rs)
covers a held retry and a changed version at commit using a fixture.

## Worker process restart registration

Create two more unique files under folder 4. In a private D-Bus
session with an isolated home and Secret Service, B stages a 5243393
byte replacement of each. Use Cirrove's DesktopVault, upload journal,
transfer worker and OneDrive adapter. A timing wrapper exits the
worker process immediately before the second part, after the first
5242880 bytes have been acknowledged and the checkpoint persisted.
Keep Secret Service running. Require a fresh authenticated process,
the same journal ID and a verification state. Observe session inspection,
the next requested offset and commit separately. Do not start a second
session on resume.

Predict the clear control inspects the saved session and finishes
with just 513 remaining bytes and one commit. On the other file A
checks out the original during the interruption. Predict B inspects
the session but encounters a checkout hold before sending the tail.
Verify a full export after reopening, no automatic retry, original
bytes on A, and a conflict if check-in changed the version before
one explicit retry. Independently download by ID. Stop on unexpected
identity, contents or broader changes. This tests worker process
restart, not a desktop reboot or Secret Service restart.

## Worker process restart result

Both workers exited with the planned status 73 after the first part
was accepted and before forwarding the 513-byte tail. Each journal
recorded Uploading, 5242880 acknowledged bytes and a checkpoint
reference. A confirmed original bytes and version on both controls.
The new processes authenticated B again and opened the same private
journals using the still-running isolated Secret Service. Both saw
VerifyRequired, the same operation ID and a saved checkpoint. Inspection
of each live session returned offset 5242880 and length 513. The timing
wrapper refused a fresh begin on restart and only allowed the requested
tail through to the adapter.

| Observation | Clear control | Checkout during interruption |
| --- | --- | --- |
| First result after restart | Uploaded | Failed at range, checkout |
| Acknowledged bytes | 5243393 | 5242880 |
| Commit calls | 1 | 0 |
| Owner download | Exact replacement | Exact original |

On the clear control the returned receipt matched the original ID,
parent, name and new size. A separately verified the replacement by
ID and byte comparison with the full source. The version changed.

On the other file A checked out the original (204) between processes.
B's adapter refused the tail, the worker returned no further work
and the reopened journal exported the full edit. A still saw the
original bytes and original version. Check-in returned 204 and changed
the version. One explicit retry in another process inspected the
session and reconciled the remote item. It returned Conflict without
a new begin, another part or a commit. No automatic retry followed.
A confirmed the original bytes with the new version and no checkout.
Both exports matched all 5243393 bytes independently.

This covers a process exit with a live keyring, fresh authentication
and a private transfer harness. It does not cover a reboot, keyring
loss or an expired credential. The first run's receipt and independent
download establish completion. A stored byte count alone cannot.
