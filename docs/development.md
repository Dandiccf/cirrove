# Development

## Branches and installed builds

Develop coherent changes on a branch based on `origin/main`. Merge a reviewed
increment after its required checks pass; the six product milestones are release
acceptance gates, not a requirement to keep all work off `main` until 1.0.
Record remaining capability and validation gaps in the milestone document.

A GitHub merge or local build does not replace an installed daemon. Installation
and service restart are a separate step. Keep the running build and the tested
source revision in local development records, especially during long observations.

## The two ways to have Cirrove installed

A machine that follows this tree wants a **developer install**; a machine
checking what a release delivers wants the **packages**. Never both: a file in
the home shadows the packaged file of the same name, so Files loads two copies
of the extension and shows every badge and menu item twice, and a home icon
hides the packaged one so the panel keeps drawing a build that is no longer
installed.

```sh
scripts/install-developer.sh            # build and install into ~, no root
scripts/install-developer.sh --no-build # install what is already in target/release
scripts/switch-to-package.sh            # after pacman -U, move off the developer install
```

In a separate worktree, set `CARGO_TARGET_DIR` to that worktree's own build
directory when running `install-developer.sh` (including `--no-build`). The
installer uses the same directory for Cargo binaries and optional Dolphin
plugins, rather than picking up artifacts from another checkout.

`install-developer.sh` puts the binaries in `~/.local/bin`, the unit in
`~/.config/systemd/user`, the tray's autostart entry in `~/.config/autostart`,
and the icons, desktop entry, metainfo and Files extension under
`~/.local/share`. When KF6 development files are installed it also builds the
Dolphin plugins under `~/.local/lib/qt6/plugins` and writes a user environment
entry so Qt finds them after the next login. It then restarts the service and
the tray, so the build you
just made is the one running -- the point of the developer install is that a new
version needs no password and no step from the person using the machine.

It refuses to run while the Cirrove packages are installed and says how to
remove them. `switch-to-package.sh` is its inverse and removes everything it
wrote. `scripts/test-install-scripts.py` holds the two to each other, so a new
file added to one without the other fails in CI rather than on a desktop.

Neither script touches `~/.local/state/cirrove`. Accounts, credentials, the
index, the cache and bytes that have not reached the cloud stay where they are
through any number of installs in either direction.

Both scripts refresh the user icon cache even when the hicolor overlay has no
`index.theme`. Switching to packages also repairs a stale cache left by an
earlier cleanup, so deleted developer icons cannot hide the packaged badges.
Files is refreshed with the system Python on PATH to avoid a version manager
interfering with its embedded Python extension loader.

Check the install rather than assuming it:

```sh
cirrove status | head -20         # the account: ready, mounted, how many items
systemctl --user show cirroved.service -p FragmentPath -p ExecStart -p ActiveState
busctl --user get-property io.github.Dandiccf.Cirrove.Tray \
  /StatusNotifierItem org.kde.StatusNotifierItem IconName
find ~/.local/share/nautilus-python /usr/share/nautilus-python -name 'cirrove*.py'
```

The last one must print exactly one path, and nothing Cirrove may remain under
`/usr`. Two extensions is the failure that is easiest to cause and hardest to
recognise, because the symptom is every badge, menu item and properties section
appearing twice rather than anything failing.

Two traps worth knowing on a machine with a version manager. If `python3` on
your PATH is not the distribution's, it will not have PyGObject, and Files
launched from that shell fails with `No module named 'gi'` and silently loads no
extension -- nautilus-python's embedded interpreter takes its prefix from the
`python3` it finds on PATH. Use `/usr/bin/python3` for anything importing `gi`.
And a panel generally reads its icon theme once at startup, so an icon whose
file changed under an unchanged name needs a shell reload before anyone sees it.

## Local checks

```sh
scripts/check.sh          # all of the below, in one command
scripts/check.sh --fast   # without the workspace test run
```

Run it before committing. The list below is what it does, and running it by hand
goes wrong the same way every time: format, make one more edit, commit, and find
out from CI twenty minutes later. The script formats rather than only checking,
because a formatting difference is never a decision, and then checks, so a file
that could not be formatted still fails locally.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
python3 scripts/smoke.py
cargo doc --workspace --no-deps --locked
```

The smoke test creates a temporary private directory, runs the compiled CLI/daemon,
checks status, exclusive daemon ownership, recovery after SIGKILL and SIGTERM
cleanup, then removes only its own temporary data.
HTTP tests use loopback fixtures with fake tokens. They never authenticate to Microsoft.
The workspace includes the GTK desktop; see [Desktop preview](desktop.md) for its
system dependencies, isolated fixtures and native-window test. CI also validates
the desktop entry and runs the window test under Xvfb. This is X11 display coverage,
not native Wayland or a full GNOME/Plasma session; those release gates are in the
[product milestone plan](product-milestones.md#5-polished-desktop-experience).

A plain root `cargo build --locked` selects the non-GTK default members, including
the CLI and daemon. Use `cargo build -p cirrove-desktop --locked` for the desktop.
Keep `--workspace` in the full contributor checks above so the desktop is tested
too. Default selection changes the no-flag commands, not explicit `--workspace`.

## Long-session observation

After connecting a real account and starting its service, record local health with:

```sh
python3 scripts/observe-service.py \
  --cli "$HOME/.local/bin/cirrove" \
  --output .local-state/service-observation.jsonl
