# Connecting Nextcloud

Connect the home files on your own or hosted Nextcloud instance. Cirrove reads
file data on demand and keeps selected files or folders offline. The mount
follows the server's home listing, which may include shares or other storage
that the server exposes there. Connections start read-only.

In Cirrove, choose **Connect a drive**, select **Nextcloud**, and
enter your server's HTTPS URL. Include the subdirectory if Nextcloud is installed
under one. Sign in and grant access in the browser. The server issues an app
password, which Cirrove stores in the desktop keyring and binds to the server
and account. The application opens the connected drive in your chosen mount
directory. On Omarchy, open **Cloud** in Folio. Turn on **Allow changes** to
save ordinary files. The setting controls Cirrove's local access mode and
the server continues to apply its own permissions.
[Nextcloud Login Flow v2](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/LoginFlow/index.html)

The CLI starts the same browser flow. Use a new empty directory for the mount.

```bash
cirrove connect-nextcloud --label Nextcloud \
  --server https://cloud.example.org/nextcloud \
  --mount-path "$HOME/Cloud/Cirrove-Nextcloud"
```

If the server revokes the grant, use **Sign in again** or `cirrove reauth Nextcloud`.
Cirrove checks the same server, account ID and login name before replacing the grant.
Use `--write-access` when connecting to enable writes, or run
`cirrove reauth Nextcloud --write-access` on an existing connection. Use
`cirrove reauth Nextcloud --read-only` to return to a read-only mount.

The adapter reads directories as they are browsed and refreshes active listings.
It uses Nextcloud file IDs to preserve identity across moves. Reads use the
stored file version, byte range and size to keep cached revisions consistent.
[File operations](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/basic.html) ·
[File ID search](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/search.html)

## Supported write operations

With **Allow changes** enabled, Cirrove journals ordinary file saves, folder
creation, renames, moves and removals. Check the transfer status after a
local change. A server can refuse an operation after the mount has accepted it.
Cirrove keeps local file bytes on conflict or when it cannot verify a save.

### Uploads

Files up to and including 10 MiB use a single conditional WebDAV PUT. Larger
files use [Nextcloud chunked upload v2](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/chunking.html)
with 10 MiB chunks and a maximum of 10,000 chunks. Server and proxy limits
still apply to each request. After interruption Cirrove checks the names
and sizes of the staged chunks and resumes from a verified contiguous prefix.
If staging expired before the final MOVE, the worker can start a fresh upload.

Before assembly, Cirrove rechecks the parent identity for a new file or the
file ID and original ETag for a replacement. It verifies the assembled file
by reading back the saved revision and comparing its SHA-256 digest. If a
replacement response is lost, the original file ID and the saved bytes can
establish success. A lost create response leaves a conflict because a matching
name and contents cannot identify who created the file.

### Folder operations and Deleted files

Cirrove requests renames and moves to unoccupied names in personal home
storage. It refuses to move a folder into its own subtree. Moves and removals
require verified personal storage and exclude received shares, group folders
and external mounts. Removal also requires [Nextcloud Deleted files](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/trashbin.html).
Cirrove checks the trashed item's ID, kind and original location, plus size
for a file. A missing original alone cannot confirm deletion.

Only empty folders qualify for removal. Cirrove lists the folder immediately
before a conditional DELETE. These are separate requests. WebDAV DELETE can
remove an entire tree, so a concurrent addition between the two requests can
also be removed if the server accepts the condition. Avoid removing folders
while other clients are changing them.

### Validation limits

Chunked saves, mounted folder moves and empty-folder removal have synthetic
loopback coverage only. Server support for the requested preconditions varies.
For example, the [DAV implementation bundled with Nextcloud 34](https://github.com/nextcloud/3rdparty/blob/stable34/sabre/dav/lib/DAV/Server.php#L1201-L1279)
checks HTTP preconditions against the request source and reads ETags only
for files. A server may reject a folder operation or evaluate a chunked MOVE
against the staging file instead of the destination. Cirrove keeps the
conditions in place and reports conflicts on HTTP 412. A preflight lookup
cannot make the destination check atomic.

On 2026-12-21, an isolated Nextcloud 34.0.7 installation accepted browser sign-in,
the switch from read-only to writable, and the switch back. A FUSE mount created
folders, created and replaced an 8 MiB file, and moved it into a nested directory.
The saved bytes matched independent WebDAV reads. A pin started immediately after
the move survived a Cirrove restart and stayed readable with the server connection
paused. An editor-style replacement uploaded exact bytes. When the server
committed another edit before the open local editor saved, the server kept its
version and the local version could be exported byte for byte. The server's
Deleted files listed the removed test file.

Before downgrading to a version that predates Nextcloud support, remove the
connection in the newer version or switch to backed-up settings for the older
installation. To return to Cirrove 0.3.0, switch any writable Nextcloud
connections back to read-only first. Use a separate state directory when
trying the provider alongside an installed release.
