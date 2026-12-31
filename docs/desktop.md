# Desktop

The native GTK4/libadwaita window is where accounts are managed without a
terminal. It shows each saved OneDrive connection with its state, its Microsoft
account, whether the grant allows changes, where it appears in Files and its
cache limit, and it offers every action an account can need, each only where it
applies:

- **Connect a drive** (the `+` in the header, or the button on the empty page):
  a name, a folder, the app registration's client id -- prefilled from an
  existing account, since it is the one thing nobody remembers -- and whether
  changes are allowed. Sign-in happens in the browser; the window then lists the
  drives the account can see and saves the connection when one is chosen. It is
  the CLI's `connect` in two steps, `accounts::begin_connect` and
  `PendingConnection::finish`, against the same service code; closing the
  dialog before choosing a drive forgets the grant.
- **Mount / Unmount** changes the saved preference; the window waits for the
  service to acknowledge before showing the operation as complete, and says so
  when the service takes longer than it should.
- **Sign in again** appears on an account whose grant stopped working and runs
  `accounts::reauthenticate`: the account is released while the browser asks,
  and taken back after.
- **Saves that did not reach the cloud** appears when a file's content could
  not be uploaded -- the provider refused it, or it failed (a quota, a
  permission, or a power cut that lost the not-yet-durable bytes). The file is
  on the computer; the cloud has an older version or none. Its remedy is to
  open the file and save it again, so it carries no discard button, and it is
  counted apart from the refused-changes row because that is a namespace
  change and this is content. The tray icon and tooltip reflect it too.
- **Changes the cloud refused** appears when the daemon has given up on
  changes the mount made locally that the provider never took, with a count and
  two answers, because there are two kinds of refusal behind that one number.
  A change that **failed** -- a quota, a permission, a connection that went
  away -- is one the cloud never decided about: **Try again** (`retry-stuck-selected`)
  sends those once more. A change in **conflict** is one the cloud did decide
  about, and is never re-sent: the remote moved, and a stale retry would act on
  whatever is there now. **Discard** (`discard-stuck-selected`) abandons those so the
  mount shows what the cloud actually has. The row says how many are worth
  trying again and Try again is insensitive when none are, rather than lying
  about what pressing it would do.
  These actions and **Keep both copies** (`keep-both-selected`) send
  the label, account ID, provider, drive, root and mount path shown in
  the window. An older daemon cannot process them. The window never
  retries by label alone. The tray assigns a new Discard menu ID when
  its target changes, so an old click cannot follow a row number to
  another account.
- **Remove** takes a connection out of Cirrove. Only an unmounted one: removal
  under a running mount would race it, and the button says "Unmount before
  removing" rather than letting the daemon refuse later. The confirmation
  differs when the account still holds changes that never reached the cloud --
  those are the user's, and removing the connection is the one way to lose them,
  so it says how many and what the alternative is. What is removed is set aside
  under the state directory, not deleted; nothing in the cloud is touched.

