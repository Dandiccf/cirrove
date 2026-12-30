#!/usr/bin/env python3
"""Check v1 documentation against the Rust contract, offline and without Cargo."""

from html import unescape
from html.parser import HTMLParser
import json
from math import prod
from pathlib import Path
import re
import unittest
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
SITE = ROOT / "site"
GUIDES = [DOCS / "plugin-authoring.md", DOCS / "PLUGIN_AGENT_SPEC.md"]
CLI_DOCS = [*GUIDES, DOCS / "adr/0017-external-provider-plugins.md",
            SITE / "plugins.html", SITE / "index.html"]
RUST = (ROOT / "crates/cirrove-plugin-protocol/src/lib.rs").read_text()
CLI = (ROOT / "crates/cirrove-service/src/bin/cirrove/plugin.rs").read_text()
SCHEMA = json.loads((DOCS / "schemas/plugin-manifest-v1.schema.json").read_text())
VERSION = int(re.search(r"pub const PROTOCOL_VERSION: u32 = (\d+);", RUST)[1])


def rust_body(kind, name):
    match = re.search(rf"pub {kind} {name} \{{(.*?)\n\}}", RUST, re.S)
    if not match:
        raise AssertionError(f"Cannot parse {kind} {name}")
    return re.sub(r"//[^\n]*|#\[.*?\]", "", match[1])


def variants(name):
    """Parse unit and named-field variants. Fail on unfamiliar syntax."""
    body = rust_body("enum", name)
    result = {}
    while body.strip():
        match = re.match(r"\s*(\w+)\s*(?:\{([^{}]*)\})?\s*,", body)
        if not match:
            raise AssertionError(f"Unparsed {name} member: {body[:80]}")
        variant, fields = match.groups()
        tag = re.sub(r"(?<!^)([A-Z])", r"_\1", variant).lower()
        members = {}
        fields = (fields or "").replace("std::collections::BTreeMap<String, String>", "map")
        for field in fields.strip().rstrip(",").split(","):
            if field.strip():
                key, typ = field.strip().split(": ")
                members[key] = typ
        result[tag] = (variant, members)
        body = body[match.end():]
    if not result:
        raise AssertionError(f"No {name} variants")
    return result


def conforms(value, rule):
    """Evaluate the exact subset used by this schema. Reject new keywords."""
    unknown = rule.keys() - {
        "$schema", "$defs", "title", "description", "default", "$ref", "oneOf",
        "type", "const", "enum", "minLength", "pattern", "items", "properties",
        "required", "additionalProperties", "maxLength", "not",
    }
    if unknown:
        raise AssertionError(f"Unsupported schema keywords: {unknown}")
    if "not" in rule and conforms(value, rule["not"]):
        return False
    if "$ref" in rule:
        ref = rule["$ref"]
        if not ref.startswith("#/$defs/"):
            raise AssertionError(ref)
        if not conforms(value, SCHEMA["$defs"][ref.split("/")[-1]]):
            return False
    if "oneOf" in rule and sum(conforms(value, r) for r in rule["oneOf"]) != 1:
        return False
    types = {str: "string", int: "integer", bool: "boolean", list: "array",
             dict: "object", type(None): "null", float: "number"}
    expected = rule.get("type")
    if expected and types[type(value)] not in (
        expected if isinstance(expected, list) else [expected]
    ):
        return False
    if "const" in rule and value != rule["const"]:
        return False
    if "enum" in rule and value not in rule["enum"]:
        return False
    if isinstance(value, str):
        if len(value) < rule.get("minLength", 0):
            return False
        if "maxLength" in rule and len(value) > rule["maxLength"]:
            return False
        # ECMAScript $ requires the true end, even after a final newline.
        pattern = rule.get("pattern", "")
        if pattern.endswith("$"):
            pattern = pattern[:-1] + r"\Z"
        if not re.search(pattern, value):
            return False
    if isinstance(value, list) and "items" in rule:
        return all(conforms(item, rule["items"]) for item in value)
    if isinstance(value, dict):
        props = rule.get("properties", {})
        if set(rule.get("required", [])) - value.keys():
            return False
        if rule.get("additionalProperties") is False and value.keys() - props.keys():
            return False
        return all(conforms(value[k], props[k]) for k in value.keys() & props.keys())
    return True


