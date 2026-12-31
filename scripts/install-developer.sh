#!/usr/bin/env bash
# Install Cirrove into this user's home, from a build of this tree.
#
# The counterpart to scripts/switch-to-package.sh. A packaged install is what a
# release delivers and CI and the VMs prove it; a developer install is what a
# machine that follows this tree wants, because it needs no root and can be
# updated as often as the tree changes. The two must never be installed at
# once: Files loads extensions from both system and user data directories, icons
# in the home shadow the packaged ones, and everything appears twice. So this
# refuses to run while the packages are installed and says how to remove them.
#
# The installer does not delete or replace account state. A newer daemon may
# migrate its index or journal when restarted; the source-policy preflight
# below refuses retained-state upgrades while this development source is held.
#
# Usage: scripts/install-developer.sh [--no-build]
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# Opt-in file-manager integration can be staged without replacing the daemon.
if [[ ${1:-} == --strata-only ]]; then
  shift
  exec /usr/bin/python3 "$repo/scripts/install-strata.py" "$@"
fi
target_dir=${CARGO_TARGET_DIR:-$repo/target}
if [[ $target_dir != /* ]]; then
  target_dir="$repo/$target_dir"
fi
id=io.github.Dandiccf.Cirrove
bin="$HOME/.local/bin"
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
icons="$data_home/icons/hicolor"
unit="$HOME/.config/systemd/user/cirroved.service"
dolphin_plugins="$HOME/.local/lib/qt6/plugins"
dolphin_environment="$HOME/.config/environment.d/60-cirrove-dolphin.conf"

if pacman -Qq cirrove >/dev/null 2>&1 || pacman -Qq cirrove-desktop >/dev/null 2>&1 \
  || pacman -Qq cirrove-dolphin >/dev/null 2>&1; then
  echo "The Cirrove packages are installed; a home install on top of them would load" >&2
  echo "everything twice. Remove them first:" >&2
  echo "    sudo pacman -Rns cirrove cirrove-desktop cirrove-dolphin" >&2
  exit 1
fi

# Read-only source hold, affected service routes and declared window checks.
# No bypass: held --no-build artifacts have no independent provenance here.
preflight=(python3 "$repo/scripts/install-preflight.py" --repo "$repo")
if [[ ${1:-} == --no-build ]]; then
  preflight+=(--no-build)
fi
"${preflight[@]}"

if [[ ${1:-} != --no-build ]]; then
  echo "building"
  (cd "$repo" && cargo build --release --locked --workspace)
  if find /usr/lib /usr/lib64 /usr/local/lib -maxdepth 4 \
    -name KF6KIOConfig.cmake -print -quit 2>/dev/null | grep -q .; then
    cmake -S "$repo/packaging/dolphin" -B "$target_dir/dolphin" \
      -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=OFF
    cmake --build "$target_dir/dolphin" --parallel
  fi
fi

# A build can outlive the first observation; refuse newly declared windows or
# changed service/state routes before the first installed-file mutation.
"${preflight[@]}"

echo "installing into $HOME"
install -Dm755 "$target_dir/release/cirroved" "$bin/cirroved"
install -Dm755 "$target_dir/release/cirrove" "$bin/cirrove"
install -Dm755 "$target_dir/release/cirrove-desktop" "$bin/cirrove-desktop"
install -Dm755 "$target_dir/release/cirrove-tray" "$bin/cirrove-tray"

# The unit template runs %h/.local/bin/cirroved, which is exactly right here.
install -Dm644 "$repo/packaging/systemd/cirroved.service" "$unit"

install -Dm644 "$repo/packaging/desktop/$id.desktop" -t "$data_home/applications/"
install -Dm644 "$repo/packaging/metainfo/$id.metainfo.xml" -t "$data_home/metainfo/"

# The desktop looks beside the binary by default. For a custom data home,
# launch it with CIRROVE_LOCALE_DIR="$XDG_DATA_HOME/locale".
if command -v msgfmt >/dev/null; then
  for po in "$repo"/po/*.po; do
    lang=$(basename "$po" .po)
    install -d "$data_home/locale/$lang/LC_MESSAGES"
    msgfmt --check -o "$data_home/locale/$lang/LC_MESSAGES/cirrove.mo" "$po"
  done
  echo "installed translations: $(ls "$repo"/po/*.po | wc -l) language(s)"
else
  echo "note: msgfmt is not installed, so the window stays English" >&2
fi
install -Dm644 "$repo"/packaging/icons/scalable/apps/*.svg -t "$icons/scalable/apps/"
install -Dm644 "$repo"/packaging/icons/symbolic/apps/*.svg -t "$icons/symbolic/apps/"
# User hicolor overlays commonly have no index.theme. Without -t, GTK keeps
# stale cache entries that can hide the packaged icons after a later switch.
gtk-update-icon-cache -f -t "$icons" >/dev/null 2>&1 || true

# File manager extensions
if command -v folio >/dev/null || [[ -e $data_home/folio/plugins/cirrove || -e $HOME/.local/share/folio/plugins/cirrove ]]; then
  echo "To install or refresh the optional Folio plugin, run python3 $repo/scripts/install-folio.py and press F5 in Folio."
fi
install -Dm644 "$repo/packaging/nautilus/cirrove.py" -t "$data_home/nautilus-python/extensions/"
install -Dm644 "$repo/packaging/nemo/cirrove.py" -t "$data_home/nemo-python/extensions/"
install -Dm644 "$repo/packaging/thunar/cirrove.py" -t "$data_home/thunarx-python/extensions/"
# The Yazi installer finds adjacent sources. Enabling them remains a user choice.
lib="$HOME/.local/lib/cirrove"
install -Dm755 "$repo/packaging/yazi/cirrove-yazi-plugin" -t "$lib/"
install -Dm755 "$repo/packaging/yazi/cirrove.yazi/helper.py" -t "$lib/cirrove.yazi/"
install -Dm644 "$repo/packaging/yazi/cirrove.yazi/main.lua" -t "$lib/cirrove.yazi/"

# Qt does not include a user-local plugin directory in its default search path.
# Put the plugins under ~/.local and add that directory for the next login.
# Packaged plugins live in Qt's system directory and need no environment entry.
if [[ -f $target_dir/dolphin/plugins/cirrovefileitemaction.so \
   && -f $target_dir/dolphin/plugins/cirroveoverlayicon.so ]]; then
  install -Dm755 "$target_dir/dolphin/plugins/cirrovefileitemaction.so" \
    "$dolphin_plugins/kf6/kfileitemaction/cirrovefileitemaction.so"
  install -Dm755 "$target_dir/dolphin/plugins/cirroveoverlayicon.so" \
    "$dolphin_plugins/kf6/overlayicon/cirroveoverlayicon.so"
  install -d "$(dirname "$dolphin_environment")"
  printf 'QT_PLUGIN_PATH=%s${QT_PLUGIN_PATH:+:${QT_PLUGIN_PATH}}\n' \
    "$dolphin_plugins" > "$dolphin_environment"
fi

# The tray's autostart entry, with Exec= resolved the way the systemd XDG
# autostart generator needs for ~/.local/bin. See the script's own comments.
python3 "$repo/scripts/install-tray-autostart.py"

systemctl --user daemon-reload
systemctl --user enable cirroved.service
# restart, not `enable --now`: --now does nothing to an already-running daemon,
# so a second developer install would leave the previous binary serving the
# mount and report success. Every install must put the binary it just built in
# front of the user. The unit unmounts on stop and remounts on start; the state
# directory is retained; the restarted daemon may migrate its contents.
systemctl --user restart cirroved.service

# Replace a running tray with the one just installed, and reload Files so it
# picks up the extension.
pkill -x cirrove-tray 2>/dev/null || true
sleep 1
(setsid nohup "$bin/cirrove-tray" >/dev/null 2>&1 &)
# nautilus-python must find the distribution's Python, not a version manager.
env PATH=/usr/bin:/bin nautilus -q 2>/dev/null || true

# Wait for the mount to be served again before reporting, so the line below is
# the truth and not a hope.
for _ in $(seq 40); do
  "$bin/cirrove" status >/dev/null 2>&1 && break
  sleep 1
done

echo
echo "installed from $(cd "$repo" && git rev-parse --short HEAD):"
systemctl --user show cirroved.service -p FragmentPath -p ExecStart -p ActiveState | sed 's/^/  /'
echo "  tray: $(pgrep -x cirrove-tray >/dev/null && echo running || echo 'not running')"
echo "  Files, Nemo and Thunar extensions installed under $data_home. Reopen Nemo or Thunar after finishing file operations."
echo "  optional Yazi setup: $lib/cirrove-yazi-plugin enable"
if [[ -f $dolphin_plugins/kf6/kfileitemaction/cirrovefileitemaction.so ]]; then
  echo "  Dolphin plugins: $dolphin_plugins (available after the next login)"
fi
echo "The installer retained account state; the running daemon may update its index, cache and journal."
