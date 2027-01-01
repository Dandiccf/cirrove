//! Desired account state, mount ownership and status. Observation failures never
//! count as an ejection; mount directories are checked on every mount attempt.
mod native_import;
mod native_trash;
use crate::writable::WriteProvider;
use crate::{
    accounts::{Account, Settings},
    engine::{Engine, FeedHealth},
    filesystem::{CloudFs, CloudSession},
};
use anyhow::{Context, Result, bail};
use cirrove_core::{CancellationToken, ReadProvider};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::RwLock;

/// An uncapped observation of the running account, separate from history.
/// Absent if the daemon could not inspect any part of the mount.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MountActivity {
    pub pending_uploads: u64,
    pub pending_mutations: u64,
    pub dirty_working_files: u64,
    pub open_file_handles: u64,
    pub verifying: u64,
    pub active_jobs: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<MountActivity>,
    /// Observed mount with an active writer. Never authorizes a particular item.
    /// Older daemons omit this and clients still need the per-file checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writable_mount: Option<bool>,
    /// This running account supports local-only recovery listing and export.
    /// Does not imply retained changes exist or authorize cloud writes.
    #[serde(default)]
    pub local_recovery: bool,
    /// This daemon enforces read-only mounts and local recovery even when the
    /// saved grant allows changes. Desired account settings are not downgraded.
    #[serde(default)]
    pub recovery_only: bool,
    /// Stable settings identity for desktop actions. Older daemon responses omit it.
    #[serde(default)]
    pub account_id: String,
    /// Provider discriminator; absent in older status replies.
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub drive_id: String,
    /// A wastebasket a file manager left in the drive root before the mount
    /// learned to refuse one, by name. The mount will not remove it -- that is
    /// the person's folder and their decision -- but until now nothing told
    /// them it was there (ADR 0008).
    #[serde(default)]
    pub wastebasket: Option<String>,
    #[serde(default)]
    pub root_id: String,
    /// Desired state observed by this manager, not an acknowledgement of a UI click.
    #[serde(default)]
    pub enabled: bool,
    pub label: String,
    pub account: String,
    pub tenant: String,
    pub drive: String,
    pub mount_path: PathBuf,
    pub mounted: bool,
    pub state: String,
    pub feeds: Vec<FeedHealth>,
    #[serde(default)]
    pub directory_freshness: crate::DirectoryFreshness,
    /// Adapter read-path counters, when the adapter keeps them. Reported because
    /// nothing else can see them: the window path runs only behind the content
    /// cache, so a direct-to-adapter check reports zero windows no matter how the
    /// mounted daemon is behaving. `null` means this adapter does not count.
    #[serde(default)]
    pub read_path: Option<cirrove_core::ReadPathCounters>,
    /// What each pin reserved and what it has actually kept. Reported here
    /// because there is nowhere else to see it: pinning changes what the cache
    /// may evict, and a user with no view of that cannot tell content that is
    /// held offline from content that merely happens to be cached.
    #[serde(default)]
    pub pins: Vec<crate::engine::PinStatus>,
    /// What pinning has claimed of the cache budget and what is left, so a
    /// caller can see it filling rather than learning about it from a refusal.
    #[serde(default)]
    pub pin_budget: crate::engine::PinBudget,
    /// Why saves were last refused, when they were. The kernel gets `ENOSPC` for
    /// both a full budget and a full disk because that is what an application
    /// can act on; it is also all an application learns, and the two remedies
    /// are opposite. `null` means no save has been refused since this daemon
    /// started.
    #[serde(default)]
    pub save_refusal: Option<crate::journal::SaveRefusal>,
    /// Namespace changes the daemon has stopped trying to apply -- a conflict, a
    /// failure, or one held for review. Each is a change the mount already acted
    /// on locally that the provider never took, so the two disagree and nothing
    /// retries. A read-only connection still reports earlier retained changes.
    ///
    /// This reports rather than resolves. It exists because the daemon could
    /// strand a change in silence: fourteen folder removals ended in `Conflict`
    /// on a live drive, leaving the directories hidden in the mount and present
    /// in the account, and no status field said a word. A count names no paths,
    /// so it costs nothing to carry always.
    ///
    /// Added without moving `STATUS_PROTOCOL_VERSION`, which the desktop compares
    /// for equality: `#[serde(default)]` means an older daemon's reply reads back
    /// as zero, which is not a lie -- it is the count that daemon can report.
    #[serde(default)]
    pub stuck_changes: u64,
    /// Saves that did not reach the cloud -- uploads the provider refused or
    /// that failed, including retained saves after a read-only downgrade.
    /// Older daemon responses omit it.
    #[serde(default)]
    pub failed_uploads: u64,
    /// Operations whose cloud outcome is being verified; never retry blindly.
    #[serde(default)]
    pub unconfirmed_changes: u64,
    /// Changes whenever what this account keeps offline changes: a pin made or
    /// released, or one of its files arriving. The file manager watches it to
    /// know when to ask again; see [`crate::engine::Engine::kept_generation`].
    #[serde(default)]
    pub kept_generation: u64,
    /// Long work somebody asked for that is still going -- keeping a folder
    /// offline is the only kind so far -- and the last few that ended badly.
    ///
    /// Filled when the status is answered rather than by the five-second loop
    /// that rebuilds everything else here: this is a progress bar, and one that
    /// moved five seconds ago is a spinner with extra steps. See [`crate::jobs`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<crate::jobs::Job>,
    pub indexed_feeds: u64,
    pub indexed_items: u64,
}
/// The single state a caller sees, from the feeds behind it.
///
/// Extracted from the status loop so it can be asserted. The ordering is the
/// substance and it is not alphabetical: `sign_in_required` outranks every other
/// feed state because it is the only one a user can act on, and a second feed
/// that is merely offline must not hide it. A mount error outranks all of them,
/// because a mount that is not there is not a connection problem.
///
/// This is what `cirrove status`, the window and the tray all read, and the
/// chain into it -- a provider refusing the grant becoming a feed that says
/// sign_in_required -- is held by
/// `read_only::an_expired_grant_is_shown_as_needing_sign_in_and_not_as_being_offline`.
fn account_state(
    mount_error: Option<&str>,
    feeds: &[crate::engine::FeedHealth],
    mounted_onedrive: Option<&str>,
) -> String {
    if let Some(error) = mount_error {
        return error.to_owned();
    }
    if feeds.is_empty() {
        return "starting".into();
    }
    if feeds.iter().any(|f| f.state == "sign_in_required") {
        return "sign_in_required".into();
    }
    // A folder-only grant can allow foreground reads while drive delta
    // stays unavailable. Do not infer either revocation or full readiness.
    if let Some(primary) = mounted_onedrive
        && !primary.is_empty()
        && feeds
            .iter()
            .any(|f| f.collection == primary && f.state == "ready")
        && feeds.iter().any(|f| f.state == "unavailable")
        && feeds.iter().all(|f| {
            f.state == "ready"
                || (f.state == "unavailable" && !f.collection.is_empty() && f.collection != primary)
        })
    {
        return "linked_updates_unavailable".into();
    }
    if feeds.iter().any(|f| f.state != "ready") {
        return "updating_or_offline".into();
    }
    "ready".into()
}
pub type ProviderFactory = Arc<dyn Fn(&Account) -> Result<Arc<dyn ReadProvider>> + Send + Sync>;

enum ProviderSelection {
    ConfiguredOwned,
    Injected(ProviderFactory),
}
impl ProviderSelection {
    fn mount_providers(
        &self,
        account: &Account,
        state: &Path,
        writes: Option<WriteFactory>,
    ) -> Result<(Arc<dyn ReadProvider>, Option<WriteFactory>)> {
        // A single adapter shares token refresh and rate limits across both
        // interfaces. iCloud alone requires a journal-bound writer.
        if matches!(self, Self::ConfiguredOwned)
            && !matches!(account.registration, cirrove_auth::AppRegistration::ICloud)
            && account.access == cirrove_auth::AccessMode::ReadWrite
            && writes.is_some()
        {
            let (read, writer) = crate::accounts::writable_adapters(account)?;
            let factory: WriteFactory = Arc::new(move |_, _| Ok(writer.clone()));
            return Ok((read, Some(factory)));
        }
        let read = match self {
            Self::ConfiguredOwned => crate::accounts::provider_with_state(account, state)?,
            Self::Injected(factory) => factory(account)?,
        };
        Ok((read, writes))
    }

    async fn prepare_mount_write(
        &self,
        engine: &Engine,
        state: &Path,
        writes: Option<&WriteFactory>,
    ) -> Result<Option<(Arc<dyn WriteProvider>, WriteContext)>> {
        if matches!(self, Self::ConfiguredOwned)
            && writes.is_some()
            && engine.account.access == cirrove_auth::AccessMode::ReadWrite
        {
            crate::accounts::check_write_grant(&engine.account).await?;
        }
        prepare_write(engine, state, writes).await
    }

    fn owns_icloud_session(
        &self,
        registration: &cirrove_auth::AppRegistration,
        recovery_only: bool,
    ) -> bool {
        !recovery_only
            && matches!(self, Self::ConfiguredOwned)
            && matches!(registration, cirrove_auth::AppRegistration::ICloud)
    }
}

/// Builds the write half of a provider, for accounts that carry a write grant.
///
/// Kept separate from `ProviderFactory` rather than folded into it because the
/// deterministic providers the tests inject supply reads only. A mount they drive
/// stays read-only, which is the honest outcome, instead of failing to start.
pub type WriteFactory =
    Arc<dyn Fn(&Account, &WriteContext) -> Result<Arc<dyn WriteProvider>> + Send + Sync>;

/// Account-local write state, opened only after Engine has acquired ownership.
/// Factories and workers share this exact journal and checkpoint vault. In
/// particular, a provider must not open a second journal to resolve operations.
/// The metadata path is for scoped snapshots; release SQLite before network I/O.
pub struct WriteContext {
    state: PathBuf,
    metadata_db: PathBuf,
    journal: Arc<std::sync::Mutex<crate::journal::UploadJournal>>,
    checkpoints: Arc<dyn cirrove_auth::CredentialVault>,
    icloud_staging_budget: Option<cirrove_icloud::ICloudWriteStagingBudget>,
}

impl WriteContext {
    pub(crate) fn icloud_staging_budget(&self) -> Option<cirrove_icloud::ICloudWriteStagingBudget> {
        self.icloud_staging_budget.clone()
    }
    pub fn state(&self) -> &Path {
        &self.state
    }

    pub fn metadata_db(&self) -> &Path {
        &self.metadata_db
    }

    pub fn journal(&self) -> Arc<std::sync::Mutex<crate::journal::UploadJournal>> {
        self.journal.clone()
    }

    pub fn checkpoints(&self) -> Arc<dyn cirrove_auth::CredentialVault> {
        self.checkpoints.clone()
    }

    pub(crate) async fn open(engine: &Engine, state: &Path) -> Result<Self> {
        let owner = engine.account.id.clone();
        let directory = state.join("accounts").join(&owner).join("journal");
        // Pending edits are durable and separate from the evictable read cache.
        // Honor the configured account budget, including on reopen; a reduction
        // refuses further growth without deleting already accepted local data.
        let quota = engine.account.cache_bytes;
        let journal = tokio::task::spawn_blocking(move || {
            crate::journal::UploadJournal::open(&directory, &owner, quota)
        })
        .await??;
        let checkpoints: Arc<dyn cirrove_auth::CredentialVault> = match engine.account.registration
        {
            cirrove_auth::AppRegistration::ICloud => Arc::new(
                cirrove_icloud::SealedUploadCheckpointVault::new(state, &engine.account.id)?,
            ),
            _ => Arc::new(cirrove_auth::DesktopVault),
        };
        Ok(Self {
            state: state.to_owned(),
            metadata_db: engine.db.clone(),
            journal: Arc::new(std::sync::Mutex::new(journal)),
            checkpoints,
            icloud_staging_budget: engine.icloud_write_staging_budget(),
        })
    }
}
#[cfg(test)]
struct NativeReplaceEnqueuePause {
    ready: tokio::sync::oneshot::Sender<uuid::Uuid>,
    release: std::sync::mpsc::Receiver<()>,
}
#[cfg(test)]
struct NativeReplaceCaptureFixture {
    account: String,
    original: cirrove_core::Node,
    semantic: cirrove_core::upload::PackageSemanticIdentity,
    calls: std::sync::atomic::AtomicUsize,
}
#[cfg(test)]
type UnquiescePause = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[derive(Default)]
struct RestartAdmissionState {
    lease: Option<(String, std::time::Instant)>,
    quiescing_in_progress: bool,
    control_mutations: usize,
    mount_transitions: usize,
}
impl RestartAdmissionState {
    fn prune_expired(&mut self, now: std::time::Instant) {
        if self.lease.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.lease = None;
        }
    }
    fn has_active_lease(&mut self, now: std::time::Instant) -> bool {
        self.prune_expired(now);
        self.lease.is_some()
    }
}
pub(crate) struct ControlMutationGuard<'a>(&'a std::sync::Mutex<RestartAdmissionState>);
impl Drop for ControlMutationGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.lock() {
            state.control_mutations = state.control_mutations.saturating_sub(1);
        }
    }
}
struct MountTransitionGuard<'a>(&'a std::sync::Mutex<RestartAdmissionState>);
impl Drop for MountTransitionGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.lock() {
            state.mount_transitions = state.mount_transitions.saturating_sub(1);
        }
    }
}
struct QuiesceProgressGuard<'a>(&'a std::sync::Mutex<RestartAdmissionState>);
impl Drop for QuiesceProgressGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.lock() {
            state.quiescing_in_progress = false;
        }
    }
}

pub struct Manager {
    // Run-wide: reloads, re-enables and healed sign-ins cannot start a writer.
    recovery_only: bool,
    restart_admission: std::sync::Mutex<RestartAdmissionState>,
    pub status: RwLock<Vec<AccountStatus>>,
    /// Changes to `status`, as edges, for desktop clients that cannot poll.
    ///
    /// A broadcast sender rather than a list of client channels because the
    /// daemon must never block on a slow reader: a subscriber that falls behind
    /// is told so and re-primed, which is the right cure for a level and cheaper
    /// than the backlog it would otherwise be handed. See `crate::events`.
    events: tokio::sync::broadcast::Sender<crate::events::Event>,
    /// The engines the run loop is holding, so a control request can reach one.
    ///
    /// `running` is a local in `run()`, which is why `accounts::set_pin` wrote the
    /// store out of band: nothing outside that loop had an engine. This is the
    /// same shape as `status` above and is written at the same two points, so a
    /// request never reaches an engine whose mount is being torn down.
    engines: RwLock<HashMap<String, Arc<Engine>>>,
    /// The write half of a writable mount, registered beside its engine and for
    /// the same reason: `Running` is a local in `run()`, so a control request
    /// had no way to reach one. Absent for a read-only mount, which is what a
    /// caller asking to clear stuck changes on one should be told.
    writers: RwLock<HashMap<String, crate::filesystem::WriteControl>>,
    export_slots: Arc<tokio::sync::Semaphore>,
    native_import_slots: Arc<tokio::sync::Semaphore>,
    #[cfg(test)]
    native_abandon_inspector:
        std::sync::Mutex<Option<Arc<native_import::native_abandon::TestInspector>>>,
    #[cfg(test)]
    native_replace_capture_fixture: std::sync::Mutex<Option<Arc<NativeReplaceCaptureFixture>>>,
    #[cfg(test)]
    native_replace_after_enqueue: std::sync::Mutex<Option<NativeReplaceEnqueuePause>>,
    #[cfg(test)]
    pub(crate) unquiesce_pause: std::sync::Mutex<Option<UnquiescePause>>,
}
impl Default for Manager {
    fn default() -> Self {
        Self {
            recovery_only: false,
            restart_admission: std::sync::Mutex::new(RestartAdmissionState::default()),
            status: RwLock::default(),
            engines: RwLock::default(),
            writers: RwLock::default(),
            export_slots: Arc::new(tokio::sync::Semaphore::new(1)),
            native_import_slots: Arc::new(tokio::sync::Semaphore::new(1)),
            #[cfg(test)]
            native_abandon_inspector: std::sync::Mutex::new(None),
            #[cfg(test)]
            native_replace_capture_fixture: std::sync::Mutex::new(None),
            #[cfg(test)]
            native_replace_after_enqueue: std::sync::Mutex::new(None),
            #[cfg(test)]
            unquiesce_pause: std::sync::Mutex::new(None),
            events: tokio::sync::broadcast::channel(crate::events::EVENT_QUEUE_DEPTH).0,
        }
    }
}
/// The cloud's version of a file, in one line: how big it is and when it
/// changed. Deliberately plain -- a person comparing two versions wants the two
/// facts that differ, not a paragraph.
fn describe_remote(node: &cirrove_core::Node) -> String {
    if node.modified_unix == 0 {
        return format!("{} bytes", node.size);
    }
    let when = chrono_date_at(node.modified_unix as i64);
    format!("{} bytes, changed {when}", node.size)
}

