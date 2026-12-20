# Validation record

## Canary 2 release checkpoint — 10 October 2026

[Canary 2](https://github.com/Dandiccf/cirrove/releases/tag/v0.2.0-canary.2)
is published with the experimental native iCloud preview. Its
[complete local check](benchmarks/icloud-final-release-check-2026-10-10.json),
[seven successful main CI jobs](https://github.com/Dandiccf/cirrove/actions/runs/38053590436)
and [package verification record](distribution.md#canary-2-published-snapshot)
are separate from the [six bounded iCloud acceptance criteria](benchmarks/icloud-full-integration-acceptance-2026-10-10.json).
This checkpoint preceded the change to the regular-release upgrade policy in
0.2.0. Its documented provider and format limits remain applicable.

The sections below preserve historical checks and their original scope. Dates,
test counts and open gates belong to those checkpoints, not the current release.

## Historical baseline — 6 September 2026

Date: 2026-09-06. Local environment: Arch Linux, kernel 7.1.9-arch1-2,
Rust 1.98.1, FUSE 3.18.2.
This is evidence for a **read-only development preview**, not completed real-provider
acceptance for roadmap stages 1–3.

## Local checks

- Formatting and strict Clippy cover all crates and test targets.
- Default workspace suite at this checkpoint: **356 tests passed**, with 75 ignored. CI runs 58
  of those 75 separately through kernel-FUSE and desktop steps; the remaining 17 are
  subprocess fixture entry points, capacity benchmarks and one host-keyring test,
  each excused by name in `scripts/ci-coverage.py`, which fails the build if an
  ignored test is neither run nor excused.
- Built both binaries and generated workspace Rustdoc.
- Executable smoke test passed: synthetic staging, status, competing ownership,
  recovery after SIGKILL, SIGTERM and socket cleanup. Two observer-script tests pass.
- The systemd user-unit template was verified with the locally built daemon path.
  Actual desktop installation and live account evidence are tracked privately.
- Real desktop Secret Service test passed: 64 updates to one uniquely named
  synthetic checkpoint, independent reads through fresh encrypted sessions, and
  removal. Run it explicitly with
  `cargo test -p cirrove-auth --test desktop_vault --locked -- --ignored`.
  No existing credentials are read or changed by this fixture.

## Authentication and Graph transport

Synthetic OIDC tests require a valid RSA signature, issuer, audience, nonce and
expiry. Callback tests reject wrong state, host, method and duplicate parameters.
A 32-caller expiry test causes exactly one refresh, persists the rotated grant and
keeps a delayed old-token 401 from expiring the newer token. A keyring-save failure
prevents publishing the replacement grant. The RSA fixture key is intentionally
public and used only for offline tests.

Local HTTP fixtures test delta translation, tombstones and linked-drive identities;
410 recovery signalling; 429 cooldown; stalled-request cancellation; rejected
foreign continuations and authenticated redirects. Content checks verify exact
ranges, reject version changes and oversized/incorrect bodies, and assert that
Graph bearer headers never reach signed-content requests. Download throttling is
shared with metadata calls. Package fixtures verify that OneNote-style and future
package types do not abort a delta or children listing. cTag tests allow metadata-only
changes during a download and reject changed content, retaining eTag fallback coverage.

These fixtures do not authenticate to Microsoft or establish real token-refresh,
consent-policy, CDN or SharePoint behavior.

## Storage and actual filesystem tests

Storage checks preserve old indexes until a staged refresh finishes, reopen
interrupted pagination, isolate accounts, apply final occurrences/tombstones and
reject out-of-order pages. Foreground observations newer than a feed round survive
that round and yield to the next one. Stable inode batches survive database reopen.
Shortcut ancestry queries exclude unrelated subtrees and terminate parent cycles.

The content tests check 32-reader coalescing, offsets beyond 2 GiB in a synthetic
3 GiB file, offline cache reuse after restart, corruption recovery, interrupted
publication cleanup, quota enforcement and shared-failure retry suppression.

The read-only baseline ran against **real kernel FUSE mounts** in temporary directories:

- Normal file reads, linked-library projection, duplicate-alias inodes, deep
  traversal, large seeks, EROFS on writes, stable inodes/cache after restart,
  ejection/remount and folder navigation during 96 stalled application reads, all
  released by shutdown with ENODEV.
- The actual account manager's automatic remount, persisted disable/enable,
  refusal to obscure a new local file, shutdown cleanup and restart.
- Refusal to claim another account's mount at the same path.
- Recovery after killing a synthetic mount process, with matching account UUID
  ownership and readable content through a newly started manager.
- Shared read-only and private copy-on-write Python mappings; a private modification
  does not change shared bytes. A synthetic 3 GiB mapping can read beyond 2 GiB while
  the application process's peak RSS stays below 128 MiB.
- A content change through the provider exposes a new regular-file inode, including
  file shortcuts, while open old mappings retain their bytes. A following rename
  with the same cTag reuses both inode and cached content with no new range request.
- A burst of 96 simultaneous 64 KiB reads from distinct 3,100,000-byte files completes
  while cached folder listings retain independent capacity. The fixture adds 250 ms
  per content request and the cache makes 96 range calls, without retries.
- Provider change hints expose a new file and subsequent rename through actual
  mounted paths, including a previously cached negative lookup. The timer is set
  to one hour so polling cannot satisfy the test.

An early stalled-read run exposed an EINTR retry loop during shutdown. The stopped
mount now returns ENODEV; the corrected test passed. Its old fixture process and
mount were cleaned up. No existing cloud mounts or data were changed.

Regression evidence before these fixes: shared mmap returned ENODEV; a package
aborted its containing listing; 64 of 96 burst reads returned EAGAIN. All three
corrected cases passed. The burst's 20 cached directory listings measured p50
1.10 ms and p95 3.00 ms locally. This is simulated thumbnail-style I/O, not a run of
Nautilus's actual thumbnailers or a real-provider performance claim. The sample
directory contains one entry; the separate benchmark below covers 525 entries.
The repeat command and measurements are in
[synthetic-thumbnail-burst.json](synthetic-thumbnail-burst.json).

The optional metadata content-tag field is backward-readable from prior preview
databases. The revised cache/inode keys can cause a one-time cold cache and changed
regular-file inodes on upgrade. Old cache blocks remain quota-accounted and evictable;
no cloud data is written. Mappings still cannot demand an uncached historical version
after it changes remotely; see [FUSE semantics](architecture.md#fuse-and-lifecycle).

## Local performance fixture

The isolated debug-build benchmark performs 20 cold/warm reads of 3,100,000-byte
files and 20 listings of a 525-entry cached directory. Its synthetic provider adds
50 ms latency; it performs no Graph, OAuth or internet traffic.

| Operation | p50 | p95 |
| --- | ---: | ---: |
| Cold content read, metadata already indexed | 123.07 ms | 142.97 ms |
| Warm content read | 1.45 ms | 1.96 ms |
| Cached directory listing | 10.16 ms | 11.12 ms |

There were 20 provider range calls for the cold reads and zero for warm reads.
Process peak RSS was 76,616 KiB, including fixture generation and the FUSE service
in one process. This is not an isolated daemon-memory measurement. The native Graph
adapter additionally checks metadata before and after uncached blocks, so these
figures must not be presented as real OneDrive latency.

Machine-readable evidence and the repeat command are in
[synthetic-performance.json](synthetic-performance.json).

## GitHub CI

The [foundation CI run](https://github.com/Dandiccf/cirrove/actions/runs/34014890227)
passed at `fa22f21`. The [read-only preview CI run](https://github.com/Dandiccf/cirrove/actions/runs/34018513735)
passed on Ubuntu 24.04 at `c4a877eb17e1539c42d4199ac78cebcf035b8e3b`.
Formatting, strict Clippy, all 37 default tests, both explicit kernel-FUSE lifecycle
tests, binary builds, executable smoke and Rustdoc completed successfully. The
keyring check and benchmark remain separate local checks described above.

The [mapping and concurrent-read CI run](https://github.com/Dandiccf/cirrove/actions/runs/34020162248)
passed on Ubuntu 24.04 at `1e301dc541ecad23622409ab4d9aed524628a7d1`.
All 39 default tests and five explicit kernel-FUSE tests passed, including the
memory-mapping and 96-reader cases. Formatting, strict Clippy, builds, executable
smoke and Rustdoc also passed. The kernel advertised direct-I/O mmap support on
both the local Arch session and this Ubuntu runner.

## Upload components under development

The default suite now includes ten local HTTP upload fixtures, eleven journal
tests and eight transfer-worker tests. They cover exact ranges, private session
checkpoints, name collisions, conditional commit conflicts, zero-byte files,
content-hash reconciliation, persisted backoff, cancellation and secret-store
failures. Empty or malformed saved checkpoints trigger remote-content reconciliation
instead of repeated parsing failures. An old journal schema migrates while retaining
pending bytes and ordering.

Opt-in write-consent tests verify that existing grants remain read-only and that
refresh preserves the chosen permission mode. The developer write command rejects
read-only grants, enabled accounts and competing account owners before cloud access.
See [isolated write validation](write-validation.md) for the prepared live workflow.
These synthetic results do not establish Microsoft final-commit semantics or
writable FUSE correctness. An isolated business-drive run additionally passed
the basic write command with generated files: upload/readback, name collision,
empty file, conditional replacement, stale revision, and a competing edit before
final commit. The competing edit remained intact and the staged upload became a
conflict. This is limited fixture evidence, not a general concurrency guarantee;
personal-drive commits and broader real recovery checks remain unverified.
Account identifiers and live logs are retained privately. Ordinary mounts remain
read-only.

## Namespace components under development

Five additional HTTP fixtures cover conditional PATCH/DELETE, Unicode names,
collision/stale ETag rejection, lost responses, remote type checks and conservative
missing-item reconciliation. Seven journal/worker tests cover shared upload ordering,
schema migration, stale attempts, retained indeterminate outcomes, cancellation and
actual child-process SIGKILL before/after acknowledgement. The crash tests exposed
and fixed a receipt serialization ambiguity before live validation.

An isolated business-drive fixture passed folder creation, file rename/move with
byte readback, name collision, stale rename, confirmed file removal and stale-delete
protection. A following run also passed folder rename and move while retaining
and reading back an existing child. Account identities, real item IDs and logs
remain private. These checks
do not establish writable FUSE save semantics or the full provider matrix.

## Change notification implementation

Five transport fixtures cover signed endpoint parsing, Graph bearer isolation,
background permit release, real loopback WebSocket handshakes, Socket.IO namespace
acknowledgement, event ACKs, heartbeat expiry, oversized messages, renewal and
cancellation. Three service fixtures cover push-triggered deltas, retained hints
during active work, burst coalescing, Retry-After, reconnect catch-up and stable
polling for adapters without notifications. The actual FUSE check above verifies
that these changes reach mounted paths.

An isolated business-drive test subscribed through the official Graph Socket.IO
endpoint and observed its uniquely generated folder, then two conditional renames,
in deltas requested because of notifications. The test uses no polling to satisfy
that condition. Provider
delivery can still be delayed; this result is not a low-latency guarantee. Further
personal-account, linked-library and long-session checks remain open. Actual
identifiers and timings remain in private local evidence. See
[the notification decision](adr/0003-change-notifications.md) for the acceptance
plan and repeat command.

## Recently used directory freshness

Eight additional default tests cover bounded activity leases, scheduling fairness,
error backoff, cached and cold navigation while another listing stalls, activity
that cannot bypass throttling, and fresh observations surviving empty/unrelated
deltas. Repeated identical observations do not emit another filesystem reload.

The initial activity commit passed one CI run but failed the concurrent cold-listing
fixture in another. A four-writer store regression reproduced SQLITE_BUSY during
the new metadata comparison's deferred read-to-write transaction upgrade. Directory
observation and delta staging now start immediate transactions before their
read/modify/write work, so writer admission uses the bounded busy timeout. The
regression passes, including mixed observation/delta writers, and verifies every
worker's final listing. Network work remains outside the transaction.

A ninth kernel-FUSE test verifies new, renamed (including Unicode) and deleted
entries while a content read remains blocked. It disables push and sets the delta
timer to one hour; the bounded directory worker must make each change visible.
The existing push test stalls the activity listing so push remains its only route
to fresh metadata. Both mechanisms therefore have independent mounted-path checks.

One full local FUSE run encountered a transient busy mount in the existing
ejection fixture; its isolated repetition passed. The fixture now requires an
ordinary unmount within two seconds, retrying only EBUSY and never forcing a detach.
The full nine-test run then passed. The source of the transient busy state was not
established; this is not proof of a fixed production mount-lifecycle defect.

A subsequent CI run passed the metadata tests but encountered Busy when an existing
upload-journal fixture reopened after dropping its owner. Parallel crash tests can
briefly retain inherited flock descriptions between fork and exec. The test-only
reopen helper permits up to one second for Busy; other errors return immediately,
and held-owner exclusion remains an immediate assertion. This does not change
production ownership or prove a process trace of that CI failure.

An isolated business-drive check additionally passed actual Graph listings through
a kernel mount: creation of one generated child folder and two conditional Unicode
renames appeared in the mounted directory. A validation-only root baseline and
disabled push excluded Graph delta/notifications from satisfying the check. Each
sample followed an already completed directory listing; acknowledgement-to-mount
visibility and page counts are recorded privately. The temporary mount stopped
cleanly after success and the generated fixture was retained. The installed daemon
and its ordinary read-only mount were not changed.

This establishes only the small generated-folder case on the selected business
drive. Graph listing-to-desktop latency, multiple large active directories, request
cost, content reads and indefinitely visible windows remain separate validation
gates. No installed-runtime upgrade is implied by building or merging these changes.
See [the repeat command](write-validation.md#check-directory-freshness-through-an-actual-mount).

## Open application handles during shutdown

A mounted desktop upgrade detached its read-only filesystem but the daemon did
not exit before the service stop timeout. A new kernel regression reproduced that
behavior by retaining both an application file descriptor and a directory
descriptor: the old session join finished only after those descriptors closed.
The original process's exact retained descriptors were not traced.

The session now retains its own FUSE connection-control descriptor when mounting,
unmounts before disconnecting the connection and joins its request threads. Missing
control access rejects the mount explicitly. The regression passes with handles
still open and checks that a second mount with the same account identity remains
readable. A separate subprocess test sends SIGTERM to a synthetic account manager
while the parent retains both handles; the whole child process exits successfully,
the mount disappears and the account state can be owned again.

All eleven local kernel-FUSE tests pass, including read/mmap consistency, lazy
ejection recovery, thumbnail contention and the two new lifecycle checks. These
are synthetic fixtures with no cloud credentials. They do not prove every possible
shutdown failure, writable-save draining, or a successful installed desktop upgrade.

## Actual notification renewal

An isolated business-drive run of the notification validator with `--check-renewal`
completed its real approximately 50-minute renewal, established the replacement
connection, and observed a subsequent generated-fixture rename through a fresh
notification-triggered delta. All four generated changes passed and the test
process exited successfully. Event details and provider timings remain private.
This closes that particular business-drive renewal check, not the wider personal
account, suspend/outage, delivery-latency or 24-hour acceptance matrix.

## Experimental local application saves

The generation journal and initial writable FUSE API now pass 118 default workspace
tests and fourteen actual kernel-FUSE checks on the local development system.
Formatting, strict workspace clippy, build, service smoke checks, two observer tests
and Rust documentation also pass. The three new kernel checks use only generated
local fixtures, without cloud credentials or changes to installed mounts.

The writable checks cover create, partial overwrite of an existing version,
truncate, repeated fsync, immutable generations during an outstanding upload,
and offline remount. A blocked hydration leaves cached directory browsing and an
independent local save operational. Closing a read-only preview cannot seal an
unfinished write; a regression first reproduced that behavior, then passed after
restricting save sealing to write handles. A subprocess test kills the synthetic
filesystem daemon while a separate application holds a write handle, then checks
both the sealed generation and newer dirty bytes through an offline remount.

Additional journal tests inject metadata and queue-commit failures, exceed storage
quota, reject incomplete hydrated sources, and kill a process after a saved version
and subsequent unsealed edits. A synthetic upload worker resumes an interrupted
first generation and then uploads its successor with the predecessor's confirmed
identity and ETag. Generation eligibility also retains ordering against namespace
operations when remote creation assigns a new item ID.

This is initial mounted-write integration, not completion of milestone 2. The
normal daemon still mounts read-only. Atomic replacement, writable folder/name
operations, conflicts in the desktop UI and broader live-provider application-save
validation remain open. Writable mmap and metadata
changes are explicitly unsupported. Process kills and injected storage failures do
not establish physical power-loss or physical disk-full behavior.

## Automatic uploads and writable-session shutdown

The experimental session now owns its upload workers and stops mutating callback
admission before draining local edits. The updated code passes 121 default workspace
tests and eighteen actual synthetic kernel-FUSE checks. Formatting, strict Clippy,
workspace build, service smoke, two observer tests and Rust documentation pass.

Four additional mounted tests verify:

- Consecutive application saves upload automatically in order; an unsealed edit
  on an open handle is sealed by shutdown and uploaded after restart.
- Stalled provider and keyring futures that ignore cancellation cannot indefinitely
  block shutdown; local snapshots remain exact and require remote reconciliation.
- Shutdown waits for a previously accepted write blocked on local journal storage,
  then preserves its exact bytes before detaching the mount.
- Insufficient snapshot quota returns a shutdown error while retaining the dirty
  working file and releasing the temporary mount.

A generated-folder business-drive run also passed two application saves through an
actual writable mount. A separate application process wrote and fsynced two versions
of a Unicode-named file; both generations uploaded automatically, their size/hash
matched the application reports, and independent Graph content readback matched the
final snapshot. The temporary mount shut down successfully. The test used only a
new run-owned folder and retained its synthetic cloud file and private evidence.
Its guarded adapter did not index the account or expose existing files for mutation.
This is one small business-drive fixture, not a latency distribution, large-file
benchmark, personal-account check or desktop-application save matrix.
Atomic replacement, folder operations, physical disk failure and the ordinary
application compatibility matrix remain open.

### Kernel test isolation and memory measurement

The first CI pair for the writable-session change had one passing run and one
failure in existing read-only tests: an application-memory assertion and the
thumbnail-burst deadline. A controlled child-process experiment reproduced a
measurement defect: `ru_maxrss` could include inherited memory before exec even
when the Python application's own address space remained small. The mmap test now
uses that application's `/proc/self/status` `VmHWM`, retaining the 128 MiB limit
and all byte/mapping assertions.

The original CI log did not separate thumbnail file opening from active reads, so
the exact phase responsible for its timeout is unknown. Setup and the subsequent
96-reader burst now each have a bounded deadline; cached-directory requests still
must finish within 500 ms and no content request may fail or be retried. Independent
kernel fixtures run sequentially in CI to avoid competing with these latency
checks. Internal request/account concurrency remains tested. The pre-change suite
also passed a local two-CPU run; that pass does not explain the CI timeout or
establish a runtime performance fix.
The corrected fourteen-test read-only kernel suite passed with two CPUs and
sequential fixtures. The 121 default workspace tests and strict Clippy passed again;
these corrections change the validation harness, not the live-tested runtime.

A later push run at `db9bfe3` timed out during the active burst with 93 of 96
provider reads started; its parallel PR run passed. A local two-CPU reproduction
passed in 7.97 seconds, with 6.34 seconds of user CPU time. This does not establish
the cause of the CI host's delay. Each 64 KiB application read loads a distinct
3,100,000-byte cache block, so this fixture generates and durably caches nearly
300 MB, including eviction under its 16 MiB quota.

The burst now has a 60-second completion bound, allowing the separate bounded
queue and provider phases, without treating 20 seconds of aggregate disk throughput
as a product requirement. Every cached directory request must still finish within
500 ms. Navigation is sampled throughout the entire burst, including later queued
waves and eviction, rather than only at its start. Every read must return correct
bytes without failures or provider retries. Output includes elapsed time, sample
count and maximum navigation latency; the containing sequential CI suite has a
150-second bound. This is a validation correction, not a runtime performance fix
or real-provider latency claim.

## Required before calling stages 1–3 complete

- Cirrove's own Microsoft app registration, real consent and verified work-account,
  tenant and drive selection.
- Real access-token expiry/refresh, revoked consent, keyring locking/unlocking and
  recovery across a desktop/service restart.
- Linked SharePoint folders, folder-only permissions, duplicate shortcuts, removed
  links and revoked targets on real accounts.
- At least 24 hours of read-only operation, including a controlled network outage
  and recovery. No completed soak test is claimed.
- Real-provider cold/warm p50/p95, request counts and ordinary application previews;
  synthetic performance does not satisfy that gate.
- Repeat the recovery checks on another supported system; CI covers the synthetic
  Linux path, while real-account behavior still needs desktop validation.

Writes, pinning, conflict recovery, desktop badges/settings, Google Drive and iCloud
remain later milestones. Unit tests and orderly reopen tests do not simulate actual
power loss, hardware failure or every application behavior.


## Save/rename/save lineage and shutdown follow-up

Nine journal fixtures exercise operation chains across uploads and namespace
changes, including restart after a lost rename response, conflicting edits,
cross-kind successor exclusion, schema-5 migration, rollback of a local rename
when its intent transaction fails, and rebinding more than one claim batch.
A worker regression additionally verifies that a reconciled rename containing
another actor's newer file content becomes a conflict and retains the next local
save. A controlled run against the former unconditional acknowledgement failed
that regression; the corrected journal and worker passed. Unknown content lineage
requires review instead of allowing a later upload to adopt it as a safe base.
These are synthetic journal/worker checks. Mounted rename, atomic replacement and
real-provider save/rename/save validation remain outstanding.

A repeated writable-session run exposed a test synchronization error: unrelated
FLUSH callbacks were counted as admission of the intended blocked write. The test
now keeps the application descriptor in a separate Python process and gates its
write after the initial fsync callback drains. Its original shutdown deadline,
retained-byte assertion and requirement to finish with the application's handle
still open remain. Another assertion now permits the retained upload to be pending
or require verification: an early FLUSH can legitimately let the worker claim it
before cancellation. Both cases must retain the exact bytes and resume to the
correct cloud content.

The same investigation exposed intermittent EACCES on the first file creation.
A controlled temporary fault injection invalidated the root inode while its initial
GETATTR response was outstanding and reproduced the failure. Skipping invalidation
of the mount's fixed, synthetic root attributes passed that same injected ordering.
Child entry invalidations remain active; directory handles do not enable kernel
readdir caching. Diagnostic delays and logging were removed afterward. Twenty
consecutive runs of the final four-test writable suite passed (80 test executions).
This is bounded local synthetic evidence, not sustained real-provider acceptance.


## Sparse namespace and actual mounted file relocation

Thirteen additional default fixtures cover metadata-only identity, name/intent
rollback, local collisions, explicit foreign-name conflicts, collection isolation,
case policies, attachment after an old name is reused, stale hydration, zero-byte
truncation, receipt/remote-alias atomicity, schema-6 migration and delayed memory
publication. A renamed 500 GiB metadata object reserves no working bytes under a
1 KiB quota. The projection regression publishes newer snapshots before older
callbacks and checks that both the final name and assigned remote alias survive.

Two additional actual synthetic FUSE tests exercise separate Python applications:

- A 500 GiB online-only file is renamed and moved under a 1 MiB spool quota, with
  stable inode and zero content reads. An occupied destination is preserved. The
  session is shut down with a stalled mutation and its journal is reopened. A lost
  retry response is reconciled without replaying the move, after which a mounted
  truncate/write/fsync follows the confirmed move's ETag and uploads correctly.
- A lost move response is followed by another actor's content change. The next
  mounted save stays pending behind the resulting conflict; local bytes remain
  readable and retained after shutdown, and the foreign cloud content is preserved.

The first mounted truncation attempt failed with ENOSPC because Linux stripped
O_TRUNC from OPEN before a later SETATTR. Requiring FUSE_ATOMIC_O_TRUNC made the same
large-file test pass without hydration. A parallel fixture's immediate journal
reopen also saw Busy while another test fork briefly retained its lease descriptor;
the test now retries only Busy for at most two seconds, without displacing any owner.

These checks cover regular-file relocation in isolated synthetic mounts. The
ordinary manager remains read-only. Writable directories, open-unlinked handles,
atomic replacement, clean-object retirement, later remote-edit rebasing, full
application compatibility and real-provider mounted rename/save acceptance remain
outstanding. No installed daemon or existing cloud document was changed by these
checks.

The completed local verification run passed 144 default workspace tests, all 20
actual synthetic kernel-FUSE checks, formatting, strict Clippy, workspace build,
executable service smoke, two observer tests and Rustdoc. These counts include the
previous lineage and lifecycle cases; they do not establish real-provider readiness.

## Ordered metadata observations

Two controlled regressions failed before this fix: a held directory response
returned an old name after a newer listing committed, and a held item response
restored an older content revision and size. Both now use the newer committed
metadata, even when the provider goes offline before releasing the old response.
A third engine fixture verifies a bounded retry when the newer observation has
not established a complete directory view.

Thirteen store fixtures cover moves across parents, unrelated scopes, unknown-parent
deletions, empty deltas, replacement baselines, request ordering across paginated
feeds, transaction rollback, schema-3 migration, database-bound tickets, unchanged
observations, coherent cached listings and negative observations. Foreground absence
preserves the committed delta baseline and yields to a later-started feed.

An additional actual kernel-FUSE fixture holds a cold directory response while a
newer delta renames its child. A separate Python application's listing sees only
the new name after the old response is released, with zero content reads. All 160
default tests and 21 actual synthetic FUSE tests passed, including existing navigation
under load and writable-session recovery. Formatting, strict Clippy, workspace build,
executable smoke, two observer checks and Rustdoc also passed. These tests use synthetic providers;
they do not establish real-provider latency or complete the outstanding clean-object
retirement and remote-edit rebasing work in experimental writable mounts.

The PR CI passed this increment, while its parallel push CI found account-lock
contention during immediate synthetic session restart. A local concurrent rerun
reproduced it in a second restart fixture. Both fixtures now assert that the old
Engine has no remaining owner, then permit only WouldBlock for at most two seconds
while forked helpers release inherited lock descriptors at exec. Production locking
is unchanged. The corrected six-test concurrent suite passed ten consecutive runs
(60 executions), and the full 160-test default suite also passed again.

## Releasing acknowledged working copies and following remote changes

A synthetic kernel-mount regression against the preceding implementation reproduced
permanent retention of a closed, acknowledged working copy. The current mount
fixture verifies that acknowledged upload payloads are collected while an open
application still retains its working bytes. After the last handle closes, working
storage is released and a foreign remote edit/rename becomes visible with the same
local inode. A subsequent mounted save uses that newer remote ETag and uploads
successfully. Restart, a further metadata-only rename with no hydration, and remote
deletion also pass. A second deletion case removes the remote file before its last
local handle closes; an ordered NotFound observation removes the cached entry and
permits cleanup without leaving a ghost file.

Eight journal fixtures cover the acknowledged frontier, dirty/pending/in-flight
retention, stable aliases, reactivation, failed detach transactions, interrupted
cleanup and schema-7 migration to journal schema 8. Cleanup refuses symlink targets,
retains unknown spool files and retries acknowledged-payload removal after a failed
metadata checkpoint. Four service unit fixtures cover new access and edits during
a held metadata request, cancellation of an uncooperative provider, failed local
publication and delayed callbacks, and per-object backoff across idle passes.
Three store fixtures and one engine fixture check ordered NotFound publication,
rollback and supersession by newer positive metadata or complete parent listings.

The final local run passed 176 default workspace tests and all 22 actual synthetic
kernel-FUSE tests, plus formatting, strict Clippy, workspace build, executable service
smoke, two observer checks and Rustdoc. These tests do not access live cloud accounts
or replace the installed service. Full application atomic-save behavior,
open-unlinked files, writable directories, alias/history retention at scale and
real-provider mounted acceptance remain open.

## Regular-file unlink and retained open streams

Six additional journal fixtures exercise deleting an online-only file without
reserving its contents, name reuse with independent streams, create/delete ordering,
later descriptor writes, transaction rollback, conflict/uncertainty retention,
schema-8 migration and recovery of a previous process's local-reader barriers.
The deletion still waits for its confirmed remote predecessor; releasing a local
reader barrier cannot bypass that receipt dependency or remove retained bytes.

Five additional actual synthetic FUSE tests cover open-handle reads and truncation
after unlink, zero link counts, name reuse, absence of later orphan uploads, restart,
zero-hydration deletion of a 500 GiB virtual file, a held range request, spool quota
failure, and shutdown with a provider that ignores cancellation. The held-read fixture
initially blocked another application's sibling-file create because preservation
ran inside unlink. Moving preservation behind a persisted background barrier made
the same scenario pass: local unlink and the independent save finish while the
provider read stays held, but the cloud DELETE remains ineligible until readers are
safe. Quota failure keeps the cloud content until the last reader closes; shutdown
cancels an uncooperative range request and restart resumes the retained deletion.

The full local run passed 182 default workspace tests and all 27 actual synthetic
kernel-FUSE tests, formatting, strict Clippy, workspace build, executable smoke,
two observer checks and Rustdoc. No live cloud documents or installed services were
changed. Atomic replacement of open files, detached-data recovery and cleanup,
restoration of the same remote identity and broader provider/application acceptance
remain open.

## Separate local identities and provider lookups

A journal regression now refuses provider metadata whose opaque ID equals an
unrelated, unacknowledged local ID, retaining the local name, bytes and revision
across restart. Created-file receipt checks assert that a provider ID does not
resolve through the local-identity query, and vice versa, before and after restart.
A projection fixture models two identity domains with equal strings, checks that
their working streams remain distinct after a binding update and a delayed callback,
and still rejects two owners of one provider identity. That fixture isolates the
lookup boundary; it does not perform a durable binding transfer or FUSE replacement.

The full local run passed 184 default workspace tests and all 27 actual synthetic
kernel-FUSE tests, plus formatting, strict Clippy, workspace build, executable smoke,
two observer checks and Rustdoc. Existing mounted rename, handoff, unlink and restart
fixtures pass with the separated lookup paths. The journal schema remains 9, and
no live cloud documents or installed service state were changed. Joint binding
transfer, multi-object operation prerequisites and atomic application replacement
remain open.

## Two-object replacement in the journal

Six completion-prerequisite fixtures distinguish the target's content/ETag base
from prior source operations and guarded cleanup. They cover an uncertain target
publication across restart, failed/conflicted prerequisites, independent-file
progress, namespace prerequisites, explicit verification, validation before source
reads, transaction rollback and schema-9 migration. Ordering dependencies never
supply another file's identity or consume its linear content successor.

Nine additional journal fixtures exercise atomic local path takeover with retained
victim streams, later writes to detached bytes, active-binding transfer with upload
acknowledgement, later saves/renames, two pending creates, source cleanup and conflicts.
They also cover rollback after local path changes and after all binding changes,
reconciliation after restart, consecutive pending replacements, snapshot-quota failure,
a 500 GiB victim without local hydration, process-local reader barriers, already
cached source/target files and schema-10 migration. The owner-index check confirms
indexed lookup and refusal of a second active provider binding for one object.

The full local run passed 199 default workspace tests and all 27 existing actual
synthetic kernel-FUSE tests, plus formatting, strict Clippy, workspace build,
executable smoke, two observer checks and Rustdoc. The FUSE checks are regression
coverage for existing mounted behavior; **they do not exercise mounted replacement**.
FUSE still refuses replacement of an occupied path. Atomic in-memory publication,
background preservation of old readers, uncached-source preparation and actual
application/provider replacement acceptance remain open. No live cloud documents
or installed service state were changed.

## Atomic publication of local namespace changes

Journal schema 12 records one coalesced change marker per local object. The mount
publishes the complete changed set at a committed database frontier, including all
sides of ownership transfers. Four journal fixtures exercise repeated writes with
128 unchanged objects, indexed incremental reads, actual schema-11 migration,
restart, missing publication structures, transaction rollback and clock exhaustion.
Four projection fixtures exercise target-binding transfer in adversarial object
order, chained replacements with delayed callbacks, rejected incomplete/corrupt
batches and acknowledgement rollback followed by successful retry. Old, intermediate
and current local streams retain their separate bytes.

The final local run passed 207 default workspace tests and all 27 existing actual
synthetic kernel-FUSE checks, plus formatting, strict Clippy, build, executable
smoke, two observer checks and Rustdoc. SQLite snapshot reads and decoding leave
cached projection lookups available; final index publication holds the projection
lock. These checks do not establish a new latency bound or large-library capacity.

The ordinary service remains read-only, and experimental FUSE rename still refuses
an occupied destination. Replacement-specific reader preservation, deferred
preparation of uncached sources and actual mounted application-save acceptance
remain open. The 10,000-object namespace limit bounds a publication batch; removing
that limit requires bounded transaction groups and retained-history cleanup.
No installed service, credentials or cloud files were changed.

## Mounted regular-file replacement and deferred source capture

Experimental FUSE rename now replaces an occupied regular-file path, including
when its source exists only online. Local namespace acceptance does not wait for
source downloads. Journal schema 13 retains a `Preparing` operation until the
original source version has a complete immutable snapshot. Target publication
and guarded source cleanup remain behind separate receipt and reader barriers.

Nine journal fixtures exercise source/target identity separation, newer edits
during preparation, source-move receipts, quota failure, blocked conflicts with
independent-file progress, schema-12 migration and refusal of missing/future
schemas. They also check attempt fencing, ownership across asynchronous downloads,
restart reader gates, reclamation of identified capture temporaries, adoption after
failed final SQL publication, same-length corruption detection using the durable
checksum, and refusal of delayed hydration after provider-binding transfer.

Four additional actual synthetic kernel-FUSE tests use separate application
processes. They cover two consecutive atomic saves with retained old descriptors,
replacement of an online-only source while its download is held, a held old-target
range read while independent saves continue, and shutdown/remount during source
capture. Old descriptors retain their own bytes and zero link counts. Conditional
source cleanup waits until readers are safe and target publication is acknowledged;
writes through detached descriptors remain local recovery data.

The final local run passed 216 default workspace tests and all 31 actual synthetic
kernel-FUSE checks (15 read-only-suite checks and 16 writable-session checks), plus
formatting, strict Clippy, workspace build, executable smoke, two observer checks
and Rustdoc. The nested helper result in the read-only suite is not counted twice.
These checks use synthetic providers and do not change installed services or live
cloud documents. Writable directories, ordinary editor/office acceptance, live
Graph replacement and cleanup, physical fault testing, detached-data recovery and
bounded retained history remain release gates. Ordinary mounts stay read-only;
all six product milestones remain open.

## Expanded mounted OneDrive acceptance command

The developer-only `validate-onedrive-writable` sequence now includes two
temporary-file atomic replacements and another replacement using a retired,
online-only source after reopening the engine and journal. It demands eight
upload receipts and three conditional source-cleanup receipts, independent
destination-content and source-absence checks, and a complete final listing of
the fresh test folder. Local rename time is separate from cloud completion.

Two new local fixtures check the separate application's old-descriptor/inode/byte
assertions and its reuse of the temporary name, and refusal of foreign scope,
foreign identity, folders, linked targets, root targets, missing/wildcard ETags,
outside-root relocation and mismatched cleanup receipts. The application fixture
uses ordinary local files; it does not establish Graph behavior. All 218 default
workspace tests and the existing 31 actual synthetic kernel-FUSE checks passed,
with formatting, strict Clippy, build, smoke, two observer checks and Rustdoc.

The expanded live sequence had **not yet been executed** when this increment was
written. It was authorized and run on 2026-09-09; see the live provider run at the
end of this document for what it proved and what it left open. The paragraph below
is kept as written, because the state it records is what the increment shipped. Earlier live evidence remains
limited to the already recorded operations and two basic mounted saves. This
increment does not close the application/provider acceptance matrix or any of
the six release milestones.


## Pending local directories (2026-09-07)

Seven synthetic journal tests cover nested folders and sibling creates, preservation
after an uncertain parent across restart, destination-name ordering after binding,
transaction rollback, migration from schema 13 and refusal of missing/future schema,
rejection of unrelated folder receipts, and both arrival orders of a file's source
upload and destination-folder confirmation.

Two additional actual kernel FUSE fixtures use an in-memory provider that refuses
unknown or nonfolder parent IDs. A held folder creation does not block nested mkdir,
file writes, fsync, reads or an independent root upload. After confirmation, children
have the correct provider parents. Folder inode identity survives cleanup and remount;
a remotely added child can then be read, appended and moved through local folder
aliases. An interrupted folder request enters review after restart, retaining nested
local bytes while an independent file uploads. File/directory name collisions are
refused. The cleanup assertion allows the existing two-second per-object maintenance
interval and its later physical-removal pass; production timing was not changed.

These are synthetic service/filesystem checks, not live OneDrive directory evidence.
Folder rename, safe folder removal, broader application saves, provider concurrency,
physical faults and bounded history/recovery remain acceptance gaps. All six product
milestones remain open, and ordinary mounted drives remain read-only.

The final local run passed 225 default workspace tests, 15 read-only/lifecycle
kernel fixtures and 18 writable-session kernel fixtures, plus formatting, strict
Clippy, build, smoke, two observer-script checks and Rustdoc.


## Retained routes to local changes (2026-09-07)

A journal reproduction first demonstrated that a remotely absent, already handed-off
folder could hide a later local child. Four synthetic journal checks now exercise
that case; source-link/target-collection routes, restart and release after confirmed
child handoff; name reuse, bounded capture and transaction rollback; and preservation
of foreign name occupants as explicit collisions. Captures create no provider intents.

Two added actual kernel fixtures cover existing native folders, a SharePoint-style
link to another collection, and a file link whose target has a different local and
provider ID. They remove the synthetic provider's items, commit a complete replacement
metadata baseline, and verify local bytes and directory traversal before and after
reopening both engine and journal. File-link edits address the target's current local
owner. It also rejects new opens through a dangling link after local target removal,
while an existing descriptor retains its bytes. No automatic cloud recreation is
queued. The provider fixture uses only generated local
data, so these checks do not establish real OneDrive/SharePoint compatibility.

Ancestor routes remain until the associated local objects hand off to remote metadata.
They do not redirect failed uploads, implement a recovery UI, supply content that was
never downloaded, or recover vanished paths absent from older journal records. Folder
rename/removal, large-library retention, live provider/application acceptance and the
other product milestones remain open.

Final local validation passed 229 default workspace tests and 35 actual synthetic
FUSE fixtures (15 read-only/lifecycle and 20 writable-session), plus formatting,
strict Clippy, build, smoke, two observer checks and Rustdoc.


## Namespace capacity baseline

A generated provider and actual temporary FUSE mount measured 500,000 zero-byte
file metadata entries across 500 directories. Metadata arrived in 1,000-entry
pages through the normal refresh/index path; no provider kept a 500k-node in-memory
fixture map. The service was indexed before the first memory baseline. Three
traversals changed every file's content revision between passes. No file contents,
real accounts or keyring credentials were used. Each sample was taken after all
application directory handles had closed.

| Sample | Retained views | Process RSS (MiB) | Open files/directories |
| --- | ---: | ---: | ---: |
| Indexed, before traversal | 1 | 20.6 | 0 / 0 |
| After revision 1 | 500,501 | 896.5 | 0 / 0 |
| After revision 2 | 1,000,501 | 1,763.6 | 0 / 0 |
| After revision 3 | 1,500,501 | 2,071.4 | 0 / 0 |

Peak process RSS reached 2,287.2 MiB. Indexed traversal made no foreground provider
metadata requests and no content reads. The complete debug-build fixture took
111.15 seconds locally. Runtime source was `5b1128e`; the added fixture is compiled
only into service tests. [Raw synthetic measurements](benchmarks/namespace-baseline.json)
include PSS, map capacity and per-phase timings.

This confirms the namespace-retention weakness and **does not pass** the proposed
memory gate. Closed application handles are not a measurement of kernel lookup
references; the later reference-lifetime correction is tested separately below. These numbers depend
on this fixture's names, directory shape, allocator and build. The run does not
measure real Graph latency, one huge directory, deep/duplicate aliases, held
mappings or a 24-hour session. The 10,000-file pilot also showed accumulation
(10,011, 20,011 and 30,011 views across revisions), before the full-size run.

See [reproduction](development.md#namespace-capacity-baseline) and the
[namespace lifetime decision](adr/0005-namespace-memory.md) for the next correctness,
reclamation and capacity checks. No installed service was replaced by this test.


## Directory-listing lifetime correction

Plain READDIR projections now stay in their directory handle's snapshot and are
not duplicated into the mount-wide resolved-view map. Kernel lookup references
are established by LOOKUP/create, not by returning names from plain READDIR.
This initial correction kept resolved views and old open-file versions retained. The dedicated
3,000-file kernel regression checks the retained-view bound after enumeration,
then keeps an old file open across a remote revision and verifies a distinct new
inode without overwriting the old view. This check also runs in CI.

Repeating the exact 500,000-file, three-revision workload above produced:

| Sample | Retained views | Process RSS (MiB) | Open files/directories |
| --- | ---: | ---: | ---: |
| Indexed, before traversal | 1 | 20.9 | 0 / 0 |
| After revision 1 | 501 | 30.8 | 0 / 0 |
| After revision 2 | 501 | 40.8 | 0 / 0 |
| After revision 3 | 501 | 49.9 | 0 / 0 |

The complete debug fixture took 110.66 seconds. No content or foreground provider
requests occurred. [Raw correction measurements](benchmarks/namespace-listing-lifetime.json)
record the same fields as the baseline. This is a reduction from 2,071.4 to 49.9 MiB
at the final sample for this workload, not a general memory bound or an API-speed
claim. Retained views plateau here, while RSS still increases across revisions;
allocator/SQLite/persistent-index effects need longer-session investigation.

A byte budget, directory reclamation, large-directory paging, scoped invalidation
and 24-hour churn remain open. A file manager that stats or opens every file
exercises a different lifetime from this name-enumeration workload. The subsequent
regular-file reference correction is tested separately below. These RSS results
belong to the listing-only correction, not a new measurement of later changes.
The OneDrive-1.0 namespace memory gate remains open.

## Regular-file reference lifetime

Five focused unit tests cover partial and final FORGET, shared operation/open-file
leases, replacement of an existing inode's path, stale collector generations,
checked underflow/overflow and bounded collection without discarding directory
ancestry. The actual-kernel fixture stats 300 generated files, retains one open
file and publishes another remote revision. All other regular-file views retire
after invalidation. A newly opened revision receives a different inode, while the
old descriptor still sees its original identity. Closing both descriptors and
invalidating their dentries allows the remaining file views to retire.

The fixture uses only generated metadata and a temporary mount, with zero content
reads or foreground provider requests. CI runs it alongside the 3,000-file
listing regression. This does not establish byte-budget compliance, complete
directory lifetimes, interrupted reply delivery or long-session capacity.

The unchanged 500,000-file name-enumeration benchmark was also repeated at
`e779209` after this correction. Resident views were 1 after indexing and 501
after each traversal; RSS was 21.0, 31.3, 41.3 and 50.4 MiB. The full debug fixture
took 113.22 seconds and made no foreground provider/content requests.
[Raw reference-lifetime measurements](benchmarks/namespace-reference-lifetime.json)
record the exact commit and PSS/peak fields. This checks that adding reference
accounting preserves the earlier listing improvement; the benchmark itself does
not exercise mass file lookups or close the memory gate.

At this revision, formatting, strict workspace Clippy, 239 default tests, 37
synthetic actual-kernel mount tests, workspace build, daemon smoke and Rustdoc
passed locally. The actual mount coverage includes old/new memory mappings,
in-flight reads, local saves, unlink, replacement, ancestor recovery and shutdown.

## Streamed foreground directory publication (2026-09-07)

First-time listings and active-directory refreshes now use bounded SQLite TEMP
staging per provider page, followed by one atomic main-database transaction. Store
fixtures compare staged publication with the legacy path through repeated moves
and absence, and exercise duplicate identities/names, invalid parents, repeated
cursors, scope isolation, stale responses, pending baselines and legacy default
fields. Failure during final insertion rolls back visible entries, absence and
supersession markers. An injected cancellation during bulk SQL exercises the
production progress hook and leaves the writer usable. A paused final transaction
allows another connection to read the previous listing within 500 ms.

Tests force TEMP storage beyond its page cache, check private/unlinked descriptors,
verify close cleanup, exhaust its page limit and verify autocommit between pages.
An abandoned Engine fetch discards its pages; a new request starts from the first
page and completes, followed by offline lookup. Actual kernel FUSE tests enumerate
a cold directory, release its anonymous snapshot, revisit offline and remount
without a completed delta baseline or additional provider/content requests.

Separate release processes measure a 500,000-file mounted cold listing and three
500,000-row Store publications (cold, unchanged, changed). Raw measurements and
resource exclusions are in [directory-publication.json](benchmarks/directory-publication.json).
These synthetic checks do not validate provider completeness, real Graph latency,
physical power loss, long-session memory, or writable local-overlay scalability.
The first-entry latency and overall namespace acceptance gates remain open.

The checked source passed formatting, strict workspace Clippy, 321 regular tests,
46 actual-kernel regressions, the workspace build, Rustdoc and service smoke/observer
checks. Builds used the worktree-specific target directory; expected nonzero
filtered test counts were verified.

## Targeted namespace invalidation (2026-09-07)

Metadata schema 6 adds a covering revision index. Tests page committed marks while
another connection replaces rows or resets a scope, without retaining a SQLite read
transaction between pages. Wrong-database positions are rejected. Migration failure
preserves the old version and rows, and large identities trigger the page-byte bound.
Query checks verify index use without full scans or sorts.

Live projection indexes retain both source and target identities for shortcuts,
including distinct aliases, accounts and content revisions. Unit tests cover updates,
retirement during paging and full/scope selection. A watch generation preserves wakes
received during work; local namespace changes explicitly request a full sweep.
Experimental writable mounts also use full sweeps for remote metadata because
their local IDs may differ from provider IDs. Writable handoff and retained-route
fixtures now signal actual metadata changes through that path.

An actual mounted 500,000-file index resolves 3,000 files and holds an old descriptor.
One changed file produces two metadata marks and two notified views, preserving
unrelated cached views and the old descriptor's size. A 100-file delta burst produces
201 marks and 101 notified views while 16 warm metadata calls satisfy the existing
500 ms navigation bound. Those calls may hit kernel caches. Another kernel fixture
checks duplicate shortcut targets, source-link rename, held old versions and target
scope reset. Full recovery releases unused views through actual kernel FORGET.
[Raw measurements](benchmarks/targeted-invalidation.json) include source hashes and
scope limits. These checks do not establish a resident byte budget or close the
combined large-library/24-hour acceptance gate.

The final source passed formatting, strict workspace Clippy, 328 regular tests,
48 actual-kernel regressions, the workspace build, Rustdoc and service smoke/observer
checks. The separate release 500k fixture and focused writable identity-handoff
regression also passed. Every build used the worktree-specific target directory,
and filtered commands were checked for the expected nonzero test counts.

## Shared projection metadata (2026-09-07)

Resolved views now share immutable metadata and route vectors; file siblings reuse
unchanged parent scopes, aliases and ancestry. The reverse index shares target
scopes and bounded notification batches share names. Replacing or detaching a
payload preserves older views; residency and parent leases retain their existing
independent ownership. Tests check unchanged serialized inode keys for ordinary
files, writable identity and shortcuts, distinct aliases, and old content revisions
after a detached edit. Existing retirement and invalidation tests exercise index
ordering by identity value rather than allocation address.

A release representation fixture measures 50,000 live views on three 12-level
routes, plus 32 held clones, with the production projection/index/residency code.
The owned baseline and shared version run in separate processes using the same
fixture. A larger 500k run measures the shared version separately. Both check
retirement to the root; process RSS remains higher afterward and is not a logical
allocation or eviction budget. The fixture does not mount FUSE or use SQLite.
[Raw measurements](benchmarks/shared-projection-payloads.json) include exact source
and fixture hashes, process memory and scope limits.

The final source passed formatting, strict workspace Clippy, 329 regular tests,
48 actual-kernel regressions, workspace build, Rustdoc and smoke/observer checks.
Separate release processes passed the 50k/500k representation fixtures and the
500k-index targeted-invalidation fixture. Builds used the dedicated worktree target,
and filtered commands were verified against their expected nonzero counts.

## Combined namespace workload runner (2026-09-07)

The synthetic kernel runner splits indexed files between primary and shared scopes,
projects the shared tree through two aliases, and traverses 12-level routes. It
keeps 24 old descriptors and three directory snapshots while changing eight file
versions and renaming another entry per collection. Every projected file is statted
in each of three passes, using eight workers and a 128-entry application queue.
Old descriptors retain their inodes, continued snapshots retain the old unbuffered
name, directory/alias inodes remain distinct and stable, and offline remount sees
the committed names without provider calls. Normal kernel invalidation/FORGET
releases all views except the root after each full pass.

An optional timed phase repeats changes and stats in a fixed active group, allowing
normal targeted invalidation to operate without a full sweep after every round.
The initial 65-second trial validates this control path, not a 24-hour gate. The
runner measures reference/index/candidate counts, snapshot storage, RSS/PSS and
metadata database/WAL/inode growth separately. These are not payload-byte accounting
or an allocator/SQLite buffer breakdown. Zero-length files exclude content/mapping
coverage. [Recorded small/short results](benchmarks/namespace-churn-fixture.json)
include exact source hashes and scope limits; large-library and sustained acceptance
remain open. The CI suite's outer timeout accommodates the added full traversal;
the individual 500 ms update/navigation bound remains unchanged.

During the preceding shared-metadata CI, one conservative sequential-read workload
exceeded the unchanged 500 ms cached-navigation limit. The duplicate PR job and
one targeted rerun passed; three fresh local runs of the same release binary
also passed with maximum samples below 3.4 ms. The cause remains unestablished.
The [original CI run](https://github.com/Dandiccf/cirrove/actions/runs/34152465330/attempts/1)
is retained as evidence for the open read-only latency acceptance work; successful
reruns do not establish sustained reliability.

The final runner source passed formatting, strict workspace Clippy, 329 regular
tests, 49 actual-kernel regressions, the workspace build, Rustdoc and smoke/observer
checks. Separate release-small and 65-second debug sustained runs also passed.
Builds used the dedicated worktree target, and filtered tests were checked against
their expected nonzero counts. These checks do not close the large-library gates.

## Compact resident metadata candidate (2026-09-07)

The resident inode map now also supplies ordered full invalidation traversal,
removing the duplicate inode index. Uncommon link targets are boxed, and exactly
equal live alias metadata can share payloads through a bounded search of the
existing identity index. This adds no cache, database state or payload storage.
Tests verify distinct alias lifetimes/inode keys, separation across accounts and
content versions, and unchanged serialized node data.

The measured Rust source passed formatting, strict workspace Clippy, 331 regular
tests, 49 actual-kernel regressions, workspace build, Rustdoc and smoke/observer
checks. Builds used the dedicated worktree target; filtered kernel commands were
checked for 15 read-only, eight capacity, six streamed-window and 20 experimental
write tests. The nested crash-recovery subprocess is not counted twice.

Fresh release processes compare the same representation fixture in three 50k
pairs and one 500k pair. At 500k, populated RSS falls from 457304 to 366124 KiB,
while population time rises from 622.87 to 692.47 ms in that pair. Both processes
retire to one root view but retain high RSS. The fixture excludes kernel, SQLite
and provider work. [Raw samples and source/executable hashes](benchmarks/compact-resident-metadata.json)
record the measured scope. Large combined kernel runs, resident byte accounting
and sustained/provider acceptance remain separate open gates.

## Interrupted namespace clients (2026-09-07)

An actual-kernel fixture pauses a synthetic provider at a known page during cold
LOOKUP or OPENDIR, sends SIGKILL only to the requesting Python client, then permits
the server to complete its original request. Both scenarios return all request
permits, release directory snapshots and retire lookup references to the root alone
through normal kernel cleanup. Completed metadata remains readable offline without
further page or content requests. The existing abandoned-fetch cancellation test
still passes. No production reference rollback or additional state was introduced.

The [CI log](https://github.com/Dandiccf/cirrove/actions/runs/34156972146/job/101850760978)
for Rust source `6307fbce9f6537c12699064e133ca8509b5b5b49` records both scenario
outputs, 331 regular tests and 50 actual-kernel regressions (15 read-only, nine
namespace, six streamed-window and 20 experimental-write tests). Formatting, strict
workspace Clippy, the native-window test, workspace build, smoke/observer checks and
Rustdoc also pass. The nested crash subprocess is not counted twice.

This is narrow signal-interruption coverage on the Ubuntu CI runner. It does not
inject a failed FUSE reply write, interrupt experimental CREATE, or establish
content/mapping integrity under combined large-library load. Those gates remain open.

## Content mappings during namespace churn (2026-09-07)

The content variant of the combined churn fixture passed on source
`24ceedf5cc742e13c18ff9a7bfd336f534b6eee5`. Two 8 KiB files are projected through
three routes. Six old/new memory mappings retain their kernel file lifetimes after
the original descriptors close, while the fixture stats every metadata file. It
compares all bytes, preserves distinct alias/version inodes, and reopens current
paths. Four content versions require eight range fetches; offline remount uses
the same inodes and disk-cached content with zero additional provider calls.

The [Linux CI log](https://github.com/Dandiccf/cirrove/actions/runs/34158229286/job/101854395944)
records 331 regular and 51 kernel tests, plus native-window, formatting, strict
Clippy, build, smoke/observer and Rustdoc checks. This is the small synthetic
fixture; large/sustained mappings, cache-eviction faults, private/COW mappings and
real-provider behavior remain separate gates.

The separate [conservative sequential-read workload](https://github.com/Dandiccf/cirrove/actions/runs/34158229286/job/101854396082)
exceeded its unchanged 500 ms cached-navigation bound. The duplicate push run
passed. This repeats the unresolved earlier navigation failure; it is not explained
by the content fixture passing in a different CI job.

A test-only diagnostic helper at `ce9c298d1d482fcf7d4f5b2da68a992e81169ef0` records
blocking-worker start, directory-open return, enumeration and metadata completion.
A failed check briefly observes the same worker without retrying or accepting late
completion. Aggregate transfer/staging counts and host pressure provide context,
not causal attribution. An explicit wall-clock check also prevents a ready worker
from bypassing the existing bound after delayed timer polling.

All four CI jobs passed for that helper: [Linux checks](https://github.com/Dandiccf/cirrove/actions/runs/34159190419/job/101857258108)
record 331 regular and 51 kernel tests, and the [PR workload job](https://github.com/Dandiccf/cirrove/actions/runs/34159190419/job/101857258236)
and [push workload job](https://github.com/Dandiccf/cirrove/actions/runs/34159106827/job/101857010854)
ran twelve successful mode/delay scenarios in total. Maximum sampled navigation
was 35.033 ms. These passes validate instrumentation; they do not establish a
root cause or a production fix for the earlier stalls.

## Directory prefixes before construction completes (2026-09-07)

Source `82d22db3fb6ee3973b0bb7d8a2d0162bc8d5ca35` publishes a flushed directory
prefix while later inode batches are still being constructed. In the synthetic
actual-kernel fixture, only the first 128 inode mappings are cached and a separate
SQLite writer blocks allocation for the remaining entries. The first meaningful
entry arrives in 4.642 ms and 4.448 ms in the two cases, while that writer is still
held; the unchanged bound is 500 ms. A committed rename cannot change the old
listing, while a fresh listing sees it. Closing during construction cancels the
producer after its blocked batch returns. Both cases retire all views except the
root and release all snapshot storage.

Unit tests verify that unpublished bytes cannot appear, waiting readers wake on
prefix/completion changes, and errors at either file's flush remain errors rather
than false EOF. Abandoned producers wake readers; the last reader closing cancels
further publication, while the writer keeps its reservation until its files close.

The [push Linux job](https://github.com/Dandiccf/cirrove/actions/runs/34160218749/job/101860272100)
passes 334 regular and 52 actual-kernel tests (15 read-only, 11 namespace, six
streamed-window, 20 experimental-write), native window, formatting, strict Clippy,
build, smoke/observer and Rustdoc checks. Both separate workload jobs pass all six
mode/delay scenarios, with maximum navigation 13.063 ms and 8.272 ms.

The [PR Linux job](https://github.com/Dandiccf/cirrove/actions/runs/34160221911/job/101860283655)
failed the existing three-second `ready(engine)` helper in
`real_active_directory_refreshes_during_a_stalled_read_without_push_or_delta`,
before constructing or mounting CloudFs. It passed 334 regular tests and 14 other
read-only tests. The missing ready-feed state was not recorded, so the startup
cause remains unresolved. The passing duplicate is not a cause or repair.
Large-directory first-entry/throughput measurements, sustained construction and
full capacity/provider acceptance remain open; the small kernel fixture establishes
the publication, consistency and close behavior, not those larger gates.

## Compact representation under combined 500k churn (2026-09-07)

Frozen release binaries at baseline `dba5ac8fd218813e3890510a0de2bdaf0eb109cb` and
compact `57752c2ac3c8168283f41a996ad11f44f76c3c1a` each complete three traversals
of 500,000 indexed files projected as 750,000 paths. Every path is statted. The
fixture includes deep paths, duplicate shared aliases, 24 held old descriptors,
three held directory snapshots, version changes/renames and offline remount.
Every completed release and final remount returns to the root view alone, with
zero kernel references, quarantined views or snapshot reservations.

| Topology | Pass | Baseline released RSS (MiB) | Compact released RSS (MiB) | Baseline traversal (s) | Compact traversal (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 2,000 files/directory | 1 | 599.0 | 488.2 | 389.41 | 399.44 |
| 2,000 files/directory | 2 | 743.8 | 637.3 | 390.63 | 406.73 |
| 2,000 files/directory | 3 | 770.7 | 651.9 | 410.46 | 408.01 |
| 250,000 files/directory | 1 | 583.9 | 476.2 | 559.03 | 541.88 |
| 250,000 files/directory | 2 | 610.5 | 497.9 | 561.15 | 540.24 |
| 250,000 files/directory | 3 | 613.8 | 498.9 | 541.93 | 541.78 |

Final released RSS is about 15 percent lower with many directories and 18.7 percent
lower with giant directories. All navigation samples remain below the unchanged
500 ms bound: the largest is 8.591 ms for the many-directory pair and 69.482 ms for
the giant pair. Offline remount samples are reported separately in
[the full artifact](benchmarks/compact-namespace-churn.json), alongside source,
executable/log hashes, every memory/reference sample and measurement limits.

The giant pair ran sequentially, with explicit TMPDIR and SQLITE_TMPDIR on Btrfs
verified in the live processes; local builds and competing kernel benchmarks were
kept off the pair. The earlier many-directory compact process used tmpfs, verified
while live; the old baseline's temporary backing was not independently recorded,
and source compilation overlapped later parts of that baseline. Its timing
differences are observational. Comparisons across topologies/filesystems are not
controlled, and one pair does not establish a general speedup.

These are zero-byte metadata fixtures and use binaries from before the mapped-content
variant and early-prefix publication. Process RSS/PSS omit additional kernel/page
cache storage. The remaining high RSS is not proof of live-view leakage or of
reclaimable allocator memory; three passes do not establish a memory plateau.
Resident byte accounting/budgets, sustained 24-hour churn, large mapped-content and
real-provider acceptance remain open.

## Giant-directory first entry with prefix publication (2026-09-08)

A frozen release binary built from `7f64f57ecc8f6da185d74befd78ec3253cc260c5`
(SHA256 `996d4ae4d6f0f6e0ac8290eb76bd5afc859261524b1d8035d7215d05d2ae5ad3`,
Rust sources unchanged since `82d22db`) runs the actual-kernel
`filesystem::capacity::namespace_capacity_baseline` fixture with all 500,000
generated files in a single directory, over three changed-revision passes.

The first entry of that directory arrives in 4.076, 4.918 and 4.369 ms, against
the unchanged 500 ms bound. At that moment the published prefix holds 130 of
500,002 entries and 8,493 logical bytes, so the reader starts while the remaining
entries are still being produced. Each pass ends with every snapshot reservation
released, only the root view retained after invalidation, and no foreground
metadata or content request to the provider.

A controlled pair then measured the same fixture directly. Two frozen release
binaries, differing only in the directory path and built from `ce9c298` and this
source, ran alternately in one session on an idle machine, in the order
baseline / new / new / baseline / baseline / new. The measured fixture is
byte-identical in both sources.

| Measurement | Pre-change `ce9c298` | Prefix publication |
| --- | ---: | ---: |
| First entry, nine samples | 8,802-10,755 ms | 4.33-5.23 ms |
| First entry, median | 10,398 ms | 4.73 ms |
| Whole traversal, median | 10.585 s | 10.232 s |
| Indexing baseline, median | 6.272 s | 6.300 s |

The first-entry distributions do not overlap at any sample, and the median ratio
is 2,199. Whole-pass traversal is unchanged, a ratio of 0.967 with fully
overlapping ranges, so publication of the prefix costs no measurable throughput.
The unrelated indexing baseline agrees within 0.5 percent, which is what makes the
pairing usable at all. The slower traversal seconds against the earlier
[2026-09-07 artifact](benchmarks/directory-snapshot-pages.json) were therefore a
session difference, not streaming overhead; that earlier comparison was never
controlled and is retained only as context.

Post-invalidation RSS still rises across passes, 18.3 / 33.9 / 43.4 MiB, so this
run establishes neither a memory plateau nor the capacity gate. Mapped content,
writable overlays, desktop applications, real-provider acceptance and 24-hour
operation are all untested here.
See [the machine-readable results](benchmarks/early-directory-prefix.json).

## Startup readiness and linked-drive discovery (2026-09-08)

The [PR Linux job](https://github.com/Dandiccf/cirrove/actions/runs/34160221911/job/101860283655)
that failed `real_active_directory_refreshes_during_a_stalled_read_without_push_or_delta`
recorded nothing about the feeds behind its three-second timeout. The helper now
reports the last observed states instead of an anonymous `Elapsed`; the bound is
unchanged.

The recorded log narrows the conditions without settling the cause. That job was
not broadly slow: its whole kernel suite finished in 57.26 s against 59.45 s for
the passing job, and individual tests match within a few tenths of a second, except
the deliberately load-heavy thumbnail burst at 17.91 s against 10.27 s. The failure
happened 4.03 s into the test binary, in the first test of the step, about one
second after a 37.9 s build step ended. Store commits use `synchronous=FULL`, so an
fsync behind a fresh build's writeback is a plausible stall, but no measurement
proves it. Twelve local repetitions of the whole kernel suite on an idle machine
produced no failure.

The investigation did expose an independent recovery gap, now fixed. Discovery
errors were discarded and the worker then waited for another notification, which
only a successful feed poll sends. One transient store failure therefore left a
linked drive unsubscribed for a whole poll interval, an hour in that test account,
and permanently once the feed stopped succeeding. A unit fixture holds a real SQLite
writer until every discovery write exhausts the store's busy timeout, releases it,
and then requires the linked drive to appear with no further notification, while
asserting the sleeping feed never polled again. Without the retry the fixture fails
with the primary feed alone and its next attempt an hour away.

Measuring the bound's slack then made the host-stall explanation implausible.
The helper was temporarily instrumented to report how long the wait actually takes,
and reverted afterwards. On an idle machine both feeds are ready in 10.99 ms median,
11.76 ms worst; pinned to two cores against three competing spinners and two
continuous fsync loops, that rises only to 23.08 ms median and 27.70 ms worst. Heavy
load costs a factor of two, and the worst loaded sample still leaves the bound 108
times of headroom. A runner would have to be about 108 times slower than that
deliberately overloaded configuration for the three seconds to expire, while the same
job's other kernel tests matched the passing job within tenths of a second.

A discarded discovery error instead produces an unbounded wait, because the only feed
then sleeps for an hour. That matches a clean three-second timeout on an otherwise
healthy runner. Three stochastic reproductions found no failure: twelve idle runs of
the whole kernel suite, eight under twelve spinners and two fsync loops, and nine of
the failing test alone pinned to two loaded cores.

This is strong circumstantial evidence, not proof. The feed states at the moment of
the failure were never recorded, so the original failure is retained as a finding
rather than reclassified; the helper now reports them and a recurrence settles it.
See [the margin measurements](benchmarks/startup-readiness-margin.json).

## Cause of the cached-navigation stalls (2026-09-08)

The two recorded workload failures share the conservative mode and the sequential
phase, the only phase that downloads and durably publishes a gibibyte in 256
separate blocks. The failure-only stage diagnostic never fired again, so the
measurement was inverted: every navigation sample was temporarily reported by
stage, then the OPENDIR stage was split further. Both instrumentations were
reverted; no bound or production path was changed for them.

Two earlier reproduction attempts could not have worked. The three local rechecks
recorded as passing all ran with `synthetic_request_delay_ms` 0, while the later CI
failure occurred in the delay-20 iteration. More decisively, `/tmp` on the
development machine is tmpfs, so the fixture placed the database, the content cache
and the snapshot files in RAM; no local run had a filesystem in the path at all.

| Condition | Worst navigation sample |
| --- | ---: |
| tmpfs, no congestion | 3.894 ms |
| Btrfs, no congestion | 5.399 ms |
| Btrfs, four competing fsync writers | 182.998 ms |

Under that congestion the OPENDIR stage dominates: 96.484 ms worst against 2.900 ms
for enumeration, 9.565 ms for metadata and 2.748 ms for the reply. Splitting OPENDIR
separates the components cleanly.

| Component inside OPENDIR | Quiet filesystem | Congested filesystem | Factor |
| --- | ---: | ---: | ---: |
| SQLite connection open | 0.207 ms | 2.453 ms | 12 |
| Snapshot file creation | 0.058 ms | 51.269 ms | 884 |

The navigation path touches the filesystem that the content cache is saturating, and
that contention is what the tail follows. File creation is the component with the
largest amplification: every cached OPENDIR created two anonymous snapshot files even
for a directory holding one entry, and creating them is a filesystem metadata
operation that queues behind the congested transaction. It is not the only touch,
though, and removing it alone does not move the tail; see the
[paired measurement](#resident-directory-listings-and-what-they-do-not-fix-2026-09-08).
Filesystem contention matches every property of the recorded failures: the phase, the
mode, the intermittency, and one failure landing in the first test immediately after a
build step whose writeback was still in flight.

This is not proof. No local run reached 500 ms; the worst was 183.0 ms on a fast
local NVMe, and CI runners use slower shared storage. No CI stall has been captured
since the diagnostic landed, so the attribution rests on the mechanism and its
scaling rather than on a recorded failure. The original failures stay findings. See
[the measurements](benchmarks/navigation-stall-cause.json).

## Resident directory listings, and what they do not fix (2026-09-08)

An ordinary cached listing no longer touches the filesystem. A listing stays
resident until its data and index reach 64 KiB and spills to anonymous files only
beyond that, so a mount holds at most 16 MiB across its 256 snapshots. Readers share
the backing, so a spill stays visible to a handle that already published positions,
while the producer keeps independent writer handles. Byte accounting, the reader
frontier, error semantics and anonymity are unchanged. Starting a listing performs no
filesystem operation, so an unusable state directory is now reported when the listing
spills rather than at open, and a small listing keeps working without one.

Two new unit tests cover the resident and spilled forms and, in particular, a spill
that happens underneath an open reader that has already published positions.

**This does not fix the stalls.** A controlled pair of frozen release binaries
differing only in this change, run alternately under four competing fsync writers:

| | Worst sequential sample | p95 |
| --- | --- | --- |
| Before | 87.1 / 140.7 / 85.6 ms | 28.8 / 22.0 / 26.4 ms |
| After | 81.1 / 79.7 / 183.4 ms | 23.4 / 27.3 / 20.6 ms |
| Median ratio | 1.07 | 1.13 |

Both ratios sit inside the run-to-run spread, and one post-change run reached
183.4 ms. An uncontrolled single-run comparison had suggested 183 ms falling to
130 ms; the paired measurement does not support that, and it is kept only as a
reminder of why the pair was necessary.

The reason is that file creation was one of several disk touches. Navigation still
opens the metadata database and reads its pages from the same filesystem the content
cache saturates, so removing one touch leaves the tail where it was. Meeting the
bound under congestion needs navigation metadata served without touching that
filesystem, less write pressure from content publication, or separate storage for
the two. That is a design decision rather than a local fix, and the recorded
failures stay open. See [the measurements](benchmarks/navigation-stall-cause.json).

## The write-ahead log kept open, and the stall closed (2026-09-08)

CI captured the stall with the stage diagnostic in place:
[the failing job](https://github.com/Dandiccf/cirrove/actions/runs/34190151083/job/101946380643)
observed 501.763 ms against the 500 ms bound. The decomposition is unambiguous:
0.019 ms to admit the blocking worker, **504.947 ms inside LOOKUP and OPENDIR**,
then 0.157 ms to enumerate and 2.888 ms for the metadata lookup. Host pressure at
that moment was 6.61 percent I/O *full*, 0.00 percent CPU full and 0.00 percent
memory full: every runnable task was blocked on storage, not on CPU or memory. The
stall landed 4.5 seconds after a two-minute-58-second release build finished, while
its writeback was still draining, and 367 MB into the download. That binary already
contained the resident-listing change, so no snapshot file was created.

The cause is the SQLite write-ahead log lifetime. Nothing held a connection to
`metadata.db` open, so every `Store::open` was both the first and the last connection
to a WAL database. SQLite therefore creates `metadata.db-wal` and `-shm` on open and,
on close, checkpoints with two fsyncs and unlinks both files: two file creations, two
fsyncs and two unlinks per connection, at two to three connections per navigation,
inside the blocking task the FUSE reply awaits, on the filesystem the content cache is
saturating. The earlier split measured connection open but never connection close,
which is why 2.453 ms plus 51.269 ms accounted for only 54 ms of the 96.484 ms
OPENDIR stage, and why removing the snapshot files did not move the tail.

Measured in isolation on this Btrfs volume, open-and-drop cycles with and without one
idle connection held:

| | Without keeper | With keeper |
| --- | --- | --- |
| Quiet, p50 / p95 / max | 0.139 / 0.150 / 0.379 ms | 0.044 / 0.049 / 0.331 ms |
| Four fsync writers, p50 / p95 / max | 0.224 / 2.849 / 9.220 ms | 0.049 / 0.057 / 0.262 ms |

The decisive property is not the ratio but the decoupling: with the connection held,
congested is statistically identical to quiet, 0.057 against 0.049 ms at p95.

A controlled pair of frozen release binaries differing only in the keeper, run
alternately under four competing fsync writers:

| | Worst sequential sample | p95 |
| --- | --- | --- |
| Before | 237.9 / 66.4 / 46.9 ms | 15.84 / 13.28 / 13.58 ms |
| After | 19.1 / 10.4 / 25.6 ms | 4.51 / 4.41 / 4.58 ms |
| Median ratio | 3.49 | 3.01 |

The distributions do not overlap: every post-change maximum is below every
pre-change maximum. The p95 spread also collapses, from 13.28-15.84 ms to
4.41-4.58 ms. Headroom against the unchanged 500 ms bound rises from 2.1 to 19.5
times, which is what the requirement of holding on unknown user hardware needs.

`engine::persistence::cached_reads_never_create_or_unlink_the_write_ahead_log` is the
regression gate. It asserts the log and its shared index exist continuously across
cached reads and are retired on shutdown, so it measures the mechanism rather than a
duration and is hardware independent. It fails without the keeper.

The content path remains the source of the congestion: about 2,627 fsyncs per
gibibyte, 256 file creations, 256 renames and roughly 1,781 unlinks. Cache blocks are
re-downloadable, so that durability is not required, and reducing it would widen the
margin further on slow storage. See
[the measurements](benchmarks/navigation-stall-cause.json).

## Acceptance under congestion, and what it does and does not settle (2026-09-08)

Twelve alternating runs of the conservative sequential workload on one machine
under four competing fsync writers on the same Btrfs filesystem, six with the
pre-hardening binary and six with the hardened one:

| | Runs | Bound violations | Worst sample per run |
| --- | ---: | ---: | --- |
| Before | 6 | **3** | 44.8 / 85.1 / 181.3 ms, plus three aborted at the bound |
| After | 6 | **0** | 10.1 / 10.9 / 10.9 / 11.4 / 20.3 / 36.6 ms |

The three failures reproduce the recorded CI stall exactly: everything sits in
LOOKUP and OPENDIR, which returned only after 1,959 ms and 1,763 ms in the two
cases where the two-second diagnostic window caught it, while the enumeration that
followed took 0.05 ms. This is the first local reproduction of the failure, and it
makes the workload usable as an acceptance gate rather than a hope.

**What this does not settle.** A completeness review of the whole investigation
raised three objections that hold up.

First, the failing fixture seeds seven nodes, so its metadata database is a few
hundred kilobytes. Any argument from page-cache eviction or from a warm private
page cache — including the measured 22-fold cost of a foreign commit on a 95 MB
index — applies to a real library, not to this test. The block-index split is
retained for users whose index does not fit comfortably in the page cache, and is
not claimed as a cause of the recorded failures.

Second, all three recorded failures land within seconds of a large build
finishing, so the dominant writer at that moment was the build, not Cirrove, which
had written about 375 MB in 4.2 seconds. Every write-side change reduces Cirrove's
share of a congestion it did not dominate. The connection lifetime is a different
kind of fix, and the one the evidence supports: it removes durable filesystem work
from the read path regardless of who is congesting the device.

Third, FUSE dispatch is single-threaded. `fuser` defaults `n_threads` to one and
the mount never overrides it, so every request is dispatched from one thread, and
`lookup`, `getattr` and `opendir` each take the view lock on it before spawning.
During the sequential phase the application issues 16,384 reads through that same
thread. A single 505 ms block followed three milliseconds later by a 2.888 ms
operation of the same class is as consistent with a queue as with per-operation
cost, and no measurement so far distinguishes them, because every stage timestamp
is taken in the client. A server-side measurement of the handler is in progress.

## Concurrent FUSE dispatch is not yet safe (2026-09-08)

Head-of-line blocking behind bulk reads is a structural risk: `fuser` defaults
`n_threads` to one, so every request is decoded and dispatched from a single
thread while an application read of a gibibyte issues 16,384 of them.

Raising it to four does not work today. With four dispatch threads,
`filesystem::capacity::real_combined_namespace_churn_preserves_mapped_content`
fails with three namespace views still alive after the twelve-second settle
window, where one is expected. Twelve seconds is far past any scheduling wobble,
so the views are genuinely not released: concurrent dispatch reorders requests
against the lookup-count bookkeeping that a view's lifetime depends on, and that
bookkeeping is completed in a spawned task rather than before the reply.

The change is therefore reverted and the reason recorded at the mount site.
Making the reference accounting order-independent is a prerequisite for
addressing head-of-line blocking, and it is a change to kernel-facing lifetime
semantics that must not be rushed. Until then, a single slow handler can still
delay every request behind it, which bounds how much the per-operation work
removed elsewhere can guarantee.

A server-side measurement of the OPENDIR handler under four competing fsync
writers, six runs per variant, shows what that work costs today:

| | Handler maximum | Samples above 20 ms per run |
| --- | ---: | ---: |
| Before the hardening | 39.8-85.1 ms | 16-26 |
| After | 21.1-26.2 ms | 0-2 |

Neither variant produced a bound violation during those instrumented runs, so
this measures handler cost, not the extreme tail. Whether a 500 ms event is
handler work or queueing remains unsettled, because no instrumented run captured
one.

## Final acceptance of the complete hardening (2026-09-08)

Twelve alternating runs of the conservative sequential workload under four bounded
competing fsync writers on the same Btrfs filesystem, frozen binaries, six with the
pre-hardening source and six with the complete hardening.

| | Worst sample per run | Median of maxima | Median p95 | Headroom to the bound |
| --- | --- | ---: | ---: | ---: |
| Before | 110.5 / 120.0 / 135.6 / 159.7 / 185.9 / 371.7 ms | 147.7 ms | 38.11 ms | 1.3x |
| After | 7.9 / 10.5 / 12.3 / 12.4 / 13.1 / 18.1 ms | 12.4 ms | 5.02 ms | **27.6x** |

The distributions do not overlap: every hardened run is below every pre-hardening
run, by a factor of six to twenty. That is the number the product requirement turns
on. A machine twenty times slower than this one still holds the 500 ms bound with
the hardening, and does not without it — the pre-hardening worst sample already sat
at 1.3 times the bound on a fast encrypted NVMe.

Neither variant violated the bound in this round. An earlier round of the same
shape produced three violations in six pre-hardening runs and none in six hardened
runs, which remains the sharper result; this one measures the margin rather than
the failure rate.

## A store write-contention fragility, found while landing the stack (2026-09-08)

Updating pull request #30 against the moved `main` produced a red `linux` check on
`cirrove-store`'s `concurrent_observations_and_delta_commits_preserve_all_completed_listings`,
with `SQLITE_BUSY`, "database is locked". The duplicate job for the same commit on
another runner passed, so this is load sensitivity rather than a logic error, and it
is not caused by anything in this branch: pull request #30 predates the hardening.

The mechanism is the same class this branch has been working on. The test runs four
threads, each committing a hundred write transactions to one database at
`synchronous=FULL`, so four hundred fsyncing commits serialise behind SQLite's single
writer while a three-second busy timeout runs. On a congested runner one waiter
exhausts that timeout.

It matters beyond the test. `observe_directory` and the delta commit path return that
error to callers, which map it to `ProviderError::Unavailable` and therefore to an
I/O error at the kernel boundary, so a user writing heavily could see a spurious
failure on a namespace operation rather than a slow success. The test's expectation —
that every concurrent writer succeeds within the busy timeout — is stronger than
SQLite guarantees.

This is recorded as an open finding rather than repaired here, because it predates
this work and its repair changes error semantics across the store. The pull request
was unblocked by re-running the failed job, which does not explain or fix anything.

## The same defect in a second test (2026-09-08)

While landing the stack, pull request #33 — which predates the fix — failed
`filesystem::capacity::real_indexed_name_lookup_avoids_materializing_the_directory`
with `indexed lookup exceeded the cached navigation bound`. Seventeen indexed
lookups in a 50,000-file directory took **1,071.754 ms** against the same unchanged
500 ms bound, in a debug build, with zero provider requests and zero content reads.

This is the write-ahead log lifetime again, in an operation with no directory
snapshot at all: each lookup opens two to three connections, and each of those
created `-wal` and `-shm`, checkpointed with two fsyncs and unlinked them. It is
the strongest independent corroboration available that the cause is per-connection
and not specific to OPENDIR, because this test never builds a snapshot.

The duplicate job for the same commit passed, matching the intermittency recorded
throughout. The pull request was unblocked by re-running, which explains nothing;
the repair lands with pull request #35 later in the same series.

## Store write contention: a queue instead of a race (2026-09-08)

The recorded fragility was `SQLITE_BUSY`, "database is locked", reaching an
application as an I/O error at the kernel boundary — a heavy writer saw a spurious
failure where it should have seen a slow success.

The cause is not that three seconds is too short. **SQLite's busy handler has no
queue**: a blocked writer sleeps and retries, and nothing orders the waiters, so
under sustained contention one of them can lose repeatedly. Measured here with four
writers of a hundred transactions each against one database at `synchronous=FULL`:

| | Busy errors | p50 | p99 | Worst wait |
| --- | ---: | ---: | ---: | ---: |
| Quiet, no queue | 0 | 0.40 ms | 1.06 ms | **180.0 ms** |
| Quiet, in-process queue | 0 | 1.88 ms | 2.42 ms | **2.8 ms** |
| Congested, no queue | 0 | 0.72 ms | 24.17 ms | **1,144.6 ms** |
| Congested, in-process queue | 0 | 9.96 ms | 362.79 ms | **366.3 ms** |

A median of 0.4 ms beside a worst case of 180 ms on an idle filesystem is the
signature of unfairness, not of slowness.

Writers to one database now queue in this process. That is legitimate rather than a
workaround, because exactly one process writes an account's databases: `account_lock`
holds an exclusive lock on `owner.lock`. Between our own writers the error therefore
becomes structurally impossible rather than merely rarer. Eleven write-transaction
sites take the queue; every read path is untouched, and `Store::inodes` still takes
it only on the allocation path, so a cached navigation that finds its mappings never
queues at all. The registry of queues is read-mostly, because `Store::open` runs on
the navigation path and must not become a process-wide write lock per open.

`a_writer_blocked_past_the_busy_timeout_waits_instead_of_failing` is the regression
gate: it holds the write lock past the busy timeout and requires the second writer to
wait it out and succeed. Without the queue it fails with exactly the recorded error,
`Database(SqliteFailure(Error { code: DatabaseBusy, extended_code: 5 }, Some("database is locked")))`.

**Two honest negatives.** A stress test of eight writers and two hundred
transactions each — four times the recorded contention — passed six runs of six both
with and without the queue under four competing fsync writers, so it does not
discriminate and is not offered as evidence; it is kept for the correctness of its
final listings. And the CI failure itself could not be reproduced on this machine at
all: the worst wait measured here is 1,144.6 ms against a three-second timeout, so
the runner's storage must be substantially slower than a local encrypted NVMe.

Latency was re-measured rather than assumed. Frozen binaries of `main` and this
change, four alternating runs each under congestion: median p95 5.05 against 4.90 ms,
no bound violation in either, headroom 42.2 against 28.3 times. The p95 reproduces
tightly and is unchanged; the difference in maxima sits inside the run-to-run spread
recorded earlier, where identical code produced maxima from 17 to 112 ms.

This does not make writes faster, and it cannot order writers in another process.

## Live provider run (2026-09-09)

Five live validators were run end to end against a real Microsoft business drive
(`goodguysai-my.sharepoint.com`, `driveType: business`) from a frozen
`--release` build of `fix/namespace-memory-attribution`. Reads used the ordinary
read-only grant; every mutation used the separate `Files.ReadWrite.All` grant in
its own state directory, whose account is `enabled: false`, so no ordinary mount
could reach it. Item identifiers and folder names stay in private local evidence.

This section exists partly to correct a claim. `docs/authorization-request.md`
said "nothing in the repository has ever contacted" a real account. That was
written about the automated suites and was read as a statement about the product;
live evidence has existed since 2026-09-06. What had genuinely never run is the
*expanded* write sequence, and it has now run.

### Conservative read path — GET only, no mutation

Five preconditions against one 161,826-byte file, real Graph:

| condition | status | meaning |
| --- | ---: | --- |
| `range` | 206 | exact range honoured, identity encoding |
| `if_match_mismatch` | 412 | a stale ETag is refused, not silently served |
| `if_range_mismatch` | 200 | full representation, correctly not a partial one |
| `if_match_same` | 206 | bytes matched the initial read |
| `if_range_same` | 206 | bytes matched the initial read |

Two metadata operations and five content operations; metadata unchanged across
the run. Strong ETags throughout, and no redirect on any sample.

### Read-session efficiency — measured, and two parts not exercised

Five bounded samples of the same file, optimized session against conservative
comparison reads, `all_samples_match: true`:

| path | Graph GETs | content GETs | wall clock |
| --- | ---: | ---: | ---: |
| optimized session | 3 | 5 | 271 ms for four ranges after a 578 ms first range |
| conservative | 13 | 10 | 2,166 ms |

**What this does not show, and why the zeros are not what they look like.** The
report's own counters read `conditional_windows: 0` and `renewals: 0`; only
`conditional_ranges` was exercised (4). The first reading of that was that two of
[ADR 0004](adr/0004-read-session-efficiency.md)'s three claims have no live
evidence. That reading is wrong, and the reason matters more than the numbers.

The window path at `content/sessions.rs:200` runs only when staging is present,
and staging comes from the content cache, which `content.rs:61` always builds for
a mount. This validator talks to the adapter directly, with no cache at all, so it
**cannot reach the window path by construction** -- it would report zero windows
against a mount serving nothing but windows. `SESSION_LEASE` is 60 seconds, so
renewal is likewise unreachable inside a two-second check while being routine on
any real mount.

So the zeros measure the harness, not the code. What they exposed is a genuine
gap of a different kind: nothing reported these counters from a running daemon,
so the optimized read path was unobservable on real data. `cirrove status` now
carries them per account. The acceptance box stays open until they are read off a
live mount, which needs a daemon built after this change.

### Directory freshness through a real mount

Three folder changes, Unicode names, observed through an actual read-only kernel
FUSE mount with Graph delta and push deliberately excluded, so this isolates
directory refresh from notification:

| sample | provider ack | visible after ack | total |
| ---: | ---: | ---: | ---: |
| 0 | 293 ms | 4,871 ms | 5,164 ms |
| 1 | 2,910 ms | 2,182 ms | 5,093 ms |
| 2 | 381 ms | 4,768 ms | 5,149 ms |

One directory page each. The totals are far tighter than their parts, which is
what a fixed refresh cadence looks like rather than a race.

### Push notifications — delivery and reaction measured separately

Subscribed through the official Graph Socket.IO endpoint, no polling. Three
changes, each observed in a delta requested *because of* a notification:

| sample | provider ack | notification delivered | local reaction |
| ---: | ---: | ---: | ---: |
| 0 | 318 ms | 30,023 ms | 287 ms |
| 1 | 430 ms | 31,029 ms | 169 ms |
| 2 | 596 ms | 31,352 ms | 174 ms |

**Delivery is about thirty seconds and the spread is 1.3 seconds across three
samples.** That tightness is the finding: it reads as a fixed batching interval
on the provider's side, not as variable latency. Local reaction is under
300 ms in every case. The acceptance box asks for these two measured
separately, and they now are — but it also asks for reconnection, catch-up and
periodic recovery on a live account, which remain covered only synthetically,
so the box stays open.

### One notification was never delivered

The `--check-renewal` run failed on its first sample with `no matching
notification-triggered delta within deadline`, against a 90-second deadline and a
typical delivery of 30 seconds. The change itself was acknowledged by the provider
in 277 ms, so the write happened and the notification did not arrive.

A discriminating retry was pre-registered before it was run: if the plain
three-sample check failed too, immediately afterwards and with the same
back-to-back subscription pattern, the cause would be subscription interference
rather than delivery. **It passed, all three samples.** The interference
hypothesis is refuted and the miss stands unexplained.

The final tally is one lost notification in eleven live samples. That is a real
rate on a small sample, not a bound, and it is recorded rather than retried away.
What it argues for is the clause the acceptance box already contains: push cannot
be the only refresh mechanism, and periodic recovery is not belt-and-braces. In
the shipped daemon it is not, because the account polls every 30 seconds, so a
dropped notification costs bounded staleness rather than a stale mount. The
validator disables polling on purpose, which is why it fails hard where the
product would not.

### Uploads in a dedicated folder

Multi-part upload with independent readback; a create refused against an
existing name (`Conflict`); an empty file; a conditional replacement of the
run's own fixture; an old revision refused (`Conflict`); and a competing edit
introduced after all replacement bytes were staged but before final commit,
which produced `VerifyRequired` and then `Conflict` rather than a lost update.

### Namespace mutations in a dedicated folder

Durable folder creation; Unicode rename then move with byte readback; a
colliding rename that preserved both files; a stale rename refused; conditional
removal of a run-created file; a stale delete that preserved the newer revision;
and folder rename plus move with an existing child read back intact.

### Writable mount — real application saves

A separate application process wrote through the mount into a run-owned folder,
including a name with spaces and umlauts:

| generation | size | local save | note |
| ---: | ---: | ---: | --- |
| 1 | 131,071 B | 7.0 ms | direct save, `fsync` |
| 2 | 262,177 B | 6.6 ms | direct save, `fsync` |
| 3 | 65,537 B | 6.7 ms | **in-place shrinking truncation**, `fsync` |
| 4 | 196,613 B | 506 ms | atomic replacement, old descriptor preserved |
| 5 | 229,379 B | 463 ms | atomic replacement, old descriptor preserved |
| 6 | 294,911 B | 752 ms | replacement of an online-only source after remount |

Rename cost 5.6 to 6.5 ms. Nine upload receipts, three conditional source
cleanups, independent cloud checks matched, and the fixture survived a remount
with reopened metadata and journal.

**Truncation was named by the box and covered by nothing.** The first run of this
sequence exposed it: the application script wrote each generation from offset
zero and then called `truncate(size)` at exactly the size just written, so the
call was a no-op every time, and the one generation that shrinks did so by
*atomic replacement* — a different path that never reaches `setattr`.

Generation 3 above now shrinks the file in place, 262,177 to 65,537 bytes, on an
open descriptor followed by `fsync`. It went through `setattr`'s `fh` branch into
writeback, uploaded, and `readback_verified` confirmed 65,537 bytes by an
independent cloud read. Removing the `truncate()` makes the fixture fail;
restoring it passes.

The first attempt at this failed, and the cause was mine rather than the
product's: the two application scripts share one generation numbering, and adding
a direct save collided with the replacement sequence's `data(generation-1)`
assertion. The failure is worth recording because of what it proved on the way
past — the three direct saves, the shrink among them, had already uploaded and
verified before the replacement stage aborted.

### What this run changes, and what it does not

Proven live: the conservative read preconditions, shared read-session setup,
directory freshness through a mount, push delivery separated from local
reaction, subscription renewal at the real 50-minute boundary, the upload
conflict matrix, the namespace conflict matrix, and application saves with
in-place truncation and atomic replacement across a remount.

Still open on this account: bounded sequential windows and session renewal read
off a live mount rather than a direct-to-adapter check, live reconnection and
catch-up, consent expiry with visible reauthentication, and the 24-hour
sustained run. Token *refresh* is separately evidenced by the installed daemon,
which has refreshed hourly for a day and a half without intervention; consent
*expiry* is a different event and has not been observed.

### Subscription renewal at the real boundary

The `--check-renewal` run held one Socket.IO subscription for
**2,999,973 ms — 49 minutes 60 seconds —** then reconnected through the renewed
subscription and observed a fresh change in a notification-triggered delta
30,441 ms later. Its three pre-renewal samples delivered in 32,680, 30,942 and
32,330 ms.

Across every live sample in this run, delivery sits between 30.0 and 32.7
seconds. Eleven samples is not a distribution, but nothing in them looks like
variable latency; it looks like a fixed cadence with one drop.

## A folder's eTag ignores its children (2026-09-09)

Measured before designing `rmdir`, because it decides whether the feature can be
built safely at all. Graph's DELETE on a folder is **recursive**: it removes
whatever the folder contains. POSIX `rmdir` promises the opposite, refusing a
non-empty directory, so offering that promise over Graph means checking emptiness
and then deleting under a precondition that fails if the folder changed in
between.

The prediction recorded before the run was that a folder's eTag *does* move when
a child is added, because `childCount` is part of the folder item. **It was
wrong.** Two runs, one folder each, reading the parent before a child was created,
immediately after, and again sixty seconds later:

| reading | eTag | mtime |
| --- | --- | ---: |
| empty | `{1AB03CEF-…},2` | 1788930707 |
| immediately after a child | `{1AB03CEF-…},2` | 1788930707 |
| sixty seconds after | `{1AB03CEF-…},2` | 1788930707 |

Byte-identical in all three, and the children listing confirms the child exists.
The first run showed the same on a different folder.

**The consequence is the useful part.** `If-Match` on a folder's eTag cannot close
the window between an emptiness check and a recursive DELETE. A *delayed* update
would not rescue it either — it would let the precondition pass at exactly the
moment it needs to fail. Any `rmdir` built on Graph therefore carries a residual
window in which a concurrently created child is destroyed by a delete that
believed the folder was empty.

That window can be narrowed to a single round trip and the loss can be detected
afterwards through the delta feed, with OneDrive's recycle bin as the recovery
path. It cannot be closed with a precondition, and the design must not be written
as though it can. `folder_etag_and_mtime_ignore_their_children` asserts the
measured behaviour so that a provider change is noticed rather than silently
making the hazard obsolete — or the design unsound.

It also bears on change detection more generally: a mount cannot learn that a
directory's contents changed by watching the directory's own item.

### Read-session behaviour on a live mount — two of three claims, and one that stayed at zero

The previous read-session entry above recorded `conditional_windows: 0` and
`renewals: 0` and argued that neither number measured the code: the
adapter-level validator has no content cache, so staging never exists and the
window path cannot run, and it finishes long before a 60 s lease could expire.
The acceptance box was left open for exactly that reason. This run reads the
counters off a live mount of the real business drive, where both conditions
exist. Registered beforehand in
[`benchmarks/live-read-session-counters.json`](benchmarks/live-read-session-counters.json).

| counter | arm A, path off | arm B, path on |
| --- | ---: | ---: |
| `setups` | 0 | 1 |
| `conditional_ranges` | 0 | 1 |
| `conditional_windows` | 0 | **3** |
| `renewals` | 0 | **0** |
| `fallback_ranges` | 0 | 0 |

Both arms read 48 MiB of a 663 MiB file — a 32 MiB sequential prefix, an interior
range, then a 70 s pause with the handle open, then a range near the end. The two
arms read *different* files of byte-identical size, because a single file would
have left arm B reading blocks arm A had already cached, issuing no provider
requests at all. Arm B's cache grew by 13 blocks and 50.7 MiB against 48 MiB
requested, which is how the counters are attributable to the workload rather than
to a cache hit.

**The bounded-window path runs.** `conditional_windows: 3`, one per read phase,
is the first observation of that path anywhere. The zero in the earlier entry was
a property of that harness, and this confirms the reading given there rather than
overturning it.

**Renewal did not happen, and the reason is not yet established.** The pause
outlived `SESSION_LEASE` by ten seconds with the file still open. `setups` stayed
at 1, so no second session was opened, and the read after the pause did reach the
provider: 798 ms to first byte against 5.7 ms for the prefix. Two explanations
survive. Either the window path serves ranges without passing through the
bind/renew accounting at `read_sessions.rs:189` and `:267`, so a renewal happens
uncounted; or no renewal was needed, because `SESSION_LEASE` is a local 60 s bound
while a Graph signed URL ordinarily outlives it, in which case the workload never
reached the condition and the code is not at fault. Separating them needs a pause
longer than the provider URL's own lifetime, plus instrumentation of whether the
post-pause request carried a re-bound URL. Neither has been done.

**On speed, this run says almost nothing.** Subtracting the 70 s pause leaves
about 11.8 s of reading in arm A against about 4.7 s in arm B for the same 48 MiB.
That is one run per arm, on two different files, against a provider whose
throughput is not controlled. It is a direction and not a result, and it is
recorded here only so that it is not later mistaken for a measurement. The 8x
figure in the entry above remains an adapter-level number.

**The box stays open.** The registered rule required shared setup, bounded windows
and safe renewal together. Two now have live evidence; the third has a zero whose
meaning is unknown, which is not the same as evidence of absence and is certainly
not evidence of presence.

Two corrections to this run's own method, recorded because the artifact is the
place for them. The registration said both arms would read the same file, which
would have made the comparison meaningless for the reason given above; the
two-file design replaced it, and with it the registered byte-identity check, which
two different files cannot satisfy. This run therefore adds no mount-level
byte-correctness evidence — that still rests on the adapter-level
`all_samples_match`. The registration also predicted a `graph_get_attempts`
difference, which `cirrove status` does not report; that prediction was
unmeasurable as written.

The optimized path remains off by default. It is selected here only by an explicit
opt-in that `accounts::provider` reads, so that this measurement was possible
without changing what the daemon does for anyone who has not asked for it.

### The renewal zero was the workload, and the counters could not have said so

The entry above left `renewals: 0` with two candidate explanations and no way to
choose between them. Both were wrong, and more usefully, the counters as they
stood could not have distinguished them from a third possibility. Two holes:
`window()`'s `State::Fallback` arm served windows without touching any counter,
and reads served outside the session paths were outside `read_path` altogether.
A zero meant "no renewal", "a renewal nobody counted" or "a read the session
never saw", with nothing to separate them.

`fallback_windows` now covers the first hole, and the adapter's `graph_gets` and
`content_gets` are surfaced through `cirrove status` for the second.
`a_fallback_session_reports_the_windows_it_serves` fails 0 against 2 without the
increment.

| counter | arm C, idle pause | arm D, continuous |
| --- | ---: | ---: |
| `setups` | 1 | 1 |
| `renewals` | 0 | **1** |
| `conditional_ranges` | 1 | 1 |
| `conditional_windows` | 3 | 8 |
| `fallback_windows` | 0 | 0 |
| `content_gets` | 5 | 11 |

Arm C repeats the earlier workload on a third cold file with the counters in
place. `fallback_windows: 0` **refutes the reading taken from the code**, which
was that the session had degraded to fallback and could therefore never re-bind.
It had not. But `content_gets` rose by 5 against four session operations, so a
fifth read reached the provider through a path no session counter covers. That is
the read after the pause. The session was never asked for those bytes, so its
expired lease was never consulted, so nothing renewed.

Arm D replaced the idle pause with 90 seconds of continuous paced reading, 312
reads, on a fourth cold file. `renewals: 1`. Renewal was never broken, and
`SESSION_LEASE` was never the obstacle; an idle handle was. The lease is a local
bound the code checks itself, so had the session been asked for bytes after it
expired, it would have re-bound whatever the provider URL's own lifetime was —
which is why that second candidate explanation was never as plausible as it read.

A smaller correction falls out of the unit test. `setups` counts the attempt made
from `Cold`, not a binding that succeeded: a session that immediately falls back
still reports `setups: 1`. The claim that shared setup is established rests on
`conditional_windows`, which requires `State::Bound`, and not on `setups`.

**The box still does not close.** All three of ADR 0004's behaviours now have
live-mount evidence, which is new. But the registered rule also required a
byte-correctness check on the mount, which the two-file design made unsatisfiable
and which no run has since supplied; and the box's first clause, that per-cache-block
Graph metadata checks are gone from the fast path, is not established by a
`graph_gets` figure that also counts unrelated adapter traffic. Two specific
things are missing, and they are the two things to do next.

### Catch-up after a reconnection, and the periodic recovery refresh

The push entry above ends by naming what it could not show: catch-up of changes
made while disconnected, and periodic recovery checks. Its renewal sample made
its change *after* reconnecting, so no run had yet made a change during a gap.
Both mechanisms are in the code — `ChangeHintSender::connected` bumps the
generation, and the engine polls every `poll_seconds` — and neither had been
observed. Registered beforehand in
[`benchmarks/live-catchup-and-recovery.json`](benchmarks/live-catchup-and-recovery.json).

| phase | mechanism enabled | delta after enabling | entry listed after delta | connects | listings before delta |
| --- | --- | ---: | ---: | ---: | ---: |
| reconnect | subscription connects; poll set to 3600 s | **408 ms** | 206 ms | 1 | 0 |
| periodic | nothing connects; poll at the shipped 30 s | **29,421 ms** | 307 ms | 0 | 0 |

Each phase disables the other, and each ran against a fixture folder changed
through Graph while the mount was idle. Catch-up is a delta request a
reconnection triggers rather than a wait for a delivery, and it shows: 408 ms
against the 30.0–32.7 s the provider takes to deliver a push. The periodic figure
is one poll interval, which is what a 30-second poll should look like when it is
the only thing running.

**Two designs failed before this one, and the second is worth keeping.** The
first held the change invisible by listing the mount every 200 ms; the folder
appeared during the hold with nothing connected and the poll an hour away. That
reads as an unknown third refresh path until the cause becomes clear — the reads
themselves. An actively viewed directory revalidates, which is what the freshness
entry above exists to measure, so the observation produced exactly what it was
meant to exclude.

The second removed the reads and asserted only that no delta ran. It failed with
zero deltas and **eleven directory listings in sixty seconds**, on a mount nobody
was touching. `activity.rs` sets `LEASE` to 60 s and `INTERVAL` to 5 s: a
directory stays active for a minute after it is used and is refetched every five
seconds throughout. Twelve refreshes in a sixty-second window is that mechanism,
exactly.

That is a fact about the product rather than about the fixture, and it is the
more useful of the two: **for a directory somebody is looking at, a remote change
is found within about five seconds**, long before catch-up or the poll would
matter. Neither of those two mechanisms is what a person watching a folder
actually experiences. The run now waits for `directory_freshness().active` to
reach zero before changing anything, and attributes a discovery to the provider
call that produced it rather than to visibility, which all three paths can cause.

**The box does not close here.** Its push clause still carries the one
notification in eleven that was never delivered and remains unexplained. What
this run adds is a measured bound on that miss: with no subscription connected at
all, the periodic refresh found an untold change in 29.4 seconds.

### The same file through two cold mounts, with the path off and on

Two things were still missing after the counters were read off a live mount. The
two-file design there made the registered byte-identity check unsatisfiable, so
no mount-level byte evidence existed; and its `graph_gets` figure counted the
adapter's lifetime traffic, which cannot speak to a clause about per-cache-block
checks. Both are answered by giving each arm its own engine directory, and so its
own empty content cache, and its own adapter sampled around the read alone.
Registered beforehand in
[`benchmarks/mount-level-read-bytes.json`](benchmarks/mount-level-read-bytes.json).

| file | arm | content GETs | Graph metadata GETs | wall clock |
| --- | --- | ---: | ---: | ---: |
| 41,918,278 B | conservative | 10 | 22 | 10.1 s |
| 41,918,278 B | optimized | 4 | **4** | 2.9 s |
| 9,402,197 B | conservative | 3 | 7 | 3.2 s |
| 9,402,197 B | optimized | 2 | **3** | 1.6 s |

SHA-256 identical between the arms at both sizes, read end to end through the
kernel mount. The optimized arm established a bound session and served bounded
windows; the conservative arm did neither, which is asserted rather than assumed,
because a byte match between two arms that took the same route would say nothing.

The second size was not in the registration and is the reason this says anything
about cache blocks. One size cannot separate "per block" from "more work for a
bigger file". Conservative Graph metadata requests track content requests at
about two per block — 22 against 10, and 7 against 3, both close to `2n`. The
optimized path does not: 4 against 4, and 3 against 2. The conservative cost
grows with the number of blocks and the optimized cost does not, which is the
clause stated as the box states it.

Timing is recorded and claims little: one run per arm against an uncontrolled
provider is a direction. The request counts are the durable part, being
structural rather than timing-dependent, and they reproduce across a four-fold
difference in size.

**Every clause of this box now has live evidence, and it still does not close.**
Not for want of a measurement: `conditional_reads` is `false` by default, so a
shipped daemon still performs exactly the per-block checks measured absent above.
What remains is the decision to turn it on, and that is not a measurement's to
make.

> **Closed on 2026-09-10.** The owner made that decision on this evidence and the
> default is now `true`. `an_adapter_built_the_ordinary_way_takes_the_session_path`
> asserts it against the constructor rather than the builder, and fails with the
> old default. The fixture that every other read-session test uses no longer asks
> for the path by name, so a regression in the default cannot hide behind them.
> `CIRROVE_CONSERVATIVE_READS=1` is the route back, and
> `accounts::conservative_read_provider` keeps the control arm nameable so future
> A/B runs do not inherit whatever the default has become.

**One finding outside the box.** The first attempt failed with "remote item not
found" because the fixture built its scope from `account.drive.id`. This account
holds 42 nodes in its own drive and 183,960 in a linked collection, so a check
that silently assumes the selected drive addresses 0.02 percent of what is
mounted. The fixture now takes the collection explicitly. Milestone 4 carries a
box for linked folders; this account is already an instance of it, and any
measurement written against the account drive alone will keep missing it.

### Navigating a real collection while it is being indexed

The evidence for this box was a fixture asserting that cached navigation stays
under 500 ms while committed changes are applied. That is true and narrow: it is
a claim about navigation that is already cached, in a fixture's library. This
run mounts the linked collection holding this account's 184,000 items with an
empty engine directory, so the index really is built from nothing while the
directory tree is walked. Registered, with its own irregularity recorded, in
[`benchmarks/live-navigation-during-indexing.json`](benchmarks/live-navigation-during-indexing.json).

| phase | directories | p50 | p95 | max | over 500 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| indexing only | 132 | 192.1 ms | 317.0 ms | 523.3 ms | 1 |
| indexing and a competing download | 243 | 210.5 ms | 435.3 ms | 834.5 ms | 6 |

All 375 samples were taken while the collection was still indexing, on 375
directories none of which had been visited before, with no failed listing.

**A companion run reported p50 1.3 ms, and it is not evidence for this box.** It
re-listed the mount root every 250 ms. A directory listed that often stays
active, and an active directory is refetched in the background every five
seconds, so that loop measured a hot directory rather than navigation. The gap
between those two numbers is a factor of 150, and the box's wording — responsive
navigation *during initial indexing* — is about the larger one. The first design
was written before that was obvious; recording it is cheaper than someone
rediscovering it.

**The box stays open, and now for a stated reason.** The median is comfortable.
The tail is not: one sample in 132 crosses the 500 ms the existing fixture
asserts against, and six in 243 do once a download competes. The competing
transfer moves p95 by a factor of 1.37 and the maximum from 523 ms to 834 ms, so
it degrades excursions rather than the median. Anyone working on this should be
measuring the tail under a competing transfer.

Two notes on method. The exploratory run measured p50 192.081 ms over 99
directories and this one 192.12 ms over 132, on independent cold mounts, which is
closer agreement than a single run would justify claiming. And these runs were
made before anything was registered, which is not the discipline this repository
asks for; the registration says so rather than presenting derived predictions as
foresight.

### A mounted view following remote creates, moves and deletions

Provider-level mutations were already covered. Whether the filesystem somebody is
looking at follows them is a different claim, and one a provider-level check
cannot make: a provider can accept a rename the mount never reflects, and nothing
in that check would notice.

| remote operation | visible in the mounted view after |
| --- | ---: |
| create a folder | 5,058 ms |
| rename it | 4,654 ms |
| delete it | 4,254 ms |

All three land within four to five seconds, which is not a coincidence and not
the notification path: it is the five-second activity revalidation interval from
`activity.rs`, reached because the fixture is watching that directory and so
keeps it active. A directory nobody is looking at would follow the same changes
by catch-up or the thirty-second poll instead, both measured separately in the
entry above.

The rename check requires both halves — the new name present *and* the old one
gone. A view that shows the new name and keeps the old has followed nothing; it
has added.

**Not covered: edits.** The box names creates, edits, moves and deletions, and a
content change to an existing file goes through the upload path rather than a
namespace mutation. Three of four is what this run establishes.

One method note. The first attempt failed with `remote item or destination
changed`, because the rename's precondition used the node returned by creation.
A conditional mutation against a validator that has since moved on is refused as
a conflict that never happened, so the precondition now comes from a fresh read
taken immediately beforehand.

## A save on a filesystem with no free block

`docs/benchmarks/full-disk-journal-errors.json`, 2026-09-10, on a 64 MiB
loop-backed ext4 with reserved blocks set to zero. Root was needed once, to
attach the loop device and mount it.

The journal was driven directly, with no provider and no credentials. A working
file was sealed while there was still room, the filesystem was then filled to
its last block, and an ordinary edit was attempted. That the filesystem was
genuinely full is asserted outside the journal: a 64 KiB write to a new file on
the mount fails with `errno 28` before any journal error is trusted.

The edit failed at `write_working`, and it failed as `JournalError::Storage` --
*"local upload storage is unavailable"*. That names no action. The `DeviceFull`
variant, added precisely so a full disk would not be confused with a full
budget, was never reached, because `write_working` persists metadata through
SQLite before it writes a byte and `From<rusqlite::Error>` mapped every SQLite
failure, `SQLITE_FULL` included, to `Storage`. The mapping from `ENOSPC` to
`DeviceFull` existed and was correct; nothing on a real filesystem arrived at
it.

`journal.rs` now recognises `SQLITE_FULL`, and the two SQLite I/O reports for a
store that could not take the bytes, as `DeviceFull`. The same run then reports
*"the disk holding Cirrove's local state is full; unsent changes are kept, but
nothing can be saved until space is freed on that filesystem"*. The trade is
recorded in the artifact: an I/O error carries no errno, so a write failure that
is not about space is now also reported as a full disk.

Preservation held on the same device, before and after the change: the payload
sealed before the disk filled read back byte for byte, the working copy was
still marked dirty, and both were readable while the filesystem was still full.

What is not covered: this is the journal's save path. Whether the message
reaches a person through the daemon's own reporting was not measured.

## Whether a refused save can be explained by anything but the kernel

Same day, following the run above. `writeback.rs` mapped both no-space
refusals to `ENOSPC` with a comment saying the difference "is reported through
status, where it can say which one it is". `AccountStatus` had no such field
and no code path filled one. The comment described an intention.

`ENOSPC` is the right answer to give an application -- it is what an
application can act on -- and it is also everything the application learns. A
full budget and a full disk have opposite remedies: one clears itself as
uploads drain, the other never does. "No space left on device" on a filesystem
with gigabytes free reads as a defect in Cirrove.

The refusal is now recorded where every save already passes:
`Writeback::local`, one choke point rather than the twenty `map_err(error)`
sites around it. It is kept on the `Engine`, which survives a remount, and not
on the write workers, which do not -- failing saves can themselves provoke the
remount that would otherwise erase the answer. `cirrove status` reports it per
account as `save_refusal`, with `kind` being `budget` or `device` so a caller
decides on a word rather than by parsing prose.

`real_a_refused_save_is_reported_as_a_budget_and_not_only_as_enospc` drives a
real mount into its budget through the kernel: it asserts the write still
fails with `ENOSPC`, that at least one earlier write was accepted -- a mount
refusing everything would otherwise satisfy the rest for the wrong reason --
and that the engine names the budget. It fails without the recorder.

What is not covered: no run has driven a mount on a physically full
filesystem. The device case shares the choke point, the recorder and the
classification, and `only_the_two_no_space_refusals_are_recorded_and_they_stay_distinct`
covers the mapping, but the journey is proven for the budget only.

## An acceptance assertion that fails about one run in eight

`docs/benchmarks/strong-workload-rss-flake.json` and, superseding most of it,
`docs/benchmarks/rss-flake-under-load.json`. 2026-09-10. Found while checking
that two branches worked together, not looked for.

`real_mounted_strong_read_workload` fails intermittently on
`whole-file-sized service RSS growth`, the assertion that the service's
resident memory grows by less than 256 MiB across a workload that reads a
256 MiB file sparsely and 1 GiB sequentially.

It is not caused by recent work. The same rate appears on the branch
combination, on plain `main`, and on the commit before the read-session
default flip.

**The first explanation was wrong, and backwards.** Thirty runs taken while
the machine was compiling gave three failures; twenty taken while it was idle
gave none, and load sensitivity went into the record as a suggestion. Ninety
further runs across three arms say the opposite: sixteen CPU-bound processes
took the failure rate from 8 in 60 to **0 in 30**, and p95 from 272-289 MiB
down to 202 MiB. Load suppresses it. The earlier zero needs no explanation
beyond chance -- twenty draws of a one-in-eight event come up empty about
seven percent of the time.

**tmpfs was a real violation and a false lead.** `TMPDIR` was unset and `/tmp`
here is a 31 GiB tmpfs, which this repository's discipline forbids for exactly
this kind of measurement; the fixture mounts, caches and stages under its
tempdir. Predicted before running: tmpfs fails, disk does not. Disk failed
too, 3 of 30 against 5 of 30, and tmpfs's median was the *lower* of the two.

**What it actually is.** Peak growth over ninety runs spans 127 to 301 MiB
with a median of 162. The limit sits inside the natural spread of the
measurement, in its upper tail. This is not an external condition intruding on
a stable number; the number itself varies by a factor of 2.4.

Two things were fixed along the way, both in the measuring rather than the
measured. A failing run printed no figures at all, because the report is built
after the assertions -- so the first distributions described passing runs only,
and their "nothing reached the limit" line was censoring, not a finding. The
assertion now states how far over it went, which also means a red CI build
stops saying `whole-file-sized service RSS growth` and nothing else. And a
striking gap between the highest pass (255.4 MiB) and the lowest failure
(261.2 MiB) was nearly written up as bimodality; it is the cutoff itself, since
every run under 256 is recorded as a pass by definition.

Nothing in the code under test was changed and the limit was deliberately not
moved. What remains is a choice, and it is not a measurement's to make: treat
the 2.4-fold variance as the defect and find what holds buffers live, or set
the limit from the observed distribution with a stated margin. Raising the
number until the red goes away, without saying which, would be worse than
either.

A mechanism the data supports without establishing: `peak` is sampled every
50 ms, so a slower run is sampled *more* and should catch more high moments --
yet loaded runs peak lower. That points at real memory behaviour rather than
sampling luck. The concurrent phase opens 32 readers at once, and under
contention those serialise with fewer 4 MiB buffers live together. Nothing
here instruments what is resident, so that stays a candidate.

## The memory assertion was measuring glibc

`docs/benchmarks/rss-variance-by-phase.json` and
`docs/benchmarks/rss-allocator-arenas.json`, 2026-09-10, following the two
artifacts above.

The intermittent `whole-file-sized service RSS growth` failure is not a
property of the code under test. It is glibc malloc holding freed read
buffers.

Two steps got there. The first localised the variance: across sixty
instrumented runs the peak is owned by the 1 GiB sequential phase in **all**
of them, passing and failing alike, and every other phase is flat to within
1.6 MiB. That killed the explanation I had been carrying -- 32 concurrent
readers overlapping -- since the concurrent phase is the second most stable
in the workload.

It also took away every remaining candidate, because the service does the
same thing every run: 20 content GETs, 18 validated windows, a 64 MiB
staging peak, identical in all sixty. Work identical, memory not.

The second step tested what was left. The crate uses the system allocator,
and glibc creates up to eight arenas per core -- 128 on this machine. A block
freed by one thread returns to that thread's arena rather than to the OS, so
the same work leaves a different amount resident depending on how a
work-stealing runtime spread it. `MALLOC_ARENA_MAX` tests that without
touching a line of code:

| | default | `MALLOC_ARENA_MAX=1` |
|---|---|---|
| failures | 7 / 40 | **0 / 40** |
| sequential median | 166.4 MiB | **45.2 MiB** |
| sequential max | 302.4 MiB | 47.3 MiB |
| **spread** | **169.2 MiB** | **3.0 MiB** |

Both arms report the same 20 content GETs, 18 validated windows and 64 MiB
staging peak in every one of the eighty runs. Capping arenas changed nothing
the service does.

The prediction that failed is the informative one. I expected retention to
cost mainly at the tail. It costs 121 MiB at the **median**: this workload
needs about 45 MiB and the default allocator holds three to seven times that
in every single run, not only in unlucky ones.

**The part that is not about the test.** `cirroved` links the same allocator,
runs the same multi-threaded runtime, and nothing caps its arenas. If the
mechanism carries, a daemon reading large files holds several times the
memory it needs, and milestone 3's bounded-memory box is asking a question
this fixture was never able to answer.

What this cannot show: `rss_bytes()` reads `/proc/self/status`, so every
figure covers the test process as a whole -- service, loopback HTTP server
and the runtime under both. Which of them owns the retained blocks is not
established, and a shipped daemon has no loopback server in its address
space. The mechanism transfers; the numbers do not.

Nothing was changed and the limit was not moved.

## The daemon has it too, and it accumulates

`docs/benchmarks/daemon-allocator-arenas.json`, 2026-09-10, on the user's own
account with their standing permission for read testing. Four files, 475 MB,
read through the real mount and served entirely from the on-disk cache —
zero provider content requests in all six passes.

Both daemons restarted, then an identical unmeasured warm-up, then two
measured passes each:

| | default arenas | `MALLOC_ARENA_MAX=1` |
|---|---|---|
| resting after warm-up | 182.4 MiB | **104.6 MiB** |
| pass 1: growth / residue | +11.0 / +11.0 | +0.0 / +0.0 |
| pass 2: growth / residue | +20.4 / +17.8 | +3.3 / +3.3 |
| resting after both | 211.3 MiB | **107.9 MiB** |

The default daemon grows with read work and **returns essentially none of
it**. Peak and residue are the same number in almost every pass, which is
why the prediction that they would differ holds only degenerately: there is
nothing to separate.

The user's own daemon, running since their restart rather than freshly
warmed, sat at 288.9 MiB and went to 338.4 on a single pass, keeping all of
it.

**Both registered magnitudes were wrong.** I predicted a per-pass residue of
at least 100 MiB in the default arm and a per-pass difference of at least 50
MiB between arms; the real per-pass figures are 11-20 MiB and 11-15 MiB. The
effect is cumulative, not per-pass, and describing it that way is both more
accurate and more concerning: 77.8 MiB apart after a warm-up, 103.4 MiB
apart two passes later, on a daemon that runs for days.

What this does not settle: every read came from cache, so nothing here
speaks to memory while downloading. The resting difference after warm-up
conflates retention with whatever else differs between two fresh daemons;
only the per-pass growth is a clean paired comparison. And
`MALLOC_ARENA_MAX=1` is not obviously the right cap — one arena serialises
allocation across every runtime thread, and no measurement here asked what
that costs in throughput.

Nothing was changed. The drop-in was removed and the daemon restarted;
`/proc/<pid>/environ` carries no `MALLOC_*` and the account reports ready,
mounted, 184,011 items.

The consequence for milestone 3 is not optional: the same daemon doing the
same work rests at 108 MiB or 211 MiB depending on a setting nobody has
chosen, so a bounded-memory box cannot be answered without naming the
allocator.

## Pinning on a real drive, and a renewal the provider performed

`docs/benchmarks/live-offline-pinning.json`, 2026-09-11, on an isolated
validation connection to the user's business drive with their permission.

Every pinning test uses a fixture provider, and a fixture cannot produce what
a real drive does: content revisions that change block keys, a linked
collection whose scope is not the account's own drive, a size the index and
the provider disagree about. So the five milestone 3 rows all carried the
same last clause — no measured evidence on a real account.

One fixture folder, two generated files, one of them pinned through the same
request path `cirrove pin` uses:

| | |
|---|---|
| reserved | 9,000,096 bytes |
| resident | 9,000,096 bytes |
| blocks | 3 |
| provider content requests for the pinned read | **0** |
| for the unpinned control | **1** |

`reserved` equals `resident` exactly, and both are the file's 9,000,000 bytes
plus three block digests at 32 each. That is the reservation correction made
the day before — reservations were made in logical bytes while the cache
stores a SHA-256 per block — arriving at the right answer on a real drive.

Offline is established by counting rather than by severing the connection: a
read that makes no provider request cannot depend on one. The unpinned
control is what makes that mean something; without it a warm cache would look
identical.

**The subscription renewal, separately.** The notification validator held a
real Socket.IO subscription for its full lifetime, Microsoft renewed it, and a
change made afterwards arrived through the renewed connection. That is a
renewal the provider performed rather than one a fixture simulated, and it is
what the milestone 1 push row had never had.

What none of this closes: recursive folder pinning is still fixture-only,
behaviour as the cache budget fills is not built, and the one notification in
eleven that was never delivered is still unexplained.

## A CI failure that did not reproduce

`cached_navigation_survives_stalled_reads_and_metadata_restart` failed once in
CI on 2026-09-11 with `Resource temporarily unavailable` at the point where the
test drops an engine and rebuilds one on the same state directory — the owner
lock still held.

It is recorded because a single red run is easy to wave away and this one sat
on a branch that had changed engine lifetime handling, which is exactly the
shape of thing that would cause it.

It did not reproduce: 0 of 10 runs of that test alone locally, 0 of 6 runs of
the whole target in parallel, and 0 occurrences across four subsequent CI runs
of the same branch. It had never failed on `main` in the preceding eight runs
either. One occurrence in five is not enough to act on and not enough to
dismiss, so it is written down rather than decided.

## A folder's eTag moves right after it is created, and a fix relied on it not moving

Found while verifying a fix on the user's live drive, after that fix was committed
with a green suite and installed on a running daemon. It was wrong, and the way it
was wrong is the useful part.

The change let a folder removal be queued behind its own creation, with the real
identity and ETag substituted from the creation's receipt before the DELETE goes
out. That machinery already existed for file relocation and file removal; folder
removal had simply never been listed. Adding it made `mkdir` followed quickly by
`rmdir` stop answering `EINVAL`.

It also stopped the deletions from happening.

**The measurement.** A sweep of create-then-remove at fixed delays through the
mount, three runs per delay, then the mutation journal read afterwards:

| chained to its own creation | outcome |
| --- | ---: |
| yes | 14 of 14 `Conflict` |
| no | 5 of 5 `Applied` |

Every chained removal lost. `rmdir` had already returned success to the caller, so
fourteen empty folders stayed in the account while the mount showed them gone.

**The cause, read off the store rather than assumed.** The creation receipt and
the settled item, same folder:

```
receipt    "{B229781C-A6AB-467E-B6C9-E7E4778B3B91},1"
delta feed "{B229781C-A6AB-467E-B6C9-E7E4778B3B91},2"
```

Same GUID, version bumped. OneDrive moves a folder's eTag immediately after
creation, so a DELETE conditioned on the create response loses its precondition.

This does not contradict `folder_etag_and_mtime_ignore_their_children`, which
measured that a folder's eTag does *not* move when a child is added. Both are
true and they constrain different things: a folder's eTag is useless as a
precondition against its contents, and stale as a precondition from its creation.

**Why the suite did not catch it.** The synthetic provider echoed the create
receipt's eTag straight back into its stored node, so it accepted exactly what a
live drive rejects. It now stores a moved eTag, and the test that would have
caught this asserts the outcome rather than the errno: after the dust settles the
folder is gone from the provider and nothing sits in `Conflict`. Re-chaining makes
it fail on precisely that.

**What shipped instead.** `Writeback::rmdir` refuses the whole unsettled window
with `EBUSY` -- not now, try again -- and builds the removal from the object's
current remote node once the creation has settled. `EINVAL` is gone either way; it
is gone by refusing honestly rather than by succeeding falsely.

**The second finding.** Fourteen namespace changes sat terminally stuck in a live
journal and no status field said so: a conflict hid the directory locally, left it
remotely, and reported nothing. `AccountStatus` now carries `stuck_changes`, and
the daemon on that drive reported `14`.

**And the way out, measured on the same fourteen.** `cirrove discard-stuck`
abandons a removal the provider never took. It discards rather than retries: a
conflict means the remote moved, and re-sending a delete against whatever is
there now is how a stale intent destroys someone else's change. Run against the
live drive:

| step | result |
| --- | --- |
| `discard-stuck` | abandoned 14; `stuck_changes` 14 → 0 |
| folders back in the mount | 14 of 14 |
| second `rmdir` | 10 applied, 4 conflicted again |
| their local ETags | `,1` while the delta feed already held `,2` |
| `discard-stuck` again, then `rmdir` | 4 of 4 applied |

So a discard restores *visibility*, not *freshness*. The restored object keeps
the ETag it held when the removal was built, and a second attempt made before the
delta feed catches up is refused for the original reason -- and is itself
discardable. Making the discard follow the remote was tried and does not help:
the node it would follow is the one this journal stored, which is the stale one.
Refreshing from the provider is the feed's job, and doing it inside a discard
would be a second, worse copy of it.

Final state of that drive: no leftovers, 192 mutations, all applied.

## A linked folder into a second drive, on the real account

**2026-09-16, the owner's account, developer install on Arch.** This was never
arranged: the account's `Dokumente` folder turned out to be a `shortcut` node
whose target is a second collection's root, so every day's work has been going
through a linked folder into another drive without anybody writing it down. The
matrix called that row *fixture*.

Checked through the link, with the owner at the machine:

- **Traversal and read.** `Dokumente/Unternehmen/Umlaufbeschlüsse/20220408
  Umlaufbeschluss goodguys.pdf` reads back `%PDF-`, 139,703 bytes, in a file
  manager and from the shell.
- **Keeping offline.** Kept from the Files context menu; the daemon recorded one
  pin of 139,735 reserved bytes and `kept_generation` moved to 2. The badge
  appeared and the menu switched to its un-keep wording.
- **Write.** A 48-byte throwaway file created inside the linked folder was
  uploaded, and the provider reported it back through the delta feed.
- **Delete.** Removed through the link; gone from the mount, no failed uploads
  and nothing stuck. Nothing of the owner's own data was touched.

**It found a defect, which is the reason to write this down rather than tick a
box.** `relative_path` walked a node's ancestors until it reached the account's
configured root, and this account has two. Every item in the linked drive walked
up to a parentless node that did not match and resolved to no path at all, so
`cirrove pins` named the file `01YQR2QYPXJNXJZ7LXENA2KXH77S2VBEFB`, and refused
changes and failed saves in that drive would have been just as nameless. A node
without a parent is a drive root, whichever drive it is; fixed with four tests,
two of which fail without it. Recorded because a row that reads *real* should
say what became real and what broke on the way.

**Still fixture, and not claimed:** duplicate links to one target, a link whose
target moves, a link whose target is deleted, folder-only access, and per-item
permissions. One linked folder that works is not the row.

## A pin that said "database is locked", and the lock upgrade behind it

**2026-09-16.** `real_a_recursive_pin_keeps_the_files_under_a_folder_readable_offline`
failed inside a full `scripts/check.sh`, twice in five runs, and would not fail
on demand: not alone, and not four times in its group under the environment
`check.sh` gives it. It was tempting to record it as a one-in-five and move on.

**The error said nothing, and that was the first thing to fix.** The job read
`issue: Some("metadata database error")`, because `StoreError::Database` threw
SQLite's own words away. With those words restored the second sighting read
`database is locked`, and the hunt took minutes instead of runs.

**The cause is a lock upgrade, and connection pooling only changed the timing.**
`Pins::protect_blocks` opened a DEFERRED transaction, read the pin, and then
deleted its rows. A deferred transaction that reads first holds a read lock and
must upgrade to write, and SQLite answers an upgrade that collides with another
writer by returning `SQLITE_BUSY` **immediately, bypassing the busy handler** --
the same behaviour `initial_wal` has documented in this file for journal-mode
changes since it was written. So a writer that should have waited its three
seconds failed at once, and a person keeping a folder offline was told the
database was locked halfway through the fetch.

It is now IMMEDIATE, which takes the write lock up front so the handler applies,
and so is `unpin` -- which writes first and was safe, but is one statement away
from not being. `protecting_blocks_waits_for_a_writer_instead_of_failing_at_once`
reproduces the old failure deterministically: without the change it panics with
`DatabaseBusy, "database is locked"`, the same words the intermittent run gave.

**The pool was suspected and cleared.** Two full checks with pooling disabled
were green, which was consistent with the pool being at fault and would have
been enough to blame it. The four other deferred transactions in the store were
then read rather than guessed at: `children`, `child`, `with_children`,
`visit_children` and `metadata_changes` write nothing, and the directory
staging transaction writes only temp tables. None of them needs IMMEDIATE, and
giving it to a reader would take write locks for reads.

Two other failures seen the same evening were **not** this, and are recorded so
nobody chases them twice. Running the group by hand fails
`real_reclamation_reaches_a_mount_that_only_reads` -- it says so itself, naming
the floor it needs -- and `real_unpinned_blocks_stop_being_protected_from_
eviction`, which needs the serial `--test-threads=1` the script gives it. Both
are the invocation, not the code.

## The 0.1.0 release, 2026-09-18

Steps 11 and 12 of [the release procedure](release-procedure.md), against the
packages CI built from the tagged commit `1543bab` in run 35376209146.

**Every package carries the release version and nothing else.**
`cirrove-0.1.0-1`, `cirrove-desktop-0.1.0-1`, `cirrove-debug-0.1.0-1` for Arch,
`cirrove_0.1.0-1_amd64` and `cirrove-desktop_0.1.0-1_amd64` for Debian,
`cirrove-0.1.0-1.fc42` and `cirrove-desktop-0.1.0-1.fc42` for RPM. The first
attempt produced `0.1.0.r532.gf6ada29` in all three families, because no build
script implemented the procedure's own sentence about a release version
carrying no suffix; `scripts/test-package-versions.py` holds them to it now.

**All seven attestations verify, and all seven name commit `1543bab`** — which
is what `v0.1.0` points at, so the chain from tag to artefact is closed:

```
gh attestation verify cirrove-0.1.0-1-x86_64.pkg.tar.zst --repo Dandiccf/cirrove
```

**Step 11, installation on a clean machine of each family.**

| | install | session | reboot | removal |
| --- | --- | --- | --- | --- |
| Fedora 44, SELinux Enforcing | ok, dependencies pulled in by the packages | tray on the bus, Files extension loaded, no denials naming cirrove | *not judged* — see below | clean, state directory kept |
| Ubuntu 24.04 | ok | tray on the bus as `io.github.Dandiccf.Cirrove-attention` | tray back from the packaged autostart, pid 1723 | purge clean, state kept |
| Arch | ok | tray on the bus | tray back, pid 569 | `pacman -Rns` clean, state kept |

The Fedora reboot is *not judged* rather than passed, and that distinction is
new. The check used to report the reboot rather than assert it — every probe
ended in `|| true` — so a tray that never came back printed a line and the run
still finished saying done, while the acceptance row claimed the check failed on
exactly that. On this run `graphical-session.target` was inactive and **no**
`app-*@autostart.service` unit existed at all, so nothing autostarted, ours
included: the VM's session, not the package. The step now tells those two cases
apart, which is why Ubuntu and Arch above are assertions and Fedora is a
skip with its reason.

**Step 12, reproducibility: no, and here is what differed.** The Arch package
was built a second time from the tag on the development machine and compared
against CI's file by file.

- Same compiler both sides: rustc 1.98.1 (48a229cea).
- **Every data file is identical** — 3 of 5 in `cirrove`, 13 of 16 in
  `cirrove-desktop`: the unit, the desktop entries, the icons, the metainfo,
  the catalogues, the licence.
- The four binaries differ, and they embed the build path: CI builds as the
  user `builder` and carries `/home/builder/.cargo/registry/...`, the local
  build carries `/home/dandiccf/.cargo/registry/...`.
- `.PKGINFO` differs in `builddate`, which is expected, and in `size`:
  41,931,347 against 41,357,203. The two sides also disagree about makepkg's
  `debug` option — CI's container splits a `-debug` package and the local build
  did not — which is the likelier source of half a megabyte than path strings
  are.

So the packages are not bit-identical, and the causes are the embedded
`CARGO_HOME` path and a differing makepkg option rather than anything
non-deterministic in the build itself. What would close it is
`--remap-path-prefix` over the registry and the cargo target, and pinning the
same makepkg options on both sides. Recorded as a known limit of 0.1.0 rather
than claimed: **a lockfile is not reproducibility, and neither is a matching
compiler version.**

## A second provider through the same engine, 2026-09-19

The read-only Google Drive implementation and exact acceptance boundary are in
[Google Drive](google-drive.md#validation-and-boundary-findings-2026-09-19).
Synthetic HTTP scenarios exercise both real adapters in the same metadata store
and content cache with deliberately identical IDs and version tags. The Google
kernel scenario reads duplicate filenames, rejects a write open and remounts
cached bytes offline with stable inodes. No Google credentials or cloud mutations
participated. This is proof of shared plumbing under those scenarios, not real
Google-service reliability or completion of shared-drive/document-export scope.

The adapter also implements the shared bounded read-session path. Its synthetic
transport test streams a window and checks the Google version again after the
last byte; the unchanged arm succeeds and the changed arm returns
`VersionChanged`, leaving publication to the cache only on success.

A separate synthetic create transport pre-generates and persists the destination
ID before mutation, validates resumable offsets and receipts, rejects foreign
session URLs, follows Google's non-throttle `4xx` restart rule and hashes the
exact remote object during reconciliation. Negative controls show that the worker
test fails without pre-session persistence, the restart test fails with the old
narrow status mapping and the range test fails if a reply may advance beyond the
bytes submitted. An explicit disabled-account validator can now request
`drive.file`, create and persist an isolated folder identity through the shared
mutation worker, create a
multipart file and an empty file through the shared worker, then read each exact
identity back and compare SHA-256. It now also persists an exact plan for the
multipart file, applies a metadata rename with the current strong HTTP ETag and
reuses that stale value for a second rename. It repeats the sequence with two
small content payloads and reads the winner back by exact ID and SHA-256. It then
does the same with aligned 8 MiB-plus resumable payloads. Three synthetic arms
for each metadata and small-content path distinguish a 412 rejection, an ignored
stale header and a metadata response without a strong ETag; the last arms perform
no PATCH. Four resumable arms cover rejection when the session starts, rejection
when its final range commits, an accepted stale replacement and no session when
there is no strong ETag. Five adapter cases then exercise `UploadIntent::Replace`
through the durable-worker contract: target preparation before mutation,
conditional session creation, pre-session conflict, finalization conflict and
exact-hash reconciliation after a lost success, while invalid preconditions and
empty replacements issue no network request. The live validator follows its
capability probes with one worker replacement and a stale worker conflict.
It then creates an exact-ID destination folder through the same mutation worker
and routes a rename and move through it before requiring a stale relocation to
conflict. It also creates an exact-ID archive folder, snapshots the nested
folder with a strong HTTP ETag, moves that nonempty folder into the archive,
checks the created child by exact identity and requires reuse of the stale folder
snapshot to conflict. The validator-only adapter scans its private destination for a
case-folded collision but does not claim Google's missing atomic collision rule.
Session URLs and ETags do not enter the evidence log.
The generic mutation worker stores a provider-prepared item identity before the
first mutation. A synthetic restart test removes the worker, reopens the journal
and reconciles the exact prepared folder without generating a second identity.
Removing only that journal write made the test fail because the durable record
contained no prepared item; restoration passed.
The resulting complete `scripts/check.sh` passed with 662 Rust test executions,
all kernel mount groups, script tests, the acceptance ledger and docs. No Google
write grant or live mutation participated.
The validator has not been run, so no
Google write scope or mutation participated in the evidence recorded here; the
writable namespace and replacement rules remain open.

Each successful metadata and small-content precondition test was also run once
with only its `If-Match` header removed. Exactly one test executed in each run
and failed at the synthetic server's required-header assertion. Restoring the
header made each exact test pass. Removing only `If-Match` from the resumable
session initializer likewise made its exact success test fail at the server's
required-header assertion; restoring it passed. Removing `If-Match` from the
shared-worker session initializer made its exact replacement test fail at the
same boundary and restoration passed. Removing `If-Match` from the exact
validation-move PATCH likewise made its single positive test fail at the server's
required-header assertion; restoration passed. Six mutation-adapter cases also
cover a changed source before destination lookup, an occupied destination,
exact-ID applied and uncommitted reconciliation, and a weak ETag rejected before
network access. These controls show that the tests depend on the outgoing
preconditions rather than scripted status alone.

Three additional validation-adapter cases exercise recoverable file removal:
the exact item is patched to `trashed=true` with its strong ETag, reconciliation
accepts the exact trashed identity, and a 404 remains indeterminate. Removing
only the trash PATCH's `If-Match` header made its single positive test fail at
the server assertion; restoration passed. The live validator does not invoke
this path, so no delete or trash operation is authorized or recorded here.

Four further synthetic cases exercise folder namespace operations through the
same adapter: exact-ID conditional relocation, refusal to trash a folder whose
child listing is nonempty, conditional trash after an empty listing and
reconciliation of the exact trashed folder. The relocate and empty-folder tests
each failed when only the outgoing `If-Match` was removed. The nonempty case
failed when only the child scan was bypassed. Restoration passed all three
controls. This does not establish atomic `rmdir`: a child can appear after the
listing and before Google's PATCH. The live validator does not invoke folder
trash, and no cloud mutation participated. The complete `scripts/check.sh`
passed with 666 Rust test executions, all kernel mount groups, script tests, the
acceptance ledger and docs.

The not-yet-run live validator now also obtains an exact strong-ETag snapshot of
its run-owned nonempty folder before relocating it through the shared worker. A
new synthetic HTTP case failed when only that response ETag was removed and
passed after restoration. The complete `scripts/check.sh` then passed with 667
Rust test executions, all kernel mount groups, script tests, the acceptance
ledger and docs. No Google mutation participated.

Two additional synthetic cases cover namespace recovery and the destructive
edge: a moved folder reconciles by exact identity after a lost response, and a
child present only on the second listing page still blocks folder trash.
Removing folder decoding made the first exact case fail; making the guard ignore
page two made the second exact case attempt PATCH and fail. Restoration passed
both controls. The complete `scripts/check.sh` then passed with 669 Rust test
executions, all kernel mount groups, script tests, the acceptance ledger and
docs. No Google mutation participated.

The first authorized live write-validation attempt created its pre-generated
folder identity, then found no strong HTTP ETag on either the POST response or
the exact-ID reconciliation GET. The mutation worker retained `VerifyRequired`
and the command stopped at its 180-second deadline after seven bounded attempts;
no file upload or later mutation began. The run-owned folder and private journal
were retained. Creation is already idempotent through the persisted provider ID,
so the candidate correction lets a create-folder receipt omit a future-edit
ETag while keeping strong ETags mandatory for relocation and removal. A fixture
matching the two live no-ETag responses fails under the old rule and passes with
the correction. The next live run was registered before starting it in
`docs/benchmarks/google-drive-write-validation.json`. The complete
`scripts/check.sh` passed with 669 Rust test executions, all kernel mount groups,
script tests, the acceptance ledger and docs.

The registered rerun confirmed the folder receipt correction and reached
`Applied`. Its 8,388,621-byte resumable file was also present at the exact
prepared ID with the requested name, parent, size and SHA-256, but Google had
classified the repeated `0x47` payload as `video/mp2t`. The session initializer
declared `application/octet-stream`; each content PUT lacked its own
`Content-Type`. The adapter refused the mismatched receipt, retained the local
bytes in `VerifyRequired` through eight bounded attempts and stopped at 300
seconds before the empty file or any later mutation. Adding the media type to
every nonempty session PUT makes the exact create test pass; removing only that
header makes it fail at the synthetic server. The run-owned cloud and local
artifacts remain. The third run is registered before execution in
`docs/benchmarks/google-drive-write-validation.json`. The complete
`scripts/check.sh` passed with 669 Rust test executions, all kernel mount groups,
script tests, the acceptance ledger and docs.

The focused OAuth test was also run with `drive.file` removed from the requested
write scopes and failed because the grant no longer satisfied `ReadWrite`;
restoring the scope passed. The prepared-folder test was run with the create body
using a different ID and failed on the exact JSON request before the response
could be accepted; restoring the generated ID passed. These negative controls
exercise the two new safety boundaries rather than only their success paths.

A subsequent [first real-account connection](google-drive.md#first-real-account-connection-2026-09-19)
completed after correcting the callback's Microsoft-only host check. The new
regression was shown to fail without the fix. The account presented 1,350 entries
on a read-only mount and served three small files and a browser link. A later
GET-only validator matched three non-link files (925 bytes) between direct adapter
reads and the mount. Its only shortcut target returned not found directly from
Google, so the remaining `ENOENT` is a dangling target rather than an unexplained
index omission. Comparison with a separate Google client, long sessions and live
offline/restart acceptance remain open.
