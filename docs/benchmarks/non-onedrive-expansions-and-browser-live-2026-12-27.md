# Non-OneDrive cloud expansions and Open in browser live validation, 27 December 2026

Pre-registered isolated live trials covering the post-`0.6.0` provider expansions and `#117` (`Open in browser`) prior to tagging `v1.0.0` ([machine-readable record](non-onedrive-expansions-and-browser-live-2026-12-27.json)).

## Question, arms and predictions

- **Question**: Do the four non-OneDrive cloud expansions — Nextcloud Chunked Upload v2 (`> 10 MiB`), Google Slides (`.gslides`) read-only export packages and mounted ordinary-folder rename/move, iCloud Drive mounted ordinary-folder rename/move (including relocation into the drive root), and Dropbox ID-bound nested `mkdir`, two-step case-only rename and mounted folder rename/move — together with `cirrove open-in-browser` (`#117`) behave as specified against real servers and live accounts in isolated Btrfs workspaces?
- **Isolation and measurement discipline**:
  - Private `0700` workspace `/var/tmp/cirrove-live-20261227` with `TMPDIR` and `SQLITE_TMPDIR` at `/var/tmp/cirrove-live-20261227/tmp`, verified as `btrfs` via `findmnt` (no `tmpfs`).
  - No concurrent compilation during any arm. Production host service (`cirroved.service`), `~/.local/state/cirrove`, and `~/Cloud/*` remain untouched throughout the isolated trials.
  - Cloud mutations are explicitly authorized and confined to one fresh UUID-named disposable test folder per account. No pre-existing user files or documents are modified, moved or deleted.
  - Initial source revision: `115fc2cb` (`cirrove` SHA-256 `13850f0ca9c71ccc2ddabbc271316c321ac8c6ba6c927f3c75692dfda54a794f`, `cirroved` SHA-256 `f88a86bd2bff9d7975d816c549bb649fc6fdf0013f5f0fc24dc566c173566fbf`); rebuilt after the Arm 3 folder-Trash ETag fix (`cirrove` SHA-256 `4a23f8e16f1d4d243fce22be30a4089991b36de3f75804f8006b9e8fc5632267`, `cirroved` SHA-256 `0d542cd3d742349c52a0da8aacb842968138258358e2ebd79bbb04de82c4e91d`).

### Registered payload digests

| Payload | Bytes | SHA-256 |
| --- | ---: | --- |
| `nc_chunked_25m.bin` | 26,214,437 | `033341d8813b3bff373ee12064d69b78d5488f82e84815f40c0a7f7564e523cc` |
| `nc_replace_local.txt` | 4,096 | `ad81247d8475b541c2cf5be3803231a652fdfa91c99e199f866b9c50acc15b36` |
| `nc_conflict_local.txt` | 128 | `b664b45d46c1abf1cc8a6cfbf9cd9174f134414829cb3eeefb4c58b1f05d0061` |
| `nc_conflict_remote.txt` | 128 | `fdb105642683a41cd839ccde2e9861193b40d4c68e8b567cfc256fd76a0d5f79` |
| `google_acct_a_file.bin` | 65,537 | `65700470e30ee79c1f8f4962e73112fc9077ca088bfc817996f5ba901d910dae` |
| `google_acct_b_file.bin` | 65,537 | `5f33180ece607dccb9d916280f1e8db3e54929f01d0a27d0e9595e0049563fe3` |
| `icloud_folder_file.bin` | 32,771 | `8c15353b6e6469caf9e0213d596936329fb10505388063bb83db05cca053f687` |
| `dropbox_initial_file.bin` | 131,079 | `16d8bcf8fc299e822445b36a2fdf13bc05f28ee7a81b7a856f3095804e97435b` |
| `dropbox_replaced_file.bin` | 147,461 | `92712166b7412cd847ea81f0b5c83c9135b247605053fbbf9d1bcd6a306aa81e` |

### Arms and written predictions

1. **Arm 1 — Isolated Podman Nextcloud 34.0.7 (`docker.io/library/nextcloud:34.0.7-apache`)**:
   - *Prediction*: Writable enrollment succeeds via Login Flow v2 and `Depth: 0` `check_home`. Creating `nc_chunked_25m.bin` (`26,214,437` B) uploads three chunks and commits `.file` via `MOVE` with `Overwrite: F` (no `HTTP 412` from SabreDAV), matching the registered SHA-256 across independent WebDAV download and daemon restart. Conditional `PUT` replaces an ordinary file, while a competing remote edit (`nc_conflict_remote.txt`) against an offline local edit (`nc_conflict_local.txt`) produces an exportable local `conflict` without overwriting remote bytes. Nested `mkdir`, file rename/move and `unlink` to `Deleted files` succeed; mounted folder `rename` and `rmdir` fail with `EOPNOTSUPP`; and `cirrove open-in-browser --print-only` prints `https://127.0.0.1:<port>/f/<fileid>`.
