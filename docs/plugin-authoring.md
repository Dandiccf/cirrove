# Write a Cirrove provider plugin

Start with a read-only adapter for one collection. Implement account verification,
a paged listing, an exact item lookup and a revision-bound range read. Test those
against a loopback service before adding a single mutation.

[Manifest schema](schemas/plugin-manifest-v1.schema.json) ·
[Protocol source](../crates/cirrove-plugin-protocol/src/lib.rs) ·
[Agent specification](PLUGIN_AGENT_SPEC.md) ·
[Security decision](adr/0017-external-provider-plugins.md)

This guide describes the v1 contract and the integration required of a
plugin-enabled build. Check `cirrove plugin --help` and the matching SDK
revision first. The protocol is versioned independently of the Cirrove
release. A wire definition alone establishes neither installed command
availability nor validation on a live provider.

## What Cirrove supplies

| Your adapter supplies | The shared engine supplies |
| --- | --- |
| Scoped IDs, metadata, continuation tokens and complete pages | FUSE and SQLite indexing. Visible nodes and completed cursor advance together. An interrupted replacement keeps the last complete view. |
| Exact bytes for one revision | On-demand, SHA-256 checksummed blocks of up to 4 MiB. **Keep offline** reserves space and retains successfully pinned blocks. |
| Conditional writes, checkpoints and verifiable receipts, when supported | Crash-safe local writeback journal, ordered retries, retained conflicts and recovery. A local save can finish before the cloud acknowledges it. |
| Capabilities, display metadata and optional validated links | Mount status, pins and supported actions in GNOME Files, KDE Dolphin, Folio and Strata through the installed integrations. The optional Omarchy bar panel follows daemon status. |

Keep provider network calls outside SQLite transactions and shared filesystem
locks. Never open the host journal or implement a second cache. Read the
[engine architecture](architecture.md) for consistency and recovery details.

## Build a package directory

Place `manifest.json` beside the executable it names. Use this synthetic
read-only example as a starting point. Replace the sample origin with a
reviewed endpoint before connecting.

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

### PluginManifest

| Key | Type and contract |
| --- | --- |
| `protocol_version` | Required u32 equal to 1. |
| `provider_id` | Required `ext.<vendor>.<name>`. Both segments are 1–32 lowercase ASCII letters, digits or hyphens, beginning and ending with a letter or digit. Built-ins `onedrive`, `googledrive`, `dropbox`, `nextcloud` and `icloud` are reserved. Keep the ID stable across upgrades. |
| `display_name`, `vendor`, `plugin_version` | Required nonempty display strings. Version your own package independently. |
| `executable` | Required single filename. The schema accepts 1–128 ASCII letters, digits, dots, underscores or hyphens with an alphanumeric first character. Exclude `..`, arguments and paths. |
| `homepage_url` | Optional HTTPS page string or null. It grants no endpoint authority. |
| `capabilities` | Required `PluginCapabilities` object. Only `feed_mode` is required inside it. |
| `auth` | Required `PluginAuthSpec`, selected by `kind`. |
| `allowed_url_origins` | Array of exact `https://host[:port]` strings. Defaults to empty. Exclude credentials, paths, trailing slashes, wildcards, queries and fragments. |
| `allow_configured_https_origin` | Defaults to false. Enable only to add the user's reviewed HTTPS endpoint origin, for example for self-hosted storage. |

Unknown keys are rejected in the manifest, capabilities, auth and field
objects. Schema checks for filenames, display strings and URLs are packaging
constraints beyond Serde's string types. Always parse URLs again at runtime.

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

**Credentials.** With `kind` set to `fields`, provide the required `fields`
array. Each `PluginAuthField` has a unique string `id` and visible `label`.
The booleans `secret` and `required` default to false. Optional strings
`placeholder` and `default_value` may be omitted or null. Never include a
secret value in either. Mark tokens, passwords and private keys secret.
The CLI collects these separately from public configuration.