```

The default run lasts 24 hours and samples status once per minute. It creates a
private mode-0600 log and refuses to overwrite an existing file. It records only
aggregate mount/feed states; names, account identifiers, paths, provider messages
and credentials are omitted. Keep even this reduced log private unless its owner
explicitly approves publishing it. The script performs no cloud reads or mutations.

A completed observation is evidence of sampled availability, not proof of all
recovery behavior. Controlled outage/restart tests, real token refresh and file
integrity checks are separate gates. An interrupted observer records an incomplete
run. Its synthetic output/privacy checks run with
`python3 scripts/test-observe-service.py`.

## Controlled Microsoft Graph metadata check

Prefer the [browser sign-in flow](onedrive-setup.md). The older metadata-only
bootstrap below remains available for adapter development. Obtain a short-lived Graph access token
through your own approved developer application. Use the least delegated permission
needed for the selected drive (Graph documents Files.Read for the user's own drive;
additional libraries may require wider permissions and tenant consent). Store it in
a private regular file without pasting it into command arguments, Git or issue logs.
Never extract another application's credentials as an automatic setup step.

```sh
cargo run --locked --bin cirrove -- index-onedrive \
  --account personal-test \
  --drive YOUR_DRIVE_ID \
  --token-file /absolute/private/path/access.token \
  --state-dir /absolute/private/path/cirrove-test
```

The token file must be owned by the current user, mode 0600 or stricter and no larger
than 64 KiB. The state directory must be owned by the current user and mode 0700.
The account flag is a local namespace label; **this bootstrap does not verify the
signed-in account identity**. Use a new label/state directory when changing identities.
The selected drive is not discovered automatically. The command indexes metadata
only; it does not read file content or issue write requests. Tokens do not refresh.

Repeated calls use the stored delta cursor. Interrupted pagination resumes. A 410
error returns CursorExpired; use `--reset` to stage a replacement baseline while
keeping existing visible metadata until completion. There is no automatic retry
scheduler: wait for the stated cooldown before retrying a throttled request.

## Optional user-service installation (after development testing)

The repository does not install or enable anything automatically. On Arch the
packages are the better route -- `scripts/build-arch-package.sh`, then
`pacman -U`, see [Distribution](distribution.md#arch) -- and the two must not be
mixed: the user-local files below shadow a package's. What follows is the
package-free install.

```sh
cargo build --release --locked
install -Dm755 target/release/cirrove ~/.local/bin/cirrove
install -Dm755 target/release/cirroved ~/.local/bin/cirroved
install -Dm644 packaging/systemd/cirroved.service ~/.config/systemd/user/cirroved.service
systemctl --user daemon-reload
systemctl --user enable --now cirroved.service
cirrove status
```

This starts the account service, mounts enabled configured drives and initiates
read-only metadata requests. An unlocked desktop keyring is needed for credentials.
See the unit for runtime/state paths and restart policy.

The systemd unit deliberately permits the installed `fusermount3` helper to
perform its privilege transition. Enabling `NoNewPrivileges` would break mounts
on typical desktops. The filesystem remains restricted to the owning user.

To uninstall, stop and disable `cirroved.service`, remove the two installed binaries
and the installed unit, then run `systemctl --user daemon-reload`. Local metadata
under `~/.local/state/cirrove` can be archived or removed separately. Delete only Cirrove-labelled credentials from your desktop keyring to remove saved
sign-in grants, or revoke the application consent in Microsoft account settings.
Do not delete data through a mounted cloud path. This preview makes no cloud
mutations during uninstall.

## Filesystem validation

The default workspace suite also exercises the local upload journal, including
actual child-process termination at durable save/attempt/acknowledgement boundaries.
Run just that component with `cargo test -p cirrove-service --test upload_journal`.
These fixtures use only synthetic local data and do not require a cloud account.
The journal has a separate Graph upload worker and an experimental local writable
FUSE API; ordinary mounts remain read-only. Working-copy and generation tests run
with `cargo test -p cirrove-service --test working_files --test transfers`.
The kernel suite includes synthetic writable save and process-crash checks.

Kernel mount tests also need `/sys/fs/fuse/connections` mounted as `fusectl`, with
per-connection control access for the mount owner. Normal systemd desktops usually
mount this when FUSE is loaded; restricted containers need to provide it explicitly.
The service does not mount or reconfigure this system filesystem automatically.

The default suite skips tests needing kernel FUSE access. Run these explicitly in
a Linux session with `/dev/fuse` and `fusermount3`:

```sh
cargo test -p cirrove-service --test read_only --locked real_ -- --ignored --nocapture --test-threads=1
cargo test -p cirrove-service --lib --locked content::windows::tests::graph::kernel::real_ -- --ignored --nocapture --test-threads=1
cargo test -p cirrove-service --test writable_session --locked real_ -- --ignored --nocapture
cargo test -p cirrove-service --test read_only --locked synthetic_latency_report -- --ignored --nocapture
```

All mounts and files in these checks are synthetic and live in temporary
directories. No cloud credentials are loaded. The benchmark prints one JSON line
with cold/warm/listing percentiles and process peak RSS; its simulated provider
delay is not a measurement of Microsoft or internet performance.

The read-only kernel suite runs independent fixtures sequentially in CI because it
includes bounded latency and application-memory assertions. Concurrency within a
fixture remains enabled, including 96 simultaneous thumbnail reads and independent
account/mount checks. File opening has a separate bounded setup phase before the
thumbnail read-burst deadline; cached-directory latency retains its own assertion.

The interrupted-client fixture needs Python 3 and actual kernel FUSE access:

```sh
cargo test -p cirrove-service --lib --locked filesystem::capacity::real_interrupted_clients_release_namespace_references_and_snapshots -- --exact --ignored --nocapture --test-threads=1
```

Its one test exercises both cold LOOKUP and OPENDIR. A provider-page barrier proves
the request is in flight before SIGKILL is sent only to the synthetic client. Normal
server completion, reference/snapshot cleanup and an offline metadata revisit must
then succeed. This does not inject failure of the reply write itself.

## Namespace capacity baseline

When working in multiple Git worktrees, keep a separate Cargo target directory
for each checkout (the default local `target/` is suitable). A shared
`CARGO_TARGET_DIR` can reuse an incremental test executable from another checkout;
a successful command reporting zero selected tests does not validate new work.
Check the test names and nonzero expected counts before accepting a result.

To measure direct cached name lookups through the actual kernel mount, without
first listing the directory:

```sh
cargo test -p cirrove-service --lib --locked --release --no-run
CIRROVE_NAME_LOOKUP_FILES=500000 timeout 90s \
  cargo test -p cirrove-service --lib --locked --release \
  real_indexed_name_lookup -- --ignored --nocapture --test-threads=1
