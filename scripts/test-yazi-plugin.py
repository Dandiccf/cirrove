#!/usr/bin/python3
"""Exercise the Yazi integration without a desktop, real account or running service."""

import json
import os
from pathlib import Path
import shutil
import socketserver
import subprocess
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[1]
PLUGIN = ROOT / "packaging/yazi/cirrove.yazi"
INSTALLER = PLUGIN.parent / "cirrove-yazi-plugin"
LUA = shutil.which("lua") or shutil.which("luajit")


class Sandbox(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="yazi-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.config = self.root / "config/yazi"
        self.config.mkdir(parents=True, mode=0o700)
        self.env = dict(HOME=tmp.name, XDG_CONFIG_HOME=str(self.config.parent),
                        XDG_RUNTIME_DIR=tmp.name, TMPDIR=tmp.name, PATH=tmp.name)


class Request(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline(65536)
        verb, _, args = line.decode().strip().partition(" ")
        body = json.loads(args) if args else None
        self.server.fixture.calls.append((verb, body, len(line)))
        reply = self.server.fixture.reply(verb, body)
        try:
            self.wfile.write(reply if isinstance(reply, bytes) else json.dumps(reply).encode())
        except BrokenPipeError:
            pass


def account(mount, provider="onedrive"):
    return dict(provider=provider, mounted=True, mount_path=str(mount), account_id=mount.name,
                label=mount.name, drive_id="drive", root_id="root", recovery_only=False, state="ready")


class Helper(Sandbox):
    def setUp(self):
        super().setUp()
        self.drive = self.root / "Work"
        self.drive.mkdir()
        self.mount = account(self.drive)
        self.accounts = [self.mount, account(self.root / "Home")]
        self.calls = []
        self.rows = {}
        self.overrides = {}
        self.address = str(self.root / "test.sock")
        server = socketserver.UnixStreamServer(self.address, Request)
        server.fixture = self
        thread = threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        for command in ("cirrove", "gio", "xdg-open"):
            stub = self.root / command
            stub.write_text("""#!/usr/bin/python3
import json, os, sys
with open(os.environ["HOME"] + "/opened", "a") as out:
    print(json.dumps([os.path.basename(sys.argv[0]), *sys.argv[1:]]), file=out)
sys.exit(int(os.environ.get("FAIL_GIO", "0")) if sys.argv[0].endswith("gio") else 0)
""")
            stub.chmod(0o700)

    def reply(self, verb, body):
        if verb in self.overrides:
            return self.overrides[verb]
        if verb == "status":
            return dict(protocol_version=1, accounts=self.accounts)
        if verb == "paths-cached-selected":
            return dict(states=[dict({"path": p, "kind": "file", "item": "id", "can_pin": True,
                                      "size": 20, "resident": 0}, **self.rows.get(p, {}))
                                for p in body["paths"]])
        if verb in ("pin-selected", "unpin-selected"):
            return dict(accepted=True)
        if verb == "capabilities":
            return {"capabilities": {"item-sharing": 1, "item-web-url": 1, "paths-cached-selected": 1}}
        return dict(refusal="PRIVATE")

    def invoke(self, *args):
        p = subprocess.run(["/usr/bin/python3", "-B", PLUGIN / "helper.py", "--socket",
                            self.address, *args], env=self.env, capture_output=True, text=True, timeout=6)
        self.assertEqual(p.stderr, "")
        self.assertNotIn("PRIVATE", p.stdout)
        return json.loads(p.stdout)

    def opened(self):
        log = self.root / "opened"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def bodies(self, verb):
        return [body for v, body, _ in self.calls if v == verb]

    def test_absent_refused_and_malformed(self):
        for response in ({"refusal": "PRIVATE"}, b"{bad", b"[]", b"x" * 1048577, {"protocol_version": 0},
                         {"protocol_version": True, "accounts": self.accounts},
                         {"protocol_version": 1.0, "accounts": self.accounts}):
            self.overrides["status"] = response
            self.assertIn("error", self.invoke("pin", self.drive / "file"))
        self.address += ".absent"
        self.assertIn("error", self.invoke("pin", self.drive / "file"))
        self.assertFalse(self.invoke("poll-dir", self.drive).get("entries"))

    def test_batches_and_badges(self):
        for i in range(407):
            (self.drive / str(i)).touch()
        self.rows = {"0": dict(pinned="direct", resident=20), "1": dict(pinned="inherited"),
                     "2": dict(pinned="direct", kind="folder"), "3": dict(refusal="PRIVATE"),
                     "4": dict(pinned="direct", cached_only=True)}
        result = self.invoke("poll-dir", self.drive)
        groups = self.bodies("paths-cached-selected")
        self.assertEqual([len(g["paths"]) for g in groups], [200, 200, 7])
        self.assertEqual(groups[0]["selection"], dict(account="Work", label="Work", provider="onedrive",
                                                     drive="drive", root="root", mount=str(self.drive)))
        self.assertEqual(result["mount"], str(self.drive))
        self.assertEqual([result["entries"].get(str(i)) for i in range(6)],
                         ["Kept", "Fetching", "Kept", None, "On demand", "On demand"])

    def test_visible_subset_and_account_health(self):
        for key, badge in (("unconfirmed_changes", "Syncing"), ("failed_uploads", "Attention")):
            self.mount[key] = 1
            r = self.invoke("poll-dir", self.drive, self.drive / "foo")
            self.assertEqual(r["entries"], {"foo": badge})
        self.assertFalse(self.invoke("poll-dir", self.root).get("entries"))

    def test_empty_yazi_window_does_not_scan_the_mount(self):
        (self.drive / "hidden").touch()
        result = self.invoke("poll-dir", "--window", self.drive)
        self.assertEqual(result["entries"], {})
        self.assertFalse(self.bodies("paths-cached-selected"))

    def test_missing_capability_and_ambiguous_mount(self):
        self.overrides["capabilities"] = {"capabilities": {}}
        self.env["DISPLAY"] = ":test"
        for action in ("share", "open-in-browser"):
            self.assertIn("error", self.invoke(action, self.drive))
        self.assertEqual(self.opened(), [])
        self.accounts.append(dict(self.mount, account_id="another", label="another"))
        self.assertIn("error", self.invoke("pin", self.drive / "file"))
        self.assertFalse(self.bodies("pin-selected"))

    def test_utf8_byte_limit_including_json_escaping(self):
        for i in range(100):
            (self.drive / (str(i) + '界"\\' * 40)).touch()
        self.assertEqual(len(self.invoke("poll-dir", self.drive)["entries"]), 100)
        self.assertGreater(len(self.bodies("paths-cached-selected")), 1)
        self.assertTrue(all(n <= 8192 for _, _, n in self.calls))
        for action in ("pin", "share-status", "open-in-browser"):
            self.assertIn("error", self.invoke(action, self.drive / ("界" * 2800)))
        self.assertFalse(self.bodies("pin-selected"))
        self.assertTrue(all(n <= 8192 for _, _, n in self.calls))

    def test_boundaries_and_whole_selection_preflight(self):
        target = self.drive / "file"
        for other in (self.root / "Work2/foo", self.drive / "../foo", self.root / "Home/foo", self.drive):
            self.assertIn("error", self.invoke("pin", target, other))
        self.accounts.append(account(self.drive / "Nested"))
        self.assertIn("error", self.invoke("unpin", target, self.drive / "Nested/file"))
        self.assertIn("error", self.invoke("share", target, target))
        self.assertIn("error", self.invoke("open-in-browser", target, self.drive / "other"))
        self.mount["recovery_only"] = True
        self.assertIn("error", self.invoke("pin", target))
        self.assertFalse(self.bodies("pin-selected") or self.bodies("unpin-selected"))

    def test_pin_and_unpin_use_selected_mount_and_folder_flag(self):
        self.rows["folder"] = dict(kind="folder")
        name = "a $(touch BAD)\n\"β"
        self.assertIn("notice", self.invoke("pin", self.drive / name, self.drive / "folder"))
        file, folder = self.bodies("pin-selected")
        self.assertEqual(file["path"], name)
        self.assertFalse(file["recursive"])
        self.assertTrue(folder["recursive"])
        self.assertEqual(folder["account"], "Work")
        self.rows["folder"]["pinned"] = "direct"
        self.assertIn("notice", self.invoke("unpin", self.drive / "folder"))
        self.assertEqual(self.bodies("unpin-selected"), [folder])

    def test_ineligible_mismatched_and_uncertain(self):
        self.rows["bad"] = dict(can_pin=False)
        self.assertIn("error", self.invoke("pin", self.drive / "a", self.drive / "bad"))
        self.assertIn("error", self.invoke("unpin", self.drive / "a"))
        self.overrides["paths-cached-selected"] = {"states": [{"path": "b", "can_pin": True,
                                                              "kind": "file", "item": "id"}]}
        self.assertIn("error", self.invoke("pin", self.drive / "a"))
        self.assertFalse(self.bodies("pin-selected"))
        self.overrides = {"pin-selected": {"refusal": "PRIVATE"}}
        self.assertIn("error", self.invoke("pin", self.drive / "a", self.drive / "b"))
        self.assertEqual(len(self.bodies("pin-selected")), 1)

    def test_browser_origins(self):
        base = "https://cloud.example/nc/"
        origin = "https://s3.example:8443"
        self.env["DISPLAY"] = ":test"
        for provider, server, good, bad in [
            ("onedrive", None, ["https://tenant.sharepoint.com/a", "https://onedrive.live.com/a"],
             ["https://onedrive.live.com.evil/a", "https://a@onedrive.live.com/a"]),
            ("googledrive", None, ["https://drive.google.com/a", "https://docs.google.com/a"],
             ["http://drive.google.com/a", "https://drive.google.com/\na"]),
            ("dropbox", None, ["https://www.dropbox.com/a"], ["https://dropbox.com/a"]),
            ("nextcloud", base, [base + "f/12", base + "index.php/f/12"],
             [base + p for p in ("f/12x", "index.php/f/12?x", "f/../12", "f/" + "1" * 33)]
             + ["https://cloud.example/f/12"]),
            ("icloud", None, ["https://www.icloud.com/iclouddrive/"], ["https://www.icloud.com/file"]),
            ("ext.acme.s3", origin, [origin + "/item"], ["https://s3.example/item", origin + ":0/item"]),
            ("ext.Bad.s3", origin, [], [origin + "/item"]),
        ]:
            self.mount["provider"] = provider
            for url in good + bad:
                with self.subTest(provider=provider, url=url):
                    self.overrides["item-web-url"] = dict(url=url, server=server)
                    result = self.invoke("open-in-browser", "--print-only", self.drive / "a")
                    if url in good:
                        self.assertEqual(result["notice"], url)
                    else:
                        self.assertIn("error", result)
        self.assertEqual(self.opened(), [])

    def test_browser_launch_and_headless(self):
        url = "https://onedrive.live.com/a?x=1&b=2"
        self.overrides["item-web-url"] = dict(url=url)
        self.assertEqual(self.invoke("open-in-browser", self.drive)["notice"], url)
        self.assertEqual(self.opened(), [])
        self.env.update(DISPLAY=":test", FAIL_GIO="1")
        self.assertIn("notice", self.invoke("open-in-browser", self.drive))
        self.assertEqual(self.opened(), [["gio", "open", url], ["xdg-open", url]])
        self.overrides["item-web-url"] = dict(url="https://evil.example/a")
        self.assertIn("error", self.invoke("open-in-browser", self.drive))
        self.assertEqual(len(self.opened()), 2)

    def test_share_dialog_status_ssh_and_icloud(self):
        path = self.drive / "test $(foo)"
        url = "https://onedrive.live.com/a"
        self.overrides["item-sharing"] = dict(url=url, native=dict(confirmation="PRIVATE",
                                               audiences=["organization"], access_levels=["view"]))
        result = self.invoke("share", path)["notice"]
        for word in (url, "organization", "view"):
            self.assertIn(word, result)
        self.assertEqual(self.opened(), [])
        self.env["WAYLAND_DISPLAY"] = "test"
        self.assertIn("notice", self.invoke("share", path))
        self.assertEqual(self.opened(), [["cirrove", "share", "--dialog", str(path), "--socket", self.address]])
        self.overrides["item-sharing"] = dict(url="https://evil.example/a")
        self.assertIn("error", self.invoke("share-status", path))
        self.mount["provider"] = "icloud"
        for action in ("share", "share-status"):
            self.assertIn("error", self.invoke(action, path))
        self.assertEqual(len(self.opened()), 1)
        self.assertEqual(len(self.bodies("item-sharing")), 2)


class Installer(Sandbox):
    def setUp(self):
        super().setUp()
        self.dest = self.config / "plugins/cirrove.yazi"

    def install(self, action, *options, ok=True):
        p = subprocess.run([INSTALLER, action, *options], env=self.env, capture_output=True,
                           text=True, timeout=4)
        self.assertEqual(p.returncode == 0, ok, p.stderr)
        return p.stdout if ok else p.stderr

    def test_lifecycle_and_user_configuration(self):
        for file in ("init.lua", "keymap.toml"):
            (self.config / file).write_text("mine")
        self.assertFalse(json.loads(self.install("status"))["installed"])
        msg = self.install("enable", "--config-dir", self.config, "--source-dir", PLUGIN)
        self.assertIn('require("cirrove"):setup()', msg)
        self.assertIn("plugin cirrove pin", msg)
        self.install("enable")
        self.assertTrue(json.loads(self.install("status"))["installed"])
        for name in ("main.lua", "helper.py"):
            self.assertEqual((PLUGIN / name).read_bytes(), (self.dest / name).read_bytes())
        self.assertTrue((self.dest / ".cirrove-managed").is_file())
        self.install("disable")
        self.install("disable")
        self.assertFalse(self.dest.exists())
        for file in ("init.lua", "keymap.toml"):
            self.assertEqual((self.config / file).read_text(), "mine")

    def test_upgrade_then_refuse_modified_manifest_and_extra_files(self):
        self.install("enable")
        upgraded = self.root / "payload"
        shutil.copytree(PLUGIN, upgraded)
        (upgraded / "main.lua").write_text("-- test upgrade")
        self.install("enable", "--source-dir", upgraded)
        self.assertEqual((self.dest / "main.lua").read_text(), "-- test upgrade")
        extra = self.dest / "custom.lua"
        extra.write_text("mine")
        self.install("disable", ok=False)
        self.assertEqual(extra.read_text(), "mine")
        extra.unlink()
        (self.dest / ".cirrove-managed").write_text("{}")
        self.install("disable", ok=False)
        self.assertTrue((self.dest / "main.lua").is_file())

    def test_unmanaged_and_tampered(self):
        self.dest.parent.mkdir(mode=0o700)
        self.dest.mkdir(mode=0o700)
        main = self.dest / "main.lua"
        main.write_text("mine")
        for action in ("enable", "disable"):
            self.install(action, ok=False)
            self.assertEqual(main.read_text(), "mine")
        main.unlink()
        self.dest.rmdir()
        self.install("enable")
        (self.dest / "helper.py").write_text("changed")
        for action in ("enable", "disable", "status"):
            self.install(action, ok=False)
            self.assertEqual((self.dest / "helper.py").read_text(), "changed")
            self.assertTrue(main.is_file())

    def test_writable_source_ancestors(self):
        share = self.root / "usr/share"
        source = share / "cirrove/yazi/cirrove.yazi"
        shutil.copytree(PLUGIN, source)
        source.chmod(0o755)
        for mode in (0o775, 0o777):
            with self.subTest(mode=oct(mode)):
                share.chmod(mode)
                self.install("enable", "--source-dir", source)
                self.assertEqual((self.dest / "main.lua").read_bytes(), (source / "main.lua").read_bytes())
                self.install("disable")

    def test_symlinked_home_and_writable_config_parent(self):
        home = self.root / "real_home"
        home.mkdir()
        link = self.root / "home_link"
        link.symlink_to(home)
        config = link / "user/yazi"
        config.mkdir(parents=True, mode=0o700)
        config.parent.chmod(0o775)
        self.install("enable", "--config-dir", config)
        self.assertTrue((home / "user/yazi/plugins/cirrove.yazi/main.lua").is_file())

    def test_missing_config_parent(self):
        config = self.root / "missing/yazi"
        self.install("enable", "--config-dir", config)
        for path in (config.parent, config, config / "plugins"):
            self.assertEqual(path.stat().st_mode & 0o777, 0o700)
        self.assertTrue((config / "plugins/cirrove.yazi/main.lua").is_file())

    def test_unsafe_destination_directories(self):
        self.install("enable")
        for path in (self.config, self.dest.parent, self.dest):
            for mode in (0o770, 0o775):
                with self.subTest(path=path, mode=oct(mode)):
                    path.chmod(mode)
                    self.assertIn(f"Unsafe directory {path}.", self.install("enable", ok=False))
                    path.chmod(0o700)
            with self.subTest(symlink=path):
                config = self.root / f"linked-{path.name}"
                link = config / path.relative_to(self.config)
                if path != self.config:
                    config.mkdir(mode=0o700)
                if path == self.dest:
                    link.parent.mkdir(mode=0o700)
                link.symlink_to(path)
                error = self.install("enable", "--config-dir", config, ok=False)
                self.assertIn(f"Unsafe directory {link}.", error)

    def test_unsafe_source_directory(self):
        source = self.root / "source"
        shutil.copytree(PLUGIN, source)
        for mode in (0o775, 0o777):
            with self.subTest(mode=oct(mode)):
                source.chmod(mode)
                error = self.install("enable", "--source-dir", source, ok=False)
                self.assertIn(f"Unsafe directory {source}.", error)
        source.chmod(0o755)
        link = self.root / "linked-source"
        link.symlink_to(source)
        error = self.install("enable", "--source-dir", link, ok=False)
        self.assertIn(f"Unsafe directory {link}.", error)

    def test_unsafe_plugin_files(self):
        self.install("enable")
        source = self.root / "source"
        shutil.copytree(PLUGIN, source)
        for directory in (source, self.dest):
            for name in ("main.lua", "helper.py"):
                target = directory / name
                with self.subTest(target=target):
                    target.chmod(0o664)
                    error = self.install("enable", "--source-dir", source, ok=False)
                    self.assertIn(f"Unsafe plugin file {target}.", error)
                    target.unlink()
                    target.symlink_to(PLUGIN / name)
                    error = self.install("enable", "--source-dir", source, ok=False)
                    self.assertIn(f"Unsafe plugin file {target}.", error)
                    if directory == self.dest:
                        self.install("disable", ok=False)
                    self.assertTrue(target.is_symlink())
                    target.unlink()
                    shutil.copy(PLUGIN / name, target)


class Lua(Sandbox):
    @unittest.skipUnless(LUA, "Lua or LuaJIT needed for the mocked Yazi runtime")
    def test_yazi(self):
        if shutil.which("luac"):
            subprocess.run([shutil.which("luac"), "-p", PLUGIN / "main.lua"], env=self.env, check=True)
        for api in ("emit", "mgr_emit", "manager_emit"):
            with self.subTest(api=api):
                subprocess.run([LUA, "-", PLUGIN / "main.lua", api], input=MOCK, env=self.env,
                               text=True, check=True, timeout=5)


MOCK = r"""
local api, hooks, state, emitted, commands, notes = arg[2], {}, {}, {}, {}, {}
local current = {cwd="/Work", hovered={url="/Work/a"}}
local now, renders, sync = 10, 0, false
local failure, navigate, populate
cx = {active={current=current, selected={}}}
ps = {sub=function(event, fn) hooks[event]=fn end}
Status = {RIGHT=1, children_add=function(self, fn, order, side)
    assert(side == 1 and type(order) == "number")
    self.badge = fn
end}
Linemode = {}
ui = {Line=function(parts) return table.concat(parts) end}
local function render() renders=renders+1 end
ya = {
    time=function() return now end, sleep=function() assert(not sync) end,
    sync=function(fn) return function(...)
        sync=true
        local result = fn(state,...)
        sync=false
        return result
    end end,
    notify=function(note) assert(note.title=="Cirrove") notes[#notes+1]=note end,
    json_decode=function(out)
        if out=="poll-dir" then
            return {mount="/Work",entries={a="Kept",b="Fetching",c="On demand"}}
        elseif out=="share" then return {error="Unavailable"} end
        return {notice="OK"}
    end,
}
if api=="emit" then ui.render=render else ya.render=render end
ya[api]=function(name,args)
    assert(name=="plugin" and args[1]=="cirrove" and args[2]=="refresh")
    emitted[#emitted+1]=args
end
function Command(bin)
    assert(not sync and (bin=="/usr/bin/python3" or (failure==2 and bin=="python3")))
    local args={}
    commands[#commands+1]=args
    return {
        arg=function(self, a) args[#args+1]=a return self end,
        output=function()
            if failure and bin=="/usr/bin/python3" then return nil,{code=failure} end
            if navigate then current.cwd=navigate end
            if populate then current.window=populate hooks.hover() end
            assert(args[4]=="--socket" and args[5]=="/fake.sock")
            assert(args[1]=="-B" and args[2]:match("/plugins/cirrove.yazi/helper.py$"))
            for i,v in ipairs(args) do
                if v=="--socket" then assert(args[i+1]=="/fake.sock") end
                if v=="poll-dir" or v=="pin" or v=="unpin" or v=="share"
                  or v=="open-in-browser" or v=="share-status" then
                    return {status={success=true},stdout=v}
                end
            end
            error("missing action")
        end,
    }
end
local plugin=dofile(arg[1])
local runtime = cx
cx=nil  -- init.lua runs before the first active tab
plugin.setup(state,{socket="/fake.sock"})
cx=runtime
assert(hooks.cd and hooks["ind-sort"] and hooks.hover)
local function check(file, label)
    current.hovered={url=file}
    local before=#commands
    sync=true
    local text=Status.badge()
    assert(text==(label and "[Cirrove: "..label.."]" or ""),text)
    assert(Linemode.cirrove({_file=current.hovered})==(label or ""))
    sync=false
    assert(#commands==before)
end
check("/local/a")
local opt={by="natural"}
hooks.cd()
assert(hooks["ind-sort"](opt)==opt, "ind-sort must not cancel sorting")
hooks.hover()
assert(#emitted==1)
local function run(action) plugin:entry({args={action}}) end
run("refresh")
assert(renders==1 and #commands==1)
hooks.hover()
assert(#emitted==1)
check("/Work/a","Kept") check("/Work/b","Fetching") check("/Work/c","On demand")
check("/Work2/a")
current.hovered={url="/Work/foo; bar"}
for _,action in ipairs({"pin","unpin","open-in-browser","share-status","share"}) do
    run(action)
    local args=commands[#commands]
    assert(args[#args]==current.hovered.url)
    assert(notes[#notes].level==(action=="share" and "warn" or "info"))
end
assert(#emitted>=3)
cx.active.selected=api=="emit" and {{url="/Work/one"},{url="/Work/two"}} or {"/Work/one","/Work/two"}
run("pin")
local args=commands[#commands]
assert(args[#args-1]=="/Work/one" and args[#args]=="/Work/two")
cx.active.selected={}
local count=#commands
failure=5
run("pin")
assert(#commands==count+1 and notes[#notes].level=="warn", "never retry an uncertain pin")
failure=2
run("open-in-browser")
assert(#commands==count+3 and notes[#notes].level=="info")
failure=nil
now=20
navigate="/Local"
local before=#emitted
run("refresh")
assert(#emitted==before+1 and renders==1, "discard a late result and refresh the new folder")
check("/Local/a")

-- A listing can arrive after the initial poll at the same offset and time.
navigate=nil
current.cwd, current.offset, current.window="/Work", 0, {}
run("refresh")
before=#emitted
hooks.hover()
assert(#emitted==before)
current.window={{url="/Work/a"}}
hooks.hover()
assert(#emitted==before+1, "populating an empty window must bypass the TTL")
assert(hooks["ind-sort"](opt)==opt and #emitted==before+1)
run("refresh")
assert(commands[#commands][8]=="/Work/a")
hooks.hover()
assert(#emitted==before+1, "unchanged window should reuse the poll")
current.window={{url="/Work/b"}}
assert(hooks["ind-sort"](opt)==opt)
assert(#emitted==before+2, "replacement at the same offset and size must refresh")
run("refresh")
assert(commands[#commands][8]=="/Work/b")
current.window={}
populate={{url="/Work/c"}}
before=#emitted
local painted=renders
run("refresh")
assert(#emitted==before+1 and renders==painted, "a listing arrived while polling the empty window")
populate=nil
run("refresh")
assert(commands[#commands][8]=="/Work/c" and renders==painted+1)
"""


if __name__ == "__main__":
    unittest.main(verbosity=2)
