# Direct pin revision on a Business shortcut, 25 December 2026

Use the four isolated mounts from the location comparison. Verify
identities, private Btrfs storage, empty pin lists, no pending changes
and the linked destination. A exclusively creates one fresh 46-byte
file in the shared folder. B pins the file through the read-only
shortcut. Verify ID, version, original bytes and the 78 stored bytes
including checksum. A replaces it with 46 distinct bytes in place.
Confirm the owner's version and the other writable view independently.

Before reading the replacement through B's pinned view, wait for that
index to reach the new version. Expect the path and pin summary to
show zero current bytes while the old protected key remains. Read
the new version normally and compare cache residency with protected
bytes. Expect an ordinary read to cache the new bytes without changing
the pin reservation. Repeat the explicit pin, check protection of the
new key and compare both accounts after an online restart. Predict no
content GET on the restarted pinned reader. Unpin only this synthetic
file and verify the reservation is released. No permission changes,
deletions or retries of uncertain writes. Stop on identity mismatch.

## Initial result

The initial 46 bytes occupied 78 stored bytes. The replacement kept
its ID and changed version. Before opening the new file through B's
pinned connection, both reported byte counts fell to zero. The old
protected key and 78-byte reservation stayed in place. Opening the
replacement raised the path count to 46, but the summary still
reported zero protected current bytes. The two values answer different
questions. The ordinary read left the old protected key unchanged.

Repeating the pin changed the protected key and restored 78 stored
bytes. B's restarted service reported zero content GETs before and
after reading the replacement. Both accounts verified the replacement.
The service was online. The synthetic pin was released and all four
test mounts detached. The cloud file remains in the test tenant.

## File manager follow-up registration

The original Files and Dolphin badge logic marked a fully cached
replacement as kept even if only the previous revision was protected.
Repeat the procedure on a second new file with the revised service.
Compare the CLI and the Files extension's badge and description logic
against actual path replies. Expect temporary cache status after the
ordinary read and full protection only after the explicit pin. Check
the same reply after online restart. Use the same stop conditions.

## File manager follow-up result

The second file kept the same ID across a 46-byte replacement.
The independent recipient and owner views verified the new bytes
before opening the updated file in the pinned view. The CLI and
Files extension logic agreed on the following observations.

| Stage | Path bytes | Stored bytes for the pin | Files badge |
| --- | ---: | ---: | --- |
| First pin | 46 | 78 | Kept |
| Replacement indexed | 0 | 0 | Synchronising |
| Ordinary read | 46 | 0 | None, temporarily cached |
| Explicit repeat pin | 46 | 78 | Kept |
| Online restart | 46 | 78 | Kept |

The CLI warned that the ordinary read was temporary. The protected
key changed only after the explicit repeat pin. The pinned reader
reported two content GETs after the ordinary read and still two after
the repeat pin. After restart it reported zero before and after the
read. All four views agreed on the bytes. B released the test pin.
The original reservation and protected key were gone. Both test files
remain in the tenant and the four test mounts detached.

The Files extension's badge and description functions were called
directly with live service replies outside the file manager. Dolphin
was tested with synthetic replies. Before the fix both extensions
returned the kept emblem for the temporary case. The service test
also lacked the new field. All 36 pinning tests, 69 Files extension
tests and both Dolphin test executables passed after the change.
A synchronising emblem alone does not establish an active download.
Neither live run involved a denied drive root or a disconnected service.

### File manager follow-up

With a synthetic reply for a directly pinned file whose current bytes
are only cached, both menu tests initially found just the stop action.
Files and Dolphin now also offer **Keep current version offline**.
The tests exercise both choices and check the selected mount, path
and request verb. All 70 Files tests and both Dolphin test executables
passed. This follow-up did not exercise an installed desktop session.
