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

Cirrove uses its shared journal to create and replace ordinary files, create
folders, move and rename regular files within personal storage, and send
eligible files to Nextcloud Deleted files. The server checks whether the target
already exists or the selected file revision has changed. Cirrove retains local
bytes when an upload conflicts or its outcome is uncertain.

Uploads stream in one conditional WebDAV request and remain subject to the
server's upload limit. Cirrove verifies the saved revision and bytes before
acknowledging the upload. The complete local edit is retained if the request
is interrupted.

Moving and deleting files requires the server to identify them as personal
home storage. These operations are unavailable for received shares, group
folders and external mounts. Regular file deletion also requires the
Nextcloud Deleted files app. Cirrove confirms a deletion only after it finds
the matching file in Deleted files. The server controls retention and storage
policy. Folder moves and recursive folder deletion are available in Nextcloud
itself. [Nextcloud Deleted files](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/trashbin.html)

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
