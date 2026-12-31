#!/usr/bin/env bash
# Run in CI's disposable package installations, never against a user's Yazi config.
set -euo pipefail

installer=/usr/lib/cirrove/cirrove-yazi-plugin
source_dir=/usr/share/cirrove/yazi/cirrove.yazi
folio=/usr/share/folio/plugins/cirrove
extensions=(/usr/share/{nautilus,nemo,thunarx}-python/extensions/cirrove.py)

expect_mode() {
  if [[ ! -f $1 || -L $1 || $(stat -c '%u:%g:%a' "$1") != "0:0:$2" ]]; then
    echo "$1 must be a root-owned file with mode $2" >&2
    exit 1
  fi
}

expect_absent() {
  for file in "$@"; do
    if [[ -e $file || -L $file ]]; then
      echo "unexpected file: $file" >&2
      exit 1
    fi
  done
}

case "$1" in
  removed)
    expect_absent "$folio" "$installer" "$source_dir/main.lua" "$source_dir/helper.py" "${extensions[@]}"
    for extension in "${extensions[@]}"; do
      expect_absent "${extension%/*}"/__pycache__/cirrove.*.pyc
    done
    exit 0
    ;;
  core)
    expect_absent "$folio" "${extensions[@]}"
    ;;
  desktop)
    if command -v pacman >/dev/null; then
      expect_mode "$folio/cirrove-folio.py" 755
      for file in "$folio"/{manifest.json,cirrove_provider.py,cirrove.svg} \
                  "$folio"/i18n/{en,de,es,fr,pt-BR,ja,zh-CN}.json "$folio"/i18n/*.json; do
        expect_mode "$file" 644
      done
    else
      expect_absent /usr/share/folio
    fi
    for extension in "${extensions[@]}"; do
      expect_mode "$extension" 644
    done
    ;;
  *) exit 2 ;;
esac

expect_mode "$installer" 755
expect_mode "$source_dir/helper.py" 755
expect_mode "$source_dir/main.lua" 644

# Exercise default package source discovery and the opt-in copy in a private home.
config=$(mktemp -d)
"$installer" enable --config-dir "$config" >/dev/null
"$installer" status --config-dir "$config" | grep -F '"installed": true'
for file in main.lua helper.py; do
  cmp "$source_dir/$file" "$config/plugins/cirrove.yazi/$file"
done
"$installer" disable --config-dir "$config"
expect_absent "$config/plugins/cirrove.yazi"
rmdir "$config/plugins" "$config"
