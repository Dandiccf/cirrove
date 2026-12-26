# Refresh through a nested folder shortcut, 25 December 2026

Repeat B's direct read-only root and marker checks on the named nested
SharePoint folder after the earlier grant has settled. Expect empty
successful root listings rather than refusals. Stop if private content
appears. Use the existing test owner and recipient with separate state,
keyrings, sockets and btrfs temporary storage. A connects directly to
the known library, B uses the existing read-only shortcut. Verify the
old marker and identity before changing anything.

After B opens the directory, A creates one new exclusive synthetic file
and then replaces only that new file with different equal-length bytes
after delivery is independently confirmed. Expect B's foreground
directory and read to converge without a remount. Check B's pin and
a restart if successful. Allow 120 seconds per phase. On staleness
compare an explicit foreground listing and a restart separately.
Do not retry ambiguous writes. Recycle only the new file after verifying
its identity and both copies, so the existing single-marker fixture
remains usable. No change to grants, original marker or private siblings.

## Result

B's root metadata and both children requests returned HTTP 200. Both
children lists were empty. Root delta contained only the root. The private
sibling and the intermediate folder's children returned 404. Enumeration
of the granted folder by ID returned the single expected marker and the
download matched exactly. A first local check stopped before enumeration
because the fixture's site name was missing from the test directory.
The results above are from the complete read-only repeat.

With both isolated services running, the owner and recipient read the
same original marker. The owner's target matched the registered library
and marker. The recipient resolved through the registered alias to that
library. After an exclusive create, B first saw an absent file and then
read the exact 38 bytes at 6.32 s. After replacement B first read the
previous bytes and then the exact new 38 bytes at 6.31 s. These are
single observations from foreground polling about every three seconds
after local close. They do not measure background refresh latency.
The owner journal recorded two uploaded entries. The item stayed the
same and its version changed.

B pinned the new file through the shortcut. After restarting only the
read-only test service, the pin matched the library and item with all
70 cache bytes held. Both mounted reads matched the replacement. This
restart was online. After unpinning and rechecking the version and
contents, A requested ordinary recycle of the new file. The owner
reported a cloud removal for that name, both listings lost the file
and the original marker still matched on both sides.

This confirms foreground refresh through a filtered root in this trial.
Neither root listing was refused, so the denied-root criterion stays open.
