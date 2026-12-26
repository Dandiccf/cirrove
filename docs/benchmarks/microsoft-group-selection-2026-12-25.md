# OneDrive group follow-up on 25 December 2026

## Question and prediction

Can the Files group inquiry remain bound to the initial selection when
two Business accounts see the same synthetic items through different
routes? Use the isolated read-only pair. A owns the folder and B
uses a shortcut. Use the two files from the pin revision test and their
parent folders. No cloud writes or permission changes.

For each account and each of the four paths, ask for direct access,
then request groups with the same connection, mount and comparison
value. Predict a matching echo and comparison value, even if the group
role is unknown. Then use the other file or folder comparison value on
the same mount. Predict refusal for all eight substitutions. Also try
the other account's value for the same object with the correct local
connection. Predict eight refusals. Check that the normal inquiry still
works after refusal. Record counts only. This does not measure latency,
prove group membership or establish permission to write.

## Fixture correction

The first run stopped at the local existence check for the second
file after six initial inquiries. Both pin trials had created a file
in the same folder, each using its own run identifier. The corrected
run uses the two original files as siblings. The folder pair is their
parent and the other writable sibling from the rights comparison.
No files were moved or created. Swapping the two files now keeps the
parent constant as well.

## Results

The corrected run used two simultaneous read-only Business mounts on
btrfs with private TMPDIR and SQLITE_TMPDIR. Both accounts were ready
before and after the checks. The test sent Files-style requests directly
to the development service socket.

| Inquiry | Expected outcome | Observed |
| --- | --- | --- |
| Direct | Selection value returned | 8/8 |
| Group with matching selection | Matching reply and group role field | 8/8 |
| Other sibling on this account | Refusal without group result or target | 8/8 |
| Same object through the other account | Refusal without group result or target | 8/8 |
| Original group inquiry after refusals | Matching reply and group role field | 8/8 |

The service returns a generic refusal. The live result alone cannot
identify the stage of the refusal. A loopback test changed the item,
version, drive and shortcut route separately and checked the local
comparison error before the next expected permission request. The
subsequent matching request completed. The Files tests checked a
changed response identity, missing and malformed identities, a restart
and a missing request echo. Before the fix the service lacked the
comparison value and Files sent only the connection binding.

Both mounts detached. No installed GUI session was exercised. The test
does not show that a group role predicts a particular write operation.
