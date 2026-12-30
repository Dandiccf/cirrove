# Connecting Dropbox

Dropbox connects as a home drive. Cirrove lists folders, reads files on demand,
and can keep selected files and folders offline. On Omarchy, open the
mount under **Cloud** in Folio. Cirrove scopes the mount to the Dropbox home
namespace and excludes separately mounted shared folders and team spaces.
[Cirrove's privacy policy for Dropbox](dropbox-privacy.md) describes the data
used by the connection and how to remove it or revoke access.

In Cirrove, choose **Connect a drive**, select **Dropbox**, and click
**Sign in with Dropbox**. Approve access in your browser. Cirrove then connects
your home drive in the folder shown in the dialog. Turn on **Allow changes** if
you want to create and edit files. An existing read-only connection can use
**Allow changes** to request a new grant for the same drive.

To connect a shared folder already mounted in your Dropbox, enable **Connect a
Dropbox shared folder** before signing in. Select the folder after sign-in.
Cirrove creates a separate read-only connection to the selected namespace
using the same Dropbox app and preserves the user's existing home connection.
Shares you have yet to add to your Dropbox and team spaces are outside this
setup.
Separate share enrollment and content access are covered by HTTP fixtures. The
live Dropbox test account had no eligible mounted shares.

The CLI starts with read-only access. Use an empty directory for the mount.

```bash
cirrove connect-dropbox --label Dropbox \
  --mount-path "$HOME/Cloud/Cirrove-Dropbox"
```

For an already mounted shared folder, pass its Dropbox path to
`--shared-folder`, for example `--shared-folder '/Shared projects'`.

You can add `--write-access` when you connect. To upgrade an existing
connection, run `cirrove reauth Dropbox --write-access`. Use
`cirrove reauth Dropbox --read-only` to return to read-only access, or
`cirrove reauth Dropbox` to renew the current access mode. Cirrove checks the
same account and home namespace before it replaces the saved grant.

## Supported write operations

The shared Cirrove journal queues file creation, replacement, relocation
and ordinary file deletion. Dropbox uploads use resumable sessions
and conditional revision checks for replacements. File deletion targets the
saved item ID and revision. Files removed through ordinary deletion can be
recovered from Dropbox Deleted Files under the account's retention policy.

With **Allow changes** on a home drive, you can create nested folders, rename
files and folders (including changes in capitalization), and move them between
folders in the same home. Separately connected shared folders stay read-only.
The mount still refuses folder removal because Dropbox deletes folders
recursively. Use Dropbox directly to delete a folder.

For a nested creation, Cirrove checks the parent ID and destination, creates
an empty `.cirrove-mkdir-…` folder at the home root, then moves it using the IDs
of both the new folder and its destination parent. This prevents creation
under a different folder that took over the parent's old path. A case-only
rename such as `report.txt` to `Report.txt` uses a temporary `.cirrove-case-…`
name in the same folder. Both moves target the same item ID and refuse name
collisions.

Other clients can see these temporary names. If Dropbox rejects the second
step of a capitalization rename, Cirrove tries to restore the original
spelling. Because Dropbox deletes folders recursively and cannot make an
emptiness check atomic with folder deletion, Cirrove never deletes a rejected
`.cirrove-mkdir-…` staging folder automatically; delete unused staging folders
in Dropbox directly. After a lost reply, Cirrove can confirm a rename by item
ID, but a matching path alone cannot confirm a folder creation. Check Dropbox
and the journal before retrying.

Dropbox cannot atomically check the source's old location or revision on a
move. Cirrove checks the source first and validates the returned item. For
folders, the journal uses a tag derived from the parent ID and exact name to
detect location changes during preflight. Dropbox supplies no folder revision.
On 2026-12-28, an [isolated live trial on a second Dropbox home account](benchmarks/non-onedrive-expansions-and-browser-live-2026-12-27.md#arm-4--isolated-dropbox-home-cirrove-connect-dropbox---write-access-pass)
created a three-level nested folder tree via ID-bound root staging, created and
atomically replaced a file (`147,461` bytes), pinned it offline across a daemon
restart, performed two-step case-only renames on both a file (`report.txt` to
`Report.txt`) and a folder (`notes` to `Notes`), renamed and moved the populated
folder across parents, confirmed `EOPNOTSUPP` on `rmdir`, and resolved verified
`https://www.dropbox.com/...` URLs through `cirrove open-in-browser --print-only`.

The adapter lists directories by stable Dropbox item ID and binds file reads
to a specific revision. Dropbox notifications wake a fresh scan. The scheduled
five-minute scan remains a fallback. Cirrove publishes each completed traversal
atomically in the local index.
The previous index stays visible if the traversal is interrupted or invalid.
Changes made during a traversal can become visible on the next refresh.
[Dropbox file access](https://docs.dropboxapi.com/dropbox-api/docs/file-access)

On 2026-12-21, a separate read-only mount observed an uploaded test file
byte-for-byte in 10 seconds with a five-minute scheduled scan. It also
observed the file's removal through the notification path.

On 2026-12-21, a bounded live test used one writable mount and a separate
read-only mount of the same Dropbox home. The read-only mount confirmed the
creation and replacement of a synthetic 8 MiB file, its relocation into a
nested folder, and its later deletion. The writable mount refused folder
removal before journaling the operation. An editor-style save through a
temporary file also matched the remote bytes. The exact file content and
its offline pin were still available after restarting the writable mount.
A second writable mount then committed a newer version while the first
held an unsaved edit. Dropbox retained the newer version. Cirrove kept
the other version byte-for-byte in the conflict journal.

## Browser and sharing actions

**Open in Browser**, **Manage Sharing…** (in Files, Dolphin, Folio and Strata,
or `cirrove-desktop --share`) and `cirrove share` resolve the verified Dropbox
page for a file or folder that has already reached Dropbox. The current sign-in
flow requests neither `sharing.read` nor `sharing.write`. For these grants,
**Manage Sharing…** and `cirrove share --status` offer the browser page and
explain the scope restriction. Enabling file changes alone does not grant
permission to create links.

### Adapter preview for developers

The following opt-ins have synthetic coverage. Wave 2 still needs to wire the
CLI, grant verification, account settings and service construction before
users can select these capabilities. Existing connections keep their current
permissions. Neither capability has been validated against a live shared
folder or a live Dropbox link.

- For a verified file-write grant, call `with_write_access(true)` on the
  provider returned by `DropboxProvider::new_mounted_share`. It defaults to
  read-only. Cirrove checks the original mount ID in the home namespace and
  uses the selected namespace for file and folder requests, including upload
  sessions and temporary folders. It supports the same ordinary operations as
  the home adapter, including ID-bound staging, conditional file replacement,
  file deletion and folder moves within that share. Folder removal stays
  disabled. Dropbox can still deny changes to a viewer. The journal retains
  sealed edits after conflicts or permission failures.
- With both sharing scopes and a writable connection, the provider can opt in
  with `with_native_sharing(true)`. The adapter offers **View** for **Anyone**
  and, for verified team accounts, **Organization**. The mount root remains
  browser-only. Missing sharing scopes leave the verified browser page
  available. A missing write scope discovered during creation disables native
  sharing on that provider until it is rebuilt.
- Confirmation binds the collection, item ID, kind and file revision or folder
  location. A folder location tag cannot detect changes to descendants. An
  optional future date ends at 23:59:59 UTC. The adapter checks the item
  again before issuing a single create request. It never retries that request
  automatically or substitutes an existing link. Review existing links in
  Dropbox. If Dropbox returns incomplete or different permissions, expiration
  or identity, the link may have been created. Check Dropbox before trying
  again.

The [Dropbox sharing API specification](https://github.com/dropbox/dropbox-api-spec/blob/main/sharing.stone)
marks the requested visibility field (`requested_visibility`) as deprecated
and allows some responses to omit resolved visibility. Cirrove requires
explicit matching visibility and viewer access before returning a link, and
checks the effective audience when supplied. Verify these fields during live
validation before enabling the opt-in for users.

## App registration for Cirrove maintainers

Cirrove includes the public app identifier. The OAuth flow uses PKCE and stores
the per-account grant in the desktop keyring. In Development status, use
**Enable additional users** to allow other Dropbox accounts to connect. Submit
the app for production review with the Cirrove icon and the
[Dropbox privacy policy](dropbox-privacy.md). Dropbox normally reviews the
submission once the app has 50 linked users.
[Dropbox production review](https://docs.dropboxapi.com/dropbox-api/docs/developer-resources/developer-guide)

For a separately registered test app, choose **Scoped access** and
**Full Dropbox** in the [Dropbox App Console](https://www.dropbox.com/developers/apps).
Enable public clients and register `http://localhost:53683/` as a redirect URI.
Enable `account_info.read`, `files.metadata.read`, and `files.content.read`.
Enable `files.content.write` for writable connections. Use
`CIRROVE_DROPBOX_APP_KEY` at build time or `connect-dropbox --app-key` on the CLI
to select the test app.

If you intend to return to a release that predates Dropbox support, remove the
Dropbox connection in the newer Cirrove first, or keep the older installation
on its backed-up settings. Older binaries cannot load settings containing a
Dropbox connection. Remove any separate shared-folder connection before returning
to Cirrove 0.3.0. Use a separate state directory when trying a development build
alongside an installed release.
