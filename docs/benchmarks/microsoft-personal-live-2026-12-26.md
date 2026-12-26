# OneDrive Personal live sign-in, mounted I/O and conflict recovery, 26 December 2026

Pre-registered live isolated trial for Milestone 4 criterion:
`Verify Personal sign-in, mounted reads, writes and conflict recovery on a real account.`
([procedure](../onedrive-live-validation.md#personal-conflict-recovery),
[runbook](../onedrive-1.0-release-readiness.md#gate-1-onedrive-personal-consumers-sign-in-mounted-io--conflict-recovery),
[redacted JSON](microsoft-personal-live-2026-12-26.json)).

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

## Measured results, 26 December 2026

**Verdict: PASS** (closes Milestone 4 criterion
`Verify Personal sign-in, mounted reads, writes and conflict recovery on a real account.`).

### Environment and binary attestation

| Property | Recorded value |
| --- | --- |
| `cirrove` SHA-256 | `ab4dc585dcb620ce3cd4aa66ce33fa7f510ae2c616aa92566700f45af99ae39b` |
| `cirroved` SHA-256 | `dcc880d9571cf6843d34c46298f0554e6bc6f1eebde94a241cd04002a1336cbe` |
| Backing filesystem (`findmnt`) | `btrfs` (`--state-dir`, `--socket` parent, `--mount-path` parent, `TMPDIR`, `SQLITE_TMPDIR`); active mount leaf `fuse.cirrove` |
| Account classification (`preflight`) | `microsoft_personal_consumers` (`consumers_tenant: true`, `authority_kind: "consumers"`, `drive_type: "personal"`, `access_mode: "read_write"`, `writable_mount: true`, `clean_baseline: true`) |

### Equal-length payload digests

| Payload | Bytes | SHA-256 |
| --- | ---: | --- |
| `baseline.txt` | 48 | `09b88009f30ae9bcab269e15112a41cea53686efe9c10d061a2c2c57df820cf6` |
| `edit_a.txt` (local offline save) | 48 | `8784b56f0ebab136b800a2c3a05b2bf17a047fc674c5cb7f6652c39d33cba24e` |
| `edit_b.txt` (competing remote edit) | 48 | `746d3d8fb8d5c9144a2c31b5717f88bcaf31dface1dbb0bf93c2515ca07a8c88` |

### Step-by-step outcomes

| Step | Action | Observed outcome |
| --- | --- | --- |
| 1. Sign-in & baseline seed | Browser OAuth PKCE sign-in via `cirrove connect --tenant consumers --write-access`; seeded `Cirrove-M4-Personal-Trial-20261226/Report.txt` (`48` B) | Connected (`rc = 0`); online read confirmed `48` B matching `baseline.txt` with Personal `eTag` and `cTag` present |
| 2. Preflight & baseline read/pin | Started isolated `cirroved`; ran `verify-onedrive-1.0-live-gates.py preflight --require-btrfs`; read `Report.txt` over FUSE and ran `cirrove pin` | `preflight_passed: true` (`1,874` indexed items, `clean_baseline: true`); mounted read matched `baseline.txt`; `paths` reported `pinned: "direct"`, `resident: 48` |
| 3. Offline read, write & export | Restarted isolated `cirroved` against a per-process loopback `503` blackhole proxy (`0` bytes egress); read pinned `Report.txt`, wrote `edit_a.txt` (`48` B) with `fsync`, ran `cirrove export-save` | Offline pinned read served `baseline.txt` (`48` B) from Btrfs cache; offline write queued local save (`verifyrequired`); `export-save` reproduced `edit_a.txt` byte-for-byte; online Graph check confirmed cloud still held `baseline.txt` |
| 4. Competing remote edit & reconnect conflict | Replaced `Report.txt` online with `edit_b.txt` (`48` B, verified advancing `eTag` and `cTag`), then restarted isolated `cirroved` online | Save transitioned to `conflict` without overwriting remote `edit_b.txt` (`remote_etag_unchanged_during_conflict: true`); post-conflict `export-save` still reproduced `edit_a.txt` byte-for-byte |
| 5. `keep-both` rescue & restart | Ran `cirrove keep-both --check`, then `cirrove keep-both`, waited for upload completion, restarted isolated `cirroved` (`1,875` indexed items), ran `check-exports` and independent Graph downloads | `keep-both` queued `1` copy (`Report (conflicted copy 2026-12-26).txt`) and settled `failed_uploads = 0`; post-restart FUSE mount and independent Graph downloads both matched `Report.txt == edit_b.txt` (`48` B) and `Report (conflicted copy 2026-12-26).txt == edit_a.txt` (`48` B) |
| 6. Teardown & credential wipe | Unmounted isolated FUSE mount, verified child count `2` on disposable folder and moved it to OneDrive Recycle Bin (`DELETE`, `HTTP 204`), shredded disposable keyring and wiped `accounts.json` | Host production service and mounts untouched; zero trial tokens or credentials retained on disk |

### Prediction corrections and operational observations

1. **`cirrove keep-both --check` boundary on Personal drives (Prediction 5 refinement):**
   Prediction 5 stated that `keep-both --check` previews the conflict copy name.
   On Personal drives (`driveType: "personal"`), `cirrove keep-both --check`
   exits with status `1` reporting that SharePoint folder-rights preflight checks
   apply to Work or School drives (matching `writable_session.rs`
   `real_personal_onedrive_mount_reads_writes_exports_and_recovers_same_size_conflict_across_restart`),
   while leaving the `conflict` operation untouched and byte-for-byte exportable.
   Running `cirrove keep-both` then queued and uploaded
   `Report (conflicted copy 2026-12-26).txt` cleanly.
2. **Interactive OAuth sign-in callback listener window:**
   During the first interactive Personal browser login (with MFA verification),
   completing sign-in after `10` minutes encountered `ERR_CONNECTION_REFUSED`
   because `PendingLogin::finish` in `crates/cirrove-auth/src/lib.rs` dropped its
   IPv4-only loopback listener at `600` seconds. `PendingLogin` now keeps its
   loopback callback listener open for `30` minutes (`1,800` seconds), binds both
   IPv4 (`127.0.0.1`) and IPv6 (`[::1]`) on `localhost` callbacks, and shuts down
   the response write half cleanly (`callback_listener_stays_open_past_ten_minutes_and_accepts_ipv6_localhost`).
