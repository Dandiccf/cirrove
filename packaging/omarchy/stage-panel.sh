#!/usr/bin/env bash
# Stage the same text-only bundle in each desktop package.
set -euo pipefail
src="packaging/omarchy/${2:?plugin ID required}"
dest="${1:?package root required}/usr/share/cirrove/omarchy/$2"
install -Dm755 packaging/omarchy/cirrove-omarchy-panel -t "$1/usr/lib/cirrove/"
install -Dm644 "$src"/{manifest.json,*.qml,*.js,*.svg,*.py,README.md,LICENSE} -t "$dest/"
install -Dm644 "$src"/i18n/*.json -t "$dest/i18n/"
install -Dm644 "$src"/folio/{*.py,*.svg} -t "$dest/folio/"
install -Dm644 "$src"/folio/i18n/*.json -t "$dest/folio/i18n/"