/// `Report.docx` becomes `Report (conflicted copy 2026-09-16).docx`.
///
/// The suffix goes before the extension so the file still opens with the
/// program it belongs to, and the date is there because a second conflict on
/// the same file must not silently overwrite the first rescue.
fn conflicted_copy_name(name: &str) -> String {
    let stamp = chrono_date();
    match name.rsplit_once('.') {
        // A dotfile is all extension and no stem; it keeps its whole name.
        Some((stem, extension)) if !stem.is_empty() => {
            format!("{stem} (conflicted copy {stamp}).{extension}")
        }
        _ => format!("{name} (conflicted copy {stamp})"),
    }
}

/// Today, as `YYYY-MM-DD`, without taking a date library for one line.
fn chrono_date() -> String {
    chrono_date_at(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
    )
}

/// A unix second as `YYYY-MM-DD`, in UTC.
fn chrono_date_at(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let (mut year, mut left) = (1970i64, days);
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let length = if leap { 366 } else { 365 };
        if left < length {
            break;
        }
        left -= length;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    for length in months {
        if left < length {
            break;
        }
        left -= length;
        month += 1;
    }
    format!("{year:04}-{month:02}-{:02}", left + 1)
}

impl Manager {
    #[cfg(test)]
    pub(crate) async fn with_test_mount(
        engine: Arc<Engine>,
        writer: Option<crate::filesystem::WriteControl>,
    ) -> Self {
        let manager = Self::default();
        let id = engine.account.id.clone();
        manager.status.write().await.push(AccountStatus {
            account_id: id.clone(),
            label: engine.account.label.clone(),
            enabled: true,
            mounted: true,
            provider: engine.provider.provider_id().into(),
            drive_id: engine.account.drive.id.clone(),
            root_id: engine.account.root_id.clone(),
            mount_path: engine.account.mount_path.clone(),
            ..Default::default()
        });
        if let Some(writer) = writer {
            manager.writers.write().await.insert(id.clone(), writer);
        }
        manager.engines.write().await.insert(id, engine);
        manager
    }

    #[cfg(test)]
    pub(crate) async fn replace_test_mount(
        &self,
        engine: Arc<Engine>,
        writer: Option<crate::filesystem::WriteControl>,
    ) {
        let id = engine.account.id.clone();
        match writer {
            Some(writer) => {
                self.writers.write().await.insert(id.clone(), writer);
            }
            None => {
                self.writers.write().await.remove(&id);
            }
        }
        self.engines.write().await.insert(id, engine);
    }