```

The default CI fixture uses 50,000 files; the explicit command uses 500,000.
It checks 16 different filenames spanning the directory and one missing name,
without directory snapshots, content reads or provider metadata calls. The
combined stat operations must finish within 500 ms; reported RSS/PSS samples
surround that phase and exclude initial indexing. This does not measure a full
directory listing, file content, desktop thumbnail activity or long-session churn.
The [recorded 500k-file lookup run](benchmarks/indexed-name-lookups.json) includes
source hashes, process memory samples and the exact measured scope.

To isolate the metadata Store's read allocations, run the 500,000-entry
single-directory fixture in release mode. Each variant needs its own process:

```sh
cargo test -p cirrove-store --lib --locked --release --no-run
for snapshot in 0 1; do
  for mode in stream collect; do
    CIRROVE_DIRECTORY_SNAPSHOT="$snapshot" CIRROVE_DIRECTORY_READ_MODE="$mode" \
      timeout 240s cargo test -p cirrove-store --lib --locked --release \
      large_directory_read_memory -- --ignored --nocapture --test-threads=1
  done
done
```

This Linux fixture creates metadata in bounded pages and exercises both the delta
index (`snapshot=0`) and persisted foreground-snapshot representation (`snapshot=1`).
It reports read time, RSS/PSS, process high-water mark and database size. The stream
variant asserts under 64 MiB of extra RSS/high-water growth during the read; the
collect variant deliberately retains the returned nodes to expose the remaining
compatibility API cost. Snapshot fixtures are prepared in SQL to avoid contaminating
the read baseline with a full-directory input vector. The fixture does not exercise
FUSE, foreground network publication or full pipeline memory, and needs temporary
disk space for two copies of the metadata plus indexes and WAL.

Run the explicit synthetic 500,000-file benchmark on a machine with several GiB of
free memory and disk space, with the same FUSE prerequisites as the kernel suite:

```sh
cargo test -p cirrove-service --lib --locked --release --no-run
for per_directory in 1000 500000; do
  CIRROVE_NAMESPACE_PER_DIRECTORY="$per_directory" timeout 600s \
    cargo test -p cirrove-service --lib --locked --release \
    namespace_capacity_baseline -- --ignored --nocapture --test-threads=1
