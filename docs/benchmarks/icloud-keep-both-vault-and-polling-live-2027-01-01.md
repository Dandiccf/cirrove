# iCloud Drive Keep Both, vault self-healing, idle polling and session-retry live validation, 1 January 2027

Pre-registered isolated live trial covering the PR `#166` iCloud Drive advancements against real Apple CloudDocs ([machine-readable record](icloud-keep-both-vault-and-polling-live-2027-01-01.json)).

## Question, arms and predictions

- **Question**: Do Cirrove's PR `#166` iCloud Drive enhancements — ordinary-file **Keep both copies** (`cirrove keep-both --check` and `cirrove keep-both`), `owner.lock`-verified `.icloud-session.pending` self-healing, idle root-polling quiescence (`wastebasket()` cached-only check), `cirrove open-in-browser` live CloudDocs item verification, and pre-dispatch session-rejection mutation retry — behave as specified against real Apple CloudDocs in an isolated Btrfs workspace?
- **Isolation and measurement discipline**:
  - Private `0700` workspace `/home/dandiccf/.cache/cirrove-icloud-live-20270101` with `TMPDIR` and `SQLITE_TMPDIR` at `/home/dandiccf/.cache/cirrove-icloud-live-20270101/tmp`, verified as `btrfs` via `findmnt` (no `tmpfs`).
  - No concurrent compilation during any live arm. Production host service (`cirroved.service`), `~/.local/state/cirrove`, and `~/Cloud/*` remained untouched throughout the isolated trial.
  - Cloud mutations were explicitly authorized by the account owner and strictly confined to one fresh UUID-named disposable test folder `Cirrove-Live-20270101-ee00127770/`. No pre-existing user files or documents were modified, moved or deleted.
  - Initial source revision: `33575124` (`cirrove` SHA-256 `70a991e78f47cf593d9b16df8c4d25e67c7526fe41e44b9578e8dd5cca6ed540`, `cirroved` SHA-256 `75cad9e538e9c2ce3a56e438f122defe04c70506eab7a9305f62f44db4f669e3`); rebuilt after the Arm 1 two-identity CloudDocs replacement fix (`cirrove` SHA-256 `d9d624f78ffdd768c5085506dcf385d19a043442f315691ff20cd07855b48b1a`, `cirroved` SHA-256 `9109e46ec9a601e602635bcc6a7458f4456c444d1c6ca70d35107614cb340eab`).

### Registered payload digests

| Payload | Bytes | SHA-256 |
| --- | ---: | --- |
| `icloud_v1_initial.bin` | 4,109 | `cf1c3e840d9dfaf83229b43fe24c942c2db170500813d0d61a9550c0f1ee93e1` |
| `icloud_v2_competing_remote.bin` | 4,237 | `74d69b95bd13232dea57f21f2b41f487c75699eef40a56c5777b5f6e15c348e1` |
| `icloud_local_conflict.bin` | 4,381 | `5f5149d281478fbe30554c098e31d05d7f30c36983ded8d875218e3a510b8770` |
| `icloud_movable_file.bin` | 1,031 | `8256889e4b7af9f696e7ea74787f4003a98856886475ccb0ccd38fc7ec4adf53` |

## Measured results, 1 January 2027

### Arm 1 — Live ordinary-file conflict & `cirrove keep-both --check` / `cirrove keep-both`: **PASS (after two-identity CloudDocs replacement fix)**

- **Live defect caught and fixed during Arm 1 Run 1**:
  - After uploading `report.txt` (`4,109` B, `cf1c3e84...`) and pinning a writable handle on `mount_a2` to `etag = iogj::iogi`, independent `mount_b2` uploaded competing `icloud_v2_competing_remote.bin` (`4,237` B, `74d69b95...`) via Cirrove's two-identity CloudDocs handoff — moving predecessor `FILE::com.apple.CloudDocs::0FB8EC80-1449-49B5-85C9-D3437791210D` into `TRASH_ROOT` (`report 3.txt`) and publishing a new `FILE` UUID at `report.txt`. (An earlier `SIGTERM` during `mount_b`'s replacement also exercised live `verify_required` replacement reconciliation cleanly on restart.)
  - Closing `mount_a2`'s local edit (`4,381` B, `5f5149d2...`) produced `failed_uploads = 1` (`UploadState::Conflict` on `4026a495-e258-4c9d-b3d1-3aa5c3af7c64` followed by linear successor `765dc977-4262-4e25-a341-9838adf8757b`) without overwriting remote `v2`, and survived a daemon restart with `cirrove export-save` reproducing exact `5f5149d2...` bytes.
  - However, in Run 1 `cirrove keep-both --check` and `cirrove keep-both` returned `Passed preliminary checks: 0` (`Other or incomplete checks: 1`) while safely preserving both local generations and their export UUIDs: `Manager::keep_both_candidates` called `ICloudDrive::node(item)` on the retired predecessor UUID (`0FB8EC80...`), which now sat in `TRASH_ROOT` (`ProviderError::NotFound`).
  - Reproduced `RED` first in `mounted_keep_both_rescues_two_identity_replacement_and_refuses_deleted_or_package_successor` ([icloud_mounted_folders.rs](../../crates/cirrove-service/tests/icloud_mounted_folders.rs)), then added `ReadProvider::active_child_by_name` ([provider.rs](../../crates/cirrove-icloud/src/provider.rs), 1 folder listing, 0 sibling package downloads) and a 10s/15s CloudDocs `keep-both` budget in [manager.rs](../../crates/cirrove-service/src/manager.rs) and [lib.rs](../../crates/cirrove-service/src/lib.rs) so a `NotFound` predecessor resolves a unique active ordinary `FILE` successor at `(expected_parent, expected_name)` (still requiring `validate_write_target` `Data` representation and a live non-package destination folder, while refusing plain deletions, folders, and `package_token` bundles).
