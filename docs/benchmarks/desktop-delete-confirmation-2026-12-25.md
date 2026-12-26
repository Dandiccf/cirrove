# Permanent deletion confirmation, 25 December 2026

## Registration

Inspect the desktop confirmation at 650 × 530 logical pixels with
an unbroken long filename, parent folders and a literal ampersand.
Run English and German at 96 DPI and at 144 DPI with high contrast
on a private headless display. Predict that a long path in the heading
will wrap with added hyphens or obscure the final filename. Require
the exact path to be readable without invented punctuation, both
actions to fit, and Cancel to remain the default and close response.
Use synthetic state and cancel the dialog. No provider is involved.

## Results

The first configuration-only attempt reported 96 DPI even in the
high contrast arm. The repeated baseline set GTK's font DPI directly
and verified it in the process. The [German baseline at 144 DPI](desktop-delete-before-de-144-2026-12-25.png)
shows two extra hyphens at line breaks. All four baseline runs
failed the check for disabled hyphen insertion.

The revised heading escapes the translated question and path together
and disables inserted hyphens. The literal ampersand, directory names
and filename remained in the heading. The test checks the layout size,
absence of ellipsis, action bounds and initial focus on Cancel. It checks
both the default and close response IDs before activating Cancel.
All four runs passed on a 650 × 530 Wayland output using the Cairo
renderer. Each heading took five lines.

| Language | Standard contrast, 96 DPI | High contrast, 144 DPI |
| --- | --- | --- |
| English | [324 × 105](desktop-delete-en-96-2026-12-25.png) | [510 × 158](desktop-delete-en-144-2026-12-25.png) |
| German | [324 × 105](desktop-delete-de-96-2026-12-25.png) | [480 × 158](desktop-delete-de-144-2026-12-25.png) |

Run the ignored window scenario
`permanent_delete_long_path_remains_identifiable` alone. Set
`CIRROVE_DELETE_DPI` to 96 or 144 and `ADW_DEBUG_HIGH_CONTRAST`
to 0 or 1 respectively. For German set `LC_ALL=de_DE.UTF-8`,
`LANGUAGE=de`, `CIRROVE_DELETE_GERMAN=1` and point
`CIRROVE_LOCALE_DIR` at the compiled catalogue directory.
`CIRROVE_DELETE_SNAPSHOT` optionally names the output PNG.

Independent review remains open. Check that the exact file can be
identified, that the warning is clear, and that keyboard focus is
visible when navigating both actions. This fixture uses one path
length and programmatic cancellation. It does not exercise a live
deletion or the separate Files dialog.

## Files confirmation registration

Open the Files extension's confirmation with synthetic selections on
the same display. Include two identically named files in different
directories, a comma, a line break and a long name. Exercise the
200-file limit. Expect the original dialog to lose the directories.
Require all paths to be identifiable in order, access to the last row,
both buttons within the window, default cancellation and no request
on cancel. Simulate confirmation only with a test callback. Do not
contact the daemon. Compare English and German at both text sizes.

## Files confirmation results

All four baseline runs omitted the first directory. The old heading
joined basenames with commas, leaving two identically named entries
indistinguishable. The initial German run also selected unrelated
English-only tests because the runner discarded its filters. The
runner now honors the requested test name. An intermediate GTK dialog
passed the layout checks but used deprecated methods. The final
implementation uses a modal GTK window.

The new window shows the connection label and selection count above
a scrollable list. It displays each relative path as a quoted string
with line breaks escaped. The native test recovered all 200 paths
in order, checked the rendered line widths and verified that the
scroll adjustment reached the end. Cancel had initial focus and was
the default. Cancel, window close and a synthetic Escape event sent
nothing. Clicking the destructive button reached only a mock with the
original checked selection. Both buttons fit inside the window.

The final run passed in English and German at 96 and 144 DPI. See
the [English standard view](desktop-files-delete-en-96-2026-12-25.png)
and [German HighContrast view](desktop-files-delete-de-144-2026-12-25.png).
The images show the private 650 × 530 compositor. The harness used
the actual extension window outside Files, without a parent window.
It does not establish keyboard navigation in an installed Files session,
a human visual assessment or a real deletion.

To repeat on a private display, use the compiled catalogue directory
in `CIRROVE_LOCALE_DIR`, set `CIRROVE_FILES_LANG` to `en` or `de` and
`CIRROVE_FILES_DPI` to 96 or 144. Set `GTK_THEME=HighContrast` for the
larger run. Run `/usr/bin/python3 scripts/test-nautilus-extension.py
ItemAccess.test_native_delete_confirmation` with Nautilus introspection.

## Files host registration

Use signed cached Arch packages for Nautilus and nautilus-python
in a separate filesystem and network namespace. Load the development
extension from a private directory. Use a private D-Bus session,
headless compositor and mock service that accepts no mutations.
Select two synthetic entries in a subfolder with punctuation in
their names. Predict one inquiry per entry before the dialog appears.
Check mount-relative paths and keyboard cancellation with the host
running. Require no deletion requests and unchanged bytes. If possible
repeat at large text with the HighContrast theme. Do not install
packages or contact an existing service.

### Focus follow-up

In the large German host arm, Tab removed the blue outline from
Cancel but the second button region did not change. Repeat with
a temporary observer of the focused widget in the isolated process.
If the destructive button has focus, require a visible focus mark.
Compare pixels in both button regions before and after the key.
Use Escape to dismiss the dialog. No deletion request is allowed.

### Files host result

Nautilus 51.2 loaded the development extension via nautilus-python
4.2.0 from locally verified Arch packages in a private Bubblewrap
namespace. The test used an 850 × 620 headless Sway output, private
D-Bus and runtime directories, disk-backed temporary storage and
Wayland keyboard events from wtype. No host package installation
or existing service was involved. The first launch lacked a search
schema. Supplying the cached schema enabled ordinary local browsing.
Network locations, the search service and some portals were unavailable.
Four expired mock event subscriptions wrote to already closed sockets.
The item inquiries completed separately.

Select both files with Ctrl+A, open the context menu with Shift+F10
and activate the Cirrove access check. The initial English dialog
dismissed on Return with Cancel focused. The German extension dialog
dismissed on Escape. The surrounding Files interface was in English.
Neither GDK_DPI_SCALE nor a keyfile scaling preference produced
demonstrably larger text here. The large run used a private GTK window
font rule at 150%, GTK HighContrast and the Adwaita contrast override.

In the [baseline after Tab](desktop-files-host-observetab-2026-12-25.png)
a temporary focus observer confirmed that the destructive button held
visible keyboard focus. Only Cancel's outline changed. No pixel changed
in the destructive button region. A first attempt to track each button's
focus property left both new indicators invisible. The revised extension
tracks the window's focused widget. A reserved arrow appears beside
[Cancel](desktop-files-host-cleancancel-2026-12-25.png) and moves beside
[Delete permanently](desktop-files-host-cleantab-2026-12-25.png) on Tab.
The button positions stay fixed. Removing the temporary observer and
using a byte-identical copy of the project extension reproduced both
captures exactly. The standalone 200-file scenario also checked focus
in both directions in all four language and text configurations.

Across seven opened confirmations the mock checked each of the two
selected paths seven times. No delete request arrived. Both synthetic
files retained their original digests after closing Files. This test
does not establish the behavior of a live provider, an installed
desktop session or a different theme. The independent visual check
remains outstanding.