done
```

For a smaller pilot, prefix the command with `CIRROVE_NAMESPACE_FILES=10000`.
The fixture creates 500 directories of 1,000 files by default; the second variant
puts all 500,000 files in one directory. For a smaller pilot, the requested
per-directory count must not exceed `CIRROVE_NAMESPACE_FILES`. It generates
metadata in pages, and indexes it through the normal SQLite refresh path. It
traverses the actual temporary mount three times, changing every file's revision
between passes. Each post-pass sample waits for directory handles to close and
prints retained views, map capacity, RSS/PSS, peak RSS and logical snapshot bytes.
The first-entry sample measures snapshot construction with a directory held open;
closed samples assert that its temporary storage reservations returned to zero.
It refuses unexpected
content or foreground metadata requests; it reads no real account or keyring.
Each immediate `closed_after_revision_*` sample is followed by an
`after_invalidation_revision_*` sample after normal kernel invalidation and
reference-aware reclamation leave only the root. Kernel references are not
fabricated or discarded to reach that count. Record both phases: logical view
retirement alone does not establish a process-memory plateau. The checked-in
[parent-lifetime record](benchmarks/namespace-parent-lifetime.json) uses `--release`;
select the same build profile when comparing timings and memory.
The [snapshot-page record](benchmarks/directory-snapshot-pages.json) uses separate
release processes for both directory layouts and records first-entry latency,
logical temporary storage and the remaining process-memory slope.

The test's successful exit means its measurement completed correctly, **not** that
the memory release gate passed. It provides a comparison for namespace lifetime changes.
It does not combine the large-library run with alias/depth, held-mapping or 24-hour
cases in [the namespace gate](adr/0005-namespace-memory.md). Run it explicitly rather
than adding a multi-GiB benchmark to every default CI test run.

CI runs the smaller actual-kernel regression with:

```sh
cargo test -p cirrove-service --lib --locked real_directory_listing_releases_unlooked_up_projections -- --ignored --nocapture --test-threads=1
```

It enumerates 3,000 files, checks that plain listings did not retain thousands of
views, and verifies that an open old file and a newly opened revision keep separate
inodes while further directory listings occur.

### Cold foreground directory publication

Use a dedicated worktree target directory for these synthetic fixtures:

```sh
cargo test -p cirrove-store --test directory_publication --locked
cargo test -p cirrove-store --lib --locked observations::directory_publication::tests::
cargo test -p cirrove-service --lib --locked abandoned_cold_fetch
cargo test -p cirrove-service --lib --locked real_cold_directory_pages_publish -- --ignored --nocapture --test-threads=1
CIRROVE_COLD_DIRECTORY_FILES=500000 cargo test -p cirrove-service --lib --release --locked real_cold_directory_pages_publish -- --ignored --nocapture --test-threads=1
cargo test -p cirrove-store --release --locked directory_publication_capacity -- --ignored --nocapture --test-threads=1
```

The kernel fixture starts with the root route cached and no completed delta index
or cached listing for its large child directory. Its provider generates 1,000 nodes
per page. It verifies cold enumeration, snapshot release, offline revisit and
remount without additional provider requests or content reads. Default size is
10,000 files for CI; the explicit release run uses 500,000. Run memory benchmarks
in separate processes so previous tests do not contaminate the process high-water
mark. The Store-only benchmark separately publishes 500,000 nodes, confirms the
same listing unchanged, then publishes changed metadata. It reports TEMP database
pages separately from process RSS; neither includes a total physical-memory claim.

The production limits include two builders per account and 512 MiB per TEMP
database, covering staged rows, comparison tables and indexes. Journal/transient
files, the persistent metadata database/WAL and kernel page cache are additional.
These are temporary-filesystem allocations; a host that places temporary files
on tmpfs consumes host memory outside the process RSS measurement. No real-provider
reliability, instant first-entry latency or 24-hour memory plateau is established.
See [recorded measurements](benchmarks/directory-publication.json).

## Read-transport observations

`cirrove inspect-onedrive-read --label ACCOUNT --item ITEM_ID` checks the HTTP
validators of one selected file without mounting or changing cloud content. Use
`--drive DRIVE_ID` for a linked collection and `--state-dir PATH` for a separately
configured development account. The small samples remain in memory; stdout is
sanitized JSON. The account credential broker may refresh its token as usual.
The 60-second probe deadline and content request budget bound the operation.
An initial CLI node lookup precedes that deadline and has the normal metadata
request deadline. See [read-session efficiency](adr/0004-read-session-efficiency.md)
for report semantics, observed behavior and the remaining acceptance boundary.

## Experimental shared read-session validation

```sh
cirrove validate-onedrive-read-session --label ACCOUNT --item ITEM_ID \
  --state-dir /absolute/path/to/separate-development-state
