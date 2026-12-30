# Connect WebDAV storage

Arriving in Cirrove 0.9.2, **WebDAV storage** (`ext.cirrove.webdav`) mounts
one generic RFC 4918 collection over HTTPS. The Arch, Ubuntu and Fedora
`cirrove` core package will include the plugin alongside S3. The 0.9.1
downloads include S3 only. Start with a read-only account and a small folder.

## Choose a server

Ask your administrator for the final HTTPS WebDAV collection URL and a
username and password for HTTP Basic authentication. Prefer a dedicated app
password with the narrowest available permissions. Possible targets include
the following, where WebDAV is enabled for your account.

- Hetzner Storage Box (`https://<user>.your-storagebox.de`), MagentaCLOUD,
  GMX Mediacenter, WEB.DE SmartDrive, Fastmail Files, Koofr and pCloud WebDAV.
- Synology and QNAP NAS devices with their WebDAV service enabled.
- Apache `mod_dav`, WebDAV-enabled Nginx or Caddy, SabreDAV,
  `rclone serve webdav`, dufs and Copyparty. HTTPS is required even on a LAN.

These are candidates for testing. The [plugin tests](../crates/cirrove-webdav/README.md#local-verification)
use a synthetic loopback HTTPS server and include host verification under
Bubblewrap. Each live server and reverse proxy needs separate validation.
Check Bubblewrap before connecting. If the namespace probe fails, the
plugin runs with your filesystem access.

For Nextcloud, prefer the [built-in provider](nextcloud.md). It uses
`<oc:fileid>` for identity and watches the root ETag for fast updates.
[Manage Sharing…](nextcloud.md#public-link-sharing) opens the verified item
page in Nextcloud. Cirrove refuses direct OCS link creation because that API
addresses the item by a mutable path.

## Connect in the GTK4 window

1. Choose **Connect a drive** → **WebDAV storage** (`ext.cirrove.webdav`).
   Give the drive a unique name and choose an empty local mount folder.
2. Enter the **HTTPS WebDAV URL**, including the service path and any
   non-default port. Use a lowercase hostname. Omit port 443, credentials,
   query strings and fragments. The plugin does not follow redirects or
   use a configured forward proxy.
3. Enter **Username** (no colon) and **Password or app password**. To mount
   just one subtree, enter a **Subfolder path** such as `My Docs/Reports`.
   Use plain names separated by slashes. Leave it blank for the whole collection.
4. Leave **Allow changes** off and connect. Browse the mount, open a file
   and try **Keep Offline**. Wait for the download to finish before disconnecting.

To rotate the password, sign in again on the saved drive. Keep the same
username, endpoint and collection. Connect a new drive to change identity.
You can switch between read-only access and **Allow changes** on the drive.
This changes Cirrove's local policy. Server permissions still apply.

## Connect from a terminal

Run as your usual user with an unlocked Secret Service keyring. Check that
`cirrove plugin list` shows `ext.cirrove.webdav`. Substitute your own URL,
username and existing remote subfolder, or omit the `root_path` line.

```sh
cirrove connect-plugin ext.cirrove.webdav \
  --label Reports --mount-path "$HOME/Cloud/Reports" \
  --field endpoint=https://dav.example.org/files/ \
  --field username=alex \
  --field 'root_path=My Docs/Reports' \
  --secret-stdin password
```

Enter the password at the hidden prompt. Keep it out of the URL, public
fields and command history. The command starts read-only. Add
`--write-access` only for an authorized writable connection after checking
the server behavior below. The [plugin CLI](plugin-authoring.md#verify-install-and-connect)
also provides `cirrove plugin verify` for local conformance checks.

## Server requirements and limits

| Operation | What to check |
| --- | --- |
| Browse | Cirrove builds a full snapshot from `PROPFIND` listings. Each Depth 1 response must identify the collection and its immediate children. Large trees may take time. The snapshot limit is 100,000 entries. |
| Read and pin | On-demand streaming and offline pinning need exact byte ranges and a strong ETag for the requested revision. With a missing or weak (`W/`) ETag you may see metadata but cannot fetch those bytes. |
| Open in Browser | Cirrove opens the selected resource on the configured HTTPS origin. The browser may ask for credentials or download the file. The plugin creates no sharing link. |
| Create a file or folder | A new file uses `PUT` with `If-None-Match: *`. Folder creation uses `MKCOL` at a vacant destination. |
| Replace or delete a file | Conditional `PUT` and `DELETE` use `If-Match` with the observed strong ETag. Cirrove refuses weak or missing validators to avoid overwriting another writer's change. |
| Delete a folder | Disabled even for an empty folder (`empty_folder_remove: false`). [RFC 4918 §9.6.1](https://www.rfc-editor.org/rfc/rfc4918.html#section-9.6.1) makes collection `DELETE` recursive. A new child can appear without changing the collection ETag. |

**Strong ETags.** The plugin accepts one quoted UTF-8 string of at most
1,024 bytes including the quotes. Under [RFC 9110 §8.8.3](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.8.3),
the contents may be empty (`""`) or contain bytes `0x21`, `0x23–0x7E` and
`0x80–0xFF`. Commas, colons and asterisks inside quotes are valid. Spaces,
embedded quotes, ASCII control characters, bare `*`, lists and weak tags
are rejected. Cirrove's shared write checks also refuse replacement and
file deletion when a quoted tag contains `*`.

**Upload confirmation.** If a successful `PUT` lacks a strong ETag, Cirrove
looks up the file's size and current strong ETag, then downloads the entire
file with `If-Match`. The byte count and SHA-256 must match the staged edit.
If verification fails or the upload reply is lost, the outcome is uncertain.
Check the remote file and retained edit before retrying.

File deletion may be irreversible. Check range responses and stale-condition
rejection on an isolated test collection before enabling writes. Successful
sign-in only checks access to the root.

Generic WebDAV lacks a portable immutable item ID across moves. Within the
verified account and collection, the plugin derives item IDs from the kind
and relative path. A rename or move would change that ID. The
[manifest](../crates/cirrove-webdav/manifest.json) therefore sets
`file_relocate`, `folder_rename` and `folder_move` to `false`. Editors that
save by renaming a temporary file may need a local working copy.
