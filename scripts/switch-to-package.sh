#!/usr/bin/env bash
# Move this user from a developer install to the installed packages.
#
# A developer install puts cirroved in ~/.local/bin, its unit in
# ~/.config/systemd/user and the tray's autostart entry in ~/.config/autostart.
# Each of those shadows the packaged file at the same name, so after
# `pacman -U` the packages are installed and nothing runs from them. This
# removes the three shadows and starts the packaged unit. Run it after the
# packages are installed, not before: that way there is no moment with nothing
# installed at all.
#
# Accounts, credentials and the journal under ~/.local/state/cirrove are not
# removed by this script. The preflight checks the source policy, service
# routes and the installed package's storage formats before stopping the
# developer service. The mount goes away while the service switches.
set -euo pipefail

for binary in cirroved cirrove cirrove-tray cirrove-desktop; do
  command -v "/usr/bin/$binary" >/dev/null \
    || { echo "/usr/bin/$binary is not installed; install the packages first (docs/distribution.md#arch)" >&2; exit 1; }
done
test -f /usr/lib/systemd/user/cirroved.service \
  || { echo "the packaged unit is not installed" >&2; exit 1; }

# Validate the actual package route before the first stop, removal or restart.
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
/usr/bin/python3 "$repo/scripts/install-preflight.py" --repo "$repo" --package-switch

user_unit="$HOME/.config/systemd/user/cirroved.service"
if [[ -f $user_unit ]]; then
  echo "stopping the developer unit and removing $user_unit"
  systemctl --user disable --now cirroved.service || true
  rm -f "$user_unit"
fi
for binary in cirroved cirrove cirrove-tray cirrove-desktop; do
  if [[ -e $HOME/.local/bin/$binary ]]; then
    echo "removing ~/.local/bin/$binary (the package provides /usr/bin/$binary)"
    rm -f "$HOME/.local/bin/$binary"
  fi
done
autostart="$HOME/.config/autostart/io.github.Dandiccf.Cirrove.Tray.desktop"
if [[ -f $autostart ]]; then
  echo "removing $autostart (the package provides the /etc/xdg/autostart entry)"
  rm -f "$autostart"
fi
reload_files=false
if [[ -f $HOME/.local/share/nautilus-python/extensions/cirrove.py ]]; then
  reload_files=true
fi

# File manager extensions
for loader in nautilus-python nemo-python thunarx-python; do
  ext="$HOME/.local/share/$loader/extensions"
  rm -f "$ext/cirrove.py"
  if [[ -d $ext/__pycache__ && ! -L $ext/__pycache__ ]]; then
    rm -f "$ext"/__pycache__/cirrove.*.pyc
  fi
done
# Leave enabled Yazi plugins and personal configuration alone.
lib="$HOME/.local/lib/cirrove"
rm -f "$lib/cirrove-yazi-plugin" "$lib/cirrove.yazi/helper.py" "$lib/cirrove.yazi/main.lua"
rmdir "$lib/cirrove.yazi" "$lib" 2>/dev/null || true

if $reload_files; then
  # nautilus-python must find the distribution's Python, not a version manager.
  env PATH=/usr/bin:/bin nautilus -q 2>/dev/null || true
fi
dolphin_action="$HOME/.local/lib/qt6/plugins/kf6/kfileitemaction/cirrovefileitemaction.so"
dolphin_overlay="$HOME/.local/lib/qt6/plugins/kf6/overlayicon/cirroveoverlayicon.so"
dolphin_environment="$HOME/.config/environment.d/60-cirrove-dolphin.conf"
for stale in "$dolphin_action" "$dolphin_overlay" "$dolphin_environment"; do
  if [[ -f $stale ]]; then
    echo "removing $stale (the Dolphin package provides the plugins under /usr)"
    rm -f "$stale"
  fi
done

# The rest of what a developer install writes into the home. These are not
# programs and nothing breaks loudly when they are left, which is why they were
# missed: a home icon simply shadows the packaged one, so the panel keeps
# drawing a version that is no longer installed, and the desktop entry and
# metainfo describe a build that is gone. scripts/test-install-scripts.py holds
# this list to whatever install-developer.sh writes.
id=io.github.Dandiccf.Cirrove
for stale in \
  "$HOME/.local/share/applications/$id.desktop" \
  "$HOME/.local/share/metainfo/$id.metainfo.xml"; do
  if [[ -e $stale ]]; then
    echo "removing $stale (the package provides the one under /usr/share)"
    rm -f "$stale"
  fi
done
icons="$HOME/.local/share/icons/hicolor"
shopt -s nullglob
stale_icons=("$icons"/scalable/apps/$id*.svg "$icons"/symbolic/apps/$id*.svg)
shopt -u nullglob
if (( ${#stale_icons[@]} )); then
  echo "removing ${#stale_icons[@]} icon(s) under $icons (the package provides them)"
  rm -f "${stale_icons[@]}"
fi
# Refresh even on a repeated switch after the icon files were already removed.
# User hicolor overlays usually lack index.theme, so -t is required; otherwise
# stale cache entries still win over /usr/share and render missing-image badges.
if [[ -d $icons ]]; then
  gtk-update-icon-cache -f -t "$icons" >/dev/null 2>&1 || true
fi
# Translations, the same reasoning as the icons: a home copy would shadow the
# packaged one and could be from a different build.
shopt -s nullglob
stale_catalogues=("$HOME/.local/share/locale"/*/LC_MESSAGES/cirrove.mo)
shopt -u nullglob
if (( ${#stale_catalogues[@]} )); then
  echo "removing ${#stale_catalogues[@]} translation catalogue(s) (the package provides them)"
  rm -f "${stale_catalogues[@]}"
fi
pkill -x cirrove-tray || true

systemctl --user daemon-reload
systemctl --user enable --now cirroved.service
echo "the packaged service is running:"
systemctl --user show cirroved.service -p FragmentPath -p ExecStart -p ActiveState | sed 's/^/  /'
# Start the tray the way the next login will, from the packaged entry.
(setsid nohup /usr/bin/cirrove-tray >/dev/null 2>&1 &)
echo "the tray is started from /usr/bin; at the next login the autostart entry does it"