# Add --drive DRIVE_ID for a specifically selected linked collection.
```

This explicit GET-only command reads five samples of at most 256 KiB via a shared
experimental session, then compares each with an independent conservative read.
It prints comparison results, phase times and cumulative adapter request/byte
counters. Subtract adjacent snapshots to obtain phase cost; the initial node lookup
precedes `before`. Authentication and automatic redirects are not counted. No file
contents, URLs, tokens or raw validators are printed. It uses the selected account's
credential broker, which may refresh credentials normally. Use the separate
development identity during live-daemon testing to avoid competing token brokers.
No mount, cloud write or installed-service change is performed.

This does not enable the fast path in ordinary accounts. Synthetic 1 GiB request
counts and the initial live samples are recorded in
[ADR 0004](adr/0004-read-session-efficiency.md). The bounded sequential-window
fallback now has an actual-adapter/shared-cache 1 GiB fixture with JSON request,
staging, timing and sampled-RSS evidence. The CLI above exercises exact ranges,
not windows; use the fixture command documented in the ADR for window checks.
The wider correctness/provider/desktop performance gates remain open.

The [mounted application workload](adr/0004-read-session-efficiency.md#mounted-application-workload-and-measured-tradeoffs)
runs in a separate release CI job. It compares the original, strong-session and
conservative-window paths through actual FUSE and a separate Python reader process.
The strong-session variant now uses conditional windows too; the earlier per-range
results remain in the baseline artifact. Both window paths are exercised
with zero and 20 ms imposed response latency. Use the ADR's explicit commands for
this fixture; it is ignored in the normal suite and does not contact a cloud account.

### Targeted metadata invalidation

```sh
cargo test -p cirrove-store --lib --locked metadata_changes
cargo test -p cirrove-service --lib --locked residency
cargo test -p cirrove-service --lib --locked real_targeted_ -- --ignored --nocapture --test-threads=1
CIRROVE_INVALIDATION_FILES=500000 cargo test -p cirrove-service --lib --release --locked real_targeted_invalidations_preserve -- --ignored --nocapture --test-threads=1
```

The kernel fixture indexes generated metadata, resolves 3,000 files, holds an old
file descriptor, and changes one file. It expects only that file and its parent
attributes to be notified, retaining unrelated cached views. A 100-file delta burst
then runs alongside 16 cached metadata requests with the existing 500 ms navigation
bound. A separate alias fixture checks both target updates and source-link rename,
plus replacement-baseline scope invalidation. Full recovery still retires unused
views through real kernel FORGET, never manufactured reference counts.

Schema 6 adds only the metadata revision covering index; migration and index
validation commit atomically with the version. Earlier binaries cannot reopen
schema 6. Keep a compatible metadata backup for deployment rollback. These fixtures
use isolated state and do not upgrade an installed account.

### Shared projection payloads

The representation benchmark uses the real projection, reverse index and residency
code in one process, without a kernel mount, SQLite or provider calls. It retains
three 12-level routes (ordinary plus two shortcut aliases), takes 32 extra view
clones, then releases references and checks retirement to the root. Run each size
in a fresh release process; process RSS after retirement includes allocator retention.

```sh
cargo test -p cirrove-service --lib --release --locked shared_projection_payload_baseline -- --ignored --nocapture --test-threads=1
CIRROVE_PROJECTION_FILES=500000 cargo test -p cirrove-service --lib --release --locked shared_projection_payload_baseline -- --ignored --nocapture --test-threads=1
```

[Raw results](benchmarks/shared-projection-payloads.json) identify the baseline source
and fixture hash. This is separate from the actual-kernel namespace/invalidation
fixtures above and cannot establish their large-library or long-session gates.

The current resident representation also uses an ordered map, uniquely owned
identity-index strings and a boxed optional link descriptor. Exactly equal live
alias payloads can share the existing node allocation. The representation fixture
and its meaning remain the same; current output additionally reports Node's inline
size, while map-capacity diagnostics elsewhere report null for the ordered map.
[The compact-representation comparison](benchmarks/compact-resident-metadata.json)
records separate release processes and both memory and population-time results.

### Combined namespace traversal and churn

`real_combined_namespace_churn` mounts generated metadata with 12-level paths and
two distinct aliases of a shared tree. The indexed file count is split between
primary and shared collections; both aliases are traversed, so the projected count
is 1.5 times the indexed count. Each of three full passes stats every projected
file through a bounded application queue (128 entries, eight workers by default).
It keeps 24 old file descriptors and three directory snapshots across version changes
and a rename beyond the initial directory buffer, checks their old state, then
verifies inode-preserving offline revisit and remount. No provider calls are allowed.

```sh
# Small correctness fixture, also included in the kernel CI suite.
cargo test -p cirrove-service --lib --release --locked filesystem::capacity::real_combined_namespace_churn -- --exact --ignored --nocapture --test-threads=1
# Full many-directory workload; this stats 750,000 projected files per pass.
CIRROVE_CHURN_FILES=500000 cargo test -p cirrove-service --lib --release --locked filesystem::capacity::real_combined_namespace_churn -- --exact --ignored --nocapture --test-threads=1
# The same library with one large directory per collection.
CIRROVE_CHURN_FILES=500000 CIRROVE_CHURN_PER_DIRECTORY=250000 cargo test -p cirrove-service --lib --release --locked filesystem::capacity::real_combined_namespace_churn -- --exact --ignored --nocapture --test-threads=1
# Sustained active-set churn after the initial three full passes.
CIRROVE_CHURN_FILES=500000 CIRROVE_CHURN_SECONDS=86400 cargo test -p cirrove-service --lib --release --locked filesystem::capacity::real_combined_namespace_churn -- --exact --ignored --nocapture --test-threads=1
```

## Assessing coverage in this repository

Counting test names, or grepping for a function's name in `tests/`, systematically
undercounts coverage here and has misdirected work three times in one day.

Two conventions cause it. Tests are named after the scenario they exercise rather
than the code they reach, so `getxattr` and `listxattr` are asserted inside a test
called `real_fuse_reads_shortcuts_seek_readonly_restart_and_ejection`. And most
modules under `filesystem/` are reached through an actual mount rather than called
directly, so `writeback/replacement.rs` has no in-module tests and no mention of
`replace` outside its own file, while three kernel fixtures drive it end to end.

A survey that counted names reported five FUSE handlers as untested; two were
covered. Another reported `writeback/{ancestry,replacement,unlinked}.rs` as having
no coverage; all three are exercised, by `tests/namespace_ancestry.rs`,
`tests/unlinked_files.rs` and the `real_replacement_*` fixtures respectively.
Acting on either would have produced duplicate tests for guarded behaviour.

Ask instead what a test *does*. Search for the operation a user would perform --
`remove_file`, `set_len`, `sync_all`, a rename through the mount -- and read the
assertions. `docs/acceptance-ledger.json` records the result of doing that for
each accepted criterion in `asserted_by`. Record the trial and its limits
in `evidence`. Read the assertions before crediting a test.

After editing the checklist run `python3 scripts/acceptance-ledger.py --sync`.
It updates the headline count and carries evidence across line changes by
matching the complete criterion text. Duplicate criteria prevent a safe
match. Resolve them before syncing. For changed wording, migrate the
corresponding evidence explicitly. Review the progress table and scope
decisions separately, then run `python3 scripts/acceptance-ledger.py --blockers`.

Those fixtures report process RSS and PSS, which cannot separate live application
data from memory the process has freed and glibc has not returned. The namespace
memory gate turns on that distinction, so attribute it with
[`scripts/heap-probe.c`](../scripts/heap-probe.c), a diagnostic `LD_PRELOAD`
interposer that appends a `mallinfo2` sample for each marker the fixture prints.
It is never loaded by the service or by CI.

```sh
gcc -O2 -fPIC -shared -o .local-state/heap-probe.so scripts/heap-probe.c -ldl
mkdir -p .local-state/heap-tmp   # must not be tmpfs; check with findmnt --target
TMPDIR=$PWD/.local-state/heap-tmp SQLITE_TMPDIR=$PWD/.local-state/heap-tmp \
LD_PRELOAD=$PWD/.local-state/heap-probe.so \
CIRROVE_HEAP_PROBE_LOG=$PWD/.local-state/heap.jsonl \
CIRROVE_CHURN_FILES=500000 <frozen release test binary> --exact \
  filesystem::capacity::real_combined_namespace_churn --nocapture --ignored
