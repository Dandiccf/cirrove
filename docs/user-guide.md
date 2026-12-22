# Using Cirrove

Cirrove puts a cloud drive into Files without copying the cloud onto your
disk. Files appear at once; their contents download when you open them and
stay in a bounded local cache; changes you make upload in the background.
What you want with you when there is no network, you mark once, and Cirrove
keeps it. OneDrive, Google Drive and the experimental iCloud adapter have
documented validation boundaries. For iCloud, start
with the [fresh isolated testing instructions](#icloud-development-preview).

This is the guide for using it. Building it is in the [README](../README.md);
what is finished and what is not is in the [milestones](product-milestones.md),
and what has been checked against a real account, and what has not, in
[compatibility](compatibility.md).

## Installing

**Arch:** `cirrove` contains the service and command line,
`cirrove-desktop` the settings window, tray and Files extension, and the
optional `cirrove-dolphin` package the KF6 plugins. The
[0.5.0 release](https://github.com/Dandiccf/cirrove/releases/tag/v0.5.0) provides
installation and verification commands for each package family.

To update an existing packaged installation, close applications using the
mounts, install the new core and desktop packages together, and restart the
Cirrove user service. Include the Dolphin package if you installed it
previously. Existing accounts and local data stay in their configured state
directory. See [retained-state upgrades](development.md#retained-state-upgrades)
for backup and downgrade guidance.

Use **Check for updates** in the Cirrove window to find the latest regular
release. **Install update…** opens a terminal on packaged
x86_64 Arch/Omarchy, Ubuntu and Fedora installations. It downloads the
packages you already have, checks their size and SHA-256 digest against the
official GitHub release metadata, and asks before invoking the system package
manager. Log out and back in once your files are saved and the update is
installed. **Open release page** also works for source builds.

Open the arrow beside **Check for updates** and enable **Check for updates
daily** to receive a desktop notification when a newer release is available.
The Cirrove tray process checks while you are logged in, including when the
Cirrove window is closed. Use **Check for updates** in the window to install
the release.

To build a committed tree instead:

```sh
scripts/build-arch-package.sh
sudo pacman -U target/arch/cirrove-*.pkg.tar.zst    # the three it names, not the -debug ones
```

**Ubuntu 24.04 / Fedora:** `scripts/build-deb-package.sh` builds the core and
desktop packages. Ubuntu 24.04 has no KF6 KIO development package, so it does
not build the Dolphin plugin. `scripts/build-rpm-package.sh` also builds
`cirrove-dolphin`; see [Distribution](distribution.md) for what is verified
where.

The service is installed, not started. It starts the moment you connect a
drive from the window, or with `systemctl --user enable --now cirroved`. The
tray starts with your next login (it is an autostart entry); to have it now,
run `cirrove-tray`.

Sign-in grants are kept in your desktop keyring.
Experimental iCloud connections keep a short sealing key there and their
encrypted web session in Cirrove's private local account data.
On a new desktop profile,
Cirrove creates the ordinary default ("Login") collection when you first
connect a drive. Your desktop owns the keyring unlock prompt. For Microsoft
and Google, Cirrove receives no account password; the experimental native
iCloud flow asks for the Apple Account password in Cirrove's local window.
If the collection already exists but is locked, Cirrove asks the
desktop to unlock it before opening the browser.

If no Secret Service is running, Cirrove stops before sign-in and names the
package that supplies one. The packages recommend `gnome-keyring`; another
desktop Secret Service works too.

The tray icon needs a panel that shows StatusNotifierItems. GNOME needs the
[AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/)
for that; KDE Plasma and most other desktops have it built in. Without a
panel that can show it, everything the tray does is also in the window.

**On Arch, install the two extras yourself.** `cirrove-desktop` lists
`nautilus-python` (the badges and **Keep offline** in Files) and
`gnome-shell-extension-appindicator` (the tray icon on GNOME) as *optional*
dependencies, and pacman does not install optional dependencies -- that is how
Arch works. Fedora and Ubuntu pull both in for you. So on Arch:
`sudo pacman -S nautilus-python gnome-shell-extension-appindicator`. Without
them the drive works completely; what you lose is the badges and the tray icon,
and Cirrove says so in its own window rather than leaving you to wonder.
For Dolphin, install the separate `cirrove-dolphin` package. It brings the KF6
plugins without making KDE libraries a dependency of the daemon or the GTK
window.

On GNOME, the extension only counts from your next login. Installing
`cirrove-desktop` brings the extension in with it, but a running GNOME Shell
looks for extensions when it starts and not afterwards -- and on Wayland it
cannot be restarted without ending the session. So right after installing,
the top bar shows nothing and `gnome-extensions` will say the extension does
not exist. Log out and back in, and the icon is there. Nothing is broken in
between, and the window works the whole time.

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

For **OneDrive**, enter the application (client) ID of an Entra app
registration. Cirrove does not ship one; the [OneDrive setup guide](onedrive-setup.md)
walks through creating yours once. A second OneDrive connection is prefilled
from an existing one.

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
--client-id <id> --mount-path <folder>`. Google Drive uses
`cirrove connect-google --label <name> --mount-path <folder>`. The Google CLI
selects My Drive by default; pass an offered `--drive-id` to select a Shared
Drive. The window presents the available drives after browser sign-in.

For **Dropbox**, click **Sign in with Dropbox** and approve access in your
browser. Cirrove mounts your home drive in the displayed folder. Choose
**Allow changes** if you want to save files back to Dropbox.
[Dropbox guide](dropbox.md)

For **Nextcloud**, enter your server's HTTPS address and approve the
connection in the browser. The preview gives you read-only access to the
home files your server exposes. [Nextcloud guide](nextcloud.md)

## iCloud development preview

[Canary 2](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2)
is the first published snapshot with the native iCloud adapter. It is also in
`main`, but not in 0.1.0 or Canary 1. The six registered integration criteria have
[bounded acceptance](benchmarks/icloud-full-integration-acceptance-2026-10-10.json);
this does not guarantee arbitrary-document fidelity or general reliability.
New iCloud accounts start read-only. For a fresh isolated read-only trial,
install the verified 0.2.0 core package following its release notes. Create new private
directories for state, socket and mount, with mode `0700`; substitute their
absolute paths below. The absolute binary paths select the packaged version.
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
Google Docs and Sheets appear as read-only `.gdoc` and `.gsheet` packages.
Open one, then choose its DOCX/PDF/ODT or XLSX/PDF/ODS folder to download
that format. Editing the native document through Cirrove is not supported yet,
even on a writable Google Drive connection.

**Names.** OneDrive refuses some names Linux allows -- the characters
`" * : < > ? \ |`, a trailing space or period, Windows device names such as
`CON` or `COM1`, a `~$` prefix -- and Cirrove refuses them at the moment you
choose them ("Invalid argument" in most applications, "File name too long"
past 255 characters) rather than accepting the file and failing to upload it
an hour later.

**Any file manager works.** The drive is a folder on your computer, so
Dolphin, Konqueror, Thunar, a terminal or any program's Open dialog use it
exactly like any other folder. GNOME Files adds state badges, the Cirrove
column, a properties section and right-click **Keep offline**. Dolphin on KF6
adds the same badges and right-click offline action; the column and properties
section remain specific to Files. Everything is also in the Cirrove window and
the `cirrove` command, described below.

**OneNote notebooks are read-only.** A notebook is a folder in OneDrive, and
what is inside it are section files that only OneNote knows how to write. You
can open the folder, read the sections and copy them out. Changing anything
inside a notebook is refused, because a file manager or a text editor saving
over a section would damage the notebook rather than edit it.

**Renaming, moving, creating and deleting** folders and files works as in any
folder. Deleting sends the item to the cloud's own recycle bin, not to your
desktop's wastebasket -- Cirrove refuses a `.Trash` folder in the drive's root
rather than pretend it has one. See [ADR 0008](adr/0008-deletion-and-the-recycle-bin.md).

**Keeping files offline.** In Files, right-click a file or folder in the
drive and choose **Keep offline**. Cirrove downloads it -- for a folder,
everything beneath it -- and holds it in the cache no matter what else you
open; it reads even with no network. A check mark on the icon means the
content is here; the synchronising emblem means it is still arriving. The
**Cirrove** column (View → Visible Columns) says the same in words. **Stop
keeping offline** releases it. Kept content counts against the cache limit,
and the window shows how much of the limit pinning has claimed.

**Alt+Enter** on a file opens its properties; a **Cirrove** section there shows
whether it is kept offline, how much of it is on this computer, and where it is
in the cloud.

**While it is downloading.** Keeping a folder offline can take minutes, so
Cirrove treats it as work in progress rather than as a button that hangs. The
connection's **Kept offline** section says what is arriving and how far it has
got -- files and bytes against the total -- and **Stop** ends it. Stopping
releases the pin: you asked for the folder, not for part of it, so nothing is
kept for it afterwards. A download that fails instead keeps what it managed and
says why, and its row stays until you dismiss it.

The same from the command line: `cirrove pin <name> --path Documents/Reports
--recursive`, `cirrove unpin`, `cirrove pins`, and `cirrove paths <name>
<path...>` for the state of any path. `cirrove pin` waits for the download and
prints where it has got to; Ctrl-C stops waiting and leaves Cirrove downloading.
`cirrove jobs` lists what is running, and `cirrove stop --id <id>` ends one.

## The window and the tray

The window lists each connection with its state, account, whether changes are
allowed, its folder and its cache limit. **Mount** and **Unmount** are the
only two states a connection can be in; an unmounted drive is saved and comes
back with one click. **Sign in again** appears when the sign-in stopped
working -- a password change, a revoked consent, an administrator's policy --
and opens the browser. **Remove** takes a connection out of Cirrove; it is
offered only for an unmounted drive, and asks differently when there are
changes that never reached the cloud, because removing the connection is the
one way to lose them. What it removes is set aside under the state directory,
not deleted, and nothing in the cloud is touched.

**Recent activity** at the bottom of the window lists what changed lately:
files that arrived, changed or went away in the cloud since the service
started, and files saved here with where they are -- waiting, uploading, in
the cloud, or refused. The tray shows the last five under each connection;
`cirrove recent` prints them.

Switching a connection to read-only keeps earlier failed and unconfirmed changes
visible. It does not retry them. Completed replacement activity keeps the
document name recorded when that save finished, even if the file is later
renamed. If local recovery is temporarily unavailable, previously known warning
counts stay visible until Cirrove can inspect the journal again.

The tray shows one icon for all connections: a cloud when everything is
ready, transfer arrows while something is being fetched or sent, an
exclamation mark when a person must act. Its menu opens each drive's folder,
mounts and unmounts, and opens the window.

## When a save does not reach the cloud

A file you saved can fail to upload -- the cloud was out of space, the grant
lost permission, or the power went before the bytes were durable. The file
stays on your computer; the cloud has an older version or none. The window
shows **Saves that did not reach the cloud** with a count, and the tray marks
it. To try again, open the file and save it once more. `cirrove recent` lists
these as "saved here · upload failed".

Pending saves have their own disk budget, separate from downloaded cache files.
When that budget fills, Cirrove refuses further growth and keeps the unsent data.
Uploads normally free room as they finish. Both budgets use the connection's
configured size, so their combined disk use can be larger than the cache size
shown in the window. A changed budget takes effect after unmounting and remounting
the connection; reducing it does not discard pending saves.

## When the cloud refuses a change

Sometimes a change made locally cannot be applied. There are two reasons, and
Cirrove now tells them apart, because the right answer is different for each.

A change can simply have **failed** -- the drive was full, the permission was
not there, the connection went away. The cloud never decided anything about it.
**Try again** sends those once more; `cirrove retry-stuck <name>` does the same.

Or the cloud can have **decided**: the file was changed, moved or removed on the
cloud side in the meantime, so what you asked for no longer describes what is
there. Cirrove does not re-send those, because a stale retry would act on
whatever is at that path now -- renaming something you never renamed, or
deleting a version you never saw. **Discard** abandons them: the local copies
go, the cloud keeps its version, and the drive shows what the cloud actually
has, so you can decide again. From the command line:
`cirrove discard-stuck <name>`.

The window shows **Changes the cloud refused** with the count and says how many
of them are worth another try; **Try again** is greyed out when none are. The
tray icon shows the exclamation mark either way.

If signing in says it could not open a browser, `xdg-open` is missing: install
`xdg-utils`, which every distribution has under that name. Cirrove's packages
require it, so this only happens to a build installed by hand.

**If you take away Cirrove's access** -- revoking the app's consent in your
Microsoft account or your organisation's directory -- it keeps working for up to
an hour, and then stops. That is not a delay we chose: the access token it
already holds is a signed pass with its own expiry, and Microsoft does not check
consent on every request. Measured on a real tenant: 66 minutes from the
revocation to Cirrove noticing. After that it says **Sign in again**, and until
you do, your drive still lists and anything already downloaded still opens --
losing access is not losing what you have.

## When the service is not there

The window says so in a banner and keeps showing your saved connections; the
tray shows the exclamation mark and "service unavailable". `systemctl --user
status cirroved` says why. The window also tells you when the running service
is older than itself ("Service update required").

## Diagnostics

`cirrove diagnose` writes one file with the versions, the service's status
and the last two hours of its journal, with your account name, tenant,
folders, file names, addresses and provider ids replaced by tokens -- the
same value gives the same token, so the bundle still reads, but the values
are not in it. The labels you chose for your connections are kept. The
replacement works on the shapes of things, not their meaning, so read the
file before sharing it; a file named after an ordinary word is not caught.

The unredacted versions, for your own eyes: `cirrove status` prints
everything the service knows about its state, as JSON; `journalctl --user -u
cirroved --since -1h` is the service's own account of what it did. Neither
contains your sign-in tokens, and the journal never prints file contents.

## Removing Cirrove

Removing the packages removes what they installed and nothing else: your
connections, their sign-in grants in the desktop keyring, the local index and
cache, and any changes still on their way stay under `~/.local/state/cirrove`.
On Debian and Ubuntu, `apt remove` keeps the tray's autostart entry under
`/etc/xdg/autostart` the way it keeps every configuration file; `apt purge
cirrove-desktop cirrove` removes that too.
`cirrove local-data` says what all that costs -- each connection, anything set
aside by an earlier removal, and the total. On a machine with one drive
connected it is usually most of a cache's worth of gigabytes.

To remove a connection and its data, use **Remove** in the window (or
`cirrove forget <name>`) first. That sets its data aside under
`~/.local/state/cirrove/removed/` rather than deleting it, so a removal you
regret within the hour is recoverable. When you are sure, `cirrove local-data
--discard-removed` deletes it and says how much it freed. That command can only
ever delete the data of connections you have already removed; a drive you are
still using is not reachable from it.
Grants in the keyring are labelled Cirrove; remove them from the keyring too.
You can separately revoke consent in your Microsoft account settings or in
your [Google Account's linked-app controls](https://support.google.com/accounts/answer/13533235).
Removing a local connection does not itself revoke the provider's consent.

Never delete data through a mounted drive's folder to "clean up": that
deletes it in the cloud.

## Supported versions

0.5.0 is the current regular release. Canary prereleases are opt-in
testing snapshots. Their exact provider scope and verified assets are listed on
[Releases](https://github.com/Dandiccf/cirrove/releases). Historical Canary 1
adds Google and excludes iCloud; [Canary 2](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2)
adds the experimental iCloud preview.
The supported-release policy is the latest regular release and the one before
it for one release cycle; Canary does not replace the regular release. See
[the compatibility matrix](compatibility.md) for recorded desktop and provider
acceptance; the distribution floor is Ubuntu 24.04 (GTK 4.14,
libadwaita 1.5), current Fedora, and current Arch; x86_64. Anything older or
elsewhere may work and is not claimed.
