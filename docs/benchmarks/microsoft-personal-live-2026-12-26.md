# OneDrive Personal live sign-in, mounted I/O and conflict recovery, 26 December 2026

Pre-registered live isolated trial for Milestone 4 criterion:
`Verify Personal sign-in, mounted reads, writes and conflict recovery on a real account.`
([procedure](../onedrive-live-validation.md#personal-conflict-recovery),
[runbook](../onedrive-1.0-release-readiness.md#gate-1-onedrive-personal-consumers-sign-in-mounted-io--conflict-recovery)).

## Question, arms and prediction

- **Question**: Does Cirrove's release build (`cirrove` and `cirroved`) connect
  to a real Microsoft Personal account (`--tenant consumers`,
  `driveType: "personal"`), serve baseline reads and offline pins over a kernel
  FUSE mount on Btrfs, preserve an offline equal-length local edit (`edit_a`,
  `48` bytes) across a competing equal-length remote edit (`edit_b`, `48` bytes)
  as a non-destructive `conflict`, export `edit_a` byte-for-byte via
  `cirrove export-save`, preview and upload the rescue copy via
  `cirrove keep-both --check` and `cirrove keep-both`, and serve both files
  accurately across a daemon restart?
- **Isolation and scope**:
  - Dedicated `0700` Btrfs workspace, private D-Bus session and unlocked
    disposable Secret Service keyring verified with `findmnt` and
    `scripts/verify-onedrive-1.0-live-gates.py preflight --gate personal --require-btrfs`.
    Production paths (`~/.local/state/cirrove`, `~/.config/cirrove`,
    `~/Cloud/Cirrove-OneDrive`, `/run/user/<uid>/cirrove`) are untouched.
  - Cloud mutations are explicitly authorized and strictly confined to one new
    disposable folder `Cirrove-M4-Personal-Trial-20261226/` containing a single
    `48`-byte test file `Report.txt` and its conflict copy. No pre-existing user
    files or folders are opened, modified, moved or deleted.
  - Record only payload SHA-256 digests, byte lengths, redacted state booleans
    and `verify-onedrive-1.0-live-gates.py` outputs. Never record tokens, URLs,
    email addresses, account/drive/item/operation UUIDs or raw provider bodies.
- **Prediction**:
  1. `preflight --gate personal` confirms `microsoft_personal_consumers`,
     `drive_type: "personal"`, `writable_mount: true`, Btrfs backing storage and
     a clean baseline journal.
  2. Mounted read of `Cirrove-M4-Personal-Trial-20261226/Report.txt` matches
     `baseline.txt` (`48` bytes), and `cirrove pin` protects all `48` payload
     bytes locally (`resident`).
  3. Saving `edit_a.txt` (`48` bytes) while network egress is blocked queues one
     local upload exportable byte-for-byte via `cirrove export-save`.
  4. Replacing `Report.txt` remotely with `edit_b.txt` (`48` bytes) before
     reconnecting causes the Personal commit check to detect the competing
     version (`UploadState::Conflict`) without overwriting `edit_b.txt`, while
     `export-save` still reproduces `edit_a.txt` byte-for-byte.
  5. `cirrove keep-both --check` previews `Report (conflicted copy YYYY-MM-DD).txt`
     without dispatching; `cirrove keep-both` uploads the rescue copy; and after
     restarting the isolated daemon, both mounted files and independent cloud
     downloads match `edit_b.txt` and `edit_a.txt` byte-for-byte.

## Execution status

Pending interactive Personal browser OAuth approval (registered prior to sign-in
on 26 December 2026).