- **Arm 1 Run 2 result**: Against the retained durable conflict in `run_a2`, `cirrove keep-both --check` reported `Refused saves examined: 1, Passed preliminary checks: 1, Other or incomplete checks: 0` without retiring either export UUID. `cirrove keep-both` coalesced the `0`-byte intermediate generation and `4,381`-byte final generation into `report (conflicted copy 2027-01-01).txt`, uploaded all `4,381` bytes to real Apple CloudDocs, retired both resolved export UUIDs, and matched both `report.txt` (`74d69b95bd13232dea57f21f2b41f487c75699eef40a56c5777b5f6e15c348e1`) and `report (conflicted copy 2027-01-01).txt` (`5f5149d281478fbe30554c098e31d05d7f30c36983ded8d875218e3a510b8770`) byte-for-byte on an independent cold mount (`run_c2`). As documented under the abandoned-Stage boundary, the conflicted attempt's `staged-by-cirrove-4026a495-e258-4c9d-b3d1-3aa5c3af7c64.txt` remained until explicit folder teardown.

### Arm 2 — Live `SealedSessionVault` `.icloud-session.pending` self-healing: **PASS**

- Before restarting `run_a2` (`poll_seconds = 10`), a `0600` orphaned `.icloud-session.pending` remnant was planted inside the isolated account directory.
- Live Apple DriveWS (`p43-drivews.icloud.com`) returned `Set-Cookie` headers during scheduled root polling, triggering `OwnedSealedSession::store` under `owner.lock`. Rather than wedging polling with `ProviderError::Unavailable`, `OwnedSealedSession::store` atomically rotated `.icloud-session.pending` to `.icloud-session.pending.quarantined` with **identical `(st_dev, st_ino)` and SHA-256** while keeping feed health `ready`.

### Arm 3 — Idle root-polling quiescence (`wastebasket()`) & `Open in Browser`: **PASS**

- On the host's `0.8.0` service, `wastebasket()` kept `directory_freshness.active == 1` continuously while idle. On the isolated `1.0.0-dev` mount, `directory_freshness.active` started at `1` right after directory access and dropped to **`0`** after 65 seconds of idle across 13 five-second Manager status cycles while feed health stayed `ready`.
- `cirrove open-in-browser --print-only` verified active CloudDocs identities for `report.txt`, `report (conflicted copy 2027-01-01).txt`, and `Cirrove-Live-20270101-ee00127770/` against live Apple DriveWS and printed `https://www.icloud.com/iclouddrive/`.

### Arm 4 — Live Apple DriveWS session rejection + pending folder mutation retry & teardown: **PASS**

- Using an ephemeral keyring UUID and an AEAD-valid `cookies: []` `SessionSnapshot` in isolated `run_a4` (never reading or modifying the host's real credentials or session), live Apple DriveWS rejected unauthenticated requests and transitioned `run_a4` to `state = "sign_in_required"`.
- While unauthenticated, an ordinary file `unlink` failed closed at `admit_write_path` with `EIO` (preventing unverified `package_token` mutations), while mounted folder rename (`sub` -> `sub_renamed`, `78a0019c-fba7-47ab-adcf-9cd1327c9582`) and empty-folder removal (`rmdir empty_dir`, `5da690fa-391c-4916-ada1-e2e3fa736f1d`) entered `MutationState::Failed` with `create_not_sent = true` and **zero `NeedsReview` rows**.
- Restoring the valid sealed session and running `cirrove retry-stuck --label icloud` (`2 change(s) will be tried again`) completed both folder mutations to `applied`. An independent cold mount (`run_d`) verified `empty_dir` was removed and `sub_renamed/child.bin` matched `8256889e4b7af9f696e7ea74787f4003a98856886475ccb0ccd38fc7ec4adf53` (`1,031` B).
- Note on remaining boundary: Arm 4 exercised genuine live Apple DriveWS rejection of an isolated unauthenticated sessionjar, not multi-day natural Apple cookie expiration.
- **Full teardown**: All test files (including `staged-by-cirrove-4026a495...`) and `Cirrove-Live-20270101-ee00127770/` were unlinked/removed to iCloud Trash (`0` failed uploads, `0` stuck changes), confirmed absent from the drive root on a final cold mount (`run_e`), the ephemeral keyring entry was cleared, and the host `cirroved.service` remained `ready` and mounted throughout.
- **Documentation, UI & screenshot updates**: Promoted iCloud Drive from `Experimental` to `Preview` across GTK4 (`connect.rs`, `po/cirrove.pot`, `po/de.po`), CLI (`cirrove.rs`), `site/index.html`, `README.md`, `docs/compatibility.md`, `docs/user-guide.md`, `docs/desktop.md`, `docs/folio.md`, `docs/strata.md`, `docs/roadmap.md`, `docs/architecture.md`, `docs/icloud-write-integration.md`, and `packaging/omarchy/io.github.dandiccf.cirrove/README.md`, and re-rendered the `@2x` toolkit showcase screenshots with an active synthetic `Orchard-iCloud` mount while keeping undocumented-transport and fixture-only limits explicit.
