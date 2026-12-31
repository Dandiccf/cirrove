# Cirrove for Omarchy

See which cloud drives are ready, open a folder, and review sync problems
from the bar. The panel follows Omarchy’s theme and language. It works with
OneDrive, Google Drive, Dropbox, Nextcloud, iCloud Drive, S3 and WebDAV.
Availability depends on the connected account and provider.

## Add the widget

```sh
omarchy plugin add https://github.com/Dandiccf/omarchy-cirrove.git --enable
```

The widget needs Python 3 (`python3`). Choose **Get Cirrove…** or download
`cirrove` and `cirrove-desktop` from [cirrove.org](https://cirrove.org/#install)
or [GitHub Releases](https://github.com/Dandiccf/cirrove/releases).
Use **Connect drive…** to open Cirrove and add an account. Start read-only.
The desktop window handles sign-in and service controls.

Open the panel with a click. Use the arrow keys and Enter to choose an
action. **R** refreshes status, **O** opens Cirrove and **F** opens a mounted
folder. **U** checks for an update or opens the available update for review.
Automatic checks ask the Cirrove CLI for the latest GitHub release over HTTPS
every six hours by default. Change the interval or turn checks off in the
widget settings. Installing an update requires confirmation in a terminal.

## File managers

- **Folio** (`folio`, Omarchy 4.6+) shows a Cirrove sidebar, drive status,
  offline availability in Columns view and single-item actions, including
  **Share → Manage Sharing…**. The widget refreshes the user plugin on startup
  and panel refresh. Press F5 in Folio after changing custom mount paths.
  Local edits or unexpected files stop replacement and removal.
- **Files** (`nautilus` with `nautilus-python`, including Omarchy 4.0–4.5)
  uses the Cirrove desktop extension. The panel also detects the Strata provider.
- **Yazi** (`yazi`) can use the helper from Cirrove. **Enable** copies the
  plugin. Follow the [Yazi configuration guide](https://github.com/Dandiccf/cirrove/blob/main/docs/yazi.md)
  to load it and bind keys.

Integration indicators report detected files. They cannot confirm a running
file manager has reloaded them. The panel reads local Cirrove status and
privacy-filtered tray activity. The duplicate tray icon is hidden by default.

## Remove

Turn off Folio synchronization and duplicate tray hiding in widget settings.
To remove the managed Folio copy, remove Yazi files or restore the tray entry
explicitly, run the corresponding command from this plugin folder before removal.

```sh
python3 companion.py folio-disable
python3 companion.py yazi-disable
python3 companion.py restore-tray
omarchy plugin remove io.github.dandiccf.cirrove
```

Removing a user copy of the Folio plugin reveals any system copy.
Removing the widget leaves Cirrove and your cloud accounts in place.

[Apache License 2.0](LICENSE)
