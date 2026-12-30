# Cirrove in Nemo

The preview extension adds availability badges, a list column, a properties tab
and right-click actions to the Cinnamon file manager. It uses Nemo 3.0 and GTK 3.
Install Cirrove and its desktop component first. The desktop package supplies
the branded icons, translations and standalone sharing window.

## Setup

Install the Python extension loader for your distribution.

| Distribution | Command |
| --- | --- |
| [Linux Mint / Cinnamon](https://github.com/linuxmint/nemo-extensions/blob/master/nemo-python/debian/control) | `sudo apt install nemo python-nemo` |
| [Ubuntu Cinnamon](https://packages.ubuntu.com/noble/nemo-python) | `sudo apt install nemo nemo-python` |
| [Arch Linux](https://archlinux.org/packages/extra/x86_64/nemo-python/) | `sudo pacman -S nemo nemo-python` |
| [Fedora](https://packages.fedoraproject.org/pkgs/nemo-extensions/nemo-python/) | `sudo dnf install nemo nemo-python` |

On Mint the loader is named `python-nemo` even though it uses Python 3.
If your distribution calls it `python3-nemo`, install that package instead.

The 0.9.1 desktop package installs `/usr/share/nemo-python/extensions/cirrove.py`.
If it is absent, try the extension from the Cirrove checkout with the
command below. Keep only one copy installed.

```sh
install -Dm644 packaging/nemo/cirrove.py "${XDG_DATA_HOME:-$HOME/.local/share}/nemo-python/extensions/cirrove.py"
```

Finish any file operations, quit Nemo with `nemo -q`, then reopen it. Open a
mounted drive shown by `cirrove status`. No daemon restart is needed.

## Using the extension

- A check marks a kept file. A synchronizing emblem means the pin is still
  fetching data. A folder check indicates a recursive pin, even while children
  are downloading. On-demand files and unprotected temporary copies have no
  badge. Select the **Cirrove** column in list view or press **Alt+Enter** on
  one item for availability, cached file bytes, pin coverage, account and provider.
- Right-click up to 200 items in one mount or a folder background to **Keep
  offline**. Folders include their descendants. **Stop keeping offline** appears
  when every item has a direct pin. Release inherited pins on the parent folder.
  Mount roots cannot be pinned. If a batch stops early, check availability before
  retrying. Earlier items may already have been accepted.
- **Open in Browser** uses a verified HTTPS page for one file, folder or folder
  background. OneDrive, Google Drive, Dropbox, Nextcloud, iCloud Drive and
  `ext.<vendor>.<name>` plugins are eligible. iCloud opens its Drive landing page.
  Plugins must return a page on the verified server origin.
- **Manage Sharing…** opens the separate Cirrove dialog for one item on the
  same providers except iCloud. The dialog checks which operations are available.
  Opening it makes no grant. Both online actions require daemon support and the
  provider can decline a request.

## Troubleshooting

If the menu or tab is missing, let the listing finish and reopen it. On a
first visit the extension may still be reading cached metadata. Remote URIs,
ordinary local paths, mixed mounts and recovery-only drives have no actions.
Check that the loader is enabled in Nemo, the daemon is running and your
Cirrove version supports `paths-cached-selected`. Refresh the folder after
reconnecting. Generic emblems mean the branded icons were unavailable when
Nemo started. If sharing does not open, check that both `cirrove` and
`cirrove-desktop` are installed.

Run `python3 scripts/test-nemo-extension.py` from the checkout for synthetic
coverage without Nemo, a live account or a running daemon. These tests do
not establish live-provider reliability.
