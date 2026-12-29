# Cirrove in Folio on Omarchy 4.6

Folio can browse Cirrove's FUSE mounts as directories under `~/Cloud`, including
from an application's Open dialog. The optional Cirrove plugin for Folio 0.8.7
adds **Keep Offline** and **Stop Keeping Offline** for individual selections
inside a mount and an availability row in Columns view. Use Folio's existing
Cloud location to open the drives. A folder pin includes descendants. Folio's v1 plugin interface
provides a details row for availability. File badges would require a Folio API
extension.

In development builds Folio provides the path when an action is activated.
Cirrove binds the request to the account and mount reported at that time.
It cannot compare that selection with the account at menu opening.
The service must support `pin-selected` and `unpin-selected`. A refusal
does not trigger a retry with a label alone.

Development builds also add **Open in Browser** for one file or folder in a
OneDrive, Google Drive, Nextcloud or Dropbox mount. The command sends
`item-web-url` with the selected mount and path. The service resolves the item,
including one renamed or moved here, and returns the address of its page. The
plugin checks that the address belongs to that provider, or to the configured
Nextcloud server, and passes it to the default browser. It creates no sharing
link and changes no permissions. Folio reports an item that is still waiting
for its first upload, and any other refusal, in its own notice.

The action appears while the service reports the `item-web-url` capability. Run
the installer once more after updating from a plugin without it. iCloud mounts
do not get the entry.

Development builds also add **Manage Sharing…** (`manage-sharing`, German
**Freigabe verwalten…**) for one selected file or folder in a OneDrive, Google
Drive, Nextcloud or Dropbox mount while the service reports `item-sharing: 1`
(not on iCloud mounts). When a graphical display (`WAYLAND_DISPLAY` or
`DISPLAY`) and `cirrove-desktop` are available, activating the entry opens the
native `cirrove-desktop --socket <socket> --share <path>` window so you can
inspect restrictions, open the provider's sharing page, or confirm creating a
sharing link. When `cirrove-desktop` is unavailable, the plugin queries
`item-sharing`, verifies that the returned address belongs to the provider or
configured Nextcloud server, and opens that sharing page in the default browser
without changing permissions. Rerun `scripts/install-folio.py` and press **F5**
in Folio after upgrading from an earlier plugin manifest so `manage-sharing` is
registered.

## Install the plugin

Use the running Cirrove daemon and Python 3. From the Cirrove checkout, with at
least one Cirrove drive mounted, run:

```sh
/usr/bin/python3 scripts/install-folio.py
```

Press **F5** in Folio to load the plugin. The installer copies it to
`$XDG_DATA_HOME/folio/plugins/cirrove` (`~/.local/share/folio/plugins/cirrove`
by default). It only changes these plugin files. Rerun the installer and reload
Folio after adding a connection or changing its mount path. The manifest limits
the menu entries to the recorded mount paths. The plugin checks the current
daemon before offering the actions.
Both offline entries can be present for one selection. Cirrove validates each
request and only removes a direct pin. For inherited availability, use the
folder where the pin was set. Press **F5** to refresh a cached detail row.

```sh
/usr/bin/python3 scripts/install-folio.py --remove
```

The installer preserves user edits and unknown files in the plugin directory.
For isolated tests, pass `--data-home` and `--socket` with absolute paths. The
companion daemon needs `paths-cached-selected: 1`. An older or unreachable daemon produces
no availability rows or active actions. Browsing and previews in Folio still
follow its normal behavior, including reading file content when requested.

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