**Reserved OAuth example (unavailable in v1).** The wire variant requires
HTTPS `authorization_endpoint` and `token_endpoint` strings and a `read_scopes`
array of strings. `write_scopes` and `extra_fields` default to empty arrays.
This example only demonstrates the schema.

```json
{
  "protocol_version": 1,
  "provider_id": "ext.acme.library",
  "display_name": "Acme Library",
  "vendor": "Acme",
  "plugin_version": "0.1.0",
  "executable": "cirrove-library",
  "capabilities": {"feed_mode": "incremental"},
  "auth": {
    "kind": "oauth2_pkce",
    "authorization_endpoint": "https://login.example.org/authorize",
    "token_endpoint": "https://login.example.org/token",
    "read_scopes": ["library.read"],
    "write_scopes": [],
    "extra_fields": [{"id": "workspace", "label": "Workspace", "required": true}]
  },
  "allowed_url_origins": ["https://login.example.org", "https://library.example.org"]
}
```

### Pick the smallest capability set

Every flag defaults to false. Start with the feed alone. Add create and
replacement separately, then qualify each namespace action. Browser handoff
and native link creation have distinct authority. A manifest flag never
overrides a read-only handshake, user choice or remote denial.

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

## Implement the adapter in Rust

Use [cirrove-plugin-sdk](../crates/cirrove-plugin-sdk) from the matching
checkout. In a sibling project, point the dependency at
`../cirrove/crates/cirrove-plugin-sdk`. Its `protocol` re-export keeps your
handler on the same types as the host. For example, after checking the
handshake and binding a read-only account, build the response as follows.

```rust
use cirrove_plugin_sdk::protocol::{ResponseEnvelope, RpcResponse, PROTOCOL_VERSION};

fn accepted(id: u64) -> ResponseEnvelope {
    ResponseEnvelope {
        id,
        response: RpcResponse::HandshakeOk {
            protocol_version: PROTOCOL_VERSION,
            provider_id: "ext.acme.archive".into(),
            deletion: Default::default(),
        },
    }
}
```

Use the [Rust template and fault suite](PLUGIN_AGENT_SPEC.md) for framing
and dispatch. Keep one bounded writer for complete responses and keep the
reader available to process cancellation. Return `unsupported` for absent
features. Leave the default panic hook and HTTP debug tracing out of
production diagnostics.

### Walk one operation through the adapter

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

For example, after a 412 on replacement, report `Conflict`. Cirrove can
retain the local generation for `cirrove export-save` or, where eligible,
`cirrove keep-both` as a separate create. After a timeout following dispatch,
report `Uncertain` even if the session has disappeared. Only an unambiguous
pre-dispatch failure of a fresh create qualifies for `CreateNotSent`.

## Wire protocol v1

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

## Review the trust boundary

**Review third-party code and check that `/usr/bin/bwrap` is installed
and working before verification.** The CLI verifier, connection flow and
daemon startup use `AutoPreferBubblewrap`. If the Bubblewrap namespace
probe fails, `EnvironmentOnly` uses `env_clear()` and a private `TMPDIR`
without filesystem namespace isolation. The plugin then has your filesystem
access. Both modes allow network traffic. Verification runs the executable
before reporting the isolation mode.

A plugin runs third-party code and can see the credentials and bytes supplied
for its account. Review the publisher, source, build provenance, digest,
requested access and destinations before **verification or execution**.
Disclose those to the user before connecting. A malicious networked executable
can misuse its credentials even inside a filesystem sandbox.

- Check ownership, permissions and path components. Refuse symlinks, writable
  ancestors controlled by others and binary digest changes. Compare pinned
  SHA-256 in constant time before launching the checked executable.
- Design for Bubblewrap with private `TMPDIR` and no home directory,
  user mounts, desktop sockets, D-Bus or daemon files. Use the daemon's
  Secret Service broker. Never read shell profiles, cloud SDK credential
  files or other clients' state.
