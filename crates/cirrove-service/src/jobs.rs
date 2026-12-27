//! Work a person asked for that outlives the answer to their request.
//!
//! Every other control verb is a question the daemon can answer inside one
//! exchange, and the client half gives up after three seconds. Keeping a folder
//! offline is not one of those: it fetches every file beneath the folder, which
//! is minutes on anything real. It ran inside the request anyway, so a person
//! who kept a folder offline was told `Cirrove pin timed out` while the daemon
//! went on doing exactly what they had asked -- no way to see how far it had
//! got, no way to stop it, and a final answer that was simply wrong.
//!
//! So the request answers with a job, and this is the register a job lives in
//! while it runs: a level to read it from, and a token to stop it with.
//!
//! What is deliberately *not* in here is ordinary reading. A mount stages cache
//! on every read, so a list of transfers that included those would be a list of
//! everything -- the same reason [`mod@crate::recent`] refuses files a user merely
//! opened -- and the application doing the reading draws its own progress bar.
//! This register holds work a person asked for by name.
mod native_abandon;
mod native_trash;
use cirrove_core::CancellationToken;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// How many jobs that ended badly stay visible, and for how long.
///
/// A job that finished is not kept: what it did is on the "kept offline" list,
/// which is a better receipt than a spent progress bar. One that was stopped or
/// failed leaves nothing behind, so it is retained until someone has plausibly
/// seen it -- otherwise a fetch that died on a broken connection would show as a
/// progress bar that simply vanished.
const RETAINED: usize = 4;
const RETAIN_FOR: Duration = Duration::from_secs(600);

/// What kind of work this is.
///
/// `Unknown` for the usual forward-compatibility reason: a newer daemon may run
/// a kind this client has never heard of, and the right answer to one is to keep
/// rendering the rest rather than to fail the whole reply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    /// Fetching everything a pin covers, so it is really on this computer.
    #[default]
    KeepOffline,
    /// Export one immutable saved generation without any cloud request.
    ExportLocal,
    /// Capture, upload and verify an explicitly imported native document.
    ImportNativePackage,
    /// Observe explicit native-document replacement.
    ReplaceNativePackage,
    /// Observe an explicitly requested, recoverable native-document removal.
    TrashNativeDocument,
    /// Resolve only a proven pre-handoff replacement; retain all recovery data.
    AbandonNativeStage,
    #[serde(other)]
    Unknown,
}

/// Where the job has got to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    #[default]
    Running,
    /// Asked to stop. It ends at the next file boundary rather than instantly:
    /// a half-written block is worse than a second of waiting.
    Stopping,
    /// Stopped because someone asked it to.
    Stopped,
    /// Gave up, for the reason in `issue`.
    Failed,
    /// A recovery export published its verified destination.
    Succeeded,
    #[serde(other)]
    Unknown,
}

/// One piece of long work, as a client sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    #[serde(default)]
    pub kind: JobKind,
    /// What is being kept, as a mount-relative path. The provider item id is
    /// what the daemon acts on and is never what a person reads.
    pub name: String,
    #[serde(default)]
    pub files_total: u64,
    #[serde(default)]
    pub files_done: u64,
    #[serde(default)]
    pub bytes_total: u64,
    #[serde(default)]
    pub bytes_done: u64,
    /// Unix seconds. A client shows elapsed time from it and nothing else; a
    /// remaining-time estimate from a cloud transfer is a guess dressed as a
    /// fact.
    #[serde(default)]
    pub started_at: u64,
    #[serde(default)]
    pub state: JobState,
    #[serde(default)]
    pub issue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<crate::journal::LocalExportReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_export: Option<crate::journal::WorkingExportReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_import: Option<NativeImportProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_replace: Option<NativeReplaceProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_trash: Option<NativeTrashProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_abandon: Option<NativeAbandonProgress>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAbandonProgress {
    pub account_id: String,
    pub operation: uuid::Uuid,
    pub receipt: Option<crate::native_abandon::NativeAbandonReceipt>,
}

