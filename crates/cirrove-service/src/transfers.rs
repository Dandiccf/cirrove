//! Journal-driven transfer execution. Neither credential operations nor provider
//! requests run while the SQLite/spool mutex is held. Not enabled by the daemon yet.
use crate::journal::{
    CreationFailure, JournalError, ReplacementFailure, ReplacementReason, ReplacementStage,
    UnsentCheckpointCleanup, UploadJournal, UploadRecord, UploadState,
};
use cirrove_auth::CredentialVault;
use cirrove_core::upload::CreateDispatch;
use cirrove_core::upload::{
    Reconciliation, UploadError, UploadProvider, UploadRequest, UploadStep,
};
use cirrove_core::{CancellationToken, ProviderError};
use secrecy::SecretString;
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error(transparent)]
    Provider(#[from] UploadError),
    #[error("upload credential storage is unavailable")]
    Vault,
    #[error("local upload worker is unavailable")]
    Worker,
}
type Result<T> = std::result::Result<T, TransferError>;
#[derive(Debug)]
pub struct TransferResult {
    pub id: Uuid,
    pub state: UploadState,
    pub issue: Option<String>,
}

pub struct TransferWorker {
    journal: Arc<Mutex<UploadJournal>>,
    provider: Arc<dyn UploadProvider>,
    vault: Arc<dyn CredentialVault>,
    cancel: CancellationToken,
}
impl TransferWorker {
    pub fn new(
        journal: Arc<Mutex<UploadJournal>>,
        provider: Arc<dyn UploadProvider>,
        vault: Arc<dyn CredentialVault>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            journal,
            provider,
            vault,
            cancel,
        }
    }
    async fn local<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut UploadJournal) -> std::result::Result<T, JournalError> + Send + 'static,
    ) -> Result<T> {
        let journal = self.journal.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = journal.lock().map_err(|_| JournalError::Storage)?;
            action(&mut guard)
        })
        .await
        .map_err(|_| TransferError::Worker)?
        .map_err(Into::into)
    }
    async fn remote<T>(
        &self,
        deadline: Duration,
        call: impl Future<Output = cirrove_core::upload::Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled()=>Err(UploadError::Uncertain.into()),
            result=tokio::time::timeout(deadline,call)=>result.map_err(|_|TransferError::Provider(UploadError::Uncertain))?.map_err(Into::into),
        }
    }
    async fn credential<T>(&self, call: impl Future<Output = anyhow::Result<T>>) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled()=>Err(UploadError::Uncertain.into()),
            result=tokio::time::timeout(Duration::from_secs(30),call)=>result.map_err(|_|TransferError::Vault)?.map_err(|_|TransferError::Vault),
        }
    }
    fn vault_key(id: Uuid) -> String {
        format!("upload/{id}")
    }
    async fn load_checkpoint(&self, id: Uuid) -> Result<Option<SecretString>> {
        self.credential(self.vault.load(&Self::vault_key(id))).await
    }
    async fn checkpoint(
        &self,
        record: &UploadRecord,
        value: SecretString,
        offset: u64,
    ) -> Result<()> {
        let id = record.id;
        let attempt = record.attempt.ok_or(TransferError::Worker)?;
        // A deterministic per-operation key also recovers the narrow window
        // between saving a session credential and committing its journal reference.
        self.credential(self.vault.save(&Self::vault_key(id), value))
            .await?;
        self.local(move |j| j.record_session(id, attempt, id, offset))
            .await
    }
    async fn clean_checkpoint(&self, id: Uuid) {
        let _ = self.try_dispose_checkpoint(id).await;
    }
    async fn try_dispose_checkpoint(&self, id: Uuid) -> bool {
        let removed = matches!(
            tokio::time::timeout(
                Duration::from_secs(5),
                self.vault.remove(&Self::vault_key(id)),
            )
            .await,
            Ok(Ok(()))
        );
        if !removed {
            tracing::warn!("upload session credential is awaiting cleanup");
        }
        removed
    }
    /// Performs one eligible operation. Retry deadlines are durable and per file,
    /// so an unavailable transfer cannot monopolize the rest of the queue.
    pub async fn run_once(&self) -> Result<Option<TransferResult>> {
        if self.cancel.is_cancelled() {
            return Ok(None);
        }
        let record = self
            .local(|j| match j.claim_next_verification()? {
                Some(r) => Ok(Some(r)),
                None => j.claim_next(),
            })
            .await?;
        let Some(record) = record else {
            return Ok(None);
        };
        let mut failure = None;
        let mut creation_failure = None;
        let result = self
            .execute(&record, &mut failure, &mut creation_failure)
            .await;
        let id = record.id;
        match result {
            Ok(state) => Ok(Some(TransferResult {
                id,
                state,
                issue: None,
            })),
            Err(TransferError::Provider(UploadError::CreateNotSent(reason))) => {
                let delay = match &reason {
                    ProviderError::Throttled(delay) => {
                        Some(delay.saturating_add(Duration::from_secs(1)))
                    }
                    ProviderError::Unavailable | ProviderError::Cancelled => Some(
                        Duration::from_secs(2u64.pow(record.failed_attempts.min(6) + 1)),
                    ),
                    _ => None,
                };
                let attempt = record.attempt.ok_or(TransferError::Worker)?;
                if matches!(reason, ProviderError::Permission) {
                    creation_failure.get_or_insert(CreationFailure::PermissionBeforeDispatch);
                }
                // Persist the unsent decision and cleanup ownership while still
                // holding this attempt, remove the vault entry before any other
                // worker can claim `id`, and retain `unsent_checkpoint_cleanup`
                // across retries/crashes until vault removal succeeds.
                let (target_state, needs_vault_cleanup) = self
                    .local(move |j| {
                        j.begin_unsent_create_cleanup(id, attempt, delay, creation_failure)
                    })
                    .await?;
                let state = if needs_vault_cleanup {
                    if self.try_dispose_checkpoint(id).await {
                        self.local(move |j| j.finish_unsent_create_cleanup(id, attempt))
                            .await?
                    } else {
                        self.local(move |j| j.park_unsent_create_cleanup(id, attempt))
                            .await?
                    }
                } else {
                    target_state
                };
                Ok(Some(TransferResult {
                    id,
                    state,
                    issue: Some(reason.to_string()),
                }))
            }
            Err(error) => {
                let state = match &error {
                    TransferError::Provider(UploadError::Conflict) => UploadState::Conflict,
                    TransferError::Provider(UploadError::RetentionUnavailable) => {
                        tracing::warn!(
                            "could not verify OneDrive retention policy for replacement"
                        );
                        UploadState::Failed
                    }
                    TransferError::Provider(
                        UploadError::Invalid
                        | UploadError::Unsupported(_)
                        | UploadError::MissingAddRight
                        | UploadError::MissingEditRight
                        | UploadError::Checkout
                        | UploadError::ContentRestricted
                        | UploadError::Quota
                        | UploadError::InsufficientStorage
                        | UploadError::Provider(
                            ProviderError::Permission
                            | ProviderError::NotFound
                            | ProviderError::Authentication,
                        ),
                    ) => UploadState::Failed,
                    TransferError::Journal(JournalError::Corrupt) => UploadState::Failed,
                    _ => UploadState::VerifyRequired,
                };
                let delay = match &error {
                    TransferError::Provider(UploadError::Provider(ProviderError::Throttled(
                        delay,
                    ))) => delay.saturating_add(Duration::from_secs(1)),
                    _ => Duration::from_secs(2u64.pow(record.failed_attempts.min(6) + 1)),
                };
                let attempt = record.attempt.ok_or(TransferError::Worker)?;
                let creation_failure = match &error {
                    TransferError::Provider(UploadError::MissingAddRight) => {
                        Some(CreationFailure::MissingAddRight)
                    }
                    TransferError::Provider(UploadError::Provider(ProviderError::Permission)) => {
                        Some(CreationFailure::Permission)
                    }
                    _ => None,
                };
                self.local(move |j| {
                    j.defer_with_failure(id, attempt, state, delay, failure, creation_failure)
                })
                .await?;
                Ok(Some(TransferResult {
                    id,
                    state,
                    issue: Some(error.to_string()),
                }))
            }
        }
    }
    async fn execute(
        &self,
        record: &UploadRecord,
        failure: &mut Option<ReplacementFailure>,
        creation_failure: &mut Option<CreationFailure>,
    ) -> Result<UploadState> {
        let id = record.id;
        let operation = id.to_string();
        let attempt = record.attempt.ok_or(TransferError::Worker)?;
        if let Some(cleanup_target) = record.unsent_checkpoint_cleanup {
            // An earlier attempt established that no create was dispatched,
            // cleared session_key, and crashed or failed while removing its
            // local checkpoint. Finish disposal while exclusively holding this
            // attempt before any inspection or fresh begin_upload can run.
            if !self.try_dispose_checkpoint(id).await {
                return self
                    .local(move |j| j.defer_unfinished_unsent_cleanup(id, attempt))
                    .await;
            }
            if record.state == UploadState::Verifying
                || cleanup_target == UnsentCheckpointCleanup::Failed
            {
                return self
                    .local(move |j| j.finish_unsent_create_cleanup(id, attempt))
                    .await;
            }
            self.local(move |j| j.clear_unsent_create_cleanup_for_active_upload(id, attempt))
                .await?;
        }
        let request = UploadRequest {
            representation: record.representation.clone(),
            scope: record.scope.clone(),
            intent: record.intent.clone(),
            size: record.size,
            sha256: record.sha256.clone(),
        };
        // A stage includes the provider's metadata rechecks. It cannot tell
        // us which HTTP request failed. Never log the request or checkpoint.
        let mut observe = |stage: ReplacementStage, error: &TransferError| {
            if request.scope.provider != "onedrive"
                || !matches!(
                    request.intent,
                    cirrove_core::upload::UploadIntent::Replace { .. }
                )
            {
                return;
            }
            let TransferError::Provider(error) = error else {
                return;
            };
            let reason = match error {
                UploadError::MissingEditRight => {
                    tracing::warn!(
                        "OneDrive replacement stopped locally without Edit during {}",
                        stage.label()
                    );
                    ReplacementReason::Permission
                }
                UploadError::Provider(ProviderError::Permission) => {
                    tracing::warn!(
                        "OneDrive replacement permission failure during {}",
                        stage.label()
                    );
                    ReplacementReason::Permission
                }
                UploadError::Provider(ProviderError::Authentication) => {
                    ReplacementReason::Authentication
                }
                UploadError::Provider(ProviderError::NotFound) => ReplacementReason::NotFound,
                UploadError::Checkout => ReplacementReason::Checkout,
                UploadError::ContentRestricted => ReplacementReason::ContentRestricted,
                UploadError::RetentionUnavailable => ReplacementReason::RetentionUnavailable,
                UploadError::Quota => ReplacementReason::Quota,
                UploadError::InsufficientStorage => ReplacementReason::InsufficientStorage,
                _ => return,
            };
            *failure = Some(ReplacementFailure {
                stage,
                reason,
                missing_edit_right: matches!(error, UploadError::MissingEditRight),
            });
        };
        if let Some(location) = self.provider.staged_recovery_location(&operation, &request) {
            // The provider is still untouched. Reserve the old-ID owner before
            // begin, inspect or reconcile can make a remote request.
            self.local(move |j| j.reserve_identity_handoff(id, attempt, location))
                .await?;
        }
        let mut saved_checkpoint = None;
        let mut session_gone = false;
        let mut recorded_session_key = record.session_key;
        let eligible_create_preflight = matches!(
            request.intent,
            cirrove_core::upload::UploadIntent::Create { .. }
        ) && record.representation.is_file_bytes()
            && record.transferred_bytes == 0
            && record.remote.is_none()
            && record.identity_handoff.is_none();
        // Track provenance, not journal state: only a direct fresh begin may
        // authorize the one-shot allocation callback in this execution.
        let mut allocation_allowed = false;
        let mut stream_pre_poll_unsent = false;
        let mut step = if record.state == UploadState::Verifying {
            let checkpoint = self
                .load_checkpoint(recorded_session_key.unwrap_or(id))
                .await?;
            match checkpoint {
                Some(checkpoint) => {
                    if recorded_session_key.is_none() {
                        // Repair the missing journal reference before inspection
                        // can commit an empty create and lose its receipt/vault.
                        self.local(move |j| j.repair_verifying_session_key(id, attempt, id))
                            .await?;
                        recorded_session_key = Some(id);
                    }
                    saved_checkpoint = Some(checkpoint.clone());
                    let mut inspect_dispatch = CreateDispatch::Unknown;
                    match self
                        .remote(self.provider.inspection_timeout(&request), async {
                            inspect_dispatch = CreateDispatch::Unknown;
                            self.provider
                                .inspect_upload_tracking_create(
                                    &operation,
                                    &request,
                                    &checkpoint,
                                    &self.cancel,
                                    &mut inspect_dispatch,
                                )
                                .await
                        })
                        .await
                        .inspect_err(|e| observe(ReplacementStage::Inspect, e))
                    {
                        Ok(step) => {
                            stream_pre_poll_unsent = eligible_create_preflight
                                && matches!(step, UploadStep::Stream(_))
                                && inspect_dispatch == CreateDispatch::Checking;
                            Some(step)
                        }
                        // A saved session can report a stale success receipt
                        // after the file has already advanced. Exact-ID and
                        // digest reconciliation decides whether it committed;
                        // an uncertain inspection must never trigger a blind
                        // second upload.
                        Err(TransferError::Provider(UploadError::SessionGone)) => {
                            session_gone = true;
                            None
                        }
                        Err(TransferError::Provider(
                            UploadError::CheckpointInvalid | UploadError::Uncertain,
                        )) => None,
                        Err(error) => return Err(error),
                    }
                }
                None if recorded_session_key.is_none()
                    && self
                        .provider
                        .begin_is_mutation_free_until_checkpoint(&request) =>
                {
                    // This provider's begin returned no remote side effect, and
                    // the journal never confirmed a checkpoint. A checkpoint
                    // saved just before a failed journal update also precedes
                    // every remote mutation. A *recorded* key that later went
                    // missing must instead remain uncertain.
                    let must_dispose = self
                        .local(move |j| j.begin_verified_uncommitted_cleanup(id, attempt, true))
                        .await?;
                    if must_dispose {
                        if self.try_dispose_checkpoint(id).await {
                            return self
                                .local(move |j| j.finish_unsent_create_cleanup(id, attempt))
                                .await;
                        }
                        return self
                            .local(move |j| j.park_unsent_create_cleanup(id, attempt))
                            .await;
                    }
                    return Ok(UploadState::Pending);
                }
                None => None,
            }
        } else {
            let next = if self.provider.requires_begin_payload(&request) {
                let file = self.local(move |j| j.payload(id)).await?;
                self.remote(
                    Duration::from_secs(125),
                    self.provider.begin_upload_from_payload_for_operation(
                        &operation,
                        &request,
                        file,
                        &self.cancel,
                    ),
                )
                .await
                .inspect_err(|e| observe(ReplacementStage::Begin, e))?
            } else {
                // Cancellation can win before the first poll. Once polled,
                // only the provider can establish that a create is unsent.
                let mut dispatch = if record.is_fresh_create() {
                    CreateDispatch::Checking
                } else {
                    CreateDispatch::Unknown
                };
                let result = self
                    .remote(Duration::from_secs(125), async {
                        dispatch = CreateDispatch::Unknown;
                        self.provider
                            .begin_upload_tracking_create(
                                &operation,
                                &request,
                                &self.cancel,
                                &mut dispatch,
                            )
                            .await
                    })
                    .await
                    .inspect_err(|e| observe(ReplacementStage::Begin, e));
                match result {
                    Err(TransferError::Provider(UploadError::MissingAddRight))
                        if dispatch == CreateDispatch::Checking =>
                    {
                        *creation_failure = Some(CreationFailure::MissingAddRight);
                        return Err(UploadError::CreateNotSent(ProviderError::Permission).into());
                    }
                    Err(TransferError::Provider(UploadError::Uncertain))
                        if dispatch == CreateDispatch::Checking =>
                    {
                        return Err(UploadError::CreateNotSent(ProviderError::Unavailable).into());
                    }
                    other => other?,
                }
            };
            allocation_allowed = matches!(next, UploadStep::Allocate(_));
            stream_pre_poll_unsent = matches!(next, UploadStep::Stream(_))
                && record.is_fresh_create()
                && self.provider.stream_is_mutation_free_before_poll(&request);
            Some(next)
        };
        if step.is_none() {
            match self
                .remote(
                    Duration::from_secs(15 * 60),
                    self.provider.reconcile_upload_for_operation(
                        &operation,
                        &request,
                        saved_checkpoint.as_ref(),
                        &self.cancel,
                    ),
                )
                .await
                .inspect_err(|e| observe(ReplacementStage::Reconcile, e))?
            {
                Reconciliation::PackageHandoffCommitted(receipt) => {
                    step = Some(UploadStep::PackageHandoffComplete(receipt));
                }
                Reconciliation::PackageCommitted(receipt) => {
                    step = Some(UploadStep::PackageComplete(receipt))
                }
                Reconciliation::Committed(node) => step = Some(UploadStep::Complete(node)),
                Reconciliation::HandoffCommitted { current, backup } => {
                    step = Some(UploadStep::HandoffComplete { current, backup });
                }
                Reconciliation::Conflict => return Err(UploadError::Conflict.into()),
                Reconciliation::Uncommitted => {
                    if recorded_session_key.is_some()
                        && saved_checkpoint.is_none()
                        && matches!(
                            request.intent,
                            cirrove_core::upload::UploadIntent::Create { .. }
                        )
                    {
                        return Err(UploadError::Uncertain.into());
                    }
                    let restart = if recorded_session_key.is_some() || saved_checkpoint.is_some() {
                        self.remote(
                            Duration::from_secs(125),
                            self.provider.restart_verified_upload(
                                &request,
                                saved_checkpoint.as_ref(),
                                session_gone,
                                &self.cancel,
                            ),
                        )
                        .await
                        .inspect_err(|e| observe(ReplacementStage::Restart, e))?
                    } else {
                        None
                    };
                    if let Some(progress) = restart {
                        // Replace the previous binding durably before sending bytes.
                        step = Some(UploadStep::Continue(progress));
                    } else {
                        // Keep the local snapshot. A new attempt will get a fresh
                        // remote session and independently enforce its preconditions.
                        // Persist cleanup ownership before disposing the vault entry
                        // so a crash after removal never leaves a recorded key with
                        // an empty vault.
                        let needs_cleanup =
                            recorded_session_key.is_some() || saved_checkpoint.is_some();
                        let must_dispose = self
                            .local(move |j| {
                                j.begin_verified_uncommitted_cleanup(id, attempt, needs_cleanup)
                            })
                            .await?;
                        if must_dispose {
                            if self.try_dispose_checkpoint(id).await {
                                return self
                                    .local(move |j| j.finish_unsent_create_cleanup(id, attempt))
                                    .await;
                            }
                            return self
                                .local(move |j| j.park_unsent_create_cleanup(id, attempt))
                                .await;
                        }
                        return Ok(UploadState::Pending);
                    }
                }
            }
        }
        let mut step = step.ok_or(TransferError::Worker)?;
        // A verifier may replace one definitely gone transport session while
        // retaining the provider identity saved inside its prepared checkpoint.
        // One transition per run bounds a provider that returns Prepared again.
        let mut prepared_allowed = true;
        // A staged provider may need more than one externally visible commit
        // (for example, moving the old iCloud ID to recovery before installing
        // the new ID). Persist each phase checkpoint before its next request.
        let mut commit_steps = 0u8;
        let mut remote_step_executed = false;
        let mut payload = None;
        loop {
            if self.cancel.is_cancelled() {
                if matches!(step, UploadStep::Stream(_))
                    && !remote_step_executed
                    && stream_pre_poll_unsent
                {
                    return Err(UploadError::CreateNotSent(ProviderError::Cancelled).into());
                }
                return Err(UploadError::Uncertain.into());
            }
            step = match step {
                UploadStep::Allocate(checkpoint) if allocation_allowed => {
                    allocation_allowed = false;
                    prepared_allowed = false;
                    remote_step_executed = true;
                    stream_pre_poll_unsent = false;
                    self.checkpoint(record, checkpoint.clone(), 0).await?;
                    if self.cancel.is_cancelled() {
                        return Err(UploadError::Uncertain.into());
                    }
                    let next = self
                        .remote(
                            Duration::from_secs(125),
                            self.provider.allocate_upload_for_operation(
                                &operation,
                                &request,
                                &checkpoint,
                                &self.cancel,
                            ),
                        )
                        .await?;
                    if matches!(next, UploadStep::Allocate(_) | UploadStep::Prepared(_)) {
                        return Err(UploadError::Uncertain.into());
                    }
                    next
                }
                UploadStep::Allocate(_) => return Err(UploadError::Uncertain.into()),
                UploadStep::Prepared(checkpoint) if prepared_allowed => {
                    prepared_allowed = false;
                    self.checkpoint(record, checkpoint.clone(), 0).await?;
                    let mut inspect_dispatch = CreateDispatch::Unknown;
                    let next = self
                        .remote(self.provider.inspection_timeout(&request), async {
                            inspect_dispatch = CreateDispatch::Unknown;
                            self.provider
                                .inspect_upload_tracking_create(
                                    &operation,
                                    &request,
                                    &checkpoint,
                                    &self.cancel,
                                    &mut inspect_dispatch,
                                )
                                .await
                        })
                        .await?;
                    stream_pre_poll_unsent = !remote_step_executed
                        && eligible_create_preflight
                        && matches!(next, UploadStep::Stream(_))
                        && inspect_dispatch == CreateDispatch::Checking;
                    next
                }
                UploadStep::Prepared(_) => return Err(UploadError::Invalid.into()),
                UploadStep::PackageHandoffComplete(receipt) => {
                    self.local(move |j| j.acknowledge_package_handoff(id, attempt, *receipt))
                        .await?;
                    self.clean_checkpoint(id).await;
                    return Ok(UploadState::Uploaded);
                }
                UploadStep::PackageComplete(receipt) => {
                    self.local(move |j| j.acknowledge_package(id, attempt, receipt))
                        .await?;
                    self.clean_checkpoint(id).await;
                    return Ok(UploadState::Uploaded);
                }
                UploadStep::Complete(node) => {
                    self.local(move |j| j.acknowledge(id, attempt, node))
                        .await?;
                    self.clean_checkpoint(id).await;
                    // Payload retention is a separate policy decision after the
                    // durable receipt; this worker never deletes an edited file.
                    return Ok(UploadState::Uploaded);
                }
                UploadStep::HandoffComplete { current, backup } => {
                    self.local(move |j| {
                        j.acknowledge_identity_handoff(id, attempt, current, backup)
                    })
                    .await?;
                    self.clean_checkpoint(id).await;
                    return Ok(UploadState::Uploaded);
                }
                UploadStep::Commit(checkpoint) => {
                    prepared_allowed = false;
                    remote_step_executed = true;
                    stream_pre_poll_unsent = false;
                    commit_steps = commit_steps.saturating_add(1);
                    if commit_steps > 4 {
                        return Err(UploadError::Invalid.into());
                    }
                    let fallback = self
                        .provider
                        .unpolled_commit_checkpoint(&request, &checkpoint);
                    if let Err(error) = self
                        .checkpoint(record, checkpoint.clone(), request.size)
                        .await
                    {
                        if let Some(resumable) = fallback {
                            let _ = tokio::time::timeout(
                                Duration::from_secs(5),
                                self.vault.save(&Self::vault_key(id), resumable),
                            )
                            .await;
                        }
                        return Err(error);
                    }
                    let mut commit_dispatch = if fallback.is_some() {
                        CreateDispatch::Checking
                    } else {
                        CreateDispatch::Unknown
                    };
                    let result = self
                        .remote(self.provider.commit_timeout(&request), async {
                            commit_dispatch = if fallback.is_some() {
                                CreateDispatch::Checking
                            } else {
                                CreateDispatch::Unknown
                            };
                            self.provider
                                .commit_upload_tracking_create(
                                    &operation,
                                    &request,
                                    &checkpoint,
                                    &self.cancel,
                                    &mut commit_dispatch,
                                )
                                .await
                        })
                        .await;
                    let definite_pre_assembly_refusal = matches!(
                        &result,
                        Err(TransferError::Provider(
                            UploadError::Locked
                                | UploadError::InsufficientStorage
                                | UploadError::Provider(
                                    ProviderError::Authentication | ProviderError::Permission
                                )
                        ))
                    );
                    if result.is_err()
                        && (commit_dispatch == CreateDispatch::Checking
                            || definite_pre_assembly_refusal)
                        && let Some(resumable) = fallback
                    {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(5),
                            self.vault.save(&Self::vault_key(id), resumable),
                        )
                        .await;
                    }
                    let next = result.inspect_err(|e| observe(ReplacementStage::Commit, e))?;
                    if !matches!(
                        next,
                        UploadStep::Commit(_)
                            | UploadStep::Complete(_)
                            | UploadStep::PackageComplete(_)
                            | UploadStep::PackageHandoffComplete(_)
                            | UploadStep::HandoffComplete { .. }
                    ) {
                        return Err(UploadError::Uncertain.into());
                    }
                    next
                }
                UploadStep::Continue(progress) => {
                    prepared_allowed = false;
                    remote_step_executed = true;
                    stream_pre_poll_unsent = false;
                    if progress.length == 0
                        || progress.length > 16 * 1024 * 1024
                        || progress.offset >= request.size
                        || progress.length as u64 > request.size - progress.offset
                    {
                        return Err(UploadError::Invalid.into());
                    }
                    self.checkpoint(record, progress.checkpoint.clone(), progress.offset)
                        .await?;
                    if payload.is_none() {
                        payload = Some(tokio::fs::File::from_std(
                            self.local(move |j| j.payload(id)).await?,
                        ));
                    }
                    let file = payload.as_mut().ok_or(TransferError::Worker)?;
                    file.seek(std::io::SeekFrom::Start(progress.offset))
                        .await
                        .map_err(|_| TransferError::Worker)?;
                    let mut bytes = vec![0; progress.length as usize];
                    file.read_exact(&mut bytes)
                        .await
                        .map_err(|_| TransferError::Worker)?;
                    let next = self
                        .remote(
                            Duration::from_secs(125),
                            self.provider.upload_part_for_operation(
                                &operation,
                                &request,
                                &progress.checkpoint,
                                progress.offset,
                                bytes,
                                &self.cancel,
                            ),
                        )
                        .await
                        .inspect_err(|e| observe(ReplacementStage::Range, e))?;
                    if let UploadStep::Continue(next) = &next
                        && next.offset < progress.offset + u64::from(progress.length)
                    {
                        return Err(UploadError::Uncertain.into());
                    }
                    next
                }
                UploadStep::Stream(checkpoint) => {
                    prepared_allowed = false;
                    let pre_poll_unsent = !remote_step_executed && stream_pre_poll_unsent;
                    stream_pre_poll_unsent = false;
                    let next = if pre_poll_unsent {
                        let file = self.local(move |j| j.payload(id)).await?;
                        self.local(move |j| j.arm_unsent_stream_publication(id, attempt))
                            .await?;
                        if let Err(error) = self
                            .credential(self.vault.save(&Self::vault_key(id), checkpoint.clone()))
                            .await
                        {
                            return match error {
                                TransferError::Provider(UploadError::Uncertain)
                                | TransferError::Vault => {
                                    let reason = if self.cancel.is_cancelled() {
                                        ProviderError::Cancelled
                                    } else {
                                        ProviderError::Unavailable
                                    };
                                    Err(UploadError::CreateNotSent(reason).into())
                                }
                                other => Err(other),
                            };
                        }
                        if self.cancel.is_cancelled() {
                            return Err(UploadError::CreateNotSent(ProviderError::Cancelled).into());
                        }
                        self.local(move |j| j.commit_stream_session_before_poll(id, attempt, id))
                            .await?;
                        let mut dispatch = CreateDispatch::Checking;
                        let result = self
                            .remote(Duration::from_secs(900), async {
                                dispatch = CreateDispatch::Unknown;
                                self.provider
                                    .upload_stream_tracking_create(
                                        &operation,
                                        &request,
                                        &checkpoint,
                                        file,
                                        &self.cancel,
                                        &mut dispatch,
                                    )
                                    .await
                            })
                            .await;
                        match result {
                            Err(TransferError::Provider(UploadError::Uncertain))
                                if dispatch == CreateDispatch::Checking =>
                            {
                                let reason = if self.cancel.is_cancelled() {
                                    ProviderError::Cancelled
                                } else {
                                    ProviderError::Unavailable
                                };
                                return Err(UploadError::CreateNotSent(reason).into());
                            }
                            other => other?,
                        }
                    } else {
                        self.checkpoint(record, checkpoint.clone(), 0).await?;
                        let file = self.local(move |j| j.payload(id)).await?;
                        let mut dispatch = CreateDispatch::Unknown;
                        self.remote(
                            Duration::from_secs(900),
                            self.provider.upload_stream_tracking_create(
                                &operation,
                                &request,
                                &checkpoint,
                                file,
                                &self.cancel,
                                &mut dispatch,
                            ),
                        )
                        .await?
                    };
                    if !matches!(
                        next,
                        UploadStep::Commit(_)
                            | UploadStep::Complete(_)
                            | UploadStep::PackageComplete(_)
                            | UploadStep::PackageHandoffComplete(_)
                    ) {
                        return Err(UploadError::Uncertain.into());
                    }
                    next
                }
            };
        }
    }
}