    /// A stream of changes, primed by the caller with `events::prime`.
    ///
    /// The receiver this returns is the only thing keeping events flowing to a
    /// client; dropping it unsubscribes. A send with no receivers is not an
    /// error here, it is the ordinary case of a daemon nobody is watching.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<crate::events::Event> {
        self.events.subscribe()
    }

    /// Publish one change directly.
    ///
    /// Tests only. In a real daemon `run` is the sole publisher, and a test that
    /// had to start it to see one event would be an integration test of the
    /// account loop rather than of the channel.
    #[cfg(test)]
    pub fn publish_for_test(&self, event: crate::events::Event) {
        let _ = self.events.send(event);
    }

    async fn recovery_control(
        &self,
        engine: Arc<Engine>,
    ) -> Result<crate::recovery::RecoveryControl> {
        if engine.account.access == cirrove_auth::AccessMode::ReadOnly {
            return crate::recovery::RecoveryControl::read_only(engine).await;
        }
        let writer = self
            .writers
            .read()
            .await
            .get(&engine.account.id)
            .cloned()
            .context("this account has no active saved-change journal")?;
        crate::recovery::RecoveryControl::writer(engine, writer)
    }
    pub async fn recovery_working(
        &self,
        request: &crate::RecoveryWorkingRequest,
    ) -> Result<(Vec<crate::journal::WorkingRecovery>, Option<uuid::Uuid>)> {
        let engine = self.engine(&request.label).await?;
        let control = self.recovery_control(engine.clone()).await?;
        control
            .working_recovery_list(request.after, request.limit)
            .await
    }
    pub async fn export_working(
        &self,
        request: &crate::ExportWorkingRequest,
    ) -> Result<crate::jobs::Job> {
        let permit = self
            .export_slots
            .clone()
            .try_acquire_owned()
            .context("another recovery export is running")?;
        let destination = &request.destination;
        if !destination.is_absolute() || destination.as_os_str().len() > 4096 {
            bail!("choose an absolute local destination");
        }
        let engine = self.engine(&request.label).await?;
        let statuses = self.status.read().await;
        if statuses
            .iter()
            .any(|a| destination.starts_with(&a.mount_path))
            || engine
                .db
                .parent()
                .is_some_and(|p| destination.starts_with(p))
        {
            bail!("choose a destination outside Cirrove mounts and local state");
        }
        drop(statuses);
        let control = self.recovery_control(engine.clone()).await?;
        let source = control
            .working_export_source(request.file, request.generation)
            .await?;
        engine.start_working_export(control, source, destination.clone(), permit)
    }
    /// Start a bounded local recovery copy; the journal and cloud intent remain unchanged.
    pub async fn export_save(
        &self,
        request: &crate::ExportSaveRequest,
    ) -> Result<crate::jobs::Job> {
        let permit = self
            .export_slots
            .clone()
            .try_acquire_owned()
            .context("another recovery export is running")?;
        let destination = &request.destination;
        if !destination.is_absolute() || destination.as_os_str().len() > 4096 {
            bail!("choose an absolute local destination");
        }
        let engine = self.engine(&request.label).await?;
        let statuses = self.status.read().await;
        if statuses
            .iter()
            .any(|a| destination.starts_with(&a.mount_path))
            || engine
                .db
                .parent()
                .is_some_and(|p| destination.starts_with(p))
        {
            bail!("choose a destination outside Cirrove mounts and local state");
        }
        drop(statuses);
        let control = self.recovery_control(engine.clone()).await?;
        let source = control.local_export_source(request.operation).await?;
        engine.start_local_export(control, source, destination.clone(), permit)
    }
    fn check_connection(engine: &Engine, selected: &crate::SelectedMountRequest) -> Result<()> {
        let account = &engine.account;
        anyhow::ensure!(
            !selected.label.is_empty()
                && selected.label == account.label
                && selected.account == account.id
                && selected.provider == engine.provider.provider_id()
                && selected.drive == account.drive.id
                && selected.root == account.root_id
                && selected.mount.as_os_str() == account.mount_path.as_os_str()
                && !engine.cancel.is_cancelled(),
            "connection changed, review the account again"
        );
        Ok(())
    }

    async fn recovery_writer(
        &self,
        label: &str,
        selected: Option<&crate::SelectedMountRequest>,
    ) -> Result<(Arc<Engine>, crate::filesystem::WriteControl)> {
        let engine = self.engine(label).await?;
        let account = &engine.account;
        if let Some(selected) = selected {
            Self::check_connection(&engine, selected)?;
        }
        let control = self
            .writers
            .read()
            .await
            .get(&account.id)
            .cloned()
            .context("this account is mounted read-only")?;
        anyhow::ensure!(control.belongs_to(&engine), "mount changed");
        self.check_writable_mount(&engine, "").await?;
        Ok((engine, control))
    }

    /// Abandon every stuck removal on one account, and say what is left.
    ///
    /// Discarding, never retrying: a conflict means the remote moved under us,
    /// and re-sending a delete against whatever is there now is how a stale
    /// intent destroys someone else's change. What this does is drop the local
    /// intent so the mount shows what the provider actually has; deciding again
    /// is then an ordinary delete built from current state.
    pub async fn discard_stuck(&self, label: &str) -> Result<(u64, u64)> {
        self.discard_stuck_on(label, None).await
    }

    pub(crate) fn begin_control_mutation(&self) -> Result<ControlMutationGuard<'_>> {
        let mut state = self
            .restart_admission
            .lock()
            .map_err(|_| anyhow::anyhow!("restart admission unavailable"))?;
        let now = std::time::Instant::now();
        if state.quiescing_in_progress || state.has_active_lease(now) {
            bail!("Cirrove is busy preparing to restart");
        }
        state.control_mutations += 1;
        Ok(ControlMutationGuard(&self.restart_admission))
    }

    fn try_begin_mount_transition(&self) -> Option<MountTransitionGuard<'_>> {
        let mut state = self.restart_admission.lock().ok()?;
        let now = std::time::Instant::now();
        if state.quiescing_in_progress || state.has_active_lease(now) {
            return None;
        }
        state.mount_transitions += 1;
        Some(MountTransitionGuard(&self.restart_admission))
    }

    pub(crate) async fn discard_stuck_on(
        &self,
        label: &str,
        selected: Option<&crate::SelectedMountRequest>,
    ) -> Result<(u64, u64)> {
        let _mutation = self.begin_control_mutation()?;
        let (_, control) = self.recovery_writer(label, selected).await?;
        let discarded = control.discard_stuck().await?;
        Ok((discarded, control.stuck_changes().await.unwrap_or(0)))
    }
    /// Queue eligible stuck changes for another attempt.
    /// Returns `(queued, conflicts)`: changes queued again and conflicts kept for review.
    pub async fn retry_stuck(&self, label: &str) -> Result<(u64, u64)> {
        self.retry_stuck_on(label, None).await
    }

    pub(crate) async fn retry_stuck_on(
        &self,
        label: &str,
        selected: Option<&crate::SelectedMountRequest>,
    ) -> Result<(u64, u64)> {
        let _mutation = self.begin_control_mutation()?;
        let (_, control) = self.recovery_writer(label, selected).await?;
        Ok(control.retry_stuck().await?)
    }
    /// Remove these paths without the provider's recycle bin (ADR 0008).
    ///
    /// Refuses unless the caller says it has asked the person and been told
    /// yes. That is not politeness: the daemon cannot see a dialogue, and a
    /// client that forgot to show one would otherwise destroy files silently on
    /// its say-so. A caller that lies about it has taken the responsibility.
    pub async fn delete_permanently(
        &self,
        label: &str,
        paths: &[String],
        confirmed: bool,
    ) -> Result<Vec<crate::PermanentDeletion>> {
        self.remove_confirmed(label, paths, confirmed, None).await
    }

    pub(crate) async fn remove_confirmed(
        &self,
        label: &str,
        paths: &[String],
        confirmed: bool,
        target: Option<&crate::item_access::CheckedFile>,
    ) -> Result<Vec<crate::PermanentDeletion>> {
        // Start the budget before resolving a path, which can require network I/O.
        let checked = target.map(|file| (file, crate::item_access::check_deadline()));
        if !confirmed {
            bail!("permanent deletion needs the person to have been asked; nothing was removed");
        }
        let _mutation = self.begin_control_mutation()?;
        let id = self.account_id(label).await?;
        let engine = self
            .engines
            .read()
            .await
            .get(&id)
            .cloned()
            .context("this account is not running")?;
        let writer = self
            .writers
            .read()
            .await
            .get(&id)
            .cloned()
            .filter(|writer| writer.belongs_to(&engine))
            .context("this account is mounted read-only or has changed; nothing was removed")?;
        let provider = writer
            .provider()
            .context("this account's writers are not running yet")?;
        let selection = if let Some(target) = target {
            anyhow::ensure!(
                engine.provider.provider_id() == cirrove_onedrive::PROVIDER_ID
                    && target.engine_instance == engine.instance
                    && engine.account.label == label
                    && paths == std::slice::from_ref(&target.path)
                    && target.scope.account == engine.account.id,
                "selected drive changed"
            );
            self.check_selected_mount(&engine, &target.path).await?;
            let selected =
                crate::filesystem::AccessSelection::resolve(writer, &engine, &target.path).await?;
            anyhow::ensure!(
                !selected.links.selected,
                "select the original file instead of a shortcut"
            );
            anyhow::ensure!(
                target.matches(&target.path, &selected.visible.0, &selected.visible.1),
                "the selected file or version changed; nothing was removed"
            );
            Some((self, selected))
        } else {
            if engine.provider.provider_id() == cirrove_onedrive::PROVIDER_ID {
                bail!("OneDrive permanent deletion requires a version-aware client");
            }
            None
        };
        Ok(engine
            .delete_from_mount(paths, provider.as_ref(), checked, selection)
            .await)
    }
    /// Keep both copies of every save the cloud refused: put the person's bytes
    /// beside the remote version under a new name.
    ///
    /// Until this existed a conflicted save could only be discarded, and
    /// discarding one throws away what the person wrote. The bytes are still in
    /// the journal, sealed and verified, so the honest resolution is to keep
    /// both and let the person compare them.
    ///
    /// The copy's name is not translated. It is a file name that goes to the
    /// cloud and comes back to every other machine on the account, and a name
    /// that changed with the desktop's language would make one person's copy
    /// unrecognisable to the next.
    pub async fn keep_both(&self, label: &str) -> Result<(u64, u64)> {
        let reply = self.keep_both_on(label, None).await?;
        Ok((reply.kept, reply.considered))
    }

    pub(crate) async fn keep_both_on(
        &self,
        label: &str,
        selected: Option<&crate::SelectedMountRequest>,
    ) -> Result<crate::KeepBothReply> {
        self.queue_copies(label, selected, None).await
    }

    pub(crate) async fn confirm_keep_both(
        &self,
        selected: &crate::SelectedMountRequest,
        revision: [u8; 32],
    ) -> Result<crate::KeepBothReply> {
        self.queue_copies(&selected.label, Some(selected), Some(revision))
            .await
    }

    async fn queue_copies(
        &self,
        label: &str,
        selected: Option<&crate::SelectedMountRequest>,
        revision: Option<[u8; 32]>,
    ) -> Result<crate::KeepBothReply> {
        let _mutation = self.begin_control_mutation()?;
        let (engine, control) = self.recovery_writer(label, selected).await?;
        let (report, ready, journal_revision) = self
            .keep_both_candidates(&engine, &control, revision.is_some())
            .await?;
        if let Some(expected) = revision {
            anyhow::ensure!(
                report.passed > 0 && report.revision == Some(expected),
                "saves or folder checks changed, review the copies again"
            );
        }
        Ok(crate::KeepBothReply {
            kept: control
                .keep_both(ready, revision.map(|_| journal_revision))
                .await?,
            considered: report.considered,
            add_denied: report.add_denied,
            add_unknown: report.add_unknown,
            refusal: None,
        })
    }

    pub(crate) async fn check_keep_both(
        &self,
        label: &str,
        selected: Option<&crate::SelectedMountRequest>,
    ) -> Result<crate::KeepBothCheck> {
        let (engine, control) = self.recovery_writer(label, selected).await?;
        anyhow::ensure!(
            (engine.provider.provider_id() == cirrove_onedrive::PROVIDER_ID
                && matches!(
                    engine.account.drive.drive_type.as_str(),
                    "business" | "documentLibrary" | "personal"
                ))
                || (engine.provider.provider_id() == "icloud"
                    && engine.account.drive.drive_type == "icloud_drive"),
            "folder checks require a writable OneDrive or iCloud Drive connection"
        );
        let (report, _, _) = self
            .keep_both_candidates(&engine, &control, selected.is_some())
            .await?;
        Ok(report)
    }

    async fn keep_both_candidates(
        &self,
        engine: &Arc<Engine>,
        control: &crate::filesystem::WriteControl,
        bind_preview: bool,
    ) -> Result<(
        crate::KeepBothCheck,
        Vec<(uuid::Uuid, String, String)>,
        [u8; 32],
    )> {
        // Leave time for the journal and reply within the control socket deadline.
        // Overseas CloudDocs round-trips need a slightly wider budget than single-call Graph reads.
        let budget = if engine.provider.provider_id() == "icloud" {
            Duration::from_secs(10)
        } else {
            Duration::from_secs(2)
        };
        let deadline = tokio::time::Instant::now() + budget;
        let (plans, journal_revision) = control.keep_both_plans(1000).await?;
        // Equal counts can describe different failed saves. Bind the input
        // identities and the actual copy destinations to this engine instance.
        use sha2::{Digest, Sha256};
        let mut comparison = bind_preview.then(Sha256::new);
        if let Some(hash) = &mut comparison {
            hash.update(engine.instance.as_bytes());
            hash.update(serde_json::to_vec(&plans)?);
            hash.update(journal_revision);
        }
        let mut reply = crate::KeepBothCheck {
            considered: plans.len() as u64,
            ..Default::default()
        };
        let mut ready = Vec::new();
        for (scope, plan) in plans {
            engine.check_scope(&scope)?;
            if !plan.file_bytes {
                continue;
            }
            let (parent, name) = match (plan.parent.clone(), plan.name.clone()) {
                (Some(parent), Some(name)) => (parent, name),
                _ => {
                    let Some(item) = plan.item.as_deref() else {
                        continue;
                    };
                    let node = if scope.provider == cirrove_onedrive::PROVIDER_ID {
                        // A writable former parent does not establish access to
                        // the original. Compare without updating the cached
                        // destination on a mismatch or following a moved file.
                        let Some(indexed) = engine.cached_recovery_node(&scope, item)? else {
                            continue;
                        };
                        if tokio::time::Instant::now() >= deadline {
                            continue;
                        }
                        let Ok(Ok(current)) = tokio::time::timeout_at(
                            deadline,
                            engine.provider.node(&scope, item, &engine.cancel),
                        )
                        .await
                        else {
                            continue;
                        };
                        if current.kind != cirrove_core::NodeKind::File
                            || current.package
                            || current.target.is_some()
                            || current.name.is_empty()
                            || current.parent_id.as_deref().is_none_or(str::is_empty)
                        {
                            continue;
                        }
                        if current.name != indexed.name || current.parent_id != indexed.parent_id {
                            reply.location_mismatch += 1;
                            continue;
                        }
                        current
                    } else if scope.provider == "icloud" {
                        let expected = match plan
                            .confirmed_source
                            .clone()
                            .filter(|(p, n)| !p.is_empty() && !n.is_empty())
                        {
                            Some(source) => Some(source),
                            None => {
                                engine
                                    .cached_recovery_node(&scope, item)?
                                    .and_then(|indexed| {
                                        if indexed.kind != cirrove_core::NodeKind::File
                                            || indexed.package
                                            || indexed.target.is_some()
                                            || indexed.name.is_empty()
                                        {
                                            return None;
                                        }
                                        let parent = indexed.parent_id.filter(|p| !p.is_empty())?;
                                        Some((parent, indexed.name))
                                    })
                            }
                        };
                        let Some((expected_parent, expected_name)) = expected else {
                            continue;
                        };
                        if tokio::time::Instant::now() >= deadline {
                            continue;
                        }
                        let current = match tokio::time::timeout_at(
                            deadline,
                            engine.provider.node(&scope, item, &engine.cancel),
                        )
                        .await
                        {
                            Ok(Ok(current)) => current,
                            // Two-identity CloudDocs replacements (another Cirrove
                            // device or macOS atomic save) retire `item` to
                            // TRASH_ROOT and publish a new active FILE ID at
                            // `(expected_parent, expected_name)`. Only accept a
                            // unique active successor file at that exact parent
                            // and name; plain deletions or moves stay unqueued.
                            Ok(Err(cirrove_core::ProviderError::NotFound)) => {
                                if tokio::time::Instant::now() >= deadline {
                                    continue;
                                }
                                let Ok(Ok(Some(successor))) = tokio::time::timeout_at(
                                    deadline,
                                    engine.provider.active_child_by_name(
                                        &scope,
                                        &expected_parent,
                                        &expected_name,
                                        &engine.cancel,
                                    ),
                                )
                                .await
                                else {
                                    continue;
                                };
                                successor
                            }
                            _ => continue,
                        };
                        if current.kind != cirrove_core::NodeKind::File
                            || current.package
                            || current.target.is_some()
                            || current.name.is_empty()
                            || current.parent_id.as_deref().is_none_or(str::is_empty)
                        {
                            continue;
                        }
                        if current.name != expected_name
                            || current.parent_id.as_deref() != Some(expected_parent.as_str())
                        {
                            reply.location_mismatch += 1;
                            continue;
                        }
                        if tokio::time::Instant::now() >= deadline {
                            continue;
                        }
                        let Ok(Ok(())) = tokio::time::timeout_at(
                            deadline,
                            engine
                                .provider
                                .validate_write_target(&scope, &current, &engine.cancel),
                        )
                        .await
                        else {
                            continue;
                        };
                        current
                    } else {
                        if tokio::time::Instant::now() >= deadline {
                            continue;
                        }
                        let Ok(Ok(node)) =
                            tokio::time::timeout_at(deadline, engine.node(&scope, item)).await
                        else {
                            continue;
                        };
                        if node.kind != cirrove_core::NodeKind::File
                            || node.package
                            || node.target.is_some()
                            || node.name.is_empty()
                            || node.parent_id.as_deref().is_none_or(str::is_empty)
                        {
                            continue;
                        }
                        node
                    };
                    let Some(parent) = node.parent_id.clone() else {
                        continue;
                    };
                    (parent, node.name.clone())
                }
            };
            // Resolving a save retires its export ID. Check the actual copy
            // destination before touching that save, including failed creates
            // which already carried a parent and skipped the source lookup.
            if (scope.provider == cirrove_onedrive::PROVIDER_ID
                && engine.account.drive.drive_type == "personal")
                || scope.provider == "icloud"
            {
                if scope.provider == "icloud" && engine.account.drive.drive_type != "icloud_drive" {
                    continue;
                }
                // Personal drives and iCloud Drive have no SharePoint listItem
                // rights mask. Require a live, ordinary parent. This is not a
                // write grant.
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                let folder = tokio::time::timeout_at(
                    deadline,
                    engine.provider.node(&scope, &parent, &engine.cancel),
                )
                .await;
                if !matches!(folder, Ok(Ok(node)) if node.id == parent
                    && node.kind == cirrove_core::NodeKind::Folder
                    && !node.package && node.target.is_none())
                {
                    continue;
                }
            } else if scope.provider == cirrove_onedrive::PROVIDER_ID
                && matches!(
                    engine.account.drive.drive_type.as_str(),
                    "business" | "documentLibrary"
                )
            {
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                let Ok(Ok((folder, state))) = tokio::time::timeout_at(
                    deadline,
                    engine.provider.access_metadata(
                        &scope,
                        &parent,
                        &engine.account.identity.tenant_id,
                        &engine.cancel,
                    ),
                )
                .await
                else {
                    continue;
                };
                if folder.id != parent
                    || folder.kind != cirrove_core::NodeKind::Folder
                    || folder.package
                    || folder.target.is_some()
                {
                    continue;
                }
                // Only a verified folder can contribute a rights decision.
                // Graph can omit the list item at the configured drive root.
                match state.item_rights {
                    Some(rights) if !rights.add => {
                        reply.add_denied += 1;
                        continue;
                    }
                    None if !engine.owns_recovery_root(&scope, &parent, deadline).await => {
                        reply.add_unknown += 1;
                        continue;
                    }
                    None => {
                        reply.owner_fallback += 1;
                        if let Some(hash) = &mut comparison {
                            hash.update(plan.id.as_bytes());
                        }
                    }
                    Some(_) => {}
                }
            }
            ready.push((plan.id, parent, conflicted_copy_name(&name)));
        }
        // Name lookup may have awaited the provider. Revalidate before resolving any saves.
        self.check_writable_mount(engine, "").await?;
        reply.passed = ready.len() as u64;
        if let Some(mut hash) = comparison {
            hash.update(serde_json::to_vec(&(
                &ready,
                reply.add_denied,
                reply.add_unknown,
                reply.owner_fallback,
                reply.location_mismatch,
            ))?);
            reply.revision = Some(hash.finalize().into());
        }
        Ok((reply, ready, journal_revision))
    }
    /// What changed lately on one account: the delta feed's recent deliveries
    /// and the journal's latest saves, latest first, `limit` of each. Names for
    /// replaced items come from the index, which has them because a save
    /// needs an indexed file to replace.
    pub async fn recent(&self, label: &str, limit: usize) -> Result<crate::RecentReply> {
        let engine = self.engine(label).await?;
        let remote = engine.recent.list(limit);
        if engine.account.access == cirrove_auth::AccessMode::ReadOnly {
            let control = self.recovery_control(engine).await?;
            let local = control.recent_local(limit).await?;
            let (stuck, failed) = control.retained_failure_history(limit).await?;
            return Ok(crate::RecentReply {
                remote,
                local,
                stuck,
                failed,
                refusal: None,
            });
        }
        let control = self.writers.read().await.get(&engine.account.id).cloned();
        if let Some(writer) = &control {
            anyhow::ensure!(writer.belongs_to(&engine), "mount changed");
        }
        let mut local = match &control {
            Some(control) => control.recent_local(limit).await.unwrap_or_default(),
            None => Vec::new(),
        };
        // Each journal row names its own drive. Item IDs can repeat across libraries.
        for (scope, change) in &mut local {
            if let Some(item) = &change.item
                && let Ok(node) = engine.node(scope, item).await
            {
                change.name = node.name;
            }
        }
        // The named stuck changes, with their ids turned into drive paths. The
        // writeback layer puts the item id in `path` because it is the only
        // thing it has; the engine is where an index lives to resolve it.
        let mut stuck = match &control {
            Some(control) => control.stuck_changes_named(limit).await.unwrap_or_default(),
            None => Vec::new(),
        };
        for (scope, change) in &mut stuck {
            if let Some(id) = change.path.take() {
                // A drive-relative path in a library lacks the mount's shortcut prefix.
                if scope.collection == engine.account.drive.id {
                    change.path = engine.relative_path_of(scope, &id).await;
                }
            }
        }
        // The same treatment for saves that failed. A create carries its own
        // name and no path; a replace carries only the item id, so it needs
        // both resolved before a person can act on it.
        let mut failed = match &control {
            Some(control) => control
                .failed_uploads_named(limit)
                .await
                .unwrap_or_default(),
            None => Vec::new(),
        };
        for (scope, change) in &mut failed {
            if let Some(id) = change.path.take() {
                // What the cloud has instead. A conflict says somebody else got
                // there first and, until this, said nothing else; choosing
                // between your version and theirs without being told anything
                // about theirs is a guess, not a choice.
                if let Ok(node) = engine.node(scope, &id).await {
                    if change.name.is_empty() {
                        change.name = node.name.clone();
                    }
                    change.instead = Some(describe_remote(&node));
                } else if change.name.is_empty() {
                    // Same fallback as the local activity row when the library
                    // is no longer reachable and its index has no name.
                    change.name = id.clone();
                }
                // A drive-relative path in a library lacks the mount's shortcut prefix.
                if scope.collection == engine.account.drive.id {
                    change.path = engine.relative_path_of(scope, &id).await;
                }
            }
        }
        Ok(crate::RecentReply {
            remote,
            local: local.into_iter().map(|(_, row)| row).collect(),
            stuck: stuck.into_iter().map(|(_, row)| row).collect(),
            failed: failed.into_iter().map(|(_, row)| row).collect(),
            refusal: None,
        })
    }
    async fn account_id(&self, label: &str) -> Result<String> {
        let status = self.status.read().await;
        let matched: Vec<_> = status
            .iter()
            .filter(|a| label.is_empty() || a.label == label)
            .collect();
        match matched.as_slice() {
            [one] => Ok(one.account_id.clone()),
            [] if label.is_empty() => bail!("no accounts are configured"),
            [] => bail!("no account is labelled {label:?}"),
            _ => bail!(
                "multiple accounts are configured. Specify the account label as shown in the command help"
            ),
        }
    }
    pub(crate) async fn mount_activity(&self, account: &AccountStatus) -> Option<MountActivity> {
        let engine = self.engines.read().await.get(&account.account_id).cloned();
        let Some(engine) = engine else {
            return (!account.enabled && !account.mounted).then(MountActivity::default);
        };
        // A missing session during startup, remount or drain is unknown.
        let mount = engine.mounted.lock().ok()?.upgrade()?;
        let mut activity = tokio::task::spawn_blocking(move || mount.activity())
            .await
            .ok()??;
        activity.active_jobs = engine.jobs.running() as u64;
        Some(activity)
    }

    pub async fn quiesce_for_restart(&self, lease: Duration) -> crate::QuiesceRestartReply {
        self.quiesce_for_restart_with_token(lease, None).await
    }

    pub async fn quiesce_for_restart_with_token(
        &self,
        lease: Duration,
        token: Option<&str>,
    ) -> crate::QuiesceRestartReply {
        let (_progress, owner_token) = {
            let Ok(mut state) = self.restart_admission.lock() else {
                return crate::QuiesceRestartReply {
                    quiesced: false,
                    refusal: Some("restart admission unavailable".into()),
                    ..Default::default()
                };
            };
            let now = std::time::Instant::now();
            state.prune_expired(now);
            if state.quiescing_in_progress {
                return crate::QuiesceRestartReply {
                    quiesced: false,
                    refusal: Some("another restart check is in progress".into()),
                    ..Default::default()
                };
            }
            let owner_token = match (&state.lease, token) {
                (Some((active, _)), Some(provided)) if active == provided => active.clone(),
                (Some(_), _) => {
                    return crate::QuiesceRestartReply {
                        quiesced: false,
                        refusal: Some("another restart check holds the fence".into()),
                        ..Default::default()
                    };
                }
                (None, Some(_)) => {
                    return crate::QuiesceRestartReply {
                        quiesced: false,
                        refusal: Some("restart fence expired".into()),
                        ..Default::default()
                    };
                }
                (None, None) => uuid::Uuid::new_v4().to_string(),
            };
            if state.control_mutations > 0 {
                return crate::QuiesceRestartReply {
                    quiesced: false,
                    refusal: Some("active control request in progress".into()),
                    ..Default::default()
                };
            }
            if state.mount_transitions > 0 {
                return crate::QuiesceRestartReply {
                    quiesced: false,
                    refusal: Some("account mount transition in progress".into()),
                    ..Default::default()
                };
            }
            state.quiescing_in_progress = true;
            (QuiesceProgressGuard(&self.restart_admission), owner_token)
        };

        let status = self.status.read().await.clone();
        let engines = self.engines.read().await.clone();
        let mut seen = std::collections::HashSet::new();
        type Fence = (Arc<crate::filesystem::Inner>, Arc<crate::jobs::Jobs>);
        let mut fenced: Vec<Fence> = Vec::new();
        let mut mounts = Vec::new();

        let abort = |fenced: &[Fence], mounts: Vec<PathBuf>, reason: &str| {
            if let Ok(mut state) = self.restart_admission.lock() {
                state.lease = None;
            }
            for (inner, jobs) in fenced {
                inner.clear_restart_fence();
                jobs.clear_restart_fence();
            }
            crate::QuiesceRestartReply {
                quiesced: false,
                lease_ms: None,
                lease_token: None,
                mounts,
                refusal: Some(reason.to_owned()),
            }
        };

        for account in &status {
            seen.insert(account.account_id.clone());
            if account.mounted {
                mounts.push(account.mount_path.clone());
            }
            if account.unconfirmed_changes > 0 {
                return abort(&fenced, mounts, "active transfers");
            }
            let Some(engine) = engines.get(&account.account_id).cloned() else {
                if account.enabled || account.mounted {
                    return abort(&fenced, mounts, "account mount transition in progress");
                }
                continue;
            };
            let Some(mount) = engine.mounted.lock().ok().and_then(|m| m.upgrade()) else {
                return abort(&fenced, mounts, "mount session transition in progress");
            };
            if !engine.jobs.try_quiesce_for_restart(lease) {
                return abort(&fenced, mounts, "active background jobs");
            }
            fenced.push((mount.clone(), engine.jobs.clone()));
            let check_mount = mount;
            let ok =
                tokio::task::spawn_blocking(move || check_mount.try_quiesce_for_restart(lease))
                    .await
                    .ok()
                    .flatten();
            if ok != Some(true) {
                return abort(&fenced, mounts, "files or transfers are active");
            }
        }

        if engines.keys().any(|id| !seen.contains(id)) {
            return abort(&fenced, mounts, "account status refresh in progress");
        }

        if let Ok(mut state) = self.restart_admission.lock() {
            state.lease = Some((owner_token.clone(), std::time::Instant::now() + lease));
        }

        crate::QuiesceRestartReply {
            quiesced: true,
            lease_ms: Some(lease.as_millis() as u64),
            lease_token: Some(owner_token),
            mounts,
            refusal: None,
        }
    }

    pub async fn unquiesce_for_restart(&self) {
        let _ = self.unquiesce_for_restart_with_token(None).await;
    }

    pub async fn unquiesce_for_restart_with_token(
        &self,
        token: Option<&str>,
    ) -> crate::QuiesceRestartReply {
        let _progress = {
            let Ok(mut state) = self.restart_admission.lock() else {
                return crate::QuiesceRestartReply {
                    quiesced: true,
                    refusal: Some("restart admission unavailable".into()),
                    ..Default::default()
                };
            };
            let now = std::time::Instant::now();
            state.prune_expired(now);
            if state.quiescing_in_progress {
                return crate::QuiesceRestartReply {
                    quiesced: true,
                    refusal: Some("restart check is in progress".into()),
                    ..Default::default()
                };
            }
            if let Some((ref active, _)) = state.lease
                && token != Some(active.as_str())
            {
                return crate::QuiesceRestartReply {
                    quiesced: true,
                    refusal: Some("restart fence belongs to another client".into()),
                    ..Default::default()
                };
            }
            state.lease = None;
            state.quiescing_in_progress = true;
            QuiesceProgressGuard(&self.restart_admission)
        };
        #[cfg(test)]
        let pause = self
            .unquiesce_pause
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        #[cfg(test)]
        if let Some((entered, release)) = pause {
            let _ = entered.send(());
            let _ = release.await;
        }
        let engines = self.engines.read().await.clone();
        for engine in engines.values() {
            engine.jobs.clear_restart_fence();
            if let Some(mount) = engine.mounted.lock().ok().and_then(|m| m.upgrade()) {
                mount.clear_restart_fence();
            }
        }
        crate::QuiesceRestartReply {
            lease_ms: None,
            lease_token: None,
            quiesced: false,
            mounts: Vec::new(),
            refusal: None,
        }
    }

    /// What every running account is working on right now, by account id.
    ///
    /// Read from the engines rather than from the cached status vector, so a
    /// client polling at its own rate sees its own progress and not a snapshot
    /// the manager happens to have rebuilt.
    pub async fn jobs(&self) -> HashMap<String, Vec<crate::jobs::Job>> {
        self.engines
            .read()
            .await
            .iter()
            .map(|(id, engine)| (id.clone(), engine.jobs.list()))
            .filter(|(_, jobs)| !jobs.is_empty())
            .collect()
    }
    /// Stop one running job, or clear the record of one that ended.
    pub async fn stop_job(&self, label: &str, id: &str) -> Result<crate::jobs::Stopped> {
        Ok(self.engine(label).await?.jobs.stop(id))
    }
    pub async fn engine(&self, label: &str) -> Result<Arc<Engine>> {
        let status = self.status.read().await;
        let matched: Vec<_> = status
            .iter()
            .filter(|a| label.is_empty() || a.label == label)
            .collect();
        let account = match matched.as_slice() {
            [one] => *one,
            [] if label.is_empty() => bail!("no accounts are configured"),
            [] => bail!("no account is labelled {label:?}"),
            _ => bail!(
                "multiple accounts are configured. Specify the account label as shown in the command help"
            ),
        };
        let id = account.account_id.clone();
        let mounted = account.mounted;
        drop(status);
        self.engines.read().await.get(&id).cloned().ok_or_else(|| {
            if mounted {
                anyhow::anyhow!("the account is mounted but its engine is not ready yet")
            } else {
                anyhow::anyhow!("the account is not running; enable it first")
            }
        })
    }

    async fn selected_pin_engine(
        &self,
        selected: &crate::SelectedPinRequest,
    ) -> Result<Arc<Engine>> {
        let engine = self.engine(&selected.label).await?;
        let account = &engine.account;
        anyhow::ensure!(
            !selected.label.is_empty()
                && selected.label == account.label
                && selected.account == account.id
                && selected.provider == engine.provider.provider_id()
                && selected.drive == account.drive.id
                && selected.root == account.root_id
                && selected.mount == account.mount_path
                && !engine.cancel.is_cancelled(),
            "connection changed, select the file or folder again"
        );
        anyhow::ensure!(
            !self.recovery_only,
            "offline actions unavailable during recovery"
        );
        self.check_selected_mount(&engine, &selected.path).await?;
        Ok(engine)
    }

    async fn check_selected_mount(&self, engine: &Engine, path: &str) -> Result<()> {
        self.check_selected_paths(engine, std::iter::once(path))
            .await
    }

    async fn check_selected_paths<'a>(
        &self,
        engine: &Engine,
        paths: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        let account = &engine.account;
        let status = self.status.read().await;
        for path in paths {
            // A newly mounted child may now own this path even when every
            // field of the parent connection is unchanged.
            let target = account.mount_path.join(path);
            let mut matches = status.iter().filter(|row| {
                row.mounted
                    && (row.label == account.label
                        || row.account_id == account.id
                        || (row.mount_path.starts_with(&account.mount_path)
                            && target.starts_with(&row.mount_path)))
            });
            anyhow::ensure!(
                matches
                    .next()
                    .is_some_and(|row| row.recovery_only == self.recovery_only
                        && row.label == account.label
                        && row.account_id == account.id
                        && row.provider == engine.provider.provider_id()
                        && row.drive_id == account.drive.id
                        && row.root_id == account.root_id
                        && row.mount_path == account.mount_path)
                    && matches.next().is_none(),
                "mount changed, select the file or folder again"
            );
        }
        Ok(())
    }

    pub(crate) async fn check_writable_mount(
        &self,
        engine: &Arc<Engine>,
        path: &str,
    ) -> Result<()> {
        let current = self.engine(&engine.account.label).await?;
        anyhow::ensure!(
            !self.recovery_only
                && !engine.cancel.is_cancelled()
                && Arc::ptr_eq(engine, &current)
                && self
                    .writers
                    .read()
                    .await
                    .get(&engine.account.id)
                    .is_some_and(|writer| writer.belongs_to(engine)),
            "writable mount changed"
        );
        self.check_selected_mount(engine, path).await
    }

    pub(crate) async fn apply_selected_pin(
        &self,
        selected: crate::SelectedPinRequest,
        unpin: bool,
    ) -> Result<crate::PinReply> {
        let _mutation = self.begin_control_mutation()?;
        anyhow::ensure!(
            selected
                .path
                .split('/')
                .all(|part| !matches!(part, "" | "." | ".."))
                && !selected.path.contains('\0'),
            "invalid path inside the selected mount"
        );
        let engine = self.selected_pin_engine(&selected).await?;
        let request = crate::PinRequest {
            label: selected.label.clone(),
            path: Some(selected.path.clone()),
            recursive: selected.recursive,
            ..Default::default()
        };
        let writer = self.writers.read().await.get(&engine.account.id).cloned();
        let frontier = writer.as_ref().map(|w| w.access_frontier()).transpose()?;
        let (scope, node) = if let Some(control) = &writer {
            anyhow::ensure!(control.belongs_to(&engine), "mount changed");
            if unpin {
                control.resolve_unpin_path(&engine, &selected.path).await?
            } else {
                control.resolve_pin_path(&engine, &selected.path).await?
            }
        } else {
            engine.resolve_request(&request).await?
        };
        // Path resolution may await the provider. Never transfer an action to
        // a replacement engine, even if it has the same configuration.
        let current = self.selected_pin_engine(&selected).await?;
        let same_mode = match self.writers.read().await.get(&engine.account.id) {
            Some(control) => {
                control.belongs_to(&engine) && frontier == Some(control.access_frontier()?)
            }
            None => writer.is_none(),
        };
        anyhow::ensure!(
            Arc::ptr_eq(&current, &engine) && same_mode && !engine.cancel.is_cancelled(),
            "mount changed"
        );
        if unpin {
            engine.apply_unpin_resolved(scope, node).await
        } else {
            engine.apply_pin_resolved(&request, scope, node).await
        }
    }

    /// Apply pin controls against the namespace visible through the mount.
    /// Writable accounts can retain a natural local name after the provider has
    /// assigned an ID-qualified projection, so their paths must pass through the
    /// same overlay used by FUSE.
    pub async fn apply_pin_request(&self, request: &crate::PinRequest) -> Result<crate::PinReply> {
        let _mutation = self.begin_control_mutation()?;
        let engine = self.engine(&request.label).await?;
        if let Some(path) = request.path.as_deref() {
            let control = { self.writers.read().await.get(&engine.account.id).cloned() };
            if let Some(control) = control {
                anyhow::ensure!(control.belongs_to(&engine), "mount changed");
                return match control.resolve_pin_path(&engine, path).await {
                    Ok((scope, node)) => engine.apply_pin_resolved(request, scope, node).await,
                    Err(error) => Ok(crate::PinReply {
                        refusal: Some(error.to_string()),
                        ..Default::default()
                    }),
                };
            }
        }
        engine.apply_pin_request(request).await
    }

    pub(crate) async fn unpin_recorded(
        &self,
        request: &crate::RecordedPinRequest,
    ) -> Result<crate::PinReply> {
        let _mutation = self.begin_control_mutation()?;
        self.engine(&request.label)
            .await?
            .unpin_recorded(request)
            .await
    }

    pub async fn apply_unpin_request(
        &self,
        request: &crate::PinRequest,
    ) -> Result<crate::PinReply> {
        let _mutation = self.begin_control_mutation()?;
        let engine = self.engine(&request.label).await?;
        if request.item.is_none()
            && let Some(path) = request.path.as_deref()
        {
            let control = { self.writers.read().await.get(&engine.account.id).cloned() };
            if let Some(control) = control {
                return match control.resolve_visible_path(&engine, path).await {
                    Ok((scope, node)) => engine.apply_unpin_resolved(scope, node).await,
                    Err(error) => Ok(crate::PinReply {
                        refusal: Some(error.to_string()),
                        ..Default::default()
                    }),
                };
            }
        }
        engine.apply_unpin_request(request).await
    }

    /// The engine behind a browser selection, if that mount is still the one
    /// the person sees and can reach its provider.
    async fn browser_mount(
        &self,
        request: &crate::browser_url::ItemWebUrlRequest,
    ) -> std::result::Result<Arc<Engine>, crate::browser_url::Refusal> {
        use crate::browser_url::Refusal;
        if self.recovery_only
            || self.status.read().await.iter().any(|row| {
                row.mounted && row.recovery_only && row.account_id == request.selection.account
            })
        {
            return Err(Refusal::RecoveryOnly);
        }
        let selected = async {
            let engine = self.engine(&request.selection.label).await?;
            Self::check_connection(&engine, &request.selection)?;
            self.check_selected_mount(&engine, &request.path).await?;
            anyhow::Ok(engine)
        };
        selected.await.map_err(|_| Refusal::MountChanged)
    }

    async fn browser_item(
        engine: &Arc<Engine>,
        writer: Option<&crate::filesystem::WriteControl>,
        path: &str,
    ) -> std::result::Result<(cirrove_core::Scope, cirrove_core::Node), crate::browser_url::Refusal>
    {
        use crate::browser_url::{Refusal, resolution_refusal};
        if let Some(writer) = writer {
            return writer
                .resolve_remote_path(engine, path)
                .await
                .map_err(|error| resolution_refusal(&error.into()))?
                .ok_or(Refusal::PendingUpload);
        }
        engine
            .resolve_browser_path(path)
            .await
            .map_err(|error| resolution_refusal(&error))
    }

    async fn browser_item_cached(
        engine: &Arc<Engine>,
        writer: Option<&crate::filesystem::WriteControl>,
        path: &str,
    ) -> std::result::Result<(cirrove_core::Scope, cirrove_core::Node), crate::browser_url::Refusal>
    {
        use crate::browser_url::{Refusal, resolution_refusal};
        if let Some(writer) = writer {
            return writer
                .resolve_remote_path_cached(engine, path)
                .await
                .map_err(|error| resolution_refusal(&error.into()))?
                .ok_or(Refusal::PendingUpload);
        }
        engine
            .resolve_cached_browser_path(path)
            .await
            .map_err(|error| resolution_refusal(&error))
    }

    /// Find the provider page of one selected item. Reads metadata only.
    pub(crate) async fn item_web_url(
        &self,
        request: &crate::browser_url::ItemWebUrlRequest,
    ) -> std::result::Result<crate::browser_url::ItemWebUrlReply, crate::browser_url::Refusal> {
        use crate::browser_url::Refusal;
        let engine = self.browser_mount(request).await?;
        let writer = self.writers.read().await.get(&engine.account.id).cloned();
        if writer.as_ref().is_some_and(|w| !w.belongs_to(&engine)) {
            return Err(Refusal::MountChanged);
        }
        if !crate::browser_url::supports_provider(engine.provider.provider_id()) {
            return Err(Refusal::UnsupportedProvider);
        }
        let (scope, node) = Self::browser_item(&engine, writer.as_ref(), &request.path).await?;
        let reply = crate::browser_url::item_url(&engine, &scope, &node).await?;

        // Resolution and the lookup both wait on the network. Re-resolve from
        // local/indexed metadata: a vanished or newly pending path reports its
        // typed refusal (`NotFound`, `PendingUpload`, `Unavailable`), while a
        // mount swap or reassignment to another item reports `MountChanged`.
        let current = self.browser_mount(request).await?;
        let same_mode = match self.writers.read().await.get(&engine.account.id) {
            Some(control) => writer.is_some() && control.belongs_to(&engine),
            None => writer.is_none(),
        };
        if !Arc::ptr_eq(&current, &engine) || !same_mode {
            return Err(Refusal::MountChanged);
        }
        if !request.path.is_empty() {
            let (now, again) =
                Self::browser_item_cached(&engine, writer.as_ref(), &request.path).await?;
            if now != scope || again.id != node.id {
                return Err(Refusal::MountChanged);
            }
        }
        Ok(reply)
    }

    async fn sharing_mount(
        &self,
        selection: &crate::SelectedMountRequest,
        path: &str,
    ) -> std::result::Result<Arc<Engine>, crate::sharing::Refusal> {
        use crate::sharing::Refusal;
        if self.recovery_only
            || self
                .status
                .read()
                .await
                .iter()
                .any(|row| row.mounted && row.recovery_only && row.account_id == selection.account)
        {
            return Err(Refusal::RecoveryOnly);
        }
        let selected = async {
            let engine = self.engine(&selection.label).await?;
            Self::check_connection(&engine, selection)?;
            self.check_selected_mount(&engine, path).await?;
            anyhow::Ok(engine)
        };
        selected.await.map_err(|_| Refusal::MountChanged)
    }

    /// Inspect cloud sharing options for one selected item. Read-only.
    pub(crate) async fn item_sharing(
        &self,
        request: &crate::sharing::ItemSharingRequest,
    ) -> std::result::Result<crate::sharing::ItemSharingReply, crate::sharing::Refusal> {
        use crate::sharing::Refusal;
        let engine = self
            .sharing_mount(&request.selection, &request.path)
            .await?;
        let writer = self.writers.read().await.get(&engine.account.id).cloned();
        if writer.as_ref().is_some_and(|w| !w.belongs_to(&engine)) {
            return Err(Refusal::MountChanged);
        }
        if !crate::sharing::supports_provider(engine.provider.provider_id()) {
            return Err(Refusal::UnsupportedProvider);
        }
        let (scope, node) = Self::browser_item(&engine, writer.as_ref(), &request.path)
            .await
            .map_err(Refusal::from)?;
        let reply = crate::sharing::inquire_sharing(
            &engine,
            &scope,
            &node,
            request.path.is_empty(),
            writer.is_some(),
        )
        .await?;

        let current = self
            .sharing_mount(&request.selection, &request.path)
            .await?;
        let same_mode = match self.writers.read().await.get(&engine.account.id) {
            Some(control) => writer.is_some() && control.belongs_to(&engine),
            None => writer.is_none(),
        };
        if !Arc::ptr_eq(&current, &engine) || !same_mode {
            return Err(Refusal::MountChanged);
        }
        if !request.path.is_empty() {
            let (now, again) = Self::browser_item_cached(&engine, writer.as_ref(), &request.path)
                .await
                .map_err(Refusal::from)?;
            if now != scope || again.id != node.id {
                return Err(Refusal::MountChanged);
            }
        }
        Ok(reply)
    }

    /// Create a confirmed native cloud sharing link on a writable mount.
    pub(crate) async fn create_share_link(
        &self,
        request: &crate::sharing::CreateShareLinkRequest,
        dispatched: &std::sync::atomic::AtomicBool,
    ) -> std::result::Result<crate::sharing::CreateShareLinkReply, crate::sharing::Refusal> {
        use crate::sharing::Refusal;
        let _mutation = self
            .begin_control_mutation()
            .map_err(|_| Refusal::Unavailable)?;
        let engine = self
            .sharing_mount(&request.selection, &request.path)
            .await?;
        let writer = self.writers.read().await.get(&engine.account.id).cloned();
        if writer.as_ref().is_some_and(|w| !w.belongs_to(&engine)) {
            return Err(Refusal::MountChanged);
        }
        let provider = engine.provider.provider_id();
        if !crate::sharing::supports_provider(provider) {
            return Err(Refusal::UnsupportedProvider);
        }
        let Some(writer) =
            writer.filter(|_| engine.account.access == cirrove_auth::AccessMode::ReadWrite)
        else {
            return Err(Refusal::WriteAccessRequired);
        };

        let (scope, node) = Self::browser_item(&engine, Some(&writer), &request.path)
            .await
            .map_err(Refusal::from)?;
        if node.id == engine.account.root_id && scope.collection == engine.account.drive.id {
            return Err(Refusal::InvalidRequest);
        }
        let target_id = crate::sharing::resolved_target_id(provider, &node)?.to_owned();
        if node.kind == cirrove_core::NodeKind::File || node.package {
            let (pending, _) = writer
                .active_or_pending_write(scope.clone(), target_id.clone(), node.id.clone())
                .await
                .map_err(|_| Refusal::Unavailable)?;
            if pending {
                return Err(Refusal::PendingUpload);
            }
        }
        let target_kind = crate::sharing::resolved_target_kind(provider, &node, &target_id);
        if scope.collection != request.confirmation.collection
            || target_id != request.confirmation.item_id
            || target_kind != request.confirmation.kind
            || !crate::sharing::check_local_revision(
                &engine,
                &scope,
                &node,
                &target_id,
                request.confirmation.revision.as_deref(),
            )
            .await
        {
            return Err(Refusal::ItemChanged);
        }

        let mut final_reply = None;
        for attempt in 0..2 {
            dispatched.store(false, std::sync::atomic::Ordering::SeqCst);
            // Phase 1: read-only remote preflight verifying remote identity, tenant,
            // collection, and revision without mutating grants.
            let prepared =
                crate::sharing::prepare_create_share_link(&engine, &scope, request).await?;

            // Immediate pre-POST local fence: zero network awaits between here and
            // Phase 2 `POST`, and all local locks are released before awaiting `POST`.
            let before = self
                .sharing_mount(&request.selection, &request.path)
                .await?;
            if !Arc::ptr_eq(&before, &engine) || engine.cancel.is_cancelled() {
                return Err(Refusal::MountChanged);
            }
            if before.account.access != cirrove_auth::AccessMode::ReadWrite {
                return Err(Refusal::WriteAccessRequired);
            }
            match self.writers.read().await.get(&engine.account.id) {
                None => return Err(Refusal::WriteAccessRequired),
                Some(current_writer)
                    if !current_writer.belongs_to(&engine)
                        || !writer.same_writer(current_writer) =>
                {
                    return Err(Refusal::MountChanged);
                }
                Some(_) => {}
            }

            let (pending_before, frontier_before) = writer
                .active_or_pending_write(scope.clone(), target_id.clone(), node.id.clone())
                .await
                .map_err(|_| Refusal::Unavailable)?;
            if pending_before {
                return Err(Refusal::PendingUpload);
            }
            let (now_scope, again_node) =
                match Self::browser_item_cached(&engine, Some(&writer), &request.path).await {
                    Ok(pair) => pair,
                    Err(crate::browser_url::Refusal::PendingUpload) => {
                        return Err(Refusal::PendingUpload);
                    }
                    Err(crate::browser_url::Refusal::Unavailable) => {
                        return Err(Refusal::Unavailable);
                    }
                    Err(_) => return Err(Refusal::ItemChanged),
                };
            let again_target_id = match crate::sharing::resolved_target_id(provider, &again_node) {
                Ok(id) => id,
                Err(_) => return Err(Refusal::ItemChanged),
            };
            let again_kind =
                crate::sharing::resolved_target_kind(provider, &again_node, again_target_id);
            if now_scope != scope
                || again_target_id != target_id
                || again_kind != request.confirmation.kind
                || !crate::sharing::check_local_revision(
                    &engine,
                    &now_scope,
                    &again_node,
                    &target_id,
                    request.confirmation.revision.as_deref(),
                )
                .await
            {
                return Err(Refusal::ItemChanged);
            }
            let (pending_after, frontier_after) = writer
                .active_or_pending_write(scope.clone(), target_id.clone(), again_node.id.clone())
                .await
                .map_err(|_| Refusal::Unavailable)?;
            if pending_after {
                return Err(Refusal::PendingUpload);
            }
            if frontier_after != frontier_before {
                return Err(Refusal::ItemChanged);
            }
            let current_engine_matches = self
                .engines
                .read()
                .await
                .get(&engine.account.id)
                .is_some_and(|live| Arc::ptr_eq(live, &engine));
            let current_writer_matches = self
                .writers
                .read()
                .await
                .get(&engine.account.id)
                .is_some_and(|live| live.belongs_to(&engine) && writer.same_writer(live));
            if !current_engine_matches || !current_writer_matches || engine.cancel.is_cancelled() {
                return Err(Refusal::MountChanged);
            }

            // Phase 2: execute ONLY the single mutation POST.
            dispatched.store(true, std::sync::atomic::Ordering::SeqCst);
            match crate::sharing::execute_prepared_share_link(&engine, prepared).await {
                Ok(reply) => {
                    final_reply = Some(reply);
                    break;
                }
                Err(Refusal::SignInRequired) if attempt == 0 => {
                    dispatched.store(false, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
        let reply = final_reply.ok_or(Refusal::SignInRequired)?;

        // Re-check mount and cached path identity after Phase 2 POST succeeded.
        // Any divergence here means the remote grant was already created, so we
        // withhold the URL and report `Uncertain`.
        let after = self
            .sharing_mount(&request.selection, &request.path)
            .await
            .map_err(|_| Refusal::Uncertain)?;
        let writer_still_current = self
            .writers
            .read()
            .await
            .get(&engine.account.id)
            .is_some_and(|control| control.belongs_to(&engine) && writer.same_writer(control));
        if !Arc::ptr_eq(&after, &engine) || !writer_still_current {
            return Err(Refusal::Uncertain);
        }
        let (now, again) = Self::browser_item_cached(&engine, Some(&writer), &request.path)
            .await
            .map_err(|_| Refusal::Uncertain)?;
        if now != scope
            || crate::sharing::resolved_target_id(provider, &again).ok() != Some(target_id.as_str())
        {
            return Err(Refusal::Uncertain);
        }
        Ok(reply)
    }

    pub(crate) async fn item_access(
        &self,
        request: &crate::item_access::ItemAccessRequest,
        deadline: tokio::time::Instant,
    ) -> Result<crate::item_access::ItemAccessReply> {
        let engine = self.engine(&request.label).await?;
        anyhow::ensure!(
            engine.account.label == request.label,
            "connection label changed"
        );
        // A label can move to another account between the source and
        // destination. Stop before resolving any path on that connection.
        anyhow::ensure!(
            request
                .expected_engine
                .is_none_or(|id| !id.is_nil() && id == engine.instance)
                && !engine.cancel.is_cancelled(),
            "connection changed during access check"
        );
        if let Some(selected) = &request.selection {
            let account = &engine.account;
            anyhow::ensure!(
                selected.account == account.id
                    && selected.drive == account.drive.id
                    && selected.root == account.root_id
                    && selected.mount.as_os_str() == account.mount_path.as_os_str()
                    && engine.provider.provider_id() == "onedrive",
                "connection changed, select the file or folder again"
            );
        }
        self.check_selected_mount(&engine, &request.path).await?;
        let writer = self.writers.read().await.get(&engine.account.id).cloned();
        let mut selection = if let Some(writer) = writer {
            Some(crate::filesystem::AccessSelection::resolve(writer, &engine, &request.path).await?)
        } else {
            None
        };
        let visible = selection.as_ref().map(|selected| selected.visible.clone());
        let links = selection
            .as_ref()
            .map(|selected| selected.links.clone())
            .unwrap_or_default();
        anyhow::ensure!(
            request.expected_item.is_none()
                || (request.groups && request.expected_engine.is_some()),
            "item comparison requires a group inquiry on the original connection"
        );
        let groups = request.groups.then(|| crate::item_access::GroupInquiry {
            deadline: deadline - std::time::Duration::from_millis(100),
            expected_item: request.expected_item.as_deref(),
        });
        let mut reply = engine
            .inspect_item(&request.path, visible, links, groups)
            .await?;
        if reply.folder_scope.is_some()
            && let Some(selected) = &selection
        {
            reply.failed_creation_permission = selected.failed_creation_permission().await?;
        }
        reply.pending_local_changes = self
            .recheck_access(&engine, &request.path, selection.as_mut())
            .await?;
        if reply.pending_local_changes
            && let Some(file) = reply.target.take()
        {
            // Withhold the checked identity even from clients that predate
            // this flag. The diagnostic can still compare destination roles.
            reply.move_source = Some(crate::item_access::MoveSource {
                path: file.path,
                scope: file.scope,
            });
        }
        reply.inquiry = Some(Box::new(request.clone()));
        Ok(reply)
    }

    /// Revalidate the selection and report any outstanding local changes.
    pub(crate) async fn recheck_access(
        &self,
        engine: &Arc<Engine>,
        path: &str,
        mut selection: Option<&mut crate::filesystem::AccessSelection>,
    ) -> Result<bool> {
        let pending = if let Some(selected) = selection.as_mut() {
            selected.recheck(engine, path).await?;
            selected.pending_item_changes().await?
        } else {
            false
        };
        let current = self.engine(&engine.account.label).await?;
        anyhow::ensure!(
            Arc::ptr_eq(&current, engine) && !engine.cancel.is_cancelled(),
            "connection changed during access check"
        );
        self.check_selected_mount(engine, path).await?;
        let writers = self.writers.read().await;
        anyhow::ensure!(
            match (writers.get(&engine.account.id), selection) {
                (Some(writer), Some(selected)) =>
                    !self.recovery_only && selected.still_current(writer),
                (None, None) => true,
                _ => false,
            },
            "mount mode or local selection changed during access check"
        );
        Ok(pending)
    }

    pub async fn path_states(
        &self,
        label: &str,
        paths: &[String],
    ) -> Result<Vec<crate::PathState>> {
        self.path_states_mode(label, paths, false).await
    }

    pub async fn path_states_mode(
        &self,
        label: &str,
        paths: &[String],
        cached: bool,
    ) -> Result<Vec<crate::PathState>> {
        let engine = self.engine(label).await?;
        self.engine_path_states(&engine, paths, cached).await
    }

    pub(crate) async fn selected_path_states(
        &self,
        selection: &crate::SelectedMountRequest,
        paths: &[String],
        cached: bool,
    ) -> Result<Vec<crate::PathState>> {
        anyhow::ensure!(
            (cached || !self.recovery_only)
                && !paths.is_empty()
                && paths.len() <= crate::PATHS_PER_REQUEST
                && paths.iter().all(|path| path.is_empty()
                    || (!path.contains('\0')
                        && path.split('/').all(|part| !matches!(part, "" | "." | "..")))),
            "invalid path selection"
        );
        let engine = self.engine(&selection.label).await?;
        Self::check_connection(&engine, selection)?;
        self.check_selected_paths(&engine, paths.iter().map(String::as_str))
            .await?;
        let states = self.engine_path_states(&engine, paths, cached).await?;
        // Never look up the data by label a second time. Revalidate only
        // after all reads finish, including changes to nested mounts.
        anyhow::ensure!(
            Arc::ptr_eq(&engine, &self.engine(&selection.label).await?)
                && !engine.cancel.is_cancelled(),
            "connection changed"
        );
        self.check_selected_paths(&engine, paths.iter().map(String::as_str))
            .await?;
        Ok(states)
    }

    async fn engine_path_states(
        &self,
        engine: &Arc<Engine>,
        paths: &[String],
        cached: bool,
    ) -> Result<Vec<crate::PathState>> {
        let control = { self.writers.read().await.get(&engine.account.id).cloned() };
        let Some(control) = control else {
            return if cached {
                engine.cached_path_states(paths).await
            } else {
                engine.path_states(paths).await
            };
        };
        anyhow::ensure!(control.belongs_to(engine), "mount changed");
        let mut resolved = Vec::with_capacity(paths.len());
        for path in paths {
            resolved.push((
                path.clone(),
                control
                    .resolve_visible_path_mode(engine, path, cached)
                    .await
                    .map_err(|error| error.to_string()),
            ));
        }
        engine.path_states_resolved_mode(resolved, cached).await
    }
}
struct Running {
    config: Account,
    write_factory: Option<WriteFactory>,
    engine: Arc<Engine>,
    session: Option<CloudSession>,
    /// Present only for a mount that carries a write grant. Drained before the
    /// kernel session is detached: a worker can still be holding a projection the
    /// kernel is able to reach.
    writers: Option<crate::writable::WriteWorkers>,
    mount_error: Option<String>,
}
impl Running {
    async fn stop(mut self) {
        if let Some(writers) = self.writers.take() {
            self.engine.cancel.cancel();
            if let Err(error) = writers.drain().await {
                tracing::warn!(
                    %error,
                    "local edits could not be sealed; working bytes remain retained"
                );
            }
        }
        self.engine.stop().await;
        if let Some(session) = self.session.take() {
            let result = tokio::task::spawn_blocking(move || session.umount_and_join()).await;
            if !matches!(result, Ok(Ok(()))) {
                tracing::warn!("Cirrove mount shutdown did not finish cleanly");
            }
        }
    }
}
impl Manager {
    pub fn start(
        state: PathBuf,
        cancel: CancellationToken,
    ) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        Self::start_with_providers_mode(
            state,
            cancel,
            ProviderSelection::ConfiguredOwned,
            Some(Arc::new(|account, context| {
                crate::accounts::write_provider_with_context(account, context)
            })),
            false,
        )
    }
    /// Start read-only mounts and local recovery without changing saved grants.
    /// No write factory, writable journal migration or write worker is started.
    /// The selection lasts for the whole Manager run, including account reloads.
    pub fn start_recovery_only(
        state: PathBuf,
        cancel: CancellationToken,
    ) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        Self::start_with_providers_mode(
            state,
            cancel,
            ProviderSelection::ConfiguredOwned,
            None,
            true,
        )
    }
    /// The same account lifecycle is used for production and deterministic providers.
    pub fn start_with_provider(
        state: PathBuf,
        cancel: CancellationToken,
        factory: ProviderFactory,
    ) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        Self::start_with_providers(state, cancel, factory, None)
    }
    /// Without a write factory every mount is read-only, whatever an account's
    /// recorded permission says. That is deliberate: a provider that cannot write
    /// should produce a read-only mount, not a writable one that fails on save.
    pub fn start_with_providers(
        state: PathBuf,
        cancel: CancellationToken,
        factory: ProviderFactory,
        writes: Option<WriteFactory>,
    ) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        Self::start_with_providers_mode(
            state,
            cancel,
            ProviderSelection::Injected(factory),
            writes,
            false,
        )
    }
    fn start_with_providers_mode(
        state: PathBuf,
        cancel: CancellationToken,
        factory: ProviderSelection,
        writes: Option<WriteFactory>,
        recovery_only: bool,
    ) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        let manager = Arc::new(Self {
            recovery_only,
            ..Self::default()
        });
        let worker = manager.clone();
        let task = tokio::spawn(async move {
            worker.run(state, cancel, factory, writes).await;
        });
        (manager, task)
    }
    async fn run(
        self: Arc<Self>,
        state: PathBuf,
        cancel: CancellationToken,
        factory: ProviderSelection,
        writes: Option<WriteFactory>,
    ) {
        let mut running: HashMap<String, Running> = HashMap::new();
        loop {
            if cancel.is_cancelled() {
                break;
            }
            let directory = state.clone();
            let settings = tokio::task::spawn_blocking(move || {
                // Before reading desired state, put back anything a sign-in
                // disabled and never restored. A failure here is not fatal: it
                // only means an account stays disabled, which is the state we
                // already have.
                if let Err(error) = crate::accounts::heal_interrupted_sign_ins(&directory) {
                    tracing::warn!(%error, "could not check for interrupted sign-ins");
                }
                Settings::load(&directory)
            })
            .await;
            match settings {
                Ok(Ok(settings)) => {
                    let desired: HashMap<_, _> = settings
                        .accounts
                        .iter()
                        .filter(|a| a.enabled)
                        .map(|a| (a.id.clone(), a))
                        .collect();
                    let remove: Vec<_> = running
                        .iter()
                        .filter(|(id, r)| {
                            desired.get(*id).is_none_or(|new| {
                                serde_json::to_value(new).ok()
                                    != serde_json::to_value(&r.config).ok()
                            })
                        })
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in remove {
                        if let Some(old) = running.remove(&id) {
                            // Withdrawn before the engine is stopped, not after:
                            // a control request that arrived in between would
                            // otherwise reach an engine whose mount is being
                            // detached.
                            self.engines.write().await.remove(&id);
                            self.writers.write().await.remove(&id);
                            old.stop().await;
                        }
                    }
                    let mut launch_errors = HashMap::new();
                    let mut tick_transitions = Vec::new();
                    for account in settings.accounts.iter().filter(|a| a.enabled) {
                        if cancel.is_cancelled() {
                            break;
                        }
                        if running.contains_key(&account.id) {
                            continue;
                        }
                        let Some(transition) = self.try_begin_mount_transition() else {
                            continue;
                        };
                        tick_transitions.push(transition);
                        match Self::launch(
                            account.clone(),
                            state.clone(),
                            &factory,
                            writes.as_ref(),
                            self.recovery_only,
                        )
                        .await
                        {
                            Ok(active) => {
                                self.engines
                                    .write()
                                    .await
                                    .insert(account.id.clone(), active.engine.clone());
                                if let Some(writers) = &active.writers {
                                    self.writers
                                        .write()
                                        .await
                                        .insert(account.id.clone(), writers.control());
                                }
                                running.insert(account.id.clone(), active);
                            }
                            Err(error) => {
                                // Only typed version refusals justify downgrade advice.
                                // Never pass a provider error or a local path to status.
                                let code = if matches!(
                                    error.downcast_ref::<cirrove_store::StoreError>(),
                                    Some(cirrove_store::StoreError::SchemaVersion)
                                ) {
                                    "newer_metadata_schema"
                                } else if matches!(
                                    error.downcast_ref::<crate::journal::JournalError>(),
                                    Some(crate::journal::JournalError::Schema)
                                ) {
                                    "newer_journal_schema"
                                } else {
                                    "account_start_failed"
                                };
                                launch_errors.insert(account.id.clone(), code.to_string());
                            }
                        }
                    }
                    // Unknown mount state is not an empty mount list. Retain the
                    // session until a successful observation proves it was ejected.
                    let mounts = tokio::fs::read_to_string("/proc/self/mountinfo").await;
                    let previous = self.status.read().await.clone();
                    let mut statuses = vec![];
                    for account in &settings.accounts {
                        let mut status = AccountStatus {
                            activity: None,
                            writable_mount: Some(false),
                            local_recovery: false,
                            recovery_only: self.recovery_only,
                            wastebasket: None,
                            account_id: account.id.clone(),
                            provider: account.registration.provider_id().into(),
                            drive_id: account.drive.id.clone(),
                            root_id: account.root_id.clone(),
                            enabled: account.enabled,
                            label: account.label.clone(),
                            account: account.identity.username.clone(),
                            tenant: account.identity.tenant_id.clone(),
                            drive: account.drive.name.clone(),
                            mount_path: account.mount_path.clone(),
                            mounted: false,
                            state: launch_errors.remove(&account.id).unwrap_or_else(|| {
                                if account.enabled {
                                    "starting"
                                } else {
                                    "disabled"
                                }
                                .into()
                            }),
                            feeds: vec![],
                            directory_freshness: crate::DirectoryFreshness::default(),
                            read_path: None,
                            save_refusal: None,
                            stuck_changes: 0,
                            failed_uploads: 0,
                            unconfirmed_changes: 0,
                            pin_budget: Default::default(),
                            pins: Vec::new(),
                            kept_generation: 0,
                            // Filled when a status is answered, not here: see
                            // the field.
                            jobs: Vec::new(),
                            indexed_feeds: 0,
                            indexed_items: 0,
                        };
                        if let Some(active) = running.get_mut(&account.id) {
                            if active.engine.account.access == cirrove_auth::AccessMode::ReadOnly
                                && let Some(old) = previous.iter().find(|old| {
                                    old.account_id == status.account_id
                                        && old.provider == status.provider
                                        && old.drive_id == status.drive_id
                                        && old.root_id == status.root_id
                                        && old.account == status.account
                                        && old.mount_path == status.mount_path
                                })
                            {
                                // Failure to inspect retained state must not
                                // erase the last known actionable warnings.
                                status.stuck_changes = old.stuck_changes;
                                status.unconfirmed_changes = old.unconfirmed_changes;
                                status.failed_uploads = old.failed_uploads;
                            }
                            match &mounts {
                                Ok(mounts) => {
                                    let source = format!("cirrove:{}", account.id);
                                    // A same-type mount can be stale or belong to
                                    // another account. Only our owned session
                                    // and matching identity count as mounted.
                                    status.mounted = active.session.is_some()
                                        && mount_record_at(mounts, &account.mount_path)
                                            == Some(("fuse.cirrove", source.as_str()));
                                    if status.mounted
                                        && active.mount_error.as_deref()
                                            == Some("mount observation unavailable")
                                    {
                                        active.mount_error = None;
                                    }
                                    if !status.mounted && !cancel.is_cancelled() {
                                        if let Some(transition) = self.try_begin_mount_transition()
                                        {
                                            tick_transitions.push(transition);
                                            // A remount replaces the kernel session, so
                                            // workers bound to the old one are drained
                                            // before it is detached rather than left
                                            // running against a mount nobody can reach.
                                            // The engine is not cancelled: it survives.
                                            // Drop the published control as well: it owns
                                            // the old journal and must not pin its lock
                                            // across the new account write context.
                                            self.writers.write().await.remove(&account.id);
                                            if let Some(writers) = active.writers.take()
                                                && let Err(error) = writers.drain().await
                                            {
                                                tracing::warn!(
                                                    %error,
                                                    "local edits could not be sealed before remount"
                                                );
                                            }
                                            if let Some(session) = active.session.take() {
                                                let _ = tokio::task::spawn_blocking(move || {
                                                    session.umount_and_join()
                                                })
                                                .await;
                                            }
                                            let remounted = async {
                                                let writable = factory
                                                    .prepare_mount_write(
                                                        &active.engine,
                                                        &state,
                                                        active.write_factory.as_ref(),
                                                    )
                                                    .await?;
                                                if writable.is_none() && !self.recovery_only {
                                                    active
                                                        .engine
                                                        .start_ordinary_metadata_readonly();
                                                }
                                                mount_checked(active.engine.clone(), writable).await
                                            }
                                            .await;
                                            match remounted {
                                                Ok((session, workers)) => {
                                                    if let Some(writers) = &workers {
                                                        self.writers.write().await.insert(
                                                            account.id.clone(),
                                                            writers.control(),
                                                        );
                                                    }
                                                    active.session = Some(session);
                                                    active.writers = workers;
                                                    active.mount_error = None;
                                                    status.mounted = true;
                                                }
                                                Err(error) => {
                                                    active.mount_error = Some(mount_error(&error));
                                                }
                                            }
                                        } else {
                                            active.mount_error =
                                                Some("service is preparing to restart".into());
                                        }
                                    }
                                }
                                Err(_) => {
                                    status.mounted = active.session.is_some();
                                    active.mount_error =
                                        Some("mount observation unavailable".into());
                                }
                            }
                            status.writable_mount = Some(
                                status.mounted
                                    && account.enabled
                                    && !self.recovery_only
                                    && active.session.is_some()
                                    && active.mount_error.is_none()
                                    && !active.engine.cancel.is_cancelled()
                                    && active.engine.account.access
                                        == cirrove_auth::AccessMode::ReadWrite
                                    && active.writers.is_some(),
                            );
                            status.local_recovery = account.enabled
                                && !active.engine.cancel.is_cancelled()
                                && (active.engine.account.access
                                    == cirrove_auth::AccessMode::ReadOnly
                                    || active.writers.is_some());
                            status.feeds = active.engine.health().await;
                            status.directory_freshness = active.engine.directory_freshness();
                            status.read_path = active.engine.provider.read_path_counters();
                            // Re-read the registry, not only report it. Pins are
                            // recorded by whatever process the user ran, and a
                            // daemon that only refreshed on its own changes would
                            // keep evicting content that another process had just
                            // been told was pinned. Five seconds is the cost.
                            let _ = active.engine.refresh_reservations().await;
                            status.pins = active.engine.pin_status().await.unwrap_or_default();
                            status.kept_generation = active.engine.kept_generation();
                            status.save_refusal = active.engine.save_refusals.latest();
                            if let Some(writers) = &active.writers {
                                status.stuck_changes = writers.stuck_changes().await;
                                status.unconfirmed_changes = writers.unconfirmed_changes().await;
                                status.failed_uploads = writers.failed_uploads().await;
                            } else if active.engine.account.access
                                == cirrove_auth::AccessMode::ReadOnly
                            {
                                let inspected = async {
                                    self.recovery_control(active.engine.clone())
                                        .await?
                                        .retained_outcome_counts()
                                        .await
                                }
                                .await;
                                match inspected {
                                    Ok((stuck, unconfirmed, failed)) => {
                                        status.stuck_changes = stuck;
                                        status.unconfirmed_changes = unconfirmed;
                                        status.failed_uploads = failed;
                                    }
                                    Err(_) => status.local_recovery = false,
                                }
                            }
                            status.pin_budget =
                                active.engine.pin_budget().await.unwrap_or_default();
                            let db = active.engine.db.clone();
                            if let Ok(Ok((feeds, items))) = tokio::task::spawn_blocking(move || {
                                cirrove_store::Store::open(db)?.counts()
                            })
                            .await
                            {
                                status.indexed_feeds = feeds;
                                status.indexed_items = items;
                            }

                            status.wastebasket = active.engine.wastebasket().await;

                            status.state = account_state(
                                active.mount_error.as_deref(),
                                &status.feeds,
                                (status.mounted
                                    && status.provider == cirrove_onedrive::PROVIDER_ID)
                                    .then_some(status.drive_id.as_str()),
                            );
                        }
                        statuses.push(status);
                    }
                    // Diff before the write, publish after it, so a client that
                    // reacts by calling `status` cannot observe the old vector.
                    // The manager rewrites this every five seconds whether or not
                    // anything moved; `diff` returning nothing is the common case
                    // and is exactly the timer-driven wake this channel exists to
                    // stop forwarding.
                    let changes =
                        crate::events::diff(self.status.read().await.as_slice(), &statuses);
                    *self.status.write().await = statuses;
                    drop(tick_transitions);
                    for change in changes {
                        let _ = self.events.send(change);
                    }
                }
                _ => tracing::warn!(
                    "Cirrove account settings could not be loaded; retaining running accounts"
                ),
            }
            tokio::select! {biased;_=cancel.cancelled()=>break,_=tokio::time::sleep(Duration::from_secs(5))=>()}
        }
        // Same ordering as a single removal: withdrawn before stopped.
        self.engines.write().await.clear();
        self.writers.write().await.clear();
        for (_, active) in running {
            active.stop().await;
        }
        self.status.write().await.clear();
    }
    async fn launch(
        account: Account,
        state: PathBuf,
        factory: &ProviderSelection,
        writes: Option<&WriteFactory>,
        recovery_only: bool,
    ) -> Result<Running> {
        // Resolve the read provider using the original grant/session. Only the
        // in-memory engine policy is restricted; Running.config stays desired.
        let owned = factory.owns_icloud_session(&account.registration, recovery_only);
        let writes = writes.filter(|_| !recovery_only).cloned();
        let (graph, owner, write_factory) = if matches!(factory, ProviderSelection::ConfiguredOwned)
            && matches!(
                account.registration,
                cirrove_auth::AppRegistration::Plugin { .. }
            ) {
            let (provider, owner) = crate::accounts::plugin::provider_with_owner(
                &state,
                &account,
                &cirrove_auth::DesktopVault,
                recovery_only,
            )
            .await?;
            // One supervisor and handshake for all three provider interfaces.
            let writer =
                if account.access == cirrove_auth::AccessMode::ReadWrite && writes.is_some() {
                    let writer: Arc<dyn WriteProvider> = provider.clone();
                    Some(
                        Arc::new(move |_: &Account, _: &WriteContext| Ok(writer.clone()))
                            as WriteFactory,
                    )
                } else {
                    None
                };
            (provider as Arc<dyn ReadProvider>, Some(owner), writer)
        } else if owned {
            let directory = state.join("accounts").join(&account.id);
            crate::private_dir(&directory)?;
            let owner = Arc::new(crate::accounts::account_lock(&directory)?);
            (
                crate::accounts::provider_with_owned_state(&account, &state, owner.clone())?,
                Some(owner),
                writes,
            )
        } else {
            let (graph, write_factory) = factory.mount_providers(&account, &state, writes)?;
            (graph, None, write_factory)
        };
        let mut effective = account.clone();
        if recovery_only {
            effective.access = cirrove_auth::AccessMode::ReadOnly;
        }
        let engine = match owner {
            Some(owner) => Engine::new_with_owner(effective, graph, state.clone(), owner).await?,
            None => Engine::new(effective, graph, state.clone()).await?,
        };
        // The grant selects write mode; ownership and the index must exist
        // before a factory can resolve identities or retain operation state.
        let writable = match factory
            .prepare_mount_write(&engine, &state, write_factory.as_ref())
            .await
        {
            Ok(prepared) => prepared,
            Err(error) => {
                engine.stop().await;
                return Err(error);
            }
        };
        let started = if recovery_only {
            engine.start_recovery_only().await
        } else {
            engine.start().await
        };
        if let Err(error) = started {
            engine.stop().await;
            return Err(error);
        }
        if writable.is_none() && !recovery_only {
            engine.start_ordinary_metadata_readonly();
        }
        let (session, writers, mount_error) = match mount_checked(engine.clone(), writable).await {
            Ok((session, writers)) => (Some(session), writers, None),
            Err(error) => (None, None, Some(mount_error(&error))),
        };
        Ok(Running {
            config: account,
            write_factory,
            engine,
            session,
            writers,
            mount_error,
        })
    }
}
fn mount_error(error: &anyhow::Error) -> String {
    if let Some(error) = error.downcast_ref::<std::io::Error>()
        && error.kind() == std::io::ErrorKind::Unsupported
    {
        return error.to_string();
    }
    "mount unavailable; directory must be empty and unmounted".into()
}
async fn prepare_write(
    engine: &Engine,
    state: &Path,
    writes: Option<&WriteFactory>,
) -> Result<Option<(Arc<dyn WriteProvider>, WriteContext)>> {
    let Some(writes) =
        writes.filter(|_| engine.account.access == cirrove_auth::AccessMode::ReadWrite)
    else {
        return Ok(None);
    };
    let context = WriteContext::open(engine, state).await?;
    let provider = writes(&engine.account, &context)?;
    Ok(Some((provider, context)))
}