/// Exact durable operation retained after an observer stops or fails.
/// Proof flags describe recorded receipts/publication, never current cloud state
/// after an external restore or other later change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTrashProgress {
    pub account_id: String,
    pub operation: uuid::Uuid,
    pub removal_receipt_recorded: bool,
    pub metadata_absence_recorded: bool,
}

/// A durable queued operation; remote is present only after verified completion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeImportProgress {
    pub operation: uuid::Uuid,
    pub remote: Option<cirrove_core::Node>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
/// Exact recorded handoff identities. Recovery is historical receipt evidence;
/// current availability of the original in Trash requires separate observation.
pub struct NativeReplaceProgress {
    pub operation: uuid::Uuid,
    pub original: cirrove_core::Node,
    pub current: Option<cirrove_core::Node>,
    pub recovery: Option<cirrove_core::Node>,
}
impl Job {
    /// Whether this is still moving, so a client knows to keep asking.
    pub fn running(&self) -> bool {
        matches!(self.state, JobState::Running | JobState::Stopping)
    }
}

/// What `stop` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// It was running and has been asked to stop.
    Asked,
    /// It had already ended; the record was cleared instead.
    Dismissed,
    /// No such job. Not an error: a client acting on a list it read a second
    /// ago is racing a job that finished, which is ordinary.
    Unknown,
}

struct Running {
    job: Job,
    cancel: CancellationToken,
}

#[derive(Default)]
struct Inner {
    /// Small, and in the order a person started them. A map would order by hash,
    /// which is the one order a list of someone's own actions must not have.
    running: Vec<Running>,
    restart_fence_until: Option<Instant>,
    ended: VecDeque<(Instant, Job)>,
}

impl Inner {
    fn is_restart_fenced(&self) -> bool {
        self.restart_fence_until
            .is_some_and(|until| Instant::now() < until)
    }
}

/// The register. One per account, because that is how everything else a client
/// draws is keyed.
#[derive(Default)]
pub struct Jobs {
    #[cfg(test)]
    pub(crate) stop_after_download: std::sync::atomic::AtomicBool,
    inner: Mutex<Inner>,
    /// Woken when any job ends, so a caller that must wait for one -- the
    /// command line, a validator -- can do it without polling.
    ended: tokio::sync::Notify,
}

