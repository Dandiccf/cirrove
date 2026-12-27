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

You can create folders at the root of your Dropbox home drive. Dropbox's
folder creation endpoint takes a pathname and cannot bind the request to a
parent folder ID. Cirrove refuses nested folder creation before it enters
the journal because another folder could take over the same path.

Dropbox moves target the stable item ID and refuse an occupied destination.
Dropbox's move API offers no atomic precondition for the old location or
revision. Cirrove checks the source first and validates the returned item.
Dropbox rejects case-only renames. Dropbox's folder-delete endpoint is
recursive, so the mount refuses folder removal. Use Dropbox directly when
you intentionally want to delete a folder.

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
