# Cirrove provider plugin specification for coding agents

Task prompt — “Read `PLUGIN_AGENT_SPEC.md` and implement a Cirrove plugin
for `<Provider>`.” Deliver a separate executable, `manifest.json`, reproducible
build instructions, loopback tests and a short evidence report. Start read-only.
The [canonical handoff](https://cirrove.org/PLUGIN_AGENT_SPEC.md) covers v1.
Use the same revision of the [protocol](https://github.com/Dandiccf/cirrove/blob/main/crates/cirrove-plugin-protocol/src/lib.rs)
and [core](https://github.com/Dandiccf/cirrove/tree/main/crates/cirrove-core/src)
as the target host. If they differ, report the mismatch before claiming compatibility.

## 1. Agent operating contract and non-negotiable security invariants

- You MUST bind identity to `(account, collection, immutable_item_id)` within
  one provider. A path, object key, display label or sibling name MUST NOT
  substitute for identity. Reject foreign scopes, roots and ambiguous bindings.
  If the API cannot supply the needed invariant, explain the limitation and
  leave the affected operation disabled.
- You MUST NOT touch a real account, another client's state, a live mount or
  the daemon during development. Use synthetic fixtures. Live mutations need
  explicit task authorization. Tests alone MUST NOT enable writes.
- You MUST keep tokens, keys, passwords, cookies, presigned URLs, sharing URLs,
  cursors, prepared tokens, upload checkpoints, raw HTTP bodies and file bytes
  out of `Debug`, `Display`, error messages, stderr, tracing, panic output,
  test snapshots and reports. Use fixed safe messages and secret wrappers.
  Never dump an envelope or serialize credentials into a header. Use stdout
  exclusively for framed responses.
- You MUST support `env_clear()` and a Bubblewrap (`bwrap`) sandbox. Use only
  private `TMPDIR` for scratch and verified HTTPS for provider traffic.
  Never write to `$HOME` or depend on home files, desktop mounts, X11,
  Wayland, D-Bus or keyring environment variables. The daemon brokers Secret
  Service access. Keep persistent secrets out of the plugin filesystem.
- You MUST set `unsafe_code = "forbid"` for Rust. Bound frame lengths,
  decoded HTTP response reads (including errors), deadlines, pagination,
  concurrency and retries. Enforce TLS certificate verification. Parse and
  compare exact scheme, host and effective port against reviewed origins.
  Reject userinfo, unexpected paths and origin changes on redirects,
  cursors and session URLs. Never forward credentials across origins.
  Sandbox namespaces alone cannot enforce the HTTP policy.
- You MUST check user write consent, actual grant and the operation's own
  capability before dispatch. You MUST NOT set `write_replace_if_match: true`
  unless **every** overwrite enforces atomic server-side `If-Match` or
  revision CAS through final commit. A preflight GET alone is insufficient.
  Map a stale 412 to `Conflict`. Never retry unconditionally or invent an ETag.
- You MUST NOT implement recursive `rmdir`, remove a non-empty directory,
  silently replace a sibling, or convert an ordinary deletion into permanent
  deletion. Reject unsafe operations even when called directly.
- You MUST NOT replay uncertain post-dispatch mutations without proven
  idempotency bound to the exact operation or `ReconcileUpload` /
  `ReconcileMutation` verification. Disable automatic HTTP mutation retries.
  A timeout, cancelled future, process death, missing session or 404 cannot
  prove absence of effects. Return `Uncertain` if the evidence is inconclusive.
  The host retains the edit. Do not create a competing journal.
- You MUST keep network waits outside SQLite transactions and shared filesystem
  locks. Return a complete feed cursor only when its whole round succeeded.
  Preserve the last visible metadata and completed cursor together.

**Review third-party code and check that `/usr/bin/bwrap` is installed
and working before verification.** The CLI verifier, connection flow and
daemon startup use `AutoPreferBubblewrap`. If the Bubblewrap namespace
probe fails, `EnvironmentOnly` uses `env_clear()` and a private `TMPDIR`
without filesystem namespace isolation. The plugin then has your filesystem
access. Both modes allow network traffic. Verification runs the executable
before reporting the isolation mode.

## 2. Authoritative v1 manifest and wire specification

### Package and manifest

Ship one directory named for `provider_id` with `manifest.json` and the regular
executable. Use this complete read-only template, also the manifest for
section 3. Replace the synthetic identity, labels and origins consistently.

```json
{
  "protocol_version": 1,
  "provider_id": "ext.acme.archive",
  "display_name": "Acme Archive",
  "vendor": "Acme",
  "plugin_version": "0.1.0",
  "executable": "cirrove-archive",
  "homepage_url": "https://archive.example.org/",
  "capabilities": {
    "feed_mode": "full_snapshot",
    "unknown_directories_require_fetch": false,
    "watch_changes": false,
    "write_create": false,
    "write_replace_if_match": false,
    "folder_create": false,
    "file_relocate": false,
    "folder_rename": false,
    "folder_move": false,
    "file_remove": false,
    "empty_folder_remove": false,
    "recycle_bin": false,
    "permanent_delete": false,
    "browser_url": false,
    "native_sharing": false
  },
  "auth": {
    "kind": "fields",
    "fields": [
      {"id": "region", "label": "Region", "placeholder": "eu", "default_value": "eu"},
      {"id": "token", "label": "API token", "secret": true, "required": true}
    ]
  },
  "allowed_url_origins": ["https://archive.example.org"],
  "allow_configured_https_origin": false
}
```

`PluginManifest` requires `protocol_version` (u32 equal to 1), `provider_id`,
`display_name`, `vendor`, `plugin_version` and `executable` (strings except
the version number of the protocol), `capabilities` and `auth`. Use
`ext.<vendor>.<name>`, two segments of 1–32 ASCII lowercase letters, digits
or hyphens, with alphanumeric first and last characters. Never shadow
`onedrive`, `googledrive`, `dropbox`, `nextcloud` or `icloud`. Use a single
executable basename matching `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$` with no
`..`, line breaks or arguments. `homepage_url` is optional HTTPS text or null.

`allowed_url_origins` defaults to an empty string array. List exact
`https://host[:port]` origins without paths, wildcards, credentials, query
or fragment. `allow_configured_https_origin` defaults to false. Only enable
it for an explicitly reviewed user-configured HTTPS origin. Apply the same
validation to web, sharing and dynamic endpoint results.

At runtime enforce unique field IDs across the entire field array, including
the reserved form's `extra_fields`. Each `id` matches `^[a-z][a-z0-9_]{0,31}$`.
Each `label`, `vendor`, `plugin_version`, `display_name` and OAuth scope
must contain a non-whitespace character. Limit HTTPS URLs to 2,048 bytes.
Parse URLs at runtime even after schema validation. Use a canonical lowercase
HTTPS authority for the homepage, origins and OAuth endpoints. Omit userinfo
and port 443. Explicit ports must be in the range 1–65535. Reject whitespace,
controls and backslashes anywhere in a URL. The homepage and OAuth endpoints
may include a path and query. Only the homepage may include a fragment.
Compare each origin to its canonical serialization.

Usable v1 plugins MUST declare `auth.kind = "fields"`. For synthetic or
public fixtures with no credentials, use `{"kind":"fields","fields":[]}`.
There is no `"none"` variant. `auth.kind = "oauth2_pkce"` is reserved in the
v1 manifest and protocol. The service rejects it during verification and
connection with `plugin OAuth sign-in is unavailable`.

`PluginAuthSpec` requires one `kind`.

- `fields` requires `fields`, an array of `PluginAuthField` objects. Require
  unique string `id` and visible string `label`. Booleans `secret` and
  `required` default to false. Optional strings `placeholder` and
  `default_value` may be null. Mark credentials secret. Never embed real
  secrets or secret defaults.
- The reserved `oauth2_pkce` variant requires HTTPS strings `authorization_endpoint` and
  `token_endpoint` and a string array `read_scopes`. The string array
  `write_scopes` and `PluginAuthField` array `extra_fields` default to empty.

Reject unknown members in all manifest objects. Check the
[Draft 2020-12 schema](https://github.com/Dandiccf/cirrove/blob/main/docs/schemas/plugin-manifest-v1.schema.json).
In `PluginCapabilities` all booleans default to false.

| Capability | When to declare it |
| --- | --- |
| `feed_mode` | Required `WireFeedMode`. Choose `incremental` for a resumable change feed with deletes, `full_snapshot` for complete replacement listings. |
| `unknown_directories_require_fetch` | An unknown directory needs a foreground fetch even after a completed feed. |
| `watch_changes` | Change hints can wake a refresh. Hints never advance a cursor. |
| `write_create` | New file creation fails on collision and can recover a lost response. |
| `write_replace_if_match` | Every overwrite commits under the original strong server revision, including multipart completion. |
| `folder_create` | Create a folder without merging into a pre-existing sibling. |
| `file_relocate` | Conditionally rename or move an ordinary file within its collection. |
| `folder_rename` | Conditional same-parent folder rename preserves identity. |
| `folder_move` | Conditional cross-parent folder move preserves identity and refuses cycles. |
| `file_remove` | Remove only the checked ordinary file at its original revision. |
| `empty_folder_remove` | Remove only an empty folder. Leave disabled if a racing child can be deleted. |
| `recycle_bin` | The user can recover ordinary removals at the provider. |
| `permanent_delete` | Separate, explicitly authorized irreversible deletion is available. |
| `browser_url` | Return a verified HTTPS item page without changing access. |
| `native_sharing` | Offer and dispatch explicitly confirmed, scope-bound sharing choices. |

### Host and verifier acceptance rules

- `AppRegistration::Plugin` accepts a nonblank `display_name` of up to 256
  UTF-8 bytes and at most 64 public configuration pairs. Keys must be nonblank
  and at most 32 bytes. Values may be up to 4,096 bytes. Reject control
  characters in all three. Return at least one collection. IDs must
  be unique across all returned collections.
  The account subject, display account, nonempty tenant ID, collection ID,
  name, drive type and root ID must be nonblank, control-free and at most
  4,096 bytes each. The selected root must be an ordinary folder.
- `valid_node` applies the same 4,096-byte, nonblank, control-free rule to
  item IDs and any parent ID. Never parent an item to itself. For nodes with
  a parent, apply the rule to names too and reject `/` anywhere and the names
  `.` and `..`. Only a shortcut may have a target, with a valid item ID in the
  same collection. Return the requested ID on lookup and unique children of
  the requested parent across listing pages. Validate deletion IDs too.
  To match `valid_node`, `validate_name` must reject empty and whitespace-only
  names (`name.trim().is_empty()`).
- For collection, browser and sharing links, check the exact HTTPS origin
  against `allowed_url_origins`. `allow_configured_https_origin: true` adds
  only the HTTPS origin parsed from `config["endpoint"]`. Reject URLs over
  2,048 bytes or containing whitespace, controls, backslashes or userinfo.
- `verify_plugin` first sends a pre-handshake node lookup and a wrong-version
  handshake. Return an error for each, then accept the valid v1 handshake
  **in the same process**. Reject `[]` as a credential map without losing
  the session. The verifier injects the reserved secret key `cirrove_canary`.
  Even strict parsers MUST discard it before field validation. Never forward,
  store, echo or log it, including in rotated credentials and diagnostics.
- Every `changes` cursor must be a nonempty string, including the terminal
  `complete: true` cursor. For `children` return nonempty continuations
  and omit the final `next_cursor`.
  By default the verifier allows 1,024 change pages, including the terminal
  page. Directory listings have a separate limit of 128 continuation pages
  after the first page. Never repeat a cursor within a traversal.
- `ReadRangeOk` must carry exactly `min(length, size.saturating_sub(offset))`
  bytes for the requested revision. Fail on a short provider read. During
  `reconcile_upload` verify the exact target and the full SHA-256 of its
  contents against the sealed upload before returning `Committed`. A create
  lookup returning 404 after dispatch requires an `Uncertain` error. It
  cannot establish `Uncommitted`.
- Keep the frame reader available for `Cancel` independently of queued or
  active ordinary requests, even at capacity. The verifier requires three
  replies correlated by request ID within two seconds. Send a terminal reply
  for the in-flight poll, the root folder for the queued `node` lookup and
  an `ack` for `cancel`. On `Shutdown` stop admission, cancel outstanding work
  and drain every in-flight request to a terminal reply before writing the
  `Shutdown` `Ack` and exiting.

### Frames and envelopes

`PROTOCOL_VERSION = 1`. Read stdin and write stdout as binary streams.
Each frame is `[u32 header_len_be][utf8_json_header][u32 payload_len_be][raw_binary_payload]`.

```text
byte position    0          4                 4+H       8+H           8+H+P
                 +----------+-----------------+---------+-------------+
                 | H (4 BE) | H bytes of JSON | P (4 BE)| P raw bytes |
                 +----------+-----------------+---------+-------------+
                      MAX_HEADER_BYTES = 1_048_576
                      MAX_PAYLOAD_BYTES = 16_777_216
```

Count bytes, including UTF-8 multibyte sequences. Both lengths are unsigned,
big-endian. Always send the second length, even for zero bytes. Read exactly,
checking limits before allocating. Flush each complete valid frame. Keep
line delimiters, Base64, banners and diagnostic output off stdout.

For the verifier’s malformed-frame check, test oversized header and payload
lengths, malformed UTF-8 or JSON, and truncated frames (`UnexpectedEof`).
Use a fresh process for each case. Require EOF on stdout without an RPC
reply and a clean exit with status 0.

`RequestEnvelope` contains `id: u64` and `request: RpcRequest`.
`ResponseEnvelope` echoes that `id` with `response: RpcResponse`.
Use distinct in-flight IDs. Reject unknown envelope keys. Correlate by ID and
check the response kind. The following two headers each have a zero-length
payload. The inner `id` on a node request would instead identify a cloud item.

```json
{"id":7,"request":{"op":"validate_name","name":"report.txt"}}
```

```json
{"id":7,"response":{"kind":"name_validation","too_long":false}}
```

In the tables, place the quoted tag value and the listed fields in **one**
JSON object. `?` permits omission, `str` means a JSON string, `[T]` an
array and `map` an object mapping strings to strings. Integer types are exact
unsigned JSON numbers. A dash means no other members. Use the named types
from the same revision of `cirrove-core`. Rust variant names are for code only.

### RpcRequest

| Rust | `op` | Other fields | Success `kind` |
| --- | --- | --- | --- |
| `Handshake` | `handshake` | `protocol_version:u32, provider_id:str, account_id:str, config:map, write_enabled:bool` | `handshake_ok` |
| `VerifyAccount` | `verify_account` | `config:map, write_enabled:bool` | `verified_account` |
| `Changes` | `changes` | `scope:Scope, cursor?:str` | `changes_page` |
| `PollChangeHint` | `poll_change_hint` | `scope:Scope` | `change_hint` |
| `Node` | `node` | `scope:Scope, id:str` | `node_ok` |
| `Children` | `children` | `scope:Scope, parent:str, cursor?:str` | `children_page` |
| `ReadRange` | `read_range` | `scope:Scope, node:Node, offset:u64, length:u32` | `read_range_ok` |
| `ValidateName` | `validate_name` | `name:str` | `name_validation` |
| `BeginUpload` | `begin_upload` | `request:UploadRequest` | `upload_step_ok` |
| `UploadChunk` | `upload_chunk` | `request:UploadRequest, checkpoint:str, offset:u64` | `upload_step_ok` |
| `CommitUpload` | `commit_upload` | `request:UploadRequest, checkpoint:str` | `upload_step_ok` |
| `InspectUpload` | `inspect_upload` | `request:UploadRequest, checkpoint:str` | `upload_step_ok` |
| `ReconcileUpload` | `reconcile_upload` | `request:UploadRequest, checkpoint?:str` | `upload_reconciled` |
| `AbortUpload` | `abort_upload` | `request:UploadRequest, checkpoint:str` | `aborted_ok` |
| `ApplyMutation` | `apply_mutation` | `request:MutationRequest` | `mutation_applied` |
| `ReconcileMutation` | `reconcile_mutation` | `request:MutationRequest` | `mutation_reconciled` |
| `DeletePermanently` | `delete_permanently` | `scope:Scope, item:str, etag:str` | `deleted_permanently_ok` |
| `ItemWebUrl` | `item_web_url` | `scope:Scope, id:str` | `web_url_ok` |
| `ItemSharing` | `item_sharing` | `scope:Scope, id:str, tenant:str` | `share_inquiry_ok` |
| `PrepareShareLink` | `prepare_share_link` | `request:WireShareCreateRequest` | `share_prepared_ok` |
| `DispatchShareLink` | `dispatch_share_link` | `prepared_token:str` | `share_created_ok` |
| `Cancel` | `cancel` | `target_request_id:u64` | `ack` |
| `Shutdown` | `shutdown` | — | `ack` |

### RpcResponse

| Rust | `kind` | Other fields |
| --- | --- | --- |
| `HandshakeOk` | `handshake_ok` | `protocol_version:u32, provider_id:str, deletion:DeletionSupport` |
| `VerifiedAccount` | `verified_account` | `account:VerifiedPluginAccount, has_updated_secret_payload:bool` |
| `ChangesPage` | `changes_page` | `changes:[Change], cursor:str, complete:bool` |
| `ChangeHint` | `change_hint` | `changed:bool` |
| `NodeOk` | `node_ok` | `node:Node` |
| `ChildrenPage` | `children_page` | `nodes:[Node], next_cursor?:str` |
| `ReadRangeOk` | `read_range_ok` | — |
| `NameValidation` | `name_validation` | `too_long?:bool, invalid_reason?:str` |
| `UploadStepOk` | `upload_step_ok` | `step:WireUploadStep` |
| `UploadReconciled` | `upload_reconciled` | `reconciliation:WireUploadReconciliation` |
| `AbortedOk` | `aborted_ok` | — |
| `MutationApplied` | `mutation_applied` | `receipt:MutationReceipt` |
| `MutationReconciled` | `mutation_reconciled` | `reconciliation:WireMutationReconciliation` |
| `DeletedPermanentlyOk` | `deleted_permanently_ok` | — |
| `WebUrlOk` | `web_url_ok` | `url?:str` |
| `ShareInquiryOk` | `share_inquiry_ok` | `inquiry:WireShareInquiry` |
| `SharePreparedOk` | `share_prepared_ok` | `prepared_token:str` |
| `ShareCreatedOk` | `share_created_ok` | `url:str` |
| `Ack` | `ack` | — |
| `Error` | `error` | `error:WireError` |

Only `handshake` and `verify_account` receive credential material, as UTF-8
JSON in the payload. Keep `config` public. The host's `SealedPluginSecrets`
wraps a secret string map. Return normalized or rotated secret JSON only with
`verified_account` and `has_updated_secret_payload: true`. The payload of
`upload_chunk` carries exactly the bytes from `offset` to `offset + P`
(exclusive). The payload of `read_range_ok` carries the requested raw bytes.
All other payloads are empty. Treat headers as sensitive too.

### WireUploadStep

| Rust | `step` | Other fields |
| --- | --- | --- |
| `Prepared` | `prepared` | `checkpoint:str, next_offset:u64, chunk_length:u32` |
| `Continue` | `continue` | `checkpoint:str, next_offset:u64, chunk_length:u32` |
| `ReadyToCommit` | `ready_to_commit` | `checkpoint:str` |
| `Complete` | `complete` | `node:Node` |

The outer `step` is an object containing its own `step` tag.

```json
{"id":8,"response":{"kind":"upload_step_ok","step":{"step":"continue","checkpoint":"synthetic-8","next_offset":4096,"chunk_length":4096}}}
```

### WireUploadReconciliation

| Rust | `outcome` | Other fields |
| --- | --- | --- |
| `Committed` | `committed` | `node:Node` |
| `Uncommitted` | `uncommitted` | — |
| `Conflict` | `conflict` | — |

### WireMutationReconciliation

| Rust | `outcome` | Other fields |
| --- | --- | --- |
| `Applied` | `applied` | `receipt:MutationReceipt` |
| `NotApplied` | `not_applied` | — |
| `Conflict` | `conflict` | — |

### WireError and WireErrorCode

Every operation can return `error`. Use a fixed, safe `message` string, a
`code` from this table and optional `retry_after_ms` (u64). An unknown
post-dispatch result takes precedence over a transport classification.

```json
{"id":9,"response":{"kind":"error","error":{"code":"throttled","retry_after_ms":3000,"message":"Retry later"}}}
```

| Rust | `code` | Meaning |
| --- | --- | --- |
| `VersionChanged` | `version_changed` | Read revision or size changed. Discard the whole range. |
| `Cancelled` | `cancelled` | Work stopped safely. Cancellation after possible commit requires reconciliation. |
| `Authentication` | `authentication` | Invalid or expired credentials. Let the host reauthenticate. |
| `Permission` | `permission` | Authenticated caller lacks the requested right. |
| `NotFound` | `not_found` | Lookup missing. A 404 alone cannot confirm a deletion. |
| `CursorExpired` | `cursor_expired` | Continuation invalidated. Rebuild alongside the last complete view. |
| `Throttled` | `throttled` | HTTP 429. Convert a valid Retry-After to milliseconds with checked arithmetic. |
| `Unavailable` | `unavailable` | Temporary outage on a safe request. Back off. |
| `Protocol` | `protocol` | Malformed provider reply or protocol violation. |
| `Conflict` | `conflict` | Stale write precondition (412), occupied destination or competing edit. Preserve both versions. |
| `CreateNotSent` | `create_not_sent` | Proven fresh create failure before any mutating dispatch, including session allocation. |
| `Quota` | `quota` | Account quota exceeded. |
| `InsufficientStorage` | `insufficient_storage` | Service lacks storage. Retain the edit for explicit retry. |
| `Locked` | `locked` | Remote item is locked. |
| `SessionGone` | `session_gone` | Session expired or vanished. Verify the destination before restarting. |
| `CheckpointInvalid` | `checkpoint_invalid` | Cannot trust or bind saved state. Do not follow its endpoint. |
| `Uncertain` | `uncertain` | A mutation may have succeeded. Verify before any replay. |
| `Invalid` | `invalid` | Invalid input such as an overflowing byte range. |
| `Unsupported` | `unsupported` | No implementation for the requested operation. |
| `PolicyRestricted` | `policy_restricted` | Provider policy blocks the action. |
| `UntrustedUrl` | `untrusted_url` | Endpoint or returned link failed validation. |

### Objects used inside the envelopes

**Serde JSON conventions**

- `Node` fields `parent_id`, `etag`, `content_version` and `target` serialize
  as `null` for `None` and accept missing or `null` values. Omit `package`
  when false and `UploadRequest.representation` for the default `file_bytes`.
- RPC and sharing `Option` fields marked `skip_serializing_if` (shown with
  `?`) are omitted when absent. An empty secret map is the two UTF-8 bytes
  `{}` in the payload. Reject duplicate keys.
- `deny_unknown_fields` rejects extra members in manifest objects, both
  envelopes, `VerifiedPluginAccount`, `PluginCollectionChoice`, `WireError`,
  `WireShareInquiry`, `WireShareCreateRequest`, `ShareConfirmation` and
  `NativeSharingOptions`. Do not assume this applies to every nested core
  type or RPC variant.

In this notation `str|null` accepts a string or JSON null. Defaults are shown
after `=`. Preserve spelling and case even for objects from core.

```text
Scope = {account:str, provider:str, collection:str}
DeletionSupport = {recycle_bin:bool, permanent:bool}
VerifiedPluginAccount = {account_subject:str, display_account:str, tenant_id:str="",
                         collections:[PluginCollectionChoice]}
PluginCollectionChoice = {collection:CollectionInfo, root_id:str}
CollectionInfo = {id:str, name:str, driveType:str, webUrl:str=""}
Node = {id:str, parent_id:str|null, name:str, kind:NodeKind, size:u64,
        modified_unix:u64=0, etag:str|null, content_version:str|null=null,
        target:RemoteRef|null, package:bool=false}
NodeKind = "file" | "folder" | "shortcut"
RemoteRef = {collection:str, item:str, kind:NodeKind|null=null}
Change = {"Upsert":Node} | {"Delete":{"id":str}}

UploadRequest = {scope:Scope, intent:UploadIntent, size:u64, sha256:str,
                 representation:UploadRepresentation={"kind":"file_bytes"}}
UploadIntent = {kind:"create", parent:str, name:str}
             | {kind:"replace", item:str, expected_etag:str}
MutationRequest = {scope:Scope, intent:MutationIntent}
MutationIntent = {kind:"create_folder", parent:str, name:str}
               | {kind:"relocate", before:Node, parent:str, name:str}
               | {kind:"remove_file", before:Node}
               | {kind:"remove_folder", before:Node}
               | {kind:"trash_native_document", before:Node}
MutationReceipt = {kind:"upsert", value:Node} | {kind:"removed", value:{item:str}}

WireShareInquiry = {item_name:str, url?:str, native?:NativeSharingOptions, restriction?:str}
WireShareCreateRequest = {scope:Scope, tenant:str, confirmation:ShareConfirmation,
                          audience:ShareAudience, access:ShareAccess, expires_on?:str}
ShareConfirmation = {collection:str, item_id:str, revision?:str, kind:"file"|"folder"|"package"}
NativeSharingOptions = {confirmation:ShareConfirmation, audiences:[ShareAudience],
                        access_levels:[ShareAccess], supports_expiration:bool,
                        expiration_required:bool, max_expiration_days?:u32}
ShareAudience = "organization" | "anyone"
ShareAccess = "view" | "edit"
```

`DeletionSupport.permanent` corresponds to `permanent_delete`. Use 64
lowercase hex digits for `sha256`. Ordinary adapters must reject
`trash_native_document` and all non-file representations. Core also defines
`package_archive`, `flat_numbers_archive` and `flat_pages_archive` under
`kind`, each with `semantic`, plus `expected_root:str` for the wrapped
`package_archive`. The respective `package_replacement_archive`,
`flat_numbers_replacement_archive` and `flat_pages_replacement_archive`
forms add `original:Node` and `original_semantic`. Both semantic fields are
`PackageSemanticIdentity` objects with `version:u32, sha256:str, entries:u32,
files:u32, expanded_bytes:u64`. V1 offers no native package receipt.

For sharing, inquiry and preparation must be read-only. Recheck the tenant,
scope, exact confirmation, access, audience and expiration policy. Bind a
short-lived single-use `prepared_token` to that decision. Dispatch only
after explicit confirmation. Never automatically replay a lost dispatch.

## 3. Rust implementation template with the SDK or standalone

Use an external project beside a checkout named `cirrove`. The official
`cirrove-plugin-sdk` re-exports the wire types. For a standalone binary
without the SDK, replace its dependency with
`cirrove-plugin-protocol = { path = "../cirrove/crates/cirrove-plugin-protocol" }`
and import `cirrove_plugin_protocol::*` instead. Pin the checkout and lock
dependencies. Do not assume a published SDK version or invent helper methods.

### Cargo.toml

```toml
[package]
name = "cirrove-archive"
version = "0.1.0"
edition = "2024"

[dependencies]
cirrove-plugin-sdk = { path = "../cirrove/crates/cirrove-plugin-sdk" }

[lints.rust]
unsafe_code = "forbid"
```

### src/main.rs

This **offline framing probe** accepts a read-only handshake. It has no HTTP
client and deliberately refuses all provider work. Implement each indicated
branch and the scheduling rules below before submitting a plugin. Do not
ship the probe or treat a successful handshake as certification.

```rust
use cirrove_plugin_sdk::protocol::*;
use std::io;
use std::process::ExitCode;

const PROVIDER: &str = "ext.acme.archive";

fn error(code: WireErrorCode) -> RpcResponse {
    RpcResponse::Error {
        error: WireError { code, retry_after_ms: None, message: "Request refused".into() }
    }
}

#[derive(Default)]
struct Adapter {
    account: Option<String>,
}

impl Adapter {
    fn dispatch(&mut self, rpc: RpcRequest, body: &[u8]) -> (RpcResponse, Vec<u8>) {
        use RpcRequest::*;
        use WireErrorCode::{Invalid, Unsupported};
        if !body.is_empty() && !matches!(&rpc,
            Handshake { .. } | VerifyAccount { .. } | UploadChunk { .. })
        {
            return (error(Invalid), vec![]);
        }
        let reply = match rpc {
            Handshake { protocol_version, provider_id, account_id, config: _, write_enabled }
                if self.account.is_none() && protocol_version == PROTOCOL_VERSION
                    && provider_id == PROVIDER && !account_id.is_empty() && !write_enabled =>
            {
                // In production validate config and protected payload before binding.
                self.account = Some(account_id);
                RpcResponse::HandshakeOk {
                    protocol_version, provider_id, deletion: Default::default()
                }
            }
            Handshake { .. } => error(Invalid),
            _ if self.account.is_none() => error(Invalid),
            VerifyAccount { config: _, write_enabled: false } => {
                // Authenticate with body, verify subject and list roots without writes.
                error(Unsupported)
            }
            Cancel { target_request_id: _ } | Shutdown => RpcResponse::Ack,
            Changes { .. } => error(Unsupported),   // bounded page and cursor
            Node { .. } => error(Unsupported),      // bind scope and ID
            Children { .. } => error(Unsupported),  // validate parent on every page
            ReadRange { .. } => error(Unsupported), // return (ReadRangeOk, exact_bytes)
            BeginUpload { .. } => error(Unsupported), // durable target before allocation
            UploadChunk { .. } => error(Unsupported), // validate body interval
            CommitUpload { .. } => error(Unsupported), // conditional finalization
            InspectUpload { .. } => error(Unsupported), // server-confirmed offset
            ReconcileUpload { .. } => error(Unsupported), // exact target and digest
            AbortUpload { .. } => error(Unsupported),
            ApplyMutation { .. } => error(Unsupported), // conditional operation
            ReconcileMutation { .. } => error(Unsupported), // verify receipt lineage
            _ => error(Unsupported),
        };
        (reply, vec![])
    }
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {}));
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    let mut adapter = Adapter::default();
    loop {
        let (RequestEnvelope { id, request }, body) = match read_frame_sync::<RequestEnvelope>(&mut input) {
            Ok(frame) => frame,
            Err(e) if matches!(e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) => return ExitCode::SUCCESS,
            Err(_) => return ExitCode::FAILURE,
        };
        let stop = matches!(&request, RpcRequest::Shutdown);
        let (response, payload) = adapter.dispatch(request, &body);
        if write_frame_sync(&mut output, &ResponseEnvelope { id, response }, &payload).is_err() {
            return ExitCode::FAILURE;
        }
        if stop {
            return ExitCode::SUCCESS;
        }
    }
}
```

### Replace the probe with the provider

Before adding network I/O, separate the frame reader from bounded workers and
one serialized writer. Keep an in-flight cancellation handle per request ID.
Reject duplicate active IDs. Process `cancel` even with a full queue. On
`shutdown` stop admission and cancel outstanding work. Flush all terminal
replies before the shutdown acknowledgment. On broken pipes stop all work.
Bound items and strings before serialization. Minimize secret lifetimes
and clear sensitive buffers using safe secret containers.

1. Bind `handshake` to the expected protocol, provider, account and public
   configuration. Reject scope changes and unverified collections. During
   `verify_account` use only non-mutating calls to obtain the stable subject,
   display label and selectable collection/root pairs. Fail reauthentication
   if the subject changes.
2. Return bounded `changes` pages. A nonterminal cursor resumes staging.
   Mark `complete` only after successful enumeration. For snapshot rounds
   start anew after completion. For incremental feeds include removals and
   close any gap between baseline listing and delta capture. Reject repeated
   cursors, duplicate page entries and mismatched parents. End `children`
   by omitting `next_cursor`. Distinguish an empty directory from a failed read.
3. Resolve `node` by scoped ID. For `read_range` check offset arithmetic,
   exact start, end, total size, identity encoding and byte count. Bind the
   request to the selected revision, verifying it again before release when
   necessary. Use `content_version` for byte lineage and `etag` for metadata
   preconditions. Never splice a retry into a partial range.
4. For ordinary uploads call `UploadRequest::require_file_bytes()` before
   every remote step. Return `prepared` to let the host persist the exact
   target before mutation. Resume via `inspect_upload`. Bind every checkpoint
   to scope, intent, size, hash, session and validated origin. Advance only
   by the server's confirmed offset. Check each `upload_chunk` against the
   requested interval, including the shorter last chunk. Handle zero bytes
   without synthesizing data. Use `ready_to_commit` for separate finalization.
5. Protect creation against collision and replacement against concurrent
   modification at the final write. Before `complete` validate the receipt's
   identity, kind, destination, size and new revision. For a lost response,
   `reconcile_upload` checks the exact target and full SHA-256 against the
   sealed edit. Return `uncommitted` only with positive evidence of no commit.
   Aborting a session does not undo a commit.
6. Call `MutationRequest::validate()` and check the operation's own flag.
   Verify the original node and destination, enforce the source revision
   and refuse collisions. On `reconcile_mutation` check exact identity,
   parent, name, kind and preserved content lineage. An unchanged original
   with proof of no effect can yield `not_applied`. A missing item cannot
   prove deletion. V1 has no general mutation idempotency key. A same-name
   sibling cannot prove a lost create. Return `uncertain` if proof is missing.
   On key-addressed stores without immutable item generations, such as S3 v1,
   `reconcile_mutation` must return an `uncertain` error in two cases after a
   lost reply. A missing folder could have been created and then deleted by
   another client. A key with the original content-MD5 ETag could have been
   removed and recreated with identical bytes. Neither observation proves
   that the operation never ran, so neither permits `not_applied`.

Both bundled reference implementations use `cirrove-plugin-sdk`.

- [`crates/cirrove-s3`](https://github.com/Dandiccf/cirrove/tree/main/crates/cirrove-s3)
  (`ext.cirrove.s3`, bundled in 0.9.1) targets AWS S3, Cloudflare R2,
  Backblaze B2, Hetzner Object Storage and MinIO.
- [`crates/cirrove-webdav`](https://github.com/Dandiccf/cirrove/tree/main/crates/cirrove-webdav)
  (`ext.cirrove.webdav`, coming in 0.9.2) targets one HTTPS collection.
  It disables relocation because item IDs change and refuses folder removal
  because RFC 4918 collection `DELETE` is recursive.

Check the revision matching your host and verify conditional writes on each
endpoint before relying on them.

## 4. Mandatory RED → GREEN verification and certification

Write all twelve cases against a synthetic loopback fixture and the real frame
codec. Use a test-only trust root for HTTPS. Never weaken the production URL
policy. For each case record a failing assertion before the fix (RED), then
pass the same assertion (GREEN). Count requests and effects independently.
For disabled operations inject the request and prove refusal with **zero**
mutating dispatches. Exercise the positive fault path before enabling any flag.

1. **Framing.** Split both lengths across reads, coalesce two frames, then
   inject a length one over each cap, invalid UTF-8/JSON and truncated data.
   Valid frames correlate exactly. For each bad frame, require EOF without
   an RPC reply, no oversized allocation and clean exit status 0.
2. **Binding.** Send a wrong protocol, a built-in ID, a foreign collection
   and a changed login subject. Each fails before any cross-account access.
3. **Origin confinement.** Supply an off-origin redirect, cursor, checkpoint
   and share URL. A second listener must receive zero requests or credentials.
4. **Interrupted feed.** Drop page two, restart, then expire a cursor.
   The old view and completed cursor survive until one full replacement.
5. **Exact reads.** Inject short bytes, an incorrect Content-Range and a
   revision change mid-read. Publish no partial payload. The last case returns
   `version_changed`. Verify an exact binary range including NUL succeeds.
6. **Throttling.** Return 429 with Retry-After of 3 seconds. Expect
   `throttled` and `retry_after_ms` of 3000. No busy retry.
7. **Mid-transfer cancellation.** Stall a range and cancel its ID while a
   second request runs. Expect timely cancellation, no range publication and
   no effect on the second ID. A possibly committed write stays uncertain.
8. **Conditional replacement.** Change the ETag after session setup. Require
   the original precondition at final commit, 412 → `conflict`, no second
   unconditional attempt and unchanged competing bytes.
9. **Lost commit.** Persist a checkpoint, accept the final bytes, drop the
   reply and restart. Reconcile by exact ID and digest with one commit total.
   A changed digest must never acknowledge the save.
10. **Dispatch boundary.** Fail a create before allocation, then lose the
    response after dispatch. Only the first may return `create_not_sent`.
    Reconcile the second or retain `uncertain`. Never adopt a namesake.
11. **Namespace recovery.** Drop a successful move response and reconcile its
    identity and lineage. Reject a changed source, an ambiguous delete 404 and
    a racing child during folder removal. Assert zero recursive removals.
12. **Canary non-leakage.** Inject unique synthetic markers in every secret,
    URL, body, checkpoint and cursor. Exercise malformed replies and failures.
    Scan formatted errors, Debug, Display, stderr, logs and captured artifacts.
    Assert no marker outside its intended protocol field or payload. Keep
    markers and raw captures out of failure messages.

### CLI verification and deployment

In Cirrove 0.9.1, installation and connection are **CLI-only**. GTK4 shows
connected plugin accounts. In 0.9.2, **Connect a drive** also offers bundled
plugins and **Install plugin folder…** for reviewed third-party bundles.
GTK4 builds connection and re-authentication forms from declarative `fields`.
Users can update credentials on a saved drive and switch between read-only
and **Allow changes** where supported. Verification stays on the CLI.
Plugin `oauth2_pkce` sign-in remains unavailable.

| Action | CLI syntax |
| --- | --- |
| List and recheck pins | `cirrove plugin list [--state-dir <DIR>] [--json]` |
| Trust a user bundle | `cirrove plugin install <DIR> [--state-dir <DIR>]` |
| Run read-only checks | `cirrove plugin verify <DIR> [--field KEY=VALUE ...] [--secret KEY=VALUE ...] [--secret-env KEY=VARIABLE ...] [--secret-stdin KEY ...] [--json]` |
| Forget a user bundle | `cirrove plugin remove <PROVIDER_ID> [--state-dir <DIR>]` |
| Connect an account | `cirrove connect-plugin <PROVIDER_ID> --label <NAME> --mount-path <DIR> [--state-dir <DIR>] [--collection <ID>] [--write-access] [--field KEY=VALUE ...] [--secret KEY=VALUE ...] [--secret-env KEY=VARIABLE ...] [--secret-stdin KEY ...]` |
| Select the daemon for `connect-plugin` | Append `--socket <PATH>` if you started `cirroved` with a custom socket. |

Use `--field` for public settings. Prefer `--secret-stdin` for credentials
(one line per key in flag order, hidden prompts on a terminal). `--secret-env`
names an environment variable. `--secret` exposes values in process arguments
and potentially shell history. Supply each key once. If `VerifyAccount` returns
multiple collections, `connect-plugin` requires `--collection` with the
selected collection ID. Access defaults to read-only. `--write-access`
requires separate consent and provider support.

After implementing the example, use a synthetic account with one collection.
Run verification first and enter the fixture token when prompted.

```sh
cirrove plugin verify ./ext.acme.archive --secret-stdin token
```

Run the next steps only for an authorized test deployment. `install` pins
the reviewed directory in place by recording its paths and the executable
SHA-256. It does not copy the bundle. Choose an absolute path for an empty
mount directory outside other mounts and the state directory.
Enter the fixture token again when connecting.

```sh
cirrove plugin install ./ext.acme.archive
cirrove plugin list
cirrove connect-plugin ext.acme.archive --label archive --mount-path "$HOME/Cloud/Archive" --secret-stdin token
```

Preserve recovery data and remove dependent accounts before using
`cirrove plugin remove ext.acme.archive`. The command leaves the directory
intact. System bundles are discovered separately and need no user install.

Record the exit status, isolation mode, host revision, manifest version,
binary SHA-256, test names, actual counts, RED and GREEN results and unresolved
limits. A missing verifier is a blocked gate. Synthetic conformance does not
certify real-provider reliability. Do not install, connect, restart services
or publish as a side effect of coding.
