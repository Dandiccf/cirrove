#!/usr/bin/env python3
"""Render authentic HiDPI UI screenshots for cirrove.org and README.md.

Every image is rendered by the real graphical/terminal toolkit (GTK4/libadwaita,
Folio 4.6, Yazi inside Foot, and Quickshell) inside an isolated headless Wayland
compositor and synthetic filesystem namespace — never reading or touching any
real user home directory, keyring, Wayland display or mounted cloud drive.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import socketserver
import subprocess
import sys
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = ROOT / "site" / "assets" / "screenshots"


class SyntheticControlHandler(socketserver.StreamRequestHandler):
    """Speak Cirrove's read-only control socket protocol for Folio and Yazi."""

    def handle(self) -> None:
        raw_line = self.rfile.readline(65536)
        if not raw_line:
            return
        verb, _, rest = raw_line.decode("utf-8", errors="replace").strip().partition(" ")
        body = json.loads(rest) if rest else {}
        server: SyntheticControlServer = self.server  # type: ignore[assignment]
        if verb == "capabilities":
            reply: dict[str, object] = {
                "capabilities": {
                    "paths-cached-selected": 1,
                    "item-web-url": 1,
                    "item-sharing": 1,
                    "create-share-link": 1,
                }
            }
        elif verb == "status":
            reply = {"protocol_version": 1, "accounts": server.accounts}
        elif verb == "paths-cached-selected":
            states = []
            for rel in body.get("paths", []):
                meta = server.file_states.get(
                    rel,
                    {
                        "kind": "file",
                        "item": f"id-{rel}",
                        "can_pin": True,
                        "pinned": None,
                        "resident": 0,
                        "size": 65536,
                    },
                )
                states.append({"path": rel, **meta})
            reply = {"states": states}
        elif verb == "item-web-url":
            reply = {"url": "https://northwind.sharepoint.com/sites/lab"}
        elif verb == "item-sharing":
            reply = {
                "item_name": "who-ran-rm-rf-on-friday.pdf",
                "url": "https://northwind.sharepoint.com/sites/lab",
            }
        else:
            reply = {"accepted": True}
        try:
            self.wfile.write(json.dumps(reply).encode("utf-8") + b"\n")
        except BrokenPipeError:
            pass


