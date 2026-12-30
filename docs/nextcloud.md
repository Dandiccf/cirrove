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

### Change detection

The adapter checks the home collection with one background Depth-0 `PROPFIND`
every 15 seconds by default. The first nonempty ETag starts the notification
session and requests a catch-up. A different ETag wakes the metadata feed.
Repeated or missing tags leave the last known tag in place. The service retries
failed sessions with backoff and continues its scheduled polling. Active folders
refresh on their own schedule. The root check neither lists descendants nor
identifies which folder changed.

## Supported write operations

With **Allow changes** enabled, Cirrove journals ordinary file creation and
replacement, folder creation, regular-file renames and moves, and regular-file
removals to Deleted files. Check the transfer status after a local change. A
server can refuse an operation after the mount has accepted it. Cirrove keeps
local file bytes on conflict or when it cannot verify a save.

### Group folders, received shares and external storage

When the server reports `oc:permissions`, Cirrove checks the specific operation
before sending the change. A shared (`S`) or mounted (`M`) item can be writable.
An empty permission string grants nothing.

| Operation | Required flag |
| --- | --- |
| Create a file | `C` on the parent |
| Create a folder | `K` on the parent |
| Replace file contents | `W` on the file |
| Rename a file within its folder | `N` on the file |
| Move a file to another folder | `V` on the file and `C` on the destination folder |
| Remove a file | `D` on the file and the personal storage and Deleted files checks below |

A server that identifies nonlocal storage without reporting permissions cannot
authorize these operations there. For older home listings without permissions,
the existing conditional requests and storage checks still apply. The adapter
can refuse edits of a read-only remote file before local staging. Some actions,
including creation, can still be accepted locally and refused by the worker.
A rename over an existing file involves both replacement and source cleanup
and remains restricted to personal storage.

### Uploads

New files up to and including 10 MiB and all file replacements use a single
conditional WebDAV PUT (`If-None-Match: *` for a new file, `If-Match` with the
expected ETag for a replacement). New files larger than 10 MiB use
[Nextcloud chunked upload v2](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/chunking.html)
with 10 MiB chunks and a maximum of 10,000 chunks, committing the assembled
`.file` with `Overwrite: F`. Replacements stay on single-request conditional
PUT because Nextcloud's SabreDAV server evaluates `If-Match` on a chunked
assembly `MOVE` against the staging source rather than the destination file.
Server and proxy limits still apply to each request. After interruption Cirrove
checks the names and sizes of the staged chunks (including padded or unpadded
part numbers and `.target`) and resumes from a verified contiguous prefix. If
staging expired before the final MOVE, the worker can start a fresh upload.

Before assembly, Cirrove rechecks the parent identity for a new file and
verifies the assembled file by reading back the saved revision and comparing its
SHA-256 digest. A lost create response leaves a conflict because a matching name
and contents cannot identify who created the file.

### File moves, Deleted files and folder boundaries

Cirrove requests regular-file renames and moves to unoccupied names with
`If-Match` and `Overwrite: F`. The resulting file must retain its identity and
revision. A backend that implements a move as a copy and deletion may leave the
operation unconfirmed.

Removal requires verified personal storage and excludes mount roots and items
marked `S` or `M` even with `D`. Their deletion can detach a share or bypass the
user's trash. Cirrove also requires
[Nextcloud Deleted files](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/trashbin.html).
Cirrove checks the trashed file's ID, size and original location; a missing
original alone cannot confirm deletion.

Folder rename, folder move and folder removal remain refused on Nextcloud
mounts. Nextcloud's bundled SabreDAV server reads ETags only for `IFile`
resources and rejects `If-Match` on collections with `HTTP 412`, so path-based
WebDAV collection `MOVE` and `DELETE` cannot bind a folder's identity or
revision at execution time. Rename, move or delete folders in Nextcloud itself.

### Public link sharing

**Manage Sharing…** (in Files, Dolphin, Folio and Strata, or
`cirrove-desktop --share`) and `cirrove share` verify the item's `oc:fileid`
with a Depth-0 WebDAV `PROPFIND` and resolve its verified `/f/<fileid>` page on
the configured Nextcloud server. For servers without URL rewriting, the
provider builder supports `with_index_php_urls(true)` to use
`/index.php/f/<fileid>` for browser and sharing inquiries. This is an adapter
option, with no automatic probe or settings switch. Both file routes require
the configured HTTPS origin and install prefix, a numeric ID and no URL
credentials, query or fragment.

Because Nextcloud's OCS Share API v1
(`/ocs/v2.php/apps/files_sharing/api/v1/shares`) addresses target items only by
mutable server path (`path=/…`) without an `oc:fileid` or `If-Match`
precondition, concurrent moves and path reuse could attach a public link to a
different file; Cirrove therefore refuses direct Nextcloud link creation
(`create-share-link` returns `policy_restricted`), explains the path-only API
boundary, and opens the verified file page so sharing is managed safely on
Nextcloud itself.

### Validation limits

The root watch, permission checks for shared storage and front-controller
routes have synthetic coverage only. Loopback DAV and kernel FUSE fixtures
exercise the mounted feed, file writes and read-only refusals. Server-specific
mount behavior and ETag propagation still need live validation.

On 2026-12-21, an isolated Nextcloud 34.0.7 installation accepted browser sign-in,
the switch from read-only to writable, and the switch back. A FUSE mount created
folders, created and replaced an 8 MiB file, and moved it into a nested directory.
The saved bytes matched independent WebDAV reads. A pin started immediately after
the move survived a Cirrove restart and stayed readable with the server connection
paused. An editor-style replacement uploaded exact bytes. When the server
committed another edit before the open local editor saved, the server kept its
version and the local version could be exported byte for byte. The server's
Deleted files listed the removed test file.

On 2026-12-27, a [second isolated Nextcloud 34.0.7 trial](benchmarks/non-onedrive-expansions-and-browser-live-2026-12-27.md#arm-1--isolated-podman-nextcloud-3407-34072-pass)
enrolled over HTTPS via Login Flow v2 (`Depth: 0` home check), uploaded a
26,214,437-byte (~25 MiB) file through FUSE using chunked upload v2 (one staging
`MKCOL`, three chunk `PUT` requests and one final `MOVE` with `Overwrite: F`
returning `HTTP 201`), and matched the exact SHA-256 across an independent
WebDAV download and a daemon restart. Mounted folder rename and `rmdir` returned
`EOPNOTSUPP`, and `cirrove open-in-browser --print-only` returned verified
`/f/<id>` URLs for files and folders. Resuming an interrupted multi-chunk
transfer mid-flight and `item-sharing` `/f/<fileid>` browser handoff (with
direct OCS path-only link creation refused) remain covered by loopback and
socket fixtures only.

Before downgrading to a version that predates Nextcloud support, remove the
connection in the newer version or switch to backed-up settings for the older
installation. To return to Cirrove 0.3.0, switch any writable Nextcloud
connections back to read-only first. Use a separate state directory when
trying the provider alongside an installed release.