impl Jobs {
    /// Take the register, recovering from a poisoned lock rather than refusing.
    ///
    /// Nothing in here has an invariant a panic could break: it is a list of
    /// what is running. Refusing to report progress because some unrelated task
    /// panicked while holding this would turn a small fault into a window that
    /// never draws again.
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| {
            self.inner.clear_poison();
            poisoned.into_inner()
        })
    }

    pub(crate) fn try_quiesce_for_restart(&self, lease: Duration) -> bool {
        let mut inner = self.inner();
        if !inner.running.is_empty() {
            return false;
        }
        inner.restart_fence_until = Some(Instant::now() + lease);
        true
    }

    pub(crate) fn clear_restart_fence(&self) {
        self.inner().restart_fence_until = None;
    }

    pub(crate) fn is_restart_fenced(&self) -> bool {
        self.inner().is_restart_fenced()
    }

    /// Register a new job and hand back the handle that drives it.
    ///
    /// The token is a child of the caller's, so stopping the account or the
    /// daemon stops the job too, and stopping the job leaves them alone.
    pub fn try_start(
        self: &Arc<Self>,
        kind: JobKind,
        name: String,
        files_total: u64,
        bytes_total: u64,
        parent: &CancellationToken,
    ) -> anyhow::Result<JobHandle> {
        let id = uuid::Uuid::new_v4().to_string();
        let cancel = parent.child_token();
        let job = Job {
            id: id.clone(),
            kind,
            name,
            files_total,
            files_done: 0,
            bytes_total,
            bytes_done: 0,
            started_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|since| since.as_secs())
                .unwrap_or(0),
            state: JobState::Running,
            issue: None,
            export: None,
            working_export: None,
            native_import: None,
            native_replace: None,
            native_trash: None,
            native_abandon: None,
        };
        let mut inner = self.inner();
        anyhow::ensure!(
            !inner.is_restart_fenced(),
            "Cirrove is busy preparing to restart"
        );
        inner.running.push(Running {
            job,
            cancel: cancel.clone(),
        });
        Ok(JobHandle {
            jobs: self.clone(),
            id,
            cancel,
        })
    }

    /// Everything worth showing: what is running, then what ended badly and has
    /// not been seen off yet.
    pub fn list(&self) -> Vec<Job> {
        let mut inner = self.inner();
        let now = Instant::now();
        inner
            .ended
            .retain(|(at, _)| now.duration_since(*at) < RETAIN_FOR);
        let mut out: Vec<Job> = inner.running.iter().map(|r| r.job.clone()).collect();
        out.extend(inner.ended.iter().map(|(_, job)| job.clone()));
        out
    }

    /// Stop a running job, or clear the record of one that already ended.
    ///
    /// Both meanings on one verb because they are one intention: a person
    /// pressing the button beside a progress bar wants it gone, and whether the
    /// work stopped a moment before they pressed it is not something they can
    /// see or should have to care about.
    pub fn stop(&self, id: &str) -> Stopped {
        let mut inner = self.inner();
        if let Some(entry) = inner.running.iter_mut().find(|r| r.job.id == id) {
            entry.job.state = JobState::Stopping;
            entry.cancel.cancel();
            return Stopped::Asked;
        }
        let before = inner.ended.len();
        inner.ended.retain(|(_, job)| job.id != id);
        if inner.ended.len() != before {
            Stopped::Dismissed
        } else {
            Stopped::Unknown
        }
    }

    /// Wait until the named job is no longer running. Returns its final record
    /// when it ended badly, `None` when it finished or was never here.
    ///
    /// For callers whose own contract is synchronous -- `cirrove pin`, which
    /// must not print "kept offline" before anything is kept, and the live-account
    /// validators, which check what is resident the moment the call returns.
    pub async fn wait(&self, id: &str) -> Option<Job> {
        loop {
            let waiting = self.ended.notified();
            tokio::pin!(waiting);
            waiting.as_mut().enable();
            match self.find(id) {
                Some(job) if job.running() => {}
                other => return other,
            }
            waiting.await;
        }
    }

    /// One job by id, running or retained.
    pub fn find(&self, id: &str) -> Option<Job> {
        let inner = self.inner();
        inner
            .running
            .iter()
            .map(|r| &r.job)
            .chain(inner.ended.iter().map(|(_, job)| job))
            .find(|job| job.id == id)
            .cloned()
    }

    /// How many are still moving. The count a tray or a banner shows.
    pub fn running(&self) -> usize {
        self.inner().running.len()
    }

    fn advance(&self, id: &str, files_done: u64, bytes_done: u64) {
        let mut inner = self.inner();
        if let Some(entry) = inner.running.iter_mut().find(|r| r.job.id == id) {
            entry.job.files_done = files_done;
            entry.job.bytes_done = bytes_done;
        }
    }

    // Completion and stop compete for the same entry. Keep an accepted
    // stop visible until its owner finishes undoing the reservation.
    fn try_finish(&self, id: &str) -> bool {
        let mut inner = self.inner();
        let Some(index) = inner.running.iter().position(|r| r.job.id == id) else {
            return false;
        };
        if inner.running[index].job.state == JobState::Stopping {
            return false;
        }
        inner.running.remove(index);
        drop(inner);
        self.ended.notify_waiters();
        true
    }

    fn try_fail(&self, id: &str, issue: String) -> bool {
        let mut inner = self.inner();
        let Some(index) = inner.running.iter().position(|r| r.job.id == id) else {
            return true;
        };
        if inner.running[index].job.state == JobState::Stopping {
            return false;
        }
        let mut job = inner.running.remove(index).job;
        job.state = JobState::Failed;
        job.issue = Some(issue);
        if inner.ended.len() == RETAINED {
            inner.ended.pop_front();
        }
        inner.ended.push_back((Instant::now(), job));
        drop(inner);
        self.ended.notify_waiters();
        true
    }

    fn end(&self, id: &str, outcome: Option<Ended>) {
        {
            let mut inner = self.inner();
            let Some(index) = inner.running.iter().position(|r| r.job.id == id) else {
                return;
            };
            let mut job = inner.running.remove(index).job;
            match outcome {
                // A job that did what it was asked leaves the register: the list
                // of what is kept offline is a better receipt than a full bar.
                None => {}
                Some(ended) => {
                    job.state = ended.state;
                    job.issue = ended.issue;
                    job.export = ended.export;
                    job.working_export = ended.working_export;
                    if inner.ended.len() == RETAINED {
                        inner.ended.pop_front();
                    }
                    inner.ended.push_back((Instant::now(), job));
                }
            }
        }
        self.ended.notify_waiters();
    }
}

