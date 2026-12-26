# Recovery permissions dialog, 25 December 2026

## Registration

Exercise a local save with unknown folder rights through the desktop's
actual Keep both action and a synthetic service. Use a private GTK
Broadway display, Cairo, a 650 × 530 requested window and a separate
session bus. Compare English and German at normal size and at 150%
with high contrast. Run each combination twice. Check the mapped
explanation, export guidance, Pango clipping, Close button bounds and
keyboard focus, including the return to the account after dismissal.
Capture the dialog without personal data. Expect the German explanation
to require scrolling in the enlarged view. A scrollable body is acceptable
if accessible from the keyboard. Require Close within the window and
the local save still available. No account or network is needed.

## Display correction

Broadway produced empty render nodes and a stale image of the
underlying account, despite the dialog reporting allocated widgets.
The German normal run timed out waiting for focus to return. Discard
Broadway captures. Repeat on isolated Xvfb at 1450 × 1050 with private
D-Bus and network namespace. Use the same geometry and focus criteria.

## First correction

All four X11 baseline cases timed out waiting for focus to return.
The [original German dialog](desktop-recovery-permissions-before-2026-12-25.png)
at 150% showed only part of the export instruction. A viewport check
failed with 397 of 458 pixels visible. Requesting a wider alert still
gave the body 324 pixels. Shortening the message and restoring focus
before presenting the dialog passed the two runs in each mode. In
[normal German](desktop-recovery-permissions-wrap-2026-12-25.png)
the ellipsis and closing punctuation ended up on their own line.
Put the action name on a separate line in German and repeat both
sizes twice. Expect the whole action name to stay together.

## Results

The development window test executable had SHA-256
`80551eb5dc54d156d28c326bb5a8cc76e0b6a24ed0ee8ea05dacbf982e681de3`.
Both repetitions in each final mode gave the same dimensions below
in logical pixels. The actual window was 640 × 520 throughout.
Adwaita reported high contrast for both enlarged modes only.
The German runs used the rebuilt catalogue. The complete German
action name now fits on one line in both images.

| Capture | Body allocation | Text | Visible / total scroll height | Close |
| --- | --- | --- | --- | --- |
| [English](desktop-recovery-permissions-en-normal-2026-12-25.png) | 324 × 144 | 302 × 144 | 220 / 220 | 324 × 44 |
| [English 150%](desktop-recovery-permissions-en-large-2026-12-25.png) | 324 × 247 | 308 × 247 | 330 / 330 | 324 × 47 |
| [German](desktop-recovery-permissions-de-normal-2026-12-25.png) | 276 × 144 | 276 × 144 | 220 / 220 | 276 × 44 |
| [German 150%](desktop-recovery-permissions-de-large-2026-12-25.png) | 324 × 247 | 314 × 247 | 335 / 335 | 324 × 47 |

The [window scenario](../../crates/cirrove-desktop/tests/window.rs)
checked focus on Close and activated the button programmatically.
Focus returned to Keep both copies. The synthetic account retained one
failed upload. Pango reported no ellipsis and all four messages fit
without scrolling. All 25 normal English window scenarios passed in
a separate process. The private document portal could not mount in the
sandbox. No file chooser, real export, keyboard event or live service
was required by this scenario. Independent review remains open.

## Keyboard follow-up

With the same narrow window and synthetic daemon, drive X11 key events
via xdotool on isolated Xvfb with Openbox. Use Tab to reach Keep both
copies in the expanded account. Use Return to open the permissions
notice and dismiss it. Expect focus back on Keep both copies. Tab to
the offered local export, open the version list, check the selected
name, then cancel with Escape. Check focus returns to local export
and Shift+Tab reaches Keep both copies. Require one selected-mount
request and no export, retry or discard. Check both focused action
labels fit. Repeat twice per language and mode. No live account.

## Recovery advice follow-up

The first eight successful keyboard routes exposed conflicting advice.
The status row told the user to reopen and save again while the
permissions dialog recommended exporting first. Require export-first
guidance on the mounted writable card with local recovery. Predict
the existing subtitle fails this check. Repeat the keyboard trials
after correction and compare the focused actions in both languages.

