# OneDrive 1.0 live-gate release-readiness runbook

This runbook covers the execution procedure for the
[Milestone 4](product-milestones.md#4-complete-onedrive-coverage) live Microsoft
observations. Gate 1 Personal [closed on 26 December 2026](benchmarks/microsoft-personal-live-2026-12-26.md)
and both Milestone 6 public update channels
[closed on 27 December 2026](benchmarks/apt-and-copr-live-channels-2026-12-27.md),
bringing the checklist to `81/83`. Gates 2 and 3 remain open, do not block
OneDrive 1.0 and would bring it to `83/83`. Run the procedure
on an isolated test profile without touching
production state (`~/.local/state/cirrove`), production mounts
(`~/Cloud/Cirrove-OneDrive`), or `/run/user/<uid>/cirrove`.

Synthetic and kernel-FUSE fixtures (including
`real_personal_onedrive_mount_reads_writes_exports_and_recovers_same_size_conflict_across_restart`
in `crates/cirrove-service/tests/writable_session.rs`) validate local protocol,
journal, and FUSE mechanics, **not** live Microsoft account behavior. Only
registered live observations with explicit account authorization close the
two open M4 criteria in [product-milestones.md](product-milestones.md) and
[acceptance-ledger.json](acceptance-ledger.json).

## Prerequisites and safety fences

1. **Isolated disk-backed workspace (never `tmpfs` or production directories):**
   Create a dedicated `0700` trial root on a real disk filesystem (`btrfs`,
   `ext4`, or `xfs` — never `/tmp` or `/run/user/<uid>`):

   ```bash
   TRIAL_ROOT="/var/tmp/cirrove-m4-live-$(date -u +%Y%m%d)"
   install -d -m 0700 \
     "$TRIAL_ROOT" \
     "$TRIAL_ROOT/state" \
     "$TRIAL_ROOT/runtime" \
     "$TRIAL_ROOT/mount" \
     "$TRIAL_ROOT/refs" \
     "$TRIAL_ROOT/tmp"
   export TMPDIR="$TRIAL_ROOT/tmp"
   export SQLITE_TMPDIR="$TRIAL_ROOT/tmp"
   findmnt -no FSTYPE -T "$TRIAL_ROOT"
   ```

2. **Isolated keyring / desktop session:**
   Run on a dedicated test desktop or isolated `dbus-run-session` +
   `gnome-keyring-daemon` session using approved test Microsoft accounts and
   disposable test files only. Follow the registration and consent rules in
   [onedrive-live-validation.md](onedrive-live-validation.md#before-a-trial)
   and register the prediction under `docs/benchmarks/` before starting.

3. **Safety-fenced verifier (`scripts/verify-onedrive-1.0-live-gates.py`):**
   Both `preflight` and `check-exports` refuse to execute if `--state-dir`,
   `--socket`, `--mount-path`, `TMPDIR`, or `SQLITE_TMPDIR` resolves inside or
   encloses `~/.local/state/cirrove`, `~/.config/cirrove`,
   `~/Cloud/Cirrove-OneDrive`, `/run/user/<uid>/cirrove`, or `tmpfs`. All JSON
   outputs are audited to exclude paths, account/tenant UUIDs, operation UUIDs,
   emails, tokens, URLs, and provider bodies.

---

## Gate 1: OneDrive Personal (`consumers`) sign-in, mounted I/O & conflict recovery

**Closed on 26 December 2026.** Keep these steps for a repeat trial.

Target criterion:
`Verify Personal sign-in, mounted reads, writes and conflict recovery on a real account.`
([procedure](onedrive-live-validation.md#personal-conflict-recovery))

### 1. Prepare equal-length reference payloads outside all mounts

```bash
printf 'personal-live-m4-trial-2026:baseline-payload-v1\n' > "$TRIAL_ROOT/refs/baseline.txt"
printf 'personal-live-m4-trial-2026:local-edit-a-copy!!\n' > "$TRIAL_ROOT/refs/edit_a.txt"
printf 'personal-live-m4-trial-2026:cloud-edit-b-copy!!\n' > "$TRIAL_ROOT/refs/edit_b.txt"
wc -c "$TRIAL_ROOT/refs/baseline.txt" "$TRIAL_ROOT/refs/edit_a.txt" "$TRIAL_ROOT/refs/edit_b.txt"
```

Upload `baseline.txt` as a disposable test file (for example `CirroveTrial/Report.txt`)
in the approved Personal test account and confirm its contents online.

### 2. Connect the Personal account and start the isolated daemon

```bash
CIRROVE_BIN="/usr/bin/cirrove"
CIRROVED_BIN="/usr/bin/cirroved"
SOCK="$TRIAL_ROOT/runtime/control.sock"

"$CIRROVE_BIN" connect \
  --label personal-trial \
  --client-id "$ENTRA_PERSONAL_APP_CLIENT_ID" \
  --tenant consumers \
  --mount-path "$TRIAL_ROOT/mount" \
  --state-dir "$TRIAL_ROOT/state" \
  --write-access

"$CIRROVED_BIN" \
  --state-dir "$TRIAL_ROOT/state" \
  --socket "$SOCK" &
ISOLATED_DAEMON_PID=$!
```

### 3. Run `preflight`

```bash
/usr/bin/python3 scripts/verify-onedrive-1.0-live-gates.py preflight \
  --gate personal \
  --state-dir "$TRIAL_ROOT/state" \
  --socket "$SOCK" \
  --mount-path "$TRIAL_ROOT/mount" \
  --label personal-trial \
  --cirrove-bin "$CIRROVE_BIN" \
  --cirroved-bin "$CIRROVED_BIN" \
  --output "$TRIAL_ROOT/refs/personal-preflight.json"
```

Confirm `"preflight_passed": true`,
`"account_class": "microsoft_personal_consumers"`, `"drive_type": "personal"`,
and `"clean_baseline": true`.

### 4. Read baseline, pin offline, save `edit_a` offline, and export

```bash
cmp "$TRIAL_ROOT/mount/CirroveTrial/Report.txt" "$TRIAL_ROOT/refs/baseline.txt"

"$CIRROVE_BIN" pin personal-trial \
  --path "CirroveTrial/Report.txt" \
  --socket "$SOCK"
"$CIRROVE_BIN" paths \
  --label personal-trial "CirroveTrial/Report.txt" \
  --socket "$SOCK"
```

Disconnect **only** the isolated test desktop from the network, then save
`edit_a.txt` through the mount and export the pending save:

```bash
cp "$TRIAL_ROOT/refs/edit_a.txt" "$TRIAL_ROOT/mount/CirroveTrial/Report.txt"
sync "$TRIAL_ROOT/mount/CirroveTrial/Report.txt"

"$CIRROVE_BIN" recent personal-trial --socket "$SOCK"
# Copy the reported save UUID into SAVE_UUID (keep private; never commit UUIDs):
"$CIRROVE_BIN" export-save \
  --label personal-trial \
  --operation "$SAVE_UUID" \
  --destination "$TRIAL_ROOT/refs/exported_edit_a.txt" \
  --socket "$SOCK"
cmp "$TRIAL_ROOT/refs/exported_edit_a.txt" "$TRIAL_ROOT/refs/edit_a.txt"
```

### 5. Competing remote `edit_b`, reconnect conflict, `keep-both`, and restart

1. From an independent online session, replace `CirroveTrial/Report.txt` with
   `edit_b.txt` and confirm the new version and bytes online before reconnecting.
2. Reconnect the test desktop, wait for `cirrove recent personal-trial --socket "$SOCK"`
   to report `conflict`, confirm online that `Report.txt` still holds `edit_b.txt`,
   and re-export `$SAVE_UUID` to confirm `edit_a.txt` remains recoverable.
3. With explicit approval to create the conflict copy and zero unrelated refused
   saves present, queue the rescue copy, wait for upload completion, and restart
   **only** the isolated daemon by its recorded PID:

   ```bash
   "$CIRROVE_BIN" keep-both --label personal-trial --socket "$SOCK"
   # Wait until `cirrove status --socket "$SOCK"` shows failed_uploads == 0
   # and `cirrove recent personal-trial --socket "$SOCK"` shows uploaded.

   kill -TERM "$ISOLATED_DAEMON_PID"
   wait "$ISOLATED_DAEMON_PID"

   "$CIRROVED_BIN" \
     --state-dir "$TRIAL_ROOT/state" \
     --socket "$SOCK" &
   ISOLATED_DAEMON_PID=$!
   ```

### 6. Verify digests and emit the redacted benchmark skeleton

```bash
CONFLICT_COPY="$(find "$TRIAL_ROOT/mount/CirroveTrial" -maxdepth 1 -name 'Report (conflicted copy *.txt' -print -quit)"

/usr/bin/python3 scripts/verify-onedrive-1.0-live-gates.py check-exports \
  --gate personal \
  --state-dir "$TRIAL_ROOT/state" \
  --socket "$SOCK" \
  --mount-path "$TRIAL_ROOT/mount" \
  --label personal-trial \
  --baseline "$TRIAL_ROOT/refs/baseline.txt" \
  --edit-a "$TRIAL_ROOT/refs/edit_a.txt" \
  --edit-b "$TRIAL_ROOT/refs/edit_b.txt" \
  --exported-save "$TRIAL_ROOT/refs/exported_edit_a.txt" \
  --mounted-original "$TRIAL_ROOT/mount/CirroveTrial/Report.txt" \
  --mounted-conflict-copy "$CONFLICT_COPY" \
  --cirrove-bin "$CIRROVE_BIN" \
  --cirroved-bin "$CIRROVED_BIN" \
  --output "$TRIAL_ROOT/refs/microsoft-personal-live-skeleton.json"
```

Independently download both files from a second online session and confirm byte
equality with `edit_b.txt` and `edit_a.txt` before copying the redacted
measurement record into `docs/benchmarks/`.

---

## Gate 2: Folder-only share with denied backing drive root (`HTTP 403`)

Target criterion:
`Verify a folder-only share without permission to enumerate the drive root.`
([procedure](onedrive-live-validation.md#required-observations),
[prior filtered-root findings](benchmarks/microsoft-folder-only-2026-12-24.md),
[pre-registered SharePoint lockdown trial](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1--folder-only-share-under-sharepoint-limited-access-user-permission-lockdown-mode-m4-denied-root-check))

**Open.** The [SharePoint lockdown trial](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-1-results--sharepoint-viewformpageslockdown-and-broken-library-root-inheritance)
returned filtered `HTTP 200` roots, so step 1 did not hold and no mount was tried.

1. **Confirm `HTTP 403` root denial before mounting:**
   Using a recipient Business identity granted access to one shared subfolder on
   a separate SharePoint/OneDrive library, confirm via Graph that root
   enumeration (`/drives/<source-drive>/root` and `/drives/<source-drive>/root/children`)
   still refuses with `HTTP 403` (not an empty `HTTP 200` filtered root) while
   the shared subfolder lists its disposable marker file.
2. **Connect and preflight on the isolated profile:**

   ```bash
   "$CIRROVE_BIN" connect \
     --label recipient-trial \
     --client-id "$ENTRA_TEST_APP_CLIENT_ID" \
     --tenant "$TEST_TENANT_DOMAIN_OR_ID" \
     --mount-path "$TRIAL_ROOT/mount" \
     --state-dir "$TRIAL_ROOT/state"

   "$CIRROVED_BIN" --state-dir "$TRIAL_ROOT/state" --socket "$SOCK" &
   ISOLATED_DAEMON_PID=$!

   /usr/bin/python3 scripts/verify-onedrive-1.0-live-gates.py preflight \
     --gate denied-root \
     --state-dir "$TRIAL_ROOT/state" \
     --socket "$SOCK" \
     --mount-path "$TRIAL_ROOT/mount" \
     --label recipient-trial \
     --cirrove-bin "$CIRROVE_BIN" \
     --cirroved-bin "$CIRROVED_BIN"
   ```

   `preflight --gate denied-root` accepts both `"ready"` and
   `"linked_updates_unavailable"`.
3. **Verify listing, sibling isolation, pin, and offline restart:**
   - Browse the shortcut path under `$TRIAL_ROOT/mount`, verify the disposable
     marker bytes against `$TRIAL_ROOT/refs/marker.txt`, and confirm no private
     siblings outside the shared folder are visible.
   - Pin the marker (`"$CIRROVE_BIN" pin recipient-trial --path "<Shortcut>/Marker.txt" --socket "$SOCK"`),
     confirm `resident` bytes with `cirrove paths`, disconnect the test desktop,
     restart `$ISOLATED_DAEMON_PID`, and verify the pinned marker still reads
     back byte-for-byte offline.

---

## Gate 3: Effective item permissions matrix before restricted actions

Target criterion:
`Determine effective item permissions before offering restricted operations.`
([procedure](onedrive-live-validation.md#effective-permissions),
[remaining matrix](product-milestones.md#item-permissions),
[pre-registered nameless-move and root-signal trials](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation-m4-effective-item-permissions))

**Open.** The [move](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-2-results--nameless-cross-parent-patch-moves-and-file-vs-parent-edit-isolation)
and [library-root](benchmarks/microsoft-lockdown-and-move-bits-2026-12-26.md#trial-3-results--sharepoint-library-root-add-preflight-signals)
trials ran on 26 December. The remaining questions are in the matrix linked above.

1. **Preflight the isolated writable Business recipient profile:**

   ```bash
   /usr/bin/python3 scripts/verify-onedrive-1.0-live-gates.py preflight \
     --gate effective-permissions \
     --state-dir "$TRIAL_ROOT/state" \
     --socket "$SOCK" \
     --mount-path "$TRIAL_ROOT/mount" \
     --label recipient-rw \
     --cirrove-bin "$CIRROVE_BIN" \
     --cirroved-bin "$CIRROVED_BIN"
   ```

2. **Execute the operation inquiries without approving permanent deletions:**
   - Root and folder creation rights (especially roots omitting `effectiveBasePermissions`):
     ```bash
     "$CIRROVE_BIN" item-access recipient-rw --path . --socket "$SOCK"
     "$CIRROVE_BIN" item-access recipient-rw --path "SharedFolder" --groups --socket "$SOCK"
     ```
   - File direct/group role, move destination comparison, checkout, and retention labels:
     ```bash
     "$CIRROVE_BIN" item-access recipient-rw \
       --path "SharedFolder/Disposable.txt" \
       --destination-folder "TargetFolder" \
       --groups \
       --socket "$SOCK"
     ```
   - `keep-both --check` dry-run preview on Business/SharePoint connections:
     ```bash
     "$CIRROVE_BIN" keep-both --check --label recipient-rw --socket "$SOCK"
     ```
   - Always cancel deletion confirmation prompts and never pass `--yes` during
     permission inquiries. For any approved refused write arm, export the local
     save with `cirrove export-save` to `$TRIAL_ROOT/refs/` and verify both
     local export integrity and unchanged owner bytes across a restart of
     `$ISOLATED_DAEMON_PID`.

---

## Clean teardown of the isolated trial daemon

Always stop the isolated trial daemon by its recorded PID (never `pkill -f cirrove`)
and verify the mount detached before moving any temporary trial directory:

```bash
kill -TERM "$ISOLATED_DAEMON_PID"
wait "$ISOLATED_DAEMON_PID"
findmnt -R -T "$TRIAL_ROOT"
fuser -m "$TRIAL_ROOT" || true
```