def cli_usage():
    """Derive the synopsis from Clap's Action variants and flattened Input."""
    def body(name):
        return re.search(rf"(?:enum|struct) {name} \{{(.*?)\n\}}", CLI, re.S)[1]

    def arguments(block):
        names = {"dir": "DIR", "state_dir": "DIR", "mount_path": "DIR",
                 "provider_id": "PROVIDER_ID", "label": "NAME", "collection": "ID"}
        block = re.sub(r"///[^\n]*", "", block)
        while block.strip():
            field = re.match(r'\s*(?:#\[(.*?)\]\s*)?(\w+): ([\w<>]+),', block)
            if not field:
                raise AssertionError(f"Unparsed CLI field: {block[:80]}")
            attr, name, typ = field.groups()
            block = block[field.end():]
            if attr == "command(flatten)" and typ == "Input":
                yield from arguments(body("Input"))
            elif not attr:
                yield f"<{names[name]}>"
            else:
                option = re.fullmatch(r'arg\(long(?:, value_name = "([^"]+)")?\)', attr)
                if not option:
                    raise AssertionError(attr)
                flag = "--" + name.replace("_", "-")
                if typ == "Vec<String>":
                    yield f"[{flag} {option[1]} ...]"
                elif typ == "bool":
                    yield f"[{flag}]"
                else:
                    flag += f" <{names[name]}>"
                    yield f"[{flag}]" if typ.startswith("Option<") else flag

    for action, block in re.findall(r"(\w+) \{([^{}]*)\},", body("Action")):
        yield " ".join(["cirrove plugin", action.lower(), *arguments(block)])
    yield " ".join(["cirrove connect-plugin", *arguments(body("Connect"))])


def json_examples(path):
    doc = path.read_text()
    start = r"^[ \t]*```json[ \t]*$"
    blocks = re.findall(start + r"\n(.*?)^[ \t]*```[ \t]*$", doc, re.M | re.S)
    if len(blocks) != len(re.findall(start, doc, re.M)):
        raise AssertionError(f"Unclosed JSON example in {path}")
    return [json.loads(block) for block in blocks]


class Page(HTMLParser):
    void = set("area base br col embed hr img input link meta param source track wbr".split())

    def __init__(self, path):
        super().__init__()
        self.stack = []
        self.ids = set()
        self.urls = []
        self.nodes = []
        self.source = path.read_text()
        self.feed(self.source)
        self.close()
        if self.stack:
            raise AssertionError(f"Unclosed tags: {self.stack}")

    def handle_starttag(self, tag, attrs):
        if tag not in self.void:
            self.stack.append(tag)
        attrs = dict(attrs)
        self.nodes.append((tag, attrs))
        if "id" in attrs:
            key = attrs["id"]
            if not key or key in self.ids:
                raise AssertionError(f"Bad or duplicate id: {key}")
            self.ids.add(key)
        for key in ("href", "src"):
            if key in attrs:
                self.urls.append((tag, attrs[key]))

    def handle_endtag(self, tag):
        if not self.stack or self.stack.pop() != tag:
            raise AssertionError(f"Unexpected </{tag}> at {self.getpos()}")


