# SharePoint library root inquiry on 25 December 2026

## Question and prediction

Can the Files background menu check a library root before a save and
distinguish missing Add information from a reported denial? Compare
two users on the team library and on the restricted library from the
[earlier comparison](microsoft-recovery-rights-2026-12-24.md#mounted-group-comparison).
Use the development extension with simulated Files controls and real
service sockets, then the CLI. Require no provider inquiry while building
the menu. Select the root and follow up with the group button.

Expect all four roots to omit Add. Predict site group notices on both
team views and on A's restricted library. Expect only B's restricted
library to report no sharing entries. Expect A to see Owner there and
a read-only mount on the team site. Check that the direct and group
results, and the CLI, agree. Compare the upload journals before and
after without retrying, discarding, creating or changing any file.
An unknown result must not grant or explicitly deny creation.

## Results

The first run used three private services and four mounted views.
The test activated a Nautilus menu item with a simulated folder object,
a real Gio location, GLib event loop and local socket requests. It
intercepted the GTK dialog to inspect its text. No installed Files
window was exercised. The extension requested status, item access,
then status again for each direct and group check.

| View | Mount | Direct role | Sharing entries | Add |
| --- | --- | --- | --- | --- |
| A on team | Read-only | Unknown | Site groups | Unknown |
| B on team | Writable | Unknown | Site groups | Unknown |
| A on restricted | Writable | Owner | Site groups | Unknown |
| B on restricted | Writable | Unknown | Empty | Unknown |

All four directory group results were Unknown. Each CLI check agreed
on the missing Add information, mount restriction, owner indication
and sharing entry category. No pin or deletion action was needed.
The earlier team upload and restricted failure still have different
outcomes despite the same missing Add field.

Before implementation the background test found no menu item and
the CLI tests lacked an explicit unknown Add result. Subsequent
fixtures exposed contradictory root responses in the CLI and the
Files parent check. The latter now also checks the primary drive
and rejects a shortcut when the parent is the mount root.

After the stricter checks a second run from detached mounts reproduced
all four rows. Both runs preserved the journal counts of four uploads
for A and one failed upload for B on the restricted library, plus one
upload on the team library. B's failed operation retained its original
ID, one failed attempt and zero acknowledged bytes. All test mounts
detached after each run. Temporary storage used btrfs. Neither run
attempted a save or a recovery operation.