class SyntheticControlServer(socketserver.ThreadingUnixStreamServer):
    def __init__(self, socket_path: Path, cloud_dir: Path) -> None:
        socket_path.parent.mkdir(parents=True, exist_ok=True)
        if socket_path.exists():
            socket_path.unlink()
        northwind = str(cloud_dir / "Northwind-Lab")
        alpine = str(cloud_dir / "Alpine-Studio")
        orchard = str(cloud_dir / "Orchard-iCloud")
        homelab = str(cloud_dir / "Homelab-Attic")
        observatory = str(cloud_dir / "Observatory-Logs")
        coldvault = str(cloud_dir / "Cold-Vault")
        self.accounts = [
            {
                "account_id": "00000000-0000-4000-8000-000000000101",
                "label": "Northwind-Lab",
                "provider": "onedrive",
                "drive_id": "drive-northwind",
                "root_id": "root",
                "mount_path": northwind,
                "mounted": True,
                "enabled": True,
                "recovery_only": False,
                "state": "ready",
                "indexed_items": 14820,
            },
            {
                "account_id": "00000000-0000-4000-8000-000000000102",
                "label": "Alpine-Studio",
                "provider": "googledrive",
                "drive_id": "drive-alpine",
                "root_id": "drive-alpine",
                "mount_path": alpine,
                "mounted": True,
                "enabled": True,
                "recovery_only": False,
                "state": "ready",
                "indexed_items": 6240,
            },
            {
                "account_id": "00000000-0000-4000-8000-000000000106",
                "label": "Orchard-iCloud",
                "provider": "icloud",
                "drive_id": "drive",
                "root_id": "FOLDER::com.apple.CloudDocs::root",
                "mount_path": orchard,
                "mounted": True,
                "enabled": True,
                "recovery_only": False,
                "state": "ready",
                "indexed_items": 14820,
            },
            {
                "account_id": "00000000-0000-4000-8000-000000000103",
                "label": "Homelab-Attic",
                "provider": "nextcloud",
                "drive_id": "ada",
                "root_id": "root",
                "mount_path": homelab,
                "mounted": True,
                "enabled": True,
                "recovery_only": False,
                "state": "ready",
                "indexed_items": 9110,
            },
            {
                "account_id": "00000000-0000-4000-8000-000000000104",
                "label": "Observatory-Logs",
                "provider": "ext.cirrove.webdav",
                "drive_id": "collection-observatory",
                "root_id": "d:",
                "mount_path": observatory,
                "mounted": True,
                "enabled": True,
                "recovery_only": False,
                "state": "ready",
                "jobs": [{"state": "running", "files_done": 18, "bytes_done": 88080384}],
                "indexed_items": 31400,
            },
            {
                "account_id": "00000000-0000-4000-8000-000000000105",
                "label": "Cold-Vault",
                "provider": "ext.cirrove.s3",
                "drive_id": "offsite-cold-vault",
                "root_id": "d:",
                "mount_path": coldvault,
                "mounted": True,
                "enabled": True,
                "recovery_only": False,
                "state": "ready",
                "indexed_items": 12530,
            },
        ]
        self.file_states: dict[str, dict[str, object]] = {
            "Expeditions": {
                "kind": "folder",
                "item": "dir-exp",
                "can_pin": True,
                "pinned": "direct",
                "resident": 0,
                "size": 0,
            },
            "Postmortems": {
                "kind": "folder",
                "item": "dir-pm",
                "can_pin": True,
                "pinned": None,
                "resident": 0,
                "size": 0,
            },
            "Runbooks": {
                "kind": "folder",
                "item": "dir-rb",
                "can_pin": True,
                "pinned": "direct",
                "resident": 0,
                "size": 0,
            },
            "why-full-disk-sync-ate-my-nvme.md": {
                "kind": "file",
                "item": "f-nvme",
                "can_pin": True,
                "pinned": "direct",
                "resident": 18432,
                "size": 18432,
            },
            "final-architecture-v7-REAL-FINAL.pdf": {
                "kind": "file",
                "item": "f-arch",
                "can_pin": True,
                "pinned": "direct",
                "resident": 2457600,
                "size": 2457600,
            },
            "definitely-not-a-weekend-rewrite.rs": {
                "kind": "file",
                "item": "f-rust",
                "can_pin": True,
                "pinned": "inherited",
                "resident": 16384,
                "size": 49152,
            },
            "it-was-dns-again-postmortem.md": {
                "kind": "file",
                "item": "f-dns",
                "can_pin": True,
                "pinned": "direct",
                "resident": 12288,
                "size": 12288,
            },
            "meeting-that-could-have-been-an-etag.txt": {
                "kind": "file",
                "item": "f-etag",
                "can_pin": True,
                "pinned": None,
                "resident": 0,
                "size": 4096,
            },
            "budget-2027-post-mechanical-keyboard.ods": {
                "kind": "file",
                "item": "f-kbd",
                "can_pin": True,
                "pinned": None,
                "resident": 0,
                "size": 81920,
            },
            "cat-walked-across-thinkpad-incident.png": {
                "kind": "file",
                "item": "f-cat",
                "can_pin": True,
                "pinned": None,
                "resident": 0,
                "size": 1420000,
            },
        }
        super().__init__(str(socket_path), SyntheticControlHandler)


