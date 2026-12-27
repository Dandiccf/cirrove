//! Crash-resumable metadata staging. Visible rows and the completed cursor advance
//! in one transaction, only after the last page. This is not an upload journal.
mod blocks;
mod directories;
mod directory_sources;
pub use directory_sources::DirectorySourceState;
mod metadata_changes;
pub mod pins;
pub use metadata_changes::{MetadataChange, MetadataChangeKind, MetadataChanges, MetadataPosition};
mod observations;
pub use blocks::BlockIndex;
use cirrove_core::{Change, ChangePage, Cursor, Node, Scope};
pub use observations::{
    AbsenceResult, DirectoryPublication, DirectoryPublicationResult, ObservationResult,
    ObservationTicket,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, RwLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

/// Writers to one database queue in this process instead of racing for SQLite's
/// write lock. SQLite's busy handler has no queue: a waiter sleeps and retries,
/// so under sustained contention one of them can lose repeatedly and exhaust its
/// timeout. That surfaces as `SQLITE_BUSY`, which the filesystem reports to an
/// application as an I/O error, so a heavy writer sees a spurious failure where
/// it should have seen a slow success. Exactly one process writes an account's
/// databases, because `account_lock` holds an exclusive lock on `owner.lock`, so
/// an in-process queue makes that error structurally impossible between our own
/// writers rather than merely rarer. Measured on this machine, four writers of a
/// hundred transactions each go from a 1,144.6 ms worst wait to 366.3 ms under
/// competing fsync writers, and from 180.0 ms to 2.8 ms on a quiet filesystem.
/// The name a database is pooled under, or `None` for one that must never be
/// shared. Every `:memory:` open is a different database and the tests depend
/// on that isolation, so an in-memory store keeps its connection to itself.
pub struct NodeSnapshot<'a> {
    tx: rusqlite::Transaction<'a>,
}

impl NodeSnapshot<'_> {
    pub fn node(&self, scope: &Scope, id: &str) -> Result<Option<Node>> {
        Store::node_on(&self.tx, scope, id)
    }

    pub fn never_observed(&self, scope: &Scope, id: &str, root: &str) -> Result<bool> {
        if id.is_empty() || root.is_empty() || id == root {
            return Ok(false);
        }
        let key = Store::key(scope)?;
        let indexed: bool = self.tx.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM nodes WHERE scope=?1 AND id=?2
                UNION ALL SELECT 1 FROM observed WHERE scope=?1 AND id=?2
                UNION ALL SELECT 1 FROM observed_absent WHERE scope=?1 AND id=?2)",
            params![key, id],
            |row| row.get(0),
        )?;
        Ok(!indexed)
    }
}

fn pool_key(path: &Path) -> Option<PathBuf> {
    let name = path.to_string_lossy();
    if name == ":memory:" || name.starts_with("file::memory:") || name.contains("mode=memory") {
        return None;
    }
    Some(
        path.parent()
            .and_then(|parent| parent.canonicalize().ok())
            .map_or_else(
                || path.to_path_buf(),
                |parent| parent.join(path.file_name().unwrap_or_default()),
            ),
    )
}

/// What this process holds for one database file: how many stores are alive on
/// it, and the connections none of them is using.
///
/// The live count is what keeps the old contract intact. Before pooling, the
/// last `Store` to drop was the last connection to close, and SQLite retires
/// `-wal` and `-shm` when the last connection closes. A pool that outlived its
/// stores would leave a write-ahead log beside a cleanly shut down account,
/// which reads downstream as a crash. So idle connections exist only while at
/// least one store does: when the count reaches zero they are closed with it.
#[derive(Default)]
struct Shared {
    live: usize,
    idle: Vec<Connection>,
}

fn pool() -> &'static Mutex<HashMap<PathBuf, Shared>> {
    static POOL: OnceLock<Mutex<HashMap<PathBuf, Shared>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One per blocking worker that touches a database is the shape this is for.
/// Beyond that a connection is cheaper to close than to keep, because each one
/// holds its own page cache and its own map of the file.
const IDLE_PER_DATABASE: usize = 24;

/// Take an idle connection and record the store that will hold it. Counting
/// only when one is handed out keeps the count honest if the caller then fails
/// to build one: a count that rose for a store that never existed would stop
/// the database from ever reaching zero, and its write-ahead log from ever
/// being retired.
fn check_out(key: &Path) -> Option<Connection> {
    let mut pool = pool().lock().unwrap_or_else(|error| error.into_inner());
    let entry = pool.get_mut(key)?;
    let db = entry.idle.pop()?;
    entry.live += 1;
    Some(db)
}

/// Return a connection to the state a freshly opened one is in.
///
/// A temp table belongs to its connection, not to the statement that made it,
/// so a reused connection hands the next caller the last one's scratch space.
/// `directory_publication` builds six of them per listing and creates them
/// without `IF NOT EXISTS`, on purpose: a listing that finds them already there
/// has inherited somebody else's rows and must fail rather than publish them.
/// The same goes for a progress handler: `capacity::cold` installs one to
/// abandon a fetch, and a connection that carries it onwards interrupts
/// whoever gets it next with `SQLITE_INTERRUPT`, which reads as a database
/// failure rather than as the cancellation it was.
///
/// A connection that cannot be reset is closed instead of shared.
fn reset_for_reuse(db: &mut Connection) -> Result<()> {
    db.progress_handler(0, None::<fn() -> bool>)?;
    let leftovers: Vec<(String, String)> = db
        .prepare("SELECT type,name FROM sqlite_temp_schema WHERE name NOT LIKE 'sqlite_%'")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (kind, name) in leftovers {
        // Dropping a table takes its indexes with it, so one that has already
        // gone is not an error worth refusing a connection over.
        let quoted = name.replace('"', "\"\"");
        db.execute_batch(&format!("DROP {kind} IF EXISTS temp.\"{quoted}\""))?;
    }
    Ok(())
}

/// Record a store holding a connection this process just built.
fn count_built(key: &Path) {
    pool()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .entry(key.to_path_buf())
        .or_default()
        .live += 1;
}

/// Give a connection back, or close it and every other idle one if this was the
/// last store on the database.
fn check_in(key: &Path, db: Connection) {
    let mut pool = pool().lock().unwrap_or_else(|error| error.into_inner());
    let Some(entry) = pool.get_mut(key) else {
        return;
    };
    entry.live = entry.live.saturating_sub(1);
    if entry.live > 0 {
        if entry.idle.len() < IDLE_PER_DATABASE {
            entry.idle.push(db);
        }
        return;
    }
    let closing = pool.remove(key).map(|entry| entry.idle);
    // Close outside the lock. The last connection to close checkpoints and
    // unlinks the log, which is filesystem work no other database should queue
    // behind.
    drop(pool);
    drop(closing);
    drop(db);
}

static CONNECTIONS_BUILT: AtomicU64 = AtomicU64::new(0);

/// How many SQLite connections this process has actually built, as opposed to
/// how many times a caller asked for a store. A pool that is doing its job
/// keeps this far below the number of opens.
#[must_use]
pub fn connections_built() -> u64 {
    CONNECTIONS_BUILT.load(Ordering::Relaxed)
}

/// A connection borrowed from its database's pool, returned when the store that
/// holds it is dropped.
///
/// Opening one is expensive in a way no single operation reveals: SQLite reads
/// and re-parses the whole schema on a connection's first statement -- 17
/// tables and 23 indexes here -- and prepares every statement again. On the
/// owner's 564 MB store an open plus one statement measures 0.10 ms where the
/// same statement on a warm connection measures 0.002 ms. `cirrove-service`
/// opens one at 58 call sites, once per operation. Sampling the daemon on
/// 2026-09-16 put thirteen of sixteen computing stacks in opening, parsing and
/// closing rather than in the work that was asked for. ADR 0006 called a pooled
/// read connection "a prerequisite, not an optimisation"; this is it.
struct Pooled {
    /// Holds a connection for the whole of its life. `drop` takes it, which it
    /// cannot do out of a plain field, and `unsafe_code` is forbidden here, so
    /// this is an `Option` rather than a `ManuallyDrop`.
    db: Option<Connection>,
    key: Option<PathBuf>,
}

impl Pooled {
    fn built(db: Connection, key: Option<PathBuf>) -> Self {
        CONNECTIONS_BUILT.fetch_add(1, Ordering::Relaxed);
        if let Some(key) = &key {
            count_built(key);
        }
        Self { db: Some(db), key }
    }
    fn reused(db: Connection, key: PathBuf) -> Self {
        Self {
            db: Some(db),
            key: Some(key),
        }
    }
}

impl Deref for Pooled {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.db
            .as_ref()
            .expect("a pooled connection is present until its store is dropped")
    }
}

impl DerefMut for Pooled {
    fn deref_mut(&mut self) -> &mut Connection {
        self.db
            .as_mut()
            .expect("a pooled connection is present until its store is dropped")
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        let (Some(mut db), Some(key)) = (self.db.take(), self.key.clone()) else {
            return;
        };
        // An open transaction, and anything left in the temporary schema, is
        // state the next caller must not inherit. A connection carrying either
        // is closed rather than shared. The count falls either way.
        if db.is_autocommit() && reset_for_reuse(&mut db).is_ok() {
            check_in(&key, db);
        } else {
            drop(db);
            check_in_closed(&key);
        }
    }
}

/// Drop a live store whose connection was not fit to share.
fn check_in_closed(key: &Path) {
    let mut pool = pool().lock().unwrap_or_else(|error| error.into_inner());
    let Some(entry) = pool.get_mut(key) else {
        return;
    };
    entry.live = entry.live.saturating_sub(1);
    if entry.live == 0 {
        let closing = pool.remove(key).map(|entry| entry.idle);
        drop(pool);
        drop(closing);
    }
}

fn write_gate(path: &Path) -> Arc<Mutex<()>> {
    static GATES: OnceLock<RwLock<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    let gates = GATES.get_or_init(|| RwLock::new(HashMap::new()));
    let key = path
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .map_or_else(
            || path.to_path_buf(),
            |parent| parent.join(path.file_name().unwrap_or_default()),
        );
    // A read is the normal case, because every connection after the first finds
    // its queue already registered. `Store::open` runs on the cached navigation
    // path, so this must not become a process-wide write lock per open. The
    // guarded value is (), so a panicking writer leaves nothing inconsistent
    // behind and poisoning carries no information worth propagating.
    if let Some(gate) = gates
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .get(&key)
        .and_then(Weak::upgrade)
    {
        return gate;
    }
    let mut gates = gates.write().unwrap_or_else(|error| error.into_inner());
    if let Some(gate) = gates.get(&key).and_then(Weak::upgrade) {
        return gate;
    }
    gates.retain(|_, gate| gate.strong_count() > 0);
    let gate = Arc::new(Mutex::new(()));
    gates.insert(key, Arc::downgrade(&gate));
    gate
}
/// How long SQLite waits for another writer before reporting SQLITE_BUSY. The
/// queue above exists because that wait is unfair, not because it is short.
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

fn hold(gate: &Arc<Mutex<()>>) -> MutexGuard<'_, ()> {
    gate.lock().unwrap_or_else(|error| error.into_inner())
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Carries SQLite's own words. Without them this read "metadata database
    /// error" and nothing else, which is what a person saw when a pin failed
    /// and what a developer saw when trying to find out why -- an intermittent
    /// failure on 2026-09-16 cost two full check runs to narrow down because
    /// the one line that knew what happened did not say it. SQLite's messages
    /// describe states ("database is locked", "disk I/O error"), not paths.
    #[error("metadata database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("metadata database file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid stored metadata")]
    Encoding(#[from] serde_json::Error),
    #[error("no refresh is in progress")]
    NoRefresh,
    #[error("page does not match the saved cursor")]
    OutOfOrder,
    #[error("unsupported database schema version")]
    SchemaVersion,
    #[error("invalid stored directory snapshot")]
    InvalidDirectorySnapshot,
    #[error("directory staging limit exceeded")]
    DirectoryLimit,
    #[error("directory publication cancelled or expired")]
    Cancelled,
}
pub type Result<T> = std::result::Result<T, StoreError>;

/// The schema this build writes and can read.
///
/// Exposed so that a tool sharing a state directory with a running service can
/// ask whether opening a store would migrate it, rather than finding out by
/// having migrated it.
pub const SCHEMA_VERSION: u32 = 9;

pub(crate) fn ensure_private_database_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    if path != Path::new(":memory:")
        && !path.as_os_str().is_empty()
        && !path.to_string_lossy().starts_with("file:")
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let tighten_existing = |target: &Path, allow_vanished: bool| -> Result<bool> {
            match std::fs::symlink_metadata(target) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "refusing symlinked database file",
                        )
                        .into());
                    }
                    if meta.permissions().mode() & 0o077 != 0 {
                        // Tighten by path without opening and closing a descriptor,
                        // which on POSIX releases SQLite's fcntl locks in this process.
                        match std::fs::set_permissions(
                            target,
                            std::fs::Permissions::from_mode(0o600),
                        ) {
                            Ok(()) => {}
                            Err(err)
                                if allow_vanished && err.kind() == std::io::ErrorKind::NotFound => {
                            }
                            Err(err) => return Err(err.into()),
                        }
                    }
                    Ok(true)
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(err) => Err(err.into()),
            }
        };

        if !tighten_existing(path, false)? {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(race) if race.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !tighten_existing(path, false)? {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            "database file disappeared during creation",
                        )
                        .into());
                    }
                }
                Err(other) => return Err(other.into()),
            }
        }

        for suffix in ["-wal", "-shm"] {
            let mut sibling_os = path.as_os_str().to_os_string();
            sibling_os.push(suffix);
            let sibling = PathBuf::from(sibling_os);
            tighten_existing(&sibling, true)?;
        }
    }
    Ok(())
}
/// The schema version a database is currently at, without opening or migrating it.
pub fn schema_version(path: impl AsRef<Path>) -> Result<u32> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(db.pragma_query_value(None, "user_version", |r| r.get(0))?)
}
fn timestamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
        .min(i64::MAX as u128) as i64
}

