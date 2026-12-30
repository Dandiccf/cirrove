# Cirrove WebDAV provider

`ext.cirrove.webdav` exposes one HTTPS WebDAV collection through the
Cirrove v1 SDK. This preview has synthetic loopback coverage only. Start
read-only and validate your server's behavior before allowing changes.

## Build and test

From the repository root, use a separate Cargo target directory for this
checkout and disk-backed temporary storage.

```sh
export TMPDIR=/var/tmp SQLITE_TMPDIR=/var/tmp
cargo build --locked --release -p cirrove-webdav
cargo test --locked -p cirrove-webdav
```

A bundle directory named `ext.cirrove.webdav` contains this crate's
`manifest.json` and the executable `cirrove-provider-webdav` from the
release target directory. The executable prints the same manifest with
`--manifest`. With no arguments it serves framed RPCs over stdin and stdout.

The tests use OpenSSL to generate an ephemeral certificate for a loopback
TLS server. The host verifier runs the actual executable and checks the
sandbox, framing, credentials, metadata and cancellation. The test requires
working namespaces when `/usr/bin/bwrap` is installed. It uses
`SSL_CERT_FILE` and the sandbox-visible `SSL_CERT_DIR` for the test
processes only. It never changes system trust.

## Connection

Supply `endpoint` as a canonical HTTPS URL, including any WebDAV service
path and non-default port. Use lowercase hostnames and omit port 443,
credentials, queries and fragments. The optional `root_path` is a
slash-separated subfolder name in plain text, for example `My Docs/Reports`.
The plugin encodes each segment and confines listings and browser links
to that collection. It disables redirects, proxies and automatic retries.

Supply `username` as a public field and `password` through the host's secret
input. HTTP Basic authentication requires a username without a colon.
The verified subject binds the normalized collection URL and username.
The collection ID is `webdav` and its root ID is `root`.

## Behavior and limits

- A full snapshot walks collections breadth first. Each listing must
  identify the queried collection and every immediate child unambiguously.
  Limits are 8 MiB of XML per request, 250,000 XML nodes, 100,000 snapshot
  entries, 128 path components, 255 bytes per name and 1,024 bytes per
  relative path. A lost continuation requires a fresh traversal.
- File and directory IDs use the scoped relative path with separate
  `file:` and `dir:` prefixes. Moving or renaming an item would change its
  ID, so the plugin refuses those operations.
- Only elements in the `DAV:` XML namespace supply resource types and
  properties. Exact range reads, replacements and file deletion require
  a strong ETag. Root verification cannot establish write authorization
  or whether a server enforces conditions.
- A strong ETag is one quoted UTF-8 string up to 1,024 bytes with quotes.
  [RFC 9110 §8.8.3](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.8.3)
  permits zero or more bytes from `0x21`, `0x23–0x7E` and `0x80–0xFF` inside
  the quotes. This includes `""` and quoted commas, colons and asterisks.
  Spaces, embedded quotes, ASCII controls, lists, bare `*` and weak tags
  are invalid. Shared core checks also refuse replacement and file deletion
  with an asterisk anywhere in the validator.
- With write consent, uploads stage in anonymous temporary files in
  4 MiB chunks. The plugin checks size and SHA-256 before a single
  conditional `PUT`. Creation uses `If-None-Match: *` and replacement uses
  `If-Match`. Without a strong response ETag, the plugin obtains the size
  and strong ETag via Depth 0 `PROPFIND` and streams a full `GET` with that
  `If-Match`. A changed validator, wrong size or SHA-256 mismatch leaves
  the outcome uncertain.
- At most 32 staging sessions persist in the process. A new upload evicts
  the least recently used idle session at capacity. An inspection conflict
  retires its session. Commit consumes the checkpoint before dispatch.
  A lost reply, expired checkpoint or restart leaves the outcome uncertain,
  even if the original ETag reappears. Review the retained edit before retrying.
- `MKCOL` requires a vacant destination. File deletion checks the source
  again and sends `DELETE` with `If-Match`. Folder removal is disabled even
  after an empty listing. [RFC 4918 §9.6.1](https://www.rfc-editor.org/rfc/rfc4918.html#section-9.6.1)
  makes collection `DELETE` recursive, and a new child may leave the
  collection ETag unchanged.

## Local verification

Against host revision `6ff4d44658727310b59931800b65dfffa618e69c`,
the locked crate suite exited 0 with 20 integration tests passing. The
`sandbox_conformance` test passed 33 host checks under Bubblewrap with
manifest version 1.0.0. The debug executable tested in that run had SHA-256
`bd35b375edffe915016c10a4415ca98f71f3d65a5725aa050d5839297187c88d`.
Build paths and profiles can change this digest.

The three `regression_` tests first reproduced acceptance of an out-of-scope
href, admission of a weak replacement validator and incorrect classification
of a lost PUT checkpoint. The same tests then passed with exact segment
containment, validation before staging and an uncertain result after
dispatch. The suite also reproduced and fixed rejection of empty ETag
metadata and exhaustion of the continuation cache by abandoned listings.
