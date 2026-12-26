# Desktop visual review, 22 December 2026

An AI sub-agent reviewed the existing screenshots for [milestone 5](product-milestones.md#5-polished-desktop-experience).
The agent did not run the application or interact with a live account.
This second reading leaves independent visual acceptance open.

## Follow-up after the initial review

The [narrow window trial](benchmarks/desktop-narrow-warning-2026-12-22.json)
subsequently reproduced the header width problem. At 150% the
[original header](benchmarks/desktop-narrow-baseline-2026-12-22.png)
required a wider window. A help icon with an accessible label and tooltip
freed enough width, but the
[intermediate layout](benchmarks/desktop-narrow-icon-2026-12-22.png)
cut off the recovery text. With the line limit removed for warnings and
pending confirmations, [both messages fit](benchmarks/desktop-narrow-wrapped-2026-12-22.png).
Only the activity section heading fits below the accounts in that view.
The independent reviewer should check keyboard scrolling and help menu
discoverability in the revised build. In the large mode below, set
`CIRROVE_LINKED_WARNING_NARROW=1` for the additional width check.

## Files dialog follow-up on 24 December

[Eight German dialogs](benchmarks/microsoft-conditional-content-2026-12-24.md#files-access-dialog)
fit at 150% text with HighContrast on an isolated 1450 × 1050 display.
For independent review, check the initial Close action and keyboard
navigation to Check group access. Verify that direct and group roles
remain distinguishable without colour, including with a named edit link.

## Empty first launch on 24 December

The X11 test originally compared the mapped window's default height
with the builder's exact request of 540. The observed values were 525
on a 1450 × 1050 display and 450 on a 1280 × 900 display. Moving the
assertion before the test's own present call still returned 450 because
the constructor already presents the window.

The revised test checks the upper bound and verifies that the empty
card's own connection button has a positive allocation within the
window. The focused case passed at 1280 × 900, including a run with
150% CSS text and high contrast requested. At 1450 × 1050 all 24 window
scenarios and the two separate chooser and drive-selection cases passed
under Xvfb with private D-Bus. This checks widget geometry. It does
not verify actual contrast or replace the independent walkthrough.

## Extended automated coverage

All 24 window scenarios and the native import chooser filter passed on
the local 0.5.1 development build in isolated X11 with high contrast and
150% GTK text. The linked warning test reported high contrast active
and a 650 × 530 window in the default-size run. The separate narrow run
allocated 640 × 520.

Two further [narrow runs](benchmarks/desktop-narrow-warning-2026-12-22.json)
at 150% and high contrast checked the text as GTK moved focus through
the five activity rows. All five titles, five subtitles and four
timestamps fit within the viewport with a one-pixel tolerance and no
Pango ellipsis. The two-line upload progress used 382 × 45 pixels in
a 407 × 45 allocation. Window, row and label dimensions varied by zero
pixels across the runs. This covers the English demo strings only.
The isolated document portal could not mount. The layout test uses
synthetic rows and does not exercise opening documents.

Another GTK test activated a same-name library before
and after the list changed. These functional checks do not assess legibility
or keyboard navigation across all views. Independent review remains open.

## Drive selection with long IDs

The [drive selection trial](benchmarks/desktop-drive-choice-2026-12-22.json)
uses the same GTK preferences page as the sign-in dialog. Two synthetic
Documents libraries share their name, type, location and first 58 ID
characters. In the [normal capture](benchmarks/desktop-drive-choice-normal-2026-12-22.png)
the final A and B appear alone on the last line. At
[150% with high contrast](benchmarks/desktop-drive-choice-large-2026-12-22.png)
each suffix appears with the last part of the ID. Both fit at 520 × 600.
The blue outline surrounds the second row in both images. GTK focus
visibility was explicitly enabled. The test waits for row allocation and
an active window before moving focus. The earlier immediate attempt failed
in all four sessions. An independent reviewer should check the suffixes
and focus outline without forcing focus visibility on a real keyboard.

The follow-up repeated both modes twice. All four automated captures
matched the earlier images byte for byte. Four additional isolated X11
sessions used the [keyboard review mode](#optional-keyboard-review-of-the-drive-list)
with simulated Tab and Return events. All selected B at 520 × 600 without
forcing focus visibility. No one assessed the focus outline in those runs.

## Recovery versions with long filenames

The [recovery dialog trial](benchmarks/desktop-recovery-versions-2026-12-22.json)
selected versions 3 and 2 of the same synthetic filename. In the
[original dialog](benchmarks/desktop-recovery-original-100-large-2026-12-22.png)
the selected label extended beyond the window. An initial wrap passed
the window check but overlapped the text above. The revised test also
checks the button and viewport bounds.

At 150% with high contrast, the [100-character name](benchmarks/desktop-recovery-adjusted-100-large-2026-12-22.png)
fit in four lines. For the [250-character name](benchmarks/desktop-recovery-adjusted-250-large-2026-12-22.png)
the caption kept the first and last 40 characters, extension, version
and byte count. Both modes passed twice per filename length. The
window was 640 × 520 and the observed spread in label dimensions was
zero pixels per pair. All 26 isolated GTK scenarios passed in each mode.

For independent review use the isolated sessions below. Run
`"$WINDOW_TEST" --ignored --test-threads=1 --exact recovery_picker_uses_bounded_local_history_without_cloud_mutation`
with `CIRROVE_VERSION_SNAPSHOT` set to a new PNG path. Repeat with
`CIRROVE_RECOVERY_MAX_NAME=1`. The test selects entries programmatically.
In a separate interactive check use the keyboard to open the list and
choose a version. Verify the full name is available, check the selection
with a screen reader and try German text. Do not start a real export.

## German recovery picker

In the [German trial](benchmarks/desktop-recovery-german-2026-12-22.json)
the [original caption](benchmarks/desktop-recovery-de-original-100-large-2026-12-22.png)
extended outside its button at 150% text. The three-line description
left 85 pixels for 107 pixels of text. The update action also increased
the window width to 657 pixels. Shorter German wording kept both
save limits and the warning about incomplete working files.

The [revised selection](benchmarks/desktop-recovery-de-revised-100-large-2026-12-22.png)
fits within a 116-pixel button. The [250-character case](benchmarks/desktop-recovery-de-revised-250-large-2026-12-22.png)
shows the extension, version and byte count. Both lengths passed twice
per mode at 640 × 520 with zero observed spread in label and button
dimensions within each pair. The test checks the tooltip text and
selects entries programmatically. Independent review remains open.

To reproduce, use the isolated session setup below with the German
locale installed. Run this scenario alone because gettext binds the
catalogue for the entire process. Repeat with
`CIRROVE_RECOVERY_MAX_NAME=1` for the longer names.

```sh
catalogue="$(mktemp -d "$TMPDIR/recovery-de.XXXXXX")"
mkdir -p "$catalogue/de/LC_MESSAGES"
msgfmt --check -o "$catalogue/de/LC_MESSAGES/cirrove.mo" po/de.po
LC_ALL=de_DE.UTF-8 LANGUAGE=de CIRROVE_LOCALE_DIR="$catalogue" \
  CIRROVE_RECOVERY_GERMAN=1 CIRROVE_VERSION_SNAPSHOT="$catalogue/version.png" \
  "$WINDOW_TEST" --ignored --exact --test-threads=1 --nocapture \
  recovery_picker_uses_bounded_local_history_without_cloud_mutation
```

## What was visible before the adjustment

Both screenshots show the English 0.5.1 interface preview on X11 with
two sample OneDrive accounts. Their SHA-256 digests match the
[recorded captures](benchmarks/desktop-linked-warning-2026-12-22.json).

| Capture | Observations |
| --- | --- |
| [Normal Adwaita, 650 × 530](benchmarks/desktop-linked-warning-normal-2026-12-22.png) | “Linked library updates unavailable” and “Changes need attention” are legible together. The word “attention” wraps onto its own line. The address stays below it, clear of the Unmount button. Three activity filenames and their status lines are visible. |
| [High contrast with 150% text, 763 × 530](benchmarks/desktop-linked-warning-large-2026-12-22.png) | Each warning occupies one line above the address. Both account names, both addresses and the Mount and Unmount labels fit without overlap or ellipses. The personal account address wraps below “Unmounted”. Only the first activity filename and timestamp fit above the bottom edge. Its status line is cut off at that scroll position. |

The work account has a warning triangle as well as text. The personal
account has a pause symbol and an explicit unmounted state. The distinction
survives without relying on colour. The [symbolic icon sample](benchmarks/desktop-symbolic-2026-12-22.png)
shows the same silhouette in two foreground colours. It does not show
the account badges at a larger scale.

## What remains to check

The [window](../crates/cirrove-desktop/src/ui.rs) uses a scrollable body
with horizontal scrolling disabled. In the revised narrow capture the
activity rows are below the fold. The initial GTK traversal checked only
vertical bounds. The [additional keyboard trial](benchmarks/desktop-activity-keys-2026-12-22.json)
checked the five focused rows and their text in both directions. Two
control runs used GTK traversal. In two further isolated X11 sessions
`xdotool` sent nine Tab events to reach the last row, then seven
Shift+Tab events to return to Unmount. The [test](../crates/cirrove-desktop/tests/window.rs)
observed each key without setting focus in the keyboard arm. The
window measured 640 × 520 in all four runs. Within each arm, observed
widths and heights varied by zero pixels.

For the keyboard mode add `CIRROVE_ACTIVITY_KEYS=1` to the narrow
command below. Run the test with `--nocapture` and send the indicated
key to the active test window at each `CIRROVE_ACTIVITY_KEY` prompt.
To include the [account actions](benchmarks/desktop-account-keys-2026-12-22.json),
use `CIRROVE_ACCOUNT_KEYS=1` and also send Return and Escape when prompted.
In both sessions the header expanded and collapsed. The Unmount,
Save a local copy… and Allow changes labels fit as focus reached them.
The reviewer still needs to check physical keys, focus-ring visibility,
long names, other languages and navigation outside this route.

## Keyboard access to setup guides, 24 December

The [English and German account runs](benchmarks/desktop-guide-keys-2026-12-24.md#results)
reached the setup menu with Shift+Tab after collapsing the account.
Return opened all five choices. Escape closed the menu and restored
focus to the help button. The German test now uses the translated
tooltips and button labels. Use the German settings below with
`CIRROVE_ACCOUNT_KEYS=1` for the whole route. During independent
review, check whether you can find the guides without a mouse and
see where focus returns after Escape.

## Replacement warning

On 24 December the linked-library window test used a synthetic failed
save with a verified missing Edit right for Budget.xlsx. In a private
Xvfb session at 1280 × 900 with 150% GTK text, high contrast and a
650 × 530 window request, the English activity subtitle used 330 of
424 available pixels. Keyboard traversal and label bounds passed for
all five entries. With the compiled German catalogue the warning
wrapped to two lines, using 262 × 45 pixels within 442 × 45. Both
runs allocated a 630 × 440 window and passed without ellipsis.
A person still needs to check readability and the tray menu.

For the German repeat, use the large settings below in a fresh
process. Compile `po/de.po` with `msgfmt --check` to
`$CIRROVE_LOCALE_DIR/de/LC_MESSAGES/cirrove.mo` in a private directory.
Set `CIRROVE_ACTIVITY_GERMAN=1`, `LC_ALL=de_DE.UTF-8`, `LANGUAGE=de`
and export `CIRROVE_LOCALE_DIR`. Run only
`linked_library_warning_and_recovery_fit_the_account_row` with the
window executable. This binds the German catalogue for the process.

## Recovery permissions on 25 December

The [dialog comparison](benchmarks/desktop-recovery-permissions-2026-12-25.md#results)
covers the local save that cannot be queued because folder rights
were missing. Check whether the counts distinguish a refused grant
from missing information, the export instruction is legible, and
the action name matches the button. The default test activates
Close directly. The [X11 keyboard variant](benchmarks/desktop-recovery-permissions-2026-12-25.md#keyboard-results)
uses an expanded account and a synthetic save. Set
`CIRROVE_PERMISSION_KEYS=1` for the single scenario below and send each
key at its `CIRROVE_ACTIVITY_KEY` prompt in the focused test window.
Verify that Return closes the explanation, Tab reaches Save a local
copy, and Escape from the version list returns to the same button.
Check that the [focused row](benchmarks/desktop-recovery-permissions-2026-12-25.md#whole-row-results)
includes the description when it fits. For the German keyboard case at
150% with high contrast, add `CIRROVE_PERMISSION_SHORT=1` to try a shorter
window after the normal route. Check that the button stays in view
when the warning needs more height than the viewport.
The independent check still needs a reviewer.

For an additional capture in either mode below, use the same test
executable and isolated display. For German, build the current catalogue
with `msgfmt` at `$CIRROVE_LOCALE_DIR/de/LC_MESSAGES/cirrove.mo` and
set `LC_ALL=de_DE.UTF-8 CIRROVE_RECOVERY_GERMAN=1` for this invocation
alone. Use a distinct output name for each capture.

```sh
CIRROVE_PERMISSION_SNAPSHOT="$XDG_CONFIG_HOME/permissions.png" \
  "$WINDOW_TEST" --ignored --exact recovery_permissions_are_readable_and_dismissible
```

## Reproduction for the independent reviewer

Use an isolated, visible X11 session with Openbox at 1280 × 900, private
D-Bus, English locale and no network. Follow the [trial rules](../AGENTS.md)
before running. Set `WINDOW_TEST` to the prebuilt `window` test executable
and `DESKTOP` to the matching `cirrove-desktop` binary. Set `DESKTOP_LIB_TEST`
to the library executable printed by
`cargo test --locked -p cirrove-desktop --lib --no-run`. Use a fresh private
directory on disk for `TMPDIR` and `SQLITE_TMPDIR`. Run the following in a
fresh shell per mode. Omit the lines marked “large only” for normal Adwaita.

```sh
export XDG_CONFIG_HOME="$(mktemp -d "$TMPDIR/config.XXXXXX")"
export GDK_BACKEND=x11 GSK_RENDERER=cairo GTK_A11Y=none LC_ALL=C.UTF-8
unset GTK_THEME ADW_DEBUG_HIGH_CONTRAST GDK_DPI_SCALE CIRROVE_LINKED_WARNING_NARROW
unset CIRROVE_DRIVE_CHOICE_MANUAL CIRROVE_DRIVE_CHOICE_SNAPSHOT
unset CIRROVE_ACTIVITY_KEYS CIRROVE_ACTIVITY_GERMAN CIRROVE_ACCOUNT_KEYS
unset CIRROVE_ACCOUNT_NORMAL CIRROVE_ACCOUNT_LONG_NAMES
mkdir "$XDG_CONFIG_HOME/gtk-4.0"
export ADW_DEBUG_HIGH_CONTRAST=1  # large only
export CIRROVE_LINKED_WARNING_NARROW=1  # large only
echo ':root { font-size: 150%; }' > "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"  # large only
CIRROVE_LINKED_WARNING_SNAPSHOT="$XDG_CONFIG_HOME/warning.png" \
  "$WINDOW_TEST" --ignored --exact --test-threads=1 --nocapture \
  linked_library_warning_and_recovery_fit_the_account_row \
  native_window_keeps_focus_and_waits_for_service_mount_acknowledgement \
  every_account_action_is_offered_from_the_window_and_only_where_it_applies
CIRROVE_DRIVE_CHOICE_SNAPSHOT="$XDG_CONFIG_HOME/drive-choice.png" \
  "$DESKTOP_LIB_TEST" --ignored --exact --test-threads=1 --nocapture \
  ui::connect::tests::same_name_library_rows_activate_the_displayed_drive
"$DESKTOP" --demo
```

Confirm three window passes and one library pass and check the printed contrast flag and window
size. The first test checks layout and recovery styling. The second checks
programmatically assigned focus across refresh and mount acknowledgements.
The third checks action availability against a fake service, including
Mount, Unmount, Discard, Sign in again and Remove. The narrow option also checks
activity traversal. The separate library test emits GTK row activation with
short sample IDs, then uses GTK forward traversal and focused activation
with long IDs. It does not exercise browser sign-in or physical keys. No automated test
evaluates the visible focus ring. The [Orca run](benchmarks/desktop-surface-2026-12-22.json)
records speech during navigation.

1. In the demo, request a 650 × 530 client area. Record the actual size
   and minimum reachable width. Inspect the header and both account rows.
2. Tab through both accounts, expand the first with the keyboard and
   inspect action labels, disabled states and focus outlines. Collapse it,
   then Tab through all five activity rows. Check each focused filename and
   status scroll fully into view. Shift+Tab back to the account controls.
3. Close the first demo. In the same session, run
   `"$DESKTOP" --demo --demo-state linked-warning` with the development
   build. At 650 × 530 check that the first account shows both “Linked
   library updates unavailable” and “Changes need attention”. Expand the
   account with the keyboard. Check the full identity, collapse it, then
   Tab to Budget.xlsx. Verify that “saved here · no edit permission” is
   readable. Capture the focused controls and record any overlap. Compare
   the two warnings with the generated PNG, which uses a shorter identity.
   Record the measured width from the narrow test. A result above 650
   pixels fails the width check even if the warnings are legible.
4. Repeat with `"$DESKTOP" --demo --demo-state long-names --demo-details`.
   Compare the initially expanded account and record unreachable controls.
   Older builds without `linked-warning` can show the PNG but cannot
   complete step 3 interactively.

### Optional keyboard review of the drive list

After closing the demo, run this separately in each of the two visible
sessions above. Use the same library test binary and a physical keyboard.

```sh
CIRROVE_DRIVE_CHOICE_MANUAL=1 \
  "$DESKTOP_LIB_TEST" --ignored --exact --test-threads=1 --nocapture \
  ui::connect::tests::same_name_library_rows_activate_the_displayed_drive
```

The test starts on the row ending in A. Press Tab once. Check whether
the focus outline moves to B and both suffixes remain readable. Capture
the screen before pressing Enter on B. The test closes on selection.
Closing the window early, selecting the wrong row or exceeding 90 seconds
fails the check. This mode observes Tab and Enter events without forcing
focus visibility. A pass establishes GTK event handling and the returned
ID. It cannot certify physical input or the visibility of the focus ring.

Record reviewer, build, mode, actual dimensions, screenshots and a verdict
for each step. The manual review and keyboard walkthrough remain outstanding.

## Local export result

Compare the [before and after screenshots](benchmarks/desktop-recovery-destination-2026-12-24.md)
with a 250-byte name. Check that the title reflects the result, the name
has no inserted hyphens, the warning is readable through its last line
and Close stays visible while scrolling. Repeat without the daemon.
Independent review remains open.

## Long account names and readable details

The [account keyboard comparison](benchmarks/desktop-account-width-2026-12-25.md)
adds the same synthetic drive and email as the long-names demo to the
linked warning case. Follow the isolated session instructions above.
For both sizes set `CIRROVE_ACCOUNT_LONG_NAMES=1` and
`CIRROVE_ACCOUNT_KEYS=1`. Set `CIRROVE_ACCOUNT_NORMAL=1` for normal
Adwaita only and unset it for high contrast. Run only the linked warning
test with `--nocapture` and the indicated key events. A separate
`CIRROVE_ACCOUNT_IDENTITY_SNAPSHOT` path records the focused account.
Without long names the test uses literal angle brackets and an ampersand
to check rendering of account text.

For the manual walkthrough use the long-names demo. The collapsed title
may end in an ellipsis. Expand the row and Tab to the Microsoft account.
Verify that the whole address and drive name appear together. Watch for
an extra hyphen where the address wraps. Check the focus outline and
the readability of the connection, recovery and access descriptions.
Record any failure separately in both modes.

## First launch contrast on 25 December

Compare the [empty window samples](benchmarks/desktop-empty-contrast-2026-12-25.md#results)
with a fresh start in each appearance. Read the version and connection
explanation, then locate the connection button by keyboard. Check that
the disabled update action looks distinct from the version. Record the
actual appearance, language, text size and any clipping.

For the synthetic comparison, run the window test executable with
`--ignored --exact an_empty_first_launch_has_a_complete_connection_card`.
Set `CIRROVE_EMPTY_SNAPSHOT` to a new private PNG path. Use
`CIRROVE_EMPTY_DARK=1` for dark appearance and `CIRROVE_EMPTY_GERMAN=1`
with the German locale and compiled catalogue for German. Unset the
corresponding variables for the default appearance and language.

## Cross-provider independent visual and keyboard review, 25 December 2026

An independent cross-provider test agent (`Claude Opus 5.6`, Anthropic,
invoked through T3 Code without repository write access or Cargo builds)
conducted a seven-round visual, high-contrast, large-text and keyboard
review (plus a focused follow-up re-check for `N15` and `N16`) across
isolated `bwrap` + headless Sway 1.12 (`GSK_RENDERER=cairo`,
GTK 4.24.2, libadwaita 1.10.0, `wtype`, `grim`, disk-backed `btrfs`
verified by `findmnt` in every sandbox) runs in English and German
across `normal` (96 DPI), `large` (150% CSS + HighContrast) and `dpi`
(144 DPI + HighContrast). Final verified binaries:
- `cirrove-desktop`: `28aa4c87b8fb7d974658bbd5af7676dec733be5a8e45d83024617f8820c24657` (`N15`/`N16` visual re-check; `9d72735710223a3df149eb26c668a828176c558434461596bc3994f34f8c7e6c` after final `cirrove-service` relink with identical desktop and PO sources; Round 7 gate pass: `c52ed82abead21c58e52a888cb0ca2277ebf9f854792e555cd2df651847397b2`)
- `window`: `eb5a989c80464dfa2e42ae62f43b7133a41f1038f30eb84e3248b106cb8d7d85` (Round 7: `e6f5b178dbf6e45048c6b595db521ab65d21991d10a766bee95515d3e311d6bf`)
- `cirrove_desktop`: `c7c625bb43f18759cca26687a4aaa66d727dc62772465450f042b75643559e7c` (Round 7: `c57e1a07fb20c6a79db01faead17e6ecf95e96fbd384154aaa7ef1245f942dca`)
- `packaging/nautilus/cirrove.py`: `d8ebdccfbb84f723fef3122f091796cbc28024dd5ecfd6b484505b3a347b13dc`
- `po/de.po`: 534 translated strings, 0 fuzzy, 0 untranslated.

### Defects found, regression-tested pre-fix, fixed and re-verified

- **Round 1 (`D1`–`D6`, `W2`, `W3`)**:
  - `D1` (activity focus reset on 2-second status refresh): `render_activity` now updates existing `adw::ActionRow` widgets in place so reading-pace `Tab` traversal preserves focus across refreshes.
  - `D2` / `D3` (destructive or queuing button received initial focus in 340–360 px windows when `AdwAlertDialog` reflowed vertically stacked buttons horizontally): `guard_alert_dialog` hooks the safe response button on `map` and initial layout ticks so `Cancel` / `Close` retains focus.
  - `D4` / `D5` (150% recovery failure reason clipped; soft hyphens inserted into recovery filenames): 35-character dropdown caption bounds, `.caption` detail styling and `AttrInt::new_insert_hyphens(false)`.
  - `D6` (invisible scroll focus stops in overflowing GTK and Files delete dialogs): non-overflowing scroll areas are excluded from `Tab` order and focused overflowing scroll containers draw an explicit 2 px border; `W2` enabled setup guide actions in `--demo`; `W3` recaptured `benchmarks/desktop-files-delete-en-96-2026-12-25.png` and `benchmarks/desktop-files-delete-de-144-2026-12-25.png` with the `>` focus arrow.
- **Rounds 2–3 (`N1`–`N4`, `W-a`)**:
  - `N1` / `N4` (`Tab` / `Shift+Tab` stuck on `default_widget` wraparound in two-button confirmations, then stuck inside `GtkDropDown`'s internal `GtkListItemWidget`): explicit cyclic focus stepping stopping recursion at `gtk::Button` and `adw::ComboRow`, verified with real Wayland `wtype` key assertions in `window.rs` and `scripts/test-nautilus-extension.py`.
  - `N2` (soft hyphens in account-row warning filenames), `N3` (double focus outline on recovery picker when `:focus` matched `:focus-within`), and `W-a` (hidden initial `Cancel` focus ring after file-chooser delay): resolved and re-verified across 201 sandboxes.
- **Rounds 4–5 (`N5`–`N9`, `W-b`, `W-d`)**:
  - `N5` (pre-map unscaled `GtkDropDown` height overlap when entry 0 wrapped to 3+ lines in 340–420 px windows or 530 px German with `working_unavailable`): replaced unmapped `measure` with mapped frame + width-change `schedule_dropdown_height_sync`; passed 132/132 live runs.
  - `N6` / `N9` (untranslated German `"Remove connection"` dialog, `pin_budget` status, and post-removal toast): localized via `gettext` / `fill` / `literal_text` (`insert_hyphens="false"`), plus `CIRROVE_RECOVERY_GERMAN=1` offline recovery test coverage.
  - `N7` / `N8` / `W-d` / `W-b` (`Saved iWork imports` 150% suffix column collapse, unguarded package-update and native-import dialogs, and overflowing scroll stops inside dialogs containing child controls): full-width vertical card rows in `saved_native_imports.rs`, `guard_alert_dialog` + initial `0.0` top-scroll reset across all 10 `adw::AlertDialog`s, and explicit `GtkScrolledWindow` focus stops; passed 505/505 sandboxes.
- **Rounds 6–7 (`N10`–`N14`, `W-c` -> overall PASS)**:
  - `N10` / `W-c` / `N11` / `N12` / `N13` / `N14` (`adw::Toast` Pango markup blank pills on `&`/`<`, single-line ellipsis, 4-line semicircle corner clipping, narrow-width vertical line spill, missing AT-SPI toast text announcement, and three untranslated sign-in/whole-drive toasts): `Window::notify` now uses a plain-text wrapping `custom_title` (`max_width_chars(28)`, `insert_hyphens(false)`, margins `10/6/6/6`, mapped height-request guard), `toast { border-radius: 14px; }`, `AccessibleExt::announce`, `TextureDownloader` corner-alpha (`>= 80%` of mid-pill background alpha) regression assertions, and German translations for all catalogue entries. Round 7 verified **0 of 430 toast captures flagged**, **8 of 8 private AT-SPI announcements**, and **9 of 9 regression runs**, returning **PASS**.
- **Follow-up polish (`N15`, `N16` -> Closed)**:
  - `N15` (German no-tray banner clipped its final words below 630 px at 150% large text): tightened the German translation in `po/de.po` and verified live against a sandboxed `cirroved` with no `StatusNotifierWatcher` across 650 px, 630 px and minimum width (596 px `large`, 599 px `dpi`) with zero clipped words.
  - `N16` (`keep_offline` `gtk::FileDialog` titles and accept label bypassed `gettext` in `ui.rs`): localized `"Keep a folder offline"`, `"Keep a file offline"` and `"Keep offline"` (`"Einen Ordner offline behalten"`, `"Eine Datei offline behalten"`, `"Offline behalten"`; 534 translated entries) and added `test_no_widget_title_or_label_bypasses_gettext` in `scripts/test-translations.py` (5/5 tests passing).

### Non-blocking low findings and scope boundaries

- **Non-blocking low observations**: normal-mode dim Adwaita secondary labels (`3.21–3.26:1`, `"yesterday"` `2.43:1`) sit below 4.5:1 while HighContrast reaches `4.92–9.25:1` (`W1`); two wide German action buttons ellipsize at 340 px height; closing saved-imports or update dialogs returns focus to Help.
- **Boundaries outside this headless review**: physical hardware keyboard feel, live Orca speech synthesis beyond AT-SPI event verification and the 22 December Orca run, a live desktop tray host, live SharePoint Business group-access replies, an installed Nautilus session beyond the standalone extension dialog and earlier 51.2 host run, the packaged-only `"Install update…"` third button, GPU/fractional scaling, and dark-theme coverage outside the first-launch and Files delete captures.
