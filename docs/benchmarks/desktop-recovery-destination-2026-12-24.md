# Working-copy result on a narrow desktop, 24 December 2026

## Registration

Use the existing synthetic working-copy export scenario with a 250-byte
filename containing a long uninterrupted stem. Request 650 × 530 in a
private Xvfb session on a 1280 × 900 display, with a private bus and no
network. Compare English and German at normal size and at 150% GTK text
with high contrast. Predict the default word wrap forces the result
label outside the window. Require the exact destination, no ellipsis,
text inside the horizontal allocation and an accessible Close button.
Allow vertical scrolling for long paths. Repeat corrected runs twice per
mode and language. This tests UI layout with a simulated receipt only.

### Offline control

The offline export uses a separate label with the same wrapping rule.
Repeat the long name in the disabled-account scenario, in English at
150% high contrast. Predict the same width failure. Require the exact
retained bytes, unchanged journal, no stale export, and a visible Close
button. The test writes to its disposable local directory.

## Observations

Before the change the German high-contrast message measured 2,644 pixels
in a 640 × 520 window. The offline English message reached the same width
in a 650 × 530 window. English at normal size reached 1,783 pixels with
the simulated service. Each baseline failed the horizontal bounds check.
The [original German dialog](recovery-base-de-large-2026-12-24.png)
cuts off the warning and the Close caption.

Both paths also kept the in-progress title after a confirmed save. The
new title assertions failed with “Saving a local copy” on both paths
before the title change. The [corrected German dialog](recovery-result-de-large-1-2026-12-24.png)
shows the destination, the warning and the action together. A matching
receipt now yields “Local copy saved”. A missing or mismatched receipt
yields “Export not confirmed”. Both paths wrap long words without adding
hyphens and allow vertical scrolling independently of the controls.

Both repeats passed in each configuration. Dimensions in logical pixels
were identical within each pair (spread 0 px). The simulated-service
window measured 640 × 520 and the offline window 650 × 530. The temporary
directory was on Btrfs.

| Mode | Text size | Contrast | Result text | Label width | Close bottom within window |
| --- | --- | --- | --- | --- | --- |
| English | 100% | normal | 530 × 125 | 532 | yes |
| German | 100% | normal | 530 × 142 | 532 | yes |
| English | 150% | high | 525 × 240 | 532 | yes |
| German | 150% | high | 524 × 267 | 532 | yes |
| Offline English | 150% | high | 537 × 213 | 542 | yes |

All ten results fit without scrolling. The offline case also verified
the exported bytes and unchanged journal. These isolated X11 checks
do not establish native chooser behavior or independent visual approval.