pub struct Store {
    db: Pooled,
    /// Shared with every other Store on the same database in this process.
    gate: Arc<Mutex<()>>,
}

fn initial_wal(db: &Connection) -> rusqlite::Result<()> {
    use std::time::{Duration, Instant};
    let timeout = Duration::from_secs(3);
    let deadline = Instant::now() + timeout;
    let result = loop {
        // Concurrent journal-mode transitions can return BUSY immediately to
        // avoid a lock-upgrade deadlock, bypassing SQLite's busy handler. Retry
        // only this autocommit initialization step within one total deadline.
        db.busy_timeout(deadline.saturating_duration_since(Instant::now()))?;
        match db.execute_batch("PRAGMA journal_mode=WAL;") {
            Err(error)
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && db.is_autocommit()
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(
                    Duration::from_millis(10)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            result => break result,
        }
    };
    db.busy_timeout(timeout)?;
    result
}
// Start at actual shortcuts and walk their ancestors. Walking every descendant
// of a library root turns an idle discovery poll into a whole-library operation.
// A mount root may lack its own row. Follow the parent ID even then, unless
// a foreground observation explicitly hides it.
const SHORTCUTS_UNDER: &str = "WITH RECURSIVE shortcuts(id,body) AS MATERIALIZED (
    SELECT o.id,o.body FROM observed o
    WHERE o.scope=?1 AND json_type(o.body,'$.target')='object'
      AND NOT EXISTS (SELECT 1 FROM observed_absent WHERE scope=?1 AND id=o.id)
    UNION ALL
    SELECT n.id,n.body FROM nodes n
    WHERE n.scope=?1 AND json_type(n.body,'$.target')='object'
      AND NOT EXISTS (SELECT 1 FROM observed WHERE scope=?1 AND id=n.id)
      AND NOT EXISTS (SELECT 1 FROM observed_absent WHERE scope=?1 AND id=n.id)
), ancestors(shortcut,id,parent) AS (
    SELECT id,id,json_extract(body,'$.parent_id') FROM shortcuts
    UNION
    SELECT a.shortcut,a.parent,json_extract(coalesce(o.body,n.body),'$.parent_id')
    FROM ancestors a
    LEFT JOIN observed o ON o.scope=?1 AND o.id=a.parent
    LEFT JOIN nodes n ON o.id IS NULL AND n.scope=?1 AND n.id=a.parent
    WHERE a.id!=?2 AND a.parent IS NOT NULL
      AND NOT EXISTS (SELECT 1 FROM observed_absent WHERE scope=?1 AND id=a.parent)
) SELECT body FROM shortcuts WHERE id IN (
    SELECT shortcut FROM ancestors WHERE id=?2
)";
impl Store {
    /// Call from a blocking worker, never from a filesystem callback or while a
    /// network request is outstanding. One connection per worker.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let gate = write_gate(path);
        let key = pool_key(path);
        // Everything below this point is what an open costs, and a connection
        // that has already paid it keeps its pragmas and its migrated schema.
        if let Some(key) = key.clone()
            && let Some(db) = check_out(&key)
        {
            return Ok(Self {
                db: Pooled::reused(db, key),
                gate,
            });
        }
        ensure_private_database_file(path)?;
        let mut db = Connection::open(path)?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        // A connection is held for the account's lifetime so that per-operation
        // opens never become the last one, which would checkpoint and unlink the
        // write-ahead log inside a cached read. That also means the log is no
        // longer truncated on close, so bound it explicitly: automatic
        // checkpointing keeps it near 1,000 pages, and this limit returns the
        // space afterwards instead of leaving a high-water-mark file behind.
        // Read the database through a memory map. Without one SQLite fetches
        // every page it needs with a positional read, and its own cache holds
        // only the default 2000 pages, so a store larger than about 2 MiB pays
        // a syscall per page for data the kernel already has in its cache. That
        // is invisible until something walks the tree quickly: on 2026-09-16 a
        // desktop file indexer crawled a mount after an update and held a core
        // at roughly 875,000 read syscalls per second for 25 minutes, while
        // reaching the disk for only 451 MB of it. The map removes the syscall,
        // not the memory: these are file pages the kernel can reclaim, and they
        // are shared between the connections, which each map the same file. The
        // bound must cover the whole database or the uncovered pages keep their
        // syscall: at 256 MiB against this machine's 564 MB store the observed
        // rate fell from 875,000 reads per second to 395,000, which is the
        // covered fraction and no more. SQLite maps at most the file's length,
        // so a larger bound costs address space, not memory.
        //
        // The cost is that an I/O error on a mapped page arrives as SIGBUS
        // instead of an error return, so a failing disk takes the mount down
        // rather than reporting a fault. ADR 0012 records why that trade is
        // worth making here.
        db.execute_batch(
            "PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
            PRAGMA journal_size_limit=16777216;
            PRAGMA mmap_size=2147483648;",
        )?;
        let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::SchemaVersion);
        }
        if version < SCHEMA_VERSION {
            if version < 2 {
                initial_wal(&db)?;
            }
            let _write = hold(&gate);
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            // Another connection may have migrated while this one waited for
            // the writer. All schema steps and their version publish together.
            let version: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if version > SCHEMA_VERSION {
                return Err(StoreError::SchemaVersion);
            }
            if version < 2 {
                tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS feeds (
                scope TEXT PRIMARY KEY, cursor TEXT, pending INTEGER NOT NULL DEFAULT 0,
                next_cursor TEXT, reset INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS nodes (
                scope TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL,
                PRIMARY KEY(scope,id));
            CREATE TABLE IF NOT EXISTS staged (
                scope TEXT NOT NULL, id TEXT NOT NULL, body TEXT,
                PRIMARY KEY(scope,id));
            CREATE INDEX IF NOT EXISTS node_parent ON nodes(scope,json_extract(body,'$.parent_id'));
            CREATE TABLE IF NOT EXISTS observed (scope TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,seen INTEGER NOT NULL,PRIMARY KEY(scope,id));
            CREATE TABLE IF NOT EXISTS directories (scope TEXT NOT NULL,parent TEXT NOT NULL,body TEXT NOT NULL,seen INTEGER NOT NULL,PRIMARY KEY(scope,parent));
            CREATE TABLE IF NOT EXISTS rounds (scope TEXT PRIMARY KEY,started INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS inodes (inode INTEGER PRIMARY KEY AUTOINCREMENT,key TEXT NOT NULL UNIQUE);
            INSERT OR IGNORE INTO inodes(inode,key) VALUES(1,'root');
            CREATE TABLE IF NOT EXISTS health (scope TEXT PRIMARY KEY,body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS subscriptions (account TEXT NOT NULL,collection TEXT NOT NULL,root TEXT NOT NULL,PRIMARY KEY(account,collection,root));
            -- Legacy. The block index now lives in its own database, rebuilt
            -- from the cache directory, so nothing reads this table any more.
            CREATE TABLE IF NOT EXISTS cache_blocks (key TEXT PRIMARY KEY,size INTEGER NOT NULL,touched INTEGER NOT NULL);
",
                )?;
            }
            if version < 3 {
                tx.execute_batch(
                    "CREATE INDEX IF NOT EXISTS node_shortcuts ON nodes(scope,id)
                    WHERE json_type(body,'$.target')='object';",
                )?;
            }
            observations::migrate(&tx, version)?;
            directories::migrate(&tx, version)?;
            directory_sources::migrate(&tx, version)?;
            metadata_changes::migrate(&tx, version)?;
            pins::migrate(&tx, version)?;
            // An unusable clock or malformed schema must roll back migration,
            // just like a failure while copying directory entries.
            observations::validate(&tx)?;
            metadata_changes::validate(&tx)?;
            directories::validate(&tx)?;
            directory_sources::validate(&tx)?;
            pins::validate(&tx)?;
            if version < SCHEMA_VERSION {
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            tx.commit()?;
        }
        observations::validate(&db)?;
        directories::validate(&db)?;
        directory_sources::validate(&db)?;
        metadata_changes::validate(&db)?;
        Ok(Self {
            db: Pooled::built(db, key),
            gate,
        })
    }
    /// Hold this database's write queue and SQLite's write lock until the
    /// caller releases, so a test can observe what a blocked writer does.
    #[cfg(test)]
    fn write_and_block(&mut self, release: &std::sync::mpsc::Receiver<()>) -> Result<()> {
        let gate = self.gate.clone();
        let _write = hold(&gate);
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO feeds(scope) VALUES('blocking-writer')",
            [],
        )?;
        let _ = release.recv();
        tx.commit()?;
        Ok(())
    }
    fn key(scope: &Scope) -> Result<String> {
        Ok(serde_json::to_string(scope)?)
    }
    /// Resume an interrupted refresh, or start from the completed cursor.
    /// Explicit reset stages a new baseline without clearing the visible index.
    pub fn begin(&mut self, scope: &Scope, reset: bool) -> Result<Option<Cursor>> {
        Ok(self.begin_round(scope, reset)?.0)
    }
    /// The persisted reset flag distinguishes a resumed baseline from a delta.
    pub fn begin_round(&mut self, scope: &Scope, reset: bool) -> Result<(Option<Cursor>, bool)> {
        let key = Self::key(scope)?;
        let gate = self.gate.clone();
        let _write = hold(&gate);
        let tx = self.db.transaction()?;
        tx.execute("INSERT OR IGNORE INTO feeds(scope) VALUES(?1)", [&key])?;
        let pending: bool =
            tx.query_row("SELECT pending FROM feeds WHERE scope=?1", [&key], |r| {
                r.get(0)
            })?;
        if reset || !pending {
            tx.execute("INSERT INTO rounds(scope,started) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET started=excluded.started",params![key,observations::advance(&tx)?])?;
        }
        if reset {
            tx.execute("DELETE FROM staged WHERE scope=?1", [&key])?;
            tx.execute(
                "UPDATE feeds SET pending=1, next_cursor=NULL, reset=1 WHERE scope=?1",
                [&key],
            )?;
        } else {
            tx.execute("UPDATE feeds SET pending=1,next_cursor=cursor,reset=(cursor IS NULL) WHERE scope=?1 AND pending=0", [&key])?;
        }
        let (cursor, baseline) = tx.query_row(
            "SELECT next_cursor,reset FROM feeds WHERE scope=?1",
            [&key],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?)),
        )?;
        tx.commit()?;
        Ok((cursor.map(Cursor), baseline))
    }
    /// Start a replacement baseline only when no round is pending. Retrying an
    /// interrupted scan keeps its staged rows and continuation; a completed
    /// scan's cursor is never passed as a delta cursor to a snapshot provider.
    pub fn begin_snapshot(&mut self, scope: &Scope) -> Result<Option<Cursor>> {
        let key = Self::key(scope)?;
        let gate = self.gate.clone();
        let _write = hold(&gate);
        let tx = self.db.transaction()?;
        tx.execute("INSERT OR IGNORE INTO feeds(scope) VALUES(?1)", [&key])?;
        let pending: bool =
            tx.query_row("SELECT pending FROM feeds WHERE scope=?1", [&key], |r| {
                r.get(0)
            })?;
        if !pending {
            tx.execute("INSERT INTO rounds(scope,started) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET started=excluded.started",params![key,observations::advance(&tx)?])?;
            tx.execute("DELETE FROM staged WHERE scope=?1", [&key])?;
            tx.execute(
                "UPDATE feeds SET pending=1,next_cursor=NULL,reset=1 WHERE scope=?1",
                [&key],
            )?;
        }
        let cursor = tx.query_row(
            "SELECT next_cursor FROM feeds WHERE scope=?1",
            [&key],
            |r| r.get::<_, Option<String>>(0),
        )?;
        tx.commit()?;
        Ok(cursor.map(Cursor))
    }
    pub fn stage(
        &mut self,
        scope: &Scope,
        expected: Option<&Cursor>,
        page: &ChangePage,
    ) -> Result<()> {
        self.stage_with_recent(scope, expected, page, 0).map(|_| ())
    }
    /// Return the tail of a committed delta, including earlier staged pages.
    /// For removals capture the old visible node before replacing the index.
    pub fn stage_with_recent(
        &mut self,
        scope: &Scope,
        expected: Option<&Cursor>,
        page: &ChangePage,
        limit: usize,
    ) -> Result<Vec<(Change, Option<Node>)>> {
        let mut recent = Vec::new();
        let key = Self::key(scope)?;
        // The cursor check and its following writes share a reserved writer;
        // concurrent foreground observations must not invalidate this snapshot.
        let gate = self.gate.clone();
        let _write = hold(&gate);
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let feed = tx
            .query_row(
                "SELECT pending,next_cursor,reset FROM feeds WHERE scope=?1",
                [&key],
                |r| {
                    Ok((
                        r.get::<_, bool>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((true, saved, reset)) = feed else {
            return Err(StoreError::NoRefresh);
        };
        if saved.as_deref() != expected.map(|c| c.0.as_str()) {
            return Err(StoreError::OutOfOrder);
        }
        for change in &page.changes {
            let (id, body) = match change {
                Change::Upsert(node) => (node.id.as_str(), Some(serde_json::to_string(node)?)),
                Change::Delete { id } => (id.as_str(), None),
            };
            // Replace rather than update in place so a repeated identity gets a
            // fresh `rowid` at the tail of `ORDER BY rowid DESC`.
            tx.execute(
                "INSERT OR REPLACE INTO staged(scope,id,body) VALUES(?1,?2,?3)",
                params![key, id, body],
            )?;
        }
        if page.checkpoint.complete() {
            if !reset && limit > 0 {
                let mut query = tx.prepare(
                    "SELECT id,body FROM staged WHERE scope=?1 ORDER BY rowid DESC LIMIT ?2",
                )?;
                let rows = query.query_map(
                    params![key, i64::try_from(limit).unwrap_or(i64::MAX)],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
                )?;
                for row in rows {
                    let (id, body) = row?;
                    recent.push(match body {
                        Some(body) => (Change::Upsert(serde_json::from_str(&body)?), None),
                        None => {
                            let old = Self::node_on(&tx, scope, &id)?;
                            (Change::Delete { id }, old)
                        }
                    });
                }
                recent.reverse();
            }
            observations::publish_delta(&tx, &key, reset)?;
            // A delta with no relevant changes must not discard a fresher
            // foreground directory snapshot. Invalidate only touched identities
            // and their old/new parents, before replacing the indexed rows.
            // Only a successfully bound, provider-opted-in snapshot is retained.
            // Migration's legacy classification is not an opt-in capability;
            // retain ordinary invalidation for those snapshots across providers.
            if reset {
                tx.execute("DELETE FROM observed_absent WHERE scope=?1 AND source_revision<=(SELECT started FROM rounds WHERE scope=?1)",[&key])?;
                tx.execute("DELETE FROM observed WHERE scope=?1 AND source_revision<=(SELECT started FROM rounds WHERE scope=?1)",[&key])?;
                tx.execute("DELETE FROM directories WHERE scope=?1 AND NOT EXISTS(SELECT 1 FROM directory_sources b WHERE b.scope=directories.scope AND b.parent=directories.parent AND b.source IS NOT NULL) AND source_revision<=(SELECT started FROM rounds WHERE scope=?1)",[&key])?;
            } else {
                tx.execute("DELETE FROM directories WHERE scope=?1 AND NOT EXISTS(SELECT 1 FROM directory_sources b WHERE b.scope=directories.scope AND b.parent=directories.parent AND b.source IS NOT NULL) AND source_revision<=(SELECT started FROM rounds WHERE scope=?1) AND parent IN (
                    SELECT id FROM staged WHERE scope=?1
                    UNION SELECT json_extract(body,'$.parent_id') FROM staged WHERE scope=?1
                    UNION SELECT json_extract((SELECT body FROM nodes WHERE scope=?1 AND id=s.id),'$.parent_id') FROM staged s WHERE scope=?1
                    UNION SELECT json_extract((SELECT body FROM observed WHERE scope=?1 AND id=s.id),'$.parent_id') FROM staged s WHERE scope=?1
                )",[&key])?;
                tx.execute("DELETE FROM observed_absent WHERE scope=?1 AND source_revision<=(SELECT started FROM rounds WHERE scope=?1) AND id IN (SELECT id FROM staged WHERE scope=?1)",[&key])?;
                tx.execute("DELETE FROM observed WHERE scope=?1 AND source_revision<=(SELECT started FROM rounds WHERE scope=?1) AND id IN (SELECT id FROM staged WHERE scope=?1)",[&key])?;
            }
            if reset {
                tx.execute("DELETE FROM nodes WHERE scope=?1", [&key])?;
            }
            tx.execute("DELETE FROM nodes WHERE scope=?1 AND id IN (SELECT id FROM staged WHERE scope=?1 AND body IS NULL)", [&key])?;
            tx.execute("INSERT INTO nodes(scope,id,body) SELECT scope,id,body FROM staged WHERE scope=?1 AND body IS NOT NULL ON CONFLICT(scope,id) DO UPDATE SET body=excluded.body", [&key])?;
            tx.execute("DELETE FROM staged WHERE scope=?1", [&key])?;
            tx.execute(
                "UPDATE feeds SET cursor=?2,next_cursor=NULL,pending=0,reset=0 WHERE scope=?1",
                params![key, page.checkpoint.cursor().0],
            )?;
        } else {
            tx.execute(
                "UPDATE feeds SET next_cursor=?2 WHERE scope=?1",
                params![key, page.checkpoint.cursor().0],
            )?;
        }
        tx.commit()?;
        Ok(recent)
    }
    pub fn cursor(&self, scope: &Scope) -> Result<Option<Cursor>> {
        Ok(self
            .db
            .query_row(
                "SELECT cursor FROM feeds WHERE scope=?1",
                [Self::key(scope)?],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .map(Cursor))
    }
    pub fn nodes(&self, scope: &Scope) -> Result<Vec<Node>> {
        let mut query = self
            .db
            .prepare("SELECT body FROM nodes WHERE scope=?1 ORDER BY id")?;
        let rows = query.query_map([Self::key(scope)?], |r| r.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    /// Every currently visible node in a scope. Foreground observations take
    /// precedence over the completed feed baseline, and observed absence hides
    /// either source, matching [`Store::node`] for a whole-scope diagnostic.
    pub fn visible_nodes(&self, scope: &Scope) -> Result<Vec<Node>> {
        let mut query = self.db.prepare(
            "SELECT body FROM (
                SELECT scope,id,body FROM observed WHERE scope=?1
                UNION ALL
                SELECT n.scope,n.id,n.body FROM nodes n
                WHERE n.scope=?1 AND NOT EXISTS(
                    SELECT 1 FROM observed o WHERE o.scope=n.scope AND o.id=n.id)
            ) current
            WHERE NOT EXISTS(
                SELECT 1 FROM observed_absent a
                WHERE a.scope=current.scope AND a.id=current.id)
            ORDER BY id",
        )?;
        let rows = query.query_map([Self::key(scope)?], |r| r.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    /// Follow only actual shortcuts' ancestry using the partial shortcut index.
    /// UNION deduplicates corrupt/cyclic parent references for each shortcut.
    pub fn shortcuts_under(&self, scope: &Scope, root: &str) -> Result<Vec<Node>> {
        let mut query = self.db.prepare(SHORTCUTS_UNDER)?;
        let rows = query.query_map(params![Self::key(scope)?, root], |r| r.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    pub fn directory_age(&self, scope: &Scope, parent: &str) -> Result<Option<u64>> {
        let seen = self
            .db
            .query_row(
                "SELECT seen FROM directories WHERE scope=?1 AND parent=?2",
                params![Self::key(scope)?, parent],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        Ok(seen.map(|seen| timestamp().saturating_sub(seen).max(0) as u64 / 1_000_000))
    }
    pub fn node(&self, scope: &Scope, id: &str) -> Result<Option<Node>> {
        Self::node_on(&self.db, scope, id)
    }
    /// Resolve an exact item and every indexed ancestor up to `root` in one
    /// SQLite snapshot. The returned chain excludes the root and is ordered
    /// from item toward root. Unknown, hidden, cyclic or disconnected chains
    /// are never treated as an identity for a write.
    pub fn node_chain_to_root(
        &self,
        scope: &Scope,
        item: &str,
        root: &str,
    ) -> Result<Option<Vec<Node>>> {
        self.node_chain_to_root_impl(scope, item, root, None)
    }
    /// Execute bounded local metadata lookups against one pinned SQLite WAL
    /// read snapshot so multi-hop ancestry validation never stitches together
    /// two distinct committed metadata states.
    pub fn with_node_snapshot<T>(&self, read: impl FnOnce(&NodeSnapshot<'_>) -> T) -> Result<T> {
        let tx = self.db.unchecked_transaction()?;
        let _: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM feeds)", [], |r| r.get(0))?;
        let snapshot = NodeSnapshot { tx };
        let out = read(&snapshot);
        snapshot.tx.commit()?;
        Ok(out)
    }
    /// Resolve indexed ancestry with a supplied leaf only when that exact
    /// scoped item has no indexed presence or absence. The leaf is an ancestry
    /// hint, not proof of a completed write or provider content. Callers must
    /// independently bind its durable receipt and provider revision/content.
    pub fn node_chain_to_root_with_unindexed_leaf(
        &self,
        scope: &Scope,
        leaf: &Node,
        root: &str,
    ) -> Result<Option<Vec<Node>>> {
        self.node_chain_to_root_impl(scope, &leaf.id, root, Some(leaf))
    }
    fn node_chain_to_root_impl(
        &self,
        scope: &Scope,
        item: &str,
        root: &str,
        unindexed_leaf: Option<&Node>,
    ) -> Result<Option<Vec<Node>>> {
        if item.is_empty() || root.is_empty() || item == root {
            return Ok(None);
        }
        let tx = self.db.unchecked_transaction()?;
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut id = item.to_string();
        for depth in 0..128 {
            if !seen.insert(id.clone()) {
                return Ok(None);
            }
            let node = match Self::node_on(&tx, scope, &id)? {
                Some(node) => node,
                None if depth == 0 => {
                    let Some(leaf) = unindexed_leaf else {
                        return Ok(None);
                    };
                    let indexed: bool = tx.query_row(
                        "SELECT EXISTS(
                            SELECT 1 FROM nodes WHERE scope=?1 AND id=?2
                            UNION ALL SELECT 1 FROM observed WHERE scope=?1 AND id=?2
                            UNION ALL SELECT 1 FROM observed_absent WHERE scope=?1 AND id=?2)",
                        params![Self::key(scope)?, id],
                        |row| row.get(0),
                    )?;
                    if indexed {
                        return Ok(None);
                    }
                    leaf.clone()
                }
                None => return Ok(None),
            };
            if node.id != id {
                return Ok(None);
            }
            let Some(parent) = node.parent_id.clone() else {
                return Ok(None);
            };
            chain.push(node);
            if parent == root {
                tx.commit()?;
                return Ok(Some(chain));
            }
            id = parent;
        }
        Ok(None)
    }
    fn node_on(db: &Connection, scope: &Scope, id: &str) -> Result<Option<Node>> {
        let key = Self::key(scope)?;
        let body = db
            .query_row(
                "SELECT body FROM (SELECT body FROM observed WHERE scope=?1 AND id=?2
            UNION ALL SELECT body FROM nodes WHERE scope=?1 AND id=?2)
            WHERE NOT EXISTS(SELECT 1 FROM observed_absent WHERE scope=?1 AND id=?2) LIMIT 1",
                params![key, id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        body.map(|v| Ok(serde_json::from_str(&v)?)).transpose()
    }
    pub fn children(&self, scope: &Scope, parent: &str) -> Result<Option<Vec<Node>>> {
        let tx = self.db.unchecked_transaction()?;
        let nodes = Self::children_on(&tx, scope, parent)?;
        tx.commit()?;
        Ok(nodes)
    }
    /// Find a name in one consistent cached directory view without decoding its
    /// other children. Outer None means unknown; Some(None) means known absent.
    /// The first name/identity-ordered match agrees with the listing API.
    pub fn child(&self, scope: &Scope, parent: &str, name: &str) -> Result<Option<Option<Node>>> {
        self.child_with_mode(scope, parent, name, false)
    }
    /// For root-only feeds, only a published directory snapshot can establish
    /// that a child is present or absent. A completed root cursor is insufficient.
    pub fn child_from_snapshot(
        &self,
        scope: &Scope,
        parent: &str,
        name: &str,
    ) -> Result<Option<Option<Node>>> {
        self.child_with_mode(scope, parent, name, true)
    }
    fn child_with_mode(
        &self,
        scope: &Scope,
        parent: &str,
        name: &str,
        require_snapshot: bool,
    ) -> Result<Option<Option<Node>>> {
        let tx = self.db.unchecked_transaction()?;
        let node = directories::child_on(&tx, scope, parent, name, require_snapshot)?;
        tx.commit()?;
        Ok(node)
    }
    /// Fetch all cached entries in `(scope, parent)` that match `name`, plus
    /// any sparse `extra_ids` bound by a writable overlay, within one read
    /// transaction and without decoding unrelated directory siblings.
    pub fn children_for_overlay(
        &self,
        scope: &Scope,
        parent: &str,
        name: &str,
        extra_ids: &[String],
        require_snapshot: bool,
    ) -> Result<Option<Vec<Node>>> {
        let tx = self.db.unchecked_transaction()?;
        let nodes = directories::children_for_overlay_on(
            &tx,
            scope,
            parent,
            name,
            extra_ids,
            require_snapshot,
        )?;
        tx.commit()?;
        Ok(nodes)
    }
    /// Consume a known directory through a fallible iterator in one consistent
    /// read transaction. Unknown directories return None without calling consume.
    /// The callback must finish local blocking work promptly; never retain this
    /// transaction across network requests or idle open filesystem handles.
    /// Its result is returned unchanged so callers can preserve their own errors.
    pub fn with_children<T>(
        &self,
        scope: &Scope,
        parent: &str,
        consume: impl FnOnce(&mut dyn Iterator<Item = Result<Node>>) -> T,
    ) -> Result<Option<T>> {
        self.with_children_mode(scope, parent, consume, false)
    }
    /// Stream only a published directory snapshot; an unvisited folder is
    /// unknown even when the feed has completed its root-only cursor.
    pub fn with_snapshot_children<T>(
        &self,
        scope: &Scope,
        parent: &str,
        consume: impl FnOnce(&mut dyn Iterator<Item = Result<Node>>) -> T,
    ) -> Result<Option<T>> {
        self.with_children_mode(scope, parent, consume, true)
    }
    fn with_children_mode<T>(
        &self,
        scope: &Scope,
        parent: &str,
        consume: impl FnOnce(&mut dyn Iterator<Item = Result<Node>>) -> T,
        require_snapshot: bool,
    ) -> Result<Option<T>> {
        let tx = self.db.unchecked_transaction()?;
        let result = directories::read_on(&tx, scope, parent, consume, require_snapshot)?;
        tx.commit()?;
        Ok(result)
    }
    /// Whether a provider-generated package has a previously published child
    /// snapshot. This is a read-only check before a service decides to refresh
    /// the package; no directory consumer has run yet.
    pub fn known_package_directory(&self, scope: &Scope, parent: &str) -> Result<bool> {
        let key = Self::key(scope)?;
        let known = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM directories WHERE scope=?1 AND parent=?2)",
            params![key, parent],
            |row| row.get::<_, bool>(0),
        )?;
        if !known {
            return Ok(false);
        }
        Ok(self.node(scope, parent)?.is_some_and(|node| node.package))
    }
    /// Visit a known directory in stable name/identity order within one read
    /// transaction. Returns false if the directory has not been indexed. The
    /// callback must perform only local blocking work, never network I/O. It can
    /// return an error to stop immediately; no metadata writer is reserved.
    /// The visitor retains only one decoded entry; callers control their storage.
    pub fn visit_children(
        &self,
        scope: &Scope,
        parent: &str,
        visit: impl FnMut(Node) -> Result<()>,
    ) -> Result<bool> {
        let tx = self.db.unchecked_transaction()?;
        let known = directories::visit_on(&tx, scope, parent, visit)?;
        tx.commit()?;
        Ok(known)
    }
    fn children_on(db: &Connection, scope: &Scope, parent: &str) -> Result<Option<Vec<Node>>> {
        let mut nodes = Vec::new();
        let known = directories::visit_on(db, scope, parent, |node| {
            nodes.push(node);
            Ok(())
        })?;
        Ok(known.then_some(nodes))
    }
    pub fn inode(&mut self, key: &str) -> Result<u64> {
        if let Some(inode) = self
            .db
            .query_row("SELECT inode FROM inodes WHERE key=?1", [key], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
        {
            return Ok(inode as u64);
        }
        // This is the namespace LOOKUP path, so it allocates far more often than
        // any other writer. End the read before reserving the writer, then
        // recheck: another allocator may have inserted the key while this one
        // waited for admission.
        let gate = self.gate.clone();
        let _write = hold(&gate);
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let inode = match tx
            .query_row("SELECT inode FROM inodes WHERE key=?1", [key], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
        {
            Some(inode) => inode as u64,
            None => {
                tx.execute("INSERT INTO inodes(key) VALUES(?1)", [key])?;
                tx.last_insert_rowid() as u64
            }
        };
        tx.commit()?;
        Ok(inode)
    }
    pub fn inodes(&mut self, keys: &[String]) -> Result<Vec<u64>> {
        // Inode mappings are immutable. A fully cached directory needs no writer
        // reservation and must stay readable during cache/index publication.
        let mut result = Vec::with_capacity(keys.len());
        {
            let mut query = self.db.prepare("SELECT inode FROM inodes WHERE key=?1")?;
            for key in keys {
                match query.query_row([key], |r| r.get::<_, i64>(0)).optional()? {
                    Some(inode) => result.push(inode as u64),
                    None => break,
                }
            }
        }
        if result.len() == keys.len() {
            return Ok(result);
        }
        // End the read before reserving the writer; never upgrade a stale read
        // transaction. Recheck all mappings after admission because another
        // allocator may already have inserted a formerly missing key.
        result.clear();
        let gate = self.gate.clone();
        let _write = hold(&gate);
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for key in keys {
            if let Some(inode) = tx
                .query_row("SELECT inode FROM inodes WHERE key=?1", [key], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()?
            {
                result.push(inode as u64);
                continue;
            }
            tx.execute("INSERT INTO inodes(key) VALUES(?1)", [key])?;
            result.push(tx.last_insert_rowid() as u64);
        }
        tx.commit()?;
        Ok(result)
    }
    pub fn health(&self, scope: &Scope) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT body FROM health WHERE scope=?1",
                [Self::key(scope)?],
                |r| r.get(0),
            )
            .optional()?)
    }
    pub fn set_health(
        &mut self,
        scope: &Scope,
        body: &str,
        cancel: &cirrove_core::CancellationToken,
    ) -> Result<()> {
        // A queued write from a retired poll must not overwrite its successor.
        // Check after admission so that a newer writer always publishes last.
        let _write = hold(&self.gate);
        if cancel.is_cancelled() {
            return Ok(());
        }
        self.db.execute("INSERT INTO health(scope,body) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET body=excluded.body",params![Self::key(scope)?,body])?;
        Ok(())
    }
    pub fn subscribe(&mut self, scope: &Scope, root: &str) -> Result<()> {
        self.db.execute(
            "INSERT OR IGNORE INTO subscriptions(account,collection,root) VALUES(?1,?2,?3)",
            params![scope.account, scope.collection, root],
        )?;
        Ok(())
    }
    pub fn subscriptions(&self, account: &str) -> Result<Vec<(String, String)>> {
        let mut query = self
            .db
            .prepare("SELECT collection,root FROM subscriptions WHERE account=?1")?;
        Ok(query
            .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }
    pub fn replace_subscriptions(
        &mut self,
        account: &str,
        roots: &std::collections::HashSet<(String, String)>,
    ) -> Result<()> {
        let gate = self.gate.clone();
        let _write = hold(&gate);
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM subscriptions WHERE account=?1", [account])?;
        for (collection, root) in roots {
            tx.execute(
                "INSERT INTO subscriptions(account,collection,root) VALUES(?1,?2,?3)",
                params![account, collection, root],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn counts(&self) -> Result<(u64, u64)> {
        Ok((
            self.db
                .query_row("SELECT COUNT(*) FROM feeds", [], |r| r.get::<_, i64>(0))?
                as u64,
            self.db
                .query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get::<_, i64>(0))?
                as u64,
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use cirrove_core::{Checkpoint, NodeKind};
    fn scope(account: &str) -> Scope {
        Scope {
            account: account.into(),
            provider: "fixture".into(),
            collection: "drive".into(),
        }
    }
    fn node(id: &str) -> Change {
        Change::Upsert(Node {
            package: false,
            id: id.into(),
            parent_id: None,
            name: id.into(),
            kind: NodeKind::File,
            size: 3,
            modified_unix: 0,
            etag: None,
            content_version: None,
            target: None,
        })
    }
    fn page(changes: Vec<Change>, end: bool, cursor: &str) -> ChangePage {
        ChangePage {
            changes,
            checkpoint: if end {
                Checkpoint::Complete(Cursor(cursor.into()))
            } else {
                Checkpoint::Continue(Cursor(cursor.into()))
            },
        }
    }

    #[test]
    fn indexed_item_chain_is_scoped_and_rejects_missing_or_cyclic_ancestry() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("owner");
        let folder = Node {
            id: "folder".into(),
            parent_id: Some("root".into()),
            name: "Folder".into(),
            kind: NodeKind::Folder,
            ..match node("folder") {
                Change::Upsert(node) => node,
                _ => unreachable!(),
            }
        };
        let file = Node {
            id: "file".into(),
            parent_id: Some("folder".into()),
            name: "File".into(),
            ..match node("file") {
                Change::Upsert(node) => node,
                _ => unreachable!(),
            }
        };
        db.observe_node(&s, &folder).unwrap();
        db.observe_node(&s, &file).unwrap();
        assert_eq!(
            db.node_chain_to_root(&s, "file", "root")
                .unwrap()
                .unwrap()
                .into_iter()
                .map(|node| node.id)
                .collect::<Vec<_>>(),
            vec!["file", "folder"]
        );
        assert!(
            db.node_chain_to_root(&scope("other"), "file", "root")
                .unwrap()
                .is_none()
        );
        assert!(
            db.node_chain_to_root(&s, "file", "elsewhere")
                .unwrap()
                .is_none()
        );
        let cycle = Node {
            parent_id: Some("file".into()),
            ..folder
        };
        db.observe_node(&s, &cycle).unwrap();
        assert!(db.node_chain_to_root(&s, "file", "root").unwrap().is_none());
    }
    fn ancestry_node(id: &str, parent: &str) -> Node {
        match node(id) {
            Change::Upsert(mut node) => {
                node.parent_id = Some(parent.into());
                if id != "file" {
                    node.kind = NodeKind::Folder;
                }
                node
            }
            _ => unreachable!(),
        }
    }
    #[test]
    fn unindexed_leaf_chain_uses_only_scoped_indexed_parent() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("owner");
        let parent = ancestry_node("folder", "root");
        let leaf = ancestry_node("file", "folder");
        db.observe_node(&s, &parent).unwrap();
        let foreign_leaf = ancestry_node("file", "foreign-root");
        db.observe_node(&scope("other"), &foreign_leaf).unwrap();
        assert!(db.node_chain_to_root(&s, "file", "root").unwrap().is_none());
        assert_eq!(
            db.node_chain_to_root_with_unindexed_leaf(&s, &leaf, "root")
                .unwrap(),
            Some(vec![leaf, parent])
        );
    }
    #[test]
    fn unindexed_leaf_chain_preserves_explicit_absence() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("owner");
        let leaf = ancestry_node("file", "folder");
        db.observe_node(&s, &ancestry_node("folder", "root"))
            .unwrap();
        let ticket = db.node_observation(&s, &leaf.id).unwrap();
        db.publish_absence(&ticket).unwrap();
        assert!(
            db.node_chain_to_root_with_unindexed_leaf(&s, &leaf, "root")
                .unwrap()
                .is_none()
        );
        assert!(db.node_chain_to_root(&s, "file", "root").unwrap().is_none());
    }
    #[test]
    fn unindexed_leaf_chain_keeps_actual_indexed_metadata() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("owner");
        let parent = ancestry_node("folder", "root");
        let hint = ancestry_node("file", "folder");
        let indexed = Node {
            name: "Saved document".into(),
            size: 17,
            etag: Some("indexed-v2".into()),
            ..hint.clone()
        };
        db.begin(&s, false).unwrap();
        db.stage(
            &s,
            None,
            &page(
                vec![
                    Change::Upsert(parent.clone()),
                    Change::Upsert(indexed.clone()),
                ],
                true,
                "complete",
            ),
        )
        .unwrap();
        assert_eq!(
            db.node_chain_to_root_with_unindexed_leaf(&s, &hint, "root")
                .unwrap(),
            Some(vec![indexed, parent.clone()])
        );
        let observed = Node {
            name: "Observed document".into(),
            etag: Some("observed-v3".into()),
            ..hint.clone()
        };
        db.observe_node(&s, &observed).unwrap();
        let expected = Some(vec![observed, parent]);
        assert_eq!(
            db.node_chain_to_root_with_unindexed_leaf(&s, &hint, "root")
                .unwrap(),
            expected
        );
        assert_eq!(db.node_chain_to_root(&s, "file", "root").unwrap(), expected);
    }
    #[test]
    fn unindexed_leaf_chain_never_replaces_invalid_indexed_ancestry() {
        let s = scope("owner");
        let hint = ancestry_node("file", "folder");
        let invalid = [
            "{}".to_string(),
            serde_json::to_string(&Node {
                id: "different-item".into(),
                ..hint.clone()
            })
            .unwrap(),
            serde_json::to_string(&Node {
                parent_id: None,
                ..hint.clone()
            })
            .unwrap(),
            serde_json::to_string(&ancestry_node("file", "missing")).unwrap(),
            serde_json::to_string(&ancestry_node("file", "file")).unwrap(),
        ];
        for (arm, body) in invalid.into_iter().enumerate() {
            let mut db = Store::open(":memory:").unwrap();
            db.observe_node(&s, &ancestry_node("folder", "root"))
                .unwrap();
            db.db
                .execute(
                    "INSERT INTO observed(scope,id,body,seen,source_revision) VALUES(?1,'file',?2,0,0)",
                    params![Store::key(&s).unwrap(), body],
                )
                .unwrap();
            let result = db.node_chain_to_root_with_unindexed_leaf(&s, &hint, "root");
            if arm == 0 {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap().is_none());
            }
        }
        let mut db = Store::open(":memory:").unwrap();
        db.observe_node(&scope("other"), &ancestry_node("folder", "root"))
            .unwrap();
        assert!(
            db.node_chain_to_root_with_unindexed_leaf(&s, &hint, "root")
                .unwrap()
                .is_none()
        );
        db.observe_node(&s, &ancestry_node("folder", "missing"))
            .unwrap();
        assert!(
            db.node_chain_to_root_with_unindexed_leaf(&s, &hint, "root")
                .unwrap()
                .is_none()
        );
        db.observe_node(&s, &ancestry_node("folder", "file"))
            .unwrap();
        assert!(
            db.node_chain_to_root_with_unindexed_leaf(&s, &hint, "root")
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn unindexed_leaf_chain_shares_indexed_depth_limit() {
        for depth in [128, 129] {
            let mut db = Store::open(":memory:").unwrap();
            let s = scope("owner");
            let leaf = ancestry_node("file", "ancestor-0");
            for index in 0..depth - 1 {
                let parent = if index == depth - 2 {
                    "root".to_string()
                } else {
                    format!("ancestor-{}", index + 1)
                };
                db.observe_node(&s, &ancestry_node(&format!("ancestor-{index}"), &parent))
                    .unwrap();
            }
            let hinted = db
                .node_chain_to_root_with_unindexed_leaf(&s, &leaf, "root")
                .unwrap();
            assert_eq!(
                hinted.as_ref().map(Vec::len),
                (depth == 128).then_some(depth)
            );
            db.observe_node(&s, &leaf).unwrap();
            assert_eq!(db.node_chain_to_root(&s, "file", "root").unwrap(), hinted);
        }
    }
    #[test]
    fn interrupted_pages_resume_without_exposing_partial_tree() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.db");
        let s = scope("a");
        {
            let mut db = Store::open(&path).unwrap();
            db.begin(&s, false).unwrap();
            db.stage(&s, None, &page(vec![node("one")], false, "page2"))
                .unwrap();
            assert!(db.nodes(&s).unwrap().is_empty());
            assert!(db.cursor(&s).unwrap().is_none());
        }
        let mut db = Store::open(path).unwrap();
        let cursor = db.begin(&s, false).unwrap();
        assert_eq!(cursor, Some(Cursor("page2".into())));
        db.stage(
            &s,
            cursor.as_ref(),
            &page(vec![node("two")], true, "delta1"),
        )
        .unwrap();
        assert_eq!(db.nodes(&s).unwrap().len(), 2);
        assert_eq!(db.cursor(&s).unwrap(), Some(Cursor("delta1".into())));
    }

    #[test]
    fn full_snapshot_retries_staged_pages_and_replaces_only_on_completion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.db");
        let s = scope("snapshot");
        {
            let mut db = Store::open(&path).unwrap();
            assert_eq!(db.begin_snapshot(&s).unwrap(), None);
            db.stage(&s, None, &page(vec![node("old")], true, "round-one"))
                .unwrap();
            assert_eq!(db.begin_snapshot(&s).unwrap(), None);
            db.stage(&s, None, &page(vec![node("new")], false, "resume"))
                .unwrap();
            assert_eq!(db.nodes(&s).unwrap()[0].id, "old");
        }
        let mut db = Store::open(path).unwrap();
        let continuation = db.begin_snapshot(&s).unwrap();
        assert_eq!(continuation, Some(Cursor("resume".into())));
        assert_eq!(db.nodes(&s).unwrap()[0].id, "old");
        db.stage(
            &s,
            continuation.as_ref(),
            &page(vec![node("last")], true, "round-two"),
        )
        .unwrap();
        assert_eq!(
            db.nodes(&s)
                .unwrap()
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["last", "new"]
        );
        assert_eq!(db.cursor(&s).unwrap(), Some(Cursor("round-two".into())));
        assert_eq!(db.begin_snapshot(&s).unwrap(), None);
        assert_eq!(db.nodes(&s).unwrap().len(), 2);
    }

    #[test]
    fn visible_nodes_merge_foreground_observations_with_the_completed_baseline() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("visible");
        db.begin(&s, false).unwrap();
        db.stage(
            &s,
            None,
            &page(vec![node("updated"), node("removed")], true, "delta"),
        )
        .unwrap();

        let Change::Upsert(mut updated) = node("updated") else {
            unreachable!()
        };
        updated.name = "foreground".into();
        let ticket = db.node_observation(&s, "updated").unwrap();
        db.publish_node(&ticket, &updated).unwrap();

        let ticket = db.node_observation(&s, "removed").unwrap();
        db.publish_absence(&ticket).unwrap();

        let Change::Upsert(fresh) = node("fresh") else {
            unreachable!()
        };
        let ticket = db.node_observation(&s, "fresh").unwrap();
        db.publish_node(&ticket, &fresh).unwrap();

        let visible = db.visible_nodes(&s).unwrap();
        assert_eq!(
            visible
                .iter()
                .map(|node| (node.id.as_str(), node.name.as_str()))
                .collect::<Vec<_>>(),
            vec![("fresh", "fresh"), ("updated", "foreground")]
        );
        assert_eq!(db.nodes(&s).unwrap().len(), 2, "baseline stays intact");
    }
    #[test]
    fn reset_keeps_visible_baseline_until_complete_and_is_account_isolated() {
        let mut db = Store::open(":memory:").unwrap();
        let a = scope("a");
        let b = scope("b");
        for s in [&a, &b] {
            db.begin(s, false).unwrap();
            db.stage(s, None, &page(vec![node("old")], true, "v1"))
                .unwrap();
        }
        db.begin(&a, true).unwrap();
        db.stage(&a, None, &page(vec![node("new")], false, "p2"))
            .unwrap();
        assert_eq!(db.nodes(&a).unwrap()[0].id, "old");
        db.stage(&a, Some(&Cursor("p2".into())), &page(vec![], true, "v2"))
            .unwrap();
        assert_eq!(db.nodes(&a).unwrap()[0].id, "new");
        assert_eq!(db.nodes(&b).unwrap()[0].id, "old");
    }
    #[test]
    fn deletion_last_occurrence_and_out_of_order_protection() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("a");
        db.begin(&s, false).unwrap();
        db.stage(&s, None, &page(vec![node("one"), node("two")], true, "v1"))
            .unwrap();
        let cursor = db.begin(&s, false).unwrap();
        assert!(matches!(
            db.stage(&s, None, &page(vec![], true, "bad")),
            Err(StoreError::OutOfOrder)
        ));
        db.stage(
            &s,
            cursor.as_ref(),
            &page(
                vec![node("two"), Change::Delete { id: "two".into() }],
                true,
                "v2",
            ),
        )
        .unwrap();
        assert_eq!(db.nodes(&s).unwrap().len(), 1);
    }
    #[test]
    fn foreground_observations_survive_older_round_then_yield_to_next_complete_feed() {
        let mut db = Store::open(":memory:").unwrap();
        let scope = scope("a");
        db.begin(&scope, false).unwrap();
        let Change::Upsert(mut fresh) = node("item") else {
            unreachable!()
        };
        fresh.name = "new name".into();
        fresh.parent_id = Some("root".into());
        db.observe_directory(&scope, "root", &[fresh.clone()])
            .unwrap();
        db.stage(&scope, None, &page(vec![node("item")], true, "d1"))
            .unwrap();
        assert_eq!(db.node(&scope, "item").unwrap().unwrap().name, "new name");
        assert_eq!(db.children(&scope, "root").unwrap().unwrap(), vec![fresh]);
        let cursor = db.begin(&scope, false).unwrap();
        db.stage(
            &scope,
            cursor.as_ref(),
            &page(vec![Change::Delete { id: "item".into() }], true, "d2"),
        )
        .unwrap();
        assert!(db.node(&scope, "item").unwrap().is_none());
        assert!(db.children(&scope, "root").unwrap().unwrap().is_empty());
    }
    #[test]
    fn protecting_blocks_waits_for_a_writer_instead_of_failing_at_once() {
        // `protect_blocks` reads the pin and then deletes its rows. A DEFERRED
        // transaction that reads first takes a read lock and has to upgrade to
        // write, and SQLite answers an upgrade that collides with another
        // writer by returning BUSY **immediately**, bypassing the busy handler
        // -- the same behaviour `initial_wal` documents for journal-mode
        // changes. So this failed instantly rather than waiting its three
        // seconds, and a pin fetch reported "database is locked" to the person
        // halfway through. Seen twice in full check runs on 2026-09-16, made
        // frequent by connection pooling, which changed the timing rather than
        // the fault.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("db");
        // The pin exists before anything holds the lock, so the measurement
        // below is about `protect_blocks` and not about getting there.
        let mut waiting = Store::open(&path).unwrap();
        assert!(
            waiting
                .pin("account", "item", false, 10, 1_000_000)
                .expect("the pin itself must be taken")
                .is_ok(),
            "the budget must accept this pin, or the lock below is never reached"
        );
        let (release, released) = std::sync::mpsc::channel();
        let (entered, holding) = std::sync::mpsc::channel();
        std::thread::scope(|threads| {
            let blocking = path.clone();
            threads.spawn(move || {
                let mut blocker = Store::open(&blocking).unwrap();
                entered.send(()).unwrap();
                blocker.write_and_block(&released).unwrap();
            });
            holding.recv().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            let releasing = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(600));
                release.send(()).unwrap();
            });
            let started = std::time::Instant::now();
            waiting
                .protect_blocks("account", "item", &["block-key".to_owned()])
                .expect("protecting blocks must wait for the writer, not fail at once");
            assert!(
                started.elapsed() >= std::time::Duration::from_millis(400),
                "it did not wait at all, so it never met the lock this asserts about"
            );
            releasing.join().unwrap();
        });
    }

    #[test]
    fn a_writer_blocked_past_the_busy_timeout_waits_instead_of_failing() {
        // The recorded CI failure was a writer that exhausted SQLite's busy
        // timeout and reported SQLITE_BUSY, which the filesystem turns into an
        // I/O error for the application. Hold the write lock for longer than
        // that timeout and require the second writer to wait it out and succeed.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("db");
        Store::open(&path).unwrap();
        let (release, released) = std::sync::mpsc::channel();
        let (entered, holding) = std::sync::mpsc::channel();
        std::thread::scope(|threads| {
            let blocking = path.clone();
            threads.spawn(move || {
                let mut blocker = Store::open(&blocking).unwrap();
                entered.send(()).unwrap();
                blocker.write_and_block(&released).unwrap();
            });
            holding.recv().unwrap();
            // Give the blocker time to reach its transaction, then outlast the
            // timeout a lone SQLite waiter would give up on.
            std::thread::sleep(std::time::Duration::from_millis(200));
            let releasing = std::thread::spawn(move || {
                std::thread::sleep(BUSY_TIMEOUT + std::time::Duration::from_millis(500));
                release.send(()).unwrap();
            });
            let mut waiting = Store::open(&path).unwrap();
            let started = std::time::Instant::now();
            let Change::Upsert(item) = node("blocked-item") else {
                unreachable!()
            };
            waiting
                .observe_directory(&scope("account"), "parent", &[item])
                .expect("a blocked writer must wait, not fail");
            assert!(
                started.elapsed() > BUSY_TIMEOUT,
                "the writer did not actually wait out the timeout"
            );
            releasing.join().unwrap();
        });
    }

    #[test]
    fn a_blocked_inode_allocation_waits_instead_of_failing() {
        // Inode allocation is the namespace LOOKUP path and allocates once per
        // projected view: 750,441 times in one 500,000-file traversal. Left
        // outside the write queue it loses the same race every other writer was
        // moved out of, and SQLITE_BUSY reaches the application as an I/O error
        // from a plain stat.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("db");
        Store::open(&path).unwrap();
        let (release, released) = std::sync::mpsc::channel();
        let (entered, holding) = std::sync::mpsc::channel();
        std::thread::scope(|threads| {
            let blocking = path.clone();
            threads.spawn(move || {
                let mut blocker = Store::open(&blocking).unwrap();
                entered.send(()).unwrap();
                blocker.write_and_block(&released).unwrap();
            });
            holding.recv().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            let releasing = std::thread::spawn(move || {
                std::thread::sleep(BUSY_TIMEOUT + std::time::Duration::from_millis(500));
                release.send(()).unwrap();
            });
            let mut waiting = Store::open(&path).unwrap();
            let started = std::time::Instant::now();
            let allocated = waiting
                .inode("content-inode-v1:blocked")
                .expect("a blocked inode allocation must wait, not fail");
            assert!(
                started.elapsed() > BUSY_TIMEOUT,
                "the allocation did not actually wait out the timeout"
            );
            // The same key must keep its number, and a new key must not reuse it.
            assert_eq!(
                waiting.inode("content-inode-v1:blocked").unwrap(),
                allocated
            );
            assert_ne!(waiting.inode("content-inode-v1:other").unwrap(), allocated);
            releasing.join().unwrap();
        });
    }

    #[test]
    fn one_database_has_one_write_queue_and_separate_databases_have_separate_ones() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("db");
        let second = temp.path().join("other");
        Store::open(&first).unwrap();
        Store::open(&second).unwrap();
        let a = Store::open(&first).unwrap();
        let b = Store::open(&first).unwrap();
        let elsewhere = Store::open(&second).unwrap();
        assert!(
            Arc::ptr_eq(&a.gate, &b.gate),
            "two connections to one database must share a queue"
        );
        assert!(
            !Arc::ptr_eq(&a.gate, &elsewhere.gate),
            "separate databases must not serialise against each other"
        );
        // The same database reached through a different spelling of its path is
        // still the same database, so it must resolve to the same queue.
        let indirect = Store::open(temp.path().join(".").join("db")).unwrap();
        assert!(Arc::ptr_eq(&a.gate, &indirect.gate));
        // A queue is retired once nothing holds it, so the registry cannot grow
        // without bound across a long-lived process.
        drop((a, b, indirect));
        let reopened = Store::open(&first).unwrap();
        assert!(!Arc::ptr_eq(&reopened.gate, &elsewhere.gate));
    }

    #[test]
    fn heavy_concurrent_writers_all_complete_without_a_busy_failure() {
        // Eight writers of two hundred transactions each, four times the
        // contention of the recorded CI failure. This checks that concurrency
        // preserves every listing; it does NOT discriminate the write queue,
        // because six runs under four competing fsync writers passed both with
        // and without it. The queue's own gate is the deterministic test above.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("db");
        Store::open(&path).unwrap();
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|threads| {
            let workers: Vec<_> = (0..8)
                .map(|worker| {
                    let path = &path;
                    let start = &start;
                    threads.spawn(move || -> Result<()> {
                        let mut db = Store::open(path)?;
                        let s = scope(&format!("account-{worker}"));
                        let parent = format!("parent-{worker}");
                        start.wait();
                        for generation in 0..200 {
                            let Change::Upsert(mut item) = node(&format!("item-{worker}")) else {
                                unreachable!()
                            };
                            item.name = format!("revision-{generation}");
                            item.parent_id = Some(parent.clone());
                            assert!(db.observe_directory(&s, &parent, &[item])?);
                        }
                        Ok(())
                    })
                })
                .collect();
            let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
            assert!(
                results.iter().all(Result::is_ok),
                "a writer failed instead of waiting: {results:?}"
            );
        });
        let db = Store::open(&path).unwrap();
        for worker in 0..8 {
            let items = db
                .children(
                    &scope(&format!("account-{worker}")),
                    &format!("parent-{worker}"),
                )
                .unwrap()
                .unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].name, "revision-199");
        }
    }

    #[test]
    fn concurrent_observations_and_delta_commits_preserve_all_completed_listings() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("db");
        Store::open(&path).unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|threads| {
            let workers: Vec<_> = (0..4)
                .map(|worker| {
                    let path = &path;
                    let start = &start;
                    threads.spawn(move || -> Result<()> {
                        let mut db = Store::open(path)?;
                        start.wait();
                        let s = scope(&format!("account-{worker}"));
                        let parent = format!("parent-{worker}");
                        for generation in 0..100 {
                            let Change::Upsert(mut item) = node(&format!("item-{worker}")) else {
                                unreachable!()
                            };
                            item.name = format!("revision-{generation}");
                            item.parent_id = Some(parent.clone());
                            if worker % 2 == 0 {
                                assert!(db.observe_directory(&s, &parent, &[item])?);
                            } else {
                                let cursor = db.begin(&s, false)?;
                                db.stage(
                                    &s,
                                    cursor.as_ref(),
                                    &page(
                                        vec![Change::Upsert(item)],
                                        true,
                                        &format!("delta-{generation}"),
                                    ),
                                )?;
                            }
                        }
                        Ok(())
                    })
                })
                .collect();
            let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
            assert!(results.iter().all(Result::is_ok), "{results:?}");
        });
        let db = Store::open(path).unwrap();
        for worker in 0..4 {
            let items = db
                .children(
                    &scope(&format!("account-{worker}")),
                    &format!("parent-{worker}"),
                )
                .unwrap()
                .unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].name, "revision-99");
        }
    }
    #[test]
    fn unrelated_delta_keeps_fresh_directory_until_an_actual_item_change() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("a");
        db.begin(&s, false).unwrap();
        db.stage(&s, None, &page(vec![node("item")], true, "d1"))
            .unwrap();
        let Change::Upsert(mut fresh) = node("item") else {
            unreachable!()
        };
        fresh.name = "fresh name".into();
        fresh.parent_id = Some("root".into());
        assert!(db.observe_directory(&s, "root", &[fresh.clone()]).unwrap());
        // An unchanged background check must not trigger a filesystem reload
        // which could indefinitely renew its own directory-activity lease.
        assert!(!db.observe_directory(&s, "root", &[fresh.clone()]).unwrap());
        for changes in [vec![], vec![node("unrelated")]] {
            let cursor = db.begin(&s, false).unwrap();
            db.stage(&s, cursor.as_ref(), &page(changes, true, "d2"))
                .unwrap();
            assert_eq!(db.node(&s, "item").unwrap(), Some(fresh.clone()));
            assert_eq!(db.children(&s, "root").unwrap(), Some(vec![fresh.clone()]));
        }
        fresh.name = "moved".into();
        fresh.parent_id = Some("other".into());
        let cursor = db.begin(&s, false).unwrap();
        db.stage(
            &s,
            cursor.as_ref(),
            &page(vec![Change::Upsert(fresh.clone())], true, "d3"),
        )
        .unwrap();
        assert!(db.children(&s, "root").unwrap().unwrap().is_empty());
        assert_eq!(db.children(&s, "other").unwrap(), Some(vec![fresh.clone()]));
        assert_eq!(db.node(&s, "item").unwrap(), Some(fresh));
    }
    #[test]
    fn cached_inode_batch_stays_readable_while_another_connection_holds_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.db");
        let keys = vec!["directory".into(), "file".into(), "directory".into()];
        let mut reader = Store::open(&path).unwrap();
        let expected = reader.inodes(&keys).unwrap();
        let writer = Store::open(&path).unwrap();
        writer.db.execute_batch("BEGIN IMMEDIATE").unwrap();
        // The writer stays reserved through the assertion. This is independent
        // of scheduling speed: a cached listing must not request that lock.
        assert_eq!(reader.inodes(&keys).unwrap(), expected);
        assert!(reader.inodes(&[]).unwrap().is_empty());
        writer.db.execute_batch("ROLLBACK").unwrap();
    }

    #[test]
    fn concurrent_inode_batches_keep_cached_and_new_keys_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.db");
        let cached = Store::open(&path).unwrap().inode("cached").unwrap();
        let start = std::sync::Arc::new(std::sync::Barrier::new(4));
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                let path = path.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    let mut store = Store::open(path).unwrap();
                    let keys = vec![
                        "cached".into(),
                        "shared".into(),
                        format!("worker-{worker}"),
                        "shared".into(),
                    ];
                    start.wait();
                    let inodes = store.inodes(&keys).unwrap();
                    assert_eq!(store.inodes(&keys).unwrap(), inodes);
                    inodes
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        for ids in &results {
            assert_eq!(ids[0], cached);
            assert_eq!(ids[1], results[0][1]);
            assert_eq!(ids[1], ids[3]);
            assert_ne!(ids[1], cached);
            assert_ne!(ids[2], ids[1]);
        }
        assert_eq!(
            results
                .iter()
                .map(|ids| ids[2])
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
    }

    #[test]
    fn persistent_inode_batch_is_stable_and_shortcut_projection_is_scope_isolated() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("db");
        let keys = vec![
            "a/drive/item".into(),
            "a/alias/item".into(),
            "b/drive/item".into(),
        ];
        let first = Store::open(&path).unwrap().inodes(&keys).unwrap();
        assert_eq!(
            first
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3
        );
        assert_eq!(Store::open(&path).unwrap().inodes(&keys).unwrap(), first);
    }
    #[test]
    fn shortcut_discovery_uses_reachable_subtrees_and_stops_at_parent_cycles() {
        let mut db = Store::open(":memory:").unwrap();
        let scope = scope("a");
        let mut changes = vec![];
        for (id, parent, target) in [
            ("root", None, false),
            ("inside", Some("root"), true),
            ("outside", Some("other"), true),
            ("loop-a", Some("loop-b"), true),
            ("loop-b", Some("loop-a"), false),
        ] {
            let Change::Upsert(mut item) = node(id) else {
                unreachable!()
            };
            item.parent_id = parent.map(str::to_owned);
            if target {
                item.kind = NodeKind::Shortcut;
                item.target = Some(Box::new(cirrove_core::RemoteRef {
                    collection: "library".into(),
                    item: "shared".into(),
                    kind: Some(NodeKind::Folder),
                }));
            }
            changes.push(Change::Upsert(item));
        }
        db.begin(&scope, false).unwrap();
        db.stage(&scope, None, &page(changes, true, "d1")).unwrap();
        assert_eq!(
            db.shortcuts_under(&scope, "root")
                .unwrap()
                .iter()
                .map(|n| n.id.as_str())
                .collect::<Vec<_>>(),
            vec!["inside"]
        );
        assert_eq!(db.shortcuts_under(&scope, "loop-a").unwrap().len(), 1);
    }

    fn shortcut(id: &str, parent: &str) -> Node {
        Node {
            kind: NodeKind::Shortcut,
            target: Some(Box::new(cirrove_core::RemoteRef {
                collection: "library".into(),
                item: "shared".into(),
                kind: Some(NodeKind::Folder),
            })),
            ..ancestry_node(id, parent)
        }
    }

    #[test]
    fn shortcut_discovery_follows_foreground_only_ancestry() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("owner");
        let mut root = ancestry_node("root", "unused");
        root.parent_id = None;
        db.begin(&s, false).unwrap();
        db.stage(&s, None, &page(vec![Change::Upsert(root)], true, "delta"))
            .unwrap();
        db.observe_node(&s, &ancestry_node("folder", "root"))
            .unwrap();
        let link = shortcut("link", "folder");
        db.observe_node(&s, &link).unwrap();
        assert_eq!(db.shortcuts_under(&s, "root").unwrap(), vec![link]);
    }

    #[test]
    fn shortcut_discovery_hides_absent_and_superseded_baseline_rows() {
        let mut db = Store::open(":memory:").unwrap();
        let s = scope("owner");
        let changes = [
            shortcut("deleted", "root"),
            shortcut("converted", "root"),
            shortcut("moved", "folder"),
            ancestry_node("folder", "root"),
            shortcut("hidden", "missing"),
            ancestry_node("missing", "root"),
        ]
        .map(Change::Upsert);
        db.begin(&s, false).unwrap();
        db.stage(&s, None, &page(changes.into(), true, "delta"))
            .unwrap();
        for id in ["deleted", "missing"] {
            let ticket = db.node_observation(&s, id).unwrap();
            db.publish_absence(&ticket).unwrap();
        }
        db.observe_node(&s, &ancestry_node("converted", "root"))
            .unwrap();
        db.observe_node(&s, &ancestry_node("folder", "elsewhere"))
            .unwrap();
        assert!(db.shortcuts_under(&s, "root").unwrap().is_empty());
        assert_eq!(
            db.shortcuts_under(&s, "elsewhere").unwrap(),
            vec![shortcut("moved", "folder")]
        );
        assert!(db.shortcuts_under(&s, "missing").unwrap().is_empty());
    }

    #[test]
    fn shortcut_discovery_uses_indexed_seeds_and_foreground_ancestor_lookups() {
        let db = Store::open(":memory:").unwrap();
        let plan = db
            .db
            .prepare(&format!("EXPLAIN QUERY PLAN {SHORTCUTS_UNDER}"))
            .unwrap()
            .query_map(
                params![Store::key(&scope("owner")).unwrap(), "root"],
                |row| row.get::<_, String>(3),
            )
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            plan.iter().any(|line| line.contains("node_shortcuts")),
            "{plan:?}"
        );
        for line in &plan {
            if matches!(line.split_whitespace().nth(1), Some("n" | "nodes")) {
                assert!(
                    line.contains("node_shortcuts") || line.contains("(scope=? AND id=?)"),
                    "{line}"
                );
            }
        }
        let walk = plan
            .iter()
            .skip_while(|line| !line.contains("RECURSIVE STEP"));
        for table in ["observed", "nodes", "observed_absent"] {
            let lookup = format!("sqlite_autoindex_{table}_1 (scope=? AND id=?)");
            assert!(
                walk.clone().any(|line| line.contains(&lookup)),
                "missing indexed {table} ancestor lookup"
            );
        }
    }

    #[test]
    fn shortcut_discovery_work_does_not_scale_with_unrelated_regular_files() {
        let mut db = Store::open(":memory:").unwrap();
        let scope = scope("large-library");
        let mut changes = Vec::new();
        for i in 0..20_000 {
            let Change::Upsert(mut item) = node(&format!("file-{i}")) else {
                unreachable!()
            };
            item.parent_id = Some("root".into());
            changes.push(Change::Upsert(item));
        }
        changes.push(Change::Upsert(shortcut("link", "root")));
        db.begin(&scope, false).unwrap();
        db.stage(&scope, None, &page(changes, true, "delta"))
            .unwrap();
        let mut statement = db.db.prepare(SHORTCUTS_UNDER).unwrap();
        let results = statement
            .query_map(params![Store::key(&scope).unwrap(), "root"], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(results.len(), 1);
        // Count SQLite VM work rather than assert a wall-clock benchmark.
        assert!(statement.get_status(rusqlite::StatementStatus::VmStep) < 2_000);
        assert_eq!(
            statement.get_status(rusqlite::StatementStatus::FullscanStep),
            0
        );
    }

    #[test]
    fn shortcut_index_migration_preserves_existing_metadata_and_cursor() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("metadata.db");
        let scope = scope("migration");
        {
            let mut db = Store::open(&path).unwrap();
            db.begin(&scope, false).unwrap();
            db.stage(&scope, None, &page(vec![node("preserved")], true, "delta"))
                .unwrap();
            db.db
                .execute_batch("DROP INDEX node_shortcuts;
                    ALTER TABLE directories ADD COLUMN body TEXT NOT NULL DEFAULT '[]';
                    DROP TABLE directory_entries; DROP INDEX node_parent_name; DROP INDEX observed_parent_name;
                    PRAGMA user_version=2;")
                .unwrap();
        }
        let db = Store::open(path).unwrap();
        assert_eq!(db.nodes(&scope).unwrap()[0].id, "preserved");
        assert_eq!(db.cursor(&scope).unwrap(), Some(Cursor("delta".into())));
        assert_eq!(
            db.db
                .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        assert_eq!(
            db.db
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name='node_shortcuts'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
    }

    fn native_handoff_nodes() -> (Scope, Node, Node, Node) {
        let scope = Scope {
            account: "native-store-owner".into(),
            provider: "icloud".into(),
            collection: "drive".into(),
        };
        let original = Node {
            id: "FILE::com.apple.CloudDocs::A-original".into(),
            parent_id: Some("FOLDER::com.apple.CloudDocs::owned".into()),
            name: "Owned.numbers".into(),
            kind: NodeKind::Folder,
            size: 17,
            modified_unix: 1,
            etag: Some("original-etag".into()),
            content_version: None,
            target: None,
            package: true,
        };
        let current = Node {
            id: "FILE::com.apple.CloudDocs::Z-current".into(),
            size: 29,
            modified_unix: 2,
            etag: Some("current-etag".into()),
            ..original.clone()
        };
        let backup = Node {
            parent_id: Some("FOLDER::com.apple.CloudDocs::TRASH_ROOT".into()),
            modified_unix: 2,
            etag: Some("backup-etag".into()),
            ..original.clone()
        };
        (scope, original, current, backup)
    }

    #[test]
    fn native_handoff_atomic_visibility_preserves_cursor_and_stales_both_identity_tickets() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("metadata.db");
        let mut db = Store::open(&path).unwrap();
        let (scope, original, current, backup) = native_handoff_nodes();
        let parent = original.parent_id.as_deref().unwrap();
        // Another same-name identity must survive: this is not a name dedup.
        let unrelated = Node {
            id: "FILE::com.apple.CloudDocs::ZZ-unrelated".into(),
            etag: Some("unrelated-etag".into()),
            ..original.clone()
        };
        db.begin(&scope, false).unwrap();
        db.stage(
            &scope,
            None,
            &page(
                vec![
                    Change::Upsert(original.clone()),
                    Change::Upsert(current.clone()),
                    Change::Upsert(unrelated.clone()),
                ],
                true,
                "completed-native-cursor",
            ),
        )
        .unwrap();
        db.observe_directory(
            &scope,
            parent,
            &[original.clone(), current.clone(), unrelated.clone()],
        )
        .unwrap();
        let indexed_before = db.nodes(&scope).unwrap();
        let cursor_before = db.cursor(&scope).unwrap();
        assert_eq!(
            cursor_before,
            Some(Cursor("completed-native-cursor".into()))
        );
        assert_eq!(
            db.child(&scope, parent, &original.name).unwrap(),
            Some(Some(original.clone()))
        );
        let old_ticket = db.node_observation(&scope, &original.id).unwrap();
        let current_ticket = db.node_observation(&scope, &current.id).unwrap();
        let parent_ticket = db.directory_observation(&scope, parent).unwrap();
        let trash_ticket = db
            .directory_observation(&scope, backup.parent_id.as_deref().unwrap())
            .unwrap();
        assert!(
            db.publish_native_handoff(&scope, &original, &current, &backup)
                .unwrap()
        );
        assert_eq!(db.node(&scope, &original.id).unwrap(), Some(backup.clone()));
        assert_eq!(db.node(&scope, &current.id).unwrap(), Some(current.clone()));
        assert_eq!(
            db.node(&scope, &unrelated.id).unwrap(),
            Some(unrelated.clone())
        );
        assert_eq!(
            db.children(&scope, parent).unwrap(),
            Some(vec![current.clone(), unrelated.clone()])
        );
        assert_eq!(
            db.child(&scope, parent, &original.name).unwrap(),
            Some(Some(current.clone()))
        );
        let key = Store::key(&scope).unwrap();
        let revision = |id: &str| {
            db.db
                .query_row(
                    "SELECT source_revision FROM observed WHERE scope=?1 AND id=?2",
                    params![key, id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
        };
        assert_eq!(revision(&original.id), revision(&current.id));
        assert_eq!(
            revision(&current.id),
            observations::clock(&db.db).unwrap().1
        );
        assert_eq!(db.nodes(&scope).unwrap(), indexed_before);
        assert_eq!(db.cursor(&scope).unwrap(), cursor_before);
        assert!(
            matches!(db.publish_node(&old_ticket, &original).unwrap(), ObservationResult::Superseded(Some(ref node)) if node == &backup)
        );
        assert!(
            matches!(db.publish_node(&current_ticket, &current).unwrap(), ObservationResult::Superseded(Some(ref node)) if node == &current)
        );
        assert!(matches!(
            db.publish_directory(
                &parent_ticket,
                &[original.clone(), current.clone(), unrelated.clone()]
            )
            .unwrap(),
            ObservationResult::Superseded(_)
        ));
        assert!(matches!(
            db.publish_directory(&trash_ticket, &[]).unwrap(),
            ObservationResult::Superseded(_)
        ));
        let settled_clock = observations::clock(&db.db).unwrap();
        drop(db);
        let mut db = Store::open(&path).unwrap();
        assert!(
            db.publish_native_handoff(&scope, &original, &current, &backup)
                .unwrap()
        );
        assert_eq!(observations::clock(&db.db).unwrap(), settled_clock);
        assert_eq!(db.cursor(&scope).unwrap(), cursor_before);
        assert_eq!(
            db.child(&scope, parent, &original.name).unwrap(),
            Some(Some(current))
        );
        assert_eq!(db.node(&scope, &original.id).unwrap(), Some(backup));
    }

    #[test]
    fn native_handoff_unknown_identity_and_foreign_account_do_not_partially_publish() {
        for missing_current in [true, false] {
            let mut db = Store::open(":memory:").unwrap();
            let (scope, original, current, backup) = native_handoff_nodes();
            let known = if missing_current { &original } else { &current };
            db.observe_node(&scope, known).unwrap();
            if missing_current {
                // This complete parent view existed before the new B identity.
                // Absence from it is not a newer exact-ID negative observation.
                db.observe_directory(
                    &scope,
                    original.parent_id.as_deref().unwrap(),
                    std::slice::from_ref(&original),
                )
                .unwrap();
            }
            let clock = observations::clock(&db.db).unwrap();
            assert!(
                !db.publish_native_handoff(&scope, &original, &current, &backup)
                    .unwrap()
            );
            assert_eq!(observations::clock(&db.db).unwrap(), clock);
            assert_eq!(db.node(&scope, &known.id).unwrap(), Some(known.clone()));
            assert_eq!(
                db.node(
                    &scope,
                    if missing_current {
                        &current.id
                    } else {
                        &original.id
                    }
                )
                .unwrap(),
                None
            );
            let foreign = Scope {
                account: "another-account".into(),
                ..scope.clone()
            };
            assert!(
                !db.publish_native_handoff(&foreign, &original, &current, &backup)
                    .unwrap()
            );
            assert_eq!(observations::clock(&db.db).unwrap(), clock);
            assert!(db.node(&foreign, &original.id).unwrap().is_none());
            assert!(db.node(&foreign, &current.id).unwrap().is_none());
        }
    }

    #[test]
    fn native_handoff_preserves_newer_original_and_current_observations() {
        for newer_current in [false, true] {
            let mut db = Store::open(":memory:").unwrap();
            let (scope, original, current, backup) = native_handoff_nodes();
            db.observe_directory(
                &scope,
                original.parent_id.as_deref().unwrap(),
                &[original.clone(), current.clone()],
            )
            .unwrap();
            let newer = Node {
                parent_id: Some("FOLDER::com.apple.CloudDocs::external".into()),
                name: "Externally moved.numbers".into(),
                etag: Some("independent-newer-etag".into()),
                ..if newer_current {
                    current.clone()
                } else {
                    original.clone()
                }
            };
            let expected_original = if newer_current {
                backup.clone()
            } else {
                newer.clone()
            };
            db.observe_node(&scope, &newer).unwrap();
            assert!(
                db.publish_native_handoff(&scope, &original, &current, &backup)
                    .unwrap()
            );
            assert_eq!(db.node(&scope, &newer.id).unwrap(), Some(newer));
            assert_eq!(
                db.node(&scope, &original.id).unwrap(),
                Some(expected_original)
            );
            if !newer_current {
                assert_eq!(db.node(&scope, &current.id).unwrap(), Some(current));
            }
        }
    }

    #[test]
    fn native_handoff_preserves_negative_observations_without_resurrection() {
        for absent_current in [false, true] {
            let mut db = Store::open(":memory:").unwrap();
            let (scope, original, current, backup) = native_handoff_nodes();
            db.observe_directory(
                &scope,
                original.parent_id.as_deref().unwrap(),
                &[original.clone(), current.clone()],
            )
            .unwrap();
            let absent = if absent_current { &current } else { &original };
            let ticket = db.node_observation(&scope, &absent.id).unwrap();
            db.publish_absence(&ticket).unwrap();
            assert!(
                db.publish_native_handoff(&scope, &original, &current, &backup)
                    .unwrap()
            );
            assert_eq!(db.node(&scope, &absent.id).unwrap(), None);
            if absent_current {
                assert_eq!(db.node(&scope, &original.id).unwrap(), Some(backup));
            } else {
                assert_eq!(db.node(&scope, &current.id).unwrap(), Some(current));
            }
        }
    }

    #[test]
    fn native_handoff_preserves_complete_directory_exclusion_and_later_positive_view() {
        let mut db = Store::open(":memory:").unwrap();
        let (scope, original, current, backup) = native_handoff_nodes();
        let parent = original.parent_id.as_deref().unwrap();
        db.observe_directory(&scope, parent, &[original.clone(), current.clone()])
            .unwrap();
        db.observe_directory(&scope, parent, std::slice::from_ref(&current))
            .unwrap();
        let clock = observations::clock(&db.db).unwrap();
        assert!(
            db.publish_native_handoff(&scope, &original, &current, &backup)
                .unwrap()
        );
        assert_eq!(observations::clock(&db.db).unwrap(), clock);
        assert!(db.node(&scope, &original.id).unwrap().is_none());
        assert_eq!(
            db.children(&scope, parent).unwrap(),
            Some(vec![current.clone()])
        );
        // A later real listing clears the older negative observation. Only
        // then may the exact receipt move that re-observed original identity.
        db.observe_directory(&scope, parent, &[original.clone(), current.clone()])
            .unwrap();
        assert!(
            db.publish_native_handoff(&scope, &original, &current, &backup)
                .unwrap()
        );
        assert_eq!(db.children(&scope, parent).unwrap(), Some(vec![current]));
        assert_eq!(db.node(&scope, &original.id).unwrap(), Some(backup));
    }

    #[test]
    fn native_handoff_rejects_invalid_scope_and_native_tuple_without_metadata_changes() {
        for alteration in 0..13 {
            let mut db = Store::open(":memory:").unwrap();
            let (mut scope, mut original, mut current, mut backup) = native_handoff_nodes();
            let real_scope = scope.clone();
            let real_original = original.clone();
            let real_current = current.clone();
            db.observe_directory(
                &real_scope,
                original.parent_id.as_deref().unwrap(),
                &[original.clone(), current.clone()],
            )
            .unwrap();
            let clock = observations::clock(&db.db).unwrap();
            match alteration {
                0 => scope.provider = "foreign-provider".into(),
                1 => scope.collection = "foreign-collection".into(),
                2 => backup.parent_id = original.parent_id.clone(),
                3 => current.id = original.id.clone(),
                4 => backup.id = "FILE::com.apple.CloudDocs::foreign".into(),
                5 => original.package = false,
                6 => current.kind = NodeKind::File,
                7 => backup.package = false,
                8 => current.content_version = Some("unexpected-content-version".into()),
                9 => current.name = "Foreign.numbers".into(),
                10 => current.parent_id = Some("FOLDER::com.apple.CloudDocs::foreign".into()),
                11 => backup.size += 1,
                12 => backup.etag = Some("*".into()),
                _ => unreachable!(),
            }
            assert!(
                matches!(
                    db.publish_native_handoff(&scope, &original, &current, &backup),
                    Err(StoreError::OutOfOrder)
                ),
                "invalid native tuple {alteration}"
            );
            assert_eq!(observations::clock(&db.db).unwrap(), clock);
            assert_eq!(
                db.node(&real_scope, &real_original.id).unwrap(),
                Some(real_original.clone())
            );
            assert_eq!(
                db.node(&real_scope, &real_current.id).unwrap(),
                Some(real_current.clone())
            );
            assert_eq!(
                db.children(&real_scope, real_original.parent_id.as_deref().unwrap())
                    .unwrap(),
                Some(vec![real_original, real_current])
            );
        }
    }

    #[test]
    fn native_handoff_does_not_change_ordinary_file_publication_semantics() {
        let mut db = Store::open(":memory:").unwrap();
        let (scope, original, current, backup) = native_handoff_nodes();
        let ordinary = |node: Node| Node {
            kind: NodeKind::File,
            package: false,
            ..node
        };
        let original = ordinary(original);
        let current = ordinary(current);
        let backup = ordinary(backup);
        db.observe_directory(
            &scope,
            original.parent_id.as_deref().unwrap(),
            &[original.clone(), current.clone()],
        )
        .unwrap();
        let clock = observations::clock(&db.db).unwrap();
        assert!(
            db.publish_native_handoff(&scope, &original, &current, &backup)
                .is_err()
        );
        assert_eq!(observations::clock(&db.db).unwrap(), clock);
        assert!(
            db.publish_ordinary_handoff_backup(&scope, &original, &current, &backup)
                .unwrap()
        );
        assert_eq!(db.node(&scope, &original.id).unwrap(), Some(backup));
        assert_eq!(db.node(&scope, &current.id).unwrap(), Some(current));
    }

    #[test]
    fn native_handoff_unknown_original_in_complete_current_directory_requires_exact_observation() {
        let mut db = Store::open(":memory:").unwrap();
        let (scope, original, current, backup) = native_handoff_nodes();
        let parent = original.parent_id.as_deref().unwrap();
        // A completed current-directory view never observed the original ID.
        // Its absence from that view is not an exact-ID negative observation.
        db.observe_directory(&scope, parent, std::slice::from_ref(&current))
            .unwrap();
        assert_eq!(db.node(&scope, &original.id).unwrap(), None);
        assert_eq!(db.node(&scope, &current.id).unwrap(), Some(current.clone()));
        let key = Store::key(&scope).unwrap();
        assert_eq!(
            db.db
                .query_row(
                    "SELECT count(*) FROM observed_absent WHERE scope=?1 AND id=?2",
                    params![key, original.id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap(),
            0
        );
        let clock = observations::clock(&db.db).unwrap();
        let completed = db
            .publish_native_handoff(&scope, &original, &current, &backup)
            .unwrap();
        // Preserve both the metadata and its frontier before the desired endpoint.
        assert_eq!(observations::clock(&db.db).unwrap(), clock);
        assert_eq!(db.node(&scope, &original.id).unwrap(), None);
        assert_eq!(db.node(&scope, &current.id).unwrap(), Some(current.clone()));
        assert_eq!(
            db.children(&scope, parent).unwrap(),
            Some(vec![current.clone()])
        );
        assert!(
            !completed,
            "a missing directory member cannot certify the unknown original's Trash publication"
        );

        // A subsequent exact-ID provider observation, outside the CAS, supplies
        // the current Trash location. The same receipt then settles idempotently.
        db.observe_node(&scope, &backup).unwrap();
        let settled_clock = observations::clock(&db.db).unwrap();
        assert!(
            db.publish_native_handoff(&scope, &original, &current, &backup)
                .unwrap()
        );
        assert_eq!(observations::clock(&db.db).unwrap(), settled_clock);
        assert_eq!(db.node(&scope, &original.id).unwrap(), Some(backup));
        assert_eq!(db.node(&scope, &current.id).unwrap(), Some(current.clone()));
        assert_eq!(db.children(&scope, parent).unwrap(), Some(vec![current]));
    }

    #[cfg(unix)]
    #[test]
    fn store_creates_database_file_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("metadata.db");
        let _store = Store::open(&path).unwrap();
        let mode = std::fs::symlink_metadata(&path)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o077,
            0,
            "metadata.db must not grant group or world permissions (got {:o})",
            mode & 0o777
        );
    }

    #[cfg(target_os = "linux")]
    fn process_holds_posix_lock_on_inode(ino: u64) -> bool {
        let pid = std::process::id();
        let needle_pid = format!(" {pid} ");
        let needle_ino = format!(":{ino} ");
        let expected_ino_line = format!("ino:\t{ino}");
        let Ok(entries) = std::fs::read_dir("/proc/self/fdinfo") else {
            return false;
        };
        for entry in entries.flatten() {
            // Reading procfs fdinfo inspects only that descriptor's inode lock list
            // without opening or closing the underlying SQLite file, avoiding both
            // POSIX close-drops-locks semantics and /proc/locks seq_file page races.
            let Ok(info) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            if !info
                .lines()
                .any(|line| line.trim_end() == expected_ino_line)
            {
                continue;
            }
            if info.lines().any(|line| {
                line.starts_with("lock:\t")
                    && line.contains("POSIX")
                    && line.contains(&needle_pid)
                    && line.contains(&needle_ino)
            }) {
                return true;
            }
        }
        false
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn second_store_open_preserves_sqlite_posix_locks_and_blocks_db_is_private() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("metadata.db");
        let first = Store::open(&path).unwrap();
        let ino = std::fs::symlink_metadata(&path).unwrap().ino();
        assert!(
            process_holds_posix_lock_on_inode(ino),
            "first Store::open must hold SQLite's WAL DMS POSIX lock on metadata.db"
        );
        let second = Store::open(&path).unwrap();
        assert!(
            process_holds_posix_lock_on_inode(ino),
            "opening a second Store connection must not close a descriptor that drops SQLite's POSIX lock"
        );
        drop((second, first));

        let blocks_path = temp.path().join("blocks.db");
        let _blocks = crate::blocks::BlockIndex::open(&blocks_path).unwrap();
        let blocks_mode = std::fs::symlink_metadata(&blocks_path)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            blocks_mode & 0o077,
            0,
            "blocks.db must also be owner-only (got {:o})",
            blocks_mode & 0o777
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn preexisting_wal_and_shm_are_tightened_to_owner_only_without_dropping_posix_locks() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        let has_posix_lock = process_holds_posix_lock_on_inode;
        let assert_private = |p: &Path| {
            let mode = std::fs::symlink_metadata(p).unwrap().permissions().mode();
            assert_eq!(
                mode & 0o077,
                0,
                "{} must be owner-only 0600 (got {:o})",
                p.display(),
                mode & 0o777
            );
        };

        let temp = tempfile::tempdir().unwrap();

        // 1. Seed an authentic uncheckpointed WAL snapshot of metadata.db (+ -wal and -shm),
        // then chmod all three to 0644 to simulate an unclean 0.5.0 exit before upgrade.
        let seed_dir = temp.path().join("seed-store");
        std::fs::create_dir_all(&seed_dir).unwrap();
        let seed_db = seed_dir.join("metadata.db");
        let upgrade_dir = temp.path().join("upgrade-store");
        std::fs::create_dir_all(&upgrade_dir).unwrap();
        let path = upgrade_dir.join("metadata.db");
        let wal = upgrade_dir.join("metadata.db-wal");
        let shm = upgrade_dir.join("metadata.db-shm");

        let seeded_inode = {
            let mut seed = Store::open(&seed_db).unwrap();
            let allocated = seed.inode("unclean-upgrade-item").unwrap();
            for suffix in ["", "-wal", "-shm"] {
                std::fs::copy(
                    seed_dir.join(format!("metadata.db{suffix}")),
                    upgrade_dir.join(format!("metadata.db{suffix}")),
                )
                .unwrap();
            }
            allocated
        };

        for file in [&path, &wal, &shm] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                std::fs::symlink_metadata(file)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o644
            );
        }

        let mut first = Store::open(&path).unwrap();
        for file in [&path, &wal, &shm] {
            assert_private(file);
        }
        assert_eq!(first.inode("unclean-upgrade-item").unwrap(), seeded_inode);

        // 2. While `first` holds SQLite's POSIX fcntl lock, loosen -wal and -shm to 0644
        // and verify a second Store::open tightens both without dropping the POSIX lock.
        let db_ino = std::fs::symlink_metadata(&path).unwrap().ino();
        assert!(
            has_posix_lock(db_ino),
            "first Store must hold SQLite's WAL DMS POSIX lock on metadata.db"
        );
        for file in [&path, &wal, &shm] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let second = Store::open(&path).unwrap();
        for file in [&path, &wal, &shm] {
            assert_private(file);
        }
        assert!(
            has_posix_lock(db_ino),
            "tightening metadata.db-wal/-shm on second Store::open must never drop SQLite's POSIX lock"
        );
        drop((second, first));

        // 3. Same upgrade and active-lock guarantees for BlockIndex::open (blocks.db-wal/-shm).
        let seed_blocks_dir = temp.path().join("seed-blocks");
        std::fs::create_dir_all(&seed_blocks_dir).unwrap();
        let seed_blocks_db = seed_blocks_dir.join("blocks.db");
        let upgrade_blocks_dir = temp.path().join("upgrade-blocks");
        std::fs::create_dir_all(&upgrade_blocks_dir).unwrap();
        let blocks_path = upgrade_blocks_dir.join("blocks.db");
        let blocks_wal = upgrade_blocks_dir.join("blocks.db-wal");
        let blocks_shm = upgrade_blocks_dir.join("blocks.db-shm");
        {
            let mut seed_blocks = crate::blocks::BlockIndex::open(&seed_blocks_db).unwrap();
            seed_blocks.touch("blk-1", 4096).unwrap();
            for suffix in ["", "-wal", "-shm"] {
                std::fs::copy(
                    seed_blocks_dir.join(format!("blocks.db{suffix}")),
                    upgrade_blocks_dir.join(format!("blocks.db{suffix}")),
                )
                .unwrap();
            }
        }
        for file in [&blocks_path, &blocks_wal, &blocks_shm] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let first_blocks = crate::blocks::BlockIndex::open(&blocks_path).unwrap();
        for file in [&blocks_path, &blocks_wal, &blocks_shm] {
            assert_private(file);
        }
        assert_eq!(
            first_blocks.oldest().unwrap(),
            vec![("blk-1".to_owned(), 4096)]
        );
        let blocks_ino = std::fs::symlink_metadata(&blocks_path).unwrap().ino();
        assert!(
            has_posix_lock(blocks_ino),
            "first BlockIndex must hold SQLite's WAL DMS POSIX lock on blocks.db"
        );
        for file in [&blocks_path, &blocks_wal, &blocks_shm] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let second_blocks = crate::blocks::BlockIndex::open(&blocks_path).unwrap();
        for file in [&blocks_path, &blocks_wal, &blocks_shm] {
            assert_private(file);
        }
        assert!(
            has_posix_lock(blocks_ino),
            "tightening blocks.db-wal/-shm on second BlockIndex::open must never drop SQLite's POSIX lock"
        );
        drop((second_blocks, first_blocks));

        // 4. Symlinked -wal or -shm must be refused without altering the symlink target's mode.
        let outside = temp.path().join("outside-victim.bin");
        std::fs::write(&outside, b"do not chmod").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o644)).unwrap();
        for suffix in ["-wal", "-shm"] {
            let sym_dir = temp.path().join(format!("sym{suffix}"));
            std::fs::create_dir_all(&sym_dir).unwrap();
            let sym_store_db = sym_dir.join("metadata.db");
            symlink(&outside, sym_dir.join(format!("metadata.db{suffix}"))).unwrap();
            assert!(
                Store::open(&sym_store_db).is_err(),
                "Store::open must refuse symlinked metadata.db{suffix}"
            );
            let sym_blocks_db = sym_dir.join("blocks.db");
            symlink(&outside, sym_dir.join(format!("blocks.db{suffix}"))).unwrap();
            assert!(
                crate::blocks::BlockIndex::open(&sym_blocks_db).is_err(),
                "BlockIndex::open must refuse symlinked blocks.db{suffix}"
            );
            assert_eq!(
                std::fs::symlink_metadata(&outside)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o644,
                "refusing symlinked {suffix} must leave target permissions untouched"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn posix_lock_check_is_immune_to_concurrent_sqlite_lock_churn() {
        use std::{
            os::unix::fs::MetadataExt,
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
        };

        let temp = tempfile::tempdir().unwrap();
        let churn_dbs: Arc<Vec<PathBuf>> = Arc::new(
            (0..96)
                .map(|idx| {
                    let db_path = temp.path().join(format!("churn-{idx}.db"));
                    let conn = Connection::open(&db_path).unwrap();
                    conn.execute_batch("CREATE TABLE t(x INTEGER);").unwrap();
                    db_path
                })
                .collect(),
        );
        let ready = Arc::new(std::sync::Barrier::new(17));
        let go = Arc::new(std::sync::Barrier::new(17));
        let stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        for worker in 0..16usize {
            let dbs = Arc::clone(&churn_dbs);
            let ready_b = Arc::clone(&ready);
            let go_b = Arc::clone(&go);
            let stop_flag = Arc::clone(&stop);
            handles.push(std::thread::spawn(move || {
                let conns: Vec<Connection> = dbs
                    .iter()
                    .skip(worker)
                    .step_by(16)
                    .map(|p| {
                        let c = Connection::open(p).unwrap();
                        c.execute_batch("BEGIN IMMEDIATE;").unwrap();
                        c
                    })
                    .collect();
                ready_b.wait();
                go_b.wait();
                while !stop_flag.load(Ordering::Relaxed) {
                    for conn in &conns {
                        conn.execute_batch("ROLLBACK; BEGIN IMMEDIATE;").unwrap();
                    }
                }
                for conn in &conns {
                    let _ = conn.execute_batch("ROLLBACK;");
                }
            }));
        }
        ready.wait();

        let target_path = temp.path().join("target-blocks.db");
        let mut target = crate::blocks::BlockIndex::open(&target_path).unwrap();
        target.touch("blk-1", 4096).unwrap();
        assert_eq!(target.oldest().unwrap(), vec![("blk-1".to_owned(), 4096)]);
        let target_ino = std::fs::symlink_metadata(&target_path).unwrap().ino();
        go.wait();

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for round in 0..2_000 {
                assert!(
                    process_holds_posix_lock_on_inode(target_ino),
                    "POSIX lock probe missed live blocks.db lock on round {round}"
                );
            }
        }));

        stop.store(true, Ordering::Relaxed);
        for handle in handles {
            handle.join().unwrap();
        }
        drop(target);
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    #[test]
    fn recent_changes_reflect_latest_event_for_repeated_identity() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("meta.db")).unwrap();
        let scope = Scope {
            account: "acc".into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        };
        let node_a = Node {
            package: false,
            id: "item-a".into(),
            parent_id: Some("root".into()),
            name: "a.txt".into(),
            kind: NodeKind::File,
            size: 10,
            modified_unix: 1,
            etag: Some("v1".into()),
            content_version: Some("v1".into()),
            target: None,
        };
        assert_eq!(store.begin(&scope, false).unwrap(), None);
        store
            .stage(
                &scope,
                None,
                &ChangePage {
                    changes: vec![Change::Upsert(node_a.clone())],
                    checkpoint: Checkpoint::Complete(Cursor("c0".into())),
                },
            )
            .unwrap();

        assert_eq!(
            store.begin(&scope, false).unwrap(),
            Some(Cursor("c0".into()))
        );
        let mut updated_a = node_a.clone();
        updated_a.etag = Some("v2".into());
        store
            .stage(
                &scope,
                Some(&Cursor("c0".into())),
                &ChangePage {
                    changes: vec![Change::Upsert(updated_a)],
                    checkpoint: Checkpoint::Continue(Cursor("p1".into())),
                },
            )
            .unwrap();

        let middle: Vec<Change> = (0..200)
            .map(|idx| {
                Change::Upsert(Node {
                    id: format!("other-{idx:03}"),
                    name: format!("other-{idx:03}.txt"),
                    ..node_a.clone()
                })
            })
            .collect();
        store
            .stage(
                &scope,
                Some(&Cursor("p1".into())),
                &ChangePage {
                    changes: middle,
                    checkpoint: Checkpoint::Continue(Cursor("p2".into())),
                },
            )
            .unwrap();

        let recent = store
            .stage_with_recent(
                &scope,
                Some(&Cursor("p2".into())),
                &ChangePage {
                    changes: vec![Change::Delete {
                        id: "item-a".into(),
                    }],
                    checkpoint: Checkpoint::Complete(Cursor("c1".into())),
                },
                200,
            )
            .unwrap();
        assert_eq!(recent.len(), 200);
        assert_eq!(
            recent.last(),
            Some(&(
                Change::Delete {
                    id: "item-a".into()
                },
                Some(node_a)
            )),
            "latest deletion of repeated identity was evicted by its earlier staged rowid"
        );
    }
}
