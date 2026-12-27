//! Service/journal/credential recovery with synthetic providers; no cloud access.
#![allow(clippy::unwrap_used)]
use async_trait::async_trait;
use cirrove_auth::CredentialVault;
use cirrove_core::upload::{
    Reconciliation, RecoveryLocation, Result as UploadResult, UploadError, UploadIntent,
    UploadProgress, UploadProvider, UploadRequest, UploadStep,
};
use cirrove_core::{CancellationToken, Node, NodeKind, ProviderError, Scope};
use cirrove_service::{
    journal::{UploadJournal, UploadState},
    transfers::TransferWorker,
};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

const DATA: &[u8] = b"abcdefghij";
const SECRET: &str = "https://fixture.invalid/session?PRIVATE-CHECKPOINT";
#[path = "transfers/atomic_staged_prerequisite.rs"]
mod atomic_staged_prerequisite;
#[path = "transfers/unlinked_staged_successor.rs"]
mod unlinked_staged_successor;
type RemoveJournalState = (UploadState, Option<uuid::Uuid>, bool, bool);

#[derive(Default)]
struct LockProbe {
    journal: Mutex<Weak<Mutex<UploadJournal>>>,
    checkpoint_saves: Mutex<Vec<String>>,
    remove_journal_states: Mutex<Vec<RemoveJournalState>>,
}
impl LockProbe {
    fn attach(&self, journal: &Arc<Mutex<UploadJournal>>) {
        *self.journal.lock().unwrap() = Arc::downgrade(journal);
    }
    fn check(&self) {
        if let Some(journal) = self.journal.lock().unwrap().upgrade() {
            assert!(
                journal.try_lock().is_ok(),
                "network or keyring call held the local journal lock"
            );
        }
    }
}
#[derive(Default)]
struct Vault {
    values: Mutex<HashMap<String, SecretString>>,
    probe: Arc<LockProbe>,
    fail_save: AtomicBool,
    save_then_fail: AtomicBool,
    fail_remove: AtomicBool,
    panic_after_remove: AtomicBool,
    cancel_on_save_count: AtomicU64,
    pend_after_save_count: AtomicU64,
    save_published: Notify,
    saves_seen: AtomicU64,
    cancel_token: Mutex<Option<CancellationToken>>,
}
#[async_trait]
impl CredentialVault for Vault {
    async fn load(&self, key: &str) -> anyhow::Result<Option<SecretString>> {
        self.probe.check();
        Ok(self.values.lock().unwrap().get(key).cloned())
    }
    async fn save(&self, key: &str, value: SecretString) -> anyhow::Result<()> {
        self.probe.check();
        if self.fail_save.load(Ordering::SeqCst) {
            anyhow::bail!("PRIVATE-VAULT-ERROR");
        }
        self.probe
            .checkpoint_saves
            .lock()
            .unwrap()
            .push(value.expose_secret().to_owned());
        self.values.lock().unwrap().insert(key.into(), value);
        let count = self.saves_seen.fetch_add(1, Ordering::SeqCst) + 1;
        let pend_trigger = self.pend_after_save_count.load(Ordering::SeqCst);
        if pend_trigger != 0 && count == pend_trigger {
            self.save_published.notify_one();
            std::future::pending::<()>().await;
        }
        let trigger = self.cancel_on_save_count.load(Ordering::SeqCst);
        if trigger != 0
            && count == trigger
            && let Some(token) = self.cancel_token.lock().unwrap().take()
        {
            token.cancel();
        }
        if self.save_then_fail.swap(false, Ordering::SeqCst) {
            anyhow::bail!("PRIVATE-VAULT-ERROR");
        }
        Ok(())
    }
    async fn remove(&self, key: &str) -> anyhow::Result<()> {
        self.probe.check();
        if let Some(id) = key
            .strip_prefix("upload/")
            .and_then(|raw| uuid::Uuid::parse_str(raw).ok())
            && let Some(journal) = self.probe.journal.lock().unwrap().upgrade()
        {
            let mut guard = journal.lock().unwrap();
            if let Ok(record) = guard.get(id) {
                let claimable_during_remove = if record.has_unsent_checkpoint_cleanup() {
                    guard.claim_next().unwrap().is_some()
                } else {
                    false
                };
                self.probe.remove_journal_states.lock().unwrap().push((
                    record.state,
                    record.session_key,
                    record.has_unsent_checkpoint_cleanup(),
                    claimable_during_remove,
                ));
            }
        }
        if self.fail_remove.load(Ordering::SeqCst) {
            anyhow::bail!("PRIVATE-VAULT-ERROR");
        }
        self.values.lock().unwrap().remove(key);
        if self.panic_after_remove.swap(false, Ordering::SeqCst) {
            panic!("SIMULATED-CRASH-AFTER-VAULT-REMOVE");
        }
        Ok(())
    }
}
#[derive(Default)]
struct Remote {
    data: Vec<u8>,
    offsets: Vec<u64>,
    begins: usize,
    inspections: usize,
    reconciliations: usize,
    reconciliation_had_checkpoint: bool,
    committed: Option<Node>,
    backup: Option<Node>,
}
struct Provider {
    state: Mutex<Remote>,
    operation_begins: Mutex<Vec<String>>,
    cancel_before_begin: Mutex<Option<CancellationToken>>,
    probe: Arc<LockProbe>,
    fail_offset_once: AtomicU64,
    lose_success: AtomicBool,
    deferred: AtomicBool,
    conflict_commit: AtomicBool,
    fail_begin_once: AtomicBool,
    prepare_once: AtomicBool,
    fail_inspect_once: AtomicBool,
    reject_inspection_session: AtomicBool,
    storage_inspection_error: AtomicU64,
    uncertain_inspect_when_committed: AtomicBool,
    restart_prepare_once: AtomicBool,
    complete_on_inspect_once: AtomicBool,
    require_reconcile_checkpoint: AtomicBool,
    mutation_free_begin: AtomicBool,
    pause_offset: AtomicU64,
    entered: Notify,
    handoff: AtomicBool,
    trash_handoff: AtomicBool,
    handoff_name: Mutex<Option<String>>,
    reserved_at_begin: AtomicBool,
    staged_commits: AtomicBool,
    staged_commit_steps: AtomicU64,
    commits: AtomicU64,
    inspection_timeout_ms: AtomicU64,
    inspection_pending: AtomicBool,
    reconciliation_uncertain: AtomicBool,
    commit_timeout_ms: AtomicU64,
    commit_delay_ms: AtomicU64,
    stream: AtomicBool,
    stream_error: Mutex<Option<UploadError>>,
    stream_staged: AtomicBool,
    streams: AtomicU64,
    pause_stream_pre_dispatch: AtomicBool,
    allocate_before_stream: AtomicBool,
    non_mutating_inspect_to_stream: AtomicBool,
}
impl Provider {
    fn new(probe: Arc<LockProbe>) -> Self {
        Self {
            state: Mutex::new(Remote::default()),
            operation_begins: Mutex::new(Vec::new()),
            cancel_before_begin: Mutex::new(None),
            probe,
            fail_offset_once: AtomicU64::new(u64::MAX),
            lose_success: AtomicBool::new(false),
            deferred: AtomicBool::new(false),
            conflict_commit: AtomicBool::new(false),
            fail_begin_once: AtomicBool::new(false),
            prepare_once: AtomicBool::new(false),
            fail_inspect_once: AtomicBool::new(false),
            reject_inspection_session: AtomicBool::new(false),
            storage_inspection_error: AtomicU64::new(0),
            uncertain_inspect_when_committed: AtomicBool::new(false),
            restart_prepare_once: AtomicBool::new(false),
            complete_on_inspect_once: AtomicBool::new(false),
            require_reconcile_checkpoint: AtomicBool::new(false),
            mutation_free_begin: AtomicBool::new(false),
            pause_offset: AtomicU64::new(u64::MAX),
            entered: Notify::new(),
            handoff: AtomicBool::new(false),
            trash_handoff: AtomicBool::new(false),
            handoff_name: Mutex::new(None),
            reserved_at_begin: AtomicBool::new(false),
            staged_commits: AtomicBool::new(false),
            staged_commit_steps: AtomicU64::new(2),
            commits: AtomicU64::new(0),
            inspection_timeout_ms: AtomicU64::new(125_000),
            inspection_pending: AtomicBool::new(false),
            reconciliation_uncertain: AtomicBool::new(false),
            commit_timeout_ms: AtomicU64::new(125_000),
            commit_delay_ms: AtomicU64::new(0),
            stream: AtomicBool::new(false),
            stream_error: Mutex::new(None),
            stream_staged: AtomicBool::new(false),
            streams: AtomicU64::new(0),
            pause_stream_pre_dispatch: AtomicBool::new(false),
            allocate_before_stream: AtomicBool::new(false),
            non_mutating_inspect_to_stream: AtomicBool::new(false),
        }
    }
    fn more(&self, request: &UploadRequest) -> UploadStep {
        let offset = self.state.lock().unwrap().data.len() as u64;
        if offset == request.size {
            return UploadStep::Commit(SecretString::from(SECRET));
        }
        if self.stream.load(Ordering::SeqCst) {
            return UploadStep::Stream(SecretString::from(SECRET));
        }
        UploadStep::Continue(UploadProgress {
            checkpoint: SecretString::from(SECRET),
            offset,
            length: (request.size - offset).min(4) as u32,
        })
    }
    fn node(request: &UploadRequest) -> Node {
        let (id, parent, name) = match &request.intent {
            UploadIntent::Create { parent, name } => {
                ("created-id".into(), parent.clone(), name.clone())
            }
            UploadIntent::Replace { item, .. } => (item.clone(), "root".into(), "Saved.txt".into()),
        };
        Node {
            package: false,
            id,
            parent_id: Some(parent),
            name,
            kind: NodeKind::File,
            size: request.size,
            modified_unix: 0,
            etag: Some("new-tag".into()),
            content_version: Some("content-v2".into()),
            target: None,
        }
    }
    fn handoff_nodes(&self, request: &UploadRequest) -> (Node, Node) {
        let UploadIntent::Replace { item, .. } = &request.intent else {
            panic!("handoff fixture requires a replacement");
        };
        let recovery_name = self.handoff_name.lock().unwrap().clone().unwrap();
        let mut current = Self::node(request);
        current.id = format!("staged-{item}");
        let mut backup = Self::node(request);
        backup.name = recovery_name;
        if self.trash_handoff.load(Ordering::SeqCst) {
            backup.parent_id = Some("trash-root".into());
            backup.name = "Saved.txt".into();
        }
        backup.size = 3;
        backup.etag = Some("renamed-old".into());
        backup.content_version = Some("old-content".into());
        (current, backup)
    }
}
#[async_trait]
impl UploadProvider for Provider {
    fn inspection_timeout(&self, _: &UploadRequest) -> Duration {
        Duration::from_millis(self.inspection_timeout_ms.load(Ordering::SeqCst))
    }

    fn commit_timeout(&self, _: &UploadRequest) -> Duration {
        Duration::from_millis(self.commit_timeout_ms.load(Ordering::SeqCst))
    }

    async fn begin_upload_for_operation(
        &self,
        operation: &str,
        request: &UploadRequest,
        cancel: &CancellationToken,
    ) -> UploadResult<UploadStep> {
        self.operation_begins.lock().unwrap().push(operation.into());
        self.begin_upload(request, cancel).await
    }

    async fn inspect_upload_tracking_create(
        &self,
        operation: &str,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
        dispatch: &mut cirrove_core::upload::CreateDispatch,
    ) -> UploadResult<UploadStep> {
        let non_mutating = self
            .non_mutating_inspect_to_stream
            .swap(false, Ordering::SeqCst);
        *dispatch = if non_mutating {
            cirrove_core::upload::CreateDispatch::Checking
        } else {
            cirrove_core::upload::CreateDispatch::Unknown
        };
        self.inspect_upload_for_operation(operation, request, checkpoint, cancel)
            .await
    }

    async fn upload_stream_tracking_create(
        &self,
        operation: &str,
        request: &UploadRequest,
        checkpoint: &SecretString,
        file: std::fs::File,
        cancel: &CancellationToken,
        dispatch: &mut cirrove_core::upload::CreateDispatch,
    ) -> UploadResult<UploadStep> {
        if self.pause_stream_pre_dispatch.load(Ordering::SeqCst) {
            *dispatch = cirrove_core::upload::CreateDispatch::Checking;
        } else {
            *dispatch = cirrove_core::upload::CreateDispatch::Unknown;
        }
        self.upload_stream_for_operation(operation, request, checkpoint, file, cancel)
            .await
    }

    async fn allocate_upload_for_operation(
        &self,
        _operation: &str,
        _request: &UploadRequest,
        checkpoint: &SecretString,
        _cancel: &CancellationToken,
    ) -> UploadResult<UploadStep> {
        self.probe.check();
        assert_eq!(checkpoint.expose_secret(), "alloc-prep");
        Ok(UploadStep::Stream(SecretString::from(SECRET)))
    }

    fn begin_is_mutation_free_until_checkpoint(&self, _request: &UploadRequest) -> bool {
        self.mutation_free_begin.load(Ordering::SeqCst)
    }

    fn stream_is_mutation_free_before_poll(&self, request: &UploadRequest) -> bool {
        self.stream.load(Ordering::SeqCst) && matches!(request.intent, UploadIntent::Create { .. })
    }

    fn staged_recovery_location(
        &self,
        operation: &str,
        request: &UploadRequest,
    ) -> Option<RecoveryLocation> {
        if let Some(cancel) = self.cancel_before_begin.lock().unwrap().take() {
            cancel.cancel();
        }
        let name = self.staged_recovery_name(operation, request)?;
        if self.trash_handoff.load(Ordering::SeqCst) {
            Some(RecoveryLocation::Trash {
                local_name: name,
                parent: "trash-root".into(),
            })
        } else {
            Some(RecoveryLocation::Sibling { name })
        }
    }

    fn staged_recovery_name(&self, operation: &str, request: &UploadRequest) -> Option<String> {
        if !self.handoff.load(Ordering::SeqCst)
            || !matches!(request.intent, UploadIntent::Replace { .. })
        {
            return None;
        }
        let name = format!("recovery-{operation}.txt");
        *self.handoff_name.lock().unwrap() = Some(name.clone());
        Some(name)
    }

