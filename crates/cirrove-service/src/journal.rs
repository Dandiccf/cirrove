//! Durable local upload snapshots. This module does not enable filesystem writes.
//!
//! Call on a blocking worker. Seal bytes and fsync their directory before committing
//! the pending row. Network work happens after a claim returns, outside this module.
//! An interrupted attempt requires remote verification, never unconditional replay.
mod ancestry;
mod barriers;
mod directories;
mod export;
#[cfg(feature = "icloud-write-probe")]
pub use export::owned_account_snapshot;
mod generations;
#[cfg(test)]
mod owner_inheritance_tests;
pub use export::{
    LocalExportReceipt, LocalExportSource, PreparedWorkingExport, RecoveryJournal,
    VerifiedWorkingExport, WorkingExportReceipt, WorkingExportSource, WorkingRecovery,
};
mod handoff;
mod identity_handoff;
mod mutations;
mod namespace;
mod native_abandon;
mod native_import_list;
mod native_replacement_list;
mod native_trash_publication;
mod owner;
mod package_publication;
mod package_replacement;
pub use native_abandon::NativeAbandonPreparation;
pub use native_import_list::{NativeImportListing, NativeImportSelection};
pub use native_replacement_list::{
    NativeReplacementIdentity, NativeReplacementListing, NativeReplacementSelection,
};
pub(crate) use package_publication::PackagePublicationStatus;
mod native_trash_admission;
mod native_trash_list;
mod preparation;
mod publication;
mod replacements;
mod representation;
mod rescue;
mod unlinked;
mod working;
pub(crate) use ancestry::RetainedAncestors;
use barriers::WriteOrder;
use cirrove_core::upload::{PackageSemanticIdentity, PackageUploadReceipt, UploadRepresentation};
use cirrove_core::{Node, NodeKind, Scope};
pub(crate) const JOURNAL_SCHEMA: u32 = 21;
pub(crate) use export::MetadataPublicationJournal;
pub use generations::{UploadBase, WriteBase};
pub(crate) use identity_handoff::{
    CompletedOrdinaryMetadataScan, NativeMetadataScan, OrdinaryHandoffMetadata,
};
pub use mutations::{MutationRecord, MutationState};
pub(crate) use namespace::project_retained_namespace;
pub use namespace::{
    NamespaceCollision, NamespaceListing, NamespaceNames, NamespaceObject, NativeArchiveRole,
    project_namespace,
};
use owner::JournalOwner;
pub use preparation::UploadPreparation;
pub use publication::{NamespacePublication, NamespaceSnapshot, NativeLocalStream};
pub(crate) use replacements::BrowserRemoteTarget;
pub use replacements::ReplacementRecord;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
pub use unlinked::UnlinkedFile;
use uuid::Uuid;
pub(crate) use working::native::retirement::NativeRetirementCandidate;
pub use working::{
    CapturedNativeTemporary, CapturedNativeWorking, NativeTemporaryCapture, NativeWorkingCapture,
    NativeWorkingHydration, ValidatedNativeWorking, WorkingFile, WorkingSource,
};

#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[error("local upload storage is unavailable")]
    Storage,
    #[error("upload journal is already owned by another process")]
    Busy,
    #[error("upload journal belongs to another account")]
    Account,
    #[error("invalid upload intent")]
    Intent,
    #[error(
        "the local pending-upload budget is full; unsent changes are kept, and space \
         is released as they upload. Raise cache_bytes for this account and remount to apply the larger budget."
    )]
    Quota,
    /// The filesystem holding the journal is out of space, which is not the same
    /// problem as the budget being full and does not have the same remedy. Both
    /// reach an application as ENOSPC, so the difference has to be carried here
    /// or it is lost: one clears itself as uploads drain, the other never does.
    #[error(
        "the disk holding Cirrove's local state is full; unsent changes are kept, \
         but nothing can be saved until space is freed on that filesystem"
    )]
    DeviceFull,
    #[error("cannot discard this removal while an unlinked file stream is retained")]
    RetainedStream,
    #[error("upload operation not found")]
    Missing,
    #[error("upload attempt is stale or out of order")]
    Stale,
    #[error("local upload snapshot failed integrity verification")]
    Corrupt,
    #[error("unsupported upload journal schema")]
    Schema,
}
impl From<std::io::Error> for JournalError {
    fn from(error: std::io::Error) -> Self {
        match error.raw_os_error() {
            Some(libc::ENOSPC | libc::EDQUOT) => Self::DeviceFull,
            _ => Self::Storage,
        }
    }
}
impl From<rusqlite::Error> for JournalError {
    fn from(error: rusqlite::Error) -> Self {
        // The journal's metadata is written through SQLite before any payload
        // byte is, so on a filesystem with no free blocks SQLite is what fails
        // first and this conversion is where the remedy is kept or lost. It was
        // lost: a real full disk arrived as Storage, "local upload storage is
        // unavailable", which reads as a defect in Cirrove rather than as a
        // disk the user has to make room on. Measured in
        // docs/benchmarks/full-disk-journal-errors.json.
        match error {
            rusqlite::Error::SqliteFailure(error, _) if out_of_space(&error) => Self::DeviceFull,
            _ => Self::Storage,
        }
    }
}
/// SQLITE_FULL is the unambiguous one. An I/O error carries no errno of its
/// own, so the write and fsync cases are included: they are the two SQLite
/// reports for a store that could not take the bytes, and naming a disk the
/// user can check is a better wrong answer there than naming nothing at all.
fn out_of_space(error: &rusqlite::ffi::Error) -> bool {
    matches!(error.code, rusqlite::ffi::ErrorCode::DiskFull)
        || matches!(
            error.extended_code,
            rusqlite::ffi::SQLITE_IOERR_WRITE | rusqlite::ffi::SQLITE_IOERR_FSYNC
        )
}
impl From<serde_json::Error> for JournalError {
    fn from(_: serde_json::Error) -> Self {
        Self::Corrupt
    }
}
pub type Result<T> = std::result::Result<T, JournalError>;

/// Why saves are currently being refused, kept so that something other than the
/// kernel can say it.
///
/// `writeback::error` maps both no-space refusals to `ENOSPC`, which is what an
/// application can act on and is also all it learns: "no space left on device"
/// on a filesystem with gigabytes free reads as a bug in Cirrove, and the two
/// remedies are opposite -- a full budget clears itself as uploads drain, a full
/// disk never does. The distinction exists in `JournalError` and used to die
/// there; a comment in writeback.rs claimed status reported it, and nothing did.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SaveRefusal {
    pub at_unix: u64,
    /// `budget` or `device`. Two words rather than a message to match on, because
    /// a caller deciding what to show should not be parsing prose.
    pub kind: String,
    pub message: String,
}
/// The most recent refusal, or none since the daemon started.
///
/// Only the two no-space refusals are kept. A field that collected every journal
/// error would answer a different question than the one a user asks when their
/// saves stop working.
#[derive(Default)]
pub struct SaveRefusals(std::sync::Mutex<Option<SaveRefusal>>);
impl SaveRefusals {
    pub fn note(&self, error: &JournalError) {
        let kind = match error {
            JournalError::Quota => "budget",
            JournalError::DeviceFull => "device",
            _ => return,
        };
        let refusal = SaveRefusal {
            at_unix: now_seconds(),
            kind: kind.into(),
            message: error.to_string(),
        };
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(refusal);
        }
    }
    pub fn latest(&self) -> Option<SaveRefusal> {
        self.0.lock().ok().and_then(|slot| slot.clone())
    }
}