- Require verified TLS, bounded HTTP bodies, cancellation and timeouts. Parse
  scheme, canonical host and effective port for each endpoint, continuation,
  session and returned URL. Disable automatic redirects. Never forward a bearer
  header to a signed download. Validate provider-specific paths separately.
  The origin list guards URL use and does not firewall a subprocess.
- Keep secrets, cursors, checkpoints, prepared tokens, signed and sharing URLs,
  file content and provider bodies out of logs, errors and crash reports.
  Redacted RPC debug implementations do not protect extracted fields.
- Keep host receipt checks independent. Reject mismatched scope, identity,
  destination or revision even from a pinned binary. Require verified write
  consent and conditional support before any replacement.

## Verify, install and connect

In Cirrove 0.9.2, the [GTK4 window](desktop.md#external-provider-plugins) renders `fields`
forms for bundled and reviewed third-party plugins. Under **Connect a drive**,
use **Install plugin folder…** or `cirrove plugin install` for a user bundle.
Supply clear labels, mark every secret and keep defaults free of credentials.
If you return multiple collections, GTK4 asks the user to select one.
Users can rotate credentials on a saved drive and switch between read-only
and **Allow changes** where supported. `cirrove plugin verify` remains CLI-only.
`oauth2_pkce` is reserved and cannot sign in through either interface.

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

Verify before installing and repeat after any binary or manifest change.
Run all twelve [loopback cases](PLUGIN_AGENT_SPEC.md) with the packaged
executable. Record the version, digest, sandbox configuration, test counts,
failures and unsupported operations. Treat a passing verifier as a local
conformance gate. Report provider-specific evidence separately. Never test
cloud mutations without explicit authorization.

### Linux packaging

| Distribution | Layout and ownership |
| --- | --- |
| Suggested user location | `~/.local/share/cirrove/plugins/<provider_id>/`. Use user-owned private directories and executable (`0700`) and a private manifest (`0600`). |
| Distribution package | `/usr/lib/cirrove/plugins/<provider_id>/`. Ship root-owned directories and executable (`0755`) and manifest (`0644`), without group or world write access. |

Ship a regular executable and manifest together. Keep credentials, generated
checkpoints and account settings out of both locations. Avoid duplicate IDs
across roots. Publish the release digest and provenance independently.
Recheck trust on upgrade. Use the distribution package manager for
system-owned files. Removal alone cannot
revoke provider access.

## Study the S3 reference

The official [cirrove-s3](../crates/cirrove-s3) reference plugin uses
`ext.cirrove.s3`. Its targets are AWS S3, Cloudflare R2, Backblaze B2,
Hetzner Object Storage and MinIO. For each endpoint, separately establish
how it binds object identity across changes, paginates listings and enforces
conditions at final commit. A mutable object key alone cannot establish
immutable identity. Keep unproven operations disabled. Inclusion here makes
no live interoperability claim.

To verify the packaged system bundle as a non-root user, set the three
variables below for an authorized read-only test bucket. Enter the secret
access key at the prompt. Add `--secret-stdin session_token` for temporary
credentials. The example uses the default signing region `us-east-1`.

```sh
cirrove plugin verify /usr/lib/cirrove/plugins/ext.cirrove.s3 \
  --field "endpoint=$S3_ENDPOINT" --field "bucket=$S3_BUCKET" \
  --field "access_key_id=$S3_ACCESS_KEY_ID" --secret-stdin secret_access_key
```

## Study the WebDAV plugin

The second official bundle, [WebDAV storage](webdav.md)
(`ext.cirrove.webdav`, bundled in 0.9.2), demonstrates a configured HTTPS
origin and separate public and secret [fields](../crates/cirrove-webdav/manifest.json).
Its [loopback tests](../crates/cirrove-webdav/tests/plugin.rs) exercise
collection confinement, exact ranges, strong ETags and lost upload replies.
A path-derived item ID changes on relocation, so the plugin disables file
and folder moves and renames even if the server accepts `MOVE`.
It also disables `empty_folder_remove`. RFC 4918 collection `DELETE` is
recursive, and a new child may leave the collection ETag unchanged.