    async fn begin_upload(
        &self,
        request: &UploadRequest,
        _: &CancellationToken,
    ) -> UploadResult<UploadStep> {
        self.probe.check();
        if self.handoff.load(Ordering::SeqCst) {
            let journal = self.probe.journal.lock().unwrap().upgrade().unwrap();
            let reserved = journal
                .lock()
                .unwrap()
                .namespace_objects()
                .unwrap()
                .iter()
                .any(|o| o.unlinked && !o.remote_owned && o.node.id.starts_with("local-recovery-"));
            self.reserved_at_begin.store(reserved, Ordering::SeqCst);
            assert!(
                reserved,
                "provider request preceded the local ID reservation"
            );
        }
        {
            let mut state = self.state.lock().unwrap();
            state.begins += 1;
            state.data.clear();
            state.committed = None;
            state.backup = None;
        }
        if self.fail_begin_once.swap(false, Ordering::SeqCst) {
            return Err(ProviderError::Unavailable.into());
        }
        if self.allocate_before_stream.swap(false, Ordering::SeqCst) {
            return Ok(UploadStep::Allocate(SecretString::from("alloc-prep")));
        }
        if self.prepare_once.swap(false, Ordering::SeqCst) {
            return Ok(UploadStep::Prepared(SecretString::from(SECRET)));
        }
        Ok(self.more(request))
    }
    async fn inspect_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        _: &CancellationToken,
    ) -> UploadResult<UploadStep> {
        self.probe.check();
        match self.storage_inspection_error.load(Ordering::SeqCst) {
            1 => return Err(UploadError::Quota),
            2 => return Err(UploadError::InsufficientStorage),
            _ => {}
        }
        if self.reject_inspection_session.load(Ordering::SeqCst) {
            return Err(ProviderError::Authentication.into());
        }
        if self.inspection_pending.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        {
            let mut state = self.state.lock().unwrap();
            state.inspections += 1;
            if checkpoint.expose_secret() != SECRET {
                return Err(UploadError::CheckpointInvalid);
            }
            if state.committed.is_some()
                && self
                    .uncertain_inspect_when_committed
                    .swap(false, Ordering::SeqCst)
            {
                return Err(UploadError::Uncertain);
            }
            if state.committed.is_some() {
                return Err(UploadError::SessionGone);
            }
        }
        if self.fail_inspect_once.swap(false, Ordering::SeqCst) {
            return Err(UploadError::Uncertain);
        }
        if self.restart_prepare_once.swap(false, Ordering::SeqCst) {
            return Ok(UploadStep::Prepared(SecretString::from(SECRET)));
        }
        if self.complete_on_inspect_once.swap(false, Ordering::SeqCst) {
            let node = Self::node(request);
            let mut state = self.state.lock().unwrap();
            state.committed = Some(node);
            return Err(UploadError::SessionGone);
        }
        Ok(self.more(request))
    }
    async fn upload_part(
        &self,
        request: &UploadRequest,
        _: &SecretString,
        offset: u64,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> UploadResult<UploadStep> {
        self.probe.check();
        if self.pause_offset.load(Ordering::SeqCst) == offset {
            self.entered.notify_one();
            cancel.cancelled().await;
            return Err(UploadError::Uncertain);
        }
        self.state.lock().unwrap().offsets.push(offset);
        if self
            .fail_offset_once
            .compare_exchange(offset, u64::MAX, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return Err(UploadError::Uncertain);
        }
        let complete = {
            let mut state = self.state.lock().unwrap();
            assert_eq!(state.data.len() as u64, offset);
            state.data.extend_from_slice(&bytes);
            state.data.len() as u64 == request.size
        };
        if complete && !self.deferred.load(Ordering::SeqCst) {
            if self.handoff.load(Ordering::SeqCst) {
                let (current, backup) = self.handoff_nodes(request);
                let mut state = self.state.lock().unwrap();
                state.committed = Some(current.clone());
                state.backup = Some(backup.clone());
                drop(state);
                if self.lose_success.swap(false, Ordering::SeqCst) {
                    return Err(UploadError::Uncertain);
                }
                return Ok(UploadStep::HandoffComplete { current, backup });
            }
            let node = Self::node(request);
            self.state.lock().unwrap().committed = Some(node.clone());
            if self.lose_success.swap(false, Ordering::SeqCst) {
                return Err(UploadError::Uncertain);
            }
            Ok(UploadStep::Complete(node))
        } else {
            Ok(self.more(request))
        }
    }
    async fn upload_stream(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        mut file: std::fs::File,
        _: &CancellationToken,
    ) -> UploadResult<UploadStep> {
        self.probe.check();
        self.streams.fetch_add(1, Ordering::SeqCst);
        assert_eq!(
            self.probe
                .checkpoint_saves
                .lock()
                .unwrap()
                .last()
                .map(String::as_str),
            Some(checkpoint.expose_secret()),
            "stream started before its checkpoint was saved"
        );
        if self.pause_stream_pre_dispatch.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            std::future::pending::<()>().await;
        }
        if let Some(error) = self.stream_error.lock().unwrap().take() {
            return Err(error);
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        assert_eq!(data.len() as u64, request.size);
        let node = Self::node(request);
        let mut state = self.state.lock().unwrap();
        state.data = data;
        if self.stream_staged.load(Ordering::SeqCst) {
            return Ok(UploadStep::Commit(SecretString::from(SECRET)));
        }
        state.committed = Some(node.clone());
        drop(state);
        if self.lose_success.swap(false, Ordering::SeqCst) {
            return Err(UploadError::Uncertain);
        }
        Ok(UploadStep::Complete(node))
    }
    async fn commit_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        _: &CancellationToken,
    ) -> UploadResult<UploadStep> {
        self.probe.check();
        let delay = self.commit_delay_ms.load(Ordering::SeqCst);
        if delay == u64::MAX {
            std::future::pending::<()>().await;
        } else if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        if self.stream_staged.load(Ordering::SeqCst) {
            assert_eq!(
                self.probe
                    .checkpoint_saves
                    .lock()
                    .unwrap()
                    .last()
                    .map(String::as_str),
                Some(checkpoint.expose_secret()),
                "registration started before its receipt checkpoint was saved"
            );
            let node = Self::node(request);
            self.state.lock().unwrap().committed = Some(node.clone());
            if self.lose_success.swap(false, Ordering::SeqCst) {
                return Err(UploadError::Uncertain);
            }
            return Ok(UploadStep::Complete(node));
        }
        if self.staged_commits.load(Ordering::SeqCst) {
            assert_eq!(
                self.probe
                    .checkpoint_saves
                    .lock()
                    .unwrap()
                    .last()
                    .map(String::as_str),
                Some(checkpoint.expose_secret()),
                "the next commit ran before its checkpoint reached the vault"
            );
            let stage = self.commits.fetch_add(1, Ordering::SeqCst);
            let steps = self.staged_commit_steps.load(Ordering::SeqCst);
            let expected = if stage == 0 {
                SECRET.into()
            } else {
                format!("phase-{}", stage + 1)
            };
            if stage >= steps || checkpoint.expose_secret() != expected {
                return Err(UploadError::CheckpointInvalid);
            }
            if stage + 1 < steps {
                return Ok(UploadStep::Commit(SecretString::from(format!(
                    "phase-{}",
                    stage + 2
                ))));
            }
        }
        if self.conflict_commit.load(Ordering::SeqCst) {
            return Err(UploadError::Conflict);
        }
        if self.handoff.load(Ordering::SeqCst) {
            let (current, backup) = self.handoff_nodes(request);
            let mut state = self.state.lock().unwrap();
            state.committed = Some(current.clone());
            state.backup = Some(backup.clone());
            return Ok(UploadStep::HandoffComplete { current, backup });
        }
        let node = Self::node(request);
        self.state.lock().unwrap().committed = Some(node.clone());
        Ok(UploadStep::Complete(node))
    }
    async fn reconcile_upload(
        &self,
        request: &UploadRequest,
        checkpoint: Option<&SecretString>,
        _: &CancellationToken,
    ) -> UploadResult<Reconciliation> {
        self.probe.check();
        let mut state = self.state.lock().unwrap();
        state.reconciliations += 1;
        if self.reconciliation_uncertain.load(Ordering::SeqCst) {
            return Err(UploadError::Uncertain);
        }
        state.reconciliation_had_checkpoint =
            checkpoint.is_some_and(|value| value.expose_secret() == SECRET);
        if self.require_reconcile_checkpoint.load(Ordering::SeqCst)
            && !state.reconciliation_had_checkpoint
        {
            return Err(UploadError::CheckpointInvalid);
        }
        Ok(match &state.committed {
            Some(current)
                if state.backup.is_some()
                    && hex::encode(Sha256::digest(&state.data)) == request.sha256 =>
            {
                Reconciliation::HandoffCommitted {
                    current: current.clone(),
                    backup: state.backup.clone().unwrap(),
                }
            }
            Some(node) if hex::encode(Sha256::digest(&state.data)) == request.sha256 => {
                Reconciliation::Committed(node.clone())
            }
            Some(_) => Reconciliation::Conflict,
            None => Reconciliation::Uncommitted,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_upload_requests_keep_their_distinct_operation_ids() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    let journal = journal(&temp.path().join("journal"), &probe);
    let first = enqueue(&journal, "Saved.txt");
    let second = enqueue(&journal, "Saved.txt");
    assert_ne!(first, second);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault,
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(
        *provider.operation_begins.lock().unwrap(),
        vec![first.to_string(), second.to_string()]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_commit_deadline_preserves_checkpoint_and_payload_for_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    let journal = journal(&temp.path().join("journal"), &probe);
    let id = enqueue(&journal, "Saved.txt");
    provider.deferred.store(true, Ordering::SeqCst);
    provider.commit_timeout_ms.store(10, Ordering::SeqCst);
    provider.commit_delay_ms.store(u64::MAX, Ordering::SeqCst);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault,
        CancellationToken::new(),
    );
    let result = tokio::time::timeout(Duration::from_secs(2), worker.run_once())
        .await
        .expect("worker ignored the provider commit deadline")
        .unwrap()
        .unwrap();
    assert_eq!(result.state, UploadState::VerifyRequired);
    assert!(
        journal
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .session_key
            .is_some()
    );
    assert!(provider.state.lock().unwrap().committed.is_none());
    assert_local(&journal, id);
    provider.commit_delay_ms.store(0, Ordering::SeqCst);
    journal.lock().unwrap().request_retry(id).unwrap();
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(provider.state.lock().unwrap().begins, 1);
    assert_local(&journal, id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_inspection_deadline_preserves_uncertain_upload_without_replay() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    let journal = journal(&temp.path().join("journal"), &probe);
    let id = enqueue(&journal, "Saved.txt");
    provider.deferred.store(true, Ordering::SeqCst);
    provider.commit_timeout_ms.store(10, Ordering::SeqCst);
    provider.commit_delay_ms.store(u64::MAX, Ordering::SeqCst);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault,
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    let checkpoint = journal.lock().unwrap().get(id).unwrap().session_key;
    assert!(checkpoint.is_some());
    provider.commit_delay_ms.store(0, Ordering::SeqCst);
    provider.inspection_timeout_ms.store(10, Ordering::SeqCst);
    provider.inspection_pending.store(true, Ordering::SeqCst);
    provider
        .reconciliation_uncertain
        .store(true, Ordering::SeqCst);
    journal.lock().unwrap().request_retry(id).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), worker.run_once())
        .await
        .expect("worker ignored the provider inspection deadline")
        .unwrap()
        .unwrap();
    assert_eq!(result.state, UploadState::VerifyRequired);
    assert_eq!(
        journal.lock().unwrap().get(id).unwrap().session_key,
        checkpoint
    );
    assert_eq!(provider.state.lock().unwrap().begins, 1);
    assert!(provider.state.lock().unwrap().committed.is_none());
    assert_local(&journal, id);
    provider.inspection_pending.store(false, Ordering::SeqCst);
    journal.lock().unwrap().request_retry(id).unwrap();
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(provider.state.lock().unwrap().begins, 1);
    assert_local(&journal, id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn staged_replacement_persists_a_checkpoint_before_each_commit() {
    for steps in [2, 4] {
        let temp = tempfile::tempdir().unwrap();
        let (probe, provider, vault) = fixture();
        let journal = journal(&temp.path().join("journal"), &probe);
        let id = enqueue(&journal, "Saved.txt");
        provider.deferred.store(true, Ordering::SeqCst);
        provider.staged_commits.store(true, Ordering::SeqCst);
        provider.staged_commit_steps.store(steps, Ordering::SeqCst);
        let worker = TransferWorker::new(
            journal.clone(),
            provider.clone(),
            vault.clone(),
            CancellationToken::new(),
        );
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            UploadState::Uploaded
        );
        assert_eq!(provider.commits.load(Ordering::SeqCst), steps);
        assert_eq!(
            journal.lock().unwrap().get(id).unwrap().state,
            UploadState::Uploaded
        );
    }
}
fn journal(root: &Path, probe: &LockProbe) -> Arc<Mutex<UploadJournal>> {
    let result = Arc::new(Mutex::new(
        UploadJournal::open(root, "fixture", 1024 * 1024).unwrap(),
    ));
    probe.attach(&result);
    result
}
fn enqueue(j: &Arc<Mutex<UploadJournal>>, name: &str) -> uuid::Uuid {
    enqueue_data(j, name, DATA)
}
fn enqueue_data(j: &Arc<Mutex<UploadJournal>>, name: &str, data: &[u8]) -> uuid::Uuid {
    j.lock()
        .unwrap()
        .enqueue(
            Scope {
                account: "fixture".into(),
                provider: "onedrive".into(),
                collection: "drive".into(),
            },
            UploadIntent::Create {
                parent: "root".into(),
                name: name.into(),
            },
            data,
        )
        .unwrap()
        .id
}
fn assert_local(j: &Arc<Mutex<UploadJournal>>, id: uuid::Uuid) {
    let mut data = vec![];
    j.lock()
        .unwrap()
        .payload(id)
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    assert_eq!(data, DATA);
}
fn fixture() -> (Arc<LockProbe>, Arc<Provider>, Arc<Vault>) {
    let probe = Arc::new(LockProbe::default());
    let p = Arc::new(Provider::new(probe.clone()));
    let v = Arc::new(Vault {
        probe: probe.clone(),
        ..Default::default()
    });
    (probe, p, v)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn staged_two_id_receipt_is_reserved_before_network_and_reconciled_after_loss() {
    staged_two_id_receipt(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trash_backed_two_id_receipt_survives_lost_response() {
    staged_two_id_receipt(true).await;
}

async fn staged_two_id_receipt(trash: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, provider, vault) = fixture();
    provider.handoff.store(true, Ordering::SeqCst);
    provider.trash_handoff.store(trash, Ordering::SeqCst);
    provider.lose_success.store(true, Ordering::SeqCst);
    let first_journal = journal(&root, &probe);
    let upload = {
        let mut journal = first_journal.lock().unwrap();
        let working = journal
            .create_working(
                Scope {
                    account: "fixture".into(),
                    provider: "fixture".into(),
                    collection: "drive".into(),
                },
                Node {
                    package: false,
                    id: "old-item".into(),
                    parent_id: Some("root".into()),
                    name: "Saved.txt".into(),
                    kind: NodeKind::File,
                    size: 3,
                    modified_unix: 0,
                    etag: Some("old-tag".into()),
                    content_version: Some("old-content".into()),
                    target: None,
                },
                false,
                b"old".as_slice(),
            )
            .unwrap();
        journal.write_working(working.id, 0, DATA).unwrap();
        journal.seal_working(working.id).unwrap().unwrap()
    };
    // Simulate process death after claiming the upload but before the worker
    // could reserve either identity or contact the provider.
    first_journal.lock().unwrap().claim_next().unwrap().unwrap();
    drop(first_journal);
    let journal = journal(&root, &probe);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Pending
    );
    assert_eq!(provider.state.lock().unwrap().begins, 0);
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert!(provider.reserved_at_begin.load(Ordering::SeqCst));
    drop(worker);
    drop(journal);
    let journal = self::journal(&root, &probe);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault,
        CancellationToken::new(),
    );
    {
        let mut journal = journal.lock().unwrap();
        journal.request_retry(upload.id).unwrap();
    }
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    let journal = journal.lock().unwrap();
    let current = journal
        .namespace_by_remote(&upload.scope, "staged-old-item")
        .unwrap()
        .unwrap();
    let backup = journal
        .namespace_by_remote(&upload.scope, "old-item")
        .unwrap()
        .unwrap();
    assert_eq!(current.node.id, "old-item");
    assert!(backup.unlinked);
    assert!(backup.remote_owned);
    if trash {
        assert_eq!(
            backup.remote.as_ref().unwrap().parent_id.as_deref(),
            Some("trash-root")
        );
        assert_eq!(backup.remote.as_ref().unwrap().name, "Saved.txt");
        assert_eq!(backup.node.name, format!("recovery-{}.txt", upload.id));
    }
    assert_eq!(journal.get(upload.id).unwrap().state, UploadState::Uploaded);
    assert_eq!(provider.state.lock().unwrap().begins, 1);
    assert_eq!(provider.state.lock().unwrap().reconciliations, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepared_identity_survives_a_lost_session_start_response() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, p, v) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue(&j, "Saved.txt");
    p.prepare_once.store(true, Ordering::SeqCst);
    p.fail_inspect_once.store(true, Ordering::SeqCst);

    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    let record = j.lock().unwrap().get(id).unwrap();
    assert_eq!(record.transferred_bytes, 0);
    assert!(record.session_key.is_some());
    assert_eq!(p.state.lock().unwrap().begins, 1);
    assert_eq!(p.state.lock().unwrap().inspections, 1);
    assert!(p.state.lock().unwrap().offsets.is_empty());
    assert_eq!(
        v.values
            .lock()
            .unwrap()
            .get(&format!("upload/{id}"))
            .unwrap()
            .expose_secret(),
        SECRET
    );

    drop(worker);
    drop(j);
    let j = journal(&root, &probe);
    j.lock().unwrap().request_retry(id).unwrap();
    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    let state = p.state.lock().unwrap();
    assert_eq!(state.begins, 1);
    assert_eq!(state.inspections, 2);
    assert_eq!(state.offsets, [0, 4, 8]);
    drop(state);
    assert!(v.values.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepared_identity_is_available_when_a_lost_session_is_reconciled() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, p, v) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue_data(&j, "Empty.txt", &[]);
    p.prepare_once.store(true, Ordering::SeqCst);
    p.complete_on_inspect_once.store(true, Ordering::SeqCst);
    p.require_reconcile_checkpoint.store(true, Ordering::SeqCst);

    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    drop(worker);
    drop(j);

    let j = journal(&root, &probe);
    j.lock().unwrap().request_retry(id).unwrap();
    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    let state = p.state.lock().unwrap();
    assert_eq!(state.begins, 1);
    assert_eq!(state.inspections, 2);
    assert_eq!(state.reconciliations, 1);
    assert!(state.reconciliation_had_checkpoint);
    assert!(state.offsets.is_empty());
    drop(state);
    assert!(v.values.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verification_can_restart_a_gone_session_with_the_same_prepared_identity() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, p, v) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue(&j, "Saved.txt");
    p.fail_offset_once.store(4, Ordering::SeqCst);

    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    p.restart_prepare_once.store(true, Ordering::SeqCst);
    j.lock().unwrap().request_retry(id).unwrap();
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    let state = p.state.lock().unwrap();
    assert_eq!(state.begins, 1);
    assert_eq!(state.inspections, 2);
    assert_eq!(state.offsets, [0, 4, 4, 8]);
    assert_eq!(state.data, DATA);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_upload_resumes_from_remote_offset_after_journal_restart() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, p, v) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue(&j, "Saved.txt");
    p.fail_offset_once.store(4, Ordering::SeqCst);
    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert_eq!(j.lock().unwrap().get(id).unwrap().transferred_bytes, 4);
    for entry in std::fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            assert!(
                !std::fs::read(path)
                    .unwrap()
                    .windows(b"PRIVATE-CHECKPOINT".len())
                    .any(|b| b == b"PRIVATE-CHECKPOINT")
            );
        }
    }
    drop(worker);
    drop(j);
    let j = journal(&root, &probe);
    j.lock().unwrap().request_retry(id).unwrap();
    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    {
        let state = p.state.lock().unwrap();
        assert_eq!(state.begins, 1);
        assert_eq!(state.inspections, 1);
        assert_eq!(state.offsets, [0, 4, 4, 8]);
        assert_eq!(state.data, DATA);
    }
    assert_local(&j, id);
    assert_eq!(
        j.lock().unwrap().get(id).unwrap().transferred_bytes,
        DATA.len() as u64
    );
    assert!(v.values.lock().unwrap().is_empty());
    assert!(worker.run_once().await.unwrap().is_none());
}

