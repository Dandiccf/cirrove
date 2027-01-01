# Using Cirrove

Cirrove puts a cloud drive into Files without copying the cloud onto your
disk. Files appear at once; their contents download when you open them and
stay in a bounded local cache; changes you make upload in the background.
What you want with you when there is no network, you mark once, and Cirrove
keeps it. OneDrive, Google Drive and the iCloud Drive preview adapter have
documented validation boundaries. For iCloud, start
with the [fresh isolated testing instructions](#icloud-development-preview).

This is the guide for using it. Building it is in the [README](../README.md);
what is finished and what is not is in the [milestones](product-milestones.md),
and what has been checked against a real account, and what has not, in
[compatibility](compatibility.md).

## Installing

**Arch Linux and Omarchy** (`x86_64`). Follow the
[Pacman setup instructions](../README.md#omarchy-and-arch-linux) to verify
the primary fingerprint `349641EC7A4E5CB5BAC6DFD4683B4518363F0F47`, trust
the key and add `[cirrove]` to `/etc/pacman.conf`. Use
`Server = https://dandiccf.github.io/cirrove-arch/$arch` with
`SigLevel = Required TrustedOnly`. Local signing grants system-wide Pacman
trust. Stop if the fingerprint differs or a signature check fails.

Run `sudo pacman -Syu cirrove cirrove-desktop` for the service, CLI, settings
window, tray and file manager extensions. Add `cirrove-dolphin` for KDE
Dolphin. For the service and CLI alone, use `sudo pacman -Syu cirrove`.
Normal `sudo pacman -Syu` upgrades include Cirrove once the repository is
enabled. To install directly instead, verify the
[GitHub Release packages](https://github.com/Dandiccf/cirrove/releases/tag/v0.9.3)
and install them together with `sudo pacman -U`.

To update an existing packaged installation, close applications using the
mounts, install the new core and desktop packages together, and restart the
Cirrove user service. Include the Dolphin package if you installed it
previously. Follow the [restart steps](../README.md#update-cirrove).
Existing accounts and local data stay in their configured state
directory. See [retained-state upgrades](development.md#retained-state-upgrades)
for backup and downgrade guidance.

**Before upgrading from 0.5.0 or testing a newer development build**, use
separate state or keep a compatible backup with Cirrove stopped. Cirrove 0.5.1
and newer builds upgrade both the shared `metadata.db` and each account's local
index when they open them. Version 0.5.0 cannot open the upgraded database:
starting the 0.5.0 service on upgraded state exits immediately with
`unsupported database schema version` in the user journal, and
`cirrove diagnose` reports the service as **not reachable** rather than
running other accounts. Reinstalling the older package alone will not
undo this change; restore your stopped backup or run the matching build.

Use **Check for updates** in the Cirrove window to find the latest regular
release. **Install update…** opens a terminal on packaged
x86_64 Arch/Omarchy, Ubuntu and Fedora installations. It downloads the
packages you already have, checks their size and SHA-256 digest against the
official GitHub release metadata, and asks before invoking the system package
manager. Starting with 0.6.0, Cirrove restarts its service and window
automatically when no files or transfers are active, or offers **Restart now**
once your files are saved (on 0.5.x, log out and back in or restart
`cirroved.service`). **Open release page** also works for source builds.

In 0.5.0, check manually. Starting with 0.5.1, open
the arrow beside **Check for updates** and enable **Check for updates
daily** to receive a desktop notification when a newer release is available.
The Cirrove tray process checks while you are logged in, including when the
Cirrove window is closed. Use **Check for updates** in the window to install
the release.

To build the committed tree on Arch, run `scripts/build-arch-package.sh`.
Use `sudo pacman -U` with the exact core and desktop package paths printed
by the script. Include its Dolphin package if you use that extension.
A wildcard can also select debug packages or older builds.

**Ubuntu 24.04 and 26.04 LTS** (`amd64`). Configure the
signed APT repository (`https://dandiccf.github.io/cirrove-apt`, archive master
fingerprint `D97F2D9EBE1D724CD4594B5A39DF0708C1C8EFCE`) as shown in the
[README](../README.md#ubuntu-2404-and-2604-lts). The commands select `noble`
for 24.04 or `resolute` for 26.04 and run `sudo apt install cirrove cirrove-desktop`.

**Fedora 44 and 45** (`x86_64`). Fedora 43 also receives native packages
during the transition. Enable the offline-built COPR channel with
`sudo dnf copr enable dandiccf/cirrove` and run
`sudo dnf install cirrove cirrove-desktop` (plus `cirrove-dolphin` for KDE
Dolphin; public COPR SRPMs omit bundled Google OAuth secrets, so select
**Use another Google OAuth app** for Google Drive or install the GitHub Release
RPMs).

To build from source instead, `scripts/build-deb-package.sh` builds the
core and desktop `.deb` packages (Ubuntu 24.04 omits `cirrove-dolphin` because
it ships no KF6 KIO development package), and `scripts/build-rpm-package.sh`
builds `cirrove`, `cirrove-desktop` and `cirrove-dolphin`; see
[Distribution](distribution.md) for what is verified where.

The service is installed, not started. It starts the moment you connect a
drive from the window, or with `systemctl --user enable --now cirroved`. The
tray starts with your next login (it is an autostart entry); to have it now,
run `cirrove-tray`.

Sign-in grants are kept in your desktop keyring.
iCloud Drive connections keep a short sealing key there and their
encrypted web session in Cirrove's private local account data.
On a new desktop profile,
Cirrove creates the ordinary default ("Login") collection when you first
connect a drive. Your desktop owns the keyring unlock prompt. For Microsoft
and Google, Cirrove receives no account password; the native
iCloud flow asks for the Apple Account password in Cirrove's local window.
If the collection already exists but is locked, Cirrove asks the
desktop to unlock it before opening the browser.

If no Secret Service is running, Cirrove stops before sign-in and names the
package that supplies one. The Ubuntu and Fedora packages recommend
`gnome-keyring`, while on Arch it is an optional dependency; another
desktop Secret Service works too.

An existing OneDrive connection can show
**Offline** even with working internet if Cirrove cannot read the desktop
keyring. Check that the keyring is running and unlocked in your desktop
session and retry the refresh. If the saved entry is missing, Cirrove
asks you to sign in again.

The tray icon needs a panel that shows StatusNotifierItems. GNOME needs the
[AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/)
for that; KDE Plasma and most other desktops have it built in. Without a
panel that can show it, everything the tray does is also in the window.

**On Arch**, install the optional Files and GNOME integrations yourself
with `sudo pacman -S nautilus-python gnome-shell-extension-appindicator`.
Fedora and Ubuntu recommend both integrations, so check that they were
installed if you are missing badges or the tray icon. The Files binding is
called `nautilus-python` on Fedora and `python3-nautilus` on Ubuntu.
The GNOME extension package is `gnome-shell-extension-appindicator` on both.

If GNOME does not show the tray icon, log out and back in after installing
the extension, check that AppIndicator is enabled and that `cirrove-tray`
is running. You can use the Cirrove window while the icon is missing.

For Dolphin on Arch or Fedora, install the separate `cirrove-dolphin`
package. The shared Ubuntu release packages omit this extension.

The desktop package includes [Nemo](nemo.md) and
[Thunar](thunar.md) extensions. Install your file manager's Python loader
separately and reopen the file manager. The core package includes the
[Yazi installer](yazi.md). With Python 3 and Yazi installed, run
`/usr/lib/cirrove/cirrove-yazi-plugin enable` as your usual user and add
the printed setup line and key bindings. The installer leaves your settings
files alone.

## File size and local disk usage

A cloud file's **Size** is its full content size, even before it is downloaded.
The mounted view reports **Size on disk** as zero: downloaded content is stored
in Cirrove's private state directory, where disk-usage tools count it once.
This includes pinned files, recently opened files, metadata and pending edits.
Use Cirrove's availability indicators to tell whether a file is kept offline;
zero allocated space in the mounted view does not tell you that.

Tools that total logical sizes (including `du --apparent-size`) still show the
full cloud size. Tools that total allocated blocks exclude that remote content.

## Connecting a drive

Open **Cirrove** from your application menu and press **+** (or **Connect a
drive** on the empty page). Choose your provider. The connection details include the following.

- a **name** for the connection -- letters, digits, hyphens; it is what the
  command line calls the account;
- a **folder** where the drive should appear in Files. After you enter the name,
  Cirrove suggests `~/Cloud/Cirrove-<name>` and creates it when you connect.
  You can choose another empty folder if you prefer;
- whether to **allow changes**. Off, the drive is read-only: you can open
  everything and change nothing. On, files you save in the drive are uploaded.

For **OneDrive**, Cirrove uses its built-in Microsoft desktop registration
(`cirrove.org`) by default, which works directly for personal OneDrive accounts
and for work or school tenants where an administrator approves access. Leave
**Application (client) ID (optional)** blank and keep **Tenant (optional)** as
`common` for normal sign-in. If your organization restricts third-party apps and
requires its own Entra app registration, enter that registration's UUID in
**Application (client) ID (optional)** and its authority in **Tenant
(optional)**; see the [OneDrive setup guide](onedrive-setup.md) (and custom
build overrides via `CIRROVE_MICROSOFT_CLIENT_ID`). When a previous connection
used a custom client ID, Cirrove prefills it for the next OneDrive connection;
connections using the built-in app keep the optional field blank. Leave **Drive
ID (optional)** blank to list drives or enter a known
[SharePoint library ID](onedrive-setup.md#select-a-sharepoint-document-library-directly)
to look up that library alone. Use a separate label and empty local folder for
the library. The equivalent CLI option is `--drive-id`. If two drives have the
same name, compare the drive IDs shown beside them with the ID provided by the
library administrator before choosing one.

To [find libraries by site](onedrive-setup.md#choose-a-library-by-sharepoint-site),
leave the drive ID blank and paste the address into **SharePoint site URL
(optional)** or pass `--sharepoint-site` on the command line.

For **Google Drive**, no client JSON is needed for the normal sign-in. Cirrove
uses its own Desktop OAuth app; **Use another Google OAuth app** is an optional
development choice. The included app is currently in Google's Testing mode, so
only approved test users can finish sign-in. The public release needs Google's
app and Drive-scope review. See the [Google preview guide](google-drive.md).

**Sign in with Microsoft** or **Sign in with Google** opens your browser.
Choose the account there, return to Cirrove and select My Drive, a Shared Drive
or another offered collection. The selected drive then appears in the local
folder. That folder holds Cirrove's filesystem view and on-demand cache-backed
files; it is not a new folder created inside your cloud account.

From the command line, OneDrive uses `cirrove connect --label <name>
--mount-path <folder>` (add `--client-id <id>` and `--tenant <tenant>` when
using your own Microsoft Entra app registration). Google Drive uses
`cirrove connect-google --label <name> --mount-path <folder>`. The Google CLI
selects My Drive by default; pass an offered `--drive-id` to select a Shared
Drive. The window presents the available drives after browser sign-in.

For **Dropbox**, click **Sign in with Dropbox** and approve access in your
browser. Cirrove mounts your home drive in the displayed folder. Choose
**Allow changes** if you want to save files back to Dropbox. To connect an
eligible [shared folder](dropbox.md) separately, select **Connect a Dropbox
shared folder** before signing in. Each connection has its own write setting.

For **Nextcloud**, enter your server's HTTPS address and approve the
connection in the browser. Connections start read-only by default; turning on
**Allow changes** (`--write-access` on the command line) allows uploads,
ordinary-file renames and moves, folder creation and personal file deletion.
Cirrove watches the root ETag for changes and checks reported permissions
on received shares and group folders.
[Nextcloud guide](nextcloud.md)

### External drives

Cirrove 0.9.2 bundles **S3-compatible storage** (`ext.cirrove.s3`) and
[WebDAV storage](webdav.md) (`ext.cirrove.webdav`) in the core package.
Connect a bucket or an HTTPS collection using the
[plugin CLI](plugin-authoring.md#verify-install-and-connect) or GTK4.

In the [GTK4 window](desktop.md#external-provider-plugins), choose
**Connect a drive** and select either bundled plugin. For a reviewed
third-party plugin, use **Install plugin folder…** or `cirrove plugin install`
first. Enter the requested fields, leave **Allow changes** off and connect.
If the plugin offers several collections, select the one you want to mount.
For plugins using `fields` authentication, you can sign in again to rotate
credentials and switch a supported drive between read-only and writable.
Plugin OAuth sign-in is unavailable.

Review the publisher and check that Bubblewrap works before running a
plugin. The CLI-only `cirrove plugin verify` runs the executable. If the
namespace probe fails, the plugin has your filesystem access. Both official
plugins use [synthetic tests](compatibility.md#development-coverage).
Each endpoint needs its own live trial.

## iCloud development preview

[Canary 2](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2)
is the first published snapshot with the native iCloud adapter. It is also in
`main`, but not in 0.1.0 or Canary 1. The six registered integration criteria have
[bounded acceptance](benchmarks/icloud-full-integration-acceptance-2026-10-10.json);
this does not guarantee arbitrary-document fidelity or general reliability.
New iCloud accounts start read-only. For a fresh isolated read-only trial,
verify and install the core package using the
[0.9.3 release instructions](https://github.com/Dandiccf/cirrove/releases/tag/v0.9.3).
Use an isolated test system. Create new private directories for state,
socket and mount with mode `0700`. Substitute their absolute paths below. The absolute binary paths select the packaged version.
To test a source build without installing it, follow
[Development](development.md#local-checks) and substitute its matching
`./target/debug/cirrove` and `./target/debug/cirroved` binaries instead.

```sh
/usr/bin/cirrove connect-icloud \
  --label icloud-preview --apple-id YOUR_APPLE_ID \
  --state-dir /absolute/path/to/new-private-state \
  --mount-path /absolute/path/to/new-empty-mount

/usr/bin/cirroved \
  --state-dir /absolute/path/to/new-private-state \
  --socket /absolute/path/to/new-private-socket-directory/cirrove.sock
```

Keep the foreground daemon terminal open; in another terminal inspect it with:

```sh
/usr/bin/cirrove status \
  --socket /absolute/path/to/new-private-socket-directory/cirrove.sock
```

Enter the Apple Account password and any second factor only in Cirrove's local
prompt. The encrypted session is retained in the isolated account data with its
sealing key in the desktop keyring; Cirrove imports no other client's credentials.
Read-only is enforced by Cirrove locally, not a narrower Apple session consent.
Do not add `--write-access` for a first trial. Explicit writable validation needs
disposable owned files and independent content verification.

Native iWork support means bounded archive-copy workflows, not Pages/Numbers/
Keynote editing or saving in Linux applications. Calc imports flattened the tested
Numbers SUM formula; Office exports do not update the native source. Permanent
deletion is unsupported. See the [integration status and tested limits](icloud-write-integration.md#tested-samples-and-implementation-limits).

If a save is uncertain, retain its operation ID and local recovery data. Inspect
status/recovery before submitting again; do not delete journals, checkpoints or
Stage files to make a test pass. Existing-state migration, compatible recovery and
any installation transition are separate from this fresh read-only trial.

### iWork documents in Cirrove mounts

Cirrove 0.2.0 presents confirmed Pages, Numbers and Keynote packages as single
document files.
Opening or inspecting a document may download its complete canonical archive to
establish its exact size. Listing names alone does not download archives. Ordinary
folders whose names end in `.numbers`, `.pages` or `.key` remain folders.

Deleting one of these documents through the mount queues the exact original for
iCloud recovery; status reports the separate provider confirmation. It does not delete the package's generated contents individually.
A file manager's “permanent delete” wording means bypassing its local Trash;
iCloud permanent deletion is unsupported. Native document rename/move and atomic
editor replacement through the containing folder remain unsupported; use the
explicit native archive workflows for validated replacement.

## Files and what happens to them

**Opening** a file downloads it. Large files start streaming at once; the
rest arrives as the application reads. The cache holds up to the limit shown
in the window (5 GiB by default) and evicts what you have not used in longest.

**Saving** a file in a drive that allows changes writes it locally first and
uploads it in the background; the application that saved it is done as soon
as the local write is. `cirrove status` shows how many changes are still on
their way. Turning the machine off before they are sent does not lose them:
they are written durably and resume at the next start.
Google Docs, Sheets, Slides and Drawings appear as read-only `.gdoc`,
`.gsheet`, `.gslides` and `.gdraw` packages. Open one and choose an export
format. For example, a Drawing offers SVG, PNG and PDF. Native documents
and shortcuts stay read-only even on writable Google Drive connections.

**Names.** OneDrive refuses some names Linux allows -- the characters
`" * : < > ? \ |`, a trailing space or period, Windows device names such as
`CON` or `COM1`, a `~$` prefix -- and Cirrove refuses them at the moment you
choose them ("Invalid argument" in most applications, "File name too long"
past 255 characters) rather than accepting the file and failing to upload it
an hour later.

**Any file manager works.** Open a mounted drive like any other folder.
Seven file manager integrations offer offline controls,
browser access and sharing for eligible items. Choose the one you use.

- **GNOME Files (Nautilus)** shows emblems, a Cirrove column and Properties.
  The OneDrive menu also checks access and offers checked permanent deletion
  for eligible files.
- **KDE Dolphin** uses native KF6 C++ plugins for emblems and actions, including
  a Qt6 sharing dialog. Use `cirrove item-access` and `cirrove delete-permanently`
  in a terminal for the OneDrive checks and permanent deletion.
- **[Nemo](nemo.md)** on Linux Mint and Cinnamon adds emblems, a Cirrove
  column and a GTK3 Properties tab.
- **[Xfce Thunar](thunar.md)** shows actions inside Cirrove mounts. Press
  Alt+Enter for the GTK3 Properties tab. The `thunarx-3` interface lacks
  dynamic file-icon emblems.
- **[Folio](folio.md)** on Omarchy shows a Cirrove sidebar, status badges,
  single-item actions and cached-only file details in Columns view.
  Refresh custom paths outside `~/Cloud/` with the widget or
  `scripts/install-folio.py` and press F5.
- **[Strata](strata.md)** adds custom provider icons, availability badges
  and **Show availability** with a provider-enabled build.
- **[Yazi](yazi.md)** on Omarchy, Hyprland or SSH shows a non-blocking
  status bar and optional `Linemode:cirrove` labels. Bind `pin` and `unpin`
  to keep items offline or release them. Over SSH without a display,
  `open-in-browser` shows the verified address and `share` shows sharing
  status without creating a link.

**Opening an item in the browser.** Right-click one file or folder and
choose **Open in Browser**, or use the Yazi `open-in-browser` binding.
In a terminal, name the item by its path:

```sh
cirrove open-in-browser ~/Cloud/Work/Documents/report.docx
cirrove open-in-browser --print-only ~/Cloud/Work/Documents/report.docx
```

The second command prints the address without opening it. Cirrove looks up the
item in the connected account, so this also works in linked libraries and after
you rename or move something. It does not create
a sharing link or change who has access, and the browser may ask you to sign in.
Folio and Strata need their Cirrove integration.

- An item that has not reached the cloud has no page yet. Cirrove says so; try
  again after the upload.
- OneDrive needs a connection and a valid sign-in for each lookup.
- Nextcloud uses the server's short `/f/` address. A server without rewritten
  addresses may answer that the page does not exist.
- Dropbox opens the selected folder or file preview under `www.dropbox.com/home`,
  including mounted shared folders.
- iCloud Drive (preview) checks the selected item, then opens the Drive
  landing page. You may need to find the item again there.

**Managing cloud sharing.** Right-click one file or folder
and choose **Manage Sharing…**, use the Yazi `share` binding or run
`cirrove share` in a terminal:

```sh
cirrove share ~/Cloud/Work/Documents/report.docx
cirrove share --print-only ~/Cloud/Work/Documents/report.docx
cirrove share --status ~/Cloud/Work/Documents/report.docx
cirrove share --create-link --audience anyone --access view ~/Cloud/Work/Documents/report.docx
cirrove share --dialog ~/Cloud/Work/Documents/report.docx
```

Without flags, `cirrove share` opens the item's verified cloud sharing page in
your browser (`--print-only` prints the address without opening it, `--status`
and `--status --json` inspect available sharing options without opening a
browser or changing grants, and `--dialog` opens Cirrove's native **Manage
Sharing** window). Creating a new sharing link requires an explicit confirmation
(**Create Sharing Link** in the dialog, or `[y/N]` on an interactive terminal /
`--yes` with `--create-link`), a drive with **Allow changes** enabled, and an
item whose current content is already in the cloud. At the top of a mounted
drive, or on a read-only connection, Cirrove explains why a link cannot be
created there and offers opening the drive or item in the browser.

- **OneDrive** creates view or edit links (`1drv.ms` or SharePoint HTTPS) for
  anyone with the link or, on work and school accounts, people in your
  organization, with an optional future UTC expiration date (`YYYY-MM-DD`).
  OneNote notebooks open in the browser instead of creating a link.
- **Google Drive** creates `anyone` view or edit links when the account has
  permission to share the item (`canShare`), including `.gdoc`, `.gsheet` and
  `.gslides` document folders without downloading cold exports. Eligible
  Workspace accounts can also share within their domain with file discovery
  disabled. Google Drive does not offer link expiration dates here.
- **Nextcloud** verifies the item's `oc:fileid` via WebDAV and opens its
  `/f/<id>` page in the browser, explaining that Nextcloud's sharing API
  addresses items by mutable path rather than immutable file ID so links are
  managed safely in Nextcloud itself.
- **Dropbox** can create confirmed view-only links on writable connections
  with both `sharing.read` and `sharing.write`. Without both scopes, sharing
  opens in the browser. [Sign in again](dropbox.md) to request the new grant.
- **iCloud Drive** does not offer the action.

**OneNote notebooks are read-only.** A notebook is a folder in OneDrive, and
what is inside it are section files that only OneNote knows how to write. You
can open the folder, read the sections and copy them out. Changing anything
inside a notebook is refused, because a file manager or a text editor saving
over a section would damage the notebook rather than edit it.

**Renaming and moving folders.** Within one writable collection you can
rename and move ordinary folders on OneDrive, Google Drive, Dropbox
(including eligible shared folders) and iCloud Drive (preview).
Nextcloud, S3 and WebDAV refuse folder moves and renames.
The new OneDrive folder operations, Dropbox shared-folder writes and
native sharing links have [synthetic coverage only](compatibility.md#development-coverage).

**Deleting files and folders.** OneDrive and Google Drive allow empty-folder
removal. Dropbox and Nextcloud refuse folder removal. Cirrove uses the
built-in providers’ own trash and refuses a `.Trash` folder in the mount root.
S3 and WebDAV deletion can be irreversible. Check the
[WebDAV folder deletion risks](webdav.md#server-requirements-and-limits)
and [deletion policy](adr/0008-deletion-and-the-recycle-bin.md).

**Checking OneDrive access (0.5.1 and later).** Version 0.5.0
does not include **Check OneDrive access…** or `cirrove item-access`. In
0.5.1 and later builds of GNOME Files with
the Cirrove extension, right-click one file or folder in a OneDrive mount
and choose **Check OneDrive access…**. To check the open folder,
right-click its background. This also works at the top of a mounted
library. The dialog shows the direct role, mount mode and any
reported restrictions on a versioned file. It makes
a fresh inquiry when you click. You can close it without opening a
deletion prompt. If the selection changed, select the item again.
If an older service cannot confirm which mount it checked, Files hides
the result. Use the terminal to check a proposed move.

**Folder: Add right unknown** means the service has no explicit answer
about creating a child here. You may see this even as the owner. A
sharing role or a successful save in another folder cannot settle the
question. A read-only mount still prevents creation. In the terminal,
use `cirrove item-access work --path .` to check the top of the drive
labelled `work`.

If SharePoint returned **no list item for this root**, Cirrove could
identify the library but could not read creation rights from a list
entry for the top folder. If you plan to save in a subfolder, check
that folder directly, for example with
`cirrove item-access work --path "Team notes"`. Its rights can differ.
A successful save there does not establish access at the top level.

On a writable OneDrive mount, Files and the terminal also warn when
a previous attempt to create a file in this folder failed with a
permission error and the save is still marked failed. Check those
saves before trying again. This warning describes the local upload
history. Your access may have changed. Older failures can lack a
recorded reason, so no warning does not mean you can create files.

When an edit link names your work or school account, Files can show
a separate notice. Cirrove does not open the link. To check for access
through a group, choose **Check group access**. Cirrove asks Microsoft
about your membership in eligible groups on that item and refreshes the
whole result. **Close** skips the membership check. Select the item
again if the connection changed, someone replaced or edited the file,
or the shortcut now points elsewhere. Files hides **Check group access**
when an older service cannot compare the selected item across requests.

Before renaming a file, choose **Check current folder** if offered.
On writable mounts, you can also check an eligible file when SharePoint
omits its rights or the file’s retention policy is unavailable. Checking
the folder cannot resolve an unknown file policy. If SharePoint explicitly
reports that the file lacks
Edit or Delete, the rename is already blocked. Cirrove asks about the
folder only when you choose the option. It then checks the file and
folder again. Files verifies that the folder is still the file’s parent
and shows the latest Add result. Another folder
can have the same name after a move. If an older service cannot identify
the file and its parent, Files omits this check.
If the folder lacks Add, Cirrove blocks the file rename
even though you can edit its contents. An unknown Add right leaves the outcome
open. The check never renames anything. You can close the first dialog
without asking for folder access.

**Direct role: Unknown** can appear even when you can open a file.
OneDrive can show the owner your Read grant while omitting that grant
from the list you receive. Check the rights shown for each action.

For example, you might see **Direct role: Read** and **Group role: Write**.
The group may give you editing rights. Neither a link nor a group role
unlocks the permanent deletion prompt. **Group role: Unknown** can mean
that Microsoft did not show the group to Cirrove.

**OneDrive returned no sharing entries** means
the list Microsoft showed you was empty. You may still have access
through a group. For example, you might be able to open a shared
document while both roles are unknown. Ask the owner to check the
grant if you need to change the file.

**SharePoint lists site groups** means the sharing list includes groups
managed by the site. Cirrove cannot tell from these entries which groups
you belong to. Ask the site owner to confirm your access.

**Inheritance is unknown** means OneDrive did not confirm where the
reported role came from. A permission on a parent folder can still
apply. Creating a file in someone else’s shared folder does not
guarantee that OneDrive will report you as its owner.
If OneDrive reports an inherited grant, another grant on the
item itself may also exist. For a shortcut, this information describes
the target. Neither result establishes permission to edit or delete.

After **Check group access**, Files can also report an inherited grant
for the group role. This describes the group separately from your direct
role. The terminal shows the two origins separately with `--groups`,
including for a proposed destination. A missing group origin leaves
inheritance unknown, even when the owner shared a parent folder.

When OneDrive returns permissions in several pages, Cirrove reads the
list again. A change or an interrupted check can leave the result
unavailable. Check again before acting. A failed check gives no reliable
answer about your current rights. The terminal
command `cirrove item-access` shows how many pages it read for the item
and any destination folder. The recheck can take fewer pages even when
the same grants are present. These counts say nothing about which actions
OneDrive will allow.

On work or school accounts, Files and the CLI
also show which rights SharePoint reports for the selected item when
available. Check **Add** on the destination folder, **Edit** for a
replacement and **Delete** for removal. A shortcut can have different
rights from its target. Cirrove checks the target. If SharePoint reports
**Delete** as **no**, Cirrove withholds permanent deletion confirmation.
If it reports **yes**, Cirrove requires another **yes** before sending
the confirmed request. If the second check returns no rights information,
Cirrove stops. Check the file again before retrying. When neither check
returns rights information, the direct sharing role and policy checks
still apply. A reported right alone never enables permanent deletion.

On a read-only mount, **SharePoint reports for item** shows Edit and
Delete for a versioned file or Add and Delete for a folder when those
rights are available. The terminal also shows the destination folder
rights for a proposed move. A “yes” describes the SharePoint account.
Cirrove still blocks changes on this mount. If the line is absent,
do not infer that SharePoint denied the rights.

For a folder, check **Create files or folders**. A move inquiry in the
terminal shows **Create in destination folder** separately. Even an owner
may see **Permission unverified** because the check creates nothing.
**No direct write grant reported** leaves group and link rights open.
A read-only mount prevents creation through Cirrove.
On a writable Business or SharePoint mount, Cirrove checks
the destination when you create a file or folder. If SharePoint reports
no add right, the application receives **Permission denied** immediately.
Cirrove also checks the relevant rights when you open a file for editing,
truncate it by path, rename, move or remove an item. A file manager
can still show an action that Cirrove refuses when you select it.

Cirrove checks these rights again before sending a queued change.
For example, if you open a file to edit and the owner switches you to
read-only, your application can still save a local copy. When SharePoint
reports the lost edit right, Cirrove stops the upload. This also applies
when resuming a transfer. A checkout while Cirrove is stopped can
prevent the remaining bytes from uploading after restart. You can
still [export the entire saved edit](#when-a-save-does-not-reach-the-cloud),
including the part that OneDrive already received.

If rights are missing from the response or the connection is temporarily
unavailable, Cirrove can still accept a local save. Check the save status
before assuming others can see it. Even when SharePoint reports edit
rights, an upload can fail. Export any failed edit to a local folder
outside the mount before changing the connection.

Files and the terminal show **Rename** and
**Move to another folder** separately when SharePoint supplies rights.
A rename checks Edit and Delete when SharePoint reports file rights.
When you rename a file on the mount, Cirrove checks Add on the
current folder even if the file inquiry returns no rights, fails
temporarily or times out. If SharePoint asks Cirrove to slow down,
the folder check can wait until delivery. If both inquiries are
unavailable, the new name can appear locally before OneDrive accepts
it. Renaming does not send a deletion request. For ordinary folders, keep the
source and destination on the same drive and follow the same shortcut route.
Moving a file to a different folder checks Edit and Delete on the
source and Add on the destination, even if the name stays the same. **Rename or move**
appears when the mount or a metadata rule blocks both actions or the
information needed to distinguish them is missing. Cirrove
checks the source policy again before sending a queued change on a work
or school account. If the check is refused, check the original location
online and ask the owner about the policy before retrying. A new local
name alone does not confirm that the online name changed.

For an ordinary folder or versioned file, **Recycle bin** shows whether
the mount or a retention rule blocks removal. An unknown policy can
mean Cirrove could not read it. A refused policy
lookup stops the queued removal. Check the original item and policy
before retrying. An item disappearing from the local view alone does
not prove it reached the online recycle bin. The folder's own deletion
rule does not say whether you can create files inside it. The mount root
and selected shortcuts have no recycle summary.

For an ordinary versioned file, compare **Replacement** with **Permanent
deletion confirmation**. A file can be readable on a writable drive even
when your direct grant covers only reading. A group or link may give you
other rights. A checkout can hold an upload, and a retention rule can
prevent content changes independently of deletion. Passing the local
checks means Cirrove can ask for confirmation. Microsoft can still refuse
the operation. The inquiry never attempts an upload or deletion.

A pending content update means OneDrive reports
an operation that could change the file online. Cirrove withholds
permanent deletion. Wait for the update to finish, check the online
version and select the file again. This warning is separate from an
unsent local save.

A group can give you access even when OneDrive omits the group from
the permissions you can see. A save through another client can succeed
while OneDrive refuses an upload session.
Cirrove can save small edits directly on a linked OneDrive Business
drive when the file belongs to the same organisation. This applies to
existing files up to 320 KiB after editing. If someone else changed
the file, export your local copy and compare it with the online version
before trying again.

If Cirrove asks you to resolve local changes, check whether the save
has finished uploading. For a refused save, [export a recovery copy](#when-the-cloud-refuses-a-change)
before deciding how to resolve it. Check the online file and select it
again. A direct Write role alone cannot clear this warning.

Removing a OneDrive shortcut can leave an upload in progress. A queued
save can still reach the original file if you retain access. Check the
save status and the owner's online copy. If the owner removed the target
and Cirrove reports a conflict, export the local edit before resolving it.
See the [Business account trial](benchmarks/microsoft-shortcuts-2026-12-24.md#pending-edit-results).

In the terminal, use the account label
and the file's path relative to the mount, for example
`cirrove item-access work --path "Documents/Report.docx"`. The command asks
the running service for the mount mode and the strongest sharing role that
identifies your Microsoft user. If a grant includes a tenant ID for that
user, Cirrove counts it only when the ID matches the tenant you signed in
to. Cirrove also checks the tenant SharePoint reports for the selected
file or folder, including the destination of a proposed move. If it differs or is invalid, the check stops.
Cirrove applies this check to folders and shortcuts along the
selected path during a role inquiry and before permanent deletion.
This can happen for a guest who can still open the file in a browser.
Cirrove also stops a pending upload, move, rename or recycle
when the corresponding check reports a different tenant. This applies
to the destination folder for new files and folders too. If an upload
stops, export your local edit before changing accounts. Verify the
account and library before retrying.
The check does not change the file. A read-only
mount stays read-only even when Microsoft reports Write or Owner. Unknown
means Cirrove could not identify a direct grant. Access through a group or
link may still work. Cirrove skips ambiguous grants that also list
sharing link recipients. If a permission appears twice or a later page
cannot be checked, Cirrove stops the inquiry. Refresh and check again
before relying on an earlier role. Cirrove checks the current name, parent and item type even for
packages and files without a usable version, including on read-only
mounts. These items can show a role but cannot be selected for permanent
deletion. If the location or version is stale, let the drive refresh and
check again. The check excludes grants expiring within 2.5 seconds.
If a role expires while Cirrove checks another path, run the command
again. Before a permanent deletion prompt, the CLI and Files check
the earliest reported expiry among the selected files. If it has
passed, select the files again. The CLI, Files and
the Cirrove window also check expiry after confirmation. The CLI and Files
stop the remaining requests if any selected role expires, even with
`--yes` in the CLI. Check which files remain before selecting again.
Earlier deletions cannot be undone. Older development services may omit
expiry information.

When the running service reports a read-only OneDrive mount, Files hides
the permanent deletion check, the Cirrove window disables the action and
the CLI stops before asking Microsoft about the file, even with `--yes`.
You can still inspect access and keep files offline on ordinary read-only
mounts. Older services may omit the mount write status. In that case the
clients still require the file checks before asking for confirmation.

“Inherited grant reported” means Microsoft identified a parent folder
as a source of the displayed role. Cirrove compares both drive and item
IDs when Microsoft supplies them. “Inheritance unknown” means Cirrove
cannot tell where the role was assigned. This is common on work accounts.

On a work or school account you can also ask about group access.

```sh
cirrove item-access work --path "Documents/Report.docx" --groups
```

Cirrove reads the item's sharing list once for both roles. If eligible
groups are present, it checks the tenant and asks Microsoft which
of those groups you belong to. Cirrove shows the strongest confirmed group role on
a separate line. With `--destination-folder` it checks both items. A file
may show Read for you and Write through a group. The result does not
enable permanent deletion. Unknown can mean the link points to another
organisation, Microsoft omitted information or the check timed out.
Cirrove checks up to 100 eligible groups per item in batches
of 20. If there are more than 100, Cirrove skips the membership query.
An incomplete check leaves the group role **Unknown**. If Microsoft
asks Cirrove to pause requests, the final location check can also fail.
Wait for the retry interval before repeating the inquiry.
Cirrove excludes group grants expiring within the same 2.5-second
window as direct grants. It checks the selected location after the group
lookup. If the file moved, refresh the drive and select it again.
Personal accounts and SharePoint site groups are outside this check.

For a versioned OneDrive file, `item-access` reports **Checked out**,
**Published** or **Unknown**. If the file is checked out, other people
may be unable to edit it. Cirrove can still compare roles with a
destination folder, but refuses permanent deletion even if you hold the
checkout. It never checks a document in for you. Published or unknown
status does not establish permission to edit or delete the file.
Contradictory checkout information stops the
file check. Check the document in the library view before trying again.

For a checked-out file, **Checkout for replacement** in the terminal
shows whether Cirrove can match the checkout to your account. Older
services may leave ownership unknown. A match does not override the
mount mode, a retention policy or the provider's decision.

On a writable work or school mount, a checkout that Cirrove cannot
match to you can prevent opening the document for editing, renaming,
moving or recycling it. Reading remains possible if you have access.
Even if you see the published version online, someone else may have
the document checked out. Ask them to check it in and try again.

If the checkout starts after you open a file or you work offline,
the editor can finish saving before Cirrove checks the remote document.
Cirrove holds the upload if a reported checkout cannot be
matched to your account. Your edit stays local. Export a copy if needed.
Export the local edit before retrying. Even if all bytes reached the
upload session, OneDrive may still show the original document. Once
the document is checked in, retry the failed save. Check-in alone can
change the remote version. If Cirrove then reports a conflict, use
**Keep both copies** to create a separate file and verify both versions.
In a [two-account test](benchmarks/microsoft-checkout-2026-12-24.md#late-checkout-copy-result),
both users could open the original and the recovered edit after restart.

The retention policy lines cover deletion, content updates and metadata
changes such as editing a title. The record lock is separate from checkout.
Neither the lock nor a metadata setting tells you whether a move will work.
Your organisation can block one action while allowing another.
“No restriction reported” describes the policy alone. Microsoft can still refuse the operation. “Unknown” means Cirrove
has no answer for that restriction. Cirrove skips this check for
recognised Personal accounts. If it cannot identify the account type
from the saved tenant ID, the check fails.
If the policy request fails, Cirrove reports the failure and stops
permanent deletion. A missing label leaves the other checks in effect.
This also applies when Microsoft returns just
the matching label resource identifier. The policy remains unknown.
If the response identifies another drive or item, Cirrove treats the
check as failed. Export any pending edit before retrying.

On writable Business and SharePoint mounts,
Cirrove checks for explicit restrictions before accepting a local change.
A content restriction blocks editing or replacing the file. A metadata
restriction blocks renaming or moving it. A deletion restriction blocks
recycling it or removing it as the source of a replacement. If the policy
is unavailable, a local change may still be accepted.

Cirrove checks the content rule again while
replacing a file, even when resuming an upload. A rule blocking updates
and a refusal to let Cirrove read the rule can both stop a save from
reaching OneDrive. The latter can happen even if you can edit the file
in a browser. Your local edit stays available for export. Check the
reported reason with your administrator before retrying. A restriction
on deletion alone does not block a replacement.

For a versioned file, **Permanent deletion confirmation** summarises the
local checks on the selected file. **Unavailable** means Cirrove would
withhold the prompt. **Local file checks passed** means the file met the
prerequisites at inquiry time. The deletion command checks the selection
and mount again. Microsoft can still refuse. The inquiry never deletes a file.

Before moving a versioned file, add `--destination-folder "Team/Reports"`
to the command. Use a folder path relative to the same mount. For the
top level of the mounted drive, use `--destination-folder .`. To inspect
that folder on its own, run `cirrove item-access work --path .` with
your connection label. The dot always refers to the mounted drive, even
if the source is inside a linked library. Use the linked folder's name
to check that folder instead.

Cirrove looks up the file and receiving folder separately. The current
service checks that the original connection is still running before
looking up the folder. If the connection restarts, select both paths
again and repeat the command. If the CLI reports **Connection continuity
unknown** or warns that it could not confirm both paths, update the
service and repeat the comparison.

Cirrove checks both names
and compares the immediate parent IDs in their metadata. It also checks
each named folder along both paths. Deep paths can take longer and may
time out. If a move or rename interrupts the check, wait for a refresh
and select the file and folder again. The command flags different
drives, including those reached through shortcuts. Microsoft Graph cannot
move an item between drives in one move request. Two Write roles do not
guarantee a successful move. Cirrove also flags a read-only mount and
different shortcut paths within a drive. If two shortcuts open the same
library, use the same shortcut for the source and destination. This command
never moves the file.

**Proposed move** summarises a comparison on
a writable mount when Cirrove confirms both paths on the same connection
and shortcut route. With an updated service, the command checks the
file and then the destination a second time. It uses the latest rights
for each. If the file, version, destination or shortcut route changed,
select both paths again. Older services may support only the first
lookup for one or both paths. These checks happen in sequence. Rights
can still change before you move the file.

Check whether a direct write grant is missing for the source file, the
destination folder or both. Group or link access may still allow the
move. A source retention block takes precedence. If the policy cannot
be read, Cirrove still shows any known missing item right.
**Permission unverified** leaves the decision to OneDrive even when
both roles are Write.

When SharePoint reports item rights, **Proposed move** distinguishes
a missing Edit or Delete right on the source from a missing Add right
on the destination. Even with all three rights, the move remains unverified.

To check a rename, specify the file's current folder as the destination.
For example, use `cirrove item-access work --path Documents/Report.docx --destination-folder Documents`.
The command compares the file’s parent with the selected folder and
warns if SharePoint reports no Add right there. If Cirrove cannot verify
the folder, select the file again and check that the service is up to date. In a Business test, OneDrive refused
renames in a view-only folder even though the files reported Edit.
Verify the new name online after renaming.

Cirrove also warns when the destination is inside a
top-level desktop trash folder such as `.Trash` or `.Trash-1000`.
Cirrove blocks moves into those folders even with two Write roles.
You can still try to move an existing file out.

Cirrove checks the source again when sending
a queued rename, move or removal to OneDrive. It also checks the
destination for moves between folders and the current folder for file
renames on Business and SharePoint connections, even when the file
rights are missing. A change can appear locally before these
checks run. If access changes, check the connection for failed changes
before assuming that OneDrive received the update. A failed move can
still appear at the destination after restarting Cirrove. Check the
original location online before retrying. In the CLI, look for
`stuck_changes` in `cirrove status` even if `failed_uploads` is zero.

When you select a file shortcut, the reported role belongs to the target.
To move or permanently delete that file, select the original file. A file
inside an ordinary linked folder can still be selected through the folder.
If the link opens a notebook package, Cirrove stops the check for files
inside it. Open the notebook in its own application.
Use the original path if a shortcut points directly
to another shortcut or leads back to an ancestor. Cirrove refuses these
paths before asking for the role.

**Permanent deletion on OneDrive** requires a separate confirmation and applies
only to files. The window, Files and the command line
check for a writable mount, a file version and a direct Write or Owner role
before confirmation. Use an updated client and service together. The service
refuses requests that identify a OneDrive file by path alone. It checks the
role, retention policy, checkout status, file version, folders and shortcuts
along the path again with OneDrive before sending the request. If a folder
moves, a shortcut changes or a required lookup fails, Cirrove stops.
In Files, review the connection, selection
count and paths in the permanent deletion window. Scroll to check
the entire list. Each quoted path starts within the mounted drive.
A line break appears as `\n` and a literal backslash as `\\`.
Choose **Cancel** or press Escape if the selection is wrong.

If two paths lead to the same OneDrive file, Files and the CLI stop before
deleting anything, even with `--yes`. Select the file only once.
If the service or connection restarts after the check, select the files
again, even if their names and versions are unchanged. Files also stops if a remaining file moves or disappears.
Use matching client and service builds. Older services may supply roles
but omit the mount or connection details required for permanent deletion.
Version 0.5.0 does not support `item-access`. If the mounted folder or selected
file changes, start again from the current location. With several files,
earlier deletions may already have succeeded when a later check fails.
A temporary Write or Owner grant must last through the 2.5-second check
window. If it expires too soon, the role is missing or the check fails,
Cirrove refuses permanent deletion even if Microsoft might allow it. Microsoft can
still reject a request. Refreshing the sign-in does not extend the check
window. If a deletion request times out, check the file in OneDrive
before trying again. A timeout alone cannot tell you whether it succeeded.

**Keeping files offline.** In Files, right-click a file or folder in the
drive and choose **Keep offline**. Cirrove downloads it -- for a folder,
everything beneath it -- and holds it in the cache no matter what else you
open; it reads even with no network. A check mark on the icon means the
version is kept here. A synchronising emblem means some bytes are missing.
Check the jobs list to see whether a download is running. The
**Cirrove** column (View → Visible Columns) says the same in words. **Stop
keeping offline** releases it. Kept content counts against the cache limit,
and the window shows how much of the limit pinning has claimed.

**Alt+Enter** on a file opens its properties; a **Cirrove** section there shows
whether it is kept offline, how much of it is on this computer, and where it is
in the cloud.

The file status counts only cache blocks of the
expected length. The pin summary includes the space for checksums and
skips blocks that differ in length from the cache index. Cirrove verifies
checksums when it reads the content. Open the file offline to check that
you can read it before relying on a local copy.

**After an online edit.** A file can stay pinned while the new version
still needs to download. The pin summary stops
counting the previous version once the index identifies the replacement
for a directly pinned file. A folder total cannot tell you whether one
particular file is current. Check the file before going offline.

For example, run `cirrove paths --label work Documents/report.txt`.
If the first byte count is smaller than the second, check
`cirrove jobs work`. If no download is running, use
`cirrove pin work --path Documents/report.txt` to fetch the current
file again. Wait for completion and check the byte counts again.
This command pins the file directly, even if a folder already covers it.

**Current version cached temporarily** (added in
0.5.1) means opening the file brought
all its bytes onto this computer, but Cirrove can reclaim that space.
A pin can still cover an older version. Repeat the pin command above
while connected, even if both byte counts are equal. Check that the
temporary message disappears. Files and
Dolphin withhold the check mark in this case. If you pinned the file
directly, right-click that file alone and choose **Keep current version
offline** to renew the pin without releasing it first. If you pinned the
parent folder, **Keep offline** on the file adds a separate file pin.
Update the service and file manager extension together to see this distinction.

**While it is downloading.** Keeping a folder offline can take minutes, so
Cirrove treats it as work in progress rather than as a button that hangs. The
connection's **Kept offline** section says what is arriving and how far it has
got -- files and bytes against the total -- and **Stop** ends it. Stopping
releases the pin: you asked for the folder, not for part of it, so nothing is
kept for it afterwards. A failed download stays visible until you dismiss
it. Even a partly downloaded file can retain
completed blocks. The file still counts as unfinished. Once you have
access again, choose **Keep offline** again to fetch missing data.
A readable part of a file does not mean the whole file is available.

If you choose **Keep offline** through a second
shortcut to the same file or folder, the first download continues.
Check **Kept offline** for its progress. You can still keep a file
separately while its parent folder downloads.

The window checks which connection you selected
before keeping a new item offline. If the connection changes, reopen the
chooser and select the item again. In Files and Dolphin, reopen the
menu after reconnecting. Both offline actions require an unambiguous
connection. Update the desktop, file manager extensions and service
together. Older services can refuse these actions.

For example, to keep a folder offline on the connection labelled `work`,
run `cirrove pin work --path Documents/Reports --recursive`. The command
shows download progress. Ctrl-C stops waiting while the download continues.
Use `--path` for linked libraries. The `pin --item` lookup searches only
the connection's primary drive.

`--recursive` on a single file keeps that file.
The optional `--bytes` sets a minimum reservation for a file or folder.
A smaller value cannot reduce the space needed for content and checksums.
A larger value leaves less space for other pins. The service also reserves
room for ordinary reads and temporary downloads. If an updated service
shows less space for new pins, existing pins remain registered.

You can keep a folder and one of its files
offline separately. Removing one pin leaves the other in place.
Each pin reserves its own space. Both can use the same copy on disk.
If you used overlapping pins on an older version, choose **Keep
offline** again for the items you still need while connected. An
upgrade cannot recover a protection record that was already lost.

- Check the folder with `cirrove paths --label work Documents/Reports`.
- List pins with `cirrove pins work`. The list refreshes periodically. It can
  briefly show the previous selection after you pin or unpin. Check the same
  label and path with `cirrove paths --label work Documents/Reports`,
  then check the list again before repeating the action.
- Stop keeping the folder offline with `cirrove unpin work --path Documents/Reports`.
  A file marked `pinned via folder` gets its offline protection from a
  parent folder. After you remove that protection, a file can show
  `not pinned` and still have bytes on disk. Cirrove can reclaim those
  bytes when it needs space.
- If the path no longer resolves, run
  `cirrove pins work` and copy the
  matching pair of arguments into `cirrove unpin work --item ID --drive-id DRIVE`.
  Check the drive when two libraries list the same item ID. This works offline
  with a running service. The recorded-drive option requires both the new
  CLI and service. It is unavailable in 0.5.0.
- Check jobs with `cirrove jobs work`. A small download may already have
  finished. To stop a running job, use
  `cirrove stop work --id <id>` with the ID from that list.

## The window and the tray

The window lists each connection with its state, account, whether changes are
allowed, its folder and its cache limit. Use **Mount** to reconnect a saved
drive or **Unmount** to disconnect it. **Sign in again** appears when a
password change, revoked consent or an administrator's policy interrupts
access. For iCloud, sign in through the dialog in Cirrove. For OneDrive,
continue in your browser. **Remove** takes a connection out of Cirrove; it is
offered only for an unmounted drive, and asks differently when it detects
changes that never reached the cloud, because removing the connection is the
one way to lose them. In 0.4.0 and 0.5.0 that check omits `failed` saves,
unapplied folder changes, dirty working files and rows past the oldest 1,000
upload records (0.9.2 counts all of them); because `cirrove recent`
does not report an unmounted drive's journal, always follow steps 1–2 of
[Removing Cirrove](#removing-cirrove) (inspecting **Recover local changes** ->
**Save a local copy…** or the offline `recovery-saves` and `recovery-working`
commands after unmounting) before removing a connection. What **Remove** takes
out of settings is set aside under the state directory, not deleted, and
nothing in the cloud is touched.

**Recent activity** at the bottom of the window lists what changed lately:
files that arrived, changed or went away in the cloud since the service
started, and files saved here with where they are -- waiting, uploading, in
the cloud, or refused. The tray menu shows up to five entries per connection.
The tooltip shows the number of entries without filenames.

Open the arrow beside **Check for updates** and turn off
**Show recent activity in window and tray** to hide both lists and the count.
The tray may take a second to refresh. This setting leaves recovery warnings,
the journal and `cirrove recent` available.

Switching a connection to read-only keeps earlier failed and unconfirmed changes
visible. It does not retry them. Completed replacement activity keeps the
document name recorded when that save finished, even if the file is later
renamed. If local recovery is temporarily unavailable, previously known warning
counts stay visible until Cirrove can inspect the journal again.

The tray shows one icon for all connections: a cloud when everything is
ready, transfer arrows while something is being fetched or sent, an
exclamation mark when a person must act. Its menu opens each drive's folder,
mounts and unmounts, and opens the window.

**Linked library updates unavailable** (in 0.5.1 and later)
means the main OneDrive is connected,
but Cirrove cannot check at least one linked library for changes. Shared
folders may still open. If a listing looks stale, check the folder in the
browser before relying on it. Cirrove retries in the background.

## When a save does not reach the cloud

An upload can fail if the cloud runs out of space or you lose write access.
The cloud may still have an older version or no file at all. The window
shows **Saves that did not reach the cloud** with a count. In the activity
view, **saved here · upload failed** identifies a failed upload.
Version 0.5.0 reports only the `failed` state; 0.5.1 and later
add the specific failure reasons below in `cirrove recent`, the window, the
tray and **Recover local changes**. **No edit permission** means SharePoint reported that you could
not edit the file at that step. A checkout or retention rule can also
block an edit. **Retention check unavailable** means Cirrove could
not confirm the policy. Export the edit before asking the owner to
check access. When access returns, use **Try again** and check the
online copy. In a [two-account test](benchmarks/microsoft-move-rights-2026-12-24.md#local-edit-hold-and-restoration-result),
restoring permission alone left the failed save on the computer.
Run `cirrove recent` and look under **Saved here** for the state, name
and size of each local change.

Select a saved version in **Recover local changes**
to see its failure reason (0.5.0 lists the versions without per-version
reason labels). If several versions have the same name, compare the version
number and size before exporting. **Upload failed** can mean the service
has no more specific information. **Permission error** leaves the
failing step unknown. **Permission check failed before upload** means
the check stopped a new creation request before it was sent.

For a new OneDrive file, **no permission to add files** in the window
or tray means SharePoint reported that the destination lacked Add
when Cirrove checked it. An upload session may already exist.
In `cirrove recent`, **permission check failed before dispatch** means
the check stopped a new creation request without identifying a specific
missing right. **OneDrive creation failed with a permission error**
leaves the failing step unknown. Export the local copy, check the
destination folder and confirm the online contents before retrying.
Older failed saves may have no recorded reason.

For a failed OneDrive replacement, look below the save for a reason
and the upload step. For example, **OneDrive replacement denied during
begin** means Cirrove saw a permission refusal while starting the
replacement. It cannot identify which sharing rule caused the refusal.
The message **stopped locally** followed by **SharePoint
reported no Edit right** means Cirrove checked the file and held that
step before sending the write. Earlier parts may already have reached
the server. Export the local edit and check access before retrying.
These details survive a restart when recorded. Older saves and failures
without a recognised cause can still show only the failed state.

If power failed during a write, the local copy may be incomplete or missing.
Export any available working copy outside the mount and check its contents
before retrying or replacing a file.

Pending saves have their own disk budget, separate from downloaded cache files.
When that budget fills, Cirrove refuses further growth and keeps the unsent data.
Uploads normally free room as they finish. Both budgets use the connection's
configured size, so their combined disk use can be larger than the cache size
shown in the window. A changed budget takes effect after unmounting and remounting
the connection; reducing it does not discard pending saves.

## When the cloud refuses a change

A **failed** save may need space or write access. Check the folder and
resolve the cause first. **Try again** or `cirrove retry-stuck --label work`
queues eligible changes for another attempt. Replace `work` with your
connection label. Conflicts stay on hold because the cloud version changed.

If OneDrive refuses access during an upload,
Cirrove keeps the local save and stops automatic attempts. You may still
be able to open the cloud file. Check with the owner that you can edit it
and check the latest cloud version before using **Try again**. This
action retries eligible changes for the connection. If the upload session
has expired and the original file has moved or changed name, Cirrove
may report a conflict. Export your edit and check the new location
before deciding where to save it.

When Microsoft asks Cirrove to slow down, Cirrove pauses new
requests on that connection. A large upload can therefore delay a folder
refresh on the same connection. Other connections have separate timers.

For a new OneDrive file or folder, Cirrove first checks the
destination folder. If OneDrive is temporarily unavailable or asks
Cirrove to slow down, Cirrove waits and retries automatically. If the
check fails because access is denied, restore access before choosing
**Try again**. When Cirrove has recorded that it never sent the creation
request, it checks the destination again before trying to create the item.

If a request may already have reached OneDrive, Cirrove checks the
outcome before attempting another upload or creation. Check the cloud
folder before creating another copy yourself. A matching name alone
cannot tell Cirrove who created a folder.

**Export the OneDrive edit before choosing Keep both copies.** While the
connection shows `"mounted": true` in `cirrove status`, run
`cirrove recent work --limit 200` with your connection label. Under
**Saved here**, find the save by name, size and state. Copy the UUID
from `[save UUID]`. Also check **Saves that never reached the cloud**.
It lists up to 200 refused saves separately from the 200 most recent
entries. Both lists print the size and `[save UUID]`,
and a save can appear in both with the same UUID. In 0.4.0 and 0.5.0
**Saves that never reached the cloud** prints only `failed  <action>  <name>`
without a size or `[save UUID]`. If a refused save in 0.4.0 or 0.5.0 has aged
past the 200 **Saved here** entries (or if the drive cannot mount, when
`recent` reports `nothing in the journal`), inspect the local journal offline
after unmounting: either click **Unmount** in the window and use
**Recover local changes** -> **Save a local copy…** (**Next page** scans older
records; in 0.4.0 and 0.5.0 the mounted picker lists only the latest 200
saves), or run `cirrove disable work`, wait until `cirrove status` shows
`"enabled": false` and `"mounted": false`, page through
`cirrove recovery-saves --label work` (`recovery-saves` prints at most 200 JSON
records per page ordered oldest first; pass `--after LAST_SEQUENCE` using the
last entry's `sequence` until it returns `[]`), export offline with
`cirrove export-save --offline --label work --operation UUID --destination LOCAL_FILE`,
and run `cirrove enable work` afterwards if you want to reconnect the drive
(in 0.5.1 and earlier, when `XDG_STATE_HOME` points elsewhere, pass
`--state-dir ~/.local/state/cirrove` to `disable` and `enable` and
`--state ~/.local/state/cirrove` to `recovery-saves` and
`export-save --offline`; 0.6.0 and later align
`cirroved.service` with `$XDG_STATE_HOME` via `%S/cirrove`). If the save is missing or ambiguous, stop
before changing the queue.

After access to a shared file is withdrawn, the mounted folder can
still show your local edit while `recent` no longer shows the original
filename. If you recorded the save UUID earlier, match that UUID under
the same connection. The size alone cannot identify a save. A local
read does not tell you whether OneDrive accepted the change.

While the connection is running and mounted, run
`cirrove export-save --label work --operation UUID --destination LOCAL_FILE`
(or, if you disabled the connection above, add `--offline`)
with that UUID and a new private file outside all cloud mounts and
Cirrove's state directory. Wait for the verified byte count. Open the
export and check your edits. Exporting leaves the upload unchanged.
Keep the export until you have checked both copies in the cloud.

The window checks the selected connection for **Keep both copies**,
**Try again** and **Discard**. The tray also checks **Discard**. If the
connection has changed, reopen the account and review its pending work.
Older services cannot accept these selections. The terminal commands
below act on the account that has the specified label when the service
receives the command. Check the label again after changing accounts.

On a writable OneDrive connection, Cirrove can check the latest 1,000 refused
saves without queuing copies or changing their export IDs. In the window,
**Keep both copies** opens this preview first. If no save passes, close the dialog and choose
**Save a local copy…**. If any pass, **Cancel** leaves them untouched.
**Recheck and queue** checks the connection’s current refused saves
again. If the mount restarted, the saves changed or a different set of
copies now passes, Cirrove stops before queuing them. Open the preview
again and review the new result. Export all edits you want to keep
before confirming.

In the terminal, include `--check` for the preview.

```sh
cirrove keep-both --label work --check
```

Use version 0.9.2 of both the command and the service for OneDrive Personal.
The Personal preview checks the destination folder without SharePoint
rights masks and has synthetic coverage only. On `1.0.0-dev` builds, `cirrove keep-both --check` and 1-click **Keep both
copies** in the window also verify active ordinary `DATA` sources (including
two-identity CloudDocs replacements) and destination folders on writable iCloud
Drive connections while keeping native iWork `PACKAGE` saves untouched
([bounded live trial](benchmarks/icloud-keep-both-vault-and-polling-live-2027-01-01.md);
native `PACKAGE` exclusion and non-iWork `package_token` successors have
synthetic coverage). Versions 0.4.0 and 0.5.0 reject the option.
If the command rejects `--check` or asks you to update the service,
**keep the flag in place**. Removing it can queue copies and invalidate
the original export IDs.

**Passed preliminary checks** counts potential copies. It includes
direct owners at the connected drive root where SharePoint omitted
Add rights. That subset appears separately. **Other or incomplete
checks** includes missing files and timeouts. Export your edits first.

**Name or folder differs from the index** means the online file has
a different name or parent folder from the one in Cirrove’s local
index. This can happen after a move even when the new path already
opens. Cirrove skips that copy. Wait for the file list to update,
then reopen the preview. Check that you can add files in the new
folder. Earlier preview builds include these cases under **Other
or incomplete checks**.

Running the command without `--check` starts a separate check and can
queue copies of newly refused saves. The terminal preview does not bind
a later command to the original selection.

Confirming recovery in the window or running `cirrove keep-both --label work`
queues new files with names such as `Report (conflicted copy 2026-09-16).docx`.
This can affect multiple refused saves on the connection. When a copy
is queued, the original save is resolved and its UUID can no longer be
used for a OneDrive export. Check which copies were queued and verify
their contents independently after upload.

If OneDrive refuses the new copy, run `cirrove recent work --limit 200`
again. Use the **new copy’s UUID** to export it. You can also choose
**Save a local copy…** in the window. Keep your earlier export.

**Online location and folder-rights checks during Keep both copies (0.5.1
and later).** Version 0.5.0 performs neither of the checks in the
next three paragraphs: in 0.5.0 `keep-both` queues copies directly from the
local index and immediately marks the original saves `resolved` so they can
no longer be exported under their original UUIDs, which is why every 0.5.0
save must be exported with `export-save` first.

For a OneDrive replacement, Cirrove checks the original file online in
its own library before queuing a copy. Its name and folder must match
the local index. A missing entry, a move or rename since the last index
update, a refusal or a timeout leaves that edit local. Export it before
retrying and review the current folder. A file ID may appear in place
of the name. The destination folder still needs to allow new files.

On work or school accounts, Cirrove also checks the destination folder
for both failed uploads of new files and failed edits. If the check
fails or SharePoint reports no Add right, the save stays local under
its original UUID. You can still export it. If SharePoint omits the
rights information, Cirrove keeps the save local unless the destination
is the top level of the connected drive and OneDrive reports you as
a direct owner. A Write role alone does not qualify. Even for an owner,
OneDrive may still refuse the upload. Review all refused saves on the connection
before trying **Keep both copies** again.

When the folder check stops a copy because of its reported rights,
the window and CLI count affected saves. **Folder disallows new files**
means the folder reported no Add right. **Permission to add files
unknown** means the folder was identified but its rights were missing.
Other saves can stay local for different reasons, including a failed
lookup. The two counts may therefore add up to less than the number
still local. Older services provide only the totals.

For refused file or folder **removals**, **Discard** or
`cirrove discard-stuck --label work` abandons eligible local removal requests
so the cloud items can reappear. This leaves failed saves intact (note that
0.5.0's `cirrove keep-both --help` text inaccurately says `discard-stuck`
loses the local edit; the command itself leaves failed file saves untouched).

If sign-in reports that `xdg-open` is missing, install `xdg-utils`.
If `xdg-open` ran but could not open a browser, check that a web browser
is installed and set as the default for HTTP and HTTPS.

**If you revoke Cirrove's Microsoft consent**, the service may continue
to work until it needs a new access token. In [one tenant trial](benchmarks/revoked-grant-and-reauthentication.json)
Cirrove noticed the change after 66 minutes. The delay can vary. When
Cirrove shows **Sign in again**, cached listings and previously downloaded
content may still be available locally. Removing permission for an
individual file is a separate change.

**If someone stops sharing a file with you**, it may disappear from
your folder after Cirrove refreshes. Previously downloaded bytes can
remain on your computer. In a [OneDrive test](benchmarks/microsoft-item-revocation-2026-12-24.md#local-retention-and-limits),
the file could no longer be opened through the mount, but its contents
were still in the local cache. Do not rely on stopping sharing to erase
copies from other devices.

## When the service is not there

The window says so in a banner and keeps showing your saved connections; the
tray shows the exclamation mark and "service unavailable". `systemctl --user
status cirroved` says why. The window shows
**Service update required** when the service and window use incompatible
status protocols. Different software versions can share the same protocol.

## Diagnostics

To preview a report in a private terminal without creating a file, run
`cirrove diagnose --stdout --since 15min`. The report includes versions,
service status and the last 15 minutes of the service journal. Without
`--since`, the journal covers two hours.

### Reading the service result

In 0.4.0 and 0.5.0, **not reachable** can also mean the service took
too long or returned an unreadable reply. Check `systemctl --user status
cirroved` locally before assuming it stopped. Keep that output private.

Cirrove distinguishes these results in **Versions**.

- **not reachable** means the service socket was missing or refused the connection.
- **status request timed out** means the exchange exceeded three seconds.
  Try the preview again when the service is less busy.
- **invalid reply** means the CLI could not read a complete status message.
  **status unavailable** covers other failures during the exchange.
- **incompatible status protocol** means the service replied with a
  different protocol than the CLI expects. Zero can mean the service
  omitted its protocol number. The report still includes the fields the
  CLI understood. Check that the [installed packages](#installing) match
  and that the running service has picked up any update.

### When one account needs a newer service

**Newer local index** (`newer_metadata_schema`)
or **Newer upload journal** (`newer_journal_schema`) means the running
service cannot open that account's local data while the shared service
database itself opened. Other accounts may still work. The affected
account stays unmounted. A zero upload count cannot tell you whether
the unopened journal holds pending work. (By contrast, if you run
0.5.1 or a newer build and then downgrade to 0.5.0 on the same state
directory, the upgraded shared `metadata.db` stops the entire 0.5.0
`cirroved` process at startup with `unsupported database schema version`
and `cirrove diagnose` reports **not reachable**; see [Installing](#installing).)

Keep the account and its local files. Do not delete the index or journal
or lower their version numbers. Install a compatible Cirrove build that
supports both formats before restarting the service. Then check the
account and pending uploads again. Older builds may show only
`account_start_failed`, which can have several causes.

### Reading the journal result

In 0.4.0 and 0.5.0 an empty successful query prints `-- No entries --`,
while a missing or failing reader prints
`(nothing, or journalctl is not available)`, and `diagnose` waits without
a five-second timeout if the journal reader stalls. Cirrove 0.9.2
enforces a five-second timeout and 1 MiB cap and distinguishes the following
outcomes.

- **No journal entries returned** means the query succeeded but returned
  no entries. Try the default two-hour window if the problem happened earlier.
- **journalctl could not be started** means Cirrove could not run the
  journal reader. Check that `journalctl --version` works in your terminal.
- **journalctl could not read the journal** means the command failed.
  Check the interval by trying `--since 15min`. If that also fails, check
  access to your user journal locally.
- **journalctl timed out** means the reader did not finish in five seconds.
- **Journal exceeded 1 MiB** means the selected entries were too large to include.

`--since` accepts only a relative duration such as `15min`, `70min` or
`2h`; dates and phrases such as `yesterday` or `1 hour ago` are rejected.
In the last two cases above the entire excerpt is omitted. If the problem just
happened, try a shorter window with `cirrove diagnose --since 5min --stdout`.
For an incident roughly an hour ago, use the default two-hour window or
`cirrove diagnose --since 70min --stdout` because a five-minute window would
miss it; if that excerpt still exceeds 1 MiB, inspect a bounded slice locally
in a private terminal with
`journalctl --user -u cirroved --since -75min --until -55min` (keeping that
raw `journalctl` output private).

You can still use the version and status sections when the journal is
unavailable.

### Saving and sharing a report

To save a report, first change to a private local folder **outside any
synced drive**. Run `cirrove diagnose --since 15min --out diagnostic.txt`.
The command creates a new file and refuses to overwrite an existing one.
Without either output option, it writes `cirrove-diagnostics-<time>.txt`
in the current folder. A synced folder could upload it before you review it.

Read the saved report before sharing. Cirrove replaces account identifiers
and recognizable addresses, paths and provider IDs with placeholders.
**Connection labels remain visible.** Check for computer names, including
earlier names of the same machine inside log messages, and inspect job
failure text (`issue`). In 0.4.0 and 0.5.0 check especially for relative
paths in the list of offline files, filenames in job details, single-quoted
paths, unquoted paths or export destinations containing spaces (and export
SHA-256 digests), email addresses in angle brackets (`<user@domain>`) and
private hostnames or query values in web addresses. Review even the text
inside URL placeholders. Cirrove masks structured file and digest
fields, standalone or `key='…'` / `key="…"` quoted paths, angle-bracketed
email addresses and paths, private hosts in recognized HTTP and HTTPS
addresses, and **some** unquoted space-separated path continuations (when a
later word on the same line carries a slash segment or file extension;
unquoted folder or file names with spaces and no trailing slash or extension,
or quotes embedded inside other punctuation, can still pass through). Free text
can still identify a file or person in every version, so check for those same
shapes yourself, remove any private details and share only the relevant
excerpt.

Keep raw output private. `cirrove status` prints the service status as JSON.
`journalctl --user -u cirroved --since -1h` shows an hour of service logs.
Both lack the report's privacy filter.

## Removing Cirrove

If you enabled [Yazi](yazi.md#update-or-remove), remove its setup line and
key bindings, then run `/usr/lib/cirrove/cirrove-yazi-plugin disable` before
removing the core package. Package removal leaves user configuration alone.

Removing the packages leaves connection settings, the index, cache and
pending changes on disk. In 0.5.1 and earlier, the `cirroved.service` user unit
always passes `--state-dir ~/.local/state/cirrove`, whereas `cirrove` and
`cirrove-desktop` use `$XDG_STATE_HOME/cirrove` when `XDG_STATE_HOME` is set in
your shell or session (0.6.0 and later pass `--state-dir %S/cirrove`
in `cirroved.service` so the service follows `$XDG_STATE_HOME` directly). On
0.5.1 and earlier, if `XDG_STATE_HOME` points elsewhere, pass
`--state-dir ~/.local/state/cirrove` to `cirrove disable`, `cirrove enable`,
`cirrove forget` and `cirrove local-data`, and pass
`--state ~/.local/state/cirrove` to offline recovery commands
(`cirrove recovery-saves`, `cirrove recovery-working`,
`cirrove export-save --offline` and offline `cirrove export-working`), so all
of them act on the service's state directory. Sign-in grants remain in the
desktop keyring.

**If you also want to remove a connection, do this before uninstalling.**

1. Close files on the drive. Check `cirrove status` for your connection label
   (shown as `work` below). While `"mounted": true`, wait for `pending_uploads`
   and `pending_mutations` to reach `0`, run `cirrove recent work --limit 200`,
   inspect both **Saved here** and **Saves that never reached the cloud**, and
   export any refused or conflicted save you want to keep. Do **not** rely on
   `status` or `recent` when `"mounted": false`: if a mount could not start,
   `status` reports `0` and `recent` prints `nothing in the journal` even while
   unsent saves or working files remain in the local journal on disk.
2. Unmount the connection in the window (checking **Recover local changes** ->
   **Save a local copy…** before choosing **Remove**), or from the command line
   run `cirrove disable work` and wait until `cirrove status` shows
   `"enabled": false` and `"mounted": false` for `work` (or `findmnt` no longer
   lists its mount folder). Before running `cirrove forget work`, inspect the
   disabled connection's local journal directly offline:
   - Run `cirrove recovery-saves --label work` (`recovery-saves` returns at most
     200 JSON records per page ordered oldest first; if 200 records appear,
     repeat with `--after LAST_SEQUENCE` using the last entry's `sequence` until
     it returns `[]`). Export every sealed unsent save (`"pending"`,
     `"uploading"`, `"verify_required"`, `"verifying"`, `"conflict"` or
     `"failed"`) you want to keep with
     `cirrove export-save --offline --label work --operation UUID --destination LOCAL_FILE`.
     An ordinary `"resolved"` original (superseded by **Keep both copies**)
     cannot itself be exported: if its replacement copy is not `"uploaded"`,
     export that replacement copy by its own UUID; if the replacement copy is
     `"uploaded"`, confirm it in the cloud before running `forget`. An
     unfinished `"preparing"` entry is not yet sealed and is checked via
     `recovery-working` next.
   - Run `cirrove recovery-working --label work` (repeating with
     `--after NEXT_UUID` while `"next"` is not `null`) and export any unsealed
     working file you need with
     `cirrove export-working --label work --file FILE_UUID --generation GENERATION --destination LOCAL_FILE`.
   Then run `cirrove forget work`. If Cirrove reports unsent changes, stop and
   export or upload them first. In 0.4.0 and 0.5.0 a silent `forget` does
   **not** prove nothing is unsent: those releases check only non-failed upload
   rows within the oldest 1,000 saves and ignore `failed` saves, saves past row
   1,000, unapplied folder creations, renames or removals, and dirty working
   files. Conversely, 0.4.0 and 0.5.0 still count a `"resolved"` original save
   (superseded by **Keep both copies**) as unsent; pass
   `cirrove forget work --discard-unsent` in 0.4.0 or 0.5.0 only after you have
   confirmed the replacement copy in the cloud and verified every page of
   `recovery-saves` and `recovery-working` above (plus `pending_mutations` while
   mounted). Cirrove 0.9.2 blocks `forget` on `failed` saves, saves beyond
   row 1,000, unapplied folder mutations and dirty working files, and excludes
   `"resolved"` originals automatically.
3. Cirrove removes the settings entry and moves the account directory
   aside under `removed/<account-uuid>-<timestamp>` in its state directory.
   Keep a note of the path `cirrove forget` prints if you remove several
   connections, because `removed/` and `cirrove local-data` list set-aside
   directories by UUID rather than connection label. Review `cirrove local-data`
   to see the space used by active and removed connections. There is no
   automatic restore. **`cirrove local-data --discard-removed` permanently
   deletes the set-aside data of all removed connections in that state
   directory.** Only run it once you are sure you need none of those copies.
4. If you also want to clear the local sign-in grant, remove the
   corresponding Cirrove entry from your desktop keyring.

**To uninstall the packages**, stop and disable the user service first so a
running `cirroved` process does not keep serving mounts until logout:

```sh
systemctl --user disable --now cirroved
```

Then remove the installed packages for your distribution (omit optional
packages such as `cirrove-dolphin` or `cirrove-desktop` if you did not
install them):

- **Arch:** `sudo pacman -R cirrove-dolphin cirrove-desktop cirrove`
- **Fedora:** `sudo dnf remove cirrove-dolphin cirrove-desktop cirrove`
- **Ubuntu / Debian:** `sudo apt purge cirrove-desktop cirrove` (`apt remove`
  leaves `/etc/xdg/autostart/io.github.Dandiccf.Cirrove.Tray.desktop` on disk)

If you enabled the signed Arch repository, remove its entire `[cirrove]`
section with `sudoedit /etc/pacman.conf`. To remove the key from Pacman's
keyring, run `sudo pacman-key --delete 349641EC7A4E5CB5BAC6DFD4683B4518363F0F47`.

You can separately revoke consent in your Microsoft account settings or in
your [Google Account's linked-app controls](https://support.google.com/accounts/answer/13533235).
Removing a local connection does not itself revoke the provider's consent.

**Never clean up local data by deleting files in a mounted drive.** On a
writable connection this can delete them in the cloud.

## Supported versions

The current regular release is [0.9.3](https://github.com/Dandiccf/cirrove/releases/tag/v0.9.3).
Its predecessor [0.9.2](https://github.com/Dandiccf/cirrove/releases/tag/v0.9.2)
is also supported during this release cycle. Canary prereleases are opt-in
testing snapshots. Their exact provider scope and verified assets are listed on
[Releases](https://github.com/Dandiccf/cirrove/releases). Historical Canary 1
adds Google and excludes iCloud; [Canary 2](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2)
adds the experimental iCloud preview.
The supported-release policy is the latest regular release and the one before
it for one release cycle. Canary releases do not change that policy.
The [distribution policy](distribution.md#supported-versions) covers x86_64
on Ubuntu 24.04 and 26.04 LTS, Fedora 44 and 45 and current Arch.
CI checks installation in `ubuntu:24.04` and `ubuntu:26.04` and builds RPMs
in `fedora:45`. GitHub Release RPMs from 0.5.0 through 0.9.2 were built on
Fedora 42. The Ubuntu and Fedora desktop VM trials cover Ubuntu 24.04 and
Fedora 44.
See the [installation trials](distribution.md#real-desktops-in-virtual-machines)
and [compatibility matrix](compatibility.md) for the versions and workflows tested.
