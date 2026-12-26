# Recovery reasons on 25 December 2026

## Question and prediction

Can the recovery dialog distinguish three same-name saves with different
failure details without hiding the selection or the actions? Compare
English and German, normal text and 150% GTK text with high contrast,
in a private 650 by 530 Wayland session. Use the maximum-length synthetic
filename, an isolated service fixture and private btrfs temporary storage.
Verify the actual GTK DPI and contrast in each run. Expect the longer
German permission-check explanation to need wrapping. Require the exact
version and byte count, a matching visible reason, and no stale reason
after returning to the conflict. Inspect the selected version and actions
in screenshots. No live accounts in the window fixture.

Separately use the desktop recovery API with the restricted test account
from the [creation comparison](microsoft-creation-failure-2026-12-25.md).
Expect the new and older failed saves to be individually selectable.
Check local exports against both original fixtures and require each job
receipt to match only its own operation and destination. Compare both
journal entries before and after without retry, discard or cloud write.

## Results

The original picker showed no reason. The activity test also rendered
a generic upload failure for both kinds of permission error. After
adding the activity text to the dialog, the first German run on a
tiled desktop exceeded the requested width. A private headless Sway
output then fixed the window at 650 × 530. The initial text setting
left the caption unchanged. Setting and checking GTK text DPI directly
produced a 54-pixel caption at 96 DPI and an 80-pixel caption at 144 DPI.

At 144 DPI the longer explanation shrank the dropdown to 66 pixels
in both languages. Reserving the dropdown's natural height fixed the
caption but left the explanation partially below the viewport. The
window test now checks the explanation against the viewport as well.
The corrected picker uses short independent translations and keeps the
longer activity text in the window and tray.

| Language | 96 DPI | 144 DPI with high contrast |
| --- | --- | --- |
| German | [Normal](desktop-recovery-reasons-de_DE-96-2026-12-25.png) | [Large](desktop-recovery-reasons-de_DE-144-2026-12-25.png) |
| English | [Normal](desktop-recovery-reasons-en_US-96-2026-12-25.png) | [Large](desktop-recovery-reasons-en_US-144-2026-12-25.png) |

All four runs showed the permission error, the pre-upload check failure
and the generic failed save on their respective selections. Returning
to the conflict cleared the reason. The shortened display retained the
file extension, version and byte count. The full name remained in the
dropdown model. The screenshots show the pre-upload check with all
three actions visible. These are development checks. Independent visual
review remains open.

## Desktop export check

After reopening B's isolated profile, a private harness called the
desktop's active recovery loader, export starter and receipt validator
against the service socket. It found two failed saved versions. The
46-byte selection had a recorded permission error. The older 39-byte
selection had no recorded reason. Each export matched the corresponding
previous export byte for byte. The validator rejected the other selection
and a different destination for each receipt. Both journal entries
retained one failed attempt, zero acknowledged bytes and their original
digests. The mount detached. This did not exercise the native destination
chooser or a live upload.