def populate_synthetic_home(home: Path) -> Path:
    """Create humorous, clearly synthetic cloud directories and tool configs."""
    cloud = home / "Cloud"
    for name in (
        "Northwind-Lab",
        "Alpine-Studio",
        "Orchard-iCloud",
        "Homelab-Attic",
        "Observatory-Logs",
        "Cold-Vault",
    ):
        (cloud / name).mkdir(parents=True, exist_ok=True)

    nw = cloud / "Northwind-Lab"
    for folder in ("Expeditions", "Postmortems", "Runbooks"):
        (nw / folder).mkdir(exist_ok=True)

    (nw / "why-full-disk-sync-ate-my-nvme.md").write_text(
        """# Why Full-Disk Sync Ate My NVMe

- Team cloud: **1.84 TiB** sensor logs
- Free SSD:   **11.2 GiB** (+ 3 `target/`)
- Files I actually needed today: **2**

## Life with Cirrove

1. Mounted 6 drives (`0 B` mirrored).
2. Pinned `Runbooks/` for flight mode.
3. Edited offline — ETag checks saved
   `final-architecture-v7` from a race.

> Stream the haystack. Pin the needle.
""",
        encoding="utf-8",
    )
    (nw / "final-architecture-v7-REAL-FINAL.pdf").write_bytes(b"%PDF-1.7\n" + b"0" * 48_000)
    (nw / "definitely-not-a-weekend-rewrite.rs").write_text(
        "fn main() {\n    // Narrator: it took four weekends, two RFCs, and a FUSE harness.\n}\n",
        encoding="utf-8",
    )
    (nw / "it-was-dns-again-postmortem.md").write_text(
        "# Incident #404\n\nRoot cause: it was DNS. Again.\n",
        encoding="utf-8",
    )
    (nw / "meeting-that-could-have-been-an-etag.txt").write_text(
        "If-Match: \"v42\" -> 304 Not Modified. Saved 45 minutes.\n",
        encoding="utf-8",
    )
    (nw / "budget-2027-post-mechanical-keyboard.ods").write_bytes(b"PK\x03\x04" + b"x" * 24_000)
    subprocess.run(
        [
            "magick",
            "-size",
            "320x200",
            "gradient:#1e293b-#0f172a",
            str(nw / "cat-walked-across-thinkpad-incident.png"),
        ],
        check=True,
    )

    # Install Cirrove's Yazi plugin + clean dark Foot terminal config.
    yazi_cfg = home / ".config" / "yazi"
    yazi_plugin = yazi_cfg / "plugins" / "cirrove.yazi"
    yazi_plugin.mkdir(parents=True, exist_ok=True)
    for item in ("main.lua", "helper.py"):
        shutil.copy2(ROOT / "packaging" / "yazi" / "cirrove.yazi" / item, yazi_plugin / item)

    control_sock = home / ".runtime" / "cirrove" / "control.sock"
    (yazi_cfg / "init.lua").write_text(
        f'require("cirrove"):setup({{ socket = {json.dumps(str(control_sock))} }})\n',
        encoding="utf-8",
    )
    (yazi_cfg / "yazi.toml").write_text(
        """[mgr]
ratio = [1, 3, 3]
sort_by = "natural"
sort_dir_first = true
linemode = "cirrove"
show_hidden = false
""",
        encoding="utf-8",
    )

    foot_cfg = home / ".config" / "foot"
    foot_cfg.mkdir(parents=True, exist_ok=True)
    (foot_cfg / "foot.ini").write_text(
        """[main]
font=JetBrainsMono Nerd Font:size=11.5,monospace:size=11.5
pad=18x16 center
dpi-aware=no

[colors]
background=0e1525
foreground=e2e8f0
regular0=162033
regular1=f87171
regular2=34d399
regular3=fbbf24
regular4=60a5fa
regular5=c084fc
regular6=38bdf8
regular7=cbd5e1
bright0=475569
bright1=fca5a5
bright2=6ee7b7
bright3=fde68a
bright4=93c5fd
bright5=d8b4fe
bright6=7dd3fc
bright7=f8fafc
""",
        encoding="utf-8",
    )
    return nw


def find_first_window_rect(sway_sock: Path, env: dict[str, str]) -> tuple[int, int, int, int] | None:
    res = subprocess.run(
        ["swaymsg", "-s", str(sway_sock), "-t", "get_tree"],
        env=env,
        capture_output=True,
        text=True,
        timeout=5,
    )
    if res.returncode != 0:
        return None

    def walk(node: dict[str, object]) -> tuple[int, int, int, int] | None:
        if node.get("pid") and node.get("visible"):
            rect = node.get("rect")
            if isinstance(rect, dict):
                w = int(rect.get("width", 0))
                h = int(rect.get("height", 0))
                if w > 100 and h > 100:
                    return (
                        int(rect.get("x", 0)),
                        int(rect.get("y", 0)),
                        w,
                        h,
                    )
        for key in ("floating_nodes", "nodes"):
            children = node.get(key)
            if isinstance(children, list):
                for child in children:
                    if isinstance(child, dict):
                        found = walk(child)
                        if found:
                            return found
        return None

    return walk(json.loads(res.stdout))


