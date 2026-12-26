# SharePoint lockdown, nameless move rights and root signals, 26 December 2026

Pre-registered live isolated trials in the dedicated Microsoft 365 test tenant,
continuing [microsoft-folder-only-2026-12-24.md](microsoft-folder-only-2026-12-24.md),
[microsoft-folder-relocation-2026-12-24.md](microsoft-folder-relocation-2026-12-24.md)
and [microsoft-root-menu-2026-12-25.md](microsoft-root-menu-2026-12-25.md).

## Isolation and safety boundaries

- **Accounts and tenant**: Only the two dedicated test users (`A` and `B`) and
  isolated test SharePoint libraries from the 24–25 December baseline. Verify
  tenant, user and primary drive identities against the recorded baseline before
  any mutation.
- **Host isolation**: Private D-Bus session, unlocked disposable Secret Service
  keyring, private state and socket directories, and Btrfs-backed `TMPDIR` and
  `SQLITE_TMPDIR` verified with `findmnt` and
  `scripts/verify-onedrive-1.0-live-gates.py`. Production paths under
  `~/.local/state/cirrove`, `~/.config/cirrove`, `~/Cloud/Cirrove-OneDrive` and
  `/run/user/<uid>/cirrove` are never read or touched.
- **Redaction**: Record only role aliases (`A`, `B`), HTTP status codes,
  effective-permission booleans (`Add`, `Edit`, `Delete`), byte lengths and
  comparison outcomes. Never record tokens, URLs, tenant or item UUIDs, email
  addresses or raw provider bodies.
- **Stop conditions**: Stop immediately without retrying any dispatched write if
  an identity mismatches the baseline, an unexpected item appears, an interactive
  sign-in presents an anti-bot challenge, or a conditional write returns an
  ambiguous response. Restore every temporary SharePoint site feature or custom
  permission level to its baseline state before concluding.

---

## Trial 1 — Folder-only share under SharePoint `Limited-access user permission lockdown mode` (`M4` denied-root check)

### Question and endpoint

When SharePoint site-collection feature `ViewFormPagesLockDown`
(*Limited-access user permission lockdown mode*, feature ID
`7c637b23-06c4-472d-9a9a-7c175762c5c4`) is enabled on the isolated restricted
SharePoint site where recipient `B` holds only a direct folder grant on
`Cirrove-Shared-1` (and no site-level Visitor or Member role), what HTTP status
codes does Microsoft Graph v1.0 return to `B` for:

1. `GET /drives/{id}/root`
2. `GET /drives/{id}/root/children`
3. `GET /drives/{id}/root/delta`
4. `GET /drives/{id}/items/{privateSiblingId}`
5. `GET /drives/{id}/items/{sharedFolderId}/children` and child content download?

If (2) or (3) returns `HTTP 403` while (5) returns `HTTP 200` with exact marker
bytes, mount `B` on a fresh Btrfs-backed Cirrove profile, verify
`linked_updates_unavailable`, read and pin the shared child, restart offline in
an isolated loopback-only network namespace, verify pinned bytes and negative
controls, and re-verify online recovery.

### Arms

- **Arm 1a (Baseline control, lockdown feature inactive)**: Record `B`'s five
  Graph responses before changing site features.
- **Arm 1b (Lockdown feature active)**: Owner `A` enables feature
  `7c637b23-06c4-472d-9a9a-7c175762c5c4` on the isolated test site collection
  only, confirms activation, and repeats `B`'s five Graph probes (plus mounted
  Cirrove verification if root/delta refuses while the shared folder succeeds).
- **Cleanup**: Owner `A` deactivates the feature if Arm 1a had it inactive and
  confirms baseline restoration.

### Prediction

Activating `ViewFormPagesLockDown` strips `ViewFormPages` and `UseRemoteAPIs` /
application-page browse rights from `Limited Access` principals in SharePoint.
Two competing outcomes are plausible on Graph v1.0:
- **Outcome H1**: Graph refuses `B` at `/drives/{id}/root/children` and/or
  `/drives/{id}/root/delta` (`HTTP 403`) while `/items/{sharedFolderId}/children`
  still succeeds (`HTTP 200`), exercising Cirrove's live denied-root path.
- **Outcome H2**: Graph either continues serving a security-trimmed empty
  `HTTP 200` root or refuses `Limited Access` across both root and subfolder
  endpoints (`HTTP 403`), confirming that delegated `Files.Read*.All` cannot
  produce a `403` root alongside a `200` child folder via SharePoint site
  lockdown.

---

## Trial 2 — Nameless cross-parent `PATCH` moves and file-vs-parent `Edit` isolation (`M4` effective item permissions)