struct Ended {
    state: JobState,
    issue: Option<String>,
    export: Option<crate::journal::LocalExportReceipt>,
    working_export: Option<crate::journal::WorkingExportReceipt>,
}

/// The running job's half: where progress is written and cancellation is read.
///
/// Dropping a running handle removes its job silently on daemon shutdown.
/// If [`JobHandle::try_finish`] loses to a user stop, complete the cleanup
/// and call [`JobHandle::failed`] before dropping the handle.
pub struct JobHandle {
    jobs: Arc<Jobs>,
    id: String,
    /// Cancelled when someone stops this job, or when the account stops.
    pub cancel: CancellationToken,
}

impl JobHandle {
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Record where the work has got to.
    pub fn advance(&self, files_done: u64, bytes_done: u64) {
        self.jobs.advance(&self.id, files_done, bytes_done);
    }
    pub(crate) fn native_import_queued(&self, operation: uuid::Uuid, size: u64) {
        let mut inner = self.jobs.inner();
        if let Some(entry) = inner.running.iter_mut().find(|r| r.job.id == self.id) {
            entry.job.bytes_total = size;
            entry.job.native_import = Some(NativeImportProgress {
                operation,
                remote: None,
            });
        }
    }
    pub(crate) fn native_imported(self, operation: uuid::Uuid, remote: cirrove_core::Node) {
        {
            // Bind the receipt and choose the terminal state under the same lock
            // as Jobs::stop. An accepted stop must never be overwritten by a
            // success callback between two separately locked transitions.
            let mut inner = self.jobs.inner();
            let Some(index) = inner
                .running
                .iter()
                .position(|entry| entry.job.id == self.id)
            else {
                return;
            };
            let entry = inner.running.remove(index);
            let mut job = entry.job;
            if entry.cancel.is_cancelled() || job.state == JobState::Stopping {
                job.state = JobState::Stopped;
                job.issue =
                    Some("stopped watching; the queued import operation is retained".into());
            } else if let Some(progress) = job.native_import.as_mut()
                && progress.operation == operation
            {
                progress.remote = Some(remote);
                job.state = JobState::Succeeded;
                job.issue = None;
            } else {
                job.state = JobState::Failed;
                job.issue = Some("native import receipt did not match the queued operation".into());
            }
            if inner.ended.len() == RETAINED {
                inner.ended.pop_front();
            }
            inner.ended.push_back((Instant::now(), job));
        }
        self.jobs.ended.notify_waiters();
    }
    pub(crate) fn native_replace_queued(
        &self,
        operation: uuid::Uuid,
        original: cirrove_core::Node,
        size: u64,
    ) {
        let mut inner = self.jobs.inner();
        if let Some(entry) = inner.running.iter_mut().find(|r| r.job.id == self.id) {
            entry.job.bytes_total = size;
            entry.job.native_replace = Some(NativeReplaceProgress {
                operation,
                original,
                current: None,
                recovery: None,
            });
        }
    }
    pub(crate) fn native_replaced(
        self,
        operation: uuid::Uuid,
        original: cirrove_core::Node,
        current: cirrove_core::Node,
        recovery: cirrove_core::Node,
    ) {
        {
            // Bind the receipt and choose the terminal state under the same lock
            // as Jobs::stop. An accepted stop must never be overwritten by a
            // success callback between two separately locked transitions.
            let mut inner = self.jobs.inner();
            let Some(index) = inner
                .running
                .iter()
                .position(|entry| entry.job.id == self.id)
            else {
                return;
            };
            let entry = inner.running.remove(index);
            let mut job = entry.job;
            if entry.cancel.is_cancelled() || job.state == JobState::Stopping {
                job.state = JobState::Stopped;
                job.issue =
                    Some("stopped watching; the queued replacement operation is retained".into());
            } else if let Some(progress) = job.native_replace.as_mut()
                && progress.operation == operation
                && progress.original == original
                && current.id != original.id
                && recovery.id == original.id
                && job.kind == JobKind::ReplaceNativePackage
            {
                progress.current = Some(current);
                progress.recovery = Some(recovery);
                job.state = JobState::Succeeded;
                job.issue = None;
            } else {
                job.state = JobState::Failed;
                job.issue =
                    Some("native replacement receipt did not match the queued operation".into());
            }
            if inner.ended.len() == RETAINED {
                inner.ended.pop_front();
            }
            inner.ended.push_back((Instant::now(), job));
        }
        self.jobs.ended.notify_waiters();
    }
    /// Whether this job's token has been cancelled, for any reason.
    pub fn stopping(&self) -> bool {
        self.cancel.is_cancelled()
    }
    /// Whether the stop was somebody's decision, rather than the account or the
    /// daemon shutting down.
    ///
    /// Those two must not be confused. Stopping a job undoes what it was doing;
    /// a daemon stopping must undo nothing, or every shutdown would throw away
    /// what a user had chosen to keep.
    pub fn asked_to_stop(&self) -> bool {
        self.jobs
            .find(&self.id)
            .is_some_and(|job| job.state == JobState::Stopping)
    }
    /// Return false when an accepted stop still needs cleanup.
    pub fn try_finish(&self) -> bool {
        self.jobs.try_finish(&self.id)
    }
    /// Atomically publish `Failed` unless a user stop was already accepted.
    pub fn try_fail(&self, issue: String) -> bool {
        self.jobs.try_fail(&self.id, issue)
    }
    /// Keep a verified export receipt so an asynchronous caller can confirm publication.
    pub fn exported(self, receipt: crate::journal::LocalExportReceipt) {
        self.advance(1, receipt.size);
        self.jobs.end(
            &self.id,
            Some(Ended {
                state: JobState::Succeeded,
                issue: None,
                export: Some(receipt),
                working_export: None,
            }),
        );
    }
    pub fn exported_working(self, receipt: crate::journal::WorkingExportReceipt) {
        self.advance(1, receipt.source.size);
        self.jobs.end(
            &self.id,
            Some(Ended {
                state: JobState::Succeeded,
                issue: None,
                export: None,
                working_export: Some(receipt),
            }),
        );
    }
    /// It ended without finishing. The record stays a while, carrying why.
    pub fn failed(self, state: JobState, issue: Option<String>) {
        self.jobs.end(
            &self.id,
            Some(Ended {
                state,
                issue,
                export: None,
                working_export: None,
            }),
        );
    }
}

