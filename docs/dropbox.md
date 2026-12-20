# Dropbox development preview

Dropbox connects as a read-only home drive. Cirrove lists folders, reads files
on demand, and can keep selected files and folders offline. On Omarchy, open the
mount under **Cloud** in Folio. The preview scopes the mount to the Dropbox home
namespace and excludes separately mounted shared folders and team spaces.

The preview uses your own app key. In the [Dropbox App Console](https://www.dropbox.com/developers/apps),
create a scoped app with **Full Dropbox** access, enable public clients, and
register `http://localhost:53683/` as a redirect URI. Enable `account_info.read`,
`files.metadata.read`, and `files.content.read`. Full Dropbox means the app can
request access to the home drive. Cirrove requests only the three read scopes.
The OAuth flow uses PKCE and stores the per-account grant in the desktop keyring.
[Dropbox authorization](https://docs.dropboxapi.com/dropbox-api/docs/get-started/authorization)

In a development build, choose **Connect a drive**, select **Dropbox**, and
enter the app key. Complete the browser sign-in, then select the home drive.
The CLI starts the same sign-in and stores the home drive directly.

```bash
cirrove connect-dropbox --label Dropbox --app-key YOUR_APP_KEY \
  --mount-path "$HOME/Cloud/Cirrove-Dropbox"
```

Use a new empty directory for the mount. The Cirrove window or `cirrove status`
shows the connection state. To renew a grant, choose **Sign in again** or run
`cirrove reauth Dropbox`. Cirrove checks the same account and home namespace
before it replaces the saved grant.

The adapter lists directories by stable Dropbox item ID and binds file reads
to a specific revision. It walks the home tree with a five-minute default polling
interval and publishes each completed traversal atomically in the local index.
The previous index stays visible if the traversal is interrupted or invalid.
Changes made during a traversal can become visible on the next refresh.
[Dropbox file access](https://docs.dropboxapi.com/dropbox-api/docs/file-access)

The preview has synthetic API coverage. Live account acceptance and a shared
production app registration are separate rollout steps.
[Dropbox production review](https://docs.dropboxapi.com/dropbox-api/docs/developer-resources/developer-guide)

If you intend to return to a release that predates Dropbox support, remove the
Dropbox connection in the newer Cirrove first, or keep the older installation
on its backed-up settings. Older binaries cannot load settings containing a
Dropbox connection. Use a separate state directory when trying the preview
alongside an installed release.
