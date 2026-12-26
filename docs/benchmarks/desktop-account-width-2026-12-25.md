# Account keyboard route with long names, 25 December 2026

## Registration

Repeat the [guide keyboard route](desktop-guide-keys-2026-12-24.md)
at normal text and contrast as well as 150% high contrast. Use the
long account and user names from the desktop demo. Run English and
German twice each per mode on a private 1280 × 900 X11 display with
Openbox, no network and disk-backed temporary storage. Request a
650 × 530 window and record actual dimensions. Use synthetic X11 key
events for the account header, enabled actions, activity rows and
guide menu. Expect the existing high contrast assertion to prevent
the normal run. Require the complete warning and username to fit,
all previously checked actions to remain reachable, and focus to
return after closing the menu. Check whether a long title hides the
identity or pushes the actions outside the viewport. This is preparation
for the independent visual review.

## Contrast follow-up

Both English normal-size runs with the expanded identity showed pale
connection and refusal details. Before changing the style, compare the
darkest text pixel with the most frequent background pixel in each
region on the 640 × 520 account-focus capture. Use relative sRGB
luminance, including the 0.05 offset. Register the following regions
as x, y, width, height in pixels. They omit the borders and headings.

- Connection details (49, 186, 540, 31)
- Refused changes (49, 270, 540, 24)
- Account and drive (49, 389, 540, 42)

Predict both warning descriptions and the account identity will improve
to at least 4.5 to 1 with the theme foreground. Keep warning titles
distinct. Repeat the two-language, two-size check twice. This is a
check of specific light-theme samples, not a certification of all themes.

The first correction left the recovery explanation and the access mode
dimmed at 3.17 to 1 in both English normal captures. Add the samples
(49, 343, 350, 14) and (49, 480, 290, 13) to the same check. Exclude
buttons. Check the activity descriptions against the same foreground
during forward and reverse traversal too.

## Results

The normal route initially failed the unconditional high-contrast check.
After enabling a separate normal expectation, the long title was only
available through a tooltip. The expanded identity assertion failed
before adding the drive name. The [German warning](desktop-account-address-before-2026-12-25.png)
also inserted a hyphen in the address. The [corrected warning](desktop-account-address-after-2026-12-25.png)
wraps the same address without adding characters. The header can still
shorten the title. Tab now reaches the [full account details](desktop-account-expanded-2026-12-25.png)
without requiring a pointer. GTK focused the action row on the first
Tab, so the check accepts the row or its selectable label and verifies
the label's bounds in the viewport.

| Mode | Runs | GTK minimum width | Window | Warning lines | Identity label |
| --- | --- | --- | --- | --- | --- |
| English normal | 2 | 530 | 640 × 520 | 3 | 543 × 45 |
| German normal | 2 | 515 | 640 × 520 | 3 | 543 × 45 |
| English 150% high contrast | 2 | 628 | 640 × 520 | 5 | 543 × 67 |
| German 150% high contrast | 2 | 606 | 640 × 520 | 5 | 543 × 67 |

All eight isolated X11 runs passed 42 key prompts, including Escape
returning focus from the guides. Within each pair, the dimensions,
line counts and prompt counts had zero spread. Both temporary directory
variables pointed to /lab/temp on Btrfs.

Compare [before](desktop-account-before-2026-12-25.png) with
[after](desktop-account-after-2026-12-25.png). The warning and activity
foreground checks each failed before their respective corrections.
Against #F7F7F7 the two warning samples improved from #BE9D6F (2.38:1)
and the account identity from #8B8B8D (3.17:1) to #313135 (12.09:1).
The recovery and access samples also reached 12.09:1. The repeated
ratios were identical within each configuration. The headings retain
their warning tint. These samples cover the normal English light theme.
Physical keyboard and independent visual review remain open.