### Question and endpoint

Continuing [microsoft-folder-relocation-2026-12-24.md](microsoft-folder-relocation-2026-12-24.md):

- **Sub-question 2a (`PATCH` omitting `"name"`)**: Earlier cross-parent moves
  always sent `{"parentReference": {"id": ...}, "name": ...}` and failed with
  `HTTP 403` when the source had `Delete` without `Edit`, even when `"name"` was
  unchanged. If `"name"` is omitted completely from the conditional `PATCH`
  payload (`If-Match` + `{"parentReference": {"id": "<destId>"}}`), does
  SharePoint still require `Edit` alongside `Delete` on the source file?
- **Sub-question 2b (File `Edit + Delete` vs read-only source parent)**: Earlier
  inherited trials varied the file mask and its source parent mask together. If
  an ordinary file carries direct `Write` (`Edit + Delete`) inside a `Read`-only
  parent folder (`Add = false`, `Edit = false`, `Delete = false`), does a
  cross-parent move to a writable sibling folder (`Add = true`) succeed while an
  in-place rename inside the `Read`-only parent fails (`HTTP 403`)?

### Arms and prediction

- **Arm 2a**: In a fresh synthetic subtree on the isolated rename library, test
  2 files with source `Delete`-only (no `Edit`) and 2 files with source
  `Edit + Delete`, moving each to a direct-`Write` destination (`Add` present)
  via conditional `PATCH` **omitting `"name"`**.
  - *Prediction*: SharePoint checks `EditListItems` + `DeleteListItems` on any
    `parentReference` relocation regardless of whether `"name"` is serialized,
    yielding `2 × 403` for `Delete`-only (`0/2` versions changed) and `2 × 200`
    for `Edit + Delete` (`2/2` versions changed).
- **Arm 2b**: In a fresh `Read`-only parent folder (`Add = Edit = Delete = false`),
  create 4 synthetic files granted direct `Write` (`Edit + Delete = true`).
  Attempt 2 in-place conditional renames inside the `Read`-only parent and 2
  cross-parent moves to a writable sibling destination (`Add = true`).
  - *Prediction*: `2 × 403` for in-place renames (parent lacks `Add`, `0/2`
    versions changed) and `2 × 200` for cross-parent moves (`2/2` versions
    changed), isolating file `Edit + Delete` + destination `Add` from source-parent
    `Edit`/`Delete`.

---

## Trial 3 — SharePoint library-root `Add` preflight signals (`M4` root mask omission)

### Question and endpoint

Continuing [microsoft-root-menu-2026-12-25.md](microsoft-root-menu-2026-12-25.md):
`GET /drives/{id}/root?$expand=listItem($select=id,effectiveBasePermissions)`
returns no `listItem` on SharePoint document-library roots. Across the four
established user/library pairs (`A` and `B` on the team library and on the
restricted library), test read-only `GET` probes using the existing Microsoft
Graph delegated token (`Files.ReadWrite.All`):

1. `GET /drives/{id}?$select=id,driveType,quota&$expand=list($select=id,list)`
2. `GET /drives/{id}/list?$select=id,displayName,list,operations`
3. `GET /drives/{id}/list?$expand=drive` / OData `$select=effectiveBasePermissions`
4. SharePoint REST `GET /_api/web/lists(guid'<listId>')/effectiveBasePermissions`
   with the Graph token (testing audience enforcement) vs whether a separate
   SharePoint resource audience (`https://<tenant>.sharepoint.com/.default`) is
   required.

### Prediction

- Graph v1.0 `list` resources do not expose `effectiveBasePermissions` on the
  list container itself (`effectiveBasePermissions` exists on `listItem` in
  Graph v1.0, not on `list`), though `/drives/{id}/list` may distinguish `Limited Access`
  (`403`/`404`) from site-level `Read`/`Write` (`200`).
- SharePoint REST `/_api/web/lists(...)/effectiveBasePermissions` rejects a
  Graph-audience token (`401` audience mismatch) and requires a SharePoint
  resource token, which Cirrove's single-resource Graph OAuth grant does not
  hold without requesting a second audience.

---

## Execution status and measured results

Following explicit owner authorization to complete standard RFC 6238 TOTP MFA
enrollment on the two dedicated test accounts (`A` and `B`, with TOTP secrets
retained solely in private `0600` local storage and ephemeral OAuth tokens wiped
after completion), all three pre-registered trials executed on 26 December 2026
on Btrfs-backed temporary storage (`TMPDIR` and `SQLITE_TMPDIR` verified via
`findmnt`). Both user and primary Business drive identities matched the 24
December baseline before any mutation.

