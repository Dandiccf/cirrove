# Cirrove in Yazi

Use Yazi to check offline availability, keep files or folders offline, open a
provider page or inspect sharing. The plugin works with an existing Cirrove
mount. It does not connect accounts or enable cloud writes.

## Install for your user

Use a recent Yazi 25.x or 26.x, Python 3 and a running Cirrove service on the
same machine. Check your mounts with `cirrove status`. Follow the
[Cirrove installation guide](../README.md#install-cirrove) for your distribution.

- **Omarchy and Arch Linux** — Install Yazi and Python with
  `sudo pacman -S --needed yazi python`.
- **Ubuntu** — Install Python with `sudo apt install python3` and follow the
  [Yazi installation instructions](https://yazi-rs.github.io/docs/installation/)
  for a recent Linux build.
- **Fedora** — Install Python with `sudo dnf install python3` and use the
  [Yazi installation instructions](https://yazi-rs.github.io/docs/installation/)
  for your Fedora release.
- **Headless SSH** — Install the same tools on the server. Run Yazi as the
  user who owns the mount and the Cirrove service. No desktop is required for
  availability, offline actions or sharing status.

The core `cirrove` package includes the installer. Run it as your normal user.

```sh
/usr/lib/cirrove/cirrove-yazi-plugin enable
```

If your package lacks the installer, run `packaging/yazi/cirrove-yazi-plugin enable`
from this source checkout. The installer copies the plugin to
`~/.config/yazi/plugins/cirrove.yazi/` and prints configuration examples.
It respects `YAZI_CONFIG_HOME` and `XDG_CONFIG_HOME`. For a custom directory,
use `--config-dir /path/to/yazi` and run Yazi with the same `YAZI_CONFIG_HOME`.
The plugin source can be selected with `--source-dir /path/to/cirrove.yazi`.

## Configure Yazi

Add this line to `~/.config/yazi/init.lua`.

```lua
require("cirrove"):setup()
```

Add the following to `~/.config/yazi/keymap.toml`. If you already have a
`[mgr]` section or a `prepend_keymap` array, merge the entries into it.
Choose another prefix if you use `g c` for something else.

```toml
[mgr]
prepend_keymap = [
  { on = ["g", "c", "p"], run = "plugin cirrove pin",             desc = "Keep offline" },
  { on = ["g", "c", "u"], run = "plugin cirrove unpin",           desc = "Release direct pin" },
  { on = ["g", "c", "o"], run = "plugin cirrove open-in-browser", desc = "Open in browser" },
  { on = ["g", "c", "s"], run = "plugin cirrove share",           desc = "Manage sharing" },
  { on = ["g", "c", "i"], run = "plugin cirrove share-status",    desc = "Inspect sharing" },
  { on = ["g", "c", "r"], run = "plugin cirrove refresh",         desc = "Refresh availability" },
]
```

Restart Yazi and enter a mounted drive. Hover over an indexed file to see its
badge on the right of the status bar. For a label next to each file, add
`linemode = "cirrove"` under `[mgr]` in `~/.config/yazi/yazi.toml`. This replaces
the current linemode. Both indicators stay blank outside Cirrove drives and
when the daemon cannot confirm availability.

To use only the linemode, replace the setup line with
`require("cirrove"):setup({ status_bar = false })`. Other setup options are
`side = Status.LEFT`, `order = 500` and `socket = "/absolute/path/to/control.sock"`.
The default socket is `$XDG_RUNTIME_DIR/cirrove/control.sock`, falling back to
`/run/user/<uid>/cirrove/control.sock`. Use only a trusted socket belonging to
your own service.

## Read the badge

| Badge | Meaning |
| --- | --- |
| Kept | A pinned file is resident, or a folder has an offline pin. A folder pin can still be downloading. |
| Fetching | An offline pin covers the file and some bytes are still missing. |
| On demand | The current version has no complete offline guarantee. Temporary cache entries can be evicted. |
| Syncing | The account is starting, updating or checking an outstanding change. |
| Attention | Check the account in Cirrove for sign-in, upload or other problems. |

The plugin coalesces navigation events and reuses a snapshot for two seconds.
Press **g c r** to check progress while staying on the same item. Status
rendering uses memory only. An asynchronous helper asks the daemon for the
visible window using `status` and `paths-cached-selected`, with up to 200 paths
and 8,192 UTF-8 bytes per request. Badge queries use the local index. Yazi's
own previews and thumbnailers can still read file contents.

## Offline and web actions

The selection takes priority over the hovered item. Select up to 200 items in
one drive for **g c p** or **g c u**. Folder pins apply recursively. Release
an inherited pin at the folder where you set it. Acceptance starts a download
in Cirrove. A multi-item action can succeed partially, so check availability
before trying again after an error.

Choose one item for browser or sharing actions. **g c o** opens a verified
page with `gio open` or `xdg-open`. OneDrive, Google Drive, Dropbox and
Nextcloud use provider pages. Nextcloud keeps the configured server and
installation prefix, including for `f/<id>` and `index.php/f/<id>`. iCloud
opens the iCloud Drive landing page and has no sharing action. External
`ext.<vendor>.<name>` providers need the corresponding capability, such as
`browser_url`, and the URL must match the origin verified by Cirrove.

With a graphical display, **g c s** runs `cirrove share --dialog` for the
item. Install `cirrove-desktop` for this dialog. **g c i** always shows the
verified sharing page and available link options without creating a link.
When both `WAYLAND_DISPLAY` and `DISPLAY` are unset, **g c s** also shows
sharing status and **g c o** shows the verified URL in a Yazi notification.
With display forwarding, use `plugin cirrove -- open-in-browser --print-only`
to show the URL without opening a browser. Treat URLs shown in a shared
terminal as private.

## Update or remove

Run the installer again with `enable` to update, or use `status` to check the
installed files. The installer verifies the SHA-256 manifest in
`.cirrove-managed`. It refuses unmanaged, modified or symlinked files and
unsafe directory permissions. Review personal edits before updating.

Remove the setup call and key bindings, undo the optional linemode setting,
then run `/usr/lib/cirrove/cirrove-yazi-plugin disable` and restart Yazi.
The installer leaves your Lua and TOML configuration untouched.

The [Yazi plugin guide](https://yazi-rs.github.io/docs/plugins/overview/)
covers plugin loading and commands. Cirrove's
[architecture notes](architecture.md#identity-and-linked-libraries) explain
how file-manager requests stay bound to the selected mount.
