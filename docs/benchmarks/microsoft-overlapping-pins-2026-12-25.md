# Two read-only Business profiles across a metadata upgrade

## Question and prediction

Use isolated fresh state with two existing delegated read-only test
connections. Do not touch the installed state, upload a file or change
a grant. Start the previous development daemon (metadata 8), wait for
both feeds to settle and verify B's named nested shortcut, marker and
library. Expect one 47-byte marker. Keep it directly and require one
79-byte block. Record local comparisons of both accounts' complete
cursors, indexed nodes, pins and protected rows with the service stopped.

Upgrade offline inside a network namespace with only loopback using
the current development daemon (metadata 9). Expect the same records
and marker, with no fetch. Restore connectivity. Keep the enclosing
folder too, expect two owners of one block and release the newer pin.
Repeat with folder first. Restart offline with the folder pin alone,
verify the same bytes and check that a different uncached file cannot
be read. Confirm both accounts recover online, release only this
trial's pins and verify both mounts detach. Stop on a wrong identity,
unexpected folder contents or unverified mount. Keep comparisons local.
A filtered live root is not a denied one.

## Results

The two development daemons reported journal schema 21 and metadata
schemas 8 and 9 respectively. Both used the same fresh isolated state,
private socket and read-only mounts. Temporary storage used Btrfs.
The old daemon reached ready on all three feeds for A and five for B.
B's shared folder matched the known shortcut and library. Its only
file matched the 47 reference bytes. The direct pin protected one
79-byte block including checksum.

The first offline startup migrated both indexes. The first mount
check expected the host filesystem type and stopped before the read.
The network namespace reported `fuse` instead of `fuse.cirrove`.
After shutdown both indexes passed SQLite integrity checks. The
following comparisons matched the stopped baseline. They were checked
again after reopening offline, with the correct mount type for the
namespace, exact account sources and read-only flags.

| Compared values | A | B |
| --- | ---: | ---: |
| Completed feed scopes and cursors | 3 | 5 |
| Indexed node IDs, scopes and bodies | 132 | 139 |
| Pin records including creation time and reservation | 0 | 1 |
| Protected block ownership rows | 0 | 1 |

On reconnect, keeping the folder produced two owners of the same block.
Releasing the folder retained the direct file pin. Keeping the folder
again and removing the direct pin left the folder pin. Adding and then
releasing a new file pin also retained the folder pin. Each active pin
reported one block and 79 bytes reserved and resident.

Both offline checks (direct pin alone, then folder alone) returned the
47 reference bytes with zero content GETs before the negative control.
The unpinned 24-byte file in B's drive was listed but could not be read.
Only loopback was present. Both accounts reconnected with all eight
feeds ready. After the last unpin and shutdown both databases had
zero pins, zero ownership rows and successful integrity checks.
Both mounts detached. There was no provider mutation or installed
upgrade. The linked library had a working feed. Root denial and
forced eviction are covered only by the [synthetic test](microsoft-folder-only-2026-12-24.md#overlapping-pin-result).

## Package boundary

The package-switch parser accepted the development daemon's state-free
format declaration and rejected the installed daemon's 21/8 declaration
against the 21/9 source policy. An isolated package-switch fixture also
refused a schema 8 target before the first simulated service stop or
removal. The executable test now compares both reported schema numbers
against the installer policy. These checks do not test a package-manager
downgrade or authorize opening an upgraded profile with older binaries.

## Startup diagnostic comparison

Before running, compare the pre-migration daemon on a detached copy
of the recipient's version 9 index with the revised daemon on another
copy marked version 10 for this test only. Run offline with separate
state and sockets. Expect the older build to report a generic startup
failure and the revised build to identify a newer index and recommend
preserving data. Both should leave the main database byte-identical
and the account unmounted with no feeds. This checks refusal and
diagnostic behavior only.

Both arms ran once in a private network and mount namespace on btrfs.
The earlier daemon reported `account_start_failed` on version 9.
The revised daemon reported `newer_metadata_schema` on synthetic
version 10 and its diagnostic report advised keeping local data.
Both accounts stayed unmounted with no feeds and each main database
matched its own pre-launch bytes after shutdown. The journal reader
was excluded from the command search path. Both binaries were
development builds. This comparison does not cover a released
downgrade or a real future schema.
