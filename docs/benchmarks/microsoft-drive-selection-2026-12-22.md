# Microsoft drive selection, 22 December 2026

**Direct library and non-default CLI selection passed.** Follow the [trial prerequisites](../onedrive-live-validation.md#before-a-trial).
This plan grants no access. Record the build, private run manifest, date,
approval scope and independent baseline before each arm.

## Question and prediction

Does the mounted root follow the selected drive through sign-in and
reauthentication? We expect the saved drive and root to match the chosen
library even when names coincide or the drive order changes. We expect
a directly connected SharePoint library to show an authorised collaborator
update independently of any shortcut in the default drive.

## Shared setup

Use one isolated Microsoft 365 test identity with a default drive A and
a readable SharePoint document library B. Prefer B visible in the drive
list so the same library can serve both arms. Independently establish
which drive is default and record both drive and root identities privately.
Use existing same-path marker files with distinct known bytes in A and B.
Use read-only Cirrove connections with separate empty mount paths and labels.
Stop on an ambiguous baseline, wrong identity, missing consent or unexpected
content. Preserve the evidence and leave the affected arm open.

## A. Selection from the list

1. Sign in without a drive ID. Require at least two distinct drives.
   Record the interface, whether names repeat and whether B was offered.
   If B is absent, use another independently verified non-default drive
   with its own marker or leave this arm open. Proceed independently to B.
2. Select the non-default entry. Compare its displayed identity where
   available, saved drive and mounted root with the private baseline.
   Compare the mounted marker byte for byte with both controls.
3. Close files and sign back into that connection. Repeat the comparisons.
   Record a change of order only if observed. Pass only with the intended
   non-default drive, root and marker before and after signing back in.

## B. Direct SharePoint mount

1. Use [direct connection](../onedrive-setup.md#select-a-sharepoint-document-library-directly)
   with B's verified drive ID. Open the new mount directly. Check that
   the saved drive, root listing and marker bytes match B.
2. Only with separate approval, have a collaborator replace the disposable
   marker in B with a third known version. Verify the new bytes independently
   and through the direct mount after refresh. Check A remains unchanged.
   Pass only if all checks succeed. Record the observed refresh delay.

## Record each result separately

| Arm | Build and date | Baseline verified | Drive and root match | Marker comparisons | Outcome and missing evidence |
| --- | --- | --- | --- | --- | --- |
| List | 0.5.1 development, 24 December | Primary and team IDs verified | Matched before and after reauthentication | Exact team bytes both times | Passed via site-assisted CLI list |
| Direct | 0.5.1 development, 24 December | Drive and root verified | Matched before and after sign-in | Initial, updated and primary control exact | Passed including restart and fresh Graph downloads |

Use aliases and equality outcomes only. Attach sanitised observations to
the corresponding ledger row. A successful direct lookup cannot establish
that the picker offered multiple drives.

## Browser checks, 24 December 2026

The isolated tenant's active sites list showed a communication site and
a team site. Each ordinary test account opened the default Documents
view on both sites in SharePoint, signing out between users. All four
views showed the empty library message. No test marker was visible.
Neither user requested access or changed any files or permissions.

Both accounts could open both library roots in the browser. Neither
combination supplies evidence of a folder-only share with a denied
root. Browser access alone does not establish Graph enumeration or
a direct mount. Each Cirrove CLI sign-in offered only one Business
drive in the [concurrent account check](microsoft-account-isolation-2026-12-22.md#observations).
No independently verified library drive ID, root ID or marker baseline
was available for the direct arm. Both trial rows were open at that stage.

Later on 24 December, the CLI offered A two Business entries under the
personal site in both file arms. B saw one. Only the Documents entry
was verified against the primary baseline and selected. The second
entry has no verified marker or independent library identification.

## Direct library readiness, 24 December 2026

Before a file comparison, verify that the CLI can start a separate
read-only team library mount using the Graph drive ID. Expect the
independently queried drive and root pair, a successful feed and an
empty directory before any upload. Repeat after reauthentication.
Stop on an unexpected identity, write access or any ambiguous baseline.
An empty listing alone cannot pass the file trial.

### Observations from the direct mount

An independent read-only Graph query under user A returned the primary
drive and a PersonalCacheLibrary in the personal site. The drive IDs
differed but the root item IDs were equal. The primary matched the
earlier two-account baseline. The cache library was not used for marker
uploads or mounted. Its presence does not establish a second user
document library. The later site-assisted list supplied a suitable non-default drive.

Separate Graph lookups of the communication and team sites returned
two document libraries with different drive and root IDs. Neither
appeared in A's personal drive list. The team library had zero children.
The 0.5.1 development CLI connected directly by its drive ID. The
private settings, daemon report and independent lookup agreed on user,
drive and root. The kernel reported a read-only Cirrove FUSE mount
bound to that connection. Three fresh root listings returned zero
entries with the feed ready. CLI reauthentication succeeded and the
same checks passed again after refresh. The direct role inquiry at the
root reported unknown inheritance and an unknown direct role. This
does not establish the ability to write or a denied grant.

The Hyprland session used a separate bus, keyring, state, socket and
mount directory. The private manifest records the matching client and
daemon digests and Btrfs temporary storage. No library content or
permission was changed during this readiness check.

## Team library marker, 24 December 2026

The approved team marker has the same relative name and length as
the primary control. Compare both independent read-only connections
with the local originals. After the second test user replaces only
the team marker once, expect fresh opens to show the new team bytes
while primary bytes and versions remain unchanged. Record the interval
from the confirmed upload to observation separately from the sign-in
checks. Stop on mismatched users, roots, content or writable mounts.

### Live result

The approved browser upload created a new 24-byte team marker. The
primary control, first team version and replacement all had distinct
contents. Matching 0.5.1 development binaries on Hyprland used a private
bus, keyring, state and socket with disk-backed Btrfs temporary storage.
Both mounts belonged to the same test user. Their distinct drive and root
pairs matched the independent Graph lookups. Each kernel mount was
read-only and bound to the correct account. Both root listings and
individual byte comparisons passed before the replacement.

The second user replaced only the team marker through SharePoint.
One-second polling of fresh handles observed the new team bytes about
0.9 seconds after the browser confirmation was recorded. This was one
observation, not a latency guarantee. The indexed version still matched
the old one at the first two checks. After the next successful feed
refresh the item ID was unchanged and both ETag and content version
differed. Primary bytes and version stayed unchanged. Both files again
matched after restarting the isolated daemon and refreshing both feeds.
Fresh Graph downloads in a separate sign-in independently matched the
primary control and replacement byte for byte. Test mounts detached.

## Related read-only role check, 24 December 2026

Compare the nested control in A's primary drive with the same basename
at the root. Expect separate bytes and consistent destination roles
when comparing the ordinary folder and the drive root separately and
in paired inquiries. Expect local write and permanent deletion actions
to remain unavailable, even for an owner. Test with and without the
group option. Do not infer effective permissions from the role alone.

### Role observations

A separate private read-only session verified the new nested marker
against its local original and the primary root marker against its own
control. Comparing each file with the opposite folder as a destination
gave the same direct Owner result as separate folder inquiries, with
and without group checks. Both the root and ordinary folder were tested.
Group roles and inheritance remained unknown. Each permission listing
reported one page. Creation, replacement and movement were unavailable
on these mounts and no permanent deletion confirmation was offered.

Under the first user's identity, the team file and team root reported
unknown direct and group roles before and after the second user's edit.
The edit confirms only the second user's operation in SharePoint.
It cannot establish the first user's effective rights. No sharing,
revocation or writable Cirrove operation was tested.

## Site-assisted list trial, 24 December 2026

The team's site-scoped Graph drives collection returned one library
matching the independently recorded team drive. The ordinary personal
list had no suitable second document library. Use the site URL to add
the site's libraries to the CLI list without specifying a drive ID.
Predict the primary row will remain first and the team library will
be a distinct later row. Compare its displayed URL and, for duplicate
names, ID against the baseline. Select by number. Check user, drive,
root, mount identity, read-only status and the current 24-byte team
marker against the different primary control. Stop the isolated service,
reauthenticate, restart and repeat. No cloud changes. A direct lookup
or a marker in the personal cache library cannot pass this trial.

### List result

The new adapter test first returned one choice instead of two with
the old personal-only lookup. With the site collection included, the
test retained the primary drive first and added the distinct second
drive across pages without repeating the primary ID.

The live 0.5.1 development CLI showed three entries. Cancelling by
pressing Enter left no account settings. The next sign-in showed the
same order. The first and third rows both read “Dokumente”. Their URLs
and displayed IDs matched the independent primary and team baselines.
The second entry was a personal-site library. Selecting number three
saved the expected test identity, team drive and root. No drive ID
was supplied to the command.

The verified read-only FUSE mount reported a successful feed and the
team marker matched all 24 expected bytes, distinct from the primary
control. After stopping the daemon, signing in again and starting it,
the new refresh passed the same mount and content checks. The item ID,
ETag and content version were unchanged. The mount detached cleanly.
The private manifest records binary digests and Btrfs temporary storage.
This trial used an isolated bus, keyring and state. No library contents
changed. This covers the CLI with an explicitly named site. It does
not demonstrate automatic discovery of sites or a live GTK selection.