```

Samples are emitted one per marker, in order, so join `heap.jsonl` to the
fixture's own `CIRROVE_COMBINED_CHURN` lines by line number. `allocated_arena_bytes`
is live application heap; `free_arena_bytes` is memory the allocator holds but has
not returned. A temporary directory on tmpfs would move bytes out of process RSS
without reducing host memory, so it must be disk-backed. See
[the attribution run](benchmarks/namespace-memory-attribution.json) for a worked
example and its conclusions.

The default is 4,000 indexed files in 2,000-file groups. `CIRROVE_CHURN_STAT_WORKERS`
accepts 1–16 workers. Each invocation owns a temporary state directory and mount;
its data is removed after successful shutdown. Run long measurements separately
from other mount/latency fixtures and retain the exact source, command, process
handle and complete output. The large traversal can take many minutes.

Sustained mode lasts the requested duration (up to 86,400 seconds) after the initial
traversals. It changes nine items per collection and stats the first group of each
route repeatedly, with up to 30 seconds between rounds. Normal targeted invalidation
participates; this phase does not force full sweeps after each round. The three full
passes and final cleanup explicitly request kernel invalidation to exercise FORGET.
New content versions retain persistent inode history, measured separately from live
views; this runner does not implement history collection.

Output distinguishes reference/index/candidate counts, map capacity, open handles,
snapshot logical bytes, process RSS/PSS and metadata database/WAL sizes and inode rows.
Counts are not shared-payload byte accounting, and map capacity is not an allocation
size. Samples are observations of concurrent state, not one atomic system snapshot.
`navigation_ms` includes the metadata commits, three warm stats and waiting for the
new version's inode; its unchanged limit is 500 ms. The fixture uses zero-length
files and does not exercise content reads or mappings. Small and short-duration
results in [the fixture record](benchmarks/namespace-churn-fixture.json) validate
the runner, not the full 500k/24-hour memory or real-provider acceptance gates.

### Content mappings during namespace churn

A separate variant adds two 8 KiB content files through three deep routes, including
both shared aliases. Six old/new read-only mappings outlive their original file
descriptors during each full stat traversal. The client compares all bytes before
and after traversal, checks version/alias inodes, and reopens current paths. A fresh
Engine remount reads disk-cached bytes with unchanged inodes and no additional
provider calls. The synthetic provider rejects stale requested versions.

```sh
cargo test -p cirrove-service --lib --release --locked filesystem::capacity::real_combined_namespace_churn_preserves_mapped_content -- --exact --ignored --nocapture --test-threads=1
```

The same `CIRROVE_CHURN_*` settings control size, topology and sustained duration.
Use the exact test name: a substring filter for the metadata fixture also matches
the content variant. Small CI coverage is recorded in the validation log; large,
sustained, real-provider and cache-eviction fault acceptance remain open.

### Directory output before snapshot completion

```sh
cargo test -p cirrove-service --lib --locked filesystem::directories::tests::
cargo test -p cirrove-service --lib --locked filesystem::capacity::real_directory_prefix_precedes_completion_and_close_cancels_building -- --exact --ignored --nocapture --test-threads=1
```

The kernel fixture seeds only the first 128 inode keys, then holds a SQLite writer
required by later batches. It requires a meaningful first entry within 500 ms while
that writer is still held. One case commits a rename and verifies the entire old
listing plus a fresh listing; the other closes during construction. Both require
complete snapshot reclamation and root-only namespace cleanup through the kernel.
This checks causality with 2,000 synthetic files; use the existing
`namespace_capacity_baseline` with `CIRROVE_NAMESPACE_FILES=500000` and
`CIRROVE_NAMESPACE_PER_DIRECTORY=500000` for separate first-entry/throughput
measurements. During construction, `directory_snapshot_entries` reports the
published prefix, and snapshot reservations also include buffered unpublished data.

## Schema versions and a running daemon

The metadata index carries a `user_version`, and `Store::open` migrates it
forward. A daemon built before that version then refuses its own index: its feeds
go offline reporting `local metadata operation failed` while the mount stays up,
which reads as a network fault rather than as a version mismatch.

At startup the current manager distinguishes an unsupported newer
index (`newer_metadata_schema`) from an unsupported newer upload journal
(`newer_journal_schema`). It leaves the affected account unmounted.
An older service can report only `account_start_failed` in this case.
Keep both databases intact and use a build supporting both formats.

Any tool that shares a state directory with a running service therefore has to
ask before it opens. `cirrove_store::schema_version` reads the version without
opening or migrating, and `cirrove_store::SCHEMA_VERSION` is what this build
writes. The `pin` and `unpin` commands check both and refuse rather than migrate
while `cirroved` holds the state.

This is written down because it happened: a `pin` invocation aimed at
demonstrating an error message was run without `--state-dir`, migrated a live
account's index on the way to failing, and left the installed daemon unable to
read it. That historical metadata-index incident involved only added empty tables;
it is not a general downgrade procedure. In particular, never lower a journal's
`user_version` to make an older writer accept new persisted semantics. The journal
schema policy below requires a compatible recovery reader instead.

Upgrading properly is: install the new binaries first, then restart the service,
then use the new commands.


### Explicit recovery-only startup on the iCloud development branch

`cirroved --recovery-only` enforces read-only mounts for the entire daemon run,
including account reloads, re-enabling and interrupted-sign-in healing. It keeps
the saved account's access grant, session and identity intact. The read provider
uses that saved grant; the effective filesystem policy permits reads and local
recovery only. No write factory, writable upload-journal migration or upload worker
starts, and pending ordinary metadata publications are not repaired on startup
or remount. Existing sealed-save and dirty-working export commands remain available.
Account status exposes `recovery_only: true` separately from `local_recovery`.

For development validation, use only an explicitly isolated state, private socket
and separate mount paths:

```sh
./target/debug/cirroved --recovery-only \
  --state-dir /absolute/path/to/isolated-state \
  --socket /absolute/path/to/private-socket
