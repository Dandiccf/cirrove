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

## Execution status

Halted cleanly at OAuth preflight on 26 December 2026 before any Microsoft Graph
request or SharePoint setting change: Entra ID's 14-day MFA registration grace
period on dedicated test account `A` had expired, redirecting interactive sign-in
to mandatory Authenticator enrollment (`/register?requirement=App` with no skip
option). In accordance with the stop conditions above, no MFA factor was enrolled
and no tenant policy was altered. All three trials remain registered and ready to
run once test-account MFA enrollment (or a test-tenant MFA policy decision) is
confirmed by the tenant owner.