### Trial 1 results — SharePoint `ViewFormPagesLockDown` and broken library-root inheritance

1. **Existing restricted library (`Arm 1a` -> `Arm 1b` -> `Arm 1c`)**:
   - In `Arm 1a` (before activating `ViewFormPagesLockDown`), recipient `B`
     received `HTTP 200` on `root` (`childCount: 2`), `root/children` (`1` entry,
     excluding the private sibling), `items/{rootId}/children` (`1` entry),
     `root/delta` (`3` entries), and `items/{sharedFolderId}/children` (`1`
     entry); `HTTP 404` on the private sibling; `HTTP 302 -> 200` on the shared
     child (`46` bytes, exact match); and `shortcut_present: true` in `B`'s
     personal root delta.
   - Owner `A` activated site-collection feature
     `7c637b23-06c4-472d-9a9a-7c175762c5c4` (`ViewFormPagesLockDown`) via
     SharePoint REST (`HTTP 200`, confirmed active in `_api/site/features`).
     Inspecting `_api/web/roledefinitions` confirmed that `Limited Access`
     (`RoleTypeKind: 1`) dropped from baseline `High: 48, Low: 134287360` to
     `High: 16, Low: 134283264` (stripping `UseRemoteAPIs` `High 0x20` and
     application-page bit `Low 0x1000`).
   - In `Arm 1b` (feature active), `B`'s seven Graph responses on the existing
     library were unchanged (`root`, `root/children`, `items/{rootId}/children`
     and `root/delta` all `HTTP 200`; private sibling `404`; shared folder `200`;
     child download `46` bytes, exact match).
2. **Fresh disposable library created under active `ViewFormPagesLockDown` with broken root inheritance and a 2-level nested folder grant**:
   - To rule out pre-lockdown `Limited Access` caching and top-level shared
     children, owner `A` created a fresh document library while
     `ViewFormPagesLockDown` was active and called `breakroleinheritance` with
     `copyRoleAssignments=false, clearSubscopes=true` (`HTTP 200`).
   - **Pre-share control**: Before any grant on the new library, `B` received
     `HTTP 403` on `root`, `HTTP 403` on `root/children`, and `HTTP 403` on
     `root/delta`.
   - Owner `A` created a root private sibling (`25` bytes), an unshared outer
     folder (`PrivateOuter`), a nested child folder (`SharedNested`) and a
     nested marker (`42` bytes) inside `SharedNested` (`4 × HTTP 201`), then
     granted `B` direct `read` on `SharedNested` alone (`HTTP 200`,
     `sendInvitation: false`).
   - **Post-share under active lockdown**:

     | Graph v1.0 endpoint (`B`) | Pre-share | Post-share (`ViewFormPagesLockDown` active) |
     | --- | --- | --- |
     | `GET /drives/{id}/root` | `403` | `200` (`childCount: 2`) |
     | `GET /drives/{id}/root/children` | `403` | `200` (`0` entries, no `nextLink`) |
     | `GET /drives/{id}/root/delta` | `403` | `200` (`1` entry: root only) |
     | `GET /drives/{id}/items/{privateSiblingId}` | — | `404` |
     | `GET /drives/{id}/items/{privateOuterId}/children` | — | `404` |
     | `GET /drives/{id}/items/{sharedNestedId}/children` | — | `200` (`1` entry) |
     | `GET /drives/{id}/items/{markerId}/content` | — | `302 -> 200` (`42` bytes, exact match) |

   - **Restoration (`Arm 1c`)**: Owner `A` deactivated
     `7c637b23-06c4-472d-9a9a-7c175762c5c4` (`HTTP 200`), confirmed its removal
     from `_api/site/features`, confirmed `Limited Access` returned to
     `High: 48, Low: 134287360`, and verified `Arm 1c` matched `Arm 1a`.

**Conclusion (`Trial 1`)**: Confirms **Outcome H2**. Under delegated
`Files.Read.All` / `Files.ReadWrite.All`, Microsoft Graph v1.0 does not enforce
SharePoint's `UseRemoteAPIs` / `ViewFormPages` bits on drive-root enumeration:
sharing even a 2-level nested folder on a broken-inheritance library under
active `ViewFormPagesLockDown` converts `403` root and delta responses into
security-trimmed empty `200` responses. Because no live `HTTP 403` denied root
occurred alongside a readable shared folder, the M4 denied-root checkbox remains
open.

---

### Trial 2 results — Nameless cross-parent `PATCH` moves and file-vs-parent `Edit` isolation