def round_corners(src: Path, dst: Path, radius: int = 24) -> None:
    probe = subprocess.run(
        ["magick", "identify", "-format", "%w %h", str(src)],
        check=True,
        capture_output=True,
        text=True,
    )
    w_str, h_str = probe.stdout.strip().split()
    w, h = int(w_str), int(h_str)
    subprocess.run(
        [
            "magick",
            str(src),
            "-alpha",
            "set",
            "(",
            "-size",
            f"{w}x{h}",
            "xc:none",
            "-fill",
            "white",
            "-draw",
            f"roundrectangle 0,0,{w - 1},{h - 1},{radius},{radius}",
            ")",
            "-compose",
            "DstIn",
            "-composite",
            str(dst),
        ],
        check=True,
    )


def make_studio_backdrop(path: Path, width: int = 1600, height: int = 1040) -> None:
    """Create a dark-slate + cyan/emerald studio canvas matching Cirrove's design."""
    subprocess.run(
        [
            "magick",
            "-size",
            f"{width}x{height}",
            "gradient:#10192b-#090e18",
            "(",
            "-size",
            f"{width}x{height}",
            "radial-gradient:rgba(56,189,248,0.18)-rgba(56,189,248,0.0)",
            "-geometry",
            f"+{-width // 4}+{-height // 4}",
            ")",
            "-compose",
            "Screen",
            "-composite",
            "(",
            "-size",
            f"{width}x{height}",
            "radial-gradient:rgba(52,211,153,0.13)-rgba(52,211,153,0.0)",
            "-geometry",
            f"+{width // 3}+{height // 3}",
            ")",
            "-compose",
            "Screen",
            "-composite",
            str(path),
        ],
        check=True,
    )


def frame_window(
    raw_png: Path,
    backdrop: Path,
    out_png: Path,
    max_w: int = 1440,
    max_h: int = 910,
    needs_rounding: bool = False,
) -> None:
    work_src = raw_png
    if needs_rounding:
        rounded = raw_png.with_name(raw_png.stem + "-rounded.png")
        round_corners(raw_png, rounded, radius=24)
        work_src = rounded

    subprocess.run(
        [
            "magick",
            str(backdrop),
            "(",
            str(work_src),
            "-resize",
            f"{max_w}x{max_h}>",
            "(",
            "+clone",
            "-background",
            "#020610",
            "-shadow",
            "68x26+0+18",
            ")",
            "+swap",
            "-background",
            "none",
            "-layers",
            "merge",
            "+repage",
            ")",
            "-gravity",
            "center",
            "-compose",
            "Over",
            "-composite",
            "-strip",
            "-depth",
            "8",
            "-define",
            "png:compression-level=9",
            str(out_png),
        ],
        check=True,
    )


