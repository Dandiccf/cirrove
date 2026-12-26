# Interactive linked library warning, 25 December 2026

Can an independent reviewer open the warning and recovery state without
a provider, test runner or service? Compare the prior development demo and
the revised one using the same linked-warning command. Expect the original
parser to reject the state. Require the new parser to reject it without
demo mode, and to open a synthetic window with it. Verify the warning,
recovery notice, long identity and failed edit using the shared GTK
fixture. Inspect collapsed and expanded captures at normal text and at
150% with high contrast in private X11 sessions. Neither a capture nor a
programmatic focus check counts as a human walkthrough.

## Results

The old executable rejected `--demo --demo-state linked-warning` with
exit 2. The new executable still rejects the state without `--demo`.
Follow the [walkthrough](../desktop-visual-review-2026-12-22.md#reproduction-for-the-independent-reviewer)
in both modes. For the captures append `--snapshot` and a new PNG path,
adding `--demo-details` to start expanded.

| Mode | Collapsed | Expanded | Narrow GTK warning area |
| --- | --- | --- | --- |
| Normal | [Account](desktop-linked-demo-normal-2026-12-25.png) | [Details](desktop-linked-demo-normal-expanded-2026-12-25.png) | 326 × 45, three lines |
| High contrast, 150% | [Account](desktop-linked-demo-large-2026-12-25.png) | [Details](desktop-linked-demo-large-expanded-2026-12-25.png) | 293 × 111, five lines |

The two runs per mode produced byte-identical pairs for each 650 × 530
demo capture. Both notices and the full synthetic address were visible.
The collapsed drive title ends in an ellipsis. At 150% the address wraps
within the final domain component and the expanded connection details
continue below the viewport. Check navigation and reading order manually.

The separate GTK scenario used the long identity with simulated keyboard
events in both runs per mode. It allocated 640 × 520 and reached the
account details and Budget.xlsx with its missing Edit message. Within each
pair the window and warning dimensions differed by zero pixels. Each
mode also passed the three walkthrough window tests with the default short
identity. A separate interactive launch accepted a 650 × 530 resize, Tab
and Shift+Tab input and closed normally with Alt+F4 in each mode. That
smoke test did not inspect the focus outline.

Runs used a private D-Bus session, isolated network namespace, Xvfb with
Openbox at 1280 × 900, Cairo, English and btrfs temporary storage.
Development build 0.5.1 based on 52503d41, SHA-256
`9245665bec35b39adbcd4e01d4575d22803a3f4b448f0545d21bd08d42216da4`.
The GTK scenario executable SHA-256 was
`2aef5738f3d2236d981f097583578bc2ee1569108a2517b4bb28b84f0d95139e`.
Independent visual acceptance remains open.
