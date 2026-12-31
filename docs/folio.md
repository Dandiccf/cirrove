# Cirrove in Folio on Omarchy 4.6

Open **Cirrove** in the sidebar to browse connected drives. Every ten
seconds the plugin asks the local daemon for account status. A quiet ring
marks healthy places. **syncing** marks active work. **sign in** and
**needs review** point to drives that need attention in Cirrove. A configured
drive may need sign-in before its folder is available.

In Columns view, **Cirrove availability** distinguishes on-demand files,
temporary copies, pending downloads and offline pins using only the local
index. A change to sync status, transfer counts or the offline generation
invalidates cached details at the next poll. These badges apply to sidebar
places. Folio v1 has no per-file icon overlay.

Use **Keep Offline** or **Stop Keeping Offline** on one selection. A folder
pin covers its descendants. Remove inherited pins at the original folder.
Folio provides the path when an action is activated.
Cirrove binds the request to the account and mount reported at that time.
It cannot compare that selection with the account at menu opening.
The service must support `pin-selected` and `unpin-selected`. A refusal
does not trigger a retry with a label alone.

**Open in Browser** works for one file or folder on OneDrive, Google Drive,
Nextcloud, Dropbox, experimental iCloud Drive or an external provider that
implements `browser_url`. The plugin sends the selected mount and path to
`item-web-url`. The service resolves the item, including one renamed or moved
here. For iCloud it checks the item and returns the Drive landing page.
The plugin checks the address against the provider, configured Nextcloud
server or verified plugin origin before opening the default browser. It
creates no sharing link and changes no permissions. Folio shows a notice
if the item is waiting for its first upload or the request is refused.

The action requires the service’s `item-web-url` capability. Run the
installer once more after updating from a plugin without it.

**Manage Sharing…** (`manage-sharing`, German
**Freigabe verwalten…**) appears for one selected file or folder on OneDrive,
Google Drive, Nextcloud, Dropbox or external provider mounts when the
service reports `item-sharing: 1`. iCloud has no sharing action. With a
graphical display (`WAYLAND_DISPLAY` or
`DISPLAY`) and `cirrove-desktop` available, activating the entry opens the
native `cirrove-desktop --socket <socket> --share <path>` window so you can
inspect restrictions, open the provider's sharing page, or confirm creating a
sharing link. When `cirrove-desktop` is unavailable, the plugin queries
`item-sharing`, verifies that the returned address belongs to the provider,
configured Nextcloud server or approved plugin origin, and opens that
page in the browser without changing permissions. **Share → Manage Sharing…**
runs the same command as the main entry. Folio filters actions across the
whole plugin. On mixed accounts an entry can appear on an unsupported drive.
Activation checks the current drive again. Recovery-only mounts never accept
actions. An unavailable daemon offers none.

## Install the plugin

Starting with Cirrove 0.9.3, `cirrove-desktop` includes the v1 Folio plugin under
`/usr/share/folio/plugins/cirrove/` (earlier 0.9.2 archives omitted it). In the
[Marketplace panel](desktop.md#native-omarchy-bar-panel), you can also choose
**Integrations → Folio → Enable** for a user-level copy. On Omarchy 4.0–4.5,
Files uses the `nautilus-python` extension instead.

The packaged plugin resolves the socket from
`XDG_RUNTIME_DIR` at launch. Drives under `~/Cloud/` need no manifest
refresh. The sidebar lists other mounts too. For actions and details on
custom paths, enable **Keep Folio 4.6 sidebar and actions synchronized**
in the Omarchy widget or run the following command from a checkout while
those drives are mounted.

```sh
python3 scripts/install-folio.py
```

Press **F5** after the manifest changes. Automatic synchronization is off
by default. When enabled, the widget checks paths on startup, when opened
and on refresh. Otherwise choose **Sync** for a managed copy or rerun the installer
after adding or moving a custom mount. The installer and widget share the
same user copy at `$XDG_DATA_HOME/folio/plugins/cirrove` (normally
`~/.local/share/folio/plugins/cirrove`). Folio gives this copy precedence
over a system copy with the same ID. Both installers check SHA-256 receipts
in `.cirrove-install.json` and preserve local edits and unexpected files.

To return to the system copy, choose **Disable** for the managed copy in
the panel. Alternatively, switch off automatic synchronization and run

```sh
python3 scripts/install-folio.py --remove
```

The plugin needs Python 3 and a daemon with `paths-cached-selected: 1`.
Browsing or previewing files in Folio can still request content. The plugin
follows Folio’s language for labels, messages and details in English, German,
Spanish, French, Brazilian Portuguese, Japanese and Simplified Chinese.

For a synthetic check, run `python3 scripts/test-folio-plugin.py`. The
installer accepts absolute `--data-home` and `--socket` paths for isolated
fixtures. After changing shared files, run `python3 scripts/sync-omarchy-assets.py`
to refresh the packaged manifest and standalone widget assets.
The new sidebar, place indicators and Share entry have synthetic coverage.
The following historical checks cover the older plugin.

## Mount visibility and provider health

On Omarchy 4.6.1 and Folio 0.8.7, the 20 December 2026 host check listed all four
Cirrove mounts. Both Google Drive connections and the iCloud connection reported
`sign_in_required`, so their visible directories did not establish current
provider access. Sign in again in the Cirrove window to renew a connection.
The iCloud file sample was denied while a sample from each Google Drive and
OneDrive could be read. A successful sample can come from the local cache.

Folio 0.8.7 loaded the installed plugin. A cached availability row was verified
for a file on each of the four mounts. The automated test exercises pin and
unpin against an isolated socket fixture. **Open in Browser** and **Manage
Sharing…** have been tested only against that fixture and stand-in dialog or
browser commands, not in Folio itself.

OneDrive's primary metadata feed reported `invalid Graph metadata` while a linked
library continued to refresh. A read-only replay on 20 December 2026 identified
a deleted shortcut whose `remoteItem` omitted its target ID and parent reference.
The adapter now uses the deleted shortcut's own item ID for that removal while
requiring both target IDs for a live shortcut. This follows the documented delta
behavior for items with a `deleted` facet. [Microsoft Graph driveItem delta](https://learn.microsoft.com/en-us/graph/api/driveitem-delta)

The installed build's failure was reproduced with a synthetic HTTP fixture. The
repaired adapter then replayed the stored cursor against the primary drive and
decoded one page through its final delta checkpoint, with two removals and eight
upserts. This was an in-memory replay with GET requests. The regular 0.2.0
packages include the fix. After an in-place update on the Omarchy host, all four
configured drives mounted again and OneDrive reported `ready`. Follow the
[Omarchy installation and update steps](../README.md#install-cirrove) to upgrade.
The Folio plugin can be installed independently of a daemon update.