impl Drop for JobHandle {
    /// An interrupted daemon reports nothing: the job is removed, not recorded
    /// as a failure somebody could act on. Harmless after `try_finish` or
    /// `failed`, which have already taken the job out of the running list.
    fn drop(&mut self) {
        self.jobs.end(&self.id, None);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn register() -> Arc<Jobs> {
        Arc::new(Jobs::default())
    }

    fn imported_node() -> cirrove_core::Node {
        cirrove_core::Node {
            id: "FILE::com.apple.CloudDocs::synthetic-import".into(),
            parent_id: Some("FOLDER::com.apple.CloudDocs::root".into()),
            name: "Imported.pages".into(),
            kind: cirrove_core::NodeKind::Folder,
            size: 17,
            modified_unix: 0,
            etag: Some("verified-version".into()),
            content_version: Some("verified-version".into()),
            target: None,
            package: true,
        }
    }

    #[tokio::test]
    async fn native_import_queue_is_running_with_durable_operation_but_no_remote_receipt() {
        let jobs = register();
        let handle = jobs
            .try_start(
                JobKind::ImportNativePackage,
                "Imported.pages".into(),
                1,
                0,
                &CancellationToken::new(),
            )
            .unwrap();
        let operation = uuid::Uuid::new_v4();
        handle.native_import_queued(operation, 1234);
        let job = jobs.find(handle.id()).unwrap();
        assert_eq!(job.state, JobState::Running);
        assert!(job.running());
        assert_eq!(
            (job.files_done, job.bytes_done, job.bytes_total),
            (0, 0, 1234)
        );
        let progress = job.native_import.unwrap();
        assert_eq!(progress.operation, operation);
        assert!(
            progress.remote.is_none(),
            "queued bytes do not prove remote creation"
        );
        assert_eq!(jobs.running(), 1);
    }

    #[tokio::test]
    async fn native_import_failure_preserves_operation_for_recovery_without_claiming_remote_success()
     {
        let jobs = register();
        let handle = jobs
            .try_start(
                JobKind::ImportNativePackage,
                "Imported.pages".into(),
                1,
                0,
                &CancellationToken::new(),
            )
            .unwrap();
        let id = handle.id().to_owned();
        let operation = uuid::Uuid::new_v4();
        handle.native_import_queued(operation, 1234);
        handle.failed(
            JobState::Failed,
            Some("verification is still uncertain".into()),
        );
        let job = jobs.wait(&id).await.unwrap();
        assert_eq!(job.state, JobState::Failed);
        assert_eq!(
            job.issue.as_deref(),
            Some("verification is still uncertain")
        );
        assert!(!job.running());
        let progress = job.native_import.unwrap();
        assert_eq!(progress.operation, operation);
        assert!(progress.remote.is_none());
        assert_eq!(
            (job.files_done, job.bytes_done, job.bytes_total),
            (0, 0, 1234)
        );
    }

    #[tokio::test]
    async fn native_import_wrong_operation_cannot_publish_a_success_receipt() {
        let jobs = register();
        let handle = jobs
            .try_start(
                JobKind::ImportNativePackage,
                "Imported.pages".into(),
                1,
                0,
                &CancellationToken::new(),
            )
            .unwrap();
        let id = handle.id().to_owned();
        let operation = uuid::Uuid::new_v4();
        handle.native_import_queued(operation, 1234);
        handle.native_imported(uuid::Uuid::new_v4(), imported_node());
        let job = jobs.wait(&id).await.unwrap();
        assert_eq!(job.state, JobState::Failed);
        assert!(job.issue.is_some());
        let progress = job.native_import.unwrap();
        assert_eq!(progress.operation, operation);
        assert!(
            progress.remote.is_none(),
            "a foreign operation must not overwrite the original binding"
        );
        assert_eq!(jobs.running(), 0);
    }

    #[tokio::test]
    async fn native_import_accepted_stop_cannot_be_overwritten_by_completion() {
        let jobs = register();
        let parent = CancellationToken::new();
        let handle = jobs
            .try_start(
                JobKind::ImportNativePackage,
                "Imported.pages".into(),
                1,
                0,
                &parent,
            )
            .unwrap();
        let id = handle.id().to_owned();
        let operation = uuid::Uuid::new_v4();
        handle.native_import_queued(operation, 1234);
        assert_eq!(jobs.stop(&id), Stopped::Asked);
        assert!(handle.stopping());
        handle.native_imported(operation, imported_node());
        let job = tokio::time::timeout(Duration::from_secs(1), jobs.wait(&id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.state, JobState::Stopped);
        let progress = job.native_import.unwrap();
        assert_eq!(progress.operation, operation);
        assert!(progress.remote.is_none());
        assert!(!parent.is_cancelled());
        assert_eq!(jobs.stop(&id), Stopped::Dismissed);
        assert!(jobs.find(&id).is_none());
    }

    #[tokio::test]
    async fn native_import_matching_completion_retains_exact_remote_receipt_until_dismissed() {
        let jobs = register();
        let handle = jobs
            .try_start(
                JobKind::ImportNativePackage,
                "Imported.pages".into(),
                1,
                0,
                &CancellationToken::new(),
            )
            .unwrap();
        let id = handle.id().to_owned();
        let operation = uuid::Uuid::new_v4();
        let remote = imported_node();
        handle.native_import_queued(operation, 1234);
        handle.advance(1, 1234);
        handle.native_imported(operation, remote.clone());
        let job = jobs.wait(&id).await.unwrap();
        assert_eq!(job.state, JobState::Succeeded);
        assert!(job.issue.is_none());
        assert_eq!(
            (job.files_done, job.bytes_done, job.bytes_total),
            (1, 1234, 1234)
        );
        let progress = job.native_import.unwrap();
        assert_eq!(progress.operation, operation);
        assert_eq!(progress.remote, Some(remote));
        assert_eq!(jobs.stop(&id), Stopped::Dismissed);
        assert!(jobs.find(&id).is_none());
    }

    #[tokio::test]
    async fn export_completion_retains_an_exact_receipt_until_dismissed() {
        let jobs = register();
        let handle = jobs
            .try_start(
                JobKind::ExportLocal,
                "/local/copy".into(),
                1,
                3,
                &CancellationToken::new(),
            )
            .unwrap();
        let id = handle.id().to_owned();
        let receipt = crate::journal::LocalExportReceipt {
            operation: uuid::Uuid::new_v4(),
            size: 3,
            sha256: "a".repeat(64),
            destination: "/local/copy".into(),
        };
        handle.exported(receipt.clone());
        let job = jobs.wait(&id).await.unwrap();
        assert_eq!(job.state, JobState::Succeeded);
        assert_eq!(job.export, Some(receipt));
        assert_eq!((job.files_done, job.bytes_done), (1, 3));
        assert!(!job.running());
        assert_eq!(jobs.stop(&id), Stopped::Dismissed);
        assert!(jobs.find(&id).is_none());
    }
    #[tokio::test]
    async fn a_running_job_reports_where_it_has_got_to() {
        let jobs = register();
        let parent = CancellationToken::new();
        let handle = jobs
            .try_start(JobKind::KeepOffline, "Photos".into(), 3, 300, &parent)
            .unwrap();
        handle.advance(1, 100);
        let listed = jobs.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Photos");
        assert_eq!((listed[0].files_done, listed[0].bytes_done), (1, 100));
        assert_eq!((listed[0].files_total, listed[0].bytes_total), (3, 300));
        assert!(handle.try_finish());
        assert!(
            jobs.list().is_empty(),
            "a job that finished leaves no progress bar behind"
        );
    }

    #[tokio::test]
    async fn stopping_cancels_the_token_the_work_is_watching() {
        let jobs = register();
        let parent = CancellationToken::new();
        let handle = jobs
            .try_start(JobKind::KeepOffline, "Photos".into(), 1, 1, &parent)
            .unwrap();
        assert!(!handle.stopping());
        assert_eq!(jobs.stop(handle.id()), Stopped::Asked);
        assert!(handle.stopping(), "the work is watching this token");
        assert_eq!(
            jobs.list()[0].state,
            JobState::Stopping,
            "a client sees that the stop was taken, before the work ends"
        );
        let id = handle.id().to_owned();
        handle.failed(JobState::Stopped, None);
        assert_eq!(jobs.list()[0].state, JobState::Stopped);
        // The same verb clears a record nobody needs any more.
        assert_eq!(jobs.stop(&id), Stopped::Dismissed);
        assert!(jobs.list().is_empty());
        assert_eq!(jobs.stop(&id), Stopped::Unknown);
    }

    #[tokio::test]
    async fn stopping_one_job_leaves_the_account_alone() {
        let jobs = register();
        let parent = CancellationToken::new();
        let handle = jobs
            .try_start(JobKind::KeepOffline, "Photos".into(), 1, 1, &parent)
            .unwrap();
        jobs.stop(handle.id());
        assert!(
            !parent.is_cancelled(),
            "a stopped job must not take the account's own token with it"
        );
    }

    #[tokio::test]
    async fn a_failure_stays_visible_and_says_why() {
        let jobs = register();
        let parent = CancellationToken::new();
        let handle = jobs
            .try_start(JobKind::KeepOffline, "Photos".into(), 9, 900, &parent)
            .unwrap();
        handle.advance(4, 400);
        handle.failed(JobState::Failed, Some("the cloud was unreachable".into()));
        let listed = jobs.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].state, JobState::Failed);
        assert_eq!(
            listed[0].issue.as_deref(),
            Some("the cloud was unreachable")
        );
        assert_eq!(
            (listed[0].files_done, listed[0].files_total),
            (4, 9),
            "how far it got is the useful part of a failure"
        );
    }