- **Kept offline** lists what this connection holds on the computer and what is
  arriving. A download in flight gets a row with a bar, its count of files and
  bytes against the total, and **Stop**; the section's own subtitle repeats it,
  so the progress is readable without opening anything. **Stop** releases the
  pin the download was filling -- someone who stopped it did not ask to keep
  part of a folder -- and the button says so before it is pressed. A download
  that failed keeps what it managed, says why, and stays until **Dismiss**.
  Behind it: keeping something offline is a job rather than a request, because
  a fetch outlives the three-second control exchange; see
  [ADR 0011](adr/0011-long-work-is-a-job.md).
  The [window and service](validation.md#selected-mount-for-offline-files-22-december-2026)
  check the selected connection and mount when keeping a new file.
  Upgrade both together. An older daemon can refuse the new request.
- **Recent activity**, at the bottom, when there is any: what arrived,
  changed or went away in the cloud since the service started, and what was
  saved here with where it is on its way -- waiting, uploading, in the cloud,
  or refused, the refused ones marked. A save still going up carries how much of
  it the cloud has taken, which the upload journal has always recorded and
  nothing ever showed: the word "uploading" alone cannot tell a transfer that is
  moving from one that is stuck. Changes to content, not files merely
  opened. The daemon answers `recent` per account (the delta feed's
  deliveries from the second delta on, so opening an account does not
  "recently change" every file it has, and the journal's latest saves); the
  window asks with every refresh, the tray asks after every account event and
  shows five lines under the account's entry, and `cirrove recent` prints the
  same on the command line. The tooltip counts the displayed entries.
  The window and tray share the `hide-recent-activity` preference in the
  configured state directory. It only suppresses presentation. The window
  still uses the recent reply for failed saves and conflict recovery.

Closing the window leaves the daemon running. One operation runs at a time,
named in the row it belongs to.

The window preserves safe failure causes when loading settings and service status.
It distinguishes unreadable settings (including denied access), invalid settings
data with its line/column, unsupported configuration, a missing/refusing service,
denied service access, response timeout, malformed response and a protocol-version
mismatch. Settings and service failures can appear together. Retry refreshes both;
a recovered snapshot clears the warnings and restores confirmed controls. Raw
settings values, error messages and service response bodies are not displayed.

`crates/cirrove-desktop/tests/window.rs` drives the window against a daemon that
is only a socket: the focus-and-acknowledgement scenario, and one that checks
each action is offered exactly where it applies and that Discard reaches the
daemon, one that reads what is kept offline and releases it, and one that finds
a download in flight, reads its progress off the row and stops it. GTK binds to the first thread that initialises it and libtest gives
every test its own, so that file is its own small harness, running the
scenarios in order on one thread; CI runs it under Xvfb.

## External provider plugins

In Cirrove 0.9.2, GTK4 builds setup and sign-in forms from each plugin's
`fields` declaration. All 652 desktop messages are translated into German.

1. Select **Connect a drive**. The official **S3-compatible storage**
   (`ext.cirrove.s3`) and [**WebDAV storage**](webdav.md)
   (`ext.cirrove.webdav`) plugins come with the 0.9.2 core package.
2. For a third-party plugin, review the publisher, executable and requested
   access first. Use **Install plugin folder…** or `cirrove plugin install`
   to register the reviewed folder in place. Keep it at that location.
3. Choose the plugin, enter the connection name, empty mount folder and
   provider fields, then select a collection if offered. Start read-only.
   The plugin receives the credentials you enter.
4. On the saved drive, use **Sign in again** to update credentials. For a
   write-capable plugin, choose **Allow changes** under **Access** to enable
   writes. Switch to read-only there to stop uploads. Server permissions still
   apply. Use a new connection for a different endpoint or account.

[Verification](plugin-authoring.md#verify-install-and-connect) stays on the
command line. Check that Bubblewrap works before running a plugin, including
`cirrove plugin verify`. If its namespace probe fails, the plugin runs with
your filesystem access. Plugin `oauth2_pkce` sign-in remains unavailable.

## Run

Build with the [desktop dependencies](../README.md#build-and-try) installed:

```sh
cargo build --workspace --locked
./target/debug/cirroved
```

In another terminal, run `./target/debug/cirrove-desktop`. For isolated development,
pass both `--state-dir /absolute/private/state` and `--socket /absolute/control.sock`
to the desktop and use those same paths for the daemon. The desktop needs a daemon
built with status protocol 1; an older running daemon shows “Service update required”.
Building the source alone does not update an installed service.

The default paths are the same as the CLI. The window does not start, install or
upgrade a daemon. For plugin credentials and access changes in 0.9.2, see
[External provider plugins](#external-provider-plugins). For a custom
Microsoft application ID, follow the [OneDrive setup flow](onedrive-setup.md).

### Standalone sharing dialog (`--share`)

`cirrove-desktop --share /absolute/or/relative/path` (with optional `--socket
/abs/control.sock`) opens a standalone GTK4/libadwaita **Manage Sharing** window
for one item inside a mounted OneDrive, Google Drive, Nextcloud or Dropbox
drive. It resolves the path lexically against `status` so cold FUSE package
exports are not materialized, asks `item-sharing` with the bound mount identity,
and offers **Open Sharing in Browser** after verifying the provider or Nextcloud
server origin. When native link creation is unavailable (for example at a mount
root, on a read-only mount, on Dropbox without `sharing.write`, or when the
provider forbids sharing), the window displays the reason alongside the browser
button. When native link creation is available, it presents **Audience**,
**Access**, optional or policy-required **Expiration date (`YYYY-MM-DD`)**, a
summary of what the grant allows, and **Create Sharing Link**, which sends the
confirmed `create-share-link` request, re-checks the returned URL origin, and
offers **Copy Link** and **Open Link**. `crates/cirrove-desktop/tests/window.rs`
exercises both the restricted view and confirmed link creation against a local
socket fixture.

## Synthetic interface preview and tests

`./target/debug/cirrove-desktop --demo` uses built-in fictional accounts. Mount
buttons simulate changes in memory, and opening folders or the setup guide is
disabled. No real settings, keyring, service or cloud provider is used.

```sh
./target/debug/cirrove-desktop --demo --demo-state service-offline
./target/debug/cirrove-desktop --demo --demo-state service-timeout
./target/debug/cirrove-desktop --demo --demo-state incompatible-service
./target/debug/cirrove-desktop --demo --demo-state invalid-settings
./target/debug/cirrove-desktop --demo --demo-state long-names
./target/debug/cirrove-desktop --demo --demo-state linked-warning
./target/debug/cirrove-desktop --demo --demo-details --light
./target/debug/cirrove-desktop --demo --dark --snapshot /tmp/cirrove-preview.png
cargo test -p cirrove-desktop --locked
cargo test -p cirrove-desktop --test window --locked -- --ignored --test-threads=1
```

The development build's `linked-warning` preview combines a long account
name, unavailable linked library updates and a local save with no edit
permission. Expand the first account to inspect the full identity. Collapse
it and Tab to Budget.xlsx to inspect the failed save. See the
[visual walkthrough](desktop-visual-review-2026-12-22.md#reproduction-for-the-independent-reviewer)
for both text sizes.

The ignored window test needs a graphical display and a local Unix socket. It uses
temporary account settings and a synthetic delayed status service, with no cloud
connection. It checks responsiveness, focus preservation and separate desired and
confirmed mount states, visible failure causes and recovery through Retry. CI runs
it under Xvfb and a private D-Bus session. Local socket fixtures distinguish invalid
responses from timeouts; neither requires a cloud account.
PNG snapshots capture the actual rendered demo window and also require a display.

## Tray

`./target/debug/cirrove-tray` publishes a status icon as a StatusNotifierItem on
the session bus and follows the daemon over `subscribe`. It holds no state it was
not told: the icon, the tooltip and the `Status` property are the daemon's answer
and nothing inferred from it. Losing the service is rendered rather than hidden,
because a tray that keeps its last icon after the daemon is gone is reporting
something it does not know.

```sh
./target/debug/cirrove-tray                      # the usual socket
./target/debug/cirrove-tray --socket /abs/control.sock
```

It needs a tray host implementing `org.kde.StatusNotifierWatcher`. Most Wayland
shells and panels provide one; GNOME needs an extension. A missing host is not a
failure to start: the tray publishes its item, waits, and registers whenever a
host appears -- which also covers a panel being restarted, since that takes every
registration with it and looks the same on the bus. A missing host is said out
loud once -- naming the interface and the GNOME extension -- because tolerating
it silently is how a user on stock GNOME ends up with no icon and nothing
anywhere saying why. Once, not on every change: a flaky panel must not fill a
journal.

The tray icons are Cirrove's own: the ring broken at the upper right that is
the Cirrove mark, with the state in its middle -- a dot for ready, an up arrow
for working, an exclamation for anything a person must act on. Three icons
rather than overlays, because not every host draws overlays.

They are white with a dark rim, and deliberately still not symbolic. A symbolic
icon expects the panel to recolor it, and a panel that does not (Quickshell on
Omarchy resolves the icon to a file path and never sees the `-symbolic` suffix
its recolor keys on) draws the raw GNOME grey, invisible on a dark bar. White
needs no cooperation from anyone on the dark panels these actually sit in, and
the rim underneath -- black at 72%, a little wider than the stroke -- keeps the
shape legible on a light one. Both cases, nothing asked of the host.

This replaced a colored cloud. It read on any panel, but it was the wrong
register beside a shell's own monochrome icons, and it drew as a smudge at
16 px because the drawing filled only 39% of its canvas vertically and sat
eleven pixels below the middle -- launchers and panels scale the canvas, so
there was no setting that could have fixed it.
`scripts/test-icon-geometry.py` now measures the drawn extent of every shipped
icon against its viewBox, so that particular mistake cannot come back quietly.

The symbolic icon is filled paths rather than strokes, and that is not a style
choice. GTK recolours a symbolic icon through its own pipeline and a stroke
does not survive it: the mark was first drawn as a stroked ring with a filled
centre dot, rendered perfectly by rsvg at 16, 32 and 48 px, and appeared in the
settings window at 32 px as one solid blue disc with the ring closed over its
own hole. Every Adwaita symbolic icon is filled paths for this reason. The same
test enforces it, and only for the symbolic directory -- the tray and
application icons are drawn by a shell as ordinary icons, strokes and all, and
are verified working that way in GNOME's top bar and in Quickshell. They ship in `packaging/icons/scalable/apps/` for
a package to install into the hicolor theme, and
the tray does not depend on that having happened: it embeds the same files,
writes them under `$XDG_RUNTIME_DIR/cirrove-tray/icons` at start, and advertises
that directory as `IconThemePath`, so a tray run from a bare build draws
correctly too. The first tray in this project registered, declared every
property, and drew nothing because the icon it named did not exist; this is the
version of that lesson that survives a rename, and
`packaging::every_icon_the_tray_names_ships_as_a_file` reads the names out of
the code and checks a file exists for each.

Only one copy runs. The tray takes the well-known name
`io.github.Dandiccf.Cirrove.Tray`, and a second copy exits 0 saying so. That is
what makes shipping two autostart mechanisms safe rather than a double-start bug.

A right click opens a menu, served as `com.canonical.dbusmenu` at `/MenuBar`:
each account with its state as a submenu holding *Open folder* and
*Mount*/*Unmount*, then the settings window and quitting the tray. A left click
opens the mount when exactly one is mounted and otherwise does nothing, which is
the gesture that worked before the menu existed.

Mounting from the tray changes the saved preference through
`accounts::set_enabled_by_id` -- the same call the window and the CLI make, which
holds the configuration lock and the per-account operation lock. This was
described for a while as needing a daemon control verb first, on the grounds that
a second writer would race the window over one file. That was wrong: the locks
were already there and a third caller is serialised by them like any other.
Acknowledgement is free, because the tray is subscribed and the daemon's mount
event redraws the row.

A failure reaches the icon rather than only a log. Everything else the tray shows
is the daemon's answer and nothing inferred from it; this is the one exception
and it is not an inference -- the tray asked, the call failed, and the tray is
the only thing that saw it. The icon goes to `NeedsAttention`, the tooltip leads
with what to do about it, and the next change the daemon reports clears it,
because a notice that outlived its cause keeps the icon shouting after the user
already fixed it somewhere else.

What the menu may hold is constrained by the milestone rather than by taste --
*"no control or state may be reachable only through a tray or only through one
file manager"* -- because a tray host is absent on stock GNOME and on any bare
window manager. Every entry is a shortcut to something the window also does, and
mounting qualifies for exactly that reason.

## Files

`packaging/nautilus/cirrove.py` is a nautilus-python extension. With it, Files
shows what Cirrove keeps offline and offers to change it:

- a badge on every pinned file and folder -- a check when the content is on
  disk, the synchronising emblem while a pin is still being fetched -- and none
  on the ordinary on-demand file, because badging every file in a cloud drive
  would say nothing;
- a "Cirrove" section in the file properties dialog (Alt+Enter on one file):
  its availability, how much of it is on this computer, whether a pin keeps it,
  its location in the cloud, and the provider's item id;
- a "Cirrove" column (View → Visible Columns) with the words: On demand, Kept
  offline, Kept offline (folder) for a pin inherited from a folder above, or
  the fetch percentage;
- **Check OneDrive access…** for a single file, folder or folder
  background with GTK alert dialogs. At the mount
  root the extension sends `.` only to the access inquiry. It expects
  the primary drive and an empty shortcut route. The action requests
  `item-access` only on activation, checks `status` before and after the
  inquiry and shows a read-only summary. The service verifies the selected
  account, primary drive, root and mount path before lookup. Files also
  checks the returned label, relative path and mount details, including
  for folders and files without a usable version. This is separate from the
  permanent deletion action. Before permanent deletion, Files checks the
  same mount details for each file and rechecks the locations of all
  remaining files before each request. The CLI equivalent of the access
  dialog is `cirrove item-access
  LABEL --path PATH`.
- **Keep offline** / **Stop keeping offline** in the context menu of a
  selection or a folder background, recursive for folders. Un-keeping is
  offered only when every selected item is pinned in its own right: an
  inherited pin belongs to the folder above, which the user did not select.
- **Open in Browser** for one selected file or folder in a OneDrive, Google
  Drive, Nextcloud, Dropbox, experimental iCloud Drive or external provider
  mount. iCloud opens the Drive landing page. Plugins need `browser_url`.
  The action requires `item-web-url: 1` from the daemon. The click sends
  `item-web-url` with the mount identity and relative path. The service finds the item, which can
  take one provider request, and answers within seven seconds. Files waits for
  it without blocking. Before starting the browser, Files rechecks the scheme
  and host, including the configured Nextcloud server or verified plugin
  origin where applicable. No sharing link is
  created. An item without a cloud identity yet, and every other refusal, opens
  a dialog. The CLI equivalent is `cirrove open-in-browser PATH`.
- **Manage Sharing…** for one selected file or folder in a OneDrive, Google
  Drive, Nextcloud, Dropbox or external provider mount. It appears when
  `capabilities` reports `item-sharing: 1`. Clicking it queries `item-sharing`
  asynchronously without mutating permissions and opens a GTK4 dialog showing
  the item, **Open Sharing in Browser**, and either the provider/mount
  restriction or confirmed link creation controls (audience, access level,
  expiration date when supported, and **Create Sharing Link** via
  `create-share-link`). Returned browser and sharing links (including `1drv.ms`
  for OneDrive and `/f/<fileid>` browser handoff on the configured Nextcloud
  server) are verified client-side before opening or copying. The CLI
  equivalent is `cirrove share PATH`.

Files caches the mounts from `status` for five seconds and invalidates
them on mount changes. It requests kind, pin coverage and resident bytes
in batches of up to 200 paths with `paths-selected`. The menu uses
`pin-selected` and `unpin-selected`. Each call times out after three
seconds. An older daemon without the selected lookup yields no badges.
For a command-line comparison use `cirrove paths --label LABEL PATH...`.

Two things about Files that the first version of this got wrong, kept here
because the second version of any extension will meet them again. The badge
work must go through GLib's asynchronous socket I/O, not Python threads: the
interpreter inside Files only runs while the main thread is in a Python
callback, so a thread started there runs for a moment and then stands still,
reply in hand. And the completion must name the provider object Files handed
to `update_file_info_full`, not the Python `self` -- they wrap the same
object, and a completion under the wrong one leaves the listing waiting on its
first file forever, which looks exactly like an extension that was never
called.

**Every file manager can use the mount.** It is a filesystem: Dolphin,
Konqueror, Krusader, Thunar, PCManFM, a terminal and any application's open
dialog read, write, rename, move and delete exactly as in any other folder,
with nothing installed and nothing configured. No file and no operation is
gated behind a file manager. Everything below is about the extras layered on
top of that, never about access.

### Seven file manager integrations

All seven offer **Keep offline**, **Stop keeping offline**, **Open in Browser**
and **Manage Sharing…** for eligible selections. A mounted `ext.<vendor>.<name>`
provider inherits the installed integrations and the Omarchy panel.
The provider process stays outside the desktop and terminal shells. Browser
and native link support depend on the provider's declared capabilities.

**GNOME Files and KDE Dolphin.** Files (Nautilus 43 and later, through
nautilus-python 4) has badges, the Cirrove column, the properties section and
the context-menu pin. Dolphin on KF6 has the same kept/fetching badges and
**Keep offline** / **Stop keeping offline** for selected files and folders.
Both file managers also offer **Keep current version offline** for a
single directly pinned file when the current version is only temporarily
cached. This sends one `pin-selected` request with the original mount
identity. **Stop keeping offline** remains a separate choice.
Dolphin offers **Open in Browser** and **Manage Sharing…** on the same terms as
Files, except for the top folder of a mount, opening a native Qt6 sharing dialog
for `item-sharing` and `create-share-link` and showing refusals in its message
bar. Folio and Strata also offer **Manage Sharing…** when `capabilities` reports
`item-sharing: 1`, launching `cirrove-desktop --socket <socket> --share <path>`
when a graphical display and `cirrove-desktop` are available and otherwise
opening the verified `item-sharing` page in the default browser.

Dolphin’s plugin is provider-neutral: it locates the mounted account through
`status`, asks `paths-selected`, sends `pin-selected`, `unpin-selected`, `item-web-url`, `item-sharing` or `create-share-link`, and follows `subscribe` for
changes. For OneDrive access checks and checked permanent deletion of
eligible files, Dolphin users can run `cirrove item-access` and
`cirrove delete-permanently`. Only GNOME Files has those menu actions.
Dolphin has no Cirrove column or custom properties page. See the revised
[ADR 0010](adr/0010-file-managers-and-dolphin.md).

**[Nemo](nemo.md) and [Xfce Thunar](thunar.md).** The desktop package installs
`cirrove.py` under `/usr/share/nemo-python/extensions/` and
`/usr/share/thunarx-python/extensions/`. Install the corresponding Python
loader and reopen the file manager. Both use GTK3 for the Properties tab
and launch sharing in a separate GTK4 process. Nemo on Linux Mint or Cinnamon
adds fetching and kept emblems and a Cirrove column. Thunar limits its menus
to eligible Cirrove mounts. Its `thunarx-3` API has no dynamic file-icon
emblems, so use Alt+Enter to check availability.

**[Folio on Omarchy](folio.md) and [Strata](strata.md).** Folio’s **Cirrove**
section shows drive status, with single-item actions and cached availability
in Columns view. The default `~/Cloud/` scope works across drive changes.
Refresh custom paths with the widget or `scripts/install-folio.py` and press F5.
A provider-enabled Strata build supports custom icons, fetching and kept
badges and **Show availability**.

**[Yazi](yazi.md).** On Omarchy, Hyprland or an SSH server, install Python 3
and Yazi. Run `/usr/lib/cirrove/cirrove-yazi-plugin enable` from the core
package or `~/.local/lib/cirrove/cirrove-yazi-plugin enable` after a developer
install. Apply the printed setup and hotkeys for `pin`, `unpin`,
`open-in-browser` and `share`. The non-blocking status bar and optional
`Linemode:cirrove` read the same in-memory snapshot. Without a display,
browser and sharing actions show the verified URL and sharing status in Yazi.

### Dolphin plugin design

Dolphin reads service menus from `/usr/share/kio/servicemenus/`, which
are plain `.desktop` files: no compiled code, no build dependency, and they
would carry `Keep offline` and `Stop keeping offline` perfectly well. What they
cannot do is appear only inside a Cirrove mount. The condition keys KIO
actually supports, read out of the installed KF6 libraries, are
`X-KDE-Protocol(s)`, `X-KDE-Submenu`, `X-KDE-Priority`, `X-KDE-AuthorizeAction`
and the URL-count limits -- there is nothing that tests a path, and nothing that
asks a running service. A service menu would therefore put `Keep offline` in
the context menu of every file on the machine, including the ones Cirrove has
never heard of, which is a worse desktop than no integration at all.

A `KFileItemActionPlugin` is given the selection and returns the actions it
wants, so it is silent everywhere else; badges use a `KOverlayIconPlugin`.
Both live in `packaging/dolphin/`, share the small control-socket client and
are compiled against KF6 as their own package. A column would additionally
need a KFileMetaData extractor. KIO's own Google Drive integration
(`kf6/kfileitemaction/gdrivecontextmenuaction.so`) is built the same way, which
is some comfort that the cost is the going rate rather than a mistake.

### Installing desktop extensions

A shell matches a window to an application entry by app id on Wayland and by
WM_CLASS on X11, and a window that does not match gets a generic dock icon, no
launcher grouping and a pin that points nowhere. CI checks the names in the
files; only a running shell can be asked about the association it actually
makes, so `scripts/check-app-identity.sh` asks it and says whether they match.
Confirmed on Arch/Hyprland: `io.github.Dandiccf.Cirrove`, native Wayland.

The badges are Cirrove's own icons (`io.github.Dandiccf.Cirrove-kept` and `-fetching`) when they are installed, and the freedesktop `emblem-ok-symbolic` and `emblem-synchronizing-symbolic` when they are not: Files draws nothing at all for an icon name no theme provides, so a missing branded icon would remove the badge rather than make it look generic. `emblem_names` decides once, at import, by looking on disk -- there is no display yet to ask a theme.

The desktop package installs the GNOME Files extension under
`/usr/share/nautilus-python/extensions/`. The developer installer uses
`~/.local/share/nautilus-python/extensions/` and restarts Files with
`nautilus -q`. `scripts/test-nautilus-extension.py` drives
its functions against a synthetic daemon. Set `CIRROVE_REQUIRE_NAUTILUS=1`
when running the test with system Python to require the Nautilus bindings.
The menu tests simulate a label moving to another account, a changed drive
or mount path, and recovery-only mode. Files rechecks the mount after
checking every selected file and before asking for confirmation. A change
observed during the dialog or between requests stops the remaining batch.
Already sent requests cannot be recalled.

The Dolphin plugins install under Qt's `kf6/kfileitemaction` and
`kf6/overlayicon` plugin directories. `cirrove-dolphin` carries them on Arch
and Fedora. A developer install puts them under
`~/.local/lib/qt6/plugins` and adds that location through `environment.d`; log
out and back in once so Dolphin inherits the path, then restart Dolphin. The
KF6 build tests the mount-boundary, longest-mount, file/folder selection,
direct-pin and fetching-badge decisions without a cloud account.

## Ejecting the mount

A user cannot eject it from a file manager while the daemon is running. Both
`fusermount3 -u` and `gio mount -u` -- which is what a file manager's Eject
calls -- refuse with "target is busy", and no user process holds it: `fuser -mv`
reports only the kernel mount.

That is the daemon doing its job rather than a defect. It is the FUSE server; a
mount yanked out from under it would leave it serving something detached. The
supported way is to change the desired state -- `cirrove disable`, the window's
Mount toggle, or Unmount in the tray menu -- and the daemon then unmounts
cleanly, measured at about two seconds from the command to `fuser::mnt:
Unmounting` in its log.

What is a defect is what the user sees. "Target is busy" names nothing they can
act on and no process they could close, so the reasonable conclusion is that the
eject silently failed or that the drive re-mounted itself immediately. Both were
reported by the first person to try it. Nothing in the product says where the
Unmount that works actually lives.

## Starting it at login

Two mechanisms ship, because neither covers every desktop and a package cannot
find out which applies. It is installed once, system-wide, before any session
exists, and the same machine can have several users on different desktops; a
choice made at install time is wrong at the next login. `docs/distribution.md`
already forbids package scripts from assuming a desktop, a shell, a home
directory or a session bus, so the files stay standard and the binary absorbs the
variation.

- `packaging/desktop/io.github.Dandiccf.Cirrove.Tray.desktop` -- the XDG
  autostart entry, installed to `~/.config/autostart/` or an
  `/etc/xdg/autostart/` equivalent. **A user-local install must rewrite `Exec=`
  to an absolute path.** The file ships `Exec=cirrove-tray`, which is right for a
  package that puts the binary in `/usr/bin`, and silently wrong for one in
  `~/.local/bin`: `systemd-xdg-autostart-generator` resolves `Exec=` against its
  own PATH at session start, does not find it, logs "executable specified in
  Exec= does not exist", and writes no unit. Nothing reaches the user and the
  tray simply never appears. Measured on a real login, not inferred.

  `scripts/install-tray-autostart.py` does this correctly: it resolves the binary
  against the generator's own PATH rather than the shell's, writes a bare name
  when that resolves and an absolute path when it does not, and then runs the
  generator to confirm a unit comes out rather than assuming one will. `--check`
  reports without changing anything and `--remove` undoes it. This is the default and the broadest:
  GNOME, KDE, XFCE, LXQt, Cinnamon and MATE run it, `systemd-xdg-autostart-generator`
  turns it into a unit where systemd is present, and it works on distributions
  that have no systemd at all. It names no desktop in `OnlyShowIn`/`NotShowIn`,
  deliberately.
- `packaging/systemd/cirrove-tray.service` -- optional, for users who want
  `systemctl --user` control. It is `WantedBy=graphical-session.target` and
  `PartOf=` it, which is the correct lifetime and the reason this is a second
  unit rather than a flag on `cirroved`: the daemon holds a mount and must
  outlive any session, the tray has nothing to draw on without one. Not enabled
  by default, because `graphical-session.target` is not reached on every desktop.

Enabling both is harmless; the second copy stands down.

What neither covers is a bare window manager with no session manager -- plain
Hyprland without uwsm, i3, dwm -- which runs no XDG autostart at all. There the
user adds the command to their own configuration. That is a documented limit, not
something the packaging can solve, and milestone 5's session-matrix box exists to
record which combinations have actually been checked rather than assumed.

Against a daemon too old for `subscribe` the tray shows "Cirrove service is not
reachable" and retries. That is the intended degradation, not a defect: the old
daemon answers the verb with its ordinary refusal and is otherwise unaffected.

## Languages

Every user-visible string in the window and the tray goes through `gettext`,
which returns the string unchanged when no catalogue matches -- so an
untranslated build, a language with no catalogue and the test harness all see
the English in the source. That property is what made it safe to introduce
across the whole program at once: nothing can regress into a blank label.

Strings in static tables -- a `description()` or `label()` returning
`&'static str` for each state -- are marked with `i18n::n`, the usual `N_()`
idiom, and translated where they are shown. Translating them at the point of
definition would mean returning `String` and rippling through every caller and
test for no gain.

Sentences with values in them cannot use `format!`, which needs a literal and
would defeat extraction. They use `i18n::fill`, which substitutes into the
translated template at runtime, so a translator may put `{0}` and `{1}` in
whatever order their language wants.

The catalogue is bound relative to the running binary, so `/usr/bin/cirrove-desktop`
finds `/usr/share/locale` and `~/.local/bin/cirrove-desktop` finds
`~/.local/share/locale`, neither having to be told. `CIRROVE_LOCALE_DIR`
overrides for a build that has not been installed. `i18n::init` runs on the
application's startup signal because GTK is what sets the locale from the
environment, and gettext-rs marks `setlocale` unsafe while the workspace
forbids `unsafe_code`.

`scripts/build-translations.sh` regenerates `po/cirrove.pot` from the source
and compiles every catalogue. Nautilus, Nemo, Thunar and Dolphin share
the desktop gettext domain. `scripts/test-translations.py` fails if a string
in the program has no template entry, if a catalogue leaves one untranslated,
if a translation loses or invents a `{}`, or if any entry is still fuzzy. The
template is regenerated in the test rather than trusted, because a stale
template is exactly how a missing string hides.

## Remaining product work

Transfer progress with cancellation remains separate work. Dolphin's live
desktop acceptance and its optional column/properties presentation remain; see
[ADR 0010](adr/0010-file-managers-and-dolphin.md). Localization is done for the
window, its dialogs and the tray, in German; see [Languages](#languages) above.
The command line, Yazi plugin and service journal are still in English.

The daemon can now push changes rather than only answer questions: `capabilities`
names what it supports and `subscribe` streams account and mount changes over the
control socket. An event a client does not recognise is skipped rather than
ending the stream, so a newer daemon never breaks an older tray and adding an
event costs no protocol break.

`status` also reports `stuck_changes`: namespace changes the daemon has given up
on, each one a change the mount already made locally that the provider never
took. `cirrove retry-stuck` queues again the ones the cloud never decided about -- a
quota, a permission, a connection that went away -- and counts the ones it did,
which are never re-sent because a stale retry would act on whatever is at that
path now. `cirrove discard-stuck` abandons those, so the mount shows what the
cloud actually has and the user can decide again. The window shows the count
with both buttons; the tray shows it in the icon, the tooltip and the menu. See [ADR 0007](adr/0007-desktop-event-channel.md).
The window polls `status`; `cirrove-tray` consumes the event stream.

Mount-preference save failures and folder-opening failures still use generic
messages, and service installation is not an action in the window.
The [desktop milestone](product-milestones.md#5-polished-desktop-experience) remains open.

The desktop entry at `packaging/desktop/io.github.Dandiccf.Cirrove.desktop` is a
packaging source. A build does not install it or register file-type associations.


### Unconfirmed cloud changes

The account detail row **Checking cloud confirmation** reports uploads and
namespace operations in `VerifyRequired` or `Verifying`. It is separate from
failed/conflicting changes and has no Retry or Discard button. The daemon retains
recovery state while checking the outcome; it does not infer that an ambiguous
request failed. Recent upload activity describes verification separately from
bytes being transferred. The additive `unconfirmed_changes` status/event field
defaults to zero for older daemons. The existing account identity match prevents
stale or foreign snapshots from supplying the count.

Synthetic journal tests cover restart, both operation kinds, inspection and
completion; the native window scenario checks visibility, absence of destructive
actions and clearing. This does not yet provide per-operation recovery export or
complete iCloud conflict-resolution UX.

## Explicit native document archive import (preview)

An active writable iCloud connection offers **Import an iWork document** when the
running service advertises version 1 of both `import-native-package` and
`import-native-package-account-binding`. Choose a local ZIP archive. The default
**Document folder (wrapped)** layout requires its exact Pages, Numbers or Keynote
document folder and a new name in the same format. For a genuine Numbers export
without an outer folder, explicitly choose **Flat Numbers export**; the document
folder field is disabled and the new name must end in `.numbers`. Enter a relative
destination folder (leave blank for the drive root). The archive must be outside
Cirrove mounts and private state. The daemon
validates the archive and stages at most 64 MiB before queueing any cloud work.

This creates a new native document; it does not edit or replace an existing one.
The daemon independently verifies the returned content and waits for metadata
publication before reporting import completion. Pages public CLI and Desktop import
have separately complete bounded live evidence. Owned Numbers replacement and
Keynote import/open also have bounded evidence; broader editing and application
fidelity remain open. Archive acceptance alone does not prove Apple fidelity.
Progress and refusals appear with the connection's transfers. **Stop** stops watching;
an already queued import may still finish. An uncertain response never triggers an
automatic desktop retry. Check transfers before starting another import.

The dialog checks the selected account and mount again when submitted. Older services,
read-only or disconnected accounts, and other providers do not offer this action.
Local ZIP parsing and all provider calls remain outside the desktop process.

The synthetic window scenario
`native_import_dialog_rechecks_identity_and_dispatches_one_explicit_request` uses
only a local fake socket. Set `CIRROVE_NATIVE_IMPORT_SNAPSHOT` to a private PNG path
to capture its actual import dialog. Validate it in light and dark themes, including
German labels, keyboard submission, invalid fields, cancellation and a write-access
change while the dialog is open. A successful synthetic dialog or socket test does
not establish Apple document-editing compatibility. The scenario now also checks
the explicit **Flat Numbers export** choice, disabled document-folder field and
one account-bound request without a source root. Genuine flat Numbers upload/open
and installed desktop click-through remain separate acceptance steps. See
[source-contract validation](benchmarks/icloud-flat-numbers-normal-source-2026-10-06.json)
and [public Pages acceptance](benchmarks/icloud-pages-live-desktop-import-owned-focus-2026-10-06.json).

### Find an import again after reconnecting

Choose **Saved imports…** on an enabled iCloud connection when the compatible
service advertises `list-native-imports` version 1. The **Saved iWork imports**
dialog shows retained import records, up to 25 per page. **Next page** advances
through the journal; an empty legacy page can still have a next page. A recorded
upload completion describes history, not whether that document is available now.
Listing also works for an enabled read-only or unmounted connection once the
service confirms its identity. Disabled accounts and unavailable, incompatible
or identity-unconfirmed services do not offer listing.

**Check saved import** attaches an observer to that exact retained operation and
shows progress with the connection's transfers. Checking requires an active
writable iCloud mount and version 1 of `watch-native-import`; the button is
disabled otherwise. The account identity, collection and current access are
checked again before dispatch and when the reply arrives. An accepted observer
appears immediately, preventing another check in this window for the same running
operation while the next status response is pending.

Neither listing nor checking submits another copy, retries an upload, changes
access or mounts the account. The synthetic window scenario
`saved_native_imports_are_paged_account_bound_and_observer_only` covers reconnect,
paging, historical wording, exact observation and refusal after a read-only
transition. It uses a fake socket service, not an Apple upload worker or a live
chooser-to-completion workflow; installed and live acceptance remain open.

## Strata preview

An opt-in [Strata integration](strata.md) adds asynchronous conditional pin menus,
availability details and Cirrove's branded badges through a companion generic
file-provider API. Stock Strata 0.20.1 does not yet expose that API. The isolated
preview does not replace a working file manager or install global custom actions.

## Native Omarchy bar panel

Choose one widget. The 0.9.2 Arch archives include the English and German
`cirrove.tray` panel. The upcoming desktop package and standalone Marketplace
widget use `io.github.dandiccf.cirrove` and support `en`, `de`, `es`, `fr`,
`pt-BR`, `ja` and `zh-CN`. Both follow Omarchy’s theme.

To enable and inspect the packaged panel, run

```sh
/usr/lib/cirrove/cirrove-omarchy-panel enable
/usr/lib/cirrove/cirrove-omarchy-panel status
```

The new helper preserves the legacy widget’s placement, update interval
and update-check preference. It disables the old widget only after the new
one answers. A failed migration can be retried with `enable`. To remove
the packaged panel, run `/usr/lib/cirrove/cirrove-omarchy-panel disable`.

For the Marketplace route, use this command once the repository is published.

```sh
omarchy plugin add https://github.com/Dandiccf/omarchy-cirrove.git --enable
```

Use **+** to connect a drive. **Integrations** detects [Folio](folio.md)
on Omarchy 4.6, Files with `nautilus-python` on Omarchy 4.0–4.5, Strata and
Yazi. **Enable** adds the Folio sidebar, place badges, Share submenu and
Columns details. **Packaged** identifies the system plugin. **Hide** hides
the duplicate tray icon. Automatic Folio sync and tray hiding default to off.
Before removing the panel, use **Disable** for a managed Folio copy and
**Restore** for an icon hidden by the widget. See the [standalone widget
guide](../packaging/omarchy/io.github.dandiccf.cirrove/README.md) for
manual removal and update settings.

## Explicit native replacement jobs

The service and CLI provide an experimental
[explicit Pages archive replacement workflow](native-document-replacement.md).
There is currently no desktop replacement chooser and no normal editor-save
admission for generated iCloud package children. A CLI-started replacement job
can appear in the desktop transfer area. Its Stop action stops watching; it
does not undo or discard an already queued replacement. The recorded original
Trash receipt is historical evidence, not a promise of present recovery availability.

## Keyboard and icon checks

In the [isolated X11 session](benchmarks/desktop-surface-2026-12-22.json),
Orca announced the two demo accounts, the Mount and Unmount controls and the
disabled Open in Files button. Tab reached Recent activity and its five rows.
Shift+Tab returned to Budget.xlsx and Orca reported the failed upload.
The speech log checks what Orca sent to the synthesizer. Independent visual
review and human listening remain separate.

The [linked-library warning](benchmarks/desktop-linked-warning-normal-2026-12-22.png)
uses the theme foreground when the account needs attention. In the
[high-contrast capture with 150% text](benchmarks/desktop-linked-warning-large-2026-12-22.png)
the warning and the recovery notice remain visible together. The
[native test record](benchmarks/desktop-linked-warning-2026-12-22.json)
covers two runs per mode. The sampled light and dark pixels gave a ratio
of 12.58 in each capture, with zero spread within either mode. This covers
one English account row under X11. Independent visual review remains open.

The [launcher and dock](benchmarks/desktop-launcher-2026-12-22.png) showed
matching icons. GNOME Software's standalone metadata preview showed a
[generic icon](benchmarks/desktop-before-2026-12-22.png) until the AppStream
entry declared the [themed icon](benchmarks/desktop-after-2026-12-22.png).
GTK applied [both foreground colours](benchmarks/desktop-symbolic-2026-12-22.png)
to the symbolic variant.
