# First launch text contrast, 25 December 2026

On a 1280 × 900 isolated X11 display, render the empty demo in English
and German with normal text or 150% high contrast, each in light and
dark appearance. Use the actual GTK label bounds in each capture for
the version and initial connection explanation. Compare the most common
background pixel and the darkest (light mode) or brightest (dark mode)
text pixel using the [account contrast method](desktop-account-width-2026-12-25.md#contrast-follow-up).
Expect a ratio below 4.5 in the normal light theme for dimmed text.
Remove dimming if confirmed and repeat both arms twice per configuration.
Require unellipsized labels and a visible connection button. Record actual
appearance and contrast mode. This checks two samples in each window.
Independent review remains necessary.

## Results

All 16 baseline runs detected the dim style on both labels. With that
style removed, all 16 runs passed. Each row covers two English and two
German captures per build. Contrast ratios below are rounded to two
decimals. The spread between repetitions was zero at this precision.
The display used Xvfb with Openbox and Cairo. Both temporary directory
variables pointed to /lab/temp on Btrfs.

| Mode | Version before | Version after | Explanation before | Explanation after |
| --- | ---: | ---: | ---: | ---: |
| Normal light | 3.21 | 12.24 | 3.23 | 12.58 |
| Normal dark | 5.71 | 15.85 | 5.00 | 12.58 |
| 150% high contrast light | 9.01 | 12.24 | 9.25 | 12.58 |
| 150% high contrast dark | 13.06 | 15.85 | 10.55 | 12.58 |

Compare the German [original](desktop-empty-before-de-normal-light-2026-12-25.png)
and [updated](desktop-empty-after-de-normal-light-2026-12-25.png) window
with the [large dark example](desktop-empty-after-de-large-dark-2026-12-25.png).
The explanation occupied 528 × 36 pixels at normal size and 528 × 80
in the large German view. The button fit inside the window. No label
was ellipsized. The isolated session did not provide the FUSE document
portal. This trial ends before the connection flow and does not check
folder selection, accent button contrast or assistive technology.

After isolating the German catalogue check to a single scenario, both
German control runs passed again. All 25 window scenarios also passed
in a separate 1450 × 1050 X11 session at normal size.
