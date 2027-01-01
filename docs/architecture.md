# Architecture

## Product contract and current boundary

Cirrove makes remote files usable through ordinary Linux applications. Cached
metadata should stay available when a provider is slow; file bytes arrive on demand.
The current implementation is a **writable preview under validation**. Accounts
whose verified OAuth grant allows changes mount read-write; read-only grants stay
read-only. Nextcloud binds the browser-issued app password to its originating
server and account, and a separate local opt-in enables writes within the
server's permissions. Native iCloud Drive preview connections use Apple web-session sign-in
and default to read-only, with a separate explicit write opt-in. The shared upload
journal and workers protect sealed edits, persist
resumable provider sessions through the keyring, reconcile uncertain attempts and
preserve conflicts. They have synthetic HTTP/crash coverage and bounded live
OneDrive and Google My Drive evidence, plus the
[bounded iCloud acceptance](benchmarks/icloud-full-integration-acceptance-2026-10-10.json)
shipped in Canary 2. Broader provider and long-session reliability remain outside
those claims. See
[durable local edits](adr/0002-durable-local-edits.md).

A cloud API cannot provide instant uncached access or complete local POSIX semantics.
The service reconciles metadata using incremental feeds or full snapshots. OneDrive Socket.IO
notifications now wake those feeds, while polling continues at 30 seconds by default
as a safeguard. A notification is a hint to fetch changes, not file content or proof
that the visible index is current. Provider delivery can itself be delayed; this is
not an instantaneous real-time guarantee. See [change notifications](adr/0003-change-notifications.md).

```mermaid
flowchart LR
    CLI[CLI: connect / status / desired state] --> Settings[Private account settings]
    CLI --> Auth[Browser OAuth / native Apple sign-in + keyring broker]
    Desktop[GTK account overview] --> Settings
    Desktop --> Status[Private status socket]
    Manager --> Status
    Apps[Linux applications] --> FUSE[FUSE projection]
    FUSE --> Engine[Per-account service]
    Engine --> Store[SQLite metadata and stable inodes]
    Engine --> Cache[Version-keyed disk blocks]
    Engine --> Provider[OneDrive / Google Drive / iCloud Drive / Dropbox / Nextcloud]
    Provider --> Auth
    Engine --> Host[External provider host]
    Host --> Auth
    Host <-->|v1 framed pipes| Plugin[S3, WebDAV or custom provider process]
    Settings --> Manager[Mount and worker manager]
    Manager --> Engine
```

## External provider plugins