2. **Arm 2 — Isolated Google Drive (`google` Personal My Drive & `Cirrove-Calista` Workspace My Drive)**:
   - *Prediction*: Both accounts create nested folders, rename a populated folder in place, and move it across parents while preserving child file SHA-256 and raw Drive folder titles (without `[id]` suffix corruption). A Google Slides presentation renders as `<Title> [<id>].gslides` with `Open in Google.url` and valid `PPTX`, `PDF` and `ODP` exports whose repeat reads match by SHA-256, while package rename returns `EOPNOTSUPP`. `cirrove open-in-browser --print-only` returns verified Google HTTPS URLs for files, folders and native package/format paths without materializing cold exports.
3. **Arm 3 — Isolated iCloud Drive (`icloud`)**:
   - *Prediction*: Creating nested folders, saving `icloud_folder_file.bin` (`32,771` B) inside the child folder, renaming the populated folder in place, moving it across parents, moving it into the drive root (`inode == 1`) under a unique run-owned name, and moving it back into the disposable parent folder all settle cleanly without folder-ETag self-conflict and preserve exact child bytes. `cirrove open-in-browser --print-only` returns the typed unsupported-provider refusal without touching cold packages.
4. **Arm 4 — Isolated Dropbox Home (`cirrove connect-dropbox --write-access`)**:
   - *Prediction*: Browser OAuth PKCE enrollment mounts the writable Dropbox home. ID-bound nested `mkdir -p`, file creation (`131,079` B) and replacement (`147,461` B), offline pin across restart, two-step case-only file and folder renames, and populated folder rename and cross-parent move all settle cleanly with exact SHA-256 readback; `rmdir` returns `EOPNOTSUPP`; and `cirrove open-in-browser --print-only` returns verified `https://www.dropbox.com/...` URLs.

## Measured results, 27 December 2026

### Arm 1 — Isolated Podman Nextcloud 34.0.7 (`34.0.7.2`): **PASS**

- **Enrollment & mount**: `cirrove connect-nextcloud --write-access` completed Login Flow v2 and `Depth: 0` `check_home` over HTTPS (`SSL_CERT_FILE` bound to an ephemeral local CA with SKI/AKI extensions), mounting writable on Btrfs.
- **Chunked Upload v2 (`> 10 MiB`)**: Writing `nc_chunked_25m.bin` (`26,214,437` bytes) through FUSE dispatched `1` staging `MKCOL`, `3` chunk `PUT` requests, and `1` assembly `MOVE .../uploads/<user>/<id>/.file` returning `HTTP 201 Created` (`0` `HTTP 412` responses). Both an independent WebDAV `GET` and a post-restart FUSE readback matched `033341d8813b3bff373ee12064d69b78d5488f82e84815f40c0a7f7564e523cc` byte-for-byte.
- **Replacements, conflicts, moves & Deleted files**: Atomic editor replacement (`4,096` B, `ad81247d...`), cross-folder file move, and `unlink` to Nextcloud `Deleted files` (`PROPFIND /remote.php/dav/trashbin/...`) succeeded. An offline local edit (`nc_conflict_local.txt`, `128` B) followed by a competing remote WebDAV `PUT` (`nc_conflict_remote.txt`, `128` B) transitioned to `conflict` on reconnect without overwriting remote bytes, and `cirrove export-save --offline` reproduced `b664b45d46c1abf1cc8a6cfbf9cd9174f134414829cb3eeefb4c58b1f05d0061` byte-for-byte.
- **Folder gates & `open-in-browser`**: Nested `mkdir` succeeded; mounted folder `rename` and `rmdir` both returned `EOPNOTSUPP` (`errno 95`). `cirrove open-in-browser --print-only` printed verified `https://127.0.0.1:18443/f/<id>` URLs for both file and folder. Container and temporary keyring credentials were removed at teardown.

### Arm 2 — Isolated Google Drive (`google` Personal & `Cirrove-Calista` Workspace): **PASS**

- **Mounted folder rename & cross-parent move (both accounts)**: Both personal My Drive (`65700470...`, `65,537` B) and Workspace My Drive (`5f33180e...`, `65,537` B) created nested folders, renamed a populated folder in place, and moved it across parents with `0` failed uploads and `0` stuck changes. On both accounts, a pure cross-parent move of a remotely seeded folder (`RemoteSub [<id>]`) kept its raw Google Drive v3 `name` equal to `"RemoteSub"` without baking the display `[id]` suffix into remote metadata.
- **Google Slides (`.gslides`) read-only exports**: A run-owned presentation in the disposable Workspace folder rendered as `<Title> [<id>].gslides` containing `ODP`, `Open in Google.url`, `PDF` and `PPTX`. Renaming the package directory returned `EOPNOTSUPP`. Lazy mounted reads produced valid archives and PDF output with identical repeat-read digests:
  - `PPTX/Presentation.pptx`: `32,110` bytes (`20fd66963988bbcaeedb4cdbc02fdf5c6d418c8a91a4346f2d62ddab89d9f308`, ZIP containing `ppt/presentation.xml`)
  - `PDF/Presentation.pdf`: `1,307` bytes (`fe94c3d91c17e59443141aa70cafbf99640a60ddd8945816d7746a8b9be2409b`, `%PDF-` header)
  - `ODP/Presentation.odp`: `11,553` bytes (`e62192887bea3b044724fa50ae71206c21a4e1c9549bb347e807260ba7192bed`, ODF `opendocument.presentation` + `content.xml`)