async fn mount_checked(
    engine: Arc<Engine>,
    writable: Option<(Arc<dyn WriteProvider>, WriteContext)>,
) -> Result<(CloudSession, Option<crate::writable::WriteWorkers>)> {
    let path = engine.account.mount_path.clone();
    recover_disconnected_mount(&engine.account).await?;
    // CloudFs captures this async runtime, while filesystem checks and the FUSE
    // handshake execute on a blocking worker.
    let Some((provider, context)) = writable else {
        let fs = CloudFs::new(engine)?;
        let session = tokio::task::spawn_blocking(move || {
            validate_mount_directory(&path)?;
            Ok::<_, anyhow::Error>(fs.mount(&path)?)
        })
        .await??;
        return Ok((session, None));
    };
    let journal = context.journal();
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let control = fs
        .write_control()?
        .with_provider(provider.clone())
        .with_checkpoints(context.checkpoints());
    let session = tokio::task::spawn_blocking(move || {
        validate_mount_directory(&path)?;
        Ok::<_, anyhow::Error>(fs.mount(&path)?)
    })
    .await??;
    let workers = crate::writable::WriteWorkers::spawn(
        control,
        journal,
        provider,
        context.checkpoints(),
        &engine.cancel,
    );
    Ok((session, Some(workers)))
}

