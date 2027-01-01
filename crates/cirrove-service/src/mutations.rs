//! Durable namespace execution; ordinary account mounts remain read-only.
use crate::journal::{JournalError, MutationState, UploadJournal};
use cirrove_core::mutation::{
    MutationError, MutationIntent, MutationProvider, MutationReconciliation,
};
use cirrove_core::upload::CreateDispatch;
use cirrove_core::{CancellationToken, ProviderError};
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

pub struct MutationWorker {
    journal: Arc<Mutex<UploadJournal>>,
    provider: Arc<dyn MutationProvider>,
    cancel: CancellationToken,
}
#[derive(Debug)]
pub struct MutationResult {
    pub id: Uuid,
    pub state: MutationState,
    pub issue: Option<String>,
}
impl MutationWorker {
    pub fn new(
        journal: Arc<Mutex<UploadJournal>>,
        provider: Arc<dyn MutationProvider>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            journal,
            provider,
            cancel,
        }
    }
    async fn local<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut UploadJournal) -> Result<T, JournalError> + Send + 'static,
    ) -> Result<T, JournalError> {
        let journal = self.journal.clone();
        tokio::task::spawn_blocking(move || {
            action(&mut *journal.lock().map_err(|_| JournalError::Storage)?)
        })
        .await
        .map_err(|_| JournalError::Storage)?
    }
    async fn remote<T>(
        &self,
        call: impl Future<Output = cirrove_core::mutation::Result<T>>,
    ) -> cirrove_core::mutation::Result<T> {
        tokio::select! { biased;
            _=self.cancel.cancelled()=>Err(MutationError::Uncertain),
            result=tokio::time::timeout(Duration::from_secs(130),call)=>
                result.unwrap_or(Err(MutationError::Uncertain)),
        }
    }
    pub async fn run_once(&self) -> Result<Option<MutationResult>, JournalError> {
        if self.cancel.is_cancelled() {
            return Ok(None);
        }
        let Some(mut record) = self.local(|j| j.claim_mutation()).await? else {
            return Ok(None);
        };
        let id = record.id;
        let operation = id.to_string();
        let attempt = record.attempt.ok_or(JournalError::Stale)?;
        if record.state == MutationState::Applying && record.prepared_item.is_none() {
            match self
                .remote(self.provider.prepare_mutation_for_operation(
                    &operation,
                    &record.request,
                    &self.cancel,
                ))
                .await
            {
                Ok(Some(item)) => {
                    let saved = item.clone();
                    self.local(move |j| j.record_prepared_mutation(id, attempt, saved))
                        .await?;
                    record.prepared_item = Some(item);
                }
                Ok(None) => {}
                Err(error) => {
                    // Preparation is non-mutating, but a stale source revision is
                    // still a conflict. Repeating the same request cannot resolve it.
                    let state = match &error {
                        MutationError::Conflict
                        | MutationError::Provider(ProviderError::VersionChanged) => {
                            MutationState::Conflict
                        }
                        MutationError::Invalid
                        | MutationError::MetadataRestricted
                        | MutationError::DeletionRestricted
                        | MutationError::RetentionUnavailable
                        | MutationError::Unsupported(_)
                        | MutationError::Quota
                        | MutationError::InsufficientStorage
                        | MutationError::Provider(
                            ProviderError::Permission
                            | ProviderError::Authentication
                            | ProviderError::NotFound,
                        ) => MutationState::Failed,
                        _ => MutationState::Pending,
                    };
                    let delay = match &error {
                        MutationError::Provider(ProviderError::Throttled(delay)) => {
                            delay.saturating_add(Duration::from_secs(1))
                        }
                        _ => Duration::from_secs(2u64.pow(record.failed_attempts.min(6) + 1)),
                    };
                    if state != MutationState::Pending {
                        self.local(move |j| {
                            j.fail_mutation_before_dispatch(id, attempt, state, delay)
                        })
                        .await?;
                    } else {
                        self.local(move |j| j.defer_mutation_preparation(id, attempt, delay))
                            .await?;
                    }
                    return Ok(Some(MutationResult {
                        id,
                        state,
                        issue: Some(error.to_string()),
                    }));
                }
            }
        }
        let result = if record.state == MutationState::Verifying {
            self.remote(self.provider.reconcile_operation(
                &operation,
                &record.request,
                record.prepared_item.as_deref(),
                &self.cancel,
            ))
            .await
        } else {
            // A cancellation between preparation and the first poll
            // cannot have sent any unprepared mutation.
            let mut dispatch = if record.prepared_item.is_none() {
                CreateDispatch::Checking
            } else {
                CreateDispatch::Unknown
            };
            let result = self
                .remote(async {
                    dispatch = CreateDispatch::Unknown;
                    self.provider
                        .mutate_tracking_create(
                            &operation,
                            &record.request,
                            record.prepared_item.as_deref(),
                            &self.cancel,
                            &mut dispatch,
                        )
                        .await
                })
                .await;
            match result {
                Err(MutationError::Uncertain) if dispatch == CreateDispatch::Checking => {
                    Err(MutationError::CreateNotSent(ProviderError::Unavailable))
                }
                other => other.map(MutationReconciliation::Applied),
            }
        };
        let (state, issue) = match result {
            Err(MutationError::CreateNotSent(reason)) => {
                let delay = match &reason {
                    ProviderError::Throttled(delay) => {
                        Some(delay.saturating_add(Duration::from_secs(1)))
                    }
                    ProviderError::Unavailable | ProviderError::Cancelled => Some(
                        Duration::from_secs(2u64.pow(record.failed_attempts.min(6) + 1)),
                    ),
                    _ => None,
                };
                let state = if let Some(delay) = delay {
                    self.local(move |j| j.defer_mutation_preparation(id, attempt, delay))
                        .await?;
                    MutationState::Pending
                } else {
                    if matches!(record.request.intent, MutationIntent::CreateFolder { .. }) {
                        self.local(move |j| j.fail_unsent_create(id, attempt))
                            .await?;
                    } else {
                        self.local(move |j| {
                            j.defer_mutation(id, attempt, MutationState::Failed, Duration::ZERO)
                        })
                        .await?;
                    }
                    MutationState::Failed
                };
                (state, Some(reason.to_string()))
            }
            Ok(MutationReconciliation::AppliedWithVerifiedContent { receipt, proof }) => {
                let state = self
                    .local(move |j| j.acknowledge_verified_mutation(id, attempt, receipt, proof))
                    .await?;
                (state, None)
            }
            Ok(MutationReconciliation::Applied(receipt)) => {
                let state = self
                    .local(move |j| j.acknowledge_mutation(id, attempt, receipt))
                    .await?;
                let issue = match state {
                    MutationState::Conflict => Some("remote content changed during an uncertain rename; local edits retained".into()),
                    MutationState::NeedsReview => Some("cannot verify the content version after an uncertain rename; local edits retained".into()),
                    _ => None,
                };
                (state, issue)
            }
            Ok(MutationReconciliation::Uncommitted) => {
                self.local(move |j| j.retry_uncommitted_mutation(id, attempt))
                    .await?;
                (MutationState::Pending, None)
            }
            other => {
                let (state, issue, delay) = match other {
                    Ok(MutationReconciliation::Conflict) => (
                        MutationState::Conflict,
                        "remote item changed; resolve the conflict".into(),
                        Duration::ZERO,
                    ),
                    Ok(MutationReconciliation::Indeterminate) => (
                        MutationState::NeedsReview,
                        "cannot establish the remote result; review the retained operation".into(),
                        Duration::ZERO,
                    ),
                    Err(error) => {
                        let state = match &error {
                            MutationError::Conflict => MutationState::Conflict,
                            MutationError::Invalid
                            | MutationError::MetadataRestricted
                            | MutationError::DeletionRestricted
                            | MutationError::RetentionUnavailable
                            | MutationError::Unsupported(_)
                            | MutationError::Quota
                            | MutationError::InsufficientStorage
                            | MutationError::Provider(
                                ProviderError::Permission
                                | ProviderError::Authentication
                                | ProviderError::NotFound,
                            ) => MutationState::Failed,
                            _ => MutationState::VerifyRequired,
                        };
                        let delay = match &error {
                            MutationError::Provider(ProviderError::Throttled(delay)) => {
                                delay.saturating_add(Duration::from_secs(1))
                            }
                            _ => Duration::from_secs(2u64.pow(record.failed_attempts.min(6) + 1)),
                        };
                        (state, error.to_string(), delay)
                    }
                    _ => return Err(JournalError::Stale),
                };
                self.local(move |j| j.defer_mutation(id, attempt, state, delay))
                    .await?;
                (state, Some(issue))
            }
        };
        Ok(Some(MutationResult { id, state, issue }))
    }
}