def render_og_card(gtk_overview_raw: Path, out_png: Path) -> None:
    """Composite a 1200x630 OpenGraph / social preview card with real GTK4 UI."""
    tmp_bg = gtk_overview_raw.with_name("og-bg.png")
    overlay_svg = gtk_overview_raw.with_name("og-copy.svg")
    overlay_png = gtk_overview_raw.with_name("og-copy.png")
    logo_png = gtk_overview_raw.with_name("og-logo.png")
    make_studio_backdrop(tmp_bg, width=1200, height=630)
    subprocess.run(
        [
            "rsvg-convert",
            "-w",
            "64",
            "-h",
            "64",
            str(ROOT / "site" / "assets" / "cirrove.svg"),
            "-o",
            str(logo_png),
        ],
        check=True,
    )
    overlay_svg.write_text(
        """<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630" viewBox="0 0 1200 630">
  <style>
    .eyebrow { font: 800 14px Inter, system-ui, sans-serif; letter-spacing: 2px; fill: #5da9ff; }
    .h1 { font: 800 46px Inter, system-ui, sans-serif; fill: #f8fafc; }
    .h2 { font: 800 46px Inter, system-ui, sans-serif; fill: #38bdf8; }
    .sub { font: 500 20px Inter, system-ui, sans-serif; fill: #94a3b8; }
    .ok { font: 600 17px Inter, system-ui, sans-serif; fill: #34d399; }
    .pill-bg { fill: rgba(77, 163, 255, 0.14); stroke: rgba(93, 169, 255, 0.35); stroke-width: 1.5; }
    .pill-txt { font: 700 14px Inter, system-ui, sans-serif; fill: #dbeafe; }
  </style>
  <text x="142" y="92" class="h1" style="font-size:30px">Cirrove</text>
  <rect x="262" y="68" width="66" height="30" rx="15" class="pill-bg"/>
  <text x="275" y="88" class="pill-txt">v0.9.3</text>
  <text x="64" y="172" class="eyebrow">OPEN-SOURCE LINUX CLOUD FILESYSTEM</text>
  <text x="64" y="232" class="h1">Your clouds.</text>
  <text x="64" y="288" class="h2">One Linux folder.</text>
  <text x="64" y="346" class="sub">OneDrive · Google Drive · Dropbox</text>
  <text x="64" y="376" class="sub">Nextcloud · iCloud · S3 · WebDAV</text>
  <text x="64" y="438" class="ok">✓ On-demand FUSE + local SQLite index</text>
  <text x="64" y="470" class="ok">✓ GTK4, Folio 4.6, Dolphin, Files &amp; Yazi</text>
  <text x="64" y="502" class="ok">✓ Zero relay servers · Rust · Apache-2.0</text>
  <text x="64" y="566" class="sub" style="font-size:17px; fill:#64748b">cirrove.org · github.com/Dandiccf/cirrove</text>
</svg>""",
        encoding="utf-8",
    )
    subprocess.run(
        ["rsvg-convert", "-w", "1200", "-h", "630", str(overlay_svg), "-o", str(overlay_png)],
        check=True,
    )
    subprocess.run(
        [
            "magick",
            str(tmp_bg),
            str(logo_png),
            "-gravity",
            "NorthWest",
            "-geometry",
            "+64+52",
            "-compose",
            "Over",
            "-composite",
            str(overlay_png),
            "-gravity",
            "NorthWest",
            "-geometry",
            "+0+0",
            "-compose",
            "Over",
            "-composite",
            "(",
            str(gtk_overview_raw),
            "-resize",
            "590x540>",
            "(",
            "+clone",
            "-background",
            "#020610",
            "-shadow",
            "68x24+0+16",
            ")",
            "+swap",
            "-background",
            "none",
            "-layers",
            "merge",
            "+repage",
            ")",
            "-gravity",
            "East",
            "-geometry",
            "+28+6",
            "-compose",
            "Over",
            "-composite",
            "-strip",
            "-depth",
            "8",
            "-define",
            "png:compression-level=9",
            str(out_png),
        ],
        check=True,
    )


def run_inside_isolated_home(args: argparse.Namespace) -> int:
    work_base = Path("/var/tmp")
    with tempfile.TemporaryDirectory(dir=work_base, prefix="cirrove-screenshots-run-") as raw_tmp:
        work = Path(raw_tmp)
        ada_home = work / "ada-home"
        ada_home.mkdir(mode=0o700)
        out_dir = Path(args.out_dir).resolve()
        out_dir.mkdir(parents=True, exist_ok=True)
        target_dir = Path(
            os.environ.get("CARGO_TARGET_DIR", "/var/tmp/cirrove-screenshots-target")
        ).resolve()
        target_dir.mkdir(parents=True, exist_ok=True)
        cargo_tmp = work / "cargo-tmp"
        cargo_tmp.mkdir(mode=0o700)

        # Build the showcase binary once before entering the isolated display/home.
        build_env = dict(
            os.environ,
            CARGO_TARGET_DIR=str(target_dir),
            TMPDIR=str(cargo_tmp),
        )
        print("==> Building cirrove-desktop render_showcase example…", flush=True)
        subprocess.run(
            [
                "cargo",
                "build",
                "-p",
                "cirrove-desktop",
                "--example",
                "render_showcase",
                "--locked",
            ],
            cwd=ROOT,
            env=build_env,
            check=True,
        )
        showcase_bin = target_dir / "debug" / "examples" / "render_showcase"

        # Re-exec inside Bubblewrap with /home/ada mounted on disk-backed /var/tmp
        # so live /home/<user> is completely invisible and every UI displays /home/ada!
        if not args.in_namespace and shutil.which("bwrap"):
            probe = subprocess.run(
                ["bwrap", "--ro-bind", "/", "/", "/usr/bin/true"],
                capture_output=True,
            )
            if probe.returncode == 0:
                print("==> Entering isolated /home/ada mount namespace via bwrap…", flush=True)
                repo_bind = work / "repo"
                repo_bind.mkdir(mode=0o755)
                staged_bin = work / "render_showcase"
                shutil.copy2(showcase_bin, staged_bin)
                staged_out = work / "out"
                staged_out.mkdir(mode=0o755)
                cmd = [
                    "bwrap",
                    "--dev-bind",
                    "/",
                    "/",
                    "--perms",
                    "0755",
                    "--tmpfs",
                    "/home",
                    "--bind",
                    str(ada_home),
                    "/home/ada",
                    "--ro-bind",
                    str(ROOT),
                    str(repo_bind),
                    "--setenv",
                    "HOME",
                    "/home/ada",
                    "--setenv",
                    "USER",
                    "ada",
                    "--setenv",
                    "LOGNAME",
                    "ada",
                    "--setenv",
                    "PATH",
                    "/usr/local/bin:/usr/bin:/bin",
                    "--unshare-ipc",
                    "/usr/bin/python3",
                    str(repo_bind / "scripts" / "render-screenshots.py"),
                    "--in-namespace",
                    "--work-dir",
                    str(work),
                    "--showcase-bin",
                    str(staged_bin),
                    "--out-dir",
                    str(staged_out),
                ]
                rc = subprocess.run(cmd, check=False).returncode
                if rc == 0:
                    for png in sorted(staged_out.glob("*.png")):
                        shutil.copy2(png, out_dir / png.name)
                return rc

        return render_all_scenes(
            work=work,
            home=Path("/home/ada") if args.in_namespace else ada_home,
            showcase_bin=showcase_bin,
            out_dir=out_dir,
        )