/// An account's owner lock is held by Engine before this is called. A crashed
/// FUSE session can remain mounted with ENOTCONN after its process has exited.
/// Detach only that exact account's disconnected mount; never a live/foreign one.
async fn recover_disconnected_mount(account: &Account) -> Result<()> {
    let mounts = tokio::fs::read("/proc/self/mountinfo").await?;
    let Some((kind, source)) = mount_record_at_bytes(&mounts, &account.mount_path)? else {
        return Ok(());
    };
    if kind != "fuse.cirrove" || source != format!("cirrove:{}", account.id) {
        bail!("mount path belongs to another filesystem or account");
    }
    let path = account.mount_path.clone();
    let disconnected = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || {
            std::fs::symlink_metadata(path)
                .is_err_and(|error| error.raw_os_error() == Some(libc::ENOTCONN))
        }),
    )
    .await??;
    if !disconnected {
        bail!("existing Cirrove mount is live or cannot be verified as disconnected");
    }
    let mut command = tokio::process::Command::new("fusermount3");
    command
        .args(["-u", "-z", "--"])
        .arg(&account.mount_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(5), command.status()).await??;
    if !status.success() {
        bail!("could not detach disconnected Cirrove mount");
    }
    tracing::info!("recovered disconnected Cirrove mount");
    Ok(())
}
pub fn validate_mount_directory(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        bail!("mount path must be absolute and normalized");
    }
    let mounts = std::fs::read("/proc/self/mountinfo")?;
    // Reject mounts at or below this path, including other cloud clients. No
    // filesystem probes into a potentially stalled foreign FUSE filesystem.
    if mount_at_bytes(&mounts, path)?.is_some() {
        bail!("mount path is already mounted");
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if current != path
            && mount_at_bytes(&mounts, &current)?.is_some_and(|kind| kind.starts_with("fuse"))
        {
            bail!("mount path cannot be inside another FUSE mount");
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {
                bail!("mount path must use real directories")
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&current)?,
            Err(e) => return Err(e.into()),
        }
    }
    if std::fs::read_dir(path)?.next().is_some() {
        bail!("mount directory must be empty");
    }
    Ok(())
}
fn mount_at_bytes(mounts: &[u8], path: &Path) -> Result<Option<String>> {
    Ok(mount_record_at_bytes(mounts, path)?.map(|(kind, _)| kind))
}
fn mount_record_at_bytes(mounts: &[u8], path: &Path) -> Result<Option<(String, String)>> {
    for line in mounts.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let (target, fs_type, fs_source) = crate::accounts::parse_mountinfo_line(line)?;
        if target == path {
            return Ok(Some((
                String::from_utf8_lossy(fs_type).into_owned(),
                String::from_utf8_lossy(fs_source).into_owned(),
            )));
        }
    }
    Ok(None)
}
#[cfg(test)]
fn mount_at<'a>(mounts: &'a str, path: &Path) -> Option<&'a str> {
    mount_record_at(mounts, path).map(|(kind, _)| kind)
}
fn mount_record_at<'a>(mounts: &'a str, path: &Path) -> Option<(&'a str, &'a str)> {
    mounts.as_bytes().split(|&b| b == b'\n').find_map(|line| {
        if line.is_empty() {
            return None;
        }
        let (target, fs_type, fs_source) = crate::accounts::parse_mountinfo_line(line).ok()?;
        if target != path {
            return None;
        }
        Some((
            std::str::from_utf8(fs_type).ok()?,
            std::str::from_utf8(fs_source).ok()?,
        ))
    })
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::engine::FeedHealth;

    #[tokio::test]
    async fn ambiguous_account_does_not_prescribe_an_invalid_label_flag() {
        let manager = Manager::default();
        for label in ["first", "second"] {
            manager.status.write().await.push(AccountStatus {
                label: label.into(),
                ..Default::default()
            });
        }
        let Err(error) = manager.engine("").await else {
            panic!("selected an ambiguous account")
        };
        assert!(error.to_string().contains("label"));
        assert!(!error.to_string().contains("with --label"));
    }

    #[test]
    fn owned_poll_selection_limits_writeback_to_normal_configured_icloud() {
        use cirrove_auth::AppRegistration;
        let configured = ProviderSelection::ConfiguredOwned;
        let injected = ProviderSelection::Injected(Arc::new(|_| {
            anyhow::bail!("must not construct a provider")
        }));
        assert!(configured.owns_icloud_session(&AppRegistration::ICloud, false));
        for selection in [&configured, &injected] {
            assert!(!selection.owns_icloud_session(&AppRegistration::ICloud, true));
            assert!(!selection.owns_icloud_session(
                &AppRegistration::Google {
                    client_id: "synthetic".into()
                },
                false
            ));
            assert!(!selection.owns_icloud_session(
                &AppRegistration::Microsoft {
                    client_id: "synthetic".into(),
                    authority: "common".into()
                },
                false
            ));
        }
        assert!(!injected.owns_icloud_session(&AppRegistration::ICloud, false));
    }

    fn test_account(mount_path: PathBuf) -> Account {
        Account {
            id: "pin-fixture".into(),
            label: "fixture".into(),
            registration: cirrove_auth::AppRegistration::Microsoft {
                client_id: uuid::Uuid::new_v4().to_string(),
                authority: "common".into(),
            },
            identity: cirrove_auth::Identity {
                tenant_id: String::new(),
                subject: "synthetic".into(),
                username: "test@example.invalid".into(),
                graph_user_id: "synthetic".into(),
                display_name: "Fixture".into(),
            },
            credential_id: uuid::Uuid::new_v4().to_string(),
            access: cirrove_auth::AccessMode::ReadWrite,
            drive: cirrove_core::CollectionInfo {
                id: "fixture".into(),
                name: "Fixture".into(),
                drive_type: "business".into(),
                web_url: "https://example.invalid".into(),
            },
            root_id: "root".into(),
            mount_path,
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 64 * 1024 * 1024,
        }
    }

    #[tokio::test]
    async fn personal_copy_preview_checks_the_parent_without_sharepoint_masks() -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let temp = tempfile::tempdir()?;
        let mut account = test_account(temp.path().join("mount"));
        account.drive.drive_type = "personal".into();
        account.enabled = true;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let provider = cirrove_onedrive::OneDrive::synthetic_loopback(
            account.id.clone(),
            &format!("http://{}/v1.0/", listener.local_addr()?),
        )?;
        let engine = Engine::new(account.clone(), Arc::new(provider), temp.path().into()).await?;
        let mut journal =
            crate::journal::UploadJournal::open(&temp.path().join("journal"), &account.id, 4096)?;
        journal.enqueue(
            engine.scope("fixture"),
            cirrove_core::upload::UploadIntent::Create {
                parent: "root".into(),
                name: "report.txt".into(),
            },
            &b"edited"[..],
        )?;
        let row = journal.claim_next()?.expect("queued");
        journal.stop_attempt(
            row.id,
            row.attempt.expect("attempt"),
            crate::journal::UploadState::Failed,
        )?;
        let journal = Arc::new(std::sync::Mutex::new(journal));
        let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
        let manager = Manager::with_test_mount(engine, Some(fs.write_control()?)).await;
        let server = tokio::spawn(async move {
            for (status, body) in [
                (200, r#"{"id":"root","name":"Root","folder":{}}"#),
                (
                    200,
                    r#"{"id":"root","name":"File","file":{},"size":1,"eTag":"old"}"#,
                ),
                (404, "{}"),
                (403, "{}"),
            ] {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut bytes = [0u8; 4096];
                let n = client.read(&mut bytes).await.unwrap();
                assert!(bytes[..n].starts_with(b"GET /v1.0/drives/fixture/items/root "));
                let response = format!(
                    "HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                client.write_all(response.as_bytes()).await.unwrap();
            }
        });
        for expected in [1, 0, 0, 0] {
            let check = manager.check_keep_both(&account.label, None).await?;
            assert_eq!(
                (check.considered, check.passed, check.add_unknown),
                (1, expected, 0)
            );
            journal.lock().unwrap().local_export_source(row.id)?;
        }
        server.await?;
        Ok(())
    }

    #[tokio::test]
    async fn pin_after_a_confirmed_move_fetches_the_current_remote_revision() {
        use cirrove_core::{
            ChangePage, Cursor, DirectoryPage, MetadataProvider, Node, NodeKind, ProviderError,
            Scope,
        };
        use std::sync::{
            Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };

        struct MovedItem {
            current: Node,
            lookups: AtomicUsize,
            offline: AtomicBool,
        }
        #[async_trait::async_trait]
        impl MetadataProvider for MovedItem {
            fn provider_id(&self) -> &'static str {
                "onedrive"
            }
            async fn changes(
                &self,
                _: &Scope,
                _: Option<&Cursor>,
                _: &CancellationToken,
            ) -> std::result::Result<ChangePage, ProviderError> {
                Err(ProviderError::Unavailable)
            }
        }
        #[async_trait::async_trait]
        impl ReadProvider for MovedItem {
            async fn node(
                &self,
                _: &Scope,
                id: &str,
                _: &CancellationToken,
            ) -> std::result::Result<Node, ProviderError> {
                self.lookups.fetch_add(1, Ordering::SeqCst);
                assert_eq!(id, self.current.id);
                if self.offline.load(Ordering::SeqCst) {
                    return Err(ProviderError::Unavailable);
                }
                Ok(self.current.clone())
            }
            async fn children(
                &self,
                _: &Scope,
                _: &str,
                _: Option<&Cursor>,
                _: &CancellationToken,
            ) -> std::result::Result<DirectoryPage, ProviderError> {
                Err(ProviderError::Unavailable)
            }
            async fn read_range(
                &self,
                _: &Scope,
                node: &Node,
                offset: u64,
                length: u32,
                _: &CancellationToken,
            ) -> std::result::Result<Vec<u8>, ProviderError> {
                if self.offline.load(Ordering::SeqCst) {
                    return Err(ProviderError::Unavailable);
                }
                if node != &self.current {
                    return Err(ProviderError::VersionChanged);
                }
                let end = (offset + u64::from(length)).min(node.size);
                Ok(b"latest"[offset as usize..end as usize].to_vec())
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let account = test_account(temp.path().join("mount"));
        let current = Node {
            id: "same-item".into(),
            parent_id: Some("nested".into()),
            name: "Renamed.bin".into(),
            kind: NodeKind::File,
            size: 6,
            modified_unix: 2,
            etag: Some("new-revision".into()),
            content_version: None,
            target: None,
            package: false,
        };
        let provider = Arc::new(MovedItem {
            current: current.clone(),
            lookups: AtomicUsize::new(0),
            offline: AtomicBool::new(false),
        });
        let engine = Engine::new(account.clone(), provider.clone(), temp.path().join("state"))
            .await
            .unwrap();
        let scope = engine.scope(&account.drive.id);
        let root = Node {
            id: "root".into(),
            name: "Fixture".into(),
            parent_id: None,
            kind: NodeKind::Folder,
            size: 0,
            etag: None,
            ..current.clone()
        };
        let nested = Node {
            id: "nested".into(),
            parent_id: Some("root".into()),
            name: "Nested".into(),
            ..root.clone()
        };
        let stale = Node {
            parent_id: Some("root".into()),
            name: "Large file.bin".into(),
            size: 3,
            etag: Some("old-revision".into()),
            ..current.clone()
        };
        {
            let mut store = cirrove_store::Store::open(&engine.db).unwrap();
            store.observe_node(&scope, &root).unwrap();
            store
                .observe_directory(&scope, "root", &[nested, stale])
                .unwrap();
            store.observe_directory(&scope, "nested", &[]).unwrap();
        }
        let mut journal =
            crate::journal::UploadJournal::open(&temp.path().join("journal"), &account.id, 4096)
                .unwrap();
        journal
            .create_working(scope, current, false, &b"latest"[..])
            .unwrap();
        let fs = CloudFs::new_experimental_writable(engine.clone(), Arc::new(Mutex::new(journal)))
            .await
            .unwrap();
        let manager = Arc::new(Manager::default());
        manager.status.write().await.push(AccountStatus {
            account_id: account.id.clone(),
            label: account.label.clone(),
            mounted: true,
            provider: "onedrive".into(),
            drive_id: account.drive.id.clone(),
            root_id: account.root_id.clone(),
            mount_path: account.mount_path.clone(),
            ..Default::default()
        });
        manager
            .engines
            .write()
            .await
            .insert(account.id.clone(), engine.clone());
        manager
            .writers
            .write()
            .await
            .insert(account.id.clone(), fs.write_control().unwrap());
        let request = crate::PinRequest {
            label: account.label,
            item: None,
            path: Some("Nested/Renamed.bin".into()),
            recursive: false,
            bytes: None,
        };

        let service = Some(manager.clone());
        let selected = serde_json::json!({
            "account":account.id, "label":request.label, "provider":"onedrive",
            "drive":account.drive.id, "root":account.root_id, "mount":account.mount_path,
            "path":request.path, "recursive":false
        });
        // The label alone still refers to a valid engine. A mismatched
        // selection must stop before resolving a path or reserving space.
        for (field, stale) in [
            ("account", "old-id"),
            ("provider", "other"),
            ("label", ""),
            ("drive", "another"),
            ("root", "another"),
            ("mount", "/previous"),
            ("path", "../other"),
            ("path", "/outside"),
        ] {
            let mut changed = selected.clone();
            changed[field] = stale.into();
            let reply = crate::handle_control("pin-selected", &changed.to_string(), &service)
                .await
                .unwrap();
            assert!(!reply.accepted && reply.refusal.is_some());
            assert!(engine.pin_status().await.unwrap().is_empty());
            assert_eq!(provider.lookups.load(Ordering::SeqCst), 0);
        }

        // Pin the latest selected remote version, then re-pin those same kept
        // bytes offline without making a gratuitous metadata request.
        for offline in [false, true] {
            provider.offline.store(offline, Ordering::SeqCst);
            let reply = if offline {
                manager.apply_pin_request(&request).await.unwrap()
            } else {
                crate::handle_control("pin-selected", &selected.to_string(), &service)
                    .await
                    .unwrap()
            };
            assert!(reply.accepted, "{:?}", reply.refusal);
            let id = reply.job.unwrap();
            tokio::time::timeout(Duration::from_secs(3), async {
                while let Some(job) = engine.jobs.list().into_iter().find(|job| job.id == id) {
                    assert_eq!(job.state, crate::jobs::JobState::Running, "{:?}", job.issue);
                    assert_eq!(job.name, "Nested/Renamed.bin");
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            let pins = engine.pin_status().await.unwrap();
            assert_eq!(pins.len(), 1);
            assert_eq!(pins[0].path.as_deref(), Some("Nested/Renamed.bin"));
            assert_eq!(pins[0].blocks, 1);
            assert_eq!(pins[0].resident, reply.reserved);
            assert_eq!(provider.lookups.load(Ordering::SeqCst), 1);
        }
        // A badge for the wrong connection can also reverse the offered
        // offline action. Exercise the wire request with the engine offline.
        let socket = temp.path().join("run/control.sock");
        let stop = CancellationToken::new();
        let server = tokio::spawn(crate::serve_managed(
            temp.path().join("control.db"),
            socket.clone(),
            stop.clone(),
            service.clone(),
        ));
        tokio::time::timeout(Duration::from_secs(3), async {
            while !socket.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let mut identity = selected.clone();
        identity.as_object_mut().unwrap().remove("recursive");
        identity.as_object_mut().unwrap().remove("path");
        let lookup = serde_json::json!({"selection":identity, "paths":[request.path]});
        let ask = |body: serde_json::Value| {
            crate::request::<_, crate::PathsReply>(
                &socket,
                "paths-selected",
                Some(body),
                "offline badges",
            )
        };
        let current = ask(lookup.clone()).await.unwrap();
        assert!(current.refusal.is_none());
        assert_eq!(current.states.len(), 1);
        assert_eq!(current.states[0].pinned.as_deref(), Some("direct"));
        let cached = |body: serde_json::Value| {
            crate::request::<_, crate::PathsReply>(
                &socket,
                "paths-cached-selected",
                Some(body),
                "cached badges",
            )
        };
        let local = cached(lookup.clone()).await.unwrap();
        assert!(local.refusal.is_none());
        assert_eq!(local.states.len(), 1);
        assert_eq!(local.states[0].pinned.as_deref(), Some("direct"));
        for bad in ["../other", "/outside", "Nested//file", "foo/./x", "x\0"] {
            let mut stale = lookup.clone();
            stale["paths"] = serde_json::json!([request.path, bad]);
            let local = cached(stale.clone()).await.unwrap();
            assert!(local.refusal.is_some() && local.states.is_empty());
            let reply = ask(stale).await.unwrap();
            assert!(reply.refusal.is_some() && reply.states.is_empty());
        }
        for field in ["account", "provider", "label", "drive", "root", "mount"] {
            let mut stale = lookup.clone();
            stale["selection"][field] = "changed".into();
            let local = cached(stale.clone()).await.unwrap();
            assert!(local.refusal.is_some() && local.states.is_empty());
            let reply = ask(stale).await.unwrap();
            assert!(
                reply.refusal.is_some() && reply.states.is_empty(),
                "{field}"
            );
            let mut changed = selected.clone();
            changed[field] = "changed".into();
            let reply = crate::handle_control("unpin-selected", &changed.to_string(), &service)
                .await
                .unwrap();
            assert!(!reply.accepted && reply.refusal.is_some());
            assert_eq!(engine.pin_status().await.unwrap().len(), 1);
        }
        // Keep the engine alive while withdrawing the mount. Neither action
        // may act on a selection that no longer describes the visible mount.
        for change in [
            "unmounted",
            "recovery",
            "root",
            "path",
            "child",
            "duplicate",
        ] {
            let original = manager.status.read().await[0].clone();
            {
                let mut status = manager.status.write().await;
                match change {
                    "unmounted" => status[0].mounted = false,
                    "recovery" => status[0].recovery_only = true,
                    "root" => status[0].root_id = "other".into(),
                    "path" => status[0].mount_path = temp.path().join("new"),
                    _ => {
                        let mut other = original.clone();
                        other.label = "second".into();
                        other.mount_path = original.mount_path.join("Nested");
                        if change == "child" {
                            other.account_id = "second-id".into();
                        } else {
                            other.mount_path = temp.path().join("other");
                        }
                        status.push(other);
                    }
                }
            }
            let reply = ask(lookup.clone()).await.unwrap();
            assert!(
                reply.refusal.is_some() && reply.states.is_empty(),
                "{change}"
            );
            for verb in ["pin-selected", "unpin-selected"] {
                let reply = crate::handle_control(verb, &selected.to_string(), &service)
                    .await
                    .unwrap();
                assert!(
                    !reply.accepted && reply.refusal.is_some(),
                    "{verb} accepted {change}"
                );
            }
            *manager.status.write().await = vec![original];
        }
        stop.cancel();
        server.await.unwrap().unwrap();
        let reply = crate::handle_control("unpin-selected", &selected.to_string(), &service)
            .await
            .unwrap();
        assert!(reply.accepted && reply.refusal.is_none());
        assert!(engine.pin_status().await.unwrap().is_empty());
        assert_eq!(provider.lookups.load(Ordering::SeqCst), 1);
    }

    fn feed(state: &str) -> FeedHealth {
        FeedHealth {
            collection: format!("collection-{state}"),
            state: state.into(),
            last_success: None,
            retry_at: None,
            message: None,
            notifications: Default::default(),
        }
    }

    #[test]
    fn unavailable_linked_feed_keeps_the_primary_drive_distinct() {
        let primary = Some("collection-ready");
        let feeds = [feed("unavailable"), feed("ready")];
        assert_eq!(
            account_state(None, &feeds, primary),
            "linked_updates_unavailable"
        );
        assert_eq!(
            account_state(Some("mount failed"), &feeds, primary),
            "mount failed"
        );
        for other in [None, Some("collection-unavailable"), Some("absent")] {
            assert_eq!(account_state(None, &feeds, other), "updating_or_offline");
        }
        for state in ["offline", "throttled", "indexing", "sign_in_required"] {
            let mixed = [feed("ready"), feed("unavailable"), feed(state)];
            let expected = if state == "sign_in_required" {
                state
            } else {
                "updating_or_offline"
            };
            assert_eq!(account_state(None, &mixed, primary), expected);
        }
        assert_eq!(account_state(None, &[feed("ready")], primary), "ready");
    }

    /// The state a user can act on must not be hidden by a noisier one.
    ///
    /// An account with two collections is ordinary -- a personal drive and a
    /// SharePoint library -- and they fail independently. If the healthy-looking
    /// summary wins, a lapsed grant on one of them shows as "updating or
    /// offline" and the user waits for something that will never happen. This
    /// ordering is the whole of that, and it is the kind of rule that regresses
    /// silently because every state involved is individually plausible.
    #[test]
    fn a_feed_needing_sign_in_is_not_hidden_by_one_that_is_merely_offline() {
        assert_eq!(
            account_state(None, &[feed("offline"), feed("sign_in_required")], None),
            "sign_in_required"
        );
        assert_eq!(
            account_state(None, &[feed("sign_in_required"), feed("ready")], None),
            "sign_in_required",
            "a healthy second collection must not vouch for the one that is not"
        );
        assert_eq!(
            account_state(None, &[feed("ready"), feed("throttled")], None),
            "updating_or_offline"
        );
        assert_eq!(
            account_state(None, &[feed("ready"), feed("ready")], None),
            "ready"
        );
    }

    /// No feeds is not the same as healthy feeds, and a mount that is not there
    /// is not a connection problem.
    #[test]
    fn a_mount_error_outranks_the_feeds_and_no_feeds_is_starting() {
        assert_eq!(account_state(None, &[], None), "starting");
        assert_eq!(
            account_state(Some("mount point is not empty"), &[feed("ready")], None),
            "mount point is not empty",
            "a mount that could not be made must say so rather than report the feeds behind it"
        );
        assert_eq!(
            account_state(
                Some("mount point is not empty"),
                &[feed("sign_in_required")],
                None
            ),
            "mount point is not empty"
        );
    }
    #[test]
    fn recognizes_foreign_mounts_and_escaped_paths() {
        let data = "1 0 0:1 / /tmp/Cloud\\040drive rw - fuse.cirrove cirrove:x rw\n2 0 0:2 / /tmp/foreign rw - fuse.rclone rclone rw";
        assert_eq!(
            mount_at(data, Path::new("/tmp/Cloud drive")),
            Some("fuse.cirrove")
        );
        assert_eq!(
            mount_at(data, Path::new("/tmp/foreign")),
            Some("fuse.rclone")
        );
        assert_eq!(mount_at(data, Path::new("/tmp/missing")), None);
    }
    #[test]
    fn remount_refuses_new_local_files_and_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("mount");
        validate_mount_directory(&path).unwrap();
        std::fs::write(path.join("local.txt"), "preserve").unwrap();
        assert!(validate_mount_directory(&path).is_err());
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(validate_mount_directory(&alias).is_err());
        assert_eq!(
            std::fs::read_to_string(path.join("local.txt")).unwrap(),
            "preserve"
        );
    }
    #[test]
    fn mount_record_at_detects_empty_source_mounts() {
        let mounts = "45 25 0:50 / /home/alice/Cloud/ForeignTmpfs rw,relatime - tmpfs  rw\n";
        assert_eq!(
            mount_record_at(mounts, Path::new("/home/alice/Cloud/ForeignTmpfs")),
            Some(("tmpfs", ""))
        );
        assert_eq!(
            mount_record_at_bytes(
                mounts.as_bytes(),
                Path::new("/home/alice/Cloud/ForeignTmpfs")
            )
            .unwrap(),
            Some(("tmpfs".into(), String::new()))
        );
        assert!(
            mount_record_at_bytes(
                b"malformed line\n",
                Path::new("/home/alice/Cloud/ForeignTmpfs")
            )
            .is_err(),
            "malformed mountinfo lines must fail closed instead of pretending nothing is mounted"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod copy_names {
    use super::conflicted_copy_name;

    #[test]
    fn the_suffix_goes_before_the_extension() {
        let name = conflicted_copy_name("Report.docx");
        assert!(name.starts_with("Report (conflicted copy "), "{name}");
        assert!(
            name.ends_with(".docx"),
            "a rescued save still opens with the program it belongs to: {name}"
        );
    }

    #[test]
    fn a_name_with_no_extension_keeps_its_shape() {
        let name = conflicted_copy_name("Notes");
        assert!(name.starts_with("Notes (conflicted copy "), "{name}");
        assert!(!name.contains('.'), "nothing invented an extension: {name}");
    }

    #[test]
    fn a_dotfile_is_all_extension_and_keeps_its_whole_name() {
        // ".bashrc" has no stem. Splitting on the last dot would rescue it as
        // " (conflicted copy ...).bashrc", which is a different file entirely.
        let name = conflicted_copy_name(".bashrc");
        assert!(name.starts_with(".bashrc (conflicted copy "), "{name}");
    }

    #[test]
    fn several_dots_split_only_at_the_last_one() {
        let name = conflicted_copy_name("archive.tar.gz");
        assert!(name.starts_with("archive.tar (conflicted copy "), "{name}");
        assert!(name.ends_with(".gz"), "{name}");
    }

    #[test]
    fn the_date_is_a_real_one() {
        let name = conflicted_copy_name("x.txt");
        let stamp = name
            .rsplit_once(" (conflicted copy ")
            .and_then(|(_, rest)| rest.split(')').next())
            .unwrap()
            .to_owned();
        let parts: Vec<&str> = stamp.split('-').collect();
        assert_eq!(parts.len(), 3, "{stamp}");
        let (year, month, day): (i64, u32, u32) = (
            parts[0].parse().unwrap(),
            parts[1].parse().unwrap(),
            parts[2].parse().unwrap(),
        );
        // Written without a date library, so the arithmetic is worth asserting
        // rather than trusting: a leap year off by one would name the copy
        // after the wrong day for the rest of the year.
        assert!((2026..2100).contains(&year), "{stamp}");
        assert!((1..=12).contains(&month), "{stamp}");
        assert!((1..=31).contains(&day), "{stamp}");
    }
}

#[cfg(test)]
mod write_budget;

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod native_trash_readonly_tests;
#[cfg(test)]
mod retained_status_tests;

#[cfg(test)]
mod recovery_only_tests;