## Keyboard results

The first automated attempts assumed both Return keys would reach the
window controller and that a single Tab would reach the export button.
The modal handled Return itself. GTK also stopped on the export row in
both directions. The revised test waits for modal dismissal and focus
restoration and allows only the export row as an intermediate stop.

The subtitle check then failed on the [previous advice](desktop-recovery-advice-before-2026-12-25.png).
The [revised account](desktop-recovery-advice-after-2026-12-25.png)
encourages exporting first. This applies to mounted writable accounts
with local recovery. The [version picker](desktop-recovery-advice-picker-2026-12-25.png)
displayed Notes.txt. Escape cancelled the picker without writing a file.

The final X11 test binary had SHA-256
`714c18aa35d41c16212d6963be4fd649b15d457150e1ae1019d87fd8725d2a63`.
The actual window measured 640 × 520 in every run. Each pair of
repetitions used 21 key prompts per run and the same label dimensions
in logical pixels. Both actions fit without ellipsis. The export
button was fully visible when focused, though part of its row's
description remained below the viewport.

| Mode | Keep both copies | Save a local copy |
| --- | --- | --- |
| English | 125 × 18 | 139 × 18 |
| English 150%, high contrast | 185 × 27 | 205 × 27 |
| German | 189 × 18 | 186 × 18 |
| German 150%, high contrast | 282 × 27 | 275 × 27 |

All eight final runs returned focus to Keep both copies after
dismissal, to Save a local copy after cancelling, and to Keep both
copies after reverse traversal. Each service recorded one selected
recovery request, no fallback, retry, discard or export, and one
failed upload remaining. The shared key driver also passed the
existing German high-contrast account and guide route. The account
was expanded by the fixture. The tests use synthetic key events,
not a person's independent assessment of visibility or usability.

## Whole-row visibility

After keyboard focus settles on either recovery action, compare the
containing row's bounds to its viewport. When the complete row fits
within one page, require its subtitle and title as well as the button
to be visible. Check again after closing the dialog or cancelling the
picker. Expect the current German high-contrast case to leave part of
the export row outside the viewport. Keep GTK's own button scrolling
when the entire row is taller than a page. Repeat the keyboard matrix
after correction and compare focus, title and subtitle bounds.

For the oversized control, resize the German high-contrast window to
650 × 340 after the full route. Traverse forward and back again.
Require the warning row to exceed the viewport, with the focused button
fully in view. Repeat twice. Expect the built-in button scrolling to
work without moving the taller row to its top.

## Whole-row results

The new check failed before the change on the German high-contrast
warning. The button was visible while the complete row failed to
come into view within five seconds. The [earlier export capture](desktop-recovery-advice-after-2026-12-25.png)
also shows the bottom of the explanation outside the viewport.
The [new capture](desktop-recovery-row-2026-12-25.png) shows the
entire focused recovery row. Another row above it can be partly
outside the viewport.

The X11 window executable had SHA-256
`20ee3bd5070ff9365ac006fedf5621d2c75cc2e209050c875a894d8bc97d1ab5`.
Each mode passed twice at 640 × 520. The observed heights below
were identical within each pair. The check allows one logical pixel
at the edges. It checks mapped labels for ellipsis, the focused
button and the row after entering it and after dialog dismissal,
then the warning again on reverse traversal.

| Mode | Viewport height | Failed save row | Export row |
| --- | ---: | ---: | ---: |
| English | 418 | 55 | 55 |
| English 150%, high contrast | 353 | 119 | 92 |
| German | 418 | 86 | 68 |
| German 150%, high contrast | 353 | 211 | 163 |

In both [short window runs](desktop-recovery-short-2026-12-25.png)
at 640 × 330, the warning's content height was 206 pixels in a
163-pixel viewport. The full row could not fit. GTK kept the focused
button visible on the return trip. These are geometry checks for two
specific actions. They do not establish legibility in other themes
or complete the independent review.