Owner `B` created a fresh container subtree on the isolated rename library (`4`
folders, `10` synthetic files, `5` direct `write` grants to `A`; baseline
library role `Read` verified as `Add = Edit = Delete = false`). Every dispatched
conditional `PATCH` (`If-Match: <orig_etag>`) ran once without retry, and `B`
independently verified every item's parent, name, ID, version transition and
exact downloaded bytes after each arm and after final restoration.

| Arm | Items | `"name"` in `PATCH` | File rights (`A`) | Source parent rights (`A`) | Destination rights (`A`) | HTTP responses | Versions changed |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **2a (`Delete` only)** | `2` files | Omitted (`false`) | `Delete` (`Add=0, Edit=0`) | `Delete` (`Add=0, Edit=0`) | `Add, Edit, Delete` | `403, 403` | `0` of `2` |
| **2a (`Edit + Delete`)** | `2` files | Omitted (`false`) | `Edit, Delete` (`Add=0`) | `Edit, Delete` (`Add=0`) | `Add, Edit, Delete` | `200, 200` | `2` of `2` |
| **2b (Direct file move)** | `2` files | Omitted (`false`) | `Add, Edit, Delete` | None (`Read` only) | `Add, Edit, Delete` | `200, 200` | `2` of `2` |
| **2b (In-place rename)** | `2` files | Sent (`true`) | `Add, Edit, Delete` | None (`Read` only) | None (`Read` only) | `403, 403` | `0` of `2` |
| **2b (`Read` file move)** | `2` files | Omitted (`false`) | None (`Read` only) | None (`Read` only) | `Add, Edit, Delete` | `403, 403` | `0` of `2` |

After `Arm 2a`, `B` restored the dedicated test permission level to `Read`; `A`
confirmed `Add = Edit = Delete = false` on the inherited folder, and `B`
re-verified all `10` synthetic files (`restored_to_read: true`,
`owner_verified_items: 10`).

**Conclusion (`Trial 2`)**: Both predictions held across all `10` items:
1. Omitting `"name"` from `PATCH` (`{"parentReference": {"id": ...}}` only) does
   **not** relax SharePoint's `Edit` requirement: `Delete` without `Edit` still
   fails (`2 × 403`), while `Edit + Delete` succeeds (`2 × 200`).
2. File `Edit + Delete` plus destination `Add` suffices to move an ordinary file
   out of a `Read`-only parent folder (`Add = Edit = Delete = false`, `2 × 200`),
   whereas renaming that same direct-`Write` file in place inside the `Read`-only
   parent fails (`2 × 403`) because the destination parent lacks `Add`.

---

### Trial 3 results — SharePoint library-root `Add` preflight signals

Across all four user/library views (`A` Visitor and `B` Member on the team
library; `A` Owner and `B` `Limited Access` on the restricted library):

| View | `root?$expand=listItem(...PermMask)` | `drives/{id}?$expand=list` | `drives/{id}/list?$select=effectiveBasePermissions` | `root/permissions` | SharePoint REST `_api/.../effectiveBasePermissions` with Graph token |
| --- | --- | --- | --- | --- | --- |
| `A` on team (Read) | `200` (`listItem` absent) | `200` (`has_list: true`) | `400` | `200` (`3` site-group grants, `owner` + `write` present) | `401` |
| `B` on team (Write) | `200` (`listItem` absent) | `200` (`has_list: true`) | `400` | `200` (`3` site-group grants, `owner` + `write` present) | `401` |
| `A` on restricted (Owner) | `200` (`listItem` absent) | `200` (`has_list: true`) | `400` | `200` (`4` grants, `owner` + `write` + site groups) | `401` |
| `B` on restricted (Limited) | `200` (`listItem` absent) | `200` (`has_list: true`) | `400` | `200` (`0` grants) | `401` |

Attempting to exchange the existing Graph `refresh_token` for a
SharePoint-audience token (`AllSites.Read`) without separate SharePoint resource
consent returned `HTTP 400` (`invalid_grant`).

**Conclusion (`Trial 3`)**: Confirms both predictions. Under a Microsoft Graph
delegated grant (`User.Read` + `Files.ReadWrite.All`), Graph v1.0 omits
`listItem` on document-library roots, rejects `effectiveBasePermissions` on the
`list` resource (`HTTP 400`), and returns identical site-local SharePoint group
permission rows (`count: 3`) to both a `Read`-only site Visitor (`A` on team)
and a writable site Member (`B` on team). Querying SharePoint REST's
`effectiveBasePermissions` on the list requires a separate `*.sharepoint.com`
token audience and consent (`HTTP 401` with a Graph token), justifying Cirrove's
report of `Add: Unknown` (neither claiming nor denying root creation) at
SharePoint library roots that omit `listItem`.
