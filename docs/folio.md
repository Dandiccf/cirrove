# Cirrove in Folio on Omarchy 4.6

Folio can browse Cirrove's FUSE mounts as directories under `~/Cloud`, including
from an application's Open dialog. The optional Cirrove plugin for Folio 0.8.7
adds a sidebar section for mounted drives, **Keep Offline** and **Stop Keeping
Offline** for individual selections inside a mount, and an availability row in
Columns view. A folder pin includes descendants. Folio's v1 plugin interface
provides a details row for availability. File badges would require a Folio API
extension.

## Install the plugin

Use the running Cirrove daemon and Python 3. From the Cirrove checkout, with at
least one Cirrove drive mounted, run:

```sh
/usr/bin/python3 scripts/install-folio.py
```

Press **F5** in Folio to load the plugin. The installer copies it to
`$XDG_DATA_HOME/folio/plugins/cirrove` (`~/.local/share/folio/plugins/cirrove`
by default). It only changes these plugin files. Rerun the installer and reload
Folio after adding a connection or changing its mount path. Folio applies its
menu filters from the manifest, while the sidebar polls the current daemon.
Both menu entries can be present for one selection. Cirrove validates each
request and only removes a direct pin. For inherited availability, use the
folder where the pin was set. Press **F5** to refresh a cached detail row.

```sh
/usr/bin/python3 scripts/install-folio.py --remove
```

The installer preserves user edits and unknown files in the plugin directory.
For isolated tests, pass `--data-home` and `--socket` with absolute paths. The
companion daemon needs `paths-cached: 1`. An older or unreachable daemon produces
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
unpin against an isolated socket fixture.

OneDrive's primary metadata feed reported `invalid Graph metadata` while a linked
library continued to refresh. The updated adapter reports an allowlisted delta
schema location, such as a size, shortcut or continuation field. It keeps
rejecting invalid pages so it cannot advance the cursor past changes it failed
to decode. The underlying live response still needs investigation with the
updated diagnostics. The plugin and the OneDrive adapter have separate effects
on the system, so installing the plugin needs no daemon restart.
