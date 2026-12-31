# Cirrove for Omarchy

![Cirrove for Omarchy](preview.png)

Open a cloud folder, check transfers and review failed saves from the bar.

## Why Cirrove on Omarchy

- **On-demand virtual drives.** Browse indexed folders under `~/Cloud` without
  mirroring whole drives. The bounded content cache fills as apps read files
  or you choose **Keep Offline**.
- **Seven backends, one native Rust service.** Connect OneDrive, Google Drive,
  Dropbox, Nextcloud and experimental iCloud Drive, plus S3-compatible storage
  and WebDAV through bundled plugins. No `rclone` or per-provider daemons.
  The Rust Plugin SDK supports additional providers in separate processes.
  The host uses Bubblewrap when available and can run without it.
- **Native file managers.** Folio on Omarchy 4.6+ shows sidebar drives, live
  status badges, offline availability in Columns view and **Share → Manage Sharing…**
  for eligible items. Cirrove also integrates with Files (Nautilus)
  on Omarchy 4.0–4.5, provider-enabled Strata builds and Yazi.
- **Read-only by default.** Enable changes for supported drives when ready.
  Remote version checks protect concurrent edits. On eligible OneDrive saves,
  **Keep Both** queues a dated conflict copy. The Linux Secret Service keyring
  protects credentials and seals encrypted session state, and secrets never
  enter widget files. The updater checks SHA-256.
  You can also [verify Sigstore SLSA v1 build attestations](https://github.com/Dandiccf/cirrove/blob/main/docs/release-procedure.md#the-signature-and-the-one-decision-it-needs).
- **Live theme and language changes.** The widget follows Omarchy colors and
  motion settings, runs without elevated privileges and switches live between
  English (`en`), German (`de`), Spanish (`es`), French (`fr`), Brazilian
  Portuguese (`pt-BR`), Japanese (`ja`) and Simplified Chinese (`zh-CN`).

The published **0.9.2 Arch desktop archive** ships the earlier widget in
English (`en`) and German (`de`) only, without the Folio plugin. This standalone
Marketplace widget includes all seven languages and the Folio 4.6 integration
now. Upcoming Arch desktop packages will include the same files.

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

## Integrations

- **Folio** (`folio`, Omarchy 4.6+) shows a Cirrove sidebar, drive status,
  offline availability in Columns view and single-item actions, including
  **Share → Manage Sharing…**. Choose **Enable** for a user copy,
  **Sync** after changing mount paths and **Disable** to remove it. Press F5
  in Folio to reload. **Packaged** means a system copy is available. For
  custom mount paths, opt into automatic synchronization in widget settings.
  Local edits or unexpected files stop replacement and removal.
- **Files** (`nautilus` with `nautilus-python`, including Omarchy 4.0–4.5)
  uses the Cirrove desktop extension. The panel also detects the Strata provider.
- **Yazi** (`yazi`) can use the helper from Cirrove. **Enable** copies the
  plugin. Follow the [Yazi configuration guide](https://github.com/Dandiccf/cirrove/blob/main/docs/yazi.md)
  to load it and bind keys.

Integration indicators report detected files. They cannot confirm a running
file manager has reloaded them. The panel reads local Cirrove status and
privacy-filtered tray activity. Automatic Folio sync and tray hiding are off
by default. Choose **Hide** to hide the duplicate tray icon. **Restore**
only undoes a change recorded by this widget in
`$XDG_STATE_HOME/cirrove-omarchy-companion/state.json` (normally under
`~/.local/state`). An icon you hid yourself stays hidden.

## Remove

Use **Disable** and **Restore** before removing the widget. For manual
removal, first turn off both automatic settings.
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