    #[tokio::test]
    async fn only_the_last_few_failures_are_kept() {
        let jobs = register();
        let parent = CancellationToken::new();
        for i in 0..RETAINED + 2 {
            let handle = jobs
                .try_start(JobKind::KeepOffline, format!("f{i}"), 1, 1, &parent)
                .unwrap();
            handle.failed(JobState::Failed, None);
        }
        let listed = jobs.list();
        assert_eq!(listed.len(), RETAINED);
        assert_eq!(listed[0].name, "f2", "the oldest is the one that goes");
    }

    #[tokio::test]
    async fn waiting_returns_when_the_job_ends() {
        let jobs = register();
        let parent = CancellationToken::new();
        let handle = jobs
            .try_start(JobKind::KeepOffline, "Photos".into(), 1, 1, &parent)
            .unwrap();
        let id = handle.id().to_owned();
        let waiter = {
            let jobs = jobs.clone();
            let id = id.clone();
            tokio::spawn(async move { jobs.wait(&id).await })
        };
        tokio::task::yield_now().await;
        handle.failed(JobState::Failed, Some("no".into()));
        let ended = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("waiting ends when the job does")
            .unwrap();
        assert_eq!(ended.map(|job| job.state), Some(JobState::Failed));
    }

    #[tokio::test]
    async fn waiting_for_a_job_that_already_finished_returns_at_once() {
        let jobs = register();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), jobs.wait("nothing"))
                .await
                .expect("an unknown job is not something to wait for")
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_dropped_handle_is_not_reported_as_a_failure() {
        let jobs = register();
        let parent = CancellationToken::new();
        drop(
            jobs.try_start(JobKind::KeepOffline, "Photos".into(), 1, 1, &parent)
                .unwrap(),
        );
        assert!(
            jobs.list().is_empty(),
            "a daemon shutting down has nobody to tell"
        );
    }
}

