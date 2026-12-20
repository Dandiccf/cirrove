# Nextcloud development preview

Connect the home files on your own or hosted Nextcloud instance as a read-only
drive. Cirrove reads file data on demand and keeps selected files or folders
offline. The mount follows the server's home listing, which may include shares
or other storage that the server exposes there.

In a development build, choose **Connect a drive**, select **Nextcloud**, and
enter your server's HTTPS URL. Include the subdirectory if Nextcloud is installed
under one. Sign in and grant access in the browser. The server issues an app
password, which Cirrove stores in the desktop keyring and binds to the server
and account. The application opens the connected drive in your chosen mount
directory. On Omarchy, open **Cloud** in Folio.
[Nextcloud Login Flow v2](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/LoginFlow/index.html)

The CLI starts the same browser flow. Use a new empty directory for the mount.

```bash
cirrove connect-nextcloud --label Nextcloud \
  --server https://cloud.example.org/nextcloud \
  --mount-path "$HOME/Cloud/Cirrove-Nextcloud"
```

If the server revokes the grant, use **Sign in again** or `cirrove reauth Nextcloud`.
Cirrove checks the same server, account ID and login name before replacing the grant.

The adapter reads directories as they are browsed and refreshes active listings.
It uses Nextcloud file IDs to preserve identity across moves. Reads use the
stored file version, byte range and size to keep cached revisions consistent.
[File operations](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/basic.html) ·
[File ID search](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/search.html)

An isolated Nextcloud 34.0.7 installation passed browser enrollment and keyring
storage. The running service mounted the drive read-only and returned the exact
test-file bytes through FUSE.

Before downgrading to a version that predates Nextcloud support, remove the
connection in the newer version or switch to backed-up settings for the older
installation. Use a separate state directory when trying the provider alongside
an installed release.