class PluginDocs(unittest.TestCase):
    def test_wire_tables(self):
        for path in GUIDES:
            doc = path.read_text()
            self.assertIn(f"`PROTOCOL_VERSION = {VERSION}`", doc)
            for limit in ("MAX_HEADER_BYTES", "MAX_PAYLOAD_BYTES"):
                expression = re.search(rf"pub const {limit}: usize = ([\d_ *]+);", RUST)[1]
                size = prod(map(int, expression.split("*")))
                self.assertIn(f"{limit} = {size:_}", doc)
            for name in ("RpcRequest", "RpcResponse", "WireUploadStep",
                         "WireUploadReconciliation", "WireMutationReconciliation",
                         "WireErrorCode"):
                # Check within each table. Conflict appears in three distinct enums.
                title = "WireError and WireErrorCode" if name == "WireErrorCode" else name
                table = doc.split(f"### {title}\n", 1)[1].split("\n##", 1)[0]
                rows = re.findall(r"^\| `(\w+)` \| `(\w+)` \| ([^|\n]*)\|", table, re.M)
                expected = variants(name)
                self.assertCountEqual([row[1] for row in rows], expected.keys(), f"{path.name}: {name}")
                for actual_variant, tag, cell in rows:
                    with self.subTest(path=path.name, enum=name, tag=tag):
                        variant, fields = expected[tag]
                        self.assertEqual(actual_variant, variant)
                        if name != "WireErrorCode":
                            members = []
                            for key, typ in fields.items():
                                if typ.startswith("Option<"):
                                    key += "?"
                                    typ = typ[7:-1]
                                if typ.startswith("Vec<"):
                                    typ = f"[{typ[4:-1]}]"
                                members.append(f"{key}:{typ.replace('String', 'str')}")
                            self.assertEqual(cell.strip("` "), ", ".join(members) or "—")

    def test_schema_parity(self):
        self.assertEqual(SCHEMA["properties"]["protocol_version"]["const"], VERSION)
        for name in ("PluginManifest", "PluginCapabilities", "PluginAuthField"):
            rule = SCHEMA if name == "PluginManifest" else SCHEMA["$defs"][name]
            names = set(re.findall(r"pub (\w+):", rust_body("struct", name)))
            self.assertTrue(names)
            self.assertEqual(names, rule["properties"].keys())
            self.assertFalse(rule["additionalProperties"])
            for path in GUIDES:
                doc = path.read_text()
                for key in names:
                    self.assertIn(f"`{key}`", doc, f"{path.name}: {key}")
        caps = SCHEMA["$defs"]["PluginCapabilities"]
        self.assertEqual(set(caps["properties"]["feed_mode"]["enum"]), variants("WireFeedMode").keys())
        self.assertEqual(caps["required"], ["feed_mode"])
        for key, rule in caps["properties"].items():
            if key != "feed_mode":
                self.assertEqual(rule, {"type": "boolean", "default": False})
        branches = SCHEMA["$defs"]["PluginAuthSpec"]["oneOf"]
        self.assertEqual(
            {r["properties"]["kind"]["const"]: set(r["properties"]) for r in branches},
            {tag: {"kind", *fields} for tag, (_, fields) in variants("PluginAuthSpec").items()},
        )

    def test_examples(self):
        for path in GUIDES:
            manifests = 0
            for index, value in enumerate(json_examples(path)):
                with self.subTest(path=path.name, block=index):
                    self.assertIsInstance(value, dict)
                    if set(value) in ({"id", "request"}, {"id", "response"}):
                        key, enum, tag = (("request", "RpcRequest", "op") if "request" in value
                                          else ("response", "RpcResponse", "kind"))
                        obj = value[key]
                        fields = variants(enum)[obj[tag]][1]
                        self.assertLessEqual(obj.keys(), {tag, *fields})
                        required = {k for k, typ in fields.items() if not typ.startswith("Option<")}
                        self.assertLessEqual(required, obj.keys())
                    else:
                        manifests += 1
                        self.assertTrue(conforms(value, SCHEMA), "Invalid manifest")
            self.assertGreater(manifests, 0, path.name)

    def test_packaged_manifest(self):
        for provider in ("s3", "webdav"):
            with self.subTest(provider=provider):
                path = ROOT / f"crates/cirrove-{provider}/manifest.json"
                manifest = json.loads(path.read_text())
                self.assertTrue(conforms(manifest, SCHEMA))
                for capability in ("file_relocate", "folder_rename", "folder_move"):
                    self.assertIs(manifest["capabilities"][capability], False, capability)
                if provider == "webdav":
                    self.assertIs(manifest["capabilities"]["empty_folder_remove"], False)

    def test_schema_boundaries(self):
        base = next(v for v in json_examples(GUIDES[0]) if "provider_id" in v)
        for key in SCHEMA["required"]:
            self.assertFalse(conforms({k: v for k, v in base.items() if k != key}, SCHEMA))
        for key, invalid in {
            "protocol_version": [True, "1", 2],
            "provider_id": ["onedrive", "ext.a", "ext.-a.b", "ext.a.b-", "ext.a.B",
                            "ext.a.b.c", "ext.a.b\n", "ext.a." + "a" * 33],
            "executable": ["/bin/sh", ".", "..", "../a", "a\\b", "a\n", "a b",
                           "a..b", "_x", "-x", ".x", "x" * 129],
            "display_name": ["  "], "vendor": ["\t"], "plugin_version": ["\n"],
            "allowed_url_origins": [["http://a"], ["https://a/"], ["https://x@y"],
                                    ["https://A.test"], ["https://a:443"], ["https://a:0"],
                                    ["https://a:99999"], ["https://a#x"],
                                    ["https://a:65536"], ["https://a?q"], ["https://*.a"]],
            "auth": [{"kind": "fields"}, {"kind": "oauth2_pkce", "fields": []},
                     {"kind": "fields", "fields": [{"id": "a", "label": "A", "other": 1}]},
                     {"kind": "fields", "fields": [], "write_scopes": []}],
            "capabilities": [{}, {"feed_mode": "full"}, {"feed_mode": "incremental", "x": True},
                             {"feed_mode": "incremental", "write_create": 1}],
            "extra": [False],
        }.items():
            for value in invalid:
                with self.subTest(key=key, value=value):
                    self.assertFalse(conforms({**base, key: value}, SCHEMA))
        invalid_ids = ("Token", "0a", "_x", "a-b", "a\n", "x" * 33)
        fields = [{"id": name, "label": "Key"} for name in invalid_ids]
        fields.append({"id": "a", "label": " "})
        for field in fields:
            with self.subTest(field=field):
                auth = {"kind": "fields", "fields": [field]}
                self.assertFalse(conforms(dict(base, auth=auth), SCHEMA))
        self.assertTrue(conforms(dict(base, provider_id="ext.0." + "a" * 32, executable="x" * 128,
                                      allowed_url_origins=["https://a-b.test:65535"]), SCHEMA))

    def test_manifest_urls_and_scopes(self):
        base = next(v for v in json_examples(GUIDES[0]) if "provider_id" in v)
        oauth = {"kind": "oauth2_pkce", "authorization_endpoint": "https://a.test/auth",
                 "token_endpoint": "https://a.test/token", "read_scopes": ["read"]}
        self.assertTrue(conforms(dict(base, auth=oauth), SCHEMA))
        for key in ("read_scopes", "write_scopes"):
            with self.subTest(key=key):
                self.assertFalse(conforms(dict(base, auth={**oauth, key: [" "]}), SCHEMA))

        invalid = (
            "http://a.test/token", "https://user@example.org", "https:///path",
            "https://example.org:0", "https://example.org:443/x", "https://EXAMPLE.org/x",
            r"https://example.org/a\b", "https://example.org:443", "https://example.org:443?q",
            "https://example.org:443#part", "https://example.org:65536", "https://a:99999",
            "https://a/white space", "https://a/\n", "https://a/" + "x" * 2039,
        )
        valid = ("https://a:1?q", "https://[::1]:65535/a@b?port=:443", "https://a/" + "x" * 2038)
        for url in (*invalid, *valid, "https://a#part"):
            with self.subTest(key="homepage_url", url=url[:32]):
                self.assertEqual(conforms(dict(base, homepage_url=url), SCHEMA), url not in invalid)
            for key in ("authorization_endpoint", "token_endpoint"):
                with self.subTest(key=key, url=url[:32]):
                    manifest = dict(base, auth={**oauth, key: url})
                    self.assertEqual(conforms(manifest, SCHEMA), url in valid)
        self.assertTrue(conforms(dict(base, homepage_url=None), SCHEMA))

    def test_cli_options(self):
        expected = list(cli_usage())
        self.assertEqual(len(expected), 5)
        for path in CLI_DOCS:
            with self.subTest(path=path.name):
                doc = unescape(path.read_text())
                for command in expected:
                    self.assertTrue(f"`{command}`" in doc or f"<code>{command}</code>" in doc,
                                    f"Missing or outdated usage: {command}")

    def test_example_credentials(self):
        manifest = next(v for v in json_examples(GUIDES[0]) if "provider_id" in v)
        provider = manifest["provider_id"]
        keys = [field["id"] for field in manifest["auth"]["fields"]
                if field.get("secret") and field.get("required")]
        self.assertTrue(keys)
        command = rf"cirrove (?:plugin verify \./|connect-plugin ){re.escape(provider)}[^`<\n]*"
        for path in [*CLI_DOCS, ROOT / "README.md"]:
            with self.subTest(path=path.name):
                doc = path.read_text()
                verify = f"cirrove plugin verify ./{provider}"
                self.assertTrue(verify in doc, f"Missing verification example in {path.name}")
                for example in re.findall(command, doc):
                    for key in keys:
                        self.assertIn(f"--secret-stdin {key}", example)

    def test_framing_exit(self):
        probe = re.search(r"```rust\n(.*?)\n```", GUIDES[1].read_text(), re.S)[1]
        self.assertRegex(probe, r"io::ErrorKind::InvalidData\s*\|\s*io::ErrorKind::UnexpectedEof"
                                r"\s*\)\s*=>\s*return ExitCode::SUCCESS")

    def test_spec_mirror(self):
        self.assertEqual(GUIDES[1].read_bytes(), (SITE / GUIDES[1].name).read_bytes())

    def test_site(self):
        path = SITE / "plugins.html"
        page = Page(path)
        self.assertRegex(page.source, r"(?i)^<!doctype html>")
        self.assertIn(("html", {"lang": "en"}), page.nodes)
        self.assertTrue(any(t == "meta" and a.get("name") == "viewport"
                            and "width=device-width" in a.get("content", "")
                            for t, a in page.nodes))
        self.assertNotRegex(
            page.source,
            r"(?i)noindex|placeholder|\b(?:TODO|TBD|FIXME|draft)\b|lorem ipsum|example\.com"
            r"|\[(?:OPERATOR LEGAL NAME|CONTACT EMAIL|POSTAL ADDRESS IF REQUIRED|EFFECTIVE DATE)\]",
        )
        self.assertIn(("link", "assets/site.css"), page.urls)
        self.assertIn(("a", "PLUGIN_AGENT_SPEC.md"), page.urls)
        self.assertIn(("a", "https://github.com/Dandiccf/cirrove/blob/main/docs/plugin-authoring.md"), page.urls)
        for tag, url in page.urls:
            with self.subTest(url=url):
                self.assertTrue(url and url != "#")
                parts = urlsplit(url)
                if parts.scheme or parts.netloc:
                    self.assertEqual(tag, "a", "External asset")
                    self.assertIn(parts.scheme, ("https", "mailto"))
                    continue
                target = (SITE / unquote(parts.path).lstrip("/")).resolve() if parts.path else path
                self.assertTrue(target.is_relative_to(SITE) and target.is_file(), url)
                if parts.fragment:
                    self.assertIn(unquote(parts.fragment), Page(target).ids)

    def test_site_frame_lengths(self):
        examples = re.findall(
            r"(\d+) header bytes · 0 payload bytes</span>\n(?:<span[^>]*>)?(\{[^\n<]+\})",
            (SITE / "plugins.html").read_text(),
        )
        self.assertEqual(len(examples), 2)
        for size, header in examples:
            self.assertEqual(int(size), len(header.encode("utf-8")))
            self.assertEqual(json.loads(header)["id"], 7)


if __name__ == "__main__":
    unittest.main(verbosity=2)