- **`open-in-browser` & cold-export guard**: `cirrove open-in-browser --print-only` returned verified `https://drive.google.com/...` URLs for ordinary files (`https://drive.google.com/open/...`), folders (`https://drive.google.com/drive/folders/...`), `.gslides` package directories, and uncached `PPTX/` format directories while adding **zero** files to the content cache. Note: Google's `webViewLink` for newly created binary files and presentations uses `https://drive.google.com/open?...` on `drive.google.com`, which passes `validate_browser_url`. All run-owned items were removed cleanly.

### Arm 3 — Isolated iCloud Drive (`icloud`): **PASS (after folder-Trash ETag fix)**

- **Live defect caught and fixed during Arm 3 Run 1**:
  - In Run 1, nested folder creation, `32,771`-byte file upload (`8c15353b...`), same-parent populated folder rename, cross-parent combined move+rename, moving the nested populated folder **into the drive root (`inode == 1`)** and back out, `open-in-browser` refusal (`unsupported_provider`), and post-restart FUSE readback all passed on the first attempt.
  - During final cleanup (`unlink` of `payload.bin` followed immediately by `rmdir` of `child-returned` and `src`), `remove_folder` transitioned to `MutationState::Conflict` (`stuck_changes = 1`). Inspection of the isolated SQLite journal showed that Apple CloudDocs advances an enclosing folder's `etag` when a direct child is trashed or moved out — the symmetric counterpart to the child-addition ETag bump already handled by `ICloudFolderRename` and `ICloudFolderMove`.
  - Reproduced `RED` first in `mounted_emptied_folder_removal_succeeds_after_child_unlink_or_move_bumps_folder_etag` ([icloud_mounted_folders.rs](../../crates/cirrove-service/tests/icloud_mounted_folders.rs)), then updated [folder_trash.rs](../../crates/cirrove-icloud/src/folder_trash.rs) and [folders.rs](../../crates/cirrove-service/src/icloud_writes/folders.rs) so `RemoveFolder` yields to active folder writers, captures the folder's live CloudDocs `etag` immediately before verifying `children.is_empty()`, and passes that observed `etag` to `send_trash` (preserving atomic `ETAG_CONFLICT` rejection if another client adds a child concurrently).
- **Arm 3 Run 2 result**: Passed all 8 steps end-to-end on real Apple CloudDocs — first removing Run 1's four empty folders to iCloud Trash without conflict, then completing nested `mkdir`, `32,771`-byte upload, same-parent folder rename, cross-parent folder move+rename, move into the drive root (`inode == 1`), move back out of the drive root, `open-in-browser` refusal, post-restart remount SHA-256 verification (`8c15353b6e6469caf9e0213d596936329fb10505388063bb83db05cca053f687`), and full `unlink` + `rmdir` teardown with `0` failed uploads and `0` stuck changes.

### Arm 4 — Isolated Dropbox Home (`cirrove connect-dropbox --write-access`): **PASS**

- **Enrollment & mount (second independent Dropbox account)**: Connected via browser OAuth PKCE (`cirrove connect-dropbox --write-access` over Tailscale SSH port forwarding of loopback port `53683`) into an isolated Btrfs workspace; mounted writable and indexed `992` existing items cleanly while confining all writes to a fresh disposable folder `Cirrove-Live-20261227-4633e97413/`.
- **ID-bound nested `mkdir`, file create/replace & offline pin**: Created a three-level nested folder tree (`<run_tag>/src/notes` and `<run_tag>/dst`) via safe ID-bound root staging (`/.cirrove-mkdir-…` -> `move_v2`), uploaded `dropbox_initial_file.bin` (`131,079` B, `16d8bcf8...`), atomically replaced it with `dropbox_replaced_file.bin` (`147,461` B, `92712166b7412cd847ea81f0b5c83c9135b247605053fbbf9d1bcd6a306aa81e`), and pinned the file offline.
- **Two-step ID-bound case-only renames & mounted folder moves**: Renamed `report.txt` -> `Report.txt` and `notes` -> `Notes` (two-step ID-bound `.cirrove-case-…` path), then renamed `Notes` -> `Notes-Renamed` and moved the populated folder across parents (`src/Notes-Renamed` -> `dst/Notes-Renamed`) with `0` failed uploads and `0` stuck changes. `rmdir` on `src` returned `EOPNOTSUPP` (`errno 95`).
- **`open-in-browser`, restart & teardown**: `cirrove open-in-browser --print-only` returned verified `https://www.dropbox.com/home/...` URLs for both `Report.txt` and `Notes-Renamed`. Across a daemon restart, the relocated folder tree, exact `147,461`-byte SHA-256 payload, and offline pin survived intact. Unlinked `Report.txt` through the mount and deleted only the verified-empty disposable test folder tree.