pub use cirrove_core::upload::UploadIntent;
fn resource(intent: &UploadIntent, scope: &Scope) -> Result<String> {
    Ok(match intent {
        UploadIntent::Create { parent, name } => {
            serde_json::to_string(&(scope, "create", parent, name))?
        }
        UploadIntent::Replace { item, .. } => serde_json::to_string(&(scope, "replace", item))?,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadState {
    /// A durable namespace operation whose unchanged cloud source is being
    /// captured. This state has no uploadable payload or remote attempt.
    Preparing,
    Pending,
    Uploading,
    VerifyRequired,
    Verifying,
    Uploaded,
    Conflict,
    Failed,
    /// The person decided what happens to this save, and it is finished.
    ///
    /// A conflicted or failed save had no ending at all before this: nothing
    /// ever removed one, so it stayed counted as a problem for as long as the
    /// account lived. The owner had one from a power-cut test still being
    /// reported days later. Keeping both copies resolves the original by
    /// putting the person's bytes beside the remote version under a new name;
    /// what is resolved is no longer failed, and is not counted as one.
    Resolved,
}

/// Observations only. Retry safety still depends on create_not_sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreationFailure {
    MissingAddRight,
    PermissionBeforeDispatch,
    Permission,
}

/// Bounded observations for failed OneDrive replacements. A stage may
/// include metadata reads. It does not identify an HTTP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplacementStage {
    Begin,
    Inspect,
    Reconcile,
    Restart,
    Range,
    Commit,
}

impl ReplacementStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Begin => "begin",
            Self::Inspect => "inspect",
            Self::Reconcile => "reconcile",
            Self::Restart => "restart",
            Self::Range => "range",
            Self::Commit => "commit",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplacementReason {
    Permission,
    Authentication,
    NotFound,
    Checkout,
    ContentRestricted,
    RetentionUnavailable,
    Quota,
    InsufficientStorage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacementFailure {
    pub stage: ReplacementStage,
    pub reason: ReplacementReason,
    /// Positive evidence of a local rights check stopping this step.
    /// Older rows cannot distinguish that from a generic permission failure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing_edit_right: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UnsentCheckpointCleanup {
    Pending,
    Failed,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct UploadRecord {
    #[serde(default, skip_serializing_if = "UploadRepresentation::is_file_bytes")]
    pub representation: UploadRepresentation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_completion: Option<PackageSemanticIdentity>,
    pub id: Uuid,
    pub sequence: u64,
    pub scope: Scope,
    pub intent: UploadIntent,
    pub state: UploadState,
    pub size: u64,
    pub sha256: String,
    /// An attempt token fences delayed results after restart or retry.
    pub attempt: Option<Uuid>,
    pub remote: Option<Node>,
    /// Reserved old-ID owner for providers that install a separately uploaded
    /// replacement under a new item ID. This is never inferred from a path.
    #[serde(default)]
    pub(crate) identity_handoff: Option<identity_handoff::Reservation>,
    /// A preceding save or namespace operation supplies the confirmed base version.
    #[serde(default)]
    pub base: Option<UploadBase>,
    #[serde(default)]
    pub working_file: Option<Uuid>,
    /// Reference to an opaque checkpoint stored in the credential vault.
    #[serde(default)]
    pub session_key: Option<Uuid>,
    /// A create stopped before dispatch, never inferred from an absent
    /// checkpoint. Older and interrupted attempts require verification.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) create_not_sent: bool,
    /// Set before publishing or disposing an unsent checkpoint and cleared only
    /// once vault removal succeeds or session publication commits before polling,
    /// surviving intermediate retries and crash recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) unsent_checkpoint_cleanup: Option<UnsentCheckpointCleanup>,
    /// Contiguous prefix acknowledged by the remote session, not a committed file.
    #[serde(default)]
    pub transferred_bytes: u64,
    #[serde(default)]
    pub retry_at: u64,
    #[serde(default)]
    pub failed_attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_failure: Option<ReplacementFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_failure: Option<CreationFailure>,
    /// When the save was made, in unix seconds.
    ///
    /// The journal had no time at all, so the window could list what a person
    /// saved but never when -- and after a restart the remote side of the
    /// activity list is empty by design, leaving a column of saves with no
    /// times against nothing. Zero means a record written before this field
    /// existed, which reads as "no time known" rather than as 1970.
    #[serde(default)]
    pub saved_at: u64,
}
impl UploadRecord {
    pub fn has_unsent_checkpoint_cleanup(&self) -> bool {
        self.unsent_checkpoint_cleanup.is_some()
    }

    pub(crate) fn is_fresh_create(&self) -> bool {
        matches!(self.intent, UploadIntent::Create { .. })
            && self.representation.is_file_bytes()
            && self.session_key.is_none()
            && self.transferred_bytes == 0
            && self.remote.is_none()
            && self.identity_handoff.is_none()
    }
}
impl std::fmt::Debug for UploadRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadRecord")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

enum GenerationCommit {
    Working(working::WorkingCommit),
    Native(Box<working::native::NativeCommit>),
    Replacement(Box<replacements::ReplacementCommit>),
    Rescue(Box<rescue::RescueCommit>),
}
impl GenerationCommit {
    fn working_id(&self) -> Option<Uuid> {
        match self {
            Self::Working(w) => Some(w.id),
            Self::Native(_) => None,
            Self::Replacement(r) => r.working_id(),
            Self::Rescue(r) => r.working_id(),
        }
    }
}

/// The immutable object and its directory are durable. The owning journal
/// stays locked until this generation has been committed or discarded.
struct StagedGeneration {
    record: UploadRecord,
    prerequisites: Vec<Uuid>,
    working: Option<GenerationCommit>,
}

pub struct UploadJournal {
    #[cfg(test)]
    pub(crate) replacement_copy_hook: Option<Box<dyn FnOnce() + Send>>,
    db: Connection,
    objects: PathBuf,
    working: PathBuf,
    account: String,
    quota: u64,
    native_metadata_scan: std::cell::Cell<NativeMetadataScan>,
    // Last: close SQLite and other journal resources before releasing ownership.
    _owner: Arc<JournalOwner>,
}
fn owned_private(file: &File) -> Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != std::fs::metadata("/proc/self")?.uid()
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err(JournalError::Storage);
    }
    Ok(())
}
fn private_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    owned_private(&file)?;
    Ok(file)
}
impl UploadJournal {
    /// One owner per account journal. This is a separate database from the
    /// evictable metadata/cache index: pending edits are never cache entries.
    pub fn open(root: &Path, account: &str, quota: u64) -> Result<Self> {
        if account.is_empty() || quota == 0 {
            return Err(JournalError::Intent);
        }
        crate::private_dir(root).map_err(|_| JournalError::Storage)?;
        let owner = private_file(&root.join("owner.lock"))?;
        fs2::FileExt::try_lock_exclusive(&owner).map_err(|e| {
            if e.kind() == std::io::ErrorKind::WouldBlock {
                JournalError::Busy
            } else {
                JournalError::Storage
            }
        })?;
        let owner = JournalOwner::acquired(owner);
        let objects = root.join("objects");
        crate::private_dir(&objects).map_err(|_| JournalError::Storage)?;
        let working = root.join("working");
        crate::private_dir(&working).map_err(|_| JournalError::Storage)?;
        let database = root.join("uploads.db");
        private_file(&database)?;
        let mut db = Connection::open(database)?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > JOURNAL_SCHEMA {
            return Err(JournalError::Schema);
        }
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS identity (singleton INTEGER PRIMARY KEY CHECK(singleton=1), account TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS uploads (
                sequence INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
                resource TEXT NOT NULL, state TEXT NOT NULL, body TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS upload_order ON uploads(resource,sequence);
            CREATE INDEX IF NOT EXISTS upload_state ON uploads(state,sequence);
            ")?;
        db.execute("INSERT OR IGNORE INTO identity VALUES(1,?1)", [account])?;
        let stored: String = db.query_row("SELECT account FROM identity", [], |r| r.get(0))?;
        if stored != account {
            return Err(JournalError::Account);
        }
        mutations::migrate_queue(&mut db, version)?;
        generations::migrate(&mut db, version)?;
        working::migrate(&mut db, version)?;
        generations::migrate_dependencies(&mut db, version)?;
        namespace::migrate(&mut db, version)?;
        handoff::migrate(&mut db, version)?;
        unlinked::migrate(&mut db, version)?;
        barriers::migrate(&mut db, version)?;
        replacements::migrate(&mut db, version)?;
        publication::migrate(&mut db, version)?;
        preparation::migrate(&mut db, version)?;
        directories::migrate(&mut db, version)?;
        representation::migrate(&mut db, version)?;
        package_publication::migrate(&mut db)?;
        identity_handoff::migrate_metadata_publication(&mut db)?;
        native_trash_publication::migrate(&mut db)?;
        native_replacement_list::migrate(&db)?;
        native_import_list::migrate(&db)?;
        working::native::migrate(&mut db)?;
        native_abandon::migrate(&db)?;
        // Never infer that a transfer failed just because its process died.
        db.execute(
            "UPDATE uploads SET state='verify_required',
            body=json_set(body,'$.state','verify_required','$.attempt',NULL)
            WHERE state IN ('uploading','verifying')",
            [],
        )?;
        File::open(&objects)?.sync_all()?;
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("journal::open::1");
        File::open(&working)?.sync_all()?;
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("journal::open::2");
        File::open(root)?.sync_all()?;
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("journal::open::3");
        // Persist newly created ancestor entries too; syncing only the immediate
        // parent is insufficient when a whole account directory was just made.
        for parent in root.ancestors().skip(1) {
            File::open(parent)?.sync_all()?;
            #[cfg(feature = "test-support")]
            crate::journal::durable::record("journal::open::4");
        }
        let mut journal = Self {
            #[cfg(test)]
            replacement_copy_hook: None,
            db,
            objects,
            working,
            account: account.into(),
            quota,
            native_metadata_scan: Default::default(),
            _owner: owner,
        };
        journal.recover_preparation_files()?;
        journal.recover_working()?;
        journal.recover_unlinked_readers()?;
        journal.recover_replacement_readers()?;
        journal.collect_retired_working(1000)?;
        Ok(journal)
    }
    /// Counts every spool file, including interrupted, unreferenced publications.
    /// Such bytes are retained for inspection and cannot silently bypass quota.
    pub fn retained_bytes(&self) -> Result<u64> {
        self.retained_usage().map(|(bytes, _)| bytes)
    }
    fn retained_usage(&self) -> Result<(u64, usize)> {
        let mut total = 0u64;
        let mut count = 0;
        for (index, entry) in std::fs::read_dir(&self.objects)?
            .chain(std::fs::read_dir(&self.working)?)
            .enumerate()
        {
            // Empty files must not bypass the local queue's resource bounds.
            if index >= 10_000 {
                return Err(JournalError::Quota);
            }
            let meta = std::fs::symlink_metadata(entry?.path())?;
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Err(JournalError::Corrupt);
            }
            total = total.checked_add(meta.len()).ok_or(JournalError::Quota)?;
            count += 1;
        }
        Ok((total, count))
    }
    /// Returns only after the complete immutable snapshot and journal row are
    /// durable. Reader errors, disk-full and quota failures never enqueue a row.
    /// The caller must hold its edit-generation guard while providing the source;
    /// copying from a concurrently modified file does not define a snapshot.
    pub fn enqueue(
        &mut self,
        scope: Scope,
        intent: UploadIntent,
        bytes: impl Read,
    ) -> Result<UploadRecord> {
        self.enqueue_generation(scope, intent, WriteOrder::default(), None, bytes)
    }
    fn enqueue_generation(
        &mut self,
        scope: Scope,
        intent: UploadIntent,
        order: WriteOrder,
        working: Option<GenerationCommit>,
        bytes: impl Read,
    ) -> Result<UploadRecord> {
        self.enqueue_represented(
            scope,
            intent,
            order,
            working,
            UploadRepresentation::FileBytes,
            bytes,
        )
    }
    fn enqueue_represented(
        &mut self,
        scope: Scope,
        intent: UploadIntent,
        order: WriteOrder,
        working: Option<GenerationCommit>,
        representation: UploadRepresentation,
        bytes: impl Read,
    ) -> Result<UploadRecord> {
        self.enqueue_admitted(
            scope,
            intent,
            order,
            working,
            representation::Admission {
                representation,
                receipt: None,
            },
            bytes,
        )
    }
    fn enqueue_admitted(
        &mut self,
        scope: Scope,
        intent: UploadIntent,
        order: WriteOrder,
        working: Option<GenerationCommit>,
        admission: representation::Admission,
        bytes: impl Read,
    ) -> Result<UploadRecord> {
        self.enqueue_admitted_source(scope, intent, order, working, admission, bytes, None)
    }
    #[allow(clippy::too_many_arguments)]
    fn enqueue_admitted_source(
        &mut self,
        scope: Scope,
        intent: UploadIntent,
        order: WriteOrder,
        working: Option<GenerationCommit>,
        admission: representation::Admission,
        bytes: impl Read,
        prepared: Option<working::native::PreparedNativeObject>,
    ) -> Result<UploadRecord> {
        let staged =
            self.stage_generation(scope, intent, order, working, admission, bytes, prepared)?;
        self.commit_generation(staged)
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_generation(
        &mut self,
        scope: Scope,
        intent: UploadIntent,
        order: WriteOrder,
        working: Option<GenerationCommit>,
        admission: representation::Admission,
        mut bytes: impl Read,
        prepared: Option<working::native::PreparedNativeObject>,
    ) -> Result<StagedGeneration> {
        let representation::Admission {
            representation,
            receipt,
        } = admission;
        representation
            .validate()
            .map_err(|_| JournalError::Intent)?;
        let flat_suffix = match &representation {
            UploadRepresentation::FlatNumbersArchive { .. } => Some(".numbers"),
            UploadRepresentation::FlatPagesArchive { .. } => Some(".pages"),
            _ => None,
        };
        if let Some(suffix) = flat_suffix
            && (scope.provider != "icloud"
                || scope.collection != "drive"
                || !matches!(&intent, UploadIntent::Create { name, .. }
                    if cirrove_core::upload::native_package_suffix(name) == Some(suffix)))
        {
            return Err(JournalError::Intent);
        }
        if !representation.is_file_bytes() {
            let native_generation = matches!(
                &representation,
                UploadRepresentation::PackageReplacementArchive { .. }
            ) && matches!(&working, Some(GenerationCommit::Native(_)))
                && package_replacement::original(&representation).is_some();
            if (working.is_some() && !native_generation)
                || (order.base.is_some() && !native_generation)
                || !order.prerequisites.is_empty()
            {
                return Err(JournalError::Intent);
            }
            if package_replacement::original(&representation).is_some() {
                package_replacement::validate(&scope, &intent, &representation)?;
                // Only the opaque archive admission API may create this format.
                if receipt.is_none() {
                    return Err(JournalError::Intent);
                }
            } else if !matches!(intent, UploadIntent::Create { .. }) {
                return Err(JournalError::Intent);
            }
        }
        if scope.account != self.account {
            return Err(JournalError::Account);
        }
        if scope.provider.is_empty() || scope.collection.is_empty() {
            return Err(JournalError::Intent);
        }
        intent.validate().map_err(|_| JournalError::Intent)?;
        if let Some(base) = &order.base {
            self.ensure_successor_free(base.predecessor)?;
        }
        barriers::validate(&self.db, &scope, &order.prerequisites)?;
        let (retained, files) = self.retained_usage()?;
        let (temporary, size, sha256) = if let Some(prepared) = prepared {
            if !matches!(&working, Some(GenerationCommit::Native(_)))
                || package_replacement::original(&representation).is_none()
                || retained > self.quota
                || files > 10_000
            {
                return Err(JournalError::Quota);
            }
            let expected = receipt.as_ref().ok_or(JournalError::Intent)?;
            let temporary = prepared.adopt(self, expected)?;
            (temporary, expected.size, expected.sha256.clone())
        } else {
            if files >= 10_000 {
                return Err(JournalError::Quota);
            }
            let available = self.quota.saturating_sub(retained);
            let mut temporary = tempfile::NamedTempFile::new_in(&self.objects)?;
            let mut size = 0u64;
            #[cfg(test)]
            if matches!(working, Some(GenerationCommit::Replacement(_)))
                && let Some(hook) = self.replacement_copy_hook.take()
            {
                hook();
            }
            let mut hash = Sha256::new();
            let mut buffer = [0u8; 128 * 1024];
            loop {
                if receipt.as_ref().is_some_and(|r| r.cancel.is_cancelled()) {
                    return Err(JournalError::Stale);
                }
                let count = bytes.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                size = size.checked_add(count as u64).ok_or(JournalError::Quota)?;
                if size > available || (!representation.is_file_bytes() && size > 64 * 1024 * 1024)
                {
                    return Err(JournalError::Quota);
                }
                temporary.write_all(&buffer[..count])?;
                hash.update(&buffer[..count]);
            }
            let sha256 = hex::encode(hash.finalize());
            if let Some(expected) = &receipt {
                if expected.cancel.is_cancelled() {
                    return Err(JournalError::Stale);
                }
                if size != expected.size || sha256 != expected.sha256 {
                    return Err(JournalError::Corrupt);
                }
            }
            temporary
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o400))?;
            temporary.as_file().sync_all()?;
            (temporary, size, sha256)
        };
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("journal::enqueue_generation::1");
        let record = UploadRecord {
            representation,
            package_completion: None,
            id: Uuid::new_v4(),
            sequence: 0,
            scope,
            intent,
            state: UploadState::Pending,
            size,
            sha256,
            attempt: None,
            remote: None,
            identity_handoff: None,
            base: order.base,
            working_file: working.as_ref().and_then(GenerationCommit::working_id),
            session_key: None,
            create_not_sent: false,
            unsent_checkpoint_cleanup: None,
            transferred_bytes: 0,
            retry_at: 0,
            saved_at: now_seconds(),
            failed_attempts: 0,
            replacement_failure: None,
            creation_failure: None,
        };
        // Cancellation before this publication boundary leaves no durable object
        // or row. Once publication starts, finish the existing durable enqueue.
        if receipt.as_ref().is_some_and(|r| r.cancel.is_cancelled()) {
            return Err(JournalError::Stale);
        }
        temporary
            .persist_noclobber(self.objects.join(record.id.to_string()))
            .map_err(|_| JournalError::Storage)?;
        File::open(&self.objects)?.sync_all()?;
        if matches!(&working, Some(GenerationCommit::Native(_))) {
            File::open(&self.working)?.sync_all()?;
        }
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("journal::enqueue_generation::2");
        Ok(StagedGeneration {
            record,
            prerequisites: order.prerequisites,
            working,
        })
    }

