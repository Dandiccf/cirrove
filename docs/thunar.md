# Cirrove in Xfce Thunar

Thunar can already browse a mounted Cirrove drive. This optional
extension adds right-click actions and a **Cirrove** tab in File Properties.
It runs in Thunar's GTK 3 process and uses the local Cirrove service.

## Install

Start with [Cirrove and its desktop app](../README.md#install-cirrove), a
mounted drive and Thunar with the Python 3 build of **thunarx-python**.
The loader needs the Thunarx 3.0 and GTK 3.0 Python bindings.

- **Xubuntu and Debian Xfce** — install the [Ubuntu](https://packages.ubuntu.com/noble/thunarx-python)
  or [Debian](https://packages.debian.org/trixie/thunarx-python) loader with
  `sudo apt install thunar thunarx-python python3-gi gir1.2-thunarx-3.0 gir1.2-gtk-3.0`.
- **Fedora Xfce** — install `sudo dnf install Thunar python3-gobject gtk3`.
  Check `dnf info thunarx-python` and use `sudo dnf install thunarx-python`
  if your repositories provide it. Otherwise you need a compatible build of
  the [Xfce Python loader](https://archive.xfce.org/src/bindings/thunarx-python/0.5/)
  for your system Python and Thunar before continuing.
- **Arch and Manjaro Xfce** — install `sudo pacman -S thunar python-gobject gtk3`
  and review and install [thunarx-python from the AUR](https://aur.archlinux.org/packages/thunarx-python)
  if it is absent from your repositories.

The `cirrove-desktop` package installs the extension under
`/usr/share/thunarx-python/extensions/`. If you already have that copy, skip
both manual commands below. For an older package, install just one copy
from this checkout. For a system-wide installation, run

```sh
sudo install -Dm644 packaging/thunar/cirrove.py /usr/share/thunarx-python/extensions/cirrove.py
```

For just your account, use this command instead

```sh
install -Dm644 packaging/thunar/cirrove.py "${XDG_DATA_HOME:-$HOME/.local/share}/thunarx-python/extensions/cirrove.py"
```

Finish any file operations, close Thunar with `thunar -q`, then reopen it.
For a manual installation, repeat the copy and restart after updating.
To uninstall a manual copy, remove only the file you installed and restart
Thunar.

## Use the actions

Right-click a file, a folder or the background inside a mounted folder.
Cirrove hides its actions for remote URIs, ordinary local paths, mixed mounts
and recovery-only connections. It uses the service's local index to check the
selection. The mount list can take up to two seconds to refresh.

- **Keep offline** reserves local cache space for selected files. **Keep
  folder offline** includes descendants. Select up to 200 items in one mount.
  A mixed selection offers to keep eligible items together. The drive root
  itself cannot be pinned.
- **Stop keeping offline** appears when every selected item has its own pin.
  A parent folder's pin can still cover those files. To release that coverage,
  choose the parent folder. Requests run one at a time. If a batch stops,
  check which pins were accepted before trying again.
- **Open in Browser** requires one item and the service's `item-web-url`
  capability. It checks the destination again before handing it to `gio open`
  or `xdg-open`. It changes no permissions.
- **Manage Sharing…** requires one item and `item-sharing`. The extension runs
  `cirrove share --dialog <absolute-path>` in a separate process. The Cirrove
  desktop app shows available options and asks for confirmation before creating
  a link. Opening the dialog alone grants no access.

OneDrive, Google Drive, Dropbox and Nextcloud support both web actions.
Nextcloud links must stay under the configured HTTPS server and installation
path. **Open in Browser** for iCloud Drive opens the Drive landing page.
iCloud has no sharing action. External providers with IDs such as
`ext.acme.cloud` can offer either action when the service advertises it.
The plugin must support the requested operation. The browser address must
match the verified HTTPS origin returned by the service.

## Check availability

Select one mounted item and press **Alt+Enter**. In the **Cirrove** tab,
**Cloud account** and **Provider** identify the connection. **Availability**
shows whether the item is on demand, kept offline or still downloading for
offline use. For files, **On this computer** shows the currently cached bytes.
A folder has no aggregate byte count here. Use **Refresh connection status**
to update the tab without waiting for a download to finish.

Thunar's `thunarx-3` API has no provider for dynamic file-icon overlay emblems.
Check File Properties, Cirrove's GTK window, `cirrove paths` or `cirrove pins`
for availability.

## Troubleshooting and validation

If the tab is missing, check `cirrove status` and confirm the selected path is
inside a mounted drive. Check that the loader and extension are installed for
the same Thunar. Start Thunar with `THUNARX_PYTHON_DEBUG=all thunar` after
quitting it to diagnose loading problems. The extension requires status
protocol 1 and uses `paths-cached-selected`, `pin-selected` and `unpin-selected`
to bind operations to the chosen mount. An old service, unindexed item or
unanswered lookup can leave the menu empty. For a private test service, set
`CIRROVE_SOCKET` to its absolute socket path before starting Thunar. The
extension passes that override to the sharing command with `--socket`.

Run `python3 scripts/test-thunar-extension.py` from the checkout for synthetic
socket and UI tests. These use stand-ins for the Thunar interfaces, browser
and sharing command. A real Thunar session and live providers still need
separate validation.
