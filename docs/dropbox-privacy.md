# Cirrove privacy policy for Dropbox

Effective December 21, 2026.

This policy covers the Dropbox connection in Cirrove, an independent,
open-source desktop application for Linux. The Cirrove project is responsible
for the privacy, security and integrity of the Dropbox user data its
application accesses. Dropbox handles your Dropbox account and its own
service under the [Dropbox Privacy Policy](https://www.dropbox.com/privacy).

## What Cirrove accesses and why

You sign in and approve access on Dropbox's website in your browser. The
Dropbox sign-in page handles your password. Cirrove receives OAuth tokens
and uses your Dropbox account ID, display name, email address and home
namespace ID to identify your connection and keep it bound to the same account.

Cirrove uses Dropbox's **Full Dropbox** access type to browse and open files
you already have in your home drive. It reads names, item identifiers, folder
relationships, sizes, timestamps and file revisions to build a local
filesystem index. It downloads file content when an application opens it or
you choose to keep it offline. Cirrove connects to the home namespace.
Separate team spaces and separately mounted shared folders are outside that
connection.

Read-only is the default. **Allow changes** requests additional Dropbox
authorization so Cirrove can send supported file creations, edits, renames,
moves and deletions, and create folders at your direction.

## Where your data goes

Cirrove communicates directly with Dropbox over encrypted HTTPS for sign-in,
metadata, downloads and the changes you authorize. Files and account data
are processed on your Linux computer. Cirrove's project maintainers receive
information you choose to send them when requesting support or reporting an
issue. Applications on your computer can read the mounted folder according to
your operating system's access controls. Cirrove uses Dropbox data solely to
provide and support the connected-drive features described here.

If you run `cirrove diagnose`, Cirrove creates a local diagnostic report with
service status and logs. Review that report before you choose what to share.

## What stays on your computer

Your desktop keyring stores the OAuth tokens and any resumable-upload
checkpoints that contain credentials. Connection settings and the filesystem
index are stored in the Cirrove state directory, normally
`~/.local/state/cirrove`. Downloaded content is kept in a size-bounded local
cache. Files you keep offline are reserved in that cache until you release
the pin or remove the connection.

When changes are allowed, Cirrove's local journal holds pending edits, upload
state and recovery copies, including edits that could not be uploaded or
conflicted with a newer Dropbox version. This lets you recover your work after
a failed upload or restart. The desktop keyring protects credentials. Local
metadata, cached files and recovery copies rely on your operating system's file
permissions and any disk encryption you have enabled.

## How to remove local data and revoke access

1. In Cirrove, unmount the Dropbox drive and choose **Remove**. Cirrove sets
   the connection's local data aside in the `removed/` directory under its
   state directory for recovery until you erase the set-aside data.
2. Use `cirrove local-data` to review retained data. To erase the set-aside
   data, run `cirrove local-data --discard-removed`. This clears local data
   for all previously removed connections in that Cirrove state directory.
3. Use your desktop keyring manager to remove the Cirrove credentials for the
   connection. Package removal leaves your state directory and keyring entries
   available for recovery or reinstallation.
4. To revoke access at Dropbox, open **Settings → Apps** in your Dropbox
   account and choose **Disconnect** for Cirrove. This is separate from local
   cleanup. [Dropbox's connected-app instructions](https://help.dropbox.com/integrations/third-party-apps)

Use the local cleanup controls above to remove copies held by Cirrove. Deleting
files through a Dropbox mount with changes enabled can remove the Dropbox
copies. See [Removing Cirrove](user-guide.md#removing-cirrove) for more detail.

## Contact

For general privacy questions, [open an issue in the Cirrove project](https://github.com/Dandiccf/cirrove/issues).
Keep personal details, credentials and file data out of public issues. For a
suspected security or data exposure issue, use [Cirrove's private security report](https://github.com/Dandiccf/cirrove/security/advisories/new).