    fn commit_generation(&mut self, staged: StagedGeneration) -> Result<UploadRecord> {
        let StagedGeneration {
            mut record,
            prerequisites,
            working,
        } = staged;
        let tx = self.db.transaction()?;
        record.sequence = mutations::queue_insert(
            &tx,
            record.id,
            mutations::upload_resources(&record.scope, &record.intent)?,
        )?;
        if record.base.is_none()
            && let UploadIntent::Create { parent, .. } = &record.intent
        {
            directories::bind(&tx, record.id, record.sequence, &record.scope, parent)?;
        }
        generations::insert_dependency(&tx, record.id, record.sequence, record.base.as_ref())?;
        barriers::insert(
            &tx,
            record.id,
            record.sequence,
            &record.scope,
            &prerequisites,
        )?;
        tx.execute(
            "INSERT INTO uploads(id,resource,state,body,sequence) VALUES(?1,?2,'pending',?3,?4)",
            params![
                record.id.to_string(),
                resource(&record.intent, &record.scope)?,
                serde_json::to_string(&record)?,
                record.sequence as i64
            ],
        )?;
        tx.execute(
            "UPDATE uploads SET body=?2 WHERE id=?1",
            params![record.id.to_string(), serde_json::to_string(&record)?],
        )?;
        let native = match &working {
            Some(GenerationCommit::Native(commit)) => Some(commit.as_ref()),
            _ => None,
        };
        if let Some(native) = native {
            working::native::atomic::transfer(&tx, native, &record)?;
        }
        package_replacement::attach(&tx, &record, native)?;
        if let Some(commit) = &working {
            match commit {
                GenerationCommit::Native(commit) => working::native::commit(&tx, commit, &record)?,
                GenerationCommit::Working(commit) => {
                    working::commit_generation(&tx, commit, &record)?
                }
                GenerationCommit::Replacement(commit) => {
                    replacements::commit(&tx, commit, &record)?
                }
                GenerationCommit::Rescue(commit) => rescue::commit(&tx, commit, &record)?,
            }
        }
        tx.commit()?;
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("journal::enqueue_generation::3");
        Ok(record)
    }
    pub fn get(&self, id: Uuid) -> Result<UploadRecord> {
        let body: String = self
            .db
            .query_row(
                "SELECT body FROM uploads WHERE id=?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(JournalError::Missing)?;
        Ok(serde_json::from_str(&body)?)
    }
    pub(crate) fn activity(&self) -> Result<crate::manager::MountActivity> {
        let mut activity = self.db.query_row(
            "SELECT (SELECT count(*) FROM uploads WHERE state IN ('preparing','pending','uploading')),
                    (SELECT count(*) FROM mutations WHERE state IN ('pending','applying')),
                    (SELECT count(*) FROM working_files WHERE json_extract(body,'$.dirty')=1)",
            [], |row| Ok(crate::manager::MountActivity {
                pending_uploads: row.get::<_, i64>(0)? as u64,
                pending_mutations: row.get::<_, i64>(1)? as u64,
                dirty_working_files: row.get::<_, i64>(2)? as u64,
                ..Default::default()
            }),
        )?;
        activity.verifying = self.unconfirmed_changes()?;
        Ok(activity)
    }
    /// Upload and namespace outcomes waiting for or undergoing inspection.
    pub fn unconfirmed_changes(&self) -> Result<u64> {
        let count: i64 = self.db.query_row(
            "SELECT (SELECT count(*) FROM uploads WHERE state IN ('verify_required','verifying'))
                  + (SELECT count(*) FROM mutations WHERE state IN ('verify_required','verifying'))",
            [], |row| row.get(0),
        )?;
        Ok(count.max(0) as u64)
    }
    /// Every local change that has not reached the cloud or been locally
    /// superseded: pending, in-flight, unconfirmed, conflicted or failed
    /// saves, unapplied namespace mutations, and dirty unsealed working files.
    pub fn unsent_work(&self) -> Result<usize> {
        let count: i64 = self.db.query_row(
            "SELECT (SELECT count(*) FROM uploads WHERE state NOT IN ('uploaded','resolved'))
                  + (SELECT count(*) FROM mutations WHERE state NOT IN ('applied','resolved'))
                  + (SELECT count(*) FROM working_files WHERE coalesce(json_extract(body,'$.dirty'),0)=1)",
            [],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count.max(0)).unwrap_or(usize::MAX))
    }
    /// Saves that will not reach the cloud without help: uploads the provider
    /// refused (conflict) or that ended in failure. Distinct from
    /// `stuck_mutations`, which counts namespace operations; a file's content
    /// lives in this table, not that one, so a failed save shows here or
    /// nowhere. In flight (pending, uploading, verifying, verify_required) is
    /// not counted: those still move on their own.
    pub fn failed_uploads(&self) -> Result<u64> {
        let count: i64 = self.db.query_row(
            "SELECT count(*) FROM uploads WHERE state IN ('failed','conflict')",
            [],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as u64)
    }
    /// A failed create is historical evidence only. Never infer Add from it.
    pub(crate) fn failed_creation_permission(&self, scope: &Scope, parent: &str) -> Result<bool> {
        if scope.account != self.account {
            return Err(JournalError::Account);
        }
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM uploads WHERE state='failed'
             AND json_extract(body,'$.scope.account')=?1
             AND json_extract(body,'$.scope.provider')=?4
             AND json_extract(body,'$.scope.collection')=?2
             AND json_extract(body,'$.intent.kind')='create'
             AND json_extract(body,'$.intent.parent')=?3
             AND json_extract(body,'$.creation_failure') IN
                 ('permission','permission_before_dispatch','missing_add_right'))",
            params![scope.account, scope.collection, parent, scope.provider],
            |row| row.get(0),
        )?)
    }
    /// The saves the daemon has given up on, newest first.
    ///
    /// `failed_uploads` has counted these since it was written and nothing ever
    /// named them, so a person met a warning triangle and a number and had no
    /// way to learn which file it was about. The owner found exactly that on
    /// 2026-09-16 and asked what the triangle meant; answering it took copying
    /// the journal off the machine and resolving an item id by hand.
    pub fn failed_upload_list(&self, limit: usize) -> Result<Vec<UploadRecord>> {
        let mut query = self.db.prepare(
            "SELECT body FROM uploads WHERE state IN ('failed','conflict')
             ORDER BY sequence DESC LIMIT ?1",
        )?;
        let rows = query.query_map(params![limit.clamp(1, 1000) as i64], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    pub fn list(&self, after: u64, limit: u32) -> Result<Vec<UploadRecord>> {
        let Ok(after) = i64::try_from(after) else {
            return Ok(Vec::new());
        };
        let mut query = self
            .db
            .prepare("SELECT body FROM uploads WHERE sequence>?1 ORDER BY sequence LIMIT ?2")?;
        let rows = query.query_map(params![after, limit.clamp(1, 1000)], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    /// Newest retained generations first, independently of the oldest page.
    pub fn recent_uploads(&self, limit: u32) -> Result<Vec<UploadRecord>> {
        let mut query = self
            .db
            .prepare("SELECT body FROM uploads ORDER BY sequence DESC LIMIT ?1")?;
        let rows = query.query_map([limit.min(200)], |r| r.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    /// Verify a sealed snapshot using bounded memory, then return an owned,
    /// read-only file descriptor positioned at byte zero for the transfer worker.
    pub fn payload(&self, id: Uuid) -> Result<File> {
        let record = self.get(id)?;
        if record.state == UploadState::Preparing || record.sha256.len() != 64 {
            return Err(JournalError::Stale);
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.objects.join(id.to_string()))
            .map_err(|_| JournalError::Corrupt)?;
        owned_private(&file)?;
        if file.metadata()?.len() != record.size {
            return Err(JournalError::Corrupt);
        }
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 128 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        if hex::encode(hash.finalize()) != record.sha256 {
            return Err(JournalError::Corrupt);
        }
        file.seek(SeekFrom::Start(0))?;
        Ok(file)
    }
    /// One unresolved edit blocks later edits of that identity, but independent
    /// files may progress. Network callers must drop their journal lock on return.
    pub fn claim_next(&mut self) -> Result<Option<UploadRecord>> {
        if !self.resolve_ready_generations()? {
            return Ok(None);
        }
        let body: Option<String> = self
            .db
            .query_row(
                "SELECT u.body FROM uploads u WHERE u.state='pending'
                AND NOT EXISTS(SELECT 1 FROM write_destinations d WHERE d.operation=u.id AND d.resolved=0)
                AND (json_extract(u.body,'$.base') IS NULL OR json_extract(u.body,'$.base.resolved')=1)
                AND NOT EXISTS (SELECT 1 FROM file_replacements r WHERE r.id=u.id AND json_extract(r.body,'$.local_ready')=0)
                AND NOT EXISTS (SELECT 1 FROM write_prerequisites b LEFT JOIN write_queue p ON p.id=b.predecessor
                    WHERE b.operation=u.id AND coalesce(p.complete,0)!=1)
                AND COALESCE(json_extract(u.body,'$.retry_at'),0)<=?1 AND NOT EXISTS (
                SELECT 1 FROM write_queue previous
                JOIN write_resources a ON a.id=previous.id
                JOIN write_resources b ON b.resource=a.resource AND b.id=u.id
                WHERE previous.sequence<u.sequence AND previous.complete=0)
             ORDER BY u.sequence LIMIT 1",
                [now_seconds() as i64],
                |r| r.get(0),
            )
            .optional()?;
        let Some(body) = body else {
            return Ok(None);
        };
        let mut record: UploadRecord = serde_json::from_str(&body)?;
        if let Err(error) = self.payload(record.id) {
            record.state = UploadState::Failed;
            self.save(&record)?;
            return Err(error);
        }
        record.state = UploadState::Uploading;
        record.attempt = Some(Uuid::new_v4());
        self.save(&record)?;
        Ok(Some(record))
    }
    fn save(&mut self, record: &UploadRecord) -> Result<()> {
        let state = serde_json::to_value(record.state)?;
        let state = state.as_str().ok_or(JournalError::Corrupt)?;
        let tx = self.db.transaction()?;
        let changed = tx.execute(
            "UPDATE uploads SET state=?2,body=?3 WHERE id=?1",
            params![record.id.to_string(), state, serde_json::to_string(record)?],
        )?;
        if changed != 1 {
            return Err(JournalError::Missing);
        }
        mutations::queue_complete(&tx, record.id, record.state == UploadState::Uploaded)?;
        if record.state == UploadState::Uploaded
            && (record.representation.is_file_bytes() || record.identity_handoff.is_some())
            && let Some(remote) = &record.remote
        {
            if record.identity_handoff.is_some() {
                identity_handoff::confirm(&tx, record, remote)?;
                identity_handoff::enqueue_metadata_publication(&tx, record)?;
                working::native::successors::acknowledge(&tx, record)?;
            } else if !replacements::confirm(&tx, record.id, record.sequence, remote)? {
                namespace::confirm(&tx, record.id, record.sequence, remote)?;
            }
        }
        tx.commit()?;
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("journal::save");
        Ok(())
    }
    fn active_attempt(&self, id: Uuid, attempt: Uuid) -> Result<UploadRecord> {
        let record = self.get(id)?;
        if !matches!(
            record.state,
            UploadState::Uploading | UploadState::Verifying
        ) || record.attempt != Some(attempt)
        {
            return Err(JournalError::Stale);
        }
        Ok(record)
    }
    pub fn claim_next_verification(&mut self) -> Result<Option<UploadRecord>> {
        if !self.resolve_ready_generations()? {
            return Ok(None);
        }
        let id: Option<String> = self
            .db
            .query_row(
                "SELECT u.id FROM uploads u WHERE u.state='verify_required'
                AND NOT EXISTS(SELECT 1 FROM write_destinations d WHERE d.operation=u.id AND d.resolved=0)
                AND (json_extract(u.body,'$.base') IS NULL OR json_extract(u.body,'$.base.resolved')=1)
                AND NOT EXISTS (SELECT 1 FROM file_replacements r WHERE r.id=u.id AND json_extract(r.body,'$.local_ready')=0)
                AND NOT EXISTS (SELECT 1 FROM write_prerequisites b LEFT JOIN write_queue p ON p.id=b.predecessor
                    WHERE b.operation=u.id AND coalesce(p.complete,0)!=1)
                AND COALESCE(json_extract(u.body,'$.retry_at'),0)<=?1 AND NOT EXISTS (
                SELECT 1 FROM write_queue previous
                JOIN write_resources a ON a.id=previous.id
                JOIN write_resources b ON b.resource=a.resource AND b.id=u.id
                WHERE previous.sequence<u.sequence AND previous.complete=0)
                ORDER BY u.sequence LIMIT 1",
                [now_seconds() as i64],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| {
            self.claim_verification(Uuid::parse_str(&id).map_err(|_| JournalError::Corrupt)?)
        })
        .transpose()
    }
    /// Persist only a credential reference and verified range progress. The
    /// checkpoint itself must already be saved to the credential vault.
    pub fn record_session(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        key: Uuid,
        transferred: u64,
    ) -> Result<()> {
        let mut record = self.active_attempt(id, attempt)?;
        if transferred > record.size {
            return Err(JournalError::Stale);
        }
        record.session_key = Some(key);
        record.transferred_bytes = transferred;
        record.state = UploadState::Uploading;
        self.save(&record)
    }
    /// Durably record an orphaned deterministic checkpoint key recovered during
    /// verification before any provider inspection that could mutate remotely.
    pub fn repair_verifying_session_key(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        key: Uuid,
    ) -> Result<()> {
        let mut record = self.active_attempt(id, attempt)?;
        if record.state != UploadState::Verifying {
            return Err(JournalError::Stale);
        }
        if record.session_key == Some(key) {
            return Ok(());
        }
        if record.session_key.is_some() {
            return Err(JournalError::Stale);
        }
        record.session_key = Some(key);
        self.save(&record)
    }
    // Only the provider's explicit pre-dispatch proof permits discarding a
    // locally saved stream checkpoint. Recovery still requires is_fresh_create.
    pub(crate) fn unsent_create(&self, id: Uuid, attempt: Uuid) -> Result<UploadRecord> {
        let record = self.active_attempt(id, attempt)?;
        if !matches!(
            record.state,
            UploadState::Uploading | UploadState::Verifying
        ) || !matches!(record.intent, UploadIntent::Create { .. })
            || !record.representation.is_file_bytes()
            || record.session_key.is_some_and(|key| key != id)
            || record.transferred_bytes != 0
            || record.remote.is_some()
            || record.identity_handoff.is_some()
        {
            return Err(JournalError::Stale);
        }
        Ok(record)
    }
    pub(crate) fn arm_unsent_stream_publication(&mut self, id: Uuid, attempt: Uuid) -> Result<()> {
        let mut record = self.unsent_create(id, attempt)?;
        record.session_key = None;
        record.transferred_bytes = 0;
        record.state = UploadState::Uploading;
        record.unsent_checkpoint_cleanup = Some(UnsentCheckpointCleanup::Pending);
        self.save(&record)
    }
    pub(crate) fn commit_stream_session_before_poll(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        key: Uuid,
    ) -> Result<()> {
        let mut record = self.unsent_create(id, attempt)?;
        record.session_key = Some(key);
        record.transferred_bytes = 0;
        record.state = UploadState::Uploading;
        record.unsent_checkpoint_cleanup = None;
        self.save(&record)
    }
    #[cfg(test)]
    pub(crate) fn defer_unsent_create(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        delay: Option<std::time::Duration>,
        failure: Option<CreationFailure>,
    ) -> Result<UploadState> {
        let (state, needs_cleanup) =
            self.begin_unsent_create_cleanup(id, attempt, delay, failure)?;
        if needs_cleanup {
            self.finish_unsent_create_cleanup(id, attempt)
        } else {
            Ok(state)
        }
    }
    pub(crate) fn begin_unsent_create_cleanup(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        delay: Option<std::time::Duration>,
        failure: Option<CreationFailure>,
    ) -> Result<(UploadState, bool)> {
        let mut record = self.unsent_create(id, attempt)?;
        let needs_vault_cleanup =
            record.session_key.take().is_some() || record.unsent_checkpoint_cleanup.is_some();
        record.failed_attempts = record.failed_attempts.saturating_add(1);
        let target = if let Some(delay) = delay {
            record.retry_at = now_seconds()
                .saturating_add(delay.as_secs())
                .min(i64::MAX as u64);
            record.create_not_sent = false;
            record.creation_failure = None;
            UnsentCheckpointCleanup::Pending
        } else {
            record.create_not_sent = true;
            record.creation_failure = failure.filter(|_| record.scope.provider == "onedrive");
            UnsentCheckpointCleanup::Failed
        };
        let target_state = match target {
            UnsentCheckpointCleanup::Pending => UploadState::Pending,
            UnsentCheckpointCleanup::Failed => UploadState::Failed,
        };
        if needs_vault_cleanup {
            // Retain Uploading + attempt while vault.remove runs so no second
            // worker can claim this operation before disposal finishes.
            record.state = UploadState::Uploading;
            record.unsent_checkpoint_cleanup = Some(target);
            self.save(&record)?;
            Ok((target_state, true))
        } else {
            record.attempt = None;
            record.state = target_state;
            self.save(&record)?;
            Ok((target_state, false))
        }
    }
    pub(crate) fn finish_unsent_create_cleanup(
        &mut self,
        id: Uuid,
        attempt: Uuid,
    ) -> Result<UploadState> {
        let mut record = self.active_attempt(id, attempt)?;
        let Some(target) = record.unsent_checkpoint_cleanup.take() else {
            return Err(JournalError::Stale);
        };
        record.session_key = None;
        record.attempt = None;
        record.state = match target {
            UnsentCheckpointCleanup::Pending => UploadState::Pending,
            UnsentCheckpointCleanup::Failed => UploadState::Failed,
        };
        self.save(&record)?;
        Ok(record.state)
    }
    pub(crate) fn park_unsent_create_cleanup(
        &mut self,
        id: Uuid,
        attempt: Uuid,
    ) -> Result<UploadState> {
        let mut record = self.active_attempt(id, attempt)?;
        let Some(target) = record.unsent_checkpoint_cleanup else {
            return Err(JournalError::Stale);
        };
        record.session_key = None;
        record.attempt = None;
        record.state = match target {
            UnsentCheckpointCleanup::Pending => UploadState::Pending,
            UnsentCheckpointCleanup::Failed => UploadState::Failed,
        };
        self.save(&record)?;
        Ok(record.state)
    }
    pub(crate) fn clear_unsent_create_cleanup_for_active_upload(
        &mut self,
        id: Uuid,
        attempt: Uuid,
    ) -> Result<()> {
        let mut record = self.active_attempt(id, attempt)?;
        if record.state != UploadState::Uploading || record.unsent_checkpoint_cleanup.is_none() {
            return Err(JournalError::Stale);
        }
        record.session_key = None;
        record.unsent_checkpoint_cleanup = None;
        self.save(&record)
    }
    pub(crate) fn defer_unfinished_unsent_cleanup(
        &mut self,
        id: Uuid,
        attempt: Uuid,
    ) -> Result<UploadState> {
        let mut record = self.active_attempt(id, attempt)?;
        let Some(target) = record.unsent_checkpoint_cleanup else {
            return Err(JournalError::Stale);
        };
        record.session_key = None;
        record.attempt = None;
        record.failed_attempts = record.failed_attempts.saturating_add(1);
        record.state = match target {
            UnsentCheckpointCleanup::Pending => {
                let delay = 2u64.pow(record.failed_attempts.min(6));
                record.retry_at = now_seconds().saturating_add(delay).min(i64::MAX as u64);
                UploadState::Pending
            }
            UnsentCheckpointCleanup::Failed => UploadState::Failed,
        };
        self.save(&record)?;
        Ok(record.state)
    }
    /// Use VerifyRequired for an ambiguous network result. Conflict and Failed
    /// retain bytes and never silently retry or turn into upload success.
    pub fn stop_attempt(&mut self, id: Uuid, attempt: Uuid, state: UploadState) -> Result<()> {
        self.defer_attempt(id, attempt, state, std::time::Duration::ZERO)
    }
    pub fn defer_attempt(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        state: UploadState,
        delay: std::time::Duration,
    ) -> Result<()> {
        self.defer_with_failure(id, attempt, state, delay, None, None)
    }
    pub(crate) fn defer_with_failure(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        state: UploadState,
        delay: std::time::Duration,
        failure: Option<ReplacementFailure>,
        creation_failure: Option<CreationFailure>,
    ) -> Result<()> {
        if !matches!(
            state,
            UploadState::VerifyRequired | UploadState::Conflict | UploadState::Failed
        ) {
            return Err(JournalError::Stale);
        }
        let mut record = self.active_attempt(id, attempt)?;
        record.creation_failure = creation_failure.filter(|_| {
            state == UploadState::Failed
                && record.scope.provider == "onedrive"
                && matches!(record.intent, UploadIntent::Create { .. })
        });
        record.replacement_failure = failure.filter(|_| {
            state == UploadState::Failed
                && record.scope.provider == "onedrive"
                && matches!(record.intent, UploadIntent::Replace { .. })
        });
        record.state = state;
        record.attempt = None;
        record.retry_at = now_seconds()
            .saturating_add(delay.as_secs())
            .min(i64::MAX as u64);
        record.failed_attempts = record.failed_attempts.saturating_add(1);
        self.save(&record)
    }
    /// The provider worker must prove the old attempt did not commit before
    /// calling this. A conflict requires a new user-approved intent, not replay.
    pub fn retry_verified_uncommitted(&mut self, id: Uuid) -> Result<()> {
        self.retry_verified_uncommitted_with_cleanup(id, false)
    }
    pub(crate) fn begin_verified_uncommitted_cleanup(
        &mut self,
        id: Uuid,
        attempt: Uuid,
        needs_vault_cleanup: bool,
    ) -> Result<bool> {
        let mut record = self.active_attempt(id, attempt)?;
        self.payload(id)?;
        record.replacement_failure = None;
        record.creation_failure = None;
        record.create_not_sent = false;
        record.retry_at = 0;
        record.session_key = None;
        record.transferred_bytes = 0;
        if needs_vault_cleanup {
            record.unsent_checkpoint_cleanup = Some(UnsentCheckpointCleanup::Pending);
            self.save(&record)?;
            Ok(true)
        } else {
            record.unsent_checkpoint_cleanup = None;
            record.attempt = None;
            record.state = UploadState::Pending;
            self.save(&record)?;
            Ok(false)
        }
    }
    pub(crate) fn retry_verified_uncommitted_with_cleanup(
        &mut self,
        id: Uuid,
        needs_checkpoint_cleanup: bool,
    ) -> Result<()> {
        let mut record = self.get(id)?;
        if !matches!(
            record.state,
            UploadState::VerifyRequired | UploadState::Failed
        ) {
            return Err(JournalError::Stale);
        }
        self.payload(id)?;
        record.state = UploadState::Pending;
        record.replacement_failure = None;
        record.creation_failure = None;
        record.create_not_sent = false;
        record.unsent_checkpoint_cleanup =
            needs_checkpoint_cleanup.then_some(UnsentCheckpointCleanup::Pending);
        record.attempt = None;
        record.retry_at = 0;
        record.session_key = None;
        record.transferred_bytes = 0;
        self.save(&record)
    }
    /// A user retry or reauthentication requests verification, never a blind
    /// replay. Conflicts require an explicit resolution intent.
    pub fn request_retry(&mut self, id: Uuid) -> Result<()> {
        let mut record = self.get(id)?;
        if record.base.as_ref().is_some_and(|base| !base.resolved) {
            return Err(JournalError::Stale);
        }
        if !matches!(
            record.state,
            UploadState::Failed | UploadState::VerifyRequired
        ) {
            return Err(JournalError::Stale);
        }
        // Consume proof in the same transaction that enables the retry.
        // If that attempt is interrupted it must use normal recovery.
        let retry_unsent = record.create_not_sent
            && record.state == UploadState::Failed
            && record.is_fresh_create();
        if retry_unsent && record.unsent_checkpoint_cleanup == Some(UnsentCheckpointCleanup::Failed)
        {
            record.unsent_checkpoint_cleanup = Some(UnsentCheckpointCleanup::Pending);
        }
        record.state = if retry_unsent || record.unsent_checkpoint_cleanup.is_some() {
            if record.unsent_checkpoint_cleanup == Some(UnsentCheckpointCleanup::Failed) {
                record.unsent_checkpoint_cleanup = Some(UnsentCheckpointCleanup::Pending);
            }
            UploadState::Pending
        } else {
            UploadState::VerifyRequired
        };
        record.replacement_failure = None;
        record.creation_failure = None;
        record.create_not_sent = false;
        record.retry_at = 0;
        self.save(&record)
    }
    /// Reserve an uncertain operation for read-only remote reconciliation. This
    /// does not authorize another upload. A matching remote result can be
    /// acknowledged with this new attempt token; interruption requires recheck.
    pub fn claim_verification(&mut self, id: Uuid) -> Result<UploadRecord> {
        let mut record = self.get(id)?;
        if record.state != UploadState::VerifyRequired
            || record.base.as_ref().is_some_and(|base| !base.resolved)
            || !barriers::satisfied(&self.db, id)?
            || !replacements::locally_ready(&self.db, id)?
            || !directories::ready(&self.db, id)?
        {
            return Err(JournalError::Stale);
        }
        record.state = UploadState::Verifying;
        record.attempt = Some(Uuid::new_v4());
        self.save(&record)?;
        Ok(record)
    }
    /// Called only after a successful remote commit or verified remote receipt.
    /// An uncertain receipt after restart needs a new fenced verification attempt.
    pub fn acknowledge(&mut self, id: Uuid, attempt: Uuid, mut remote: Node) -> Result<()> {
        let mut record = self.active_attempt(id, attempt)?;
        if !record.representation.is_file_bytes() || record.identity_handoff.is_some() {
            return Err(JournalError::Intent);
        }
        let identity_matches = match &record.intent {
            UploadIntent::Create { parent, name } => {
                &remote.name == name && remote.parent_id.as_deref() == Some(parent.as_str())
            }
            UploadIntent::Replace { item, .. } => &remote.id == item,
        };
        if !identity_matches
            || remote.id.is_empty()
            || remote.kind != NodeKind::File
            || remote.package
            || remote.target.is_some()
            || remote.size != record.size
            || remote.content_revision().is_none()
        {
            return Err(JournalError::Corrupt);
        }
        if matches!(record.intent, UploadIntent::Replace { .. }) {
            let name = match replacements::receipt_name(&self.db, id)? {
                Some(name) => Some(name),
                None => self
                    .namespace_for_operation(id)?
                    .and_then(|object| object.remote.map(|previous| previous.name)),
            };
            if let Some(name) = name {
                // A content replacement cannot rename an item. Atomic editor
                // replacement takes its name from the detached destination
                // captured at staging. An ordinary save keeps its prior
                // remote presentation.
                remote.name = name;
            }
        }
        record.remote = Some(remote);
        record.state = UploadState::Uploaded;
        record.transferred_bytes = record.size;
        record.attempt = None;
        self.save(&record)
    }
    /// Rescue a refused save as an ordinary create. Publish the copy, move its
    /// local namespace binding and resolve the original in one transaction.
    /// The original cloud identity is released so it can be listed independently.
    /// The newest acknowledged local bytes win; all superseded payloads remain
    /// retained. Only an untouched linear save chain can be resolved together.
    /// A never-attempted editor cleanup is moved behind the rescue receipt.
    /// Other cross-object dependencies and uncertain successors require review.
    pub fn keep_both(&mut self, id: Uuid, parent: String, name: String) -> Result<UploadRecord> {
        if !self.get(id)?.representation.is_file_bytes() {
            return Err(JournalError::Intent);
        }
        let commit = rescue::prepare(self, id, &parent, &name)?;
        let scope = commit.scope();
        let bytes = self.payload(commit.payload_id())?;
        self.enqueue_generation(
            scope,
            UploadIntent::Create { parent, name },
            WriteOrder::default(),
            Some(GenerationCommit::Rescue(Box::new(commit))),
            bytes,
        )
    }

    pub fn prune_uploaded_payload(&mut self, id: Uuid) -> Result<()> {
        if self.get(id)?.state != UploadState::Uploaded {
            return Err(JournalError::Stale);
        }
        match std::fs::remove_file(self.objects.join(id.to_string())) {
            Ok(()) => {
                File::open(&self.objects)?.sync_all()?;
                #[cfg(feature = "test-support")]
                crate::journal::durable::record("journal::prune_uploaded_payload");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(JournalError::Storage),
        }
        Ok(())
    }
}
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(i64::MAX as u64)
}

/// Which durable writes a process actually reached before it died.
///
/// Milestone 2 asks for crash tests at every durable transition. Enumerating the
/// transitions is static and settled -- 31 on runtime paths, see
/// `docs/benchmarks/durable-transition-sites.json` -- but deciding which ones a
/// given crash fixture crosses is not: an attempt to read it out of the call
/// graph returned nothing for a fixture that plainly performs durable work,
/// because its calls run through test helpers.
///
/// So the fixtures measure it instead. Each site records itself, and a crash
/// fixture writes the set it reached alongside its ready signal, before being
/// killed. The claim then rests on what the program did rather than on what
/// someone read.
///
/// Behind `test-support` rather than `cfg(test)`: the crash fixtures are
/// integration tests, which link this library without `cfg(test)` set. `reached`
/// is a plain sorted `Vec<&'static str>` behind a mutex rather than anything
/// cleverer, because it is written a few dozen times per fixture and read once.
#[cfg(feature = "test-support")]
pub mod durable {
    use std::sync::Mutex;

    static REACHED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    /// Called immediately after a durable write commits or fsyncs.
    pub fn record(site: &'static str) {
        if let Ok(mut reached) = REACHED.lock()
            && !reached.contains(&site)
        {
            reached.push(site);
        }
    }

    /// The sites reached so far, sorted, for a fixture to persist before dying.
    #[must_use]
    pub fn reached() -> Vec<&'static str> {
        let mut sites = REACHED.lock().map(|r| r.clone()).unwrap_or_default();
        sites.sort_unstable();
        sites
    }
}
