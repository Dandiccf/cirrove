# Narrow keyboard walkthrough, 24 December 2026

## Registration

Exercise the linked warning demo at a requested 650 × 530 with GTK
150% text and high contrast on an isolated 1280 × 900 X11 display.
Use a private D-Bus, Xvfb, Openbox and xdotool, with no network or
real accounts. Run the existing account route in German first. Predict
that English widget lookups prevent the translated route from finishing.
After repairing test lookups, check the account and activity route and
the setup menu in English and German twice in fresh sessions each.
Expect five visible provider names, successful keyboard dismissal
without launching a guide and return of focus to the help control.
Require the account actions and activity rows to fit when focused.
This is automated traversal and geometry, not independent review.

## Results

The two German baseline sessions stopped after key 16. The test
looked for the English Open in Files tooltip. The application had
already translated it. The revised test uses translated button names
and also follows Shift+Tab from the collapsed account to the setup
menu. Return opens it. Escape dismisses it without activating a link.
The test requires focus to return to the same trigger.

Run the linked warning case using the [review instructions](../desktop-visual-review-2026-12-22.md#what-remains-to-check)
with CIRROVE_ACCOUNT_KEYS=1. Send each requested key including Escape
to the active isolated window. Use the compiled German catalogue and
CIRROVE_ACTIVITY_GERMAN=1 for the German arm. Both temporary directory
variables pointed to /lab/temp on Btrfs.

| Language | Runs | Window | Menu | Unmount | Save a local copy | Allow changes |
| --- | --- | --- | --- | --- | --- | --- |
| English | 2 | 640 × 520 | 127 × 184 | 99 × 27 | 205 × 27 | 158 × 27 |
| German | 2 | 640 × 520 | 127 × 184 | 123 × 27 | 275 × 27 | 234 × 27 |

All four sessions completed 42 prompts. Within each language the
reported dimensions varied by zero pixels and the number of prompts
by zero. All five activity rows scrolled into view. The three
account controls fit when focused and the disabled buttons were
skipped. All five provider labels fit their menu without ellipsis.
GTK reported high contrast active. No provider page was opened.
The scenario checks keyboard access and bounds. It cannot establish
that users recognise the help icon or find the focus ring legible.

Window test SHA-256 digests:

- Baseline `7f86827e9fa7f8569f115fff2b408740b9dd636366bbac3fa4a46e26458f03f1`
- Revised `f30b4437404679b6d8e95b3c8104c6fc7b534db52258dc277a23e0b46e1158ae`