Cirrove 0.9.0 includes the v1 platform. A provider with an
`ext.<vendor>.<name>` ID implements the [wire protocol](plugin-authoring.md#wire-protocol-v1)
in a subprocess. The [Rust SDK](../crates/cirrove-plugin-sdk) supplies the
framing and dispatch types. The [host](../crates/cirrove-plugin-host) adapts
the replies to the same engine used by built-in providers. FUSE, SQLite,
cache checksums, offline pins and journal ownership remain in Cirrove.
Each request carries an ID. A pair of big-endian lengths bounds the JSON
header (1 MiB) and raw payload (16 MiB) on stdin and stdout.

1. **Discovery and launch.** Check the manifest, owner, permissions and
   executable. The host checks the SHA-256 pin while staging the executable
   for each launch, including a restart. Core Linux packages supply the
   root-owned bundles under `/usr/lib/cirrove/plugins/` for `ext.cirrove.s3`
   and `ext.cirrove.webdav`.
   A digest alone cannot establish publisher trust.
2. **Isolation.** The host calls `env_clear()`, supplies a minimal environment
   and allocates private disk-backed scratch space. `RequireBubblewrap`
   refuses launch without usable `bwrap` namespaces. `AutoPreferBubblewrap`
   permits `EnvironmentOnly` fallback with the user's filesystem access.
   The CLI and daemon use the latter policy. Verification runs the binary
   before reporting isolation, so review it and check `bwrap` first. Network
   access remains available. The plugin must enforce its own HTTPS policy.
3. **Account binding.** Handshake binds the protocol, provider and account.
   The daemon brokers keyring access. Only the handshake and account
   verification requests can carry credentials, in the binary payload.
   Never log either frame section or child diagnostics. Validate the selected
   collection and root and check returned browser URLs against approved origins.
4. **Operations and recovery.** Keep plugin I/O outside SQLite transactions
   and shared filesystem locks. Publish the visible index and completed cursor
   together. Writes require separate consent, the operation capability and
   verified access. Replacement requires `write_replace_if_match` and a
   server-enforced commit condition. A child exit after dispatch leaves the
   outcome uncertain. Reconcile against the original identity before retrying.

The [0.9.2 GTK4 setup](desktop.md#external-provider-plugins) uses the same
plugin registry and connection service as the CLI. The window renders
`fields` from trusted manifests and offers a choice when the plugin returns
multiple collections. Credential rotation and enabling **Allow
changes** recheck the account subject, tenant, collection and root before
replacing the saved grant. Changing the endpoint requires a new drive.
Conformance verification stays on the CLI. Plugin `oauth2_pkce` is reserved.

The [WebDAV plugin](webdav.md) binds the account subject to the username
and normalized HTTPS collection URL. It walks a full snapshot and scopes
each type-prefixed relative item ID to that account and collection. Without
immutable IDs across `MOVE`, it refuses mounted relocation. Range reads,
replacement and deletion require strong ETags.

The [S3 reference](../crates/cirrove-s3) uses a bucket as the collection,
an optional prefix and paged full snapshots. A copy followed by deletion
changes object identity, so it cannot satisfy the journal's same-ID move
contract. Keep mounted relocation disabled. The [local verifier](plugin-authoring.md#verify-install-and-connect)
and [synthetic mount suites](compatibility.md#development-coverage)
exercise conformance and recovery. They cannot establish that an endpoint
enforces conditional writes. See [ADR 0017](adr/0017-external-provider-plugins.md)
for the security requirements.

## Allocated space in the mounted view

Mounted inodes preserve their logical file size (`st_size`) but report zero
allocated blocks (`st_blocks`). They project data stored elsewhere; they do not
own a second allocation. The private state directory accounts for downloaded
blocks (pinned and ordinary cache), metadata, pending edits and recovery payloads.
Counting those bytes again at the mount would duplicate local usage, potentially
once per alias. Pinning changes retention, not this allocation contract.

Thus `du` and file-manager allocated-space totals exclude remote content while
logical-size totals still include it. `du --apparent-size` intentionally measures
logical sizes. Zero allocated space on a mounted file does **not** mean the file
is online-only; use Cirrove availability/pin status for that. Attribute reporting
requires no content download, per-file cache scan or extra database query.

## Identity and linked libraries

An explicit OneDrive `item-access --groups` inquiry scans the same
permission pages for the direct grant and candidate directory groups.
For a paged result it [checks the listing again](compatibility.md#interpreting-onedrive-permissions)
before aggregating the latest expiry per candidate and role. During
the recheck each permission ID is paired with its reported inheritance
source. A change to the source drive or item invalidates the listing.
The comparison uses the current drive when the origin omits it and
ignores names. The origin IDs stay inside the adapter. A
101st eligible group discards the candidates without interrupting the
direct inquiry. The adapter returns a deferred membership lookup bound
to the selected item, account, drive and cancellation token. The service
checks retention first. Only the remaining optional budget can start
the tenant check and up to five sequential batches of 20 group IDs.
They share one deadline and one token refresh after a 401. Each batch
releases its request slot before the next. Responses must be complete
and contain only distinct IDs from that batch. The adapter checks expiry
again after the final response before selecting the strongest role.
The final location checks
still run if membership times out. The service never receives candidate
IDs or uses group evidence to qualify a deletion. A paginated listing
can still change between pages.

Role inquiries and permanent deletion use the same metadata read for
the selected item, intermediate folders and shortcuts. Each read checks
the reported SharePoint tenant against the connection. The service uses
checkout and pending update state only for the selected file. The route
reads leave the index and cursor unchanged.

For directory-backed Microsoft accounts, the same request expands
the list item fields. When available, the adapter binds the reported
rights to the item's tenant, drive, list entry and name. Only the
resolved target supplies the add, edit and delete flags to the client.
These observations stay out of the index. They cannot grant a write.
A reported lack of delete rights vetoes both confirmation and dispatch.
The path and scope can still identify a move source without exposing
a deletion target.

Before a local change on a writable Business or document library mount,
the service resolves the journal identity of each affected item. A local
object awaiting its first upload has no remote ID. The service skips
the remote read for that object. When an unacknowledged replacement has
taken an existing item's path, the journal follows the pending operation
base chain to the replaced remote target rather than checking the
retired or temporary source. For a remote item, a fresh observation
uses the resolved account, collection and item. Each read has a 2.5
second deadline. No journal or projection lock spans the lookup.
The service rechecks the local binding and resolved target after
acquiring the edit lease or at journal publication.

| Local action | Reported right checked |
| --- | --- |
| Create a file or directory | Add on parent |
| Writable open, pathname truncation | Edit on item |
| Rename a file in place with reported SharePoint rights | Edit and Delete on file, Add on current parent |
| Move across folders | [Edit and Delete on source, Add on destination](benchmarks/microsoft-folder-relocation-2026-12-24.md#cross-parent-results) |
| Replace another file by rename | Delete on source, edit on victim |
| Unlink or remove an empty directory | Delete on item |

Cirrove 0.9.0 enables mounted same-parent rename and cross-parent
move for ordinary OneDrive folders within one drive. The GTK4 SharePoint
site URL row exposes the library discovery available in 0.8.0 through
`cirrove connect --sharepoint-site`.
The selected drive and root IDs bind the mount. Discovery grants no rights.
The [kernel fixtures](../crates/cirrove-service/tests/onedrive_folder_relocation.rs)
check child identity across restart, stale versions and lost PATCH replies.
When a source rights mask is present, the worker checks [Edit and Delete
on the source and Add on the current parent](benchmarks/microsoft-folder-relocation-2026-12-24.md#individual-rename-rights-result)
even for a folder rename. [Direct Write on a child alone was
insufficient](benchmarks/microsoft-folder-relocation-2026-12-24.md#separate-grants-result).

An explicit negative returns EACCES. Missing flags, timeout, temporary
unavailability and throttling preserve local writeback. They do not
authorise a cloud request. The worker still applies the existing
dispatch checks. The local check does not revoke open descriptors.

FUSE modes describe local writeback. They cannot express separate add,
edit and delete rights on one directory. A [two-account test](benchmarks/microsoft-move-rights-2026-12-24.md#creation-result)
shows why the client must distinguish a local close from remote delivery.

The manager echoes the checked `item-access` request as `inquiry` on
success. For a move comparison the CLI supplies the source engine ID
as `expected_engine` on the second inquiry. The manager checks it
before resolving the destination and checks the active engine again
after network I/O. This comparison carries no authority for a write.

For writable OneDrive access inquiries and checked permanent deletion,
the manager captures the writeback projection revision before resolving
the path. If local publication advances during the remote checks, it
walks the path again using indexed data and the current projection.
The node, scope, traversed folders and shortcut route must still match.
A missing or over-limit cached listing stops the check. The mount root
uses the configured drive and root directly. The manager checks the
writer identity and revision again before returning the role or handing
off deletion. No projection lock spans a provider request.

A scope identifies the account, provider and collection. Graph collections
are drive IDs. The engine checks the account and provider even for local
status, recovery names and pins. Linked drives can share an engine. A pin
whose stored scope cannot be attributed to the engine stays in the store
and counts toward reserved space, but is omitted from the pin listing.

For file manager status, `paths-selected` takes a `selection` with
account, provider, drive, root, mount and label plus an ordered `paths`
array. The daemon checks every path against the selected mount before
and after resolution and requires the same engine throughout.
`paths-cached-selected` confines that lookup to the local index and
writable overlay. An empty path denotes the mount root.

The desktop sends `pin-selected` with the selected account ID, label,
provider, primary drive, root, mount path and relative file or folder
path. Files, Dolphin, Strata and Folio also send `unpin-selected` to release a pin.
Before and after path resolution, the service checks the active mount,
including any newly mounted child covering that path. It keeps the
same engine and checks the mount mode before applying the action.
A shortcut may still resolve into a linked drive. Clients never retry
these verbs as `pin` or `unpin` with older services. The selection binds
the mount. The item at the relative path can still change.

Item IDs are identity, while names and parents are mutable presentation. A shortcut
retains its target drive/item and target kind. Duplicate projections receive distinct
inodes, while cached bytes share the same remote identity and version. Directories
retain their inodes; regular-file inode keys additionally contain the content revision
and size to separate kernel pages belonging to different versions. A metadata-only
rename reuses the inode and bytes when a provider content tag is available. That
key shape has a cost nothing currently reclaims: every revision ever resolved
keeps a row, 312 bytes each and a third of the metadata database at 750,000 rows,
measured as [G8](adr/0005-namespace-memory.md).

Resolving an already allocated batch of inode mappings uses read-only queries.
Cached directory listing therefore does not reserve SQLite's writer merely to
return existing identities. Missing mappings still acquire an immediate writer
transaction and recheck every key after admission, preserving concurrent allocation
and duplicate-key identity. An actual-kernel fixture keeps a separate writer
transaction open while directory listing/stat completes within the navigation bound.

Graph packages, such as OneNote notebooks, are projected as read-only child containers.
They have neither a file nor a folder facet; treating that as a malformed entry would
abort a whole delta page or directory. This projection does not implement OneNote
editing or claim compatibility with native notebook applications.

The same provider-neutral parent-metadata hook expands generated provider
representations without teaching the engine Google item types. Google Docs,
Sheets, Slides and Drawings are read-only package
folders. The source package lists a browser link and available formats
without downloading content. A `.gdraw` folder offers SVG, PNG and PDF.
Drive shortcuts retain their own identity and a separate target reference.
An upload cannot use a shortcut ID as the file to replace.
Entering one format folder requests only that export through Drive's bounded
long-running download operation. The adapter checks the source version before and
after conversion, and derives each representation identity from account,
collection, source item and format rather than its path. Because repeated Google
exports of one unchanged source were not byte-stable, the child revision includes
the artifact SHA-256. The adapter hands those exact bytes to the service before
directory publication; the normal verified block cache then owns later reads.
Only generated format folders use a longer directory deadline; ordinary folders
retain 60 seconds. No network await occurs in the SQLite publication transaction.
The Google adapter rechecks a cached package once on its first open after each
service start, since a Cirrove update can add export formats without a remote
item change. The foreground recheck has a 10-second cap; a transient unavailable
or throttled response leaves the previous cached children readable. Other
provider packages keep their existing policy.

Generated artifacts may also provide an already validated, version-bound
`ReadSession` through `staged_content_session`, avoiding a whole-artifact memory
copy. Before directory publication, the service checks its exact scoped identity
and stages bounded 4 MiB ranges into the same checksummed block cache. Two
concurrent stagers limit transfer concurrency; provider reads happen outside
cache locks and SQLite transactions. The existing in-memory hook remains the
fallback. Partial or cancelled staging does not publish the new directory page;
completed cache blocks retain ordinary eviction/recovery semantics. Providers
must still support later reads after eviction. The iCloud on-demand adapter now
looks up representations for Pages/Numbers/Keynote candidates and projects only
Apple-confirmed packages as read-only containers. Opening one lazily stages an
archive with actual length and a digest-bound revision. Empty ZIP directory DOS
timestamps are normalized because Apple changes them between otherwise identical
exports; regular-file data/timestamps stay unchanged. A fresh adapter can refetch
that exact representation after cache eviction, with a 360-second content deadline.
Ordinary content requests have a bounded 300-second transfer budget within a
360-second complete-read cap; metadata and download lookups retain their separate
deadlines, and cancellation and final revision checks still apply. The normal adapter passed one complete
Pages read, offline FUSE remount and fresh refetch. Unknown bundle types, ZIP64,
aggregate private staging quota and native editing remain open. See the
[normal package adapter validation](benchmarks/icloud-native-package-adapter-2026-09-30.md)
for format/resource limits, failed hypotheses and live evidence.

Native iCloud WRITE staging has a separate four-file lifetime budget per account
`Engine`, retained by its `WriteContext`. Fresh and restored import/replacement
adapters, native removal adapters, replacement-admission Original verification
and their native handoff sessions share it. Explicit restore adapters share their
source pool and can accept the runtime budget. Each upload copy or
Original/Current/Trash verification archive is limited to 64 MiB, so their combined
logical payload capacity is at most 256 MiB within that runtime. Anonymous files,
detached blocking operations and HTTP body readers retain the reservation until
the last file owner closes. Pressure refuses immediately; package allocation
holds a reservation before its first mutation. The journal spool, local source
archive capture, read-artifact cache, filesystem overhead and kernel page cache
remain separate. Independent Engines, standalone sessions and processes have
separate budgets; this is not an aggregate account or host disk quota. See the
[native write staging ownership evidence](benchmarks/icloud-native-write-staging-budget-2026-10-03.json).

Generated package snapshots can also retain the exact source metadata that
produced them. For providers opting into source-change retry, cached listing and
child lookup compare that binding with locally observed source changes. A changed
source triggers one coalesced refresh; publication checks the source again in
its transaction. Unavailable or throttled refresh retains the previous complete
snapshot for offline reads; disappearance or incompatible reclassification does
not turn it into current content. This detects observed changes, not unobserved
remote edits. Unchanged explicit content revisions avoid regeneration on ETag-only
updates. Metadata schema8 retains legacy package classification separately from
trusted source bindings; classification alone cannot change another provider's
delta invalidation policy. See the
[source-binding regressions](benchmarks/icloud-generated-source-binding-2026-10-01.md).

Discovery follows indexed ancestry and starts one delta worker per linked drive.
Reachable roots are persisted; obsolete subscriptions are removed only when the
remaining reachable scopes have complete indexes. Discovery stops at duplicate roots
and limits traversal to 256 roots. Projected ancestry detects cycles and excessive
depth. Invalid/cyclic entries currently produce generic projection warnings; polished
per-entry UI feedback is future work.

Each active feed owns its displayed health. Removing a feed cancels its
worker and drops the status under the same lock. A replacement for the
same collection gets a new cancellation token. The store checks the old
worker's token again after acquiring the database write gate so a queued
status update cannot overwrite a newer worker's record. Status updates
release the feed lock before waiting for SQLite. Transition logging compares
completed polls so an unchanged failure stays quiet and recovery is logged once.

A mounted OneDrive account reports `linked_updates_unavailable` when the
primary feed is ready and the only failures are unavailable linked feeds.
The window and tray receive this state through the existing account status
and event fields. The service keeps mount errors and sign-in failures ahead
of this warning. An unavailable feed can mean either a denied request or a
missing resource, so the warning makes no claim about individual file access.

A failed linked-drive feed does not stop the primary drive. Cached metadata remains
last-known data. A folder shared without permission to enumerate its entire backing
drive may need foreground directory requests; this case is not claimed as verified
until tested with a real tenant. A cache is not proof of current remote authorization.

### Offline pin downloads

Pin admission keeps the larger of two amounts outside the reservation
budget. The first is ten percent of the configured cache with a 32 MiB
floor. The second is the staging capacity for streamed reads plus one
4 MiB block and its 32-byte digest. A small allowance can leave zero
pinnable bytes. Existing reservations survive a lower limit. The service
reports zero free pin space when existing reservations exceed that limit.

The minimum reservation covers the stored size of all selected indexed
files. A larger explicit minimum can reserve extra space. The folder job
tracks logical bytes separately so neither digests nor extra space count
as bytes to download.

An active download holds a temporary reference for each block until
the engine publishes its durable pin registration. Overlapping downloads
hold separate references. Eviction takes a snapshot of both temporary
and registered blocks. Reads from memory must restore a missing disk
copy before the block can be counted. Registration and cache publication
locks are released before provider I/O.

When a range request fails, the job reports failure and registers only
completed blocks. The incomplete file does not count as finished. An
explicit stop releases the job's pin. An interrupted process can lose
temporary references before the durable registration. On startup and
during eviction, the disk total already includes resident pinned blocks,
so only the unfilled part of the reservation is subtracted from capacity.

## Mounted iWork document presentation

Confirmed iCloud Pages, Numbers and Keynote PACKAGE entries are presented as
single regular files by FUSE. The adapter retains its protected source container
and version-bound generated archive as separate internal identities; a filename
extension alone never changes a folder or a DATA file into a package. Other
providers' export containers and iCloud app containers keep their directory view.

READDIR publishes document types without downloading archives. Resolving a
selected document's attributes materializes its canonical archive when necessary,
so its file size describes the actual readable bytes rather than Apple's logical
package size. Consequently a file manager that stats all listed documents may
hydrate those documents. Existing artifact limits, transfer reservations and
verified block caching still apply. Read-only document inodes include the source
revision, while open handles retain the exact internal archive identity.

Mounted unlink uses the existing exact-account/item/revision native Trash
admission and durable journal, never recursive deletion of generated contents.
It moves the original document to iCloud recovery. Native rename/move and atomic
replacement at the containing folder remain refused; this presentation does not
claim arbitrary Linux editor compatibility. Explicit native replacement/recovery
commands remain available. Ordinary filesystem deletion does not request a
provider's permanent-delete API, even if a file manager labels its local action
“permanent”.

The isolated native archive probes explicitly retain their directory presentation
through validation-only constructors (also exposed to integration fixtures by
`test-support`). Their canonical-archive atomic-save and
multi-generation recovery tests keep exercising that route; it is not the default
account mount or proof of atomic editor replacement through the document view.
The ordinary document view separately exercises in-place save through the native
HTTPS coordinator and preserves readers admitted before native edit preparation.

## Atomic metadata and foreground observations

Each collection has an optional provider notification session, independently of its
delta worker. A bounded generation signal retains hints received during a refresh.
The worker consumes the generation before starting network work and coalesces bursts
with at least 250 ms between refresh starts. Failed refreshes retain their backoff;
push cannot bypass Retry-After. A single coalescing discovery task prevents push
bursts from accumulating linked-library discovery tasks. That task shares the store
with every feed, so a transient store failure is retried on its own schedule, one
second doubling to one minute and reset by success. Waiting for the next successful
poll instead would hide a linked drive for that whole interval, and permanently once
the feed stops succeeding, because only a successful poll notifies discovery.

OneDrive obtains the signed Socket.IO endpoint through authenticated Graph, then
uses a separate Rustls WebSocket connection without Graph bearer headers. Engine.IO
heartbeats detect silent disconnects; namespace acknowledgement is required before
reporting connected. The service retries failed subscription attempts and each
successful connection requests a catch-up delta. A healthy session renews after
50 minutes. Message/frame limits and cancellation bound socket work. Connection
state is visible per feed in the status response; it is separate from metadata
freshness. An isolated business-drive check passed the actual renewal and a new
notification afterward; personal accounts and recovery after suspend/network loss
remain live validation gates.

The store stages paginated changes and advances the continuation in one transaction.
Visible nodes and the completed cursor change together only on the terminal page.
A replacement baseline is built alongside the last visible index. Interrupted work
resumes; an expired cursor does not immediately empty a usable directory tree.
Providers without a change feed can declare full-snapshot rounds. Each new round
starts a replacement baseline, while a failed or interrupted round resumes its
staged pages instead of discarding them. A completed snapshot cursor is never
passed back as an incremental cursor. This shared contract is groundwork for the
experimental iCloud adapter; it does not establish complete iCloud enumeration.

Cold foreground listings are atomically recorded separately from the delta index.
Metadata schema 4 introduced a persistent logical revision before each network
observation and feed round; completion wall time is used only for age reporting.
Publication checks the observation's ticket against intervening commits for that
item, its affected directories and its scope. A superseded response yields the
current committed view. If a complete directory view is still unknown, the engine
retries from the first page, at most three times within the total listing deadline.
An item with no current view returns ESTALE rather than discarded metadata.

An incremental round invalidates older observations for changed identities and
their affected parents; an empty or unrelated delta keeps fresher directory
listings. A replacement baseline removes observations whose requests started
before that round. Observations started afterward remain visible across its commit.
Single-item observations overlay cached directory snapshots, including both sides
of a move. A complete listing's absent children are hidden by separate negative
observations; this does not remove rows from the committed delta baseline or claim
that an absent item was deleted remotely. Later observations or feed rounds can
supersede that absence. Directory reads use one database snapshot so their base,
positive observations and negative observations agree.

A single-item NotFound response uses the same ticket ordering. It hides the cached
entry without modifying the completed baseline. A newer positive observation or
complete parent listing supersedes an older NotFound response, so a delayed failure
cannot remove a file that a later request has already observed.

The schema migration preserves existing metadata and seeds the logical clock from
legacy ordering values. The observation database remains separate from the upload
journal. This ordering prevents local publication races; it cannot establish a
globally consistent snapshot across an eventually consistent provider's endpoints.

Metadata schema 5 stores directory snapshot entries as individual indexed rows,
replacing a single JSON array per directory. Reads merge snapshot/index rows and
newer item observations in name/identity order within one read transaction. The
Store visitor decodes one node at a time; tests check that both query paths use
their ordering indexes without a full-directory sort or unrelated-row scan.
Other connections can publish while this reader retains its consistent snapshot.
For a cached read-only OPENDIR, Engine now passes this iterator directly to a
blocking snapshot builder. Projection and persistent inode assignment use batches
of 128 nodes and a separate WAL writer connection; the complete listing is not
retained in a vector. After the first meaningful batch is flushed, the read-only
handle can consume its immutable prefix while the builder continues. Later batches
publish at roughly 1,024 entries. READDIR waits asynchronously at an unfinished
frontier, then performs bounded positioned reads on blocking workers. EOF requires
a successful complete metadata read and final flush; a later failure or abandoned
producer reports an error instead of silently shortening the listing. Closing the
last handle and in-flight reader cancels further construction. Writer and readers
jointly retain the existing snapshot reservation until their files close. Cached read-only LOOKUP also uses the name indexes directly,
decoding only the first matching identity. It shares directory visibility and
observation ordering with READDIR, including renamed, moved and absent entries.
An unknown directory is fetched through the existing coalescing gate; a known
absent name returns ENOENT without a provider call. A completed feed can
omit a shared folder below a private parent. When a folder exists only
as a foreground observation, LOOKUP and READDIR require a directory
snapshot before reporting absence. An empty snapshot is sufficient.
See the [filtered OneDrive trial](benchmarks/microsoft-shortcuts-2026-12-24.md#first-open-results).
Duplicate names retain the
listing's identity tiebreak and can require work over matching stale observations.
First-time directory fetches and active-directory refreshes now stage each provider
page in a connection-owned [SQLite TEMP database](https://www.sqlite.org/tempfiles.html#temp_databases). No main-database transaction or
read snapshot spans a network await. After the terminal page, one immediate
transaction validates the observation ticket and returned identities, compares
canonicalized nodes against the visible directory, and publishes positive/negative
observations, directory rows and revision marks together. It preserves moved items
elsewhere and the completed delta baseline/cursor. Superseded responses return a
status and trigger a committed reread, never a cloned provider list.

Each account admits two builders. Each has a 512 MiB TEMP database page limit and
2 MiB suggested page caches for the main and TEMP databases. Input is limited to
256 MiB of serialized nodes/cursors, 16 MiB of serialized nodes per provider page,
1 MiB per node, 16 KiB per cursor and 65,536 pages. Duplicate identities, repeated
cursors, invalid parents and incomplete listings fail closed. TEMP comparison rows
and indexes share its page limit; rollback journals, SQL transient files, the main
metadata database/WAL, filesystem blocks and kernel page cache are additional.
These limits do not promise a fixed whole-process or physical-memory ceiling.
The provider adapter must also bound each received page before constructing nodes.

The Linux bundled SQLite TEMP database uses private, unlinked files. Connection
close or process termination releases those descriptors; no persistent staging
schema or recovery cleanup is needed. Startup refuses SQLite builds that force
TEMP storage into memory. A cancellation/deadline progress hook interrupts bulk
SQL; blocking tasks retain admission permits and are tracked through shutdown even
if their asynchronous waiter is dropped. The total fetch deadline remains 60
seconds, including up to three retries of superseded unknown listings. Publication
notifies invalidation from the blocking worker after commit. Linked-feed discovery
reads committed rows and retains at most 257 distinct targets, processing up to
256 with a warning on truncation, matching the existing discovery bound.

The compatibility `children()`/`publish_directory()` APIs and writable local-overlay
lookup/projection still collect lists. Those consumers, large-directory first-entry
latency acceptance, view payload budgets and long-session memory remain open gates.
Long-lived read transactions also retain WAL history until released; the visitor
is for bounded local work, never network waits or idle open directory handles.

Schema upgrades recheck the version under the writer lock and commit all migration
steps, validation and the new version together. Invalid legacy arrays, duplicate
entry identities or an unusable metadata clock fail without losing the old schema
and data. Concurrent opens and rollback across schemas 3 and 4 have regression
coverage. Schema 6 adds a covering revision index for invalidation marks. Binaries
supporting earlier schemas reject schema 6; deployment rollback must preserve a
compatible metadata backup rather than attempting an in-place downgrade.

Metadata schema 9 records each protected cache block under every pin
that fetched it. The key is the serialized scope, pin item and block
key. A recursive pin and a direct pin can share the same bytes across
two shortcuts. Each retains its reservation. Eviction uses the union
of protected block keys, so a physical block counts once. Replacing
or releasing one pin affects only its own rows. Migration copies the
recorded owners in the same transaction as the schema version.

The initial WAL transition retries SQLITE_BUSY within a three-second total
deadline before beginning migration. Concurrent journal-mode lock upgrades can
return BUSY without invoking the configured busy handler, as described by
[SQLite](https://www.sqlite.org/c3ref/busy_handler.html). Only that autocommit
initialization step is retried; existing current-schema databases do not reserve
a writer or repeat journal-mode changes when opened. Persistent contention still
returns an error, and the normal per-operation busy timeout is restored afterward.

Reading a directory registers a 60-second activity lease. Each account retains at
most 32 recently used directories and has one revalidation worker, with at least
two seconds between listing starts. A successful listing becomes due again after
five seconds; multiple directories share that budget, so this is not a five-second
freshness guarantee. Background checks do not renew their own lease. The service
knows filesystem activity, not whether a file-manager window stays visible.

Cached listings return immediately while that worker fetches updates. Per-directory
gates coalesce cold foreground work with background checks. Unchanged results do
not emit another filesystem invalidation. Backoff survives repeated directory use;
throttling and authentication failures also postpone other background listings in
the account. Status exposes active, refreshing and delayed directory counts.
Directory fetches have a 60-second total deadline and repeated-cursor/entry limits.
Each listing can require multiple provider pages. The single worker can use one
of the existing foreground metadata slots, leaving capacity for other navigation;
it never starts content downloads. This behavior is shared by provider adapters.

SQLite uses WAL and FULL synchronous mode. Network awaits never occur inside its
transactions. Database work runs on blocking workers. Shortcut discovery starts
at a partial index of actual links and follows their ancestors, so an idle poll
does not walk every file in a large library. Batched inode assignment avoids a
separate database transaction for every directory entry.

## Authentication and ownership

Microsoft authorization code flow uses PKCE S256, random state and nonce, a bound
loopback callback, explicit account selection and validated RS256 OIDC claims.
Issuer, audience, tenant, expiry and nonce are checked before an identity is accepted.
The CLI displays the verified identity and selected drive before saving it.

Non-secret configuration is atomically written and fsynced. Tokens are stored in a
Cirrove-labelled Secret Service item over an encrypted session, never in the metadata
database. Secret writes are explicitly set and read back through a fresh encrypted keyring
session before reporting success. A mismatched readback gets at most three write
attempts; lock and transport errors return to the caller. The shared account broker
serializes refresh, checks the refreshed Graph identity and persists rotation before returning a new access token. Delayed 401s
invalidate only the rejected token, not a newer grant.

On initial OAuth credential lookup, a keyring read error leaves the broker
empty and returns a retryable availability error. The next attempt reads
the keyring again. A successful lookup with no entry requires sign-in.

A daemon ownership lock prevents competing managers. Per-account leases cover its
worker and filesystem lifetime. Reauthentication first disables that account and
waits for its lease. It verifies the same identity before replacing credentials.
Other accounts keep running. A killed login command can leave that account disabled;
`enable` is the explicit recovery action.

Native iCloud session snapshots keep cookie lifetime metadata inside the sealed
snapshot. New response cookies record receipt time and absolute expiration;
restoration replaces finite positive `Max-Age` with absolute `Expires` and replays
elapsed entries as deletion tombstones in their original order. Receipt times
use whole seconds, allowing at most one second of early expiry. Legacy snapshots
have no original receipt time: a separately labelled first-restoration anchor
becomes durable only after a new snapshot is saved. Normal configured iCloud
accounts now persist changed cookies after a successful scheduled root poll,
under the shared account-ownership lease. An explicitly owned SDK constructor
uses the same writer; unowned constructors, injected providers and recovery-only
startup remain memory-only. The writer verifies its original key and snapshot
binding and does not recreate removed state. Loading unchanged legacy ciphertext can still re-anchor its relative lifetime; no file
timestamp is treated as authoritative. Local cookie expiry is distinct from
Apple's server-side grant expiry and does not prove expired-session recovery.

## Transport, responsiveness and content consistency

Persistent reqwest clients reuse connections. Authenticated Graph requests do not
follow redirects; continuation URLs must stay on the configured origin and drive.
Signed downloads use a separate client without Graph bearer headers. Provider bodies,
tokens, signed URLs and opaque cursor material are excluded from application errors.

Per account, there are four foreground metadata slots, four content slots, two
upload slots and one background metadata slot. Transfers cannot occupy directory
request slots. Upload fragments are bounded to 5 MiB and use a separate client that
neither follows redirects nor sends Graph bearer tokens to session URLs.
For a fresh replacement of 1 byte to 320 KiB on a drive other than the
mounted drive, the worker can supply the sealed payload at the start.
The adapter checks the byte
count and SHA-256, then confirms the target identity, ETag, checkout,
tenant and retention policy. Only a Business target with positive
matching tenant evidence uses a conditional Graph content PUT in this
path. A successful response must identify the original file, parent
and name, the intended size and a different ETag. Uncertain replies
require reconciliation. See the [Business trial](benchmarks/microsoft-conditional-content-2026-12-24.md).
The decision precedes dispatch. A failed session never triggers a
second transport and existing session checkpoints retain their protocol.

OneDrive replacement sessions use the upload slot for a Graph metadata
read before each fragment and again before final commit. The original
drive, item, ETag and ordinary file type must still match. The name and
parent must match the session's initial observation. After session loss,
a replacement with the original ETag must match the saved location during
reconciliation and again before opening another session. The worker keeps
the old checkpoint until it saves the new one. An inconclusive inspection
cannot authorize a new replacement session. For a new file
the worker reads the parent in its own drive before opening a session and
before each fragment, including after resume. Empty files need only one
metadata read before the conditional PUT. The worker checks the parent
for a create and the existing item for a replacement.
For replacements the same read requests publication and SharePoint IDs.
On directory accounts, the worker also requests the SharePoint list
item and its permission mask in these metadata reads. A verified denial
of Edit stops a replacement, including a resumed fragment or final
commit. A failed replacement retains the permission reason and stage.
Only a verified absence of Edit sets the optional journal flag
`missing_edit_right`. Older rows and generic refusals omit it. It
describes the current step, never earlier ranges or the whole session.
A denial of Add stops a create. Before a queued rename, move
or recycle, the worker checks Edit for a same-parent rename. For a
file with reported rights it also checks Delete on that file and Add
on the current folder. It checks Delete on
the source for moves and recycling, and Add on a move destination.
The worker uses the same item binding checks as the access inquiry.
An omitted mask leaves the existing policy and conditional requests
in place. A malformed or mismatched mask stops dispatch.
A reported checkout must match the connection's Graph user and any
reported tenant. A published file with a checkout user UUID is held
even if that ID matches. Only the checkout level permits a match.
Business and library mounts check this in the existing admission read.
Queued relocation and recycle operations request publication on the
existing source probe and reject an unmatched checkout before dispatch. An unresolved checkout stops the transfer until an
explicit retry. The holder is compared in memory and excluded from
journal checkpoints, requests to the upload session and diagnostics.
The same comparison supplies `checkout_blocks_replacement` on explicit
`item-access` replies for checked-out versioned files. Absence of the
field conveys no decision. The diagnostic is never reused at dispatch.
The configured manager uses one OneDrive adapter per running connection
for both reading and writing. Reopening its writer on remount preserves
the request budget, token broker and 429/503 retry interval while opening
a new journal context. Another connection has its own adapter.
Graph metadata and write requests check the interval before and after
token acquisition. Session ranges and Business or library commits check
again after reading the destination. A request already in flight can
still finish after another request starts the interval.
The scheduler distinguishes authentication, permissions, missing items, expired
cursors, throttling and transient failures, and uses bounded backoff with jitter.

Content cache keys include account, drive, item, version, size and block offset.
Blocks are at most 4 MiB, while an individual read result is capped at 8 MiB. Four
loaders and eight in-memory cache blocks bound content buffering independently of the
remote file's total size; namespace and outstanding application buffers add memory.
A small failure cooldown prevents coalesced failures from becoming a retry storm.

Each uncached Graph range currently uses metadata checks before and after download.
The shared content cache also bounds each provider range call to 30 seconds and
observes cancellation even when an adapter ignores its token. The local cache
publication afterward is awaited rather than abandoned by that provider deadline.
The content revision and size must match the opened version. Cirrove prefers Graph's
content-only cTag and falls back to eTag when absent; the two tag namespaces are
distinct in cache keys. Response range and byte count are
validated before publication. This favors version consistency but adds **two Graph
metadata requests per uncached block**. Removing this request amplification is an
explicit OneDrive 1.0 gate: [read-session efficiency](adr/0004-read-session-efficiency.md)
specifies shared version-bound sessions, bounded transfer windows and validated
renewal. A developer-only conditional-session prototype is now implemented;
ordinary accounts still use the conservative path. A changed file yields ESTALE
instead of mixing observed versions.

The cache coordinates optional provider-neutral read sessions keyed by scope, item,
content revision namespace/value and size. It retains at most 64 entries, evicts
idle entries after 60 seconds on subsequent use, and never evicts in-flight entries.
If every slot is active, another identity uses the bounded original read contract.
Session creation coalesces without keeping the residency map locked during I/O.
Existing versioned disk blocks and publication/recovery rules are unchanged.

The experimental OneDrive session establishes its first range with the existing
Graph before/after checks. Both responses must still identify an ordinary
file with the selected revision. A package, a shortcut or a malformed file
field fails this check. The session then retains the content origin's own strong HTTP ETag.
Later ranges and streamed windows send If-Match and check the effective resource,
returned strong tag, exact range, identity encoding and body length. A rejected/expired URL, changed
resource or changed validator triggers coalesced revalidation of the original
Graph identity. This also permits metadata-only origin-tag changes without leaving
an unchanged content revision permanently stuck. Setup failures share a short
cooldown. Each transport binding has a 60-second lease; the account's existing
content budget, cancellation and provider cooldown remain shared. Initial weak or
missing validators use the original before/after path. Transport URLs and tags are
not persisted or exposed in diagnostics.

Renewal depends on the same Graph revision evidence as initial setup; it is not an
immutable-version API or a transaction across Graph and its content origin. Neither
a signed URL nor a matching ETag across different resource URLs alone proves that
association. Real mutation, URL-expiry, revocation and Personal-account acceptance
are still required before enabling this path in normal accounts.

Experimental sessions optionally stream windows into a caller-owned staging sink
after the first validated read. Strong bindings use the same conditional validation
as ranges, without per-window Graph calls. A rejected or expired binding renews
through the requested window itself: Graph before, one body, Graph after. Ranges
and windows share the renewal gate and failure cooldown. A body or sink error,
cancellation or lease expiry after streaming starts discards the entire window;
a replacement download is never appended to a partially written sink. Weak or
missing validators retain the conservative before/after Graph checks per window.
The first cache miss still fetches one 4 MiB block (or the remaining shorter file). Sequential misses can then grow windows through 8, 16,
32 and at most 64 MiB. Sparse access resets growth. Observed transfer speed caps
growth to a five-second target; this is a sizing hint, not a latency guarantee.
The existing 30-second cache-provider deadline remains. Abandoned or failed windows
reset prediction to small reads; overlapping requests share staging while unrelated
ranges/files can proceed independently.

Staging reserves up to one quarter of the configured cache allowance, rounded to
4 MiB units and capped at 128 MiB. If that would provide less than 8 MiB, windows
stay disabled. The remainder is the persisted-block quota. Reservation exhaustion
uses exact-range reads rather than waiting for another file's window. Existing
single-block publication overhead remains separate from this staging bound.
Temporary files are anonymous/unlinked and are not restart state. Blocking writes
retain both the file and its reservation after their async caller is cancelled.
Adapters deliver at most 64 KiB per sink call. The service computes per-block hashes
while streaming, validates each staged block when reading it, then uses the normal
durable checksum/publication path. No staged byte is readable until the adapter
has validated the complete window against the original content identity. Failure
never promotes partial content into the cache. Uploaded/local working data is not
part of staging and cannot be removed by its cleanup.

A synthetic 1 GiB test now runs the actual OneDrive HTTP adapter through the shared
disk cache: 40 Graph requests and 20 content requests, compared with the previous
512/256 conservative cost, with exactly 1 GiB downloaded. This closes the narrow
sequential-window amplification fixture. Actual-kernel fixtures also verify
overlapping reads, cached navigation during paused windows, failed final validation
and cancellation with open descriptors. Real provider windows, wider application
load/latency and the recovery matrix remain open. Strong conditional windows now
combine two Graph setup requests with twenty content requests for the same mounted
1 GiB workload; they retain staging overhead rather than claiming universal latency
improvement. See
[the measured record](adr/0004-read-session-efficiency.md#bounded-sequential-window-fallback).

Blocks have SHA-256 checksums. Temporary bytes and the containing directory are
fsynced before publication is indexed. Startup removes interrupted temporary blocks,
accounts for orphaned publications and enforces quota. Corrupt blocks are fetched
again. Cached data survives restart, but unpinned blocks may be evicted: this is not
an offline-availability guarantee.

## FUSE and lifecycle

The pure-Rust `fuser` adapter uses the Linux FUSE protocol and `fusermount3`, without
libfuse development headers. Callbacks dispatch work to Tokio and keep namespace
locks short. Directory handles have stable listing snapshots. File handles bind a
content version. Ordinary read calls use kernel direct I/O. Mount initialization
requires `FUSE_DIRECT_IO_ALLOW_MMAP` to support shared read-only and private mappings;
mapping pages occupy kernel/application memory in addition to Cirrove's block cache.
The disk quota is not a limit on total kernel or application memory.

Metadata commits invalidate known paths and attributes. Pages of an older file inode
remain associated with that revision, so an existing mapping never silently reads
bytes from its replacement. An uncached old block cannot be retrieved after the
provider changes that file: reads return ESTALE, and a failing mapped page fault may
deliver SIGBUS to the application. Historical-version downloads are not implemented.
Already cached old bytes remain readable while retained; cache eviction is still
possible. This does not guarantee indefinite snapshots of open files.

The filesystem admits at most 1,024 content requests and runs 32 at a time. Additional
admitted reads await capacity asynchronously for at most 30 seconds; queue expiry is
ETIMEDOUT and admission overflow is EAGAIN. Account cancellation releases active and
queued reads with ENODEV. Content loaders remain limited to four. Metadata requests
have a separate 128-slot budget, so content contention does not consume those slots.
Open directories store their immutable listing in two anonymous temporary files
under the account state directory: compact inode/kind/UTF-8-name records and an
offset index. READDIR cookies are ordinal positions. Positioned reads use at most
1,024 entries and 64 KiB of encoded data per page, with additional bounded index
and decoded-name buffers. They do not share a mutable seek position. Only the
parent and grandparent routes retain full views; plain listing children are not
copied into the mount-wide map or assigned kernel lookup references.

Each mount reserves at most 256 snapshots and 256 MiB of logical data/index bytes,
separately from content and pending-edit storage. Admission returns EMFILE or
ENOSPC instead of exceeding those limits. Physical blocks, filesystem metadata,
SQLite buffers and kernel page cache are additional. Failed or cancelled builders
are never published. RELEASEDIR removes the handle under a short map lock and
closes files on a blocking worker; in-flight readers retain their own references.
The final reference closes anonymous files, also on process exit, without a
restart orphan sweep. An idle handle holds no SQLite transaction. Snapshot
construction still takes work proportional to directory size before the first
entry is returned; bounded resident buffers are not a latency guarantee.

LOOKUP and namespace operations still
publish their resolved views there. File and directory views now retire after the
kernel has released its lookup references and no open file, directory snapshot,
in-flight operation or child view retains a shared residency token. Entry/create
replies acquire references before delivery;
single and batched FORGET release them. Checked accounting preserves an affected
view on underflow/overflow. A deferred collector examines at most 4,096 queued
candidates each second; it never awaits network or storage under the namespace lock.
Replacing an existing inode's visible path preserves its earlier clones' token.
Every projected child also owns a parent residency lease: the retained parent's
entry protects the rest of the ancestor chain. Old and new clones retain their
respective parent leases after a move. Parent validation rejects missing parents
and cycles before updating the map. Callbacks capture parent views before async
dispatch, so a queued operation still has its ancestor route after kernel FORGET.
The root remains resident. This preserves directory '..' and local-edit ancestor
capture while unused directory chains retire through the bounded collector.

Resolved views share immutable scope, alias/ancestry vectors, presentation names and
node payloads through reference-counted ownership. Ordinary file siblings reuse their
parent's scope and route vectors; folder/shortcut projection copies a route only when
extending it. Open or in-flight view clones share those immutable values while keeping
their own parent residency leases. Changing a local binding or refreshing a view
replaces or detaches its payload, preserving older clones. The reverse invalidation
index shares target scopes, and notification batches retain shared names. No global
intern table extends their lifetime. Provider/journal boundaries still receive owned
records, and persistent inode-key serialization is unchanged; this requires no schema
migration. Publication can reuse an exactly equal node/scope from up to eight
already-live identity projections, so duplicate aliases can share immutable payloads
without an additional intern table. Names share only when equal; aliases retain their
own routes, inodes and residency/parent leases. Different revisions or metadata do
not reuse a payload merely because their item identity matches.

The ordered namespace map also supplies full invalidation traversal, replacing the
separate all-inodes set and per-entry boxes. Reverse-index item strings have unique
ownership instead of unused reference-count headers. Node keeps its optional remote
link target in a box, so ordinary file/folder nodes do not carry space for an absent
link descriptor. Its serialized JSON, identity and completed-cursor semantics are
unchanged. Sharing and layout compaction reduce duplication but do not evict live
payloads, implement a resident byte budget or bound RSS after allocator retention.

Actual-kernel tests cover deep paths, duplicate linked-drive projections, open
files, continued directory snapshots across rename, and offline inode-preserving
revisit after reclamation. They do not prove arbitrary large-library capacity.
Metadata invalidation now reads committed scope/item/directory revision marks through
a covering index. Each read returns at most 256 marks under a 64 KiB payload budget;
a single larger mark, up to 1 MiB, occupies a page alone. A captured upper revision
and an ordered continuation allow short independent read transactions. Marks
superseded during paging are read in the next round; a replacement feed retains a
newer scope mark. Database identity changes or invalid streams trigger a conservative
full recovery sweep with retry, rather than advancing past failed work.

Live projection indexes include target identities and shortcut source identities,
including distinct aliases and content-version inodes. Item changes select only their
live projections; scope resets select that scope's projections. Directory-content
marks refresh directory attributes without invalidating the directory's own name,
which would discard its unchanged child dentries. Item marks still invalidate names
for rename/deletion. The root's synthetic attributes remain exempt. Old file mappings
retain their pages. Kernel notifications happen after releasing the namespace lock,
in batches of at most 128 indexed entries and 64 KiB of names (a single larger name
can occupy a batch alone). Index entries retire with their corresponding views.

A watch generation coalesces wakeups without losing events received during work.
Local-write and explicit recovery notifications request a full sweep, also paged
through the live index. Experimental writable mounts also use full sweeps for
remote metadata: their durable local IDs can differ from provider IDs, and provider
bindings belong to the writeback projection. Initial mount startup captures a revision
position before its initial full sweep so later changes remain pending. The index adds memory per
live projection; it does not establish a view-payload byte budget. Failed reply
delivery can still retain conservative references because the FUSE wrapper does
not expose delivery results. Remaining collection paths, further payload compaction/reconstruction,
cancellation accounting and sustained invalidation-load acceptance remain part of
the explicit [500,000-file and long-session gate](adr/0005-namespace-memory.md).

This first projection has read-only permissions and rejects write opens. File-manager
thumbnail generation still causes real content reads; reserved metadata capacity
prevents those requests from consuming folder-request slots. Thumbnail policy,
pinning and per-file status presentation remain later desktop work.

The manager retains running accounts if settings or mount-state observation fails.
Every mount attempt checks for an empty real directory outside other FUSE mounts.
It never mounts over local files deposited after an ejection. Enabled accounts are
remounted after accidental ejection; `disable` records an intentional unmount.
Shutdown cancels and awaits workers, then unmounts and joins FUSE sessions.

The mount root currently has fixed synthetic attributes. Metadata notifications
invalidate projected child entries, but do not invalidate that root inode: an
invalidation racing its first GETATTR can discard the initial ownership/permission
reply. Directory handles do not request kernel readdir caching. If root attributes
become mutable, their refresh needs an initialized-root lifecycle rather than
reintroducing that startup race.

Linux lazy unmount leaves the kernel connection alive while an application retains
a file or directory descriptor. Cirrove therefore retains its own connection's
FUSE control descriptor when mounting, detaches the mount, disconnects that kernel
connection and joins its request threads. The control identity comes from the
session's device fdinfo, or the exact owned mount's device number on older kernels;
it is never rediscovered by path at shutdown. Acquiring the control descriptor is
a mount prerequisite, and missing control access is reported explicitly. This
closes the read-only session even when a preview or shell retains a handle. The
experimental writable-session owner first drains accepted edits and seals dirty
working files; disconnecting is not upload acknowledgement. See
[Linux FUSE connections and control](https://docs.kernel.org/filesystems/fuse/fuse.html).

After a process crash, startup checks a stale control socket under the daemon's
ownership lock and removes it only when a connection is refused. A disconnected
FUSE mount is detached only if its filesystem type and account UUID match and
the kernel reports ENOTCONN. A live mount is never displaced. Kernel tests kill
a synthetic mount process and verify that a new manager serves readable files.
These checks do not imply that a full-machine power-loss test has passed.

## Conditional namespace changes

The provider-neutral mutation contract supports folder creation, rename/move within
one collection, and conditional regular-file removal. Rename/move sends the original
ETag and refuses destination collisions. File removal checks the remote file facet
and original ETag before issuing a conditional DELETE; a fabricated local file type
cannot turn this path into recursive folder deletion. Shortcuts and root changes
are rejected by the current mutation contract.

In the OneDrive adapter, the worker reads the source by
drive and item ID before each ordinary rename, move or removal. It checks
the returned drive, item, name, parent, kind and ETag. For moves between
folders it also reads the destination ID in the same drive and requires
an ordinary folder. On organizational accounts configured for item-rights
checks the worker also reads the current parent for a same-parent rename,
even if the source omitted its rights mask. Removing
a folder requires an empty children response without a continuation.
The final conditional request still decides write access. These reads
cannot prevent an intervening change to a destination or its children.

Upload-journal schema 3 introduced namespace records and a shared sequence/resource queue.
Metadata changes cannot overtake pending uploads on the same remote identity;
source/destination name reservations also order colliding creates and moves.
Case folding is a conservative queue exclusion, not a definition of the provider's
filename equivalence. Receipts and queue completion commit together. Migration
preserves existing upload sequence numbers, snapshots and pending states. Older
binaries refuse newer schemas instead of trying to downgrade them.

A namespace change may be queued behind an operation whose receipt has not
arrived, with the real identity and ETag substituted from that receipt before
anything is sent. Folder removal is deliberately excluded, and this was tried:
Graph moves a folder's eTag between the create response and a moment later, so a
DELETE conditioned on the creation receipt loses its precondition and lands in
`Conflict` -- after `rmdir` has already told the caller it succeeded. Measured on
a live drive: fourteen of fourteen chained folder removals conflicted and five of
five unchained ones applied, leaving fourteen empty folders in the account and
nothing in the mount to show for them.

`Writeback::rmdir` therefore refuses the whole unsettled window with `EBUSY` --
not now, try again -- and the removal is built from the object's current remote
node once its creation has settled. The refusal used to surface as `EINVAL`
through the journal, which told a caller its request was malformed for the
ordinary act of creating a folder and changing their mind.

After interruption, a namespace operation requires verification. A matching immutable
item at the requested new name/parent can complete a lost rename/move response.
For OneDrive, the original type must still match before a retry or
acknowledgement. A package projected as a folder for browsing cannot
serve as evidence for an ordinary folder change. A missing drive ID
leaves reconciliation indeterminate. An unchanged original revision
permits a new conditional attempt. A missing item
alone does not establish deletion. A provider may now reserve an exact item identity
through `prepare_mutation`; the worker stores that account + collection + item identity
in the journal before the first mutation. A missing prepared create is therefore
uncommitted and can retry with the same identity, while an unidentified legacy folder
creation can still enter `NeedsReview`.

For OneDrive folder creation the adapter checks the receiving folder
before POST. A transient failure of that read defers preparation.
A denied read records `create_not_sent` with the failed journal entry.
An explicit retry consumes this marker in the same transaction that
returns the operation to Pending. Legacy records without the marker
require verification. A lost POST response can never set the marker.
Without an exact prepared identity, an uncertain creation requires review.

For a new OneDrive file the upload journal records the same marker
only for a failure before dispatch when the
attempt has no session, transferred bytes, remote receipt or identity
handoff. A transient failure, including a cooldown already in effect
before the read, instead delays dispatch. An explicit retry
consumes the marker before rechecking the folder and requesting creation
with conflict handling set to fail. A later lost response still requires
verification.

OneDrive reports a fresh file or folder creation's read-only phase
through a mutable `CreateDispatch` borrowed for the duration of a
single call. Before the first poll, the worker can still account for
an unsent fresh create. It clears this initial signal when polling
starts. The worker can inspect the provider signal after cancellation or timeout
drops the future, including during the parent GET. The adapter checks
for a new account cooldown after obtaining credentials, including
after a 401 refresh. The adapter clears
the signal before polling the first mutating HTTP request. This rule
also covers upload session allocation. Other providers default to
unknown dispatch. A restart cannot infer this signal from a missing
session or receipt.

HTTP success is required for a confirmed deletion receipt. File DELETE uses the
provider's recycle-bin behavior; it is not permanent deletion or local POSIX rmdir.
Permanent deletion uses a separate explicit action outside the ordinary
journal path. OneDrive requires the service's original dispatch deadline
for token acquisition and any retry after HTTP 401. The deadline stops
new attempts. It does not cancel a POST already submitted to the HTTP
client. A throttled response updates the shared interval and leaves the
deletion outcome uncertain. See [ADR 0008](adr/0008-deletion-and-the-recycle-bin.md).

Google's mutation adapter implements exact-ID conditional folder relocation and
observed-empty folder trash. Version 0.8.0 already paginates the child scan
and trashes conditionally. Cirrove 0.9.0 resolves the strong v2 ETag
after the empty scan and uses it for the conditional trash PATCH. A nonempty
folder fails with `ENOTEMPTY`. A stale condition leaves a conflict. The scan
and PATCH are separate requests, so a new child can still race `rmdir`.

The mount root refuses to hold a local wastebasket. The freedesktop trash
specification points a file manager at `$topdir/.Trash-$uid`, and on a mount
`$topdir` is the mount point, so the first Delete in GNOME Files created that
directory inside the user's cloud drive -- a second wastebasket, synced to every
device, while the provider's own recycle bin stayed empty. `mkdir` now answers
`EOPNOTSUPP` for `.Trash` and `.Trash-$uid` at the root only, and `rename`
refuses a destination inside one, because trashing into a wastebasket that is
already in the drive is a rename rather than a mkdir. Renames out of one stay
allowed, so an existing wastebasket can still be emptied. A file manager then
offers permanent deletion instead, which is safe and still not accurate about
where the file goes; [ADR 0008](adr/0008-deletion-and-the-recycle-bin.md) records
that gap and why permanent deletion needs a control verb rather than a filesystem
call.

For OneDrive, the service checks the selected path against its active
mount list before and after a role inquiry. A nested mount can cover the
selection while the parent remains active. Before permanent deletion,
the service rechecks the engine, writer ownership and visible mount after
the Graph checks within the original deadline. No status lock spans a
provider call. A change after the last check can still race dispatch.

## Change hints, permissions and browser actions

Nextcloud polls the root with a `Depth: 0` WebDAV PROPFIND. A changed
collection ETag (strong `getetag` or fallback `oc:etag`) wakes refresh.
It cannot advance the cursor or stand in for a file revision. Active
directories refresh separately. The adapter checks `oc:permissions` for
each operation in received shares and group folders. Deletion and replacement
by rename over an existing file remain restricted to personal storage.
The browser and sharing handoffs preserve the configured HTTPS origin and
installation prefix. The client URL allowlist accepts both the default
`/f/<id>` and `/index.php/f/<id>`. The latter requires the tested adapter
option `NextcloudProvider::with_index_php_urls(true)`. There is no automatic
fallback or UI toggle.

Google Workspace sharing binds a confirmed `domain` permission to the
verified domain and checks the returned role and audience. Dropbox allows
opt-in writes on eligible mounted shares. Its native view links require
`sharing.read` and `sharing.write`. Without them the verified Dropbox page
remains available. Link creation needs separate confirmation and a lost
response must never cause an automatic second POST. iCloud Open in Browser
checks the selected remote item before returning the Drive landing page.
It creates no sharing grant. See [fixture coverage](compatibility.md#development-coverage)
for the distinction between adapter tests and kernel mounts.

## Experimental local working files

Schema 5 adds mutable working files alongside immutable upload snapshots. Hydration
reserves its declared logical size against the same spool quota before downloading.
The reserved file is filled with bounded, version-checked chunks outside the journal
and namespace locks. Partial sources never become visible working files. Publication
fsyncs the bytes and directory before inserting their identity and local name.
Orphans after a crash remain counted and require later recovery/cleanup handling.
This logical quota does not guarantee available physical disk space.

Before changing a working file, its journal record becomes dirty durably. A failed
write or metadata update cannot leave edited bytes marked as an unchanged cache.
`fsync`, synchronous writes and closing a write handle seal a complete immutable
snapshot. Its queue insertion and the working file's latest-generation link commit
in the same transaction. Closing a read-only preview does not seal another
application's unfinished edit. Local-save success is not cloud acknowledgement.

Consecutive upload generations form a linear dependency chain. A later generation
uses the preceding validated receipt's item ID and ETag, including after a create
assigns a new remote identity. An uncertain or conflicted predecessor blocks its
successors while independent files remain eligible. Old sealed bytes never change
when the working file is edited again. Schema 6 extends this receipt chain across
uploads and namespace mutations. A local working-file relocation now commits its
new name and queued mutation together. Schema 7 adds separate local object identity,
directory entries, confirmed remote bindings and optional working bytes. Regular-file replacement now uses the same namespace; directory
operations and broader application workflows remain under development.

The writable constructor requires explicit write access and a journal owned by
that account. It supports regular-file create,
write, append, truncate, flush and fsync. Working metadata overlays the cached
remote namespace, so dirty local content stays visible across offline restart.
The normal manager constructs this writable filesystem only when the account's
verified grant allows changes. Application saves then enter this durable path.

Writable inodes retain identity while their local bytes change.
Memory mapping is currently disabled for these sessions; read-only sessions keep
their existing content-version inode and mapping behavior. Permission/time changes
are not connected to writable mounts yet.
Sealing may require space
for both the working file and its snapshot; failure
keeps the dirty source and reports an error. Physical power loss, physical disk-full
recovery and sustained real-provider application editing remain acceptance gates.

## Experimental writable-session ownership

The account manager opens Engine and takes its account owner lock before
constructing a write provider. `WriteFactory` receives an account-local
`WriteContext` containing the private state root, metadata index path, shared
upload journal and checkpoint vault. The mounted filesystem and both transfer
workers use that same journal; providers must not open a competing journal.
Factory code resolves metadata in scoped snapshots and releases SQLite before
network I/O. iCloud's selected upload vault seals per-operation checkpoints on
disk; other providers retain the existing desktop keyring backend. Selecting
storage does not grant write consent: settings and the iCloud factory require an
explicit read-write account. The adapter remains a preview under validation, with application
and installed-state acceptance separate from account-wide routing.

Sealed iCloud session and upload-checkpoint publication each use one exclusive
private pending slot per vault directory. Creation failure preserves that slot
and the previous sealed file and key; only its creating writer may clean up an
unpublished slot. Ownership ends immediately after rename, before directory
fsync. For operation and upload checkpoints (`.checkpoint.pending`), a process
interruption leaves one pending file that blocks further publication of that
checkpoint until manual recovery. For the session cookie vault
(`.icloud-session.pending`), unowned writes remain strictly refused, while
daemon cookie writeback and foreground reauthentication verify exclusive kernel
ownership of `owner.lock` and atomically rotate an orphaned private pending
file into the single bounded forensic slot
`.icloud-session.pending.quarantined` before publishing the new session. Reads
continue to use the final sealed file. Historical UUID temporary files are
preserved: this bounds new unpublished files per vault, not total account disk
use or existing remnants. See
[safe handling of occupied slots](icloud-write-integration.md#occupied-sealed-publication-slots).

The journal's pending-byte budget is the account's configured `cache_bytes`,
read when this context is opened. It is separate from the evictable read cache's
budget: dirty data, sealed generations and recovery payloads cannot be evicted to
make room for downloads. Combined disk use can therefore exceed `cache_bytes`.
A smaller budget on reopen blocks additional growth but preserves already
accepted payloads and lets the journal reopen for upload/recovery. Increasing the
configuration takes effect when the connection remounts. The manager regression
covers reservations above its former fixed 64 MiB limit and payload retention
across budget reduction and later increase.

An ejected writable mount drains its workers and drops the published write
control before rebuilding this context, so old references do not keep its journal
lock alive. A provider-construction failure leaves the mount unavailable and
retryable; it does not silently mount the account read-only and hide local edits.
Successful remount publishes the new write control for service operations.

Read-only connections inspect retained outcomes through the existing local
recovery reader, without constructing upload workers or migrating the journal.
Status counts use the journal's complete failure and uncertainty predicates;
recent failure lists are bounded independently. An unavailable reader withdraws
local-recovery availability and preserves the matching account's last known
counts. Completed replacement activity uses the historical confirmed document
name, preserving the operation UUID, original item and recorded collection.
Ordinary two-identity handoffs validate their retained backup binding; native
package replacements retain their stricter receipt validation. Later namespace
changes do not rewrite this historical label. These paths perform no provider
lookups, retries or journal writes.

`WritableSession` owns a test engine, its FUSE session, two upload workers, one
conditional namespace worker and one local-copy maintenance worker. Successful
sealing, relocation and confirmed receipts
wake the workers; a one-second fallback revisits persisted
retry deadlines without resetting backoff. Saves finish after durable local
publication, independently of cloud acknowledgement. Paginated journal records
expose each generation's state and fragment progress; desktop presentation and
durable actionable error details remain work for the product integration.

Shutdown atomically stops admission of mutating FUSE callbacks and cancels external
work. It waits for every previously admitted callback, then fsyncs and seals dirty
working files. Provider calls and keyring operations are cancellable at the service
boundary, including adapters that fail to observe the supplied token. Workers stop
before the owned kernel connection is detached and disconnected. If a snapshot
cannot be sealed, shutdown still stops the session, returns an error and retains
the dirty working bytes. No network await occurs under the journal lock.

This drain can wait for local disk work: stopping cloud requests does not authorize
discarding an accepted local write. Dropping the session without awaiting its explicit
shutdown is treated as interruption, not successful draining. Restart recovery
retains durable snapshots and dirty working copies. The ordinary account manager
does not select this experimental owner yet.

## Interleaved saves and namespace changes

A single successor relation spans upload and mutation records. It prevents two
different edits from adopting the same predecessor as if both followed it directly.
Neither worker can claim an unresolved descendant. Before selecting more work,
bounded preparation binds ready operations to their confirmed item IDs and ETags
and reserves the resulting identity/name resources. Uncertain or conflicted
operations keep their descendants pending while unrelated files remain eligible.

Working-file relocation seals dirty source bytes, then commits the new local name,
latest-operation pointer and remote mutation intent in one transaction. A failed
transaction keeps the old name and does not consume the predecessor relation. A
collision with another working copy is refused by this relocation API; mounted
replacement uses the separate pair transaction below. Relocating an already clean
working copy creates no content snapshot.
Its original provider metadata is retained separately from the local content tag.
Legacy working copies with a lost original content tag cannot invent that evidence.

A successful conditional mutation response supplies a new base. Reconciliation
after a lost rename response needs an additional check: the same item at the desired
path might already contain somebody else's edit. Changed size or content revision
becomes a conflict, and missing proof becomes `NeedsReview`; neither result completes
the operation queue or authorizes a later upload against that newer ETag. Matching
content revision/size or an unchanged metadata version allows the chain to continue.
Observed receipts remain available for review without being treated as confirmed
save bases. Providers must distinguish conditional responses from later observations.

Providers without a stable content-version token can return an explicit
`AppliedWithVerifiedContent` result. It attests equality of both full revisions,
with the source digest captured before dispatch under its original ETag. The
journal binds this evidence to account/provider/collection/item, source and result
ETags, byte size and SHA-256, and persists it with the confirmed receipt. A current
hash alone, a matching filename or an unbound Boolean is insufficient. Ordinary
namespace-only observations keep the existing lineage guard. iCloud's router uses
its captured digest after verified file rename/move inspection or a durably
completed, content-checked three-step relocation; it does not synthesize a provider
content-version token or change cache identities.

These APIs establish journal ordering and working-file transactions. The sparse
namespace model below connects relocation, replacement and folder changes to FUSE.
Complete detached-stream retention and recovery remain required.

## Sparse local namespace and mounted relocation

Journal schema 7 separates stable local objects, directory entries, confirmed remote
identities, operation bindings and optional working-file bytes. A metadata-only
rename or move needs no content reservation or download. Its desired path and
queued intent commit together with an optimistic object revision check. Hydrating
that object later attaches bytes to its current local path and identity, including
when another file has since reused its original name. Truncation to zero retains
the original remote version as a write precondition without copying its old bytes.

Schema migration retains earlier acknowledged remote bindings even when a newer
save is still pending. A receipt updates the remote alias in the same transaction
as operation acknowledgement. Remote IDs assigned to newly created files do not
replace their local identity or inode. The sparse namespace currently permits at
most 10,000 objects. Fully acknowledged objects can release their working bytes and
follow later remote metadata, as described below. Their aliases and operation
history remain retained; total-object limits and memory use still need work for
long-term use with large libraries.

Local presentation IDs and provider IDs now have separate lookup paths. Mounted
views, access leases and open-stream callbacks resolve only local identities;
provider observations and initial hydration resolve the current remote binding.
The in-memory projection keeps separate indexes and checks uniqueness within each
domain. A newly confirmed provider ID cannot become an alternate key for an
existing local stream. Listing projection is the boundary that presents a remote
item under its stable local identity. Lookup separation itself requires no journal
migration. The replacement transaction below additionally transfers active ownership
between durable objects while retaining their separate local streams.

The mount loads a memory projection of these objects and working-file records.
Publication is atomic and revision-ordered, so a delayed save or rename callback
cannot restore an older name or discard a newer remote binding. Cached namespace
reads do not take the spool/journal mutex. The database and memory projection use
the same listing logic, suppressing old remote aliases and retaining foreign name
occupants as explicit conflicts. The developer session exposes those conflicts and
paginated mutation state; desktop conflict presentation is not implemented.

The journal supports an immutable case-sensitive or case-insensitive name policy
per collection. Existing experimental working-file calls default to case-insensitive
comparison. The current mounted preflight conservatively compares names without
case; future provider adapters must supply their own verified name semantics.

Regular-file rename/move is admitted and drained with other local mutations. It
rechecks the source name and parent at the journal serialization point. The current
path rejects cross-collection or cross-shortcut-projection moves, directory and
shortcut mutations and exchange/whiteout flags. Replacing an occupied regular-file
path uses the pair transaction below; `RENAME_NOREPLACE` keeps the occupant.
A remote collision after local acceptance becomes an operation conflict; it does
not authorize overwriting that occupant.

Experimental mounts require `FUSE_ATOMIC_O_TRUNC`. Without that capability Linux
can strip O_TRUNC from OPEN and issue SETATTR afterward, causing the old file to be
hydrated unnecessarily. The supported path creates empty working bytes directly
and preserves the source metadata. Read-only O_TRUNC combinations are rejected;
writable memory mapping and other attribute changes remain outside this preview.

## Acknowledged working-copy retirement

Journal schema 8 distinguishes active local objects from aliases that follow remote
metadata. An active object owns its local directory entry and any working bytes.
After every attached operation is acknowledged, no newer dirty generation exists
and no application is using the file, maintenance can detach the local entry and
working copy. The alias retains the same local identity and revision but takes its
visible name, parent and content metadata from the remote index. Later remote
changes and deletions therefore become visible instead of being masked by an old
local copy. The next edit reactivates the object using the newly observed provider
version; it cannot inherit the obsolete pre-retirement save base.

Open handles and in-flight file callbacks hold per-object access leases, including
read-only previews of edited files. Maintenance checks idleness before requesting
metadata but releases exclusive access during the request. Afterward it reacquires
exclusive access and checks the durable object revision and acknowledged frontier.
A new open or edit during that request prevents an obsolete candidate from being
retired. Publication validates the memory projection before committing the detach,
then applies it while both local locks remain held. Retaining the alias revision
prevents delayed callbacks from reinstating retired working bytes.

The detach and explicit cleanup intent commit together. Physical removal verifies
the private working file, deletes and fsyncs its directory, then clears the cleanup
intent. Restart can finish either side of an interrupted deletion. Unknown spool
files remain retained and quota-accounted. A separate bounded collector removes
only acknowledged immutable upload payloads, retaining their receipts and lineage.
Pending, uncertain, failed and conflicted payloads remain protected.

After publishing pending namespace changes, each maintenance pass checks at most
16 active cleanup candidates and requests metadata for at
most one candidate. It reuses cached metadata only when it matches the confirmed
receipt; otherwise it requests an ordered item observation with a 30-second deadline.
An accepted NotFound observation releases an acknowledged overlay of a missing
remote item without preserving a ghost entry. Provider failures keep the local copy
and have per-object retry delays up to 60 seconds. Background work also has a quiet
interval, and wake notifications cannot bypass failure delays. The worker repairs
missed local projection updates from durable records without replaying provider
operations. It participates in session cancellation and shutdown.

This releases working storage, not all historical metadata. Aliases are still
loaded into the in-memory projection, and operation history has no retention policy
yet. Pins, writable mappings and complete application-save semantics remain separate
acceptance gates. Accounts without write consent use the read-only constructor.

## Unlinked names and retained file streams

Journal schema 9 permits a working stream without an occupied pathname. A regular
file unlink seals earlier dirty bytes, then removes the local entry and queues a
conditional remote deletion in one transaction. Earlier uploads or moves still
provide its required identity and ETag. A new file can use the released name with
its own local identity. The old object remains a tombstone against stale remote
listings. Directories and shortcuts are not accepted by this unlink path.

Open-file registration happens before asynchronous OPEN preparation. Weak stream
references remain alive through callbacks, including reads that outlive removal
of the handle from the open-file map. Old handles keep their object and working
stream; fstat reports zero links, and ftruncate uses the handle's stream. Writes
after unlink remain local recovery data. Their fsync flushes the local bytes and
does not queue another upload that could recreate the deleted cloud file.

An unopened online-only file can be removed without fetching its contents. If an
open stream still needs remote bytes, a persisted local-reader barrier makes its
DELETE ineligible while the local unlink returns. Preservation runs on the tracked
maintenance worker outside Linux's parent-directory lock. It hydrates the original
version, switches new reads to the local stream, and waits for already registered
remote reads before releasing the barrier. The counters registering reads hold no
filesystem lock during network I/O. Other files remain usable during preservation.

An exhausted spool quota or failed download leaves the remote deletion pending;
existing handles can continue to request their original remote version. Once all
readers are gone, deletion can proceed without hydration. Provider failures back
off per object. Shutdown cancels provider I/O and retains the deletion intent.
Reopening the exclusively owned journal releases only the former process's reader
barriers: handles cannot survive a dead FUSE connection. Remote receipt dependencies
and retained working bytes remain intact.

Regular-file replacement extends these open-handle lifetime rules below. Detached working data, tombstones and operation
history currently remain retained. Their recovery UI, bounded cleanup and handling
of a provider restoring the same deleted item identity are still required. Full
application compatibility and real-provider mounted unlink acceptance remain open.

## Journal replacement of two local files

The journal also has a separate identity-handoff
receipt for providers that stage a replacement under a **new** remote item ID.
Before any provider handoff request, it reserves a hidden recovery object for
the old ID. An independently verified two-ID receipt then commits the new
binding, old recovery binding and upload completion in one SQLite transaction.
The local file identity and retained edit bytes survive; a false or incomplete
receipt leaves the operation pending. Reservation survives a process restart,
and a successor uses the newly confirmed remote ID. The shared transfer worker
now reserves this object before any provider request and accepts a verified
two-ID receipt on either the normal or reconciliation path. A synthetic worker
run covers process death before reservation and a later lost success receipt
without a replay. A feature-gated iCloud owned-fixture adapter has since
completed one conditional Trash-backed handoff through this worker, and
separate live trials reconciled lost Trash and rename responses without a
mutation replay. An injected same-ID edit between the worker's prepared
observation and conditional Trash request was refused at the saved ETag and
remained a local conflict. These early isolated results did not establish an
account-wide writer. Later experimental normal-build iCloud connections support
explicit write opt-in; read-only remains the default. The
[iCloud write integration boundary](icloud-write-integration.md) distinguishes
their implementation from the bounded live evidence and remaining application,
in-flight uncertainty, recovery and installed acceptance requirements. None of
these fixture results establishes general provider reliability or release readiness.

An ordinary sealed upload can finish a staged identity handoff after unlink
only when its exact pending Remove successor still belongs to the same scope,
namespace owner and working stream. Reservation and transactional confirmation
both check the unresolved dependency, queue phase and old provider ID/ETag.
Confirmation keeps the owner unlinked, binds the original to hidden recovery,
and lets the Remove resolve from the newly confirmed ID/revision. Writes and
truncation through a held descriptor remain local recovery data; newer working
bytes, dirty state and generation survive completion and journal reopening.
Synthetic regression and hostile-lineage checks cover this sequence. They do
not establish real-provider application acceptance or general successor support.

An ordinary sealed source save may also precede a pending atomic path takeover.
The handoff guard checks that exact source, destination victim, working stream,
sealed bytes, prerequisite and reserved cleanup at reservation and confirmation.
If takeover captured an empty temporary file before its Create acknowledgement,
the replacement transaction records the exact unconfirmed creation UUID in an
optional JSON field. Its later completed receipt can authorize the otherwise
empty cleanup reservation only with the full same-owner/working/scope/queue
lineage and zero-Create identity. Older bodies without that capture marker do
not gain this exception. The destination receipt still fills the cleanup with
the current temporary identity; path names alone authorize nothing. This adds
no schema migration and does not relax native or detached-stream rules.
Synthetic failure-before-fix, hostile authority and existing-route parity
checks support the correction; complete real-editor acceptance remains open.

Source planning for that resolved ordinary Remove checks indexed metadata first.
If the item is not indexed yet, only its exact completed FileBytes predecessor,
direct dependency and current unlinked owner/working-stream binding can supply
the full source node. One metadata snapshot permits this leaf only when its
scoped ID is absent from both presence tables and the explicit absence table.
Its non-root parents must be ordinary folders rooted in the account. Each is
resolved from the index, or from this journal's own exact confirmed folder
receipt where the index has not caught up with it yet.
Present changed metadata, explicit absence and broken ancestry remain conflicts.
Independent remote digest/revision verification still precedes the Trash request.
Retry counters and newer local descriptor bytes do not change the sealed receipt.
See the [controlled source regression](benchmarks/icloud-receipt-remove-source-2026-10-05.json).

A completed ordinary atomic replacement owns its temporary cleanup separately
from the visible final file. Its unlinked cleanup reservation therefore has no
working stream. For an unindexed temporary leaf, the journal can supply only
that exact full source receipt after the source and target uploads are complete,
the target's typed staged receipt matches its original victim, and the cleanup
UUID, owner, queue entries, direct source edge and target barrier all agree.
The captured source route is checked separately from the destination route.
A retired visible source does not need a live working stream or latest upload;
its historical operation mapping and the separately owned current cleanup
receipt provide the binding. Native shapes and incomplete replacements remain
excluded. The metadata chain still wins when present, explicit absence still
refuses, and independent remote digest/revision verification is unchanged.
The [controlled cleanup regression](benchmarks/icloud-completed-atomic-cleanup-routing-2026-10-06.json)
covers two failure-before-fix endpoints and 36 hostile arms; it does not prove
real-provider cleanup acceptance.

The normal-build iCloud file-create adapter's `begin_upload` only returns a
prepared checkpoint; it sends no Apple request. The shared worker may return
such a create to Pending after a missing checkpoint only if SQLite never
recorded one. A checkpoint once recorded but later absent from the keyring is
an uncertain remote outcome and remains in verification. The provider opts
into this narrowly defined pre-checkpoint behavior; other providers retain
their existing reconciliation path.

Journal schema 10 adds completion prerequisites independently of the single
content/ETag predecessor. Both upload and mutation selection, including explicit
upload verification, wait for every prerequisite. Edges must reference older
operations in the same scope; each operation permits at most 16 additional edges.
Failed, conflicted and uncertain predecessors keep descendants pending while
unrelated files remain eligible. The original linear content-successor constraint
still determines which confirmed receipt may supply the destination identity.

Schema 11 introduced a journal transaction for replacing one local file with
another using an existing source working copy. Dirty source/victim streams must
be sealed first; schema 13 extends the transaction to online-only sources below. An immutable source snapshot, destination-path
takeover, detached victim stream, conditional destination upload and guarded source
cleanup commit together. The upload follows the victim's last confirmed operation
or original ETag and separately waits for prior source work. Source cleanup follows
its own original identity/ETag and cannot run until destination publication is
acknowledged. A local-reader barrier additionally delays publication; exclusive
journal recovery releases former-process reader barriers without completing cloud
operations or discarding retained bytes.

Active provider ownership is separate from historical remote metadata. On upload
acknowledgement, the victim loses active ownership, the source takes the destination
binding, and a reserved cleanup object takes the source's previous binding, in the
same transaction as upload completion. Existing local IDs and working streams do
not change. Only actively owned provider IDs hide or alias raw provider listings;
an old victim's local ID cannot hide the new destination owner. A unique owner index
bounds binding replacement lookup and prevents two active provider IDs on one object.
Old descriptor
writes remain detached recovery data. Metadata capacity for cleanup is reserved at
local acceptance, before cloud publication, rather than allocated after success.

Schema 12 records a monotonically ordered, coalesced change marker for each local
object. Triggers update the marker in the namespace transaction, so rolled-back
changes cannot be published. A reader takes the complete changed set and matching
working metadata at one committed database frontier. It does not paginate this set:
a page could split a transfer, or omit the new owner from a later replacement.
The sequence index reads only changed objects during ordinary saves; repeated writes
retain one marker per object. The current 10,000-object journal limit also bounds a
batch. Removing that limit will require bounded group publication and history cleanup.

The mount validates the complete batch before changing any in-memory index, removes
old bindings together, then assigns the new owners and advances its cursor. Delayed
callbacks cannot reverse that frontier. Upload callbacks, working-file publication
and maintenance consume this same stream; a callback's operation ID is only a wake
hint. Maintenance can also recover publication missed by an earlier callback. These
updates follow journal-then-projection lock order, with no provider request or file
hydration. SQLite reads and decoding keep the journal stable while allowing cached
projection lookups; the final index update holds the projection lock. Streams remain keyed to their original local
identities.

Experimental FUSE rename now invokes the pair transaction for occupied regular-file
paths in one collection. It preserves both source and victim streams outside VFS
directory locks. `RENAME_NOREPLACE` keeps the occupant; exchanges, directories,
shortcuts and collisions differing only by case remain explicitly unsupported by
this replacement path. Retained history, restored IDs, recovery UI, ordinary editor
and office save patterns, and broader real-provider replacement/cleanup acceptance
remain open. Write-enabled accounts use this path in ordinary mounts.

## Rescue of refused editor replacements

Before resolving a failed OneDrive Business or document library save,
the manager reads the copy destination by ID on the save's own drive.
This applies to both failed creates and replacements. It shares the
two-second lookup budget with the original file check. An inaccessible
folder, a non-folder or a reported lack of Add leaves the original
export ID intact. A missing mask leaves the upload decision to the
worker and provider. The manager rechecks the mount after these reads.

Keep-both moves the current local stream to an independent Create without
rebinding open descriptors. An atomic editor replacement has two provider
identities: the source temporary file and the refused victim. Rescue releases
the detached victim's ownership and restores its cloud path through a fresh
remote-following alias, while the source stream keeps the rescued local bytes.

The existing source cleanup is accepted for rescue only when it is Pending,
never attempted, fully bound to the confirmed source identity and revision, and
has no dependents. It becomes Resolved without a provider receipt. A new cleanup
is appended after the rescue Create and depends on its completion; immutable
queue sequences are not rewritten. Ownership transfer, cleanup supersession,
replacement linkage and upload resolution commit together. The old victim's
working bytes and superseded immutable payloads remain retained. Uncertain
cleanup, unrelated dependents and additional unsettled takeovers are refused.
Completed replacement history does not block rescue of a later ordinary save.

## Deferred source capture for replacement

Journal schema 13 gives an online-only replacement a `Preparing` upload and a
separate source-capture record. Local path takeover and guarded cleanup commit
without downloading content. The source's original version comes from its captured
remote metadata or its own earlier confirmed receipt; the target's predecessor
supplies the destination ETag separately. Later local saves depend on the same
original operation ID, even while capture is incomplete.

The maintenance worker reserves spool space and fetches the captured version using
bounded cache ranges outside journal, projection and kernel directory locks. A
source-version conflict blocks publication and cleanup; transient failures retain
intent and back off. Preparation materializes the source only if it still lacks
working bytes, preserving any newer local edit. The immutable original snapshot
receives a durable checksum before its final filename. Only afterward may the
operation become `Pending`. An interrupted final SQL update can adopt that complete,
checksum-verified snapshot without redownloading it. Partial downloads retain
operation-labelled temporary names; exclusive startup reclaims those known remote
capture temporaries and preserves unknown files and mutable edits. Download
reservations keep the journal ownership lease alive across asynchronous work.

Before target publication, the reader gate switches future source reads to working
bytes, preserves any open victim and drains tracked remote reads on both objects.
After restart, an unmaterialized source keeps a gate for new-process readers;
recovery does not accidentally release it with the old process's handles. A delayed
hydration carries its expected local object through I/O and cannot attach to a
provider identity's newer owner.

Preparation and immutable snapshots share the edit spool quota. A source that cannot
fit keeps its replacement pending and leaves both cloud actions uncommitted. Changing
that quota and explaining recovery in the desktop UI remain unfinished. The source
can change externally before capture completes; no historical-version retrieval or
complete offline availability is claimed. These APIs remain experimental until the
application, provider, fault and capacity acceptance matrix is complete.

## Local directories and pending destinations

Journal schema 14 adds a destination-parent relation separate from the linear
content predecessor. `mkdir` commits a stable local folder and its queued provider
creation together. Its children are immediately visible through the local namespace;
a folder without a confirmed remote identity needs no provider listing. New child
folders, file creates and move destinations capture that parent's current operation.
Several children can depend on the same folder without consuming one another's
save lineage or adopting a folder as a file identity.

Before claiming work, bounded resolution checks the parent's confirmed receipt,
operation ownership, scope and sequence, then binds the actual provider destination
and adds its resource reservations atomically. Both workers wait for unresolved
parents. File moves can independently wait for a source save and destination folder.
Uncertain or conflicted parent creation retains the local tree and its bytes while
unrelated destinations remain eligible. Restart does not infer successful folder
creation or retry an unidentified creation blindly.

The projection keeps local folder IDs across acknowledgement, cleanup and remount.
Provider listings use confirmed remote IDs and translate returned parent references
back to local IDs. Initial edits of remotely created children reverse that translation
before capturing provider metadata. Fully acknowledged folders can follow remote
metadata through the existing handoff path without owning working bytes.

Folder rename and cross-parent moves within one collection are mounted only where
the provider adapter declares support; every other provider refuses them with
`EOPNOTSUPP`. Google Drive, Dropbox and [iCloud Drive](icloud-write-integration.md#ordinary-folder-rename-and-move-in-regular-mounts)
declare support, joined by OneDrive in 0.9.0.
A folder's destination must be captured by the journal. The one exception is the
mount's own root in the same collection, which has no parent and is never captured.

Cross-collection movement is still outside this mounted implementation, and so is
`rmdir` through the regular-file path. In particular, listing a business folder as
empty and conditionally calling Graph DELETE is not a proven empty-folder-only
operation: its folder ETag does not cover descendant changes, and business folders
do not expose a cTag.
Do not implement folder removal by extending the regular-file deletion path.
The existing namespace/history capacity limits, physical-fault checks and broader
application/provider acceptance gates still apply.

## Retained routes to local changes

Before accepting new local creates, directory creates, moves/replacements, writable
opens or pathname truncation, the experimental mount captures the already traversed
ancestors in the journal. The source-side entry is retained separately from a
shortcut's resolved target. A single local transaction records folder and link
snapshots; it never queues provider mutations. Captures are limited to 128 path
entries and share the existing 10,000-object journal limit. No view lock remains
held while the database work runs.

A bounded graph walk identifies ancestors needed by active local objects. Ordinary
parents resolve in the local identity domain; links address scoped provider identities
and can cross collections. A visited set prevents recursive processing of cycles.
Unrelated accounts/providers/collections do not share routes. The resulting directory
and name-reservation indexes are cached until namespace publication changes them.
Capturing a path reuses one index, and ongoing writes at an unchanged occupied name
do not rebuild it. New names cannot take over a retained ancestor's path. A provider
occupant at that name remains an explicit collision.

Protected folders and links overlay remote listings even after their removal from
the provider index. They supply local directory attributes; a NotFound directory
request falls back to the local listing. A link target resolves through current
provider ownership before addressing a local stream. Resolved ordinary file targets
can be edited without changing the source shortcut. A locally removed target cannot be reopened through a dangling
shortcut or cached entry; descriptors already open retain their old stream.
Renaming or removing the shortcut entry itself remains unsupported. Parent snapshots cease to override remote
metadata once their dependent objects have been acknowledged and handed off.

This preserves access to locally recorded changes; it is not remote permission or
an offline-content guarantee. Missing ancestors are not recreated, and failed
operations are not redirected or marked complete. Conflict resolution, cold-directory
behavior during other provider failures and recovery presentation remain unfinished.
Older journals lacking a captured ancestor cannot reconstruct its vanished name from
an opaque parent ID alone; their retained bytes still need the recovery/export flow.
These route/file-link cases have not been validated against real OneDrive or
SharePoint accounts.

## Desktop account overview

`cirrove-desktop` uses GTK4/libadwaita and consumes local settings plus the private
status socket. Tokio workers handle disk/socket work; GTK receives completed
snapshots on its main loop. Polls do not overlap and an operation generation rejects
results started before a mount preference change. The window does not instantiate
a cloud provider or own the daemon lifetime.

Status protocol 1 adds the stable account UUID, drive/root identity and desired
state observed by the manager. The UI matches these with the saved account's path
and signed-in identity. Older services deserialize as protocol 0 and cannot enable
mount controls; a reachable but unmatched account remains unconfirmed. An unavailable
service never leaves a saved connection labelled as currently connected.

Mount actions reuse the CLI's private settings transaction and account-operation
lock, selecting by UUID rather than a mutable label. Saving a preference is distinct
from the service acknowledging the mount. Rows retain widget identity, expansion
and keyboard focus across updates. Raw provider messages are not displayed.
See the [desktop guide](desktop.md) for sign-in, tray, pin and conflict controls.

## Next boundaries

Before widening the writable-preview claim, complete the application, provider,
recovery and capacity acceptance matrix. The mounted save path
uses the journal's ordering, conditional uploads and conflict preservation;
synthetic kernel tests cannot establish real-provider reliability. Local-save
success remains separate from remote acknowledgement. GTK settings, tray and Nautilus integrations
must consume the service's state rather than maintain their own sync logic.

Google Drive exercises those contracts as a writable My Drive preview. Its initial
index captures a change token before listing, stages every listing page and catches
up from that token before publishing completion. Binary reads use v3
`headRevisionId` as content lineage, require exact byte ranges and compare the head
revision before and after every range or staged window. The separate numeric v3
file `version` is a metadata/write observation. Native Google exports use the
read-only packages described above. The selected format is staged before its
file entry is published, avoiding unselected exports and content downloads
for ordinary parent listings.

Settings version 2 discriminates authentication through `registration.provider`
(`microsoft` or `google`); runtime scope IDs remain `onedrive` and `googledrive`.
`TokenSource` and `CollectionInfo` live in core, and account read construction
dispatches through `Arc<dyn ReadProvider>`. Status keeps its protocol-1 field names
and adds the provider without fabricating Microsoft counters for Google. A verified
Google full-Drive grant selects the same provider-neutral writeback and worker
manager as OneDrive; a read-only grant cannot construct a write provider.

The Google upload adapter implements the shared prepared-identity contract. It
calls `files.generateIds`, persists that exact ID before mutation, starts bounded
resumable uploads and reconciles uncertain completion by exact ID and SHA-256.
Session URLs stay in vault checkpoints, are constrained to the configured origin
and upload path, and never enter SQLite diagnostics. Prepared folder creation uses
the parallel mutation-journal boundary and reconciles only the generated ID.

Drive v3 does not expose the strong file ETag required by the write contract, but
Drive v2 still returns one. The conditional adapter therefore carries
`google-version:<number>` from v3 as an observation, reads the exact v2 and v3
resources immediately before a mutation, requires their ID, parent, raw name and
version to agree, and sends only the resolved strong v2 ETag as `If-Match`. It uses
v2 `PUT` resumable updates for content and v2 `PATCH` for metadata and trash.
Read-only confirmation retries are bounded when v2 and v3 settle at different
times; uncertain mutations themselves are never replayed during that interval.

Content and metadata lineages are deliberately separate. A metadata-only Drive
change increments general file `version`; treating it as content lineage made a
successful rename look like a competing save. Binary nodes now use
`google-revision:<headRevisionId>` for cache/writeback lineage while retaining
`google-version:<number>` as the next mutation's precondition. Synthetic cases
prove that a metadata version change with a stable head revision preserves readable
bytes, while a changed head revision rejects them.

A bounded live 2026-09-20 run on one Cirrove-created binary file established the
hybrid path. A session opened before an intervening rename could not commit its
final bytes. The provider-neutral transfer worker replaced and restored an 8
MiB-plus file; the mutation worker renamed and restored it; reuse of the stale
pre-rename observation reached `Conflict`. Exact identity and SHA-256 checks
confirmed restoration. The full pre-registration, failed attempts, corrections
and final endpoint are in the two Google v2 benchmark artifacts.

Drive permits duplicate sibling names, so provider listings project stable full-ID
suffixes. Writeback retains the natural acknowledged name for the exact identity it
created or renamed; an unrelated remote rename still appears as an ID-qualified
provider observation. The hook is allowed to change presentation only, never item,
parent, kind or version. A synthetic kernel fixture and a bounded real mount run
cover create, edit, editor replacement, rename, move and delete across handoff.

A preflight destination scan cannot make create, rename or move atomic against an
independent Drive client. Exact identity and conditional source versions preserve
both sides when another client wins; they do not turn Google Drive into a POSIX
transactional namespace. Folder removal remains a list-then-conditional-PATCH
sequence and therefore cannot provide atomic POSIX `rmdir`.

## References

- [Microsoft authentication code flow](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow)
- [Graph delta](https://learn.microsoft.com/en-us/graph/api/driveitem-delta?view=graph-rest-1.0)
- [Graph Socket.IO notifications](https://learn.microsoft.com/en-us/graph/api/subscriptions-socketio?view=graph-rest-1.0)
- [Graph throttling](https://learn.microsoft.com/en-us/graph/throttling)
- [Graph conditional move](https://learn.microsoft.com/en-us/graph/api/driveitem-move?view=graph-rest-1.0)
- [Graph conditional deletion](https://learn.microsoft.com/en-us/graph/api/driveitem-delete?view=graph-rest-1.0)
- [Graph downloads](https://learn.microsoft.com/en-us/graph/api/driveitem-get-content?view=graph-rest-1.0)
- [Graph content and metadata tags](https://learn.microsoft.com/en-us/graph/api/resources/driveitem?view=graph-rest-1.0)
- [Graph packages](https://learn.microsoft.com/en-us/graph/api/resources/package?view=graph-rest-1.0)
- [Graph child containers](https://learn.microsoft.com/en-us/graph/api/driveitem-list-children?view=graph-rest-1.0)
- [Linux FUSE I/O and memory mapping](https://docs.kernel.org/filesystems/fuse/fuse-io.html)
- [Google change tracking](https://developers.google.com/workspace/drive/api/guides/manage-changes)
- [Apple CloudKit](https://developer.apple.com/documentation/cloudkit)
- [Rclone iCloud compatibility notes](https://rclone.org/iclouddrive/)

## Native archive temporary streams and backup-first saves

Experimental native PACKAGE archive editing retains a local temporary stream's
identity and bytes across rename/unlink. Held descriptors may continue local
writes after unlink; those bytes remain available to read-only recovery and never
become an ordinary cloud upload. Known unlinked temporaries no longer prevent
clean canonical working-copy retirement; linked or missing-owner records do.

Journal schema 19 adds explicit backup-gap and retained-backup records. A local
canonical-to-backup rename leaves provider identity and immutable content proofs
on the original owner. The canonical pathname becomes absent until exact local
rollback or validated temporary promotion. Promotion transfers canonical authority
and queues the typed replacement atomically; the old stream remains a visible
local backup. Backup reads, late writes, fsync and unlink stay local. A filename
alone cannot acquire either canonical or backup authority. Occupied destinations,
stale selections and unsupported cross-owner changes are refused.

Native tables and schema 19 commit in one migration transaction. Read-only
recovery accepts supported older journals without migrating them. Older binaries
must refuse schema 19; editing the header is not a downgrade mechanism. These
changes have synthetic journal and actual FUSE coverage; installed transitions
and real Pages/Numbers/Keynote application acceptance remain separate release gates.

## Ordinary replacement metadata publication

Journal schema 20 adds a durable local metadata job for each confirmed ordinary
identity handoff. The reservation captures the full original node before provider
work; the same transaction that records the typed current/backup receipt enqueues
its publication job. Later saves, rename, unlink and working-copy retirement do
not discard that historical job. Older receipts without a captured original are
not backfilled with guessed metadata.

Writable maintenance processes one due job at a time. Read-only Engine startup
also repairs pending jobs through a narrow handle to an existing schema-20 or
schema-21 journal.
The Manager starts the same latched task when its effective connection is read-only,
even if the recorded grant allows writes but no write factory is supplied. Initial
launch and remount use this mode check; actual writable connections use maintenance.
That handle validates private ownership, account and schema, and changes only local
metadata publication jobs and their completion or retry status. It does not migrate, claim transfers,
reconcile mutations, access the credential vault or issue provider writes. Journal
ownership and SQLite transactions end before metadata publication or a bounded
exact-ID provider read; completion reacquires ownership and validates the immutable
job and uploaded receipt again.

The metadata store changes only the exact scoped original identity when its full
visible node still matches the captured original. It publishes the validated
backup location, preserving newer positive/negative observations and completed
feed cursors. Exact-ID directory membership uses the normal listing visibility
rules without scanning the whole directory. In-flight older observations are
invalidated with the item and affected parents. These mechanisms are under
validation; the installed schema transition remains held under the
[deployment policy](development.md#flat-numbers-source-journal-schema21-held-prerelease-policy).

Confirmed native replacements use the same local job table with an explicit native
qualifier and a separately validated package receipt. The full original, current
and Trash backup identities must match the uploaded operation, captured reservation,
scoped namespace owner and completed queue. Native publication commits matching
current and backup metadata together, preserves newer or absent observations and
requires unlocked exact-ID reads when either identity is unknown.

Existing schema-21 native receipts with captured originals can also acquire these
jobs, including replacements whose earlier package callback was already marked
complete. A volatile startup cursor scans at most 16 indexed package rows per pass
up to a fixed high-water mark, then stops inspecting history. Read-only startup
retains that cursor across its short-lived journal handles. Fresh acknowledgments
enqueue their jobs transactionally; a direct package callback can admit its exact
historical operation separately. Schema-20 handling and ordinary legacy receipts
without a captured original keep their existing limits. Local regression evidence
is recorded in the [native metadata publication trial](benchmarks/icloud-native-package-backup-publication-2026-10-06.json);
A fresh live read-only startup also repaired completed native history; its mount
capture refused a newer provider revision. A separately registered fresh replacement
then passed recovery and independent current/Trash proofs. Its
[normal read-only remount](benchmarks/icloud-native-package-readonly-remount-before-apple-2026-10-06.json)
returned the exact complete B content tree before Apple opening, with the original
state and transfer rows preserved. This is bounded live evidence for the metadata
handoff and semantic remount; installed acceptance remains separate.

Already Applied standalone native Trash receipts use their own metadata queue.
Effective read-only startup now processes one due handoff and one due native
removal per pass. The existing schema20/21 metadata-only handle cannot claim
mutations, open credentials or migrate the journal. It validates the mapped
operation UUID, sequence, state, completed queue, account and exact typed removal
receipt before returning a job. Corrupt heads receive only a bounded cooldown;
their transfer records and receipts remain untouched. Missing publication tables
are explicitly skipped, and older metadata-writer schemas remain refused.

The four metadata due/finish closures use the existing per-Engine recovery gate
through local journal open, use and complete drop, so a historical read-only
observer waits for an in-process metadata owner to close. The gate covers no
Store or provider await; an external journal owner still causes a refusal.

The exclusive journal owner is released before an exact-ID read. Only Engine's
ordered `NotFound` can finish removal publication; active or restored observations
remain visible and pending. Provider and collection must match the configured
drive; a mismatch is deferred before returning an error. Finishing reacquires the
owner and compares the complete immutable mutation again. A historical native
Trash observer can also use a read-only recovery lease, without admission or
mutation workers. Completion records past receipt and metadata evidence, not
present cloud absence. The [local validation record](benchmarks/icloud-native-trash-readonly-publication-2026-10-06.json)
separates these controls from live removal-recovery and installed acceptance.

## Explicit flat Numbers source archives

The experimental import and exact-revision replacement paths distinguish the
caller's local archive layout from the provider's DATA/PACKAGE representation.
The default wrapped layout retains its exact required source root and legacy
wire shape. Explicit `flat_numbers` has no source root and requires a Numbers
destination or an already proven selected Numbers PACKAGE. It never converts
an existing DATA item into a PACKAGE based on its filename.

Admission seals the unchanged raw source in an anonymous read-only snapshot and
recomputes its bounded semantic V2 identity. The source snapshot, raw receipt
and request remain unchanged. For explicit flat Numbers only, payload-aware
begin derives a separate bounded deterministic transport ZIP under the exact
destination-name wrapper. Strict wrapped semantic V2 must equal the original
flat source before returning an allocation checkpoint. That checkpoint records
the transport size, digest and root; allocation uses the transport size. Stream
rederives it from the sealed source and compares the complete receipt before HTTP.
No network await occurs while the worker holds its journal lock.

Fresh flat package checkpoints use version 2 with a required transport receipt;
wrapped version 1 serialization is unchanged. Legacy flat version 1 checkpoints
remain readable for recovery inspection but cannot allocate, stream or register
the old raw transport. Structural receipt errors refuse before HTTP; a valid
shape with an altered size or digest is detected during stream rederivation.
Retained inspection never re-prepares or allocates. Independently downloaded
current and Trash archives still require the actual provider-name wrapper and
strict equality to the original source.

A feature-only read observer can bind a previously imported owned Numbers test
document to a separate fresh observation run. Explicit flat preflight/postflight
arms require a present null source root and scan the unchanged local archives
with semantic V2; downloaded current and Trash archives still require their exact
provider-name wrapper. The postflight binds distinct original/current identities,
original Trash revision and both source contents. Existing wrapped/Pages arms
retain their original scope. This observer does not independently establish the
writer's journal receipt, perform mutations or claim application acceptance.
Its public failures retain only fixed observer-stage labels and discard underlying
errors and contexts; exact identity, revision and content guards remain mandatory.

The NativeFinal metadata producer also accepts a required-present null source
root within its original owned run and document namespace. Any non-null root
must still be exactly `Source.numbers`; a missing field is refused. Postflight
requires matching A/B layouts. This producer uses the existing root field rather
than the recovery harness's separate `source_layout` field. It generates the
generic full-metadata fixture from actual provider entries and independently
checks current content, original Trash content and final metadata fences. Local
admission tests do not establish an actual Apple preflight or postflight result.

The feature-only retained Numbers reader defaults to `changed_only`: the current
item must have a different revision from the retained reference. Explicit
`current_snapshot` permits either the same or a different observed revision while
retaining exact account, collection, parent and item bindings. A supplied expected
current revision remains mandatory in either mode. The reader acquires the current
parent envelope and fences the complete PACKAGE transfer against that current
metadata. Its output is a current provider reference, not an edited source or a
browser export. Missing mode preserves legacy behavior; null or unknown modes
are refused.

The feature-only native final-confirmation recovery harness accepts explicit flat
Numbers sources alongside wrapped sources. Flat registration requires a present
null root and `flat_numbers` layout for both source proofs; wrapped registration
keeps its original string root and serialized shape. Both paths bind the original,
current and Trash identities and their semantic V2 proofs. Recovery delegates
inspection of the same operation and vetoes mutation entrypoints. This harness
does not widen the installed daemon's write scope or establish Apple fault
acceptance by itself.

Journal schema 21 persists distinct `flat_numbers_archive` and
`flat_numbers_replacement_archive` kinds, with versioned query indexes and
publication triggers. Existing wrapped records retain their serialized fields.
Older writers must refuse schema 21 rather than discard unknown semantics.
Read-only recovery accepts the supported range without migrating, and narrow
ordinary metadata repair accepts existing schemas 20 and 21 only. The installed
transition remains held. Synthetic admission and transport checks do not prove
Apple Numbers reopening, export fidelity or complete iCloud support.


## Feature-only standalone native Trash process-loss validation

The isolated write probe can wrap the real native Trash mutation provider with
a scope-bound receipt-loss guard. It checks the original account/collection/item,
prepared identity and raw journal authority before and after provider I/O,
releasing the journal mutex before every network await. After one genuine Removed
receipt it fsyncs an exclusive private marker and exits before the worker's local
acknowledgement. A separate recovery mode binds the same operation and permits
only reconciliation. An Uncommitted inspection becomes Indeterminate rather
than returning the operation to the mutation queue. Other mutation and upload
entrypoints refuse.

The finite registration retains the original 600-second deadline across loss and
recovery, requires an immutable explicit flat Numbers source and a fresh owned
public import, and privately verifies the real encrypted MayHaveSent checkpoint.
Its independent read-only preflight uses an explicit new-arm validator rather
than weakening older fixture contracts. Post-recovery content inspection checks
current absence and the exact original's full semantic V2 content in Trash.
Historical public read-only observation and a fresh mount are separate live
endpoints. The guard is unavailable in normal builds and does not grant an
installed account write capability. Synthetic actual-child coverage is recorded
in the [local trial](benchmarks/icloud-native-trash-receipt-loss-guard-2026-10-06.json).