#[tokio::test]
async fn empty_checkpoint_reconciles_success_or_conflict_without_reuploading() {
    for competing in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let (probe, p, v) = fixture();
        let j = journal(&temp.path().join("journal"), &probe);
        let id = enqueue(&j, "Saved.txt");
        p.lose_success.store(true, Ordering::SeqCst);
        let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            UploadState::VerifyRequired
        );
        v.values
            .lock()
            .unwrap()
            .insert(format!("upload/{id}"), SecretString::from(""));
        if competing {
            p.state.lock().unwrap().data = b"competing version".to_vec();
        }
        j.lock().unwrap().request_retry(id).unwrap();
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            if competing {
                UploadState::Conflict
            } else {
                UploadState::Uploaded
            }
        );
        assert_eq!(p.state.lock().unwrap().begins, 1);
        assert_eq!(p.state.lock().unwrap().reconciliations, 1);
        assert_local(&j, id);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_success_response_is_reconciled_without_uploading_twice() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, p, v) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue(&j, "Saved.txt");
    v.values.lock().unwrap().insert(
        "unrelated-credential".into(),
        SecretString::from("do-not-touch"),
    );
    p.lose_success.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    drop(worker);
    drop(j);
    let j = journal(&root, &probe);
    j.lock().unwrap().request_retry(id).unwrap();
    let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    {
        let state = p.state.lock().unwrap();
        assert_eq!(state.begins, 1);
        assert_eq!(state.reconciliations, 1);
        assert_eq!(state.offsets, [0, 4, 8]);
    }
    assert_local(&j, id);
    assert_eq!(v.values.lock().unwrap().len(), 1);
    assert!(
        v.values
            .lock()
            .unwrap()
            .contains_key("unrelated-credential")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sealed_stream_saves_checkpoint_and_reconciles_lost_receipt_without_resending() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, provider, vault) = fixture();
    provider.stream.store(true, Ordering::SeqCst);
    provider.lose_success.store(true, Ordering::SeqCst);
    let first = journal(&root, &probe);
    let id = enqueue(&first, "stream.bin");
    let worker = TransferWorker::new(
        first.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert_eq!(provider.streams.load(Ordering::SeqCst), 1);
    drop(worker);
    drop(first);
    let restarted = journal(&root, &probe);
    restarted.lock().unwrap().request_retry(id).unwrap();
    let worker = TransferWorker::new(
        restarted.clone(),
        provider.clone(),
        vault,
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(provider.streams.load(Ordering::SeqCst), 1);
    assert_eq!(provider.state.lock().unwrap().reconciliations, 1);
    assert_local(&restarted, id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streamed_content_receipt_is_persisted_before_registration_and_reconciles() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, provider, vault) = fixture();
    provider.stream.store(true, Ordering::SeqCst);
    provider.stream_staged.store(true, Ordering::SeqCst);
    provider.lose_success.store(true, Ordering::SeqCst);
    let first = journal(&root, &probe);
    let id = enqueue(&first, "streamed-phase.bin");
    let worker = TransferWorker::new(
        first.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert_eq!(provider.streams.load(Ordering::SeqCst), 1);
    drop(worker);
    drop(first);
    let restarted = journal(&root, &probe);
    restarted.lock().unwrap().request_retry(id).unwrap();
    let worker = TransferWorker::new(
        restarted.clone(),
        provider.clone(),
        vault,
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(provider.streams.load(Ordering::SeqCst), 1);
    assert_eq!(provider.state.lock().unwrap().reconciliations, 1);
    assert_local(&restarted, id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uncertain_committed_session_is_reconciled_without_uploading_twice() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    let journal = journal(&temp.path().join("journal"), &probe);
    let id = enqueue(&journal, "Saved.txt");
    provider.lose_success.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault,
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    journal.lock().unwrap().request_retry(id).unwrap();
    provider
        .uncertain_inspect_when_committed
        .store(true, Ordering::SeqCst);
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    let state = provider.state.lock().unwrap();
    assert_eq!(state.begins, 1);
    assert_eq!(state.reconciliations, 1);
    assert_eq!(state.offsets, [0, 4, 8]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_bytes_are_uploaded_until_the_checkpoint_is_saved_and_lost_save_replies_recover() {
    for written in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("journal");
        let (probe, p, v) = fixture();
        let j = journal(&root, &probe);
        let id = enqueue(&j, "Saved.txt");
        v.fail_save.store(!written, Ordering::SeqCst);
        v.save_then_fail.store(written, Ordering::SeqCst);
        let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
        let result = worker.run_once().await.unwrap().unwrap();
        assert_eq!(result.state, UploadState::VerifyRequired);
        assert!(!result.issue.unwrap().contains("PRIVATE"));
        assert!(p.state.lock().unwrap().offsets.is_empty());
        assert!(j.lock().unwrap().get(id).unwrap().session_key.is_none());
        drop(worker);
        drop(j);
        let j = journal(&root, &probe);
        j.lock().unwrap().request_retry(id).unwrap();
        v.fail_save.store(false, Ordering::SeqCst);
        let worker = TransferWorker::new(j.clone(), p.clone(), v.clone(), CancellationToken::new());
        let result = worker.run_once().await.unwrap().unwrap();
        if written {
            assert_eq!(result.state, UploadState::Uploaded);
            assert_eq!(p.state.lock().unwrap().begins, 1);
        } else {
            assert_eq!(result.state, UploadState::Pending);
            assert_eq!(
                worker.run_once().await.unwrap().unwrap().state,
                UploadState::Uploaded
            );
            assert_eq!(p.state.lock().unwrap().begins, 2);
        }
        assert_local(&j, id);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mutation_free_preflight_restarts_only_when_no_checkpoint_was_ever_recorded() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    let journal = journal(&temp.path().join("never-recorded"), &probe);
    let id = enqueue(&journal, "New.txt");
    provider.mutation_free_begin.store(true, Ordering::SeqCst);
    provider
        .require_reconcile_checkpoint
        .store(true, Ordering::SeqCst);
    provider.prepare_once.store(true, Ordering::SeqCst);
    vault.fail_save.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert!(
        journal
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .session_key
            .is_none()
    );
    vault.fail_save.store(false, Ordering::SeqCst);
    journal.lock().unwrap().request_retry(id).unwrap();
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Pending
    );
    assert_eq!(provider.state.lock().unwrap().reconciliations, 0);
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );

    let (probe, provider, vault) = fixture();
    let journal = self::journal(&temp.path().join("checkpoint-lost"), &probe);
    let id = enqueue(&journal, "Old.txt");
    provider.mutation_free_begin.store(true, Ordering::SeqCst);
    provider
        .require_reconcile_checkpoint
        .store(true, Ordering::SeqCst);
    provider.prepare_once.store(true, Ordering::SeqCst);
    provider.fail_inspect_once.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert!(
        journal
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .session_key
            .is_some()
    );
    vault.values.lock().unwrap().clear();
    journal.lock().unwrap().request_retry(id).unwrap();
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert_eq!(provider.state.lock().unwrap().begins, 1);
    assert_eq!(provider.state.lock().unwrap().reconciliations, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn durable_backoff_leaves_independent_files_eligible() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, p, v) = fixture();
    let j = journal(&temp.path().join("journal"), &probe);
    let first = enqueue(&j, "First.txt");
    let second = enqueue(&j, "Second.txt");
    p.fail_begin_once.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(j.clone(), p, v, CancellationToken::new());
    assert_eq!(worker.run_once().await.unwrap().unwrap().id, first);
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(result.id, second);
    assert_eq!(result.state, UploadState::Uploaded);
    assert_eq!(
        j.lock().unwrap().get(first).unwrap().state,
        UploadState::VerifyRequired
    );
    assert!(j.lock().unwrap().get(first).unwrap().retry_at > 0);
    assert_local(&j, first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_transfer_progress_is_not_success_when_the_conditional_commit_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, p, v) = fixture();
    let j = journal(&temp.path().join("journal"), &probe);
    let id = enqueue(&j, "Saved.txt");
    p.deferred.store(true, Ordering::SeqCst);
    p.conflict_commit.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(j.clone(), p.clone(), v, CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Conflict
    );
    let record = j.lock().unwrap().get(id).unwrap();
    assert_eq!(record.transferred_bytes, DATA.len() as u64);
    assert!(record.remote.is_none());
    assert!(p.state.lock().unwrap().committed.is_none());
    assert!(j.lock().unwrap().prune_uploaded_payload(id).is_err());
    assert_local(&j, id);
    assert!(worker.run_once().await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_releases_a_stalled_transfer_and_preserves_local_data() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, p, v) = fixture();
    let j = journal(&temp.path().join("journal"), &probe);
    let id = enqueue(&j, "Saved.txt");
    p.pause_offset.store(0, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    let worker = Arc::new(TransferWorker::new(j.clone(), p.clone(), v, cancel.clone()));
    let running = {
        let worker = worker.clone();
        tokio::spawn(async move { worker.run_once().await })
    };
    tokio::time::timeout(Duration::from_secs(2), p.entered.notified())
        .await
        .unwrap();
    assert_eq!(
        j.try_lock().unwrap().get(id).unwrap().state,
        UploadState::Uploading
    );
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result.state, UploadState::VerifyRequired);
    assert_local(&j, id);
    assert!(p.state.lock().unwrap().data.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_secret_cleanup_does_not_undo_a_durable_upload_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, p, v) = fixture();
    let j = journal(&temp.path().join("journal"), &probe);
    let id = enqueue(&j, "Saved.txt");
    v.fail_remove.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(j.clone(), p, v.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert!(j.lock().unwrap().get(id).unwrap().remote.is_some());
    assert_eq!(v.values.lock().unwrap().len(), 1);
    assert_local(&j, id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saving_again_during_a_transfer_preserves_both_generations_through_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, provider, vault) = fixture();
    let j = journal(&root, &probe);
    let working = {
        let mut j = j.lock().unwrap();
        let node = Node {
            package: false,
            id: String::new(),
            parent_id: Some("root".into()),
            name: "Saved.txt".into(),
            kind: NodeKind::File,
            size: 0,
            modified_unix: 0,
            etag: None,
            content_version: None,
            target: None,
        };
        let w = j
            .create_working(
                Scope {
                    account: "fixture".into(),
                    provider: "onedrive".into(),
                    collection: "drive".into(),
                },
                node,
                true,
                &b""[..],
            )
            .unwrap();
        j.write_working(w.id, 0, DATA).unwrap();
        j.seal_working(w.id).unwrap();
        w
    };
    provider.pause_offset.store(4, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    let worker = TransferWorker::new(j.clone(), provider.clone(), vault.clone(), cancel.clone());
    let upload = tokio::spawn(async move { worker.run_once().await });
    tokio::time::timeout(Duration::from_secs(2), provider.entered.notified())
        .await
        .unwrap();
    let second = {
        let mut j = j.lock().unwrap();
        j.write_working(working.id, 0, b"newer-edit").unwrap();
        j.seal_working(working.id).unwrap().unwrap()
    };
    assert_eq!(provider.state.lock().unwrap().data, b"abcd");
    cancel.cancel();
    upload.await.unwrap().unwrap();
    drop(j);
    let j = journal(&root, &probe);
    provider.pause_offset.store(u64::MAX, Ordering::SeqCst);
    let worker = TransferWorker::new(j.clone(), provider.clone(), vault, CancellationToken::new());
    // Explicit retry retains the existing verification requirement and session.
    {
        let mut j = j.lock().unwrap();
        let first = j.list(0, 100).unwrap()[0].id;
        j.request_retry(first).unwrap();
    }
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(provider.state.lock().unwrap().data, DATA);
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_eq!(provider.state.lock().unwrap().data, b"newer-edit");
    let j = j.lock().unwrap();
    assert_eq!(j.get(second.id).unwrap().state, UploadState::Uploaded);
    assert_eq!(j.read_working(working.id, 0, 100).unwrap(), b"newer-edit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_session_keeps_uncertain_commit_and_local_bytes_until_verified_after_sign_in() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, provider, vault) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue(&j, "Saved.txt");
    provider.lose_success.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(
        j.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    let checkpoint = j.lock().unwrap().get(id).unwrap().session_key;
    assert!(checkpoint.is_some());
    j.lock().unwrap().request_retry(id).unwrap();
    provider
        .reject_inspection_session
        .store(true, Ordering::SeqCst);
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(result.state, UploadState::Failed);
    assert_eq!(
        result.issue.as_deref(),
        Some(ProviderError::Authentication.to_string().as_str())
    );
    assert_local(&j, id);
    assert_eq!(j.lock().unwrap().get(id).unwrap().session_key, checkpoint);
    assert!(vault.load(&format!("upload/{id}")).await.unwrap().is_some());
    assert!(
        worker.run_once().await.unwrap().is_none(),
        "rejected sessions must not spin"
    );
    drop(worker);
    drop(j);
    let j = journal(&root, &probe);
    assert_local(&j, id);
    j.lock().unwrap().request_retry(id).unwrap();
    assert_eq!(j.lock().unwrap().get(id).unwrap().session_key, checkpoint);
    provider
        .reject_inspection_session
        .store(false, Ordering::SeqCst);
    let worker = TransferWorker::new(
        j.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
    assert_local(&j, id);
    assert!(vault.load(&format!("upload/{id}")).await.unwrap().is_none());
    let state = provider.state.lock().unwrap();
    assert_eq!(state.begins, 1);
    assert_eq!(state.offsets, [0, 4, 8]);
    assert_eq!(state.reconciliations, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn storage_refusal_keeps_checkpoint_and_exports_bytes_until_explicit_verified_retry() {
    for (mode, error) in [
        (1, UploadError::Quota),
        (2, UploadError::InsufficientStorage),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("journal");
        let (probe, provider, vault) = fixture();
        let j = journal(&root, &probe);
        let id = enqueue(&j, "Saved.txt");
        provider.lose_success.store(true, Ordering::SeqCst);
        let worker = TransferWorker::new(
            j.clone(),
            provider.clone(),
            vault.clone(),
            CancellationToken::new(),
        );
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            UploadState::VerifyRequired
        );
        let checkpoint = j.lock().unwrap().get(id).unwrap().session_key;
        assert!(checkpoint.is_some());
        j.lock().unwrap().request_retry(id).unwrap();
        provider
            .storage_inspection_error
            .store(mode, Ordering::SeqCst);
        let result = worker.run_once().await.unwrap().unwrap();
        assert_eq!(result.state, UploadState::Failed);
        assert_eq!(result.issue.as_deref(), Some(error.to_string().as_str()));
        assert_eq!(j.lock().unwrap().get(id).unwrap().session_key, checkpoint);
        assert!(vault.load(&format!("upload/{id}")).await.unwrap().is_some());
        assert!(worker.run_once().await.unwrap().is_none());
        let source = j.lock().unwrap().local_export_source(id).unwrap();
        let export = temp.path().join("recovered.txt");
        let receipt = source
            .copy_to(&export, &CancellationToken::new(), |_| {})
            .unwrap();
        assert_eq!(receipt.operation, id);
        assert_eq!(std::fs::read(&export).unwrap(), DATA);
        assert_eq!(
            j.lock().unwrap().get(id).unwrap().state,
            UploadState::Failed
        );
        drop(worker);
        drop(j);
        let j = journal(&root, &probe);
        assert_local(&j, id);
        let worker = TransferWorker::new(
            j.clone(),
            provider.clone(),
            vault.clone(),
            CancellationToken::new(),
        );
        provider.storage_inspection_error.store(0, Ordering::SeqCst);
        assert!(
            worker.run_once().await.unwrap().is_none(),
            "storage becoming available is not user consent to retry"
        );
        j.lock().unwrap().request_retry(id).unwrap();
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            UploadState::Uploaded
        );
        assert!(vault.load(&format!("upload/{id}")).await.unwrap().is_none());
        assert_local(&j, id);
        let state = provider.state.lock().unwrap();
        assert_eq!(state.begins, 1);
        assert_eq!(state.offsets, [0, 4, 8]);
        assert_eq!(state.reconciliations, 1);
    }
}

async fn receive_graph_request(
    listener: &tokio::net::TcpListener,
    expected: &str,
) -> (tokio::net::TcpStream, String, Vec<u8>) {
    receive_bounded_graph_request(listener, expected, 8191).await
}

async fn receive_bounded_graph_request(
    listener: &tokio::net::TcpListener,
    expected: &str,
    maximum: usize,
) -> (tokio::net::TcpStream, String, Vec<u8>) {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(8), async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            assert!(bytes.len() < 8192);
            bytes.push(socket.read_u8().await.unwrap());
        }
        assert!(
            bytes.starts_with(expected.as_bytes()),
            "unexpected transfer request at {expected}"
        );
        let headers = String::from_utf8(bytes).unwrap().to_ascii_lowercase();
        let length = headers
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length: ")
                    .map(|v| v.parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        assert!(length <= maximum);
        let mut payload = vec![0; length];
        socket.read_exact(&mut payload).await.unwrap();
        (socket, headers, payload)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn onedrive_personal_lost_commit_rechecks_bytes_after_journal_reopen() {
    use tokio::io::AsyncWriteExt;
    for (remote, expected, collision) in [
        ("abcdefghij", UploadState::Uploaded, false),
        ("abcdefghik", UploadState::Conflict, false),
        ("abcdefghik", UploadState::Conflict, true),
    ] {
        assert_eq!(remote.len(), DATA.len());
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("journal");
        let (probe, _, vault) = fixture();
        let j = journal(&root, &probe);
        let id = j
            .lock()
            .unwrap()
            .enqueue(
                Scope {
                    account: "fixture".into(),
                    provider: "onedrive".into(),
                    collection: "personal".into(),
                },
                UploadIntent::Replace {
                    item: "report".into(),
                    expected_etag: "\"v1\"".into(),
                },
                DATA,
            )
            .unwrap()
            .id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = || {
            Arc::new(
                cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint)
                    .unwrap(),
            )
        };
        let server_endpoint = endpoint.clone();
        let server = tokio::spawn(async move {
            let item = "GET /v1.0/drives/personal/items/report ";
            let check = "GET /v1.0/drives/personal/items/report?%24select=";
            let session = format!("{server_endpoint}stage");
            let metadata = |etag: &str| {
                serde_json::json!({
                    "id":"report", "name":"report.txt", "file":{}, "size":DATA.len(), "eTag":etag,
                    "parentReference":{"driveId":"personal","id":"folder"},
                    "@microsoft.graph.downloadUrl":format!("{server_endpoint}bytes")
                })
                .to_string()
            };
            let original = metadata("\"v1\"");
            let updated = metadata("\"v2\"");
            let opened = serde_json::json!({"uploadUrl":session,"expirationDateTime":"2099-01-01T00:00:00Z"}).to_string();
            let staged = r#"{"expirationDateTime":"2099-01-01T00:00:00Z","nextExpectedRanges":[]}"#;
            let drive = r#"{"id":"personal","name":"Documents","driveType":"personal"}"#;
            let commit = "PUT /v1.0/drives/personal/items/folder:/report.txt ";
            for (method, status, body) in [
                (check, 200, original.as_str()),
                (
                    "POST /v1.0/drives/personal/items/report/createUploadSession ",
                    200,
                    opened.as_str(),
                ),
                (check, 200, &original),
                ("PUT /v1.0/stage ", 202, staged),
                ("GET /v1.0/drives/personal ", 200, drive),
                (check, 200, &original),
                (commit, 0, ""),
                ("GET /v1.0/stage ", 404, "{}"),
                (item, 200, &updated),
                (item, 200, &updated),
                ("GET /v1.0/bytes ", 206, remote),
                (item, 200, &updated),
                (item, 200, &updated),
            ] {
                let (mut socket, headers, payload) = receive_graph_request(&listener, method).await;
                if method == commit {
                    assert!(headers.contains("if-match: \"v1\""));
                    let request: serde_json::Value = serde_json::from_slice(&payload).unwrap();
                    assert!(request["@microsoft.graph.sourceUrl"] == session);
                    // The server received the complete conditional PUT. Lose the response.
                    drop(socket);
                    continue;
                }
                if method == "PUT /v1.0/stage " {
                    assert_eq!(payload, DATA);
                }
                if method.contains("/stage ") || status == 206 {
                    assert!(!headers.contains("authorization:"));
                }
                let range = if status == 206 {
                    assert!(headers.contains("range: bytes=0-9"));
                    "Content-Range: bytes 0-9/10\r\n"
                } else {
                    ""
                };
                let response = format!(
                    "HTTP/1.1 {status} Test\r\n{range}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            listener
        });
        let worker =
            TransferWorker::new(j.clone(), graph(), vault.clone(), CancellationToken::new());
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            UploadState::VerifyRequired
        );
        assert_local(&j, id);
        drop(worker);
        drop(j);
        let reopened = journal(&root, &probe);
        assert!(
            reopened
                .lock()
                .unwrap()
                .get(id)
                .unwrap()
                .session_key
                .is_some()
        );
        reopened.lock().unwrap().request_retry(id).unwrap();
        let worker = TransferWorker::new(
            reopened.clone(),
            graph(),
            vault.clone(),
            CancellationToken::new(),
        );
        let result = tokio::time::timeout(Duration::from_secs(10), worker.run_once())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(result.state, expected);
        let listener = server.await.unwrap();
        let record = reopened.lock().unwrap().get(id).unwrap();
        assert_eq!(record.state, expected);
        if expected == UploadState::Conflict {
            let export = temp.path().join("recovered");
            let source = reopened.lock().unwrap().local_export_source(id).unwrap();
            source
                .copy_to(&export, &CancellationToken::new(), |_| {})
                .unwrap();
            assert_eq!(std::fs::read(export).unwrap(), DATA);
            assert!(record.remote.is_none());
        } else {
            assert_eq!(record.remote.unwrap().etag.as_deref(), Some("\"v2\""));
        }
        assert!(worker.run_once().await.unwrap().is_none());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
        if expected == UploadState::Conflict {
            drop(worker);
            let copy_id = {
                let mut queue = reopened.lock().unwrap();
                let copy = queue
                    .keep_both(id, "folder".into(), "recovered.txt".into())
                    .unwrap();
                assert_eq!(copy.scope, record.scope);
                assert_eq!(copy.state, UploadState::Pending);
                assert_eq!(
                    copy.intent,
                    UploadIntent::Create {
                        parent: "folder".into(),
                        name: "recovered.txt".into()
                    }
                );
                assert_eq!(queue.get(id).unwrap().state, UploadState::Resolved);
                assert!(queue.local_export_source(id).is_err());
                let mut bytes = vec![];
                queue
                    .payload(copy.id)
                    .unwrap()
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert_eq!(bytes, DATA);
                copy.id
            };
            drop(reopened);
            let server = tokio::spawn(serve_personal_copy(
                listener,
                endpoint.clone(),
                remote,
                collision,
            ));
            let delivery = journal(&root, &probe);
            let worker = TransferWorker::new(
                delivery.clone(),
                graph(),
                vault.clone(),
                CancellationToken::new(),
            );
            let sent = tokio::time::timeout(Duration::from_secs(10), worker.run_once())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let copy_state = if collision {
                UploadState::Conflict
            } else {
                UploadState::Uploaded
            };
            assert_eq!(sent.state, copy_state);
            drop(worker);
            drop(delivery);

            let final_queue = journal(&root, &probe);
            let copy = final_queue.lock().unwrap().get(copy_id).unwrap();
            assert_eq!(copy.state, copy_state);
            assert_eq!(copy.scope, record.scope);
            if collision {
                assert!(copy.remote.is_none());
                let export = temp.path().join("collision-export");
                let source = final_queue
                    .lock()
                    .unwrap()
                    .local_export_source(copy_id)
                    .unwrap();
                source
                    .copy_to(&export, &CancellationToken::new(), |_| {})
                    .unwrap();
                assert_eq!(std::fs::read(export).unwrap(), DATA);
            } else {
                assert_eq!(copy.remote.unwrap().id, "rescued");
                // The journal can retain a reference after the worker removes
                // the completed checkpoint from the test vault.
                assert!(
                    vault
                        .load(&format!("upload/{copy_id}"))
                        .await
                        .unwrap()
                        .is_none()
                );
            }
            assert_eq!(
                final_queue.lock().unwrap().get(id).unwrap().state,
                UploadState::Resolved
            );
            let worker = TransferWorker::new(final_queue, graph(), vault, CancellationToken::new());
            assert!(worker.run_once().await.unwrap().is_none());

            use cirrove_core::ReadProvider;
            let reader = graph();
            let cancel = CancellationToken::new();
            for (item, name, etag, expected) in [
                ("report", "report.txt", r#""v2""#, remote.as_bytes()),
                (
                    "rescued",
                    "recovered.txt",
                    r#""copy-v1""#,
                    if collision { b"other-file" } else { DATA },
                ),
            ] {
                let node = reader.node(&record.scope, item, &cancel).await.unwrap();
                assert_eq!(node.id, item);
                assert_eq!(node.name, name);
                assert_eq!(node.etag.as_deref(), Some(etag));
                assert_eq!(node.parent_id.as_deref(), Some("folder"));
                assert_eq!(node.size, expected.len() as u64);
                let bytes = reader
                    .read_range(&record.scope, &node, 0, 10, &cancel)
                    .await
                    .unwrap();
                assert_eq!(bytes, expected);
            }
            let listener = server.await.unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(50), listener.accept())
                    .await
                    .is_err()
            );
        }
    }
}

// Read the copy back from the actual upload body. The remote edit remains
// distinct even though both versions are ten bytes long.
async fn serve_personal_copy(
    listener: tokio::net::TcpListener,
    endpoint: String,
    remote: &'static str,
    collision: bool,
) -> tokio::net::TcpListener {
    use tokio::io::AsyncWriteExt;
    let metadata = |id: &str, name: &str, etag: &str| {
        serde_json::json!({
            "id":id,"name":name,"eTag":etag,"file":{},"size":10,
            "parentReference":{"driveId":"personal","id":"folder"},
            "@microsoft.graph.downloadUrl":format!("{endpoint}read-{id}")
        })
        .to_string()
    };
    let original = metadata("report", "report.txt", r#""v2""#);
    let rescued = metadata("rescued", "recovered.txt", r#""copy-v1""#);
    let opened = serde_json::json!({
        "uploadUrl":format!("{endpoint}copy-stage"),
        "expirationDateTime":"2099-01-01T00:00:00Z"
    })
    .to_string();
    let folder = r#"{"id":"folder","folder":{},"parentReference":{"driveId":"personal"}}"#;
    let parent = "GET /v1.0/drives/personal/items/folder?";
    let create = "POST /v1.0/drives/personal/items/folder:/recovered.txt:/createUploadSession ";
    let put = "PUT /v1.0/copy-stage ";
    let first = "GET /v1.0/drives/personal/items/report ";
    let second = "GET /v1.0/drives/personal/items/rescued ";
    // A competing file takes the new name after session creation.
    let mut stored = collision.then(|| b"other-file".to_vec());
    for (method, status, body) in [
        (parent, 200, folder),
        (create, 200, &opened),
        (parent, 200, folder),
        if collision {
            (put, 409, "{}")
        } else {
            (put, 201, &rescued)
        },
        (first, 200, &original),
        (first, 200, &original),
        ("GET /v1.0/read-report ", 206, remote),
        (first, 200, &original),
        (second, 200, &rescued),
        (second, 200, &rescued),
        ("GET /v1.0/read-rescued ", 206, ""),
        (second, 200, &rescued),
    ] {
        let (mut socket, headers, payload) = receive_graph_request(&listener, method).await;
        if method == create {
            let post: serde_json::Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(post["item"]["@microsoft.graph.conflictBehavior"], "fail");
            assert_eq!(post["item"]["name"], "recovered.txt");
        }
        if method == put {
            assert!(headers.contains("content-range: bytes 0-9/10"));
            assert!(!headers.contains("authorization:"));
            assert_eq!(payload, DATA);
            if !collision {
                stored = Some(payload);
            }
        }
        let body = if method == "GET /v1.0/read-rescued " {
            stored.as_deref().unwrap()
        } else {
            body.as_bytes()
        };
        let range = if status == 206 {
            assert!(headers.contains("range: bytes=0-9") && !headers.contains("authorization:"));
            "Content-Range: bytes 0-9/10\r\n"
        } else {
            ""
        };
        let response = format!(
            "HTTP/1.1 {status} Test\r\n{range}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.write_all(body).await.unwrap();
    }
    listener
}

#[tokio::test]
async fn onedrive_denied_replacement_preserves_the_edit_across_restart_without_replay() {
    denied_replacement(Denial::InitialRead).await;
}

#[tokio::test]
async fn onedrive_retention_after_session_creation_keeps_export_across_resume() {
    denied_replacement(Denial::ContentRestricted).await;
    denied_replacement(Denial::RetentionUnavailable).await;
}

#[tokio::test]
async fn onedrive_changed_tenant_after_session_creation_keeps_export_across_resume() {
    denied_replacement(Denial::Tenant).await;
}

#[tokio::test]
async fn onedrive_checkout_after_session_creation_keeps_export_across_resume() {
    denied_replacement(Denial::Checkout).await;
}

#[tokio::test]
async fn onedrive_published_holder_after_staging_preserves_export_and_checkin_conflicts() {
    denied_replacement(Denial::CheckoutAtCommit).await;
}

#[tokio::test]
async fn onedrive_revoked_after_session_creation_keeps_export_across_resume() {
    denied_replacement(Denial::RangeRead).await;
}

#[tokio::test]
async fn onedrive_readable_file_with_refused_range_waits_for_explicit_retry() {
    denied_replacement(Denial::RangeWrite).await;
}

#[tokio::test]
async fn onedrive_readable_file_with_refused_commit_waits_for_explicit_retry() {
    denied_replacement(Denial::Commit).await;
}

#[tokio::test]
async fn onedrive_lost_session_retains_original_replacement_target() {
    for case in [
        Denial::Moved,
        Denial::Renamed,
        Denial::LateMove,
        Denial::Restored,
    ] {
        denied_replacement(case).await;
    }
}

#[tokio::test]
async fn missing_edit_right_survives_restart_and_retry_without_claiming_remote_refusal() {
    denied_replacement(Denial::MissingEdit).await;
}

#[derive(Clone, Copy, PartialEq)]
enum Denial {
    MissingEdit,
    Moved,
    Renamed,
    LateMove,
    Restored,
    InitialRead,
    ContentRestricted,
    RetentionUnavailable,
    Tenant,
    Checkout,
    CheckoutAtCommit,
    RangeRead,
    RangeWrite,
    Commit,
}

async fn denied_replacement(denial: Denial) {
    let after_session = denial != Denial::InitialRead;
    use tokio::io::AsyncWriteExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, _, vault) = fixture();
    let j = journal(&root, &probe);
    let id = j
        .lock()
        .unwrap()
        .enqueue(
            Scope {
                account: "fixture".into(),
                provider: "onedrive".into(),
                collection: "shared".into(),
            },
            UploadIntent::Replace {
                item: "report".into(),
                expected_etag: "v1".into(),
            },
            DATA,
        )
        .unwrap()
        .id;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = Arc::new(
        cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint)
            .unwrap()
            .with_checkout_identity("self", "00000000-0000-4000-8000-000000000018"),
    );
    let gone = matches!(
        denial,
        Denial::Moved | Denial::Renamed | Denial::LateMove | Denial::Restored
    );
    let checkout_at_commit = denial == Denial::CheckoutAtCommit;
    let conflict = checkout_at_commit || (gone && denial != Denial::Restored);
    let policy_hold = matches!(
        denial,
        Denial::ContentRestricted | Denial::RetentionUnavailable
    );
    let held = policy_hold
        || checkout_at_commit
        || matches!(
            denial,
            Denial::Checkout | Denial::Tenant | Denial::MissingEdit
        );
    let write_denied = gone || held || matches!(denial, Denial::RangeWrite | Denial::Commit);
    let server = tokio::spawn(async move {
        let item = "GET /v1.0/drives/shared/items/report";
        let lookup = format!("{item}?%24select=");
        let readable = (lookup.as_str(), "200 OK",
            r#"{"id":"report","name":"report","file":{},"eTag":"v1","sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018"},"parentReference":{"driveId":"shared","id":"folder"}}"#.to_owned());
        let policy = "GET /v1.0/drives/shared/items/report/retentionLabel ";
        let writable = [
            readable.clone(),
            (
                policy,
                "200 OK",
                r#"{"retentionSettings":{"isContentUpdateAllowed":true,"isDeleteAllowed":false}}"#
                    .to_owned(),
            ),
        ];
        let mut replies = Vec::new();
        if after_session {
            replies.extend(writable.clone());
            replies.push(("POST /v1.0/drives/shared/items/report/createUploadSession ", "200 OK",
                serde_json::json!({"uploadUrl":format!("{endpoint}stage"),"expirationDateTime":"2099-01-01T00:00:00Z"}).to_string()));
        }
        let needs_range =
            r#"{"expirationDateTime":"2099-01-01T00:00:00Z","nextExpectedRanges":["0-"]}"#;
        let staged = r#"{"expirationDateTime":"2099-01-01T00:00:00Z","nextExpectedRanges":[]}"#;
        if write_denied {
            let drive = (
                "GET /v1.0/drives/shared ",
                "200 OK",
                r#"{"id":"shared","name":"Shared","driveType":"documentLibrary"}"#.to_owned(),
            );
            let accepted = ("PUT /v1.0/stage ", "202 Accepted", staged.to_owned());
            let checked = || {
                if policy_hold {
                    let restriction = if denial == Denial::ContentRestricted {
                        (
                            policy,
                            "200 OK",
                            r#"{"retentionSettings":{"isContentUpdateAllowed":false}}"#.to_owned(),
                        )
                    } else {
                        (policy, "403 Forbidden", "private".to_owned())
                    };
                    return vec![readable.clone(), restriction];
                }
                let mut metadata: serde_json::Value = serde_json::from_str(&readable.2).unwrap();
                if denial == Denial::MissingEdit {
                    metadata["sharepointIds"]["listItemId"] = serde_json::json!("17");
                    metadata["listItem"] = serde_json::json!({"id":"17","fields":{"FileLeafRef":"report","PermMask":"0x01"}});
                } else if denial == Denial::Tenant {
                    metadata["sharepointIds"] =
                        serde_json::json!({"tenantId":"00000000-0000-4000-8000-000000000019"});
                } else if checkout_at_commit {
                    // A recipient can see the published version and a holder together.
                    metadata["publication"] = serde_json::json!({"level":"published","checkedOutBy":{"user":{"id":"fed17812-9ac7-4879-ab22-0bdf0b732331"}}});
                } else {
                    metadata["publication"] = serde_json::json!({"level":"checkout","checkedOutBy":{"user":{"id":"private-other"}}});
                }
                vec![(lookup.as_str(), "200 OK", metadata.to_string())]
            };
            if checkout_at_commit {
                replies.extend(writable.clone());
                replies.push(accepted.clone());
                replies.push(drive.clone());
                replies.extend(checked());
            } else if held {
                replies.extend(checked());
            } else {
                replies.extend(writable.clone());
            }
            if denial == Denial::Commit {
                replies.push(accepted.clone());
                replies.push(drive.clone());
                replies.extend(writable.clone());
                replies.push(("POST /v1.0/stage ", "403 Forbidden", "private".into()));
            } else if !held {
                replies.push(("PUT /v1.0/stage ", "403 Forbidden", "private".into()));
            }
            // First retry still denied. Once restored, only send missing bytes.
            if checkout_at_commit {
                replies.push(("GET /v1.0/stage ", "200 OK", staged.into()));
                replies.push(drive.clone());
                replies.extend(checked());
            } else if held {
                replies.push(("GET /v1.0/stage ", "200 OK", needs_range.into()));
                replies.extend(checked());
            } else {
                replies.push(("GET /v1.0/stage ", "403 Forbidden", "private".into()));
            }
            if gone {
                replies.push(("GET /v1.0/stage ", "404 Not Found", "private".into()));
                let metadata = |parent: &str, name: &str| {
                    serde_json::json!({
                    "id":"report","name":name,"file":{},"size":DATA.len(),"eTag":"v1",
                    "parentReference":{"driveId":"shared","id":parent}})
                    .to_string()
                };
                replies.push((
                    "GET /v1.0/drives/shared/items/report ",
                    "200 OK",
                    metadata(
                        if denial == Denial::Moved {
                            "other"
                        } else {
                            "folder"
                        },
                        if denial == Denial::Renamed {
                            "other"
                        } else {
                            "report"
                        },
                    ),
                ));
                if denial == Denial::LateMove {
                    replies.push((&lookup, "200 OK", metadata("other", "report")));
                } else if denial == Denial::Restored {
                    replies.extend(writable.clone());
                    replies.push(("POST /v1.0/drives/shared/items/report/createUploadSession ", "200 OK",
                        serde_json::json!({"uploadUrl":format!("{endpoint}stage2"),"expirationDateTime":"2099-01-01T00:00:00Z"}).to_string()));
                    replies.extend(writable.clone());
                    replies.push(("PUT /v1.0/stage2 ", "202 Accepted", staged.to_owned()));
                }
            } else if checkout_at_commit {
                // Check-in changed the version. Never POST the staged bytes.
                replies.push(("GET /v1.0/stage ", "200 OK", staged.into()));
                replies.push(drive.clone());
                let mut released: serde_json::Value = serde_json::from_str(&readable.2).unwrap();
                released["eTag"] = serde_json::json!("after-checkin");
                released["publication"] = serde_json::json!({"level":"published"});
                replies.push((&lookup, "200 OK", released.to_string()));
            } else if denial == Denial::Commit {
                replies.push(("GET /v1.0/stage ", "200 OK", staged.into()));
            } else {
                replies.push(("GET /v1.0/stage ", "200 OK", needs_range.into()));
                replies.extend(writable.clone());
                replies.push(accepted);
            }
            if !conflict {
                replies.push(drive);
                replies.extend(writable);
                replies.push((if gone {"POST /v1.0/stage2 "} else {"POST /v1.0/stage "}, "200 OK",
                serde_json::json!({"id":"report","name":"report","file":{},"size":DATA.len(),"eTag":"v2",
                    "parentReference":{"driveId":"shared","id":"folder"}}).to_string()));
            }
        } else {
            replies.push((lookup.as_str(), "403 Forbidden", "private".into()));
            for status in ["403 Forbidden", "404 Not Found"] {
                if after_session {
                    replies.push(("GET /v1.0/stage ", "200 OK", needs_range.into()));
                }
                replies.push((
                    if after_session { &lookup } else { item },
                    status,
                    "private".into(),
                ));
            }
        }
        for (expected, status, body) in replies {
            let (mut socket, _, payload) = receive_graph_request(&listener, expected).await;
            if expected.starts_with("PUT ") {
                assert_eq!(payload, DATA);
            } else if expected.starts_with("POST ") {
                assert!(payload.len() < 1024);
            } else {
                assert!(payload.is_empty());
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let worker = TransferWorker::new(
        j.clone(),
        graph.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    let issue = match denial {
        Denial::Checkout | Denial::CheckoutAtCommit => UploadError::Checkout.to_string(),
        Denial::MissingEdit => UploadError::MissingEditRight.to_string(),
        Denial::ContentRestricted => UploadError::ContentRestricted.to_string(),
        Denial::RetentionUnavailable => UploadError::RetentionUnavailable.to_string(),
        _ => ProviderError::Permission.to_string(),
    };
    // The manager drops the transient worker issue. The service log must
    // distinguish a failed lookup from an explicit policy restriction.
    let log = temp.path().join("worker.log");
    let subscriber = tracing_subscriber::fmt()
        .with_writer(Mutex::new(std::fs::File::create(&log).unwrap()))
        .with_ansi(false)
        .without_time()
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(result.state, UploadState::Failed);
    assert_eq!(result.issue, Some(issue.clone()));
    drop(guard);
    let logged = std::fs::read_to_string(log).unwrap();
    assert_eq!(
        logged.contains("could not verify OneDrive retention policy for replacement"),
        matches!(denial, Denial::RetentionUnavailable)
    );
    let stage = match denial {
        Denial::MissingEdit => None,
        Denial::InitialRead => Some("begin"),
        Denial::Commit => Some("commit"),
        Denial::ContentRestricted
        | Denial::Checkout
        | Denial::CheckoutAtCommit
        | Denial::RetentionUnavailable => None,
        _ => Some("range"),
    };
    assert_eq!(
        logged.contains("OneDrive replacement stopped locally without Edit during range"),
        denial == Denial::MissingEdit
    );
    for name in ["begin", "range", "commit", "inspect"] {
        assert_eq!(
            logged.contains(&format!(
                "OneDrive replacement permission failure during {name}"
            )),
            stage == Some(name),
            "{name}"
        );
    }
    assert!(!logged.contains("private") && !logged.contains("report"));
    assert!(!logged.contains(SECRET));
    drop(worker);
    drop(j);
    let j = journal(&root, &probe);
    let failure = || {
        let row = j.lock().unwrap().get(id).unwrap();
        serde_json::to_value(row).unwrap()["replacement_failure"].clone()
    };
    let reason = match denial {
        Denial::Checkout | Denial::CheckoutAtCommit => "checkout",
        Denial::ContentRestricted => "content_restricted",
        Denial::RetentionUnavailable => "retention_unavailable",
        _ => "permission",
    };
    let failure_stage = if checkout_at_commit {
        let row = j.lock().unwrap().get(id).unwrap();
        assert_eq!(row.transferred_bytes, DATA.len() as u64);
        assert!(row.remote.is_none());
        "commit"
    } else {
        stage.unwrap_or("range")
    };
    let expected_failure = |stage: &str| {
        let mut detail = serde_json::json!({"stage":stage,"reason":reason});
        if denial == Denial::MissingEdit {
            detail["missing_edit_right"] = serde_json::json!(true);
        }
        detail
    };
    assert_eq!(failure(), expected_failure(failure_stage));
    assert_local(&j, id);
    let worker = TransferWorker::new(j.clone(), graph, vault, CancellationToken::new());
    assert!(worker.run_once().await.unwrap().is_none());
    let export = temp.path().join("report-recovered");
    let source = j.lock().unwrap().local_export_source(id).unwrap();
    source
        .copy_to(&export, &CancellationToken::new(), |_| {})
        .unwrap();
    assert_eq!(std::fs::read(export).unwrap(), DATA);
    assert_eq!(
        j.lock().unwrap().get(id).unwrap().state,
        UploadState::Failed
    );

    j.lock().unwrap().request_retry(id).unwrap();
    assert!(failure().is_null());
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(result.state, UploadState::Failed);
    let retry_stage = if checkout_at_commit {
        "commit"
    } else if !after_session {
        "reconcile"
    } else if write_denied && !held {
        "inspect"
    } else {
        "range"
    };
    assert_eq!(failure(), expected_failure(retry_stage));
    assert_eq!(result.issue, Some(issue));
    assert!(worker.run_once().await.unwrap().is_none());
    assert_local(&j, id);

    j.lock().unwrap().request_retry(id).unwrap();
    let result = worker.run_once().await.unwrap().unwrap();
    if conflict {
        assert_eq!(result.state, UploadState::Conflict);
    }
    server.await.unwrap();
    assert!(worker.run_once().await.unwrap().is_none());
    if write_denied && !conflict {
        assert_eq!(result.state, UploadState::Uploaded);
        let receipt = j.lock().unwrap().get(id).unwrap().remote.unwrap();
        assert_eq!(receipt.etag.as_deref(), Some("v2"));
        return;
    }
    // A missing item during reconciliation conflicts with the original
    // version. A missing item before a resumed range is a failed read.
    let missing = if after_session && !conflict {
        UploadState::Failed
    } else {
        UploadState::Conflict
    };
    assert_eq!(result.state, missing);
    assert!(!result.issue.unwrap().contains("private"));
    assert_local(&j, id);
    drop(worker);
    drop(j);
    let reopened = journal(&root, &probe);
    let source = reopened.lock().unwrap().local_export_source(id).unwrap();
    let export = temp.path().join("report-after-disappearance");
    source
        .copy_to(&export, &CancellationToken::new(), |_| {})
        .unwrap();
    assert_eq!(std::fs::read(export).unwrap(), DATA);
    assert_eq!(reopened.lock().unwrap().get(id).unwrap().state, missing);
}

#[tokio::test]
async fn onedrive_create_cancelled_during_destination_get_stays_pending() {
    for data in [b"".as_slice(), DATA] {
        interrupted_onedrive_create(data, UploadState::Pending, false).await;
    }
}

#[tokio::test]
async fn onedrive_create_cancelled_after_put_or_post_requires_verification() {
    for data in [b"".as_slice(), DATA] {
        interrupted_onedrive_create(data, UploadState::VerifyRequired, false).await;
    }
}

#[tokio::test]
async fn onedrive_create_timeout_is_pending_only_before_dispatch() {
    for data in [b"".as_slice(), DATA] {
        for expected in [UploadState::Pending, UploadState::VerifyRequired] {
            interrupted_onedrive_create(data, expected, true).await;
        }
    }
}

async fn interrupted_onedrive_create(data: &[u8], expected: UploadState, expire: bool) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, _, vault) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue_data(&j, "report.txt", data);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = Arc::new(
        cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint).unwrap(),
    );
    let cancel = CancellationToken::new();
    let worker = TransferWorker::new(j.clone(), graph, vault, cancel.clone());
    tokio::time::timeout(Duration::from_secs(if expire { 140 } else { 8 }), async {
        let run = worker.run_once();
        tokio::pin!(run);
        let wait_for_request = async {
            let mut parent = true;
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    assert!(header.len() < 8192);
                    header.push(socket.read_u8().await.unwrap());
                }
                if parent {
                    assert!(header.starts_with(b"GET /v1.0/drives/drive/items/root?"));
                    if expected == UploadState::Pending {
                        break socket;
                    }
                    let body = r#"{"id":"root","folder":{}}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                    parent = false;
                    continue;
                }
                if data.is_empty() {
                    assert!(
                        header.starts_with(
                            b"PUT /v1.0/drives/drive/items/root:/report.txt:/content?"
                        )
                    );
                } else {
                    assert!(header.starts_with(
                        b"POST /v1.0/drives/drive/items/root:/report.txt:/createUploadSession "
                    ));
                    let length = std::str::from_utf8(&header)
                        .unwrap()
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .unwrap()
                        .1
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    assert!((1..8192).contains(&length));
                    socket.read_exact(&mut vec![0; length]).await.unwrap();
                }
                break socket;
            }
        };
        let socket = tokio::select! {
            socket = wait_for_request => socket,
            _ = &mut run => panic!("worker finished before the expected request"),
        };
        // Start virtual time only after the request is on the wire.
        // Dropping the socket would exercise transport failure instead.
        if expire {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(126)).await;
            tokio::time::resume();
        } else {
            cancel.cancel();
        }
        let result = run.await.unwrap().unwrap();
        drop(socket);
        assert_eq!(result.id, id);
        assert_eq!(result.state, expected, "create size {}", data.len());
    })
    .await
    .expect("stalled OneDrive create did not stop in time");
    drop(worker);
    drop(j);
    let reopened = journal(&root, &probe);
    let record = reopened.lock().unwrap().get(id).unwrap();
    assert_eq!(record.state, expected);
    assert!(record.attempt.is_none() && record.remote.is_none());
    let mut retained = Vec::new();
    std::io::Read::read_to_end(
        &mut reopened.lock().unwrap().payload(id).unwrap(),
        &mut retained,
    )
    .unwrap();
    assert_eq!(retained, data);
}

#[tokio::test]
async fn onedrive_denied_conflict_copy_exports_under_its_own_id_after_restart() {
    use tokio::io::AsyncWriteExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, _, vault) = fixture();
    let j = journal(&root, &probe);
    let scope = Scope {
        account: "fixture".into(),
        provider: "onedrive".into(),
        collection: "linked".into(),
    };
    let (original, copy) = {
        let mut queue = j.lock().unwrap();
        let original = queue
            .enqueue(
                scope.clone(),
                UploadIntent::Replace {
                    item: "report".into(),
                    expected_etag: "v1".into(),
                },
                DATA,
            )
            .unwrap()
            .id;
        let attempt = queue.claim_next().unwrap().unwrap();
        queue
            .stop_attempt(original, attempt.attempt.unwrap(), UploadState::Conflict)
            .unwrap();
        let copy = queue
            .keep_both(original, "team".into(), "rescued.txt".into())
            .unwrap();
        assert_ne!(original, copy.id);
        (original, copy.id)
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = || {
        Arc::new(
            cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint).unwrap(),
        )
    };
    let server = tokio::spawn(async move {
        for (request, status, body) in [
            (
                "GET /v1.0/drives/linked/items/team?",
                200,
                r#"{"id":"team","folder":{},"parentReference":{"driveId":"linked"}}"#,
            ),
            (
                "POST /v1.0/drives/linked/items/team:/rescued.txt:/createUploadSession ",
                403,
                "{}",
            ),
        ] {
            let (mut socket, _, payload) = receive_graph_request(&listener, request).await;
            if status == 403 {
                let post: serde_json::Value = serde_json::from_slice(&payload).unwrap();
                assert_eq!(post["item"]["@microsoft.graph.conflictBehavior"], "fail");
                assert_eq!(post["item"]["name"], "rescued.txt");
            }
            let response = format!(
                "HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
        listener
    });
    let worker = TransferWorker::new(j.clone(), graph(), vault.clone(), CancellationToken::new());
    let result = tokio::time::timeout(Duration::from_secs(10), worker.run_once())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let listener = server.await.unwrap();
    assert_eq!(result.state, UploadState::Failed);
    drop(worker);
    drop(j);

    let reopened = journal(&root, &probe);
    let worker = TransferWorker::new(reopened.clone(), graph(), vault, CancellationToken::new());
    assert!(
        tokio::time::timeout(Duration::from_secs(3), worker.run_once())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
    let source = {
        let queue = reopened.lock().unwrap();
        assert_eq!(queue.get(original).unwrap().state, UploadState::Resolved);
        assert!(queue.local_export_source(original).is_err());
        let record = queue.get(copy).unwrap();
        assert_eq!(record.scope, scope);
        assert_eq!(record.state, UploadState::Failed);
        assert!(record.remote.is_none() && record.session_key.is_none());
        assert_eq!(
            serde_json::to_value(&record).unwrap()["creation_failure"],
            "permission"
        );
        let refused = queue.failed_upload_list(10).unwrap();
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].id, copy);
        queue.local_export_source(copy).unwrap()
    };
    let destination = temp.path().join("export.txt");
    source
        .copy_to(&destination, &CancellationToken::new(), |_| {})
        .unwrap();
    assert_eq!(std::fs::read(destination).unwrap(), DATA);
}

#[tokio::test]
async fn onedrive_unsent_create_never_adopts_an_identical_file_after_restart() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (initial, lost_reply) in [(403, false), (404, false), (500, false), (403, true)] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("journal");
        let (probe, _, vault) = fixture();
        let j = journal(&root, &probe);
        let id = enqueue_data(&j, "empty.txt", b"");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = Arc::new(
            cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint).unwrap(),
        );
        let server = tokio::spawn(async move {
            let other = r#"{"id":"other","name":"empty.txt","file":{},"size":0,"eTag":"other-v1","parentReference":{"driveId":"drive","id":"root"}}"#;
            for step in 0..if lost_reply { 4 } else { 3 } {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(8), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    assert!(header.len() < 8192);
                    header.push(socket.read_u8().await.unwrap());
                }
                let parent = header.starts_with(b"GET /v1.0/drives/drive/items/root?");
                let (status, body) = if step == 0 {
                    assert!(parent);
                    (initial, "private")
                } else if parent {
                    assert_eq!(step, 1);
                    (200, r#"{"id":"root","folder":{}}"#)
                } else if header
                    .starts_with(b"PUT /v1.0/drives/drive/items/root:/empty.txt:/content?")
                {
                    assert!(
                        header
                            .windows(b"conflictBehavior=fail".len())
                            .any(|s| s == b"conflictBehavior=fail")
                    );
                    assert_eq!(step, 2, "unexpected second create");
                    if lost_reply {
                        // The server installed the file but the PUT reply was lost.
                        continue;
                    }
                    (409, "private")
                } else {
                    assert!(
                        header.starts_with(b"GET /v1.0/drives/drive/items/root:/empty.txt ")
                            || header.starts_with(b"GET /v1.0/drives/drive/items/other ")
                    );
                    (200, other)
                };
                let response = format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                if initial == 500 {
                    return;
                }
            }
        });
        let worker = TransferWorker::new(
            j.clone(),
            graph.clone(),
            vault.clone(),
            CancellationToken::new(),
        );
        let first = worker.run_once().await.unwrap().unwrap();
        if initial == 500 {
            assert_eq!(first.state, UploadState::Pending);
            assert!(worker.run_once().await.unwrap().is_none());
            server.await.unwrap();
            continue;
        }
        assert_eq!(first.state, UploadState::Failed);
        drop(worker);
        drop(j);
        let reopened = journal(&root, &probe);
        let worker = TransferWorker::new(reopened.clone(), graph, vault, CancellationToken::new());
        assert!(worker.run_once().await.unwrap().is_none());
        let detail = || {
            serde_json::to_value(reopened.lock().unwrap().get(id).unwrap()).unwrap()["creation_failure"].clone()
        };
        if initial == 403 {
            assert_eq!(detail(), "permission_before_dispatch");
        } else {
            assert!(detail().is_null());
        }
        reopened.lock().unwrap().request_retry(id).unwrap();
        assert!(detail().is_null());
        let retry = worker.run_once().await.unwrap().unwrap();
        if lost_reply {
            // The first refusal cannot authorize replay of a later PUT, and an
            // uncertain create must never adopt an existing file by name.
            assert_eq!(retry.state, UploadState::VerifyRequired);
            reopened.lock().unwrap().request_retry(id).unwrap();
            let verified = worker.run_once().await.unwrap().unwrap();
            assert_eq!(verified.state, UploadState::Conflict);
            assert!(reopened.lock().unwrap().get(id).unwrap().remote.is_none());
            assert!(reopened.lock().unwrap().local_export_source(id).is_ok());
        } else {
            assert_eq!(retry.state, UploadState::Conflict);
            assert!(reopened.lock().unwrap().get(id).unwrap().remote.is_none());
            assert!(reopened.lock().unwrap().local_export_source(id).is_ok());
        }
        server.await.unwrap();
    }
}

#[tokio::test]
async fn create_cancelled_before_first_provider_poll_is_pending() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, graph, vault) = fixture();
    let j = journal(&temp.path().join("journal"), &probe);
    let id = enqueue_data(&j, "report.txt", DATA);
    let cancel = CancellationToken::new();
    *graph.cancel_before_begin.lock().unwrap() = Some(cancel.clone());
    let worker = TransferWorker::new(j.clone(), graph.clone(), vault, cancel);
    let result = worker.run_once().await.unwrap().unwrap();
    assert!(graph.operation_begins.lock().unwrap().is_empty());
    assert_eq!(result.state, UploadState::Pending);
    assert_eq!(
        j.lock().unwrap().get(id).unwrap().state,
        UploadState::Pending
    );
}

#[tokio::test]
async fn small_linked_business_replacement_uses_one_conditional_content_put() {
    use tokio::io::AsyncWriteExt;
    for (status, expected) in [
        ("200 OK", UploadState::Uploaded),
        ("412 Precondition Failed", UploadState::Conflict),
        ("403 Forbidden", UploadState::Failed),
        ("202 Accepted", UploadState::VerifyRequired),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (probe, _, vault) = fixture();
        let j = journal(&temp.path().join("journal"), &probe);
        let id = j
            .lock()
            .unwrap()
            .enqueue(
                Scope {
                    account: "fixture".into(),
                    provider: "onedrive".into(),
                    collection: "shared".into(),
                },
                UploadIntent::Replace {
                    item: "report".into(),
                    expected_etag: "\"v1\"".into(),
                },
                DATA,
            )
            .unwrap()
            .id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let tenant = "00000000-0000-4000-8000-000000000018";
        let graph = Arc::new(
            cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint)
                .unwrap()
                .with_mounted_drive("home")
                .with_checkout_identity("self", tenant),
        );
        let server = tokio::spawn(async move {
            let item = |tag: &str| {
                serde_json::json!({"id":"report","name":"report","file":{},"size":DATA.len(),"eTag":tag,
                "sharepointIds":{"tenantId":tenant},"parentReference":{"driveType":"business","driveId":"shared","id":"folder"}}).to_string()
            };
            for (method, code, body) in [
                (
                    "GET /v1.0/drives/shared/items/report?",
                    "200 OK",
                    item("\"v1\""),
                ),
                (
                    "GET /v1.0/drives/shared/items/report/retentionLabel ",
                    "200 OK",
                    r#"{"retentionSettings":{"isContentUpdateAllowed":true}}"#.to_owned(),
                ),
                (
                    "PUT /v1.0/drives/shared/items/report/content ",
                    status,
                    item("\"v2\""),
                ),
            ] {
                let (mut socket, headers, bytes) = receive_graph_request(&listener, method).await;
                if method.starts_with("PUT") {
                    assert!(headers.contains("if-match: \"v1\""));
                    assert!(headers.contains("content-type: application/octet-stream"));
                    assert_eq!(bytes, DATA);
                } else {
                    assert!(bytes.is_empty());
                }
                socket.write_all(format!("HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let worker = TransferWorker::new(j.clone(), graph, vault, CancellationToken::new());
        let result = worker.run_once().await.unwrap().unwrap();
        server.await.unwrap();
        assert_eq!(result.state, expected);
        if expected != UploadState::Uploaded {
            assert_local(&j, id);
        }
    }
}

#[tokio::test]
async fn onedrive_interrupted_replacement_inspects_the_session_and_rechecks_checkout_before_the_tail()
 {
    use tokio::io::AsyncWriteExt;
    // Use one aligned fragment and a distinguishable tail. End the first
    // worker while Graph is reading metadata for that tail, after checkpointing.
    const FIRST: usize = 320 * 1024;
    const SIZE: usize = FIRST + 513;
    const ITEM: &str = "GET /v1.0/drives/shared/items/report?%24select=";
    const POLICY: &str = "GET /v1.0/drives/shared/items/report/retentionLabel ";
    const STAGE: &str = "PUT /v1.0/stage ";
    const EXPIRES: &str = "2099-01-01T00:00:00Z";
    for checkout in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("journal");
        let (probe, _, vault) = fixture();
        let j = journal(&root, &probe);
        let mut data = vec![b'a'; SIZE];
        data[FIRST..].fill(b'b');
        let id = j
            .lock()
            .unwrap()
            .enqueue(
                Scope {
                    account: "fixture".into(),
                    provider: "onedrive".into(),
                    collection: "shared".into(),
                },
                UploadIntent::Replace {
                    item: "report".into(),
                    expected_etag: "v1".into(),
                },
                data.as_slice(),
            )
            .unwrap()
            .id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let provider = || {
            Arc::new(
                cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint)
                    .unwrap()
                    .with_mounted_drive("home")
                    .with_checkout_identity("self", "00000000-0000-4000-8000-000000000018"),
            )
        };
        let metadata = serde_json::json!({"id":"report","name":"report","file":{},"eTag":"v1",
            "parentReference":{"driveId":"shared","id":"folder"}});
        let tail = serde_json::json!({"expirationDateTime":EXPIRES,"nextExpectedRanges":[format!("{FIRST}-")]});
        let respond = async |request: &str, body: &serde_json::Value, part: Option<usize>| {
            let (mut socket, headers, bytes) =
                receive_bounded_graph_request(&listener, request, FIRST).await;
            let status = if let Some(offset) = part {
                let end = if offset == 0 { FIRST } else { SIZE };
                assert_eq!(bytes.as_slice(), &data[offset..end]);
                assert!(
                    headers.contains(&format!("content-range: bytes {offset}-{}/{SIZE}", end - 1))
                );
                "202 Accepted"
            } else {
                "200 OK"
            };
            let body = body.to_string();
            socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        };
        let preflight = async || {
            respond(ITEM, &metadata, None).await;
            respond(
                POLICY,
                &serde_json::json!({"retentionSettings":{"isContentUpdateAllowed":true}}),
                None,
            )
            .await;
        };
        let before_interrupt = async {
            preflight().await;
            respond(
                "POST /v1.0/drives/shared/items/report/createUploadSession ",
                &serde_json::json!({
                  "uploadUrl":format!("{endpoint}stage"),"expirationDateTime":EXPIRES,
                  "nextExpectedRanges":[format!("0-{}",FIRST-1),format!("{FIRST}-")]
                }),
                None,
            )
            .await;
            preflight().await;
            respond(STAGE, &tail, Some(0)).await;
            receive_graph_request(&listener, ITEM).await
        };
        let worker = TransferWorker::new(
            j.clone(),
            provider(),
            vault.clone(),
            CancellationToken::new(),
        );
        tokio::select! {
            _ = before_interrupt => {},
            _ = worker.run_once() => panic!("worker ended before interruption"),
        }
        drop(worker);
        drop(j);
        let reopened = journal(&root, &probe);
        let record = reopened.lock().unwrap().get(id).unwrap();
        assert_eq!(record.state, UploadState::VerifyRequired);
        assert_eq!(record.transferred_bytes, FIRST as u64);
        assert!(record.session_key.is_some());
        let worker = TransferWorker::new(
            reopened.clone(),
            provider(),
            vault.clone(),
            CancellationToken::new(),
        );
        let after_interrupt = async {
            respond("GET /v1.0/stage ", &tail, None).await;
            if checkout {
                let mut held = metadata.clone();
                held["publication"] = serde_json::json!({"level":"published","checkedOutBy":{"user":{"id":"fed17812-9ac7-4879-ab22-0bdf0b732331"}}});
                respond(ITEM, &held, None).await;
            } else {
                preflight().await;
                respond(
                    STAGE,
                    &serde_json::json!({"expirationDateTime":EXPIRES,"nextExpectedRanges":[]}),
                    Some(FIRST),
                )
                .await;
                respond(
                    "GET /v1.0/drives/shared ",
                    &serde_json::json!({"id":"shared","name":"Shared","driveType":"business"}),
                    None,
                )
                .await;
                preflight().await;
                let mut receipt = metadata.clone();
                receipt["size"] = SIZE.into();
                receipt["eTag"] = "v2".into();
                respond("POST /v1.0/stage ", &receipt, None).await;
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(12), async {
            tokio::join!(worker.run_once(), after_interrupt)
        })
        .await
        .unwrap();
        let result = result.unwrap().unwrap();
        assert_eq!(result.id, id);
        let record = reopened.lock().unwrap().get(id).unwrap();
        if checkout {
            assert_eq!(result.state, UploadState::Failed);
            assert_eq!(record.transferred_bytes, FIRST as u64);
            assert_eq!(
                serde_json::to_value(record.replacement_failure).unwrap(),
                serde_json::json!({"stage":"range","reason":"checkout"})
            );
            let export = temp.path().join("recover");
            let source = reopened.lock().unwrap().local_export_source(id).unwrap();
            source
                .copy_to(&export, &CancellationToken::new(), |_| {})
                .unwrap();
            assert_eq!(std::fs::read(export).unwrap(), data);
        } else {
            assert_eq!(result.state, UploadState::Uploaded);
            assert_eq!(record.transferred_bytes, SIZE as u64);
            assert_eq!(record.remote.unwrap().etag.as_deref(), Some("v2"));
            assert!(vault.values.lock().unwrap().is_empty());
        }
        assert!(worker.run_once().await.unwrap().is_none());
    }
}

#[tokio::test]
async fn onedrive_missing_add_is_not_a_generic_permission_failure() {
    check_missing_add(false).await;
    check_missing_add(true).await;
}

async fn check_missing_add(after_allocation: bool) {
    use tokio::io::AsyncWriteExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let (probe, _, vault) = fixture();
    let j = journal(&root, &probe);
    let id = enqueue_data(&j, "report.txt", DATA);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let tenant = "00000000-0000-4000-8000-000000000018";
    let graph = Arc::new(
        cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint)
            .unwrap()
            .with_checkout_identity("me", tenant),
    );
    let worker = TransferWorker::new(j.clone(), graph, vault, CancellationToken::new());
    let serve = async {
        let parent = "GET /v1.0/drives/drive/items/root?";
        let mut responses = Vec::new();
        if after_allocation {
            responses.push((parent, serde_json::json!({"id":"root","folder":{}})));
            responses.push(("POST /v1.0/drives/drive/items/root:/report.txt:/createUploadSession ",
                serde_json::json!({"uploadUrl":format!("{endpoint}stage"),"expirationDateTime":"2099-01-01T00:00:00Z"})));
        }
        responses.push((parent, serde_json::json!({"id":"root","folder":{},"name":"Folder","parentReference":{"driveId":"drive"},
            "sharepointIds":{"tenantId":tenant,"listItemId":"17"},
            "listItem":{"id":"17","fields":{"PermMask":"0x0d","FileLeafRef":"Folder"}}})));
        for (request, reply) in responses {
            let (mut socket, _, _) = receive_graph_request(&listener, request).await;
            let body = reply.to_string();
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(worker.run_once(), serve)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap().unwrap().state, UploadState::Failed);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
    drop(worker);
    drop(j);
    let reopened = journal(&root, &probe);
    assert_local(&reopened, id);
    let mut queue = reopened.lock().unwrap();
    let record = queue.get(id).unwrap();
    assert_eq!(
        serde_json::to_value(&record).unwrap()["creation_failure"],
        "missing_add_right"
    );
    assert!(record.replacement_failure.is_none());
    queue.request_retry(id).unwrap();
    let retry = queue.get(id).unwrap();
    assert_eq!(record.session_key.is_some(), after_allocation);
    assert_eq!(
        retry.state,
        if after_allocation {
            UploadState::VerifyRequired
        } else {
            UploadState::Pending
        }
    );
    assert!(serde_json::to_value(retry).unwrap()["creation_failure"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recorded_create_with_missing_checkpoint_never_restarts_into_a_second_begin() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    let journal = journal(&temp.path().join("recorded-create-lost-checkpoint"), &probe);
    let id = enqueue(&journal, "New.txt");
    provider.prepare_once.store(true, Ordering::SeqCst);
    provider.fail_inspect_once.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    let recorded_key = journal.lock().unwrap().get(id).unwrap().session_key;
    assert!(recorded_key.is_some());
    assert_eq!(provider.state.lock().unwrap().begins, 1);

    // Even if the keyring entry disappears and reconciliation reports
    // Uncommitted without a checkpoint, a recorded create must remain
    // VerifyRequired rather than re-entering begin_upload to mint a second ID.
    vault.values.lock().unwrap().clear();
    journal.lock().unwrap().request_retry(id).unwrap();
    let retry = worker.run_once().await.unwrap().unwrap();
    assert_eq!(retry.state, UploadState::VerifyRequired);
    assert_eq!(
        journal.lock().unwrap().get(id).unwrap().session_key,
        recorded_key
    );
    assert_eq!(provider.state.lock().unwrap().begins, 1);
}

#[tokio::test]
async fn stream_create_discards_checkpoint_only_with_explicit_unsent_proof() {
    for (error, expected) in [
        (UploadError::Uncertain, UploadState::VerifyRequired),
        (
            UploadError::CreateNotSent(ProviderError::Throttled(Duration::ZERO)),
            UploadState::Pending,
        ),
        (
            UploadError::CreateNotSent(ProviderError::Permission),
            UploadState::Failed,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (probe, provider, vault) = fixture();
        provider.stream.store(true, Ordering::SeqCst);
        *provider.stream_error.lock().unwrap() = Some(error);
        let j = journal(&temp.path().join("journal"), &probe);
        let id = enqueue(&j, "stream.bin");
        let worker = TransferWorker::new(
            j.clone(),
            provider.clone(),
            vault.clone(),
            CancellationToken::new(),
        );
        let result = worker
            .run_once()
            .await
            .expect("stream checkpoint must settle")
            .unwrap();
        assert_eq!(result.state, expected);
        let record = j.lock().unwrap().get(id).unwrap();
        assert_eq!(record.state, expected);
        assert_eq!(record.transferred_bytes, 0);
        if expected == UploadState::VerifyRequired {
            assert_eq!(record.session_key, Some(id));
            assert_eq!(vault.values.lock().unwrap().len(), 1);
            continue;
        }
        assert!(record.session_key.is_none());
        assert!(vault.values.lock().unwrap().is_empty());
        if expected == UploadState::Pending {
            assert!(record.retry_at > 0);
            tokio::time::sleep(Duration::from_millis(1100)).await;
        } else {
            j.lock().unwrap().request_retry(id).unwrap();
        }
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            UploadState::Uploaded
        );
        assert_eq!(provider.streams.load(Ordering::SeqCst), 2);
        assert_eq!(provider.state.lock().unwrap().reconciliations, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn orphaned_create_checkpoint_repairs_journal_key_before_inspect_can_commit_and_lose_vault() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    let journal = journal(&temp.path().join("orphaned-create-checkpoint"), &probe);
    let id = enqueue(&journal, "Orphaned.txt");

    // Step 1: Save prepared ID into vault and fail before recording session_key in journal.
    provider.prepare_once.store(true, Ordering::SeqCst);
    vault.save_then_fail.store(true, Ordering::SeqCst);
    let worker = TransferWorker::new(
        journal.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert!(
        journal
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .session_key
            .is_none()
    );
    assert_eq!(vault.values.lock().unwrap().len(), 1);
    assert_eq!(provider.state.lock().unwrap().begins, 1);

    // Step 2-4: Recover checkpoint by deterministic key; inspect commits remotely
    // and loses acknowledgement while reconciliation is transiently uncertain.
    provider
        .complete_on_inspect_once
        .store(true, Ordering::SeqCst);
    provider
        .reconciliation_uncertain
        .store(true, Ordering::SeqCst);
    journal.lock().unwrap().request_retry(id).unwrap();
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert_eq!(
        journal.lock().unwrap().get(id).unwrap().session_key,
        Some(id),
        "recovered orphaned checkpoint must repair session_key before inspect can mutate"
    );

    // Step 5-6: Vault entry disappears and without the prepared ID checkpoint,
    // reconciliation reports Uncommitted. Worker must stay VerifyRequired and
    // never fall back to Pending or allocate a second ID.
    vault.values.lock().unwrap().clear();
    provider
        .reconciliation_uncertain
        .store(false, Ordering::SeqCst);
    provider.state.lock().unwrap().committed = None;
    journal.lock().unwrap().request_retry(id).unwrap();
    let third = worker.run_once().await.unwrap().unwrap();
    assert_eq!(third.state, UploadState::VerifyRequired);
    assert_eq!(provider.state.lock().unwrap().begins, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_pre_dispatch_stream_preserves_unsent_proof_across_worker_boundary() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    provider.stream.store(true, Ordering::SeqCst);
    provider
        .pause_stream_pre_dispatch
        .store(true, Ordering::SeqCst);
    let j = journal(&temp.path().join("cancelled-stream"), &probe);
    let id = enqueue(&j, "nextcloud-create.bin");
    let cancel = CancellationToken::new();
    let worker = Arc::new(TransferWorker::new(
        j.clone(),
        provider.clone(),
        vault.clone(),
        cancel.clone(),
    ));
    let w = worker.clone();
    let run = tokio::spawn(async move { w.run_once().await });
    tokio::time::timeout(Duration::from_secs(3), provider.entered.notified())
        .await
        .unwrap();
    cancel.cancel();
    let result = run.await.unwrap().unwrap().unwrap();
    assert_eq!(
        result.state,
        UploadState::Pending,
        "pre-dispatch worker cancellation dropped stream future into VerifyRequired"
    );
    let record = j.lock().unwrap().get(id).unwrap();
    assert_eq!(record.state, UploadState::Pending);
    assert!(record.session_key.is_none());
    assert!(
        vault.values.lock().unwrap().is_empty(),
        "unsent cancelled stream left checkpoint in vault"
    );
}

#[tokio::test]
async fn unsent_stream_disposal_persists_before_vault_and_purges_failed_remove_on_retry() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    provider.stream.store(true, Ordering::SeqCst);
    *provider.stream_error.lock().unwrap() = Some(UploadError::CreateNotSent(
        ProviderError::Throttled(Duration::ZERO),
    ));
    vault.fail_remove.store(true, Ordering::SeqCst);
    let j = journal(&temp.path().join("unsent-disposal"), &probe);
    let id = enqueue(&j, "unsent-disposal.bin");
    let worker = TransferWorker::new(
        j.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    let first = worker.run_once().await.unwrap().unwrap();
    assert_eq!(first.state, UploadState::Pending);
    assert_eq!(
        probe.remove_journal_states.lock().unwrap().as_slice(),
        &[(UploadState::Uploading, None, true, false)],
        "vault disposal must persist unsent cleanup ownership first while blocking concurrent claims"
    );
    assert_eq!(vault.values.lock().unwrap().len(), 1);

    // Vault recovers, then the next Pending attempt fails in begin_upload before
    // issuing a new checkpoint. The leftover obsolete checkpoint must already be
    // purged so subsequent verification never loads it.
    vault.fail_remove.store(false, Ordering::SeqCst);
    provider.fail_begin_once.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let second = worker.run_once().await.unwrap().unwrap();
    assert_eq!(second.state, UploadState::VerifyRequired);
    assert!(vault.values.lock().unwrap().is_empty());

    j.lock().unwrap().request_retry(id).unwrap();
    let _ = worker.run_once().await.unwrap();
    assert_eq!(
        provider.state.lock().unwrap().inspections,
        0,
        "obsolete stream checkpoint leaked into subsequent verification"
    );
}

#[tokio::test]
async fn unsent_stream_cleanup_survives_crash_after_claim_next() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("unsent-crash-after-claim");
    let (probe, provider, vault) = fixture();
    provider.stream.store(true, Ordering::SeqCst);
    *provider.stream_error.lock().unwrap() = Some(UploadError::CreateNotSent(
        ProviderError::Throttled(Duration::ZERO),
    ));
    vault.fail_remove.store(true, Ordering::SeqCst);
    let j = journal(&root, &probe);
    let id = enqueue(&j, "crash-after-claim.bin");
    let worker = TransferWorker::new(
        j.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::Pending
    );
    assert_eq!(vault.values.lock().unwrap().len(), 1);

    // Simulate claiming Pending (persisting Uploading) and crashing before vault purge.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(j.lock().unwrap().claim_next().unwrap().is_some());
    drop(worker);
    drop(j);

    // Reopen runs startup recovery (Uploading -> VerifyRequired); vault is now healthy.
    vault.fail_remove.store(false, Ordering::SeqCst);
    let reopened = journal(&root, &probe);
    let recovered_worker = TransferWorker::new(
        reopened.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    let recovered = recovered_worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        provider.state.lock().unwrap().inspections,
        0,
        "obsolete unsent checkpoint was inspected after crash during retry claim"
    );
    assert_eq!(
        recovered.state,
        UploadState::Pending,
        "interrupted unsent cleanup must recover back to Pending without inspection"
    );
    assert!(
        reopened
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .session_key
            .is_none()
    );
    assert!(vault.values.lock().unwrap().is_empty());
}

#[tokio::test]
async fn allocated_icloud_style_stream_cancelled_before_first_poll_requires_verification() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    provider
        .allocate_before_stream
        .store(true, Ordering::SeqCst);
    // Even with stream_is_mutation_free_before_poll enabled on the provider,
    // Allocate resets stream_pre_poll_unsent and marks remote_step_executed so
    // the post-allocation Stream checkpoint stays protected.
    provider.stream.store(true, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    // Save #1 is "alloc-prep", Save #2 is the post-allocation Stream checkpoint SECRET.
    // Cancel immediately after Save #2 so upload_stream_tracking_create is never polled.
    vault.cancel_on_save_count.store(2, Ordering::SeqCst);
    *vault.cancel_token.lock().unwrap() = Some(cancel.clone());
    let j = journal(&temp.path().join("allocated-stream-cancel"), &probe);
    let id = enqueue(&j, "icloud-allocated.bin");
    let worker = TransferWorker::new(j.clone(), provider.clone(), vault.clone(), cancel);
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        result.state,
        UploadState::VerifyRequired,
        "allocated remote slot must never be discarded as CreateNotSent on pre-poll cancel"
    );
    assert_eq!(vault.saves_seen.load(Ordering::SeqCst), 2);
    assert!(vault.cancel_token.lock().unwrap().is_none());
    assert_eq!(provider.streams.load(Ordering::SeqCst), 0);
    assert_eq!(j.lock().unwrap().get(id).unwrap().session_key, Some(id));
    assert_eq!(
        vault
            .values
            .lock()
            .unwrap()
            .get(&format!("upload/{id}"))
            .map(ExposeSecret::expose_secret),
        Some(SECRET)
    );
    assert_eq!(vault.values.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_uncommitted_disposal_survives_crash_after_vault_remove() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("verified-uncommitted-crash");
    let (probe, provider, vault) = fixture();
    provider.prepare_once.store(true, Ordering::SeqCst);
    provider.fail_inspect_once.store(true, Ordering::SeqCst);
    provider
        .reconciliation_uncertain
        .store(true, Ordering::SeqCst);
    let j = journal(&root, &probe);
    let id = enqueue(&j, "UncommittedCrash.txt");
    let worker = TransferWorker::new(
        j.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert_eq!(j.lock().unwrap().get(id).unwrap().session_key, Some(id));
    assert_eq!(vault.values.lock().unwrap().len(), 1);

    // Next verification proves Uncommitted, deletes vault[id], and crashes
    // immediately before persisting the post-disposal journal transition.
    provider.fail_inspect_once.store(true, Ordering::SeqCst);
    provider
        .reconciliation_uncertain
        .store(false, Ordering::SeqCst);
    vault.panic_after_remove.store(true, Ordering::SeqCst);
    j.lock().unwrap().request_retry(id).unwrap();
    let crashed = tokio::spawn({
        let j = j.clone();
        let provider = provider.clone();
        let vault = vault.clone();
        async move {
            let w = TransferWorker::new(j, provider, vault, CancellationToken::new());
            w.run_once().await
        }
    })
    .await;
    assert!(
        crashed.is_err(),
        "expected simulated crash after vault.remove"
    );
    assert!(vault.values.lock().unwrap().is_empty());
    drop(worker);
    drop(j);

    // Reopen runs startup crash recovery; the operation must recover to Pending
    // and upload cleanly instead of getting wedged in VerifyRequired with missing vault key.
    let reopened = journal(&root, &probe);
    let recovered_worker = TransferWorker::new(
        reopened.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    let recovered = recovered_worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        recovered.state,
        UploadState::Pending,
        "crash after verified-uncommitted vault removal permanently wedged create in VerifyRequired"
    );
    assert_eq!(
        recovered_worker.run_once().await.unwrap().unwrap().state,
        UploadState::Uploaded
    );
}

#[tokio::test]
async fn resumed_nested_stream_inspection_cancelled_before_first_poll_recovers_to_pending() {
    let temp = tempfile::tempdir().unwrap();
    let (probe, provider, vault) = fixture();
    provider.prepare_once.store(true, Ordering::SeqCst);
    provider.fail_inspect_once.store(true, Ordering::SeqCst);
    provider
        .reconciliation_uncertain
        .store(true, Ordering::SeqCst);
    let j = journal(&temp.path().join("resumed-nested-stream"), &probe);
    let id = enqueue(&j, "NestedCreate.txt");
    let first_worker = TransferWorker::new(
        j.clone(),
        provider.clone(),
        vault.clone(),
        CancellationToken::new(),
    );
    // Attempt 1 saves ResolveParent-style Prepared checkpoint and pauses in VerifyRequired
    // with a recorded session_key = Some(id).
    assert_eq!(
        first_worker.run_once().await.unwrap().unwrap().state,
        UploadState::VerifyRequired
    );
    assert_eq!(j.lock().unwrap().get(id).unwrap().session_key, Some(id));

    // Attempt 2 resumes from Verifying, performs non-mutating parent inspection
    // returning Stream(SECRET), saves SECRET (Save #2), and is cancelled before
    // upload_stream_tracking_create is first polled.
    provider
        .reconciliation_uncertain
        .store(false, Ordering::SeqCst);
    provider.stream.store(true, Ordering::SeqCst);
    provider
        .non_mutating_inspect_to_stream
        .store(true, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    vault.cancel_on_save_count.store(2, Ordering::SeqCst);
    *vault.cancel_token.lock().unwrap() = Some(cancel.clone());
    j.lock().unwrap().request_retry(id).unwrap();
    let second_worker = TransferWorker::new(j.clone(), provider, vault.clone(), cancel);
    let resumed = second_worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        resumed.state,
        UploadState::Pending,
        "resumed non-mutating nested-create inspection cancelled before PUT entered VerifyRequired"
    );
    assert!(j.lock().unwrap().get(id).unwrap().session_key.is_none());
    assert!(vault.values.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stream_checkpoint_publication_cancelled_during_vault_readback_recovers_to_pending() {
    for mode in ["direct", "prepared", "resumed"] {
        let temp = tempfile::tempdir().unwrap();
        let (probe, provider, vault) = fixture();
        let j = journal(&temp.path().join(format!("pub-cancel-{mode}")), &probe);
        let id = enqueue(&j, &format!("{mode}-create.bin"));

        let target_save = match mode {
            "direct" => {
                provider.stream.store(true, Ordering::SeqCst);
                1
            }
            "prepared" => {
                provider.prepare_once.store(true, Ordering::SeqCst);
                provider.stream.store(true, Ordering::SeqCst);
                provider
                    .non_mutating_inspect_to_stream
                    .store(true, Ordering::SeqCst);
                2
            }
            "resumed" => {
                provider.prepare_once.store(true, Ordering::SeqCst);
                provider.fail_inspect_once.store(true, Ordering::SeqCst);
                provider
                    .reconciliation_uncertain
                    .store(true, Ordering::SeqCst);
                let first = TransferWorker::new(
                    j.clone(),
                    provider.clone(),
                    vault.clone(),
                    CancellationToken::new(),
                );
                assert_eq!(
                    first.run_once().await.unwrap().unwrap().state,
                    UploadState::VerifyRequired
                );
                provider
                    .reconciliation_uncertain
                    .store(false, Ordering::SeqCst);
                provider.stream.store(true, Ordering::SeqCst);
                provider
                    .non_mutating_inspect_to_stream
                    .store(true, Ordering::SeqCst);
                j.lock().unwrap().request_retry(id).unwrap();
                2
            }
            _ => unreachable!(),
        };

        vault
            .pend_after_save_count
            .store(target_save, Ordering::SeqCst);
        let cancel = CancellationToken::new();
        let worker = Arc::new(TransferWorker::new(
            j.clone(),
            provider.clone(),
            vault.clone(),
            cancel.clone(),
        ));
        let w = worker.clone();
        let task = tokio::spawn(async move { w.run_once().await });
        tokio::time::timeout(Duration::from_secs(3), vault.save_published.notified())
            .await
            .expect("vault did not publish stream checkpoint");
        cancel.cancel();
        let interrupted = task.await.unwrap().unwrap().unwrap();
        assert_eq!(
            interrupted.state,
            UploadState::Pending,
            "{mode}: cancellation during stream checkpoint readback produced {interrupted:?}"
        );
        assert_eq!(provider.streams.load(Ordering::SeqCst), 0);
        assert!(j.lock().unwrap().get(id).unwrap().session_key.is_none());
        assert!(
            vault.values.lock().unwrap().is_empty(),
            "{mode}: published stream checkpoint was not disposed"
        );
    }
}
