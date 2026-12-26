# Source recheck on two Business connections, 25 December 2026

Use matching 0.5.1 development binaries, private D-Bus, Secret Service,
state and btrfs temporary storage. Connect A and B read-only in the test
tenant. Compare independent markers, then an existing shared file and
its current parent on each mount. Expect distinct primary identities
and the same resolved file, with matching source revision on repeat
within each connection and separate account rights. Verify source,
folder, source again with the same connection. Never interpret a local
read-only refusal as a provider decision. Stop for unexpected accounts,
unconfirmed paths or a changed revision. No writes or grant changes.

## Eight-file read-only comparison

The two primary drives and accounts differed. Their 24-byte markers
differed under concurrent reads. For all eight [boundary
files](microsoft-conditional-content-2026-12-24.md#boundary-results) the
mounted bytes matched across accounts. The folder and file resolved to
A's collection. All 16 source, folder, source sequences preserved the
connection, shortcut route, reported roles, item rights and revision.
Both mounts were read-only. The first CLI comparison withheld permanent
deletion. The remaining comparisons used the local item-access protocol.

A reported Owner and parent Add throughout. B lacked parent Add in all
eight cases. B had Edit and Delete on both direct Write files, both group
Write files and both named edit link files. The latter four reported
direct Read. Both 47-byte controls lacked Edit and Delete. The six other
files matched by item ID and version across accounts. The two controls
withheld the checked target for B, so the comparisons establish only
matching bytes and collection for those controls. No inheritance marker
was reported. These observations do not explain the earlier failed saves.

## Change between inquiries

Connect a separate private writable profile for A. Create one exclusive
synthetic text file under the shared control folder. Verify delivery through
both read-only mounts and obtain B's initial source and folder replies.
Replace only this new file through A's writable mount with different
equal-length bytes. Require A's fresh version on the same ID and exact
updated bytes on both read-only mounts. Predict that B's comparison value
changes on the same route even without a deletion target. Reject stale
or ambiguous observations. Do not retry an uncertain write. Leave the
new file in the test tenant.

### Live change result

A created one new 34-byte file. Both independent read-only mounts returned
the exact baseline before B's source and folder checks. A then made one
equal-length replacement via the separate writable mount. Both readers
returned the second byte sequence. A retained the item ID and reported
a new version. B retained the same connection and shortcut route. Its
comparison value changed, then matched on the next inquiry. Both B replies
withheld the checked deletion target. The last reported mask had no Add,
Edit or Delete. All three mounts reported ready feeds and zero stuck,
failed or unconfirmed changes. No grant changed. The new file remains
in the test folder. This uses the daemon's inquiry protocol with an
intentional gap, not a timed race inside a single CLI invocation.

### Restart check

After clean shutdown of the isolated writer and readers, restart only
the read-only pair. Expect exact replacement bytes through both mounts,
unchanged account restrictions and stable revisions within the new
connections. Do not compare revision hashes across daemon lifetimes.

### Restart result

Both test services exited successfully and all three temporary mounts
detached. After restarting the read-only pair, both readers returned
the exact 34 replacement bytes. Each source revision matched its own
repeat. The CLI with group lookup and the current folder as destination
reported Edit and Delete on A's file and Add on A's folder. B had none
of those three rights. Both CLI reports identified a read-only mount
and withheld permanent deletion. The test did not require a change
to the installed daemon.

The two services used the same development binaries on Linux with
private btrfs temporary storage. CLI SHA-256
`5d1d4a6cd5dad3e401a5214bb8d5e10b527f1ec98d85b7b53ea62afb4c82742a`,
daemon SHA-256
`602d197bb3a34136c541b7af3ff70169e22d0cf1540a9cb736b2b3df7aa35fc8`.