```

This mode still performs provider reads and normal metadata-index/cache work;
it does not promise zero network activity or an unchanged metadata database.
The restriction is temporary. Restarting without the flag resumes normal startup
according to the saved grants. Use the upgrade guidance below for installed
accounts. The
[registered controls](benchmarks/icloud-recovery-only-startup-2026-10-07.json)
distinguish synthetic journal-preservation evidence from installed acceptance.

<a id="ordinary-metadata-publication-journal-schema20-held-prerelease-policy"></a>
<a id="flat-numbers-source-journal-schema21-held-prerelease-policy"></a>

### Retained-state upgrades

Schema20 introduced a durable queue for publishing ordinary handoff metadata after
its typed acknowledgement. Schema21 adds explicit flat Numbers import and
replacement archive tags. Wrapped archive tags keep their existing wire format.
It retains the native backup-first state and native-working prerequisites
introduced by earlier schemas. The 0.2.0 regular release uses journal schema21
and metadata schema8. The 0.2.0 Canary packages used the same schema pair under a
held prerelease policy. Regular 0.2.0 allows upgrades with existing Cirrove
accounts, indexes and journals. Use isolated state, sockets and mounts when
testing a development build.

The current development build uses metadata schema 9 and journal
schema 21. Schema 9 preserves overlapping offline pins. Opening an
older index upgrades it in place. Keep a compatible metadata backup
before upgrading. A schema 8 daemon cannot reopen that index. Never
lower the version number manually. No upload journal migration is
required for the pin change. Package-switch preflight requires a
matching metadata version as well as a matching journal version.
The [isolated Business upgrade](benchmarks/microsoft-overlapping-pins-2026-12-25.md#results)
checked the 8 to 9 transition with a protected file in a linked library
and verified the package-switch refusal for an older target.

Fresh flat Numbers package uploads also use a version-2 encrypted provider
checkpoint containing a separately derived transport receipt. The journal remains
schema21; this checkpoint is not compatible with the earlier schema21 candidate.
Keep its matching binaries with isolated state rather than treating a shared
journal version as downgrade permission. Legacy flat version-1 package checkpoints
can be inspected but cannot allocate, send a body or register the raw source.
Already verified replacement handoff recovery retains its existing conditional
operations. Original pending source bytes remain available through read-only rescue
export; no cloud replay is needed to recover them locally.

Every writable journal opened by this build migrates, including ordinary-only
accounts with no native documents. Read-only metadata repair opens only an existing
schema20 or schema21 journal; it does not migrate it or claim uploads or mutations.
Read-only recovery retains schemas14 through21. The fence protects retained native
bytes, ordinary publication jobs and explicit source layouts from older code that
cannot interpret those semantics. Schema20 and older writers must refuse schema21
rather than ignore its tags or lower the version. A table being additive does not
make the writer downgrade safe.

The developer installer reads the source policy from
`packaging/developer-install-policy.json`. Before building and again before its
first installed-file copy, a read-only preflight inspects the exact user service,
its effective command, any live process and the shipped future unit template.
It checks the union of their state directories, using the service owner's passwd
home rather than the caller's `XDG_STATE_HOME`. Retained account, index and journal
markers are allowed under the released policy. A held source refuses retained
state and prebuilt `--no-build` installs. Unknown, ambiguous or changing routes
and unsafe symlink ancestry refuse installation.

A benchmark can declare a top-level `restart_embargo` object with `version: 1`,
`hostname`, numeric `uid`, `scope: "user"`, `unit: "cirroved.service"` and
`state: "active"` or `"closed"`. An active declaration matching this host, user
and service refuses installation; malformed declarations also refuse. Optional
`owner_pid` and timezone-bearing `owner_started_at` identify the owner and do not
expire an embargo. Historical status words alone are not such a declaration.
The second preflight catches changes declared while the build ran.

This is a bounded guard, not a measurement lease: it neither discovers every
legacy window nor excludes a concurrent launch after the final check. Continue
the manual measurement audit and prohibit concurrent measurement starts during
deployment. The package switch script also runs this helper before its first stop
or removal. Its separate mode inspects the user manager's authoritative unit search
path, current fragment and overrides, the exact supported packaged unit, and the
identity and bytes of the four packaged binaries. Additional unit candidates,
unit or service-wide drop-ins, unsupported routes and changing observations refuse
switching. Empty standard generator or transient search directories are allowed;
a relevant unit there is refused. The current, live and packaged state routes must
all be inspectable.

For supported state routes, the package-switch preflight queries the exact
selected `cirroved` with `--storage-format-json`.
Its versioned declaration reports the journal and metadata writer formats from
the compiled schema constants, without opening state, mounting accounts or
starting the service. The preflight requires the exact supported JSON fields and
integer schema versions to match the source policy. It binds the query to the
selected executable's identity and bytes, repeats it, and rechecks service routes,
policy, embargoes and retained-state markers after the queries. An old binary
without this flag, a malformed or mismatched declaration, a timeout or a changed
target refuses switching.

The released policy permits a package switch with retained state on a supported
route with matching package formats. The held policy refuses retained state.
The format declaration reports writer formats. Package attestations establish
artifact provenance. Inaccessible state or benchmark directories refuse
inspection. Portable script controls run in the normal check and CI. The switch
fixture uses an isolated filesystem namespace and inert mutation commands.
The [package switch evidence](benchmarks/package-switch-preflight-2026-10-04.json)
and [developer installer evidence](benchmarks/icloud-installation-preflight-2026-10-03.json)
record the guarded refusal under the historical prerelease policy.

The helper runs for developer installation and switching from a developer
installation to packages. Package-manager upgrades can be performed directly
on a packaged installation. The existing account state stays in its configured
directory.

Before an upgrade that needs a rollback plan, identify the actual installed version,
state ownership and any active measurement; inventory retained uploads and dirty
working generations using compatible read-only recovery. Export needed sealed
and working bytes to an explicitly chosen independent local filesystem, checking
operation/generation, length and digest. Keep the export receipts. A coherent
backup of state requires coordinated ownership and consistent database/WAL and
spool files; copying a live database file alone is not a validated backup.

Exports and backups preserve selected local data, not cloud history or mutation
rollback. They cannot reverse a completed two-ID replacement, recreate sharing
links, undo deletion, or establish that an uncertain request never reached Apple.
Do not restore an old pending queue and let an older daemon replay it. If an
upgrade must be rolled back, retain the newer state and use a compatible
read-only recovery reader first; decide any account reconnection or state
restoration from its actual provider and journal outcomes. There is no blanket
version-reset or database-copy downgrade recipe.

Native recovery must remain byte-based when the binding is missing/corrupt or the
latest archive is incomplete. Read-only export must not parse ZIP, reconstruct
upload authority, migrate, auto-seal, retry or contact Apple. Validate saved and
dirty generations independently, including uncertain predecessor and queued
successor states, without changing the journal. Ordinary schema17 records must
remain readable after the migration. Keep these gates explicit before deployment.
