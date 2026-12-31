#!/usr/bin/python3
"""Refresh the standalone Marketplace payload and the packaged Folio manifest."""
import argparse
import json
from pathlib import Path
import runpy
import sys

sys.dont_write_bytecode = True
root = Path(__file__).resolve().parents[1]
plugin = root / "packaging/omarchy/io.github.dandiccf.cirrove"
manager = root / "scripts/install-folio.py"
folio = runpy.run_path(str(manager))
manifest = folio["manifest"]([], None, [], [])
files = {root / "packaging/folio/manifest.json": (json.dumps(manifest, indent=2, ensure_ascii=False) + "\n").encode(),
         plugin / "LICENSE": (root / "LICENSE").read_bytes(),
         plugin / "folio_manager.py": manager.read_bytes()}
files.update({plugin / "folio" / name: source.read_bytes() for name, source in folio["ASSETS"].items()})
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--check", action="store_true")
if parser.parse_args().check:
    for path, data in files.items():
        if not path.is_file() or path.read_bytes() != data:
            sys.exit(f"Stale {path.relative_to(root)}. Run python3 scripts/sync-omarchy-assets.py")
else:
    for path, data in files.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