#[cfg(test)]
mod native_replace_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn node(id: &str) -> cirrove_core::Node {
        cirrove_core::Node {
            id: id.into(),
            parent_id: Some("parent".into()),
            name: "Owned.pages".into(),
            kind: cirrove_core::NodeKind::Folder,
            size: 1,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: None,
            target: None,
            package: true,
        }
    }
    #[tokio::test]
    async fn native_replace_job_rejects_wrong_operation_and_honors_accepted_stop() {
        for stop in [false, true] {
            let jobs = Arc::new(Jobs::default());
            let handle = jobs
                .try_start(
                    JobKind::ReplaceNativePackage,
                    "Owned.pages".into(),
                    1,
                    1,
                    &CancellationToken::new(),
                )
                .unwrap();
            let id = handle.id().to_owned();
            let op = uuid::Uuid::new_v4();
            let before = node("old");
            handle.native_replace_queued(op, before.clone(), 1);
            if stop {
                jobs.stop(&id);
            }
            handle.native_replaced(
                if stop { op } else { uuid::Uuid::new_v4() },
                before,
                node("new"),
                node("old"),
            );
            let job = jobs.find(&id).unwrap();
            assert_eq!(
                job.state,
                if stop {
                    JobState::Stopped
                } else {
                    JobState::Failed
                }
            );
            let progress = job.native_replace.unwrap();
            assert_eq!(progress.operation, op);
            assert!(progress.current.is_none() && progress.recovery.is_none());
        }
    }
}