def render_all_scenes(
    work: Path,
    home: Path,
    showcase_bin: Path,
    out_dir: Path,
) -> int:
    runtime_dir = home / ".runtime"
    runtime_dir.mkdir(parents=True, mode=0o700, exist_ok=True)
    raw_dir = work / "raw"
    raw_dir.mkdir(parents=True, exist_ok=True)

    northwind_dir = populate_synthetic_home(home)
    control_sock = runtime_dir / "cirrove" / "control.sock"
    control_server = SyntheticControlServer(control_sock, home / "Cloud")
    server_thread = threading.Thread(
        target=control_server.serve_forever,
        kwargs={"poll_interval": 0.01},
        daemon=True,
    )
    server_thread.start()

    # Install Folio plugin via Cirrove's real installer with strict 0700/0600 permissions.
    shutil.rmtree(home / ".local" / "share" / "folio", ignore_errors=True)
    (home / ".local").mkdir(mode=0o700, exist_ok=True)
    (home / ".local" / "share").mkdir(mode=0o700, exist_ok=True)
    subprocess.run(
        [
            "/usr/bin/python3",
            str(ROOT / "scripts" / "install-folio.py"),
            "--data-home",
            str(home / ".local" / "share"),
            "--socket",
            str(control_sock),
        ],
        env={"HOME": str(home), "XDG_DATA_HOME": str(home / ".local" / "share")},
        check=True,
    )
    # Inside an unprivileged bwrap user namespace, /usr/bin/python3 is mapped to
    # nobody (65534); invoke the 0700 shebang script directly so Folio's owner
    # check accepts it inside the sandbox.
    folio_manifest_path = (
        home / ".local" / "share" / "folio" / "plugins" / "cirrove" / "manifest.json"
    )
    folio_manifest = json.loads(folio_manifest_path.read_text(encoding="utf-8"))
    for hook in (
        folio_manifest["poll"],
        folio_manifest["details"],
        *folio_manifest["actions"],
    ):
        cmd = hook["command"]
        if cmd[:3] == ["/usr/bin/python3", "-B", "./cirrove-folio.py"]:
            hook["command"] = ["./cirrove-folio.py", *cmd[3:]]
    folio_manifest_path.write_text(json.dumps(folio_manifest), encoding="utf-8")
    folio_manifest_path.chmod(0o600)

    sway_cfg = work / "sway.conf"
    sway_cfg.write_text(
        """output HEADLESS-1 resolution 2880x2200 scale 2
output HEADLESS-1 bg #0b101a solid_color
for_window [all] floating enable
default_border none
default_floating_border none
titlebar_border_thickness 0
gaps inner 0
gaps outer 0
""",
        encoding="utf-8",
    )

    base_env = {
        "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        "HOME": str(home),
        "USER": "ada",
        "LOGNAME": "ada",
        "LANG": "en_US.UTF-8",
        "LC_ALL": "en_US.UTF-8",
        "XDG_RUNTIME_DIR": str(runtime_dir),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_DATA_HOME": str(home / ".local" / "share"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "TMPDIR": str(work),
        "WLR_BACKENDS": "headless",
        "WLR_LIBINPUT_NO_DEVICES": "1",
        "WLR_RENDERER": "pixman",
        "GSK_RENDERER": "cairo",
        "NO_AT_BRIDGE": "1",
    }

    sway_proc = subprocess.Popen(
        ["sway", "-c", str(sway_cfg)],
        env=base_env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        wayland_sock = None
        sway_sock = None
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            w_candidates = sorted(runtime_dir.glob("wayland-*"))
            w_candidates = [p for p in w_candidates if not p.name.endswith(".lock")]
            s_candidates = sorted(runtime_dir.glob("sway-ipc.*.sock"))
            if w_candidates and s_candidates:
                wayland_sock = w_candidates[0].name
                sway_sock = s_candidates[0]
                break
            time.sleep(0.05)
        if not wayland_sock or not sway_sock:
            raise RuntimeError("headless sway failed to create wayland/ipc sockets")

        gui_env = dict(
            base_env,
            WAYLAND_DISPLAY=wayland_sock,
            SWAYSOCK=str(sway_sock),
            GDK_BACKEND="wayland",
            QT_QPA_PLATFORM="wayland",
            FOLIO_PLUGINS_PATH=str(home / ".local" / "share" / "folio" / "plugins"),
        )
        # Ensure output scale=2 is applied synchronously before launching apps.
        subprocess.run(
            [
                "swaymsg",
                "-s",
                str(sway_sock),
                "output HEADLESS-1 resolution 2880x2200 scale 2",
            ],
            env=gui_env,
            check=True,
            stdout=subprocess.DEVNULL,
        )

        print("==> Rendering 4 authentic GTK4 / Libadwaita scenes…", flush=True)
        subprocess.run(
            [
                str(showcase_bin),
                "--out-dir",
                str(raw_dir),
                "--display-version",
                "0.9.3",
            ],
            env=gui_env,
            check=True,
        )

        print("==> Rendering authentic Folio 4.6 window with Cirrove sidebar…", flush=True)
        folio_proc = subprocess.Popen(
            ["folio", str(northwind_dir)],
            env=gui_env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            rect = None
            deadline = time.monotonic() + 10.0
            while time.monotonic() < deadline:
                rect = find_first_window_rect(sway_sock, gui_env)
                if rect:
                    break
                time.sleep(0.1)
            if not rect:
                raise RuntimeError("Folio window did not appear on headless Wayland")
            subprocess.run(
                [
                    "swaymsg",
                    "-s",
                    str(sway_sock),
                    "floating enable; resize set width 1140 px height 700 px; move position center; focus floating",
                ],
                env=gui_env,
                check=True,
                stdout=subprocess.DEVNULL,
            )
            # Allow Folio's plugin poller and directory icons to settle, then select
            # the pinned Markdown note so Folio's right pane shows Cirrove availability!
            time.sleep(2.0)
            if shutil.which("wtype"):
                subprocess.run(
                    ["wtype", "-k", "End"],
                    env=gui_env,
                    check=False,
                )
            time.sleep(1.5)
            rect = find_first_window_rect(sway_sock, gui_env)
            if not rect:
                raise RuntimeError("Folio window disappeared before capture")
            x, y, w, h = rect
            subprocess.run(
                ["grim", "-g", f"{x},{y} {w}x{h}", str(raw_dir / "raw-folio.png")],
                env=gui_env,
                check=True,
            )
        finally:
            folio_proc.terminate()
            try:
                folio_proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                folio_proc.kill()
                folio_proc.wait()
        time.sleep(0.3)

        print("==> Rendering authentic Yazi + Foot terminal with cirrove.yazi…", flush=True)
        yazi_target = northwind_dir / "why-full-disk-sync-ate-my-nvme.md"
        foot_proc = subprocess.Popen(
            [
                "foot",
                "--title=Yazi — ~/Cloud/Northwind-Lab",
                "yazi",
                str(yazi_target),
            ],
            env=gui_env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            rect = None
            deadline = time.monotonic() + 10.0
            while time.monotonic() < deadline:
                rect = find_first_window_rect(sway_sock, gui_env)
                if rect:
                    break
                time.sleep(0.1)
            if not rect:
                raise RuntimeError("Foot/Yazi window did not appear on headless Wayland")
            subprocess.run(
                [
                    "swaymsg",
                    "-s",
                    str(sway_sock),
                    "floating enable; resize set width 1220 px height 700 px; move position center",
                ],
                env=gui_env,
                check=True,
                stdout=subprocess.DEVNULL,
            )
            # Wait for cirrove.yazi helper.py poll-dir + markdown preview pane.
            time.sleep(2.4)
            rect = find_first_window_rect(sway_sock, gui_env)
            if not rect:
                raise RuntimeError("Foot/Yazi window disappeared before capture")
            x, y, w, h = rect
            subprocess.run(
                ["grim", "-g", f"{x},{y} {w}x{h}", str(raw_dir / "raw-yazi.png")],
                env=gui_env,
                check=True,
            )
        finally:
            foot_proc.terminate()
            try:
                foot_proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                foot_proc.kill()
                foot_proc.wait()

        print("==> Framing @2x studio gallery assets & OpenGraph social card…", flush=True)
        backdrop = raw_dir / "studio-backdrop.png"
        make_studio_backdrop(backdrop, width=1600, height=1040)

        frame_window(
            raw_dir / "raw-gtk4-drives-overview.png",
            backdrop,
            out_dir / "gtk4-drives-overview.png",
            max_w=1380,
            max_h=920,
            needs_rounding=False,
        )
        frame_window(
            raw_dir / "raw-gtk4-conflict-recovery.png",
            backdrop,
            out_dir / "gtk4-conflict-recovery.png",
            max_w=1380,
            max_h=930,
            needs_rounding=False,
        )
        frame_window(
            raw_dir / "raw-gtk4-plugin-wizard.png",
            backdrop,
            out_dir / "gtk4-plugin-wizard.png",
            max_w=1380,
            max_h=920,
            needs_rounding=False,
        )
        frame_window(
            raw_dir / "raw-gtk4-manage-sharing.png",
            backdrop,
            out_dir / "gtk4-manage-sharing.png",
            max_w=1260,
            max_h=910,
            needs_rounding=False,
        )
        frame_window(
            raw_dir / "raw-folio.png",
            backdrop,
            out_dir / "folio-omarchy-files.png",
            max_w=1460,
            max_h=910,
            needs_rounding=True,
        )
        frame_window(
            raw_dir / "raw-yazi.png",
            backdrop,
            out_dir / "yazi-terminal-cloud.png",
            max_w=1460,
            max_h=910,
            needs_rounding=True,
        )

        # Copy and optimize the authentic Quickshell Omarchy bar panel preview
        # at matching 1600x1040 framing so all gallery tabs share one aspect ratio.
        omarchy_src = (
            ROOT / "packaging" / "omarchy" / "io.github.dandiccf.cirrove" / "preview.png"
        )
        subprocess.run(
            [
                "magick",
                str(omarchy_src),
                "-resize",
                "1600x1040^",
                "-gravity",
                "North",
                "-extent",
                "1600x1040",
                "-strip",
                "-depth",
                "8",
                "-define",
                "png:compression-level=9",
                str(out_dir / "omarchy-bar-panel.png"),
            ],
            check=True,
        )

        render_og_card(
            raw_dir / "raw-gtk4-drives-overview.png",
            out_dir / "og-preview.png",
        )

        print("==> Rendered screenshots:", flush=True)
        for png in sorted(out_dir.glob("*.png")):
            kb = png.stat().st_size / 1024.0
            print(f"    {png.name:32s} {kb:7.1f} KiB", flush=True)
        return 0
    finally:
        control_server.shutdown()
        control_server.server_close()
        sway_proc.terminate()
        try:
            sway_proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            sway_proc.kill()
            sway_proc.wait()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out-dir",
        default=str(DEFAULT_OUT),
        help="Output directory for rendered PNG screenshots",
    )
    parser.add_argument("--in-namespace", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--work-dir", default="", help=argparse.SUPPRESS)
    parser.add_argument("--showcase-bin", default="", help=argparse.SUPPRESS)
    args = parser.parse_args()

    if args.in_namespace:
        return render_all_scenes(
            work=Path(args.work_dir),
            home=Path("/home/ada"),
            showcase_bin=Path(args.showcase_bin),
            out_dir=Path(args.out_dir),
        )
    return run_inside_isolated_home(args)


if __name__ == "__main__":
    raise SystemExit(main())
