use super::*;
#[cfg(test)]
mod receipt_sources;
mod relocations;
use crate::journal::MutationState;
use cirrove_core::mutation::{MutationIntent, Result as MutationResult, VerifiedMutationContent};
use cirrove_icloud::{
    ICloudFileMove, ICloudFileRename, ICloudFileTrash, ICloudFolderCreate, ICloudFolderMove,
    ICloudFolderRename, ICloudFolderTrash, ICloudReadSession, SealedSessionVault,
};
pub(super) use relocations::temporary_name;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderPlan {
    version: u8,
    request: MutationRequest,
    destination: Option<Node>,
    #[serde(default)]
    original_sha256: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlanPhase {
    Prepared,
    // Legacy plans had no phase and must remain potentially sent.
    #[default]
    Sent,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedPlan {
    #[serde(default)]
    phase: PlanPhase,
    operation: Uuid,
    prepared: Option<String>,
    plan: FolderPlan,
}

fn local_error(error: UploadError) -> MutationError {
    match error {
        UploadError::Conflict => MutationError::Conflict,
        UploadError::Invalid => MutationError::Invalid,
        _ => MutationError::Uncertain,
    }
}

impl ICloudWriteProvider {
    async fn mutation_source(
        &self,
        before: &Node,
        request: &MutationRequest,
        operation: Option<Uuid>,
    ) -> MutationResult<Node> {
        if before.kind == NodeKind::Folder {
            return self
                .parent_excluding(&before.id, None, operation)
                .await
                .map_err(local_error);
        }
        if before.kind != NodeKind::File
            || before.size > cirrove_icloud::MAX_WRITE_FILE_SIZE
            || before.package
            || before.target.is_some()
        {
            return Err(MutationError::Unsupported("iCloud file verification limit"));
        }
        let (metadata, scope, id) = (self.metadata.clone(), self.scope.clone(), before.id.clone());
        let authority = operation.map(|id| (id, request.clone()));
        let journal = self.journal.clone();
        tokio::task::spawn_blocking(move || {
            let journal_guard = journal.lock().map_err(|_| MutationError::Uncertain)?;
            let store = Store::open(&metadata).map_err(|_| MutationError::Uncertain)?;
            store
                .with_node_snapshot(|snapshot| {
                    let source = match snapshot
                        .node(&scope, &id)
                        .map_err(|_| MutationError::Uncertain)?
                    {
                        Some(source) => source,
                        None => {
                            let (operation, request) = authority.ok_or(MutationError::Conflict)?;
                            let confirmed = journal_guard
                                .confirmed_file_mutation_base(operation, &request)
                                .map_err(|_| MutationError::Conflict)?
                                .ok_or(MutationError::Conflict)?;
                            if !ancestry::never_indexed_on(snapshot, &scope, &confirmed)
                                .map_err(local_error)?
                            {
                                return Err(MutationError::Conflict);
                            }
                            confirmed
                        }
                    };
                    let parent = source.parent_id.as_deref().ok_or(MutationError::Conflict)?;
                    ancestry::folder_chain_on(snapshot, &journal_guard, &scope, parent, operation)
                        .map_err(local_error)?;
                    Ok(source)
                })
                .map_err(|_| MutationError::Uncertain)?
        })
        .await
        .map_err(|_| MutationError::Uncertain)?
    }

    async fn capture_original_digest(
        &self,
        before: &Node,
        cancel: &CancellationToken,
    ) -> MutationResult<String> {
        let parent = before.parent_id.as_deref().ok_or(MutationError::Invalid)?;
        let etag = before.etag.as_deref().ok_or(MutationError::Invalid)?;
        // Reuse the bounded streaming verifier; no file bytes or session values
        // enter the metadata index, diagnostics or public journal records.
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(MutationError::Uncertain),
            result = async {
                let vault = SealedSessionVault::new(&self.state, &self.scope.account).map_err(|_| MutationError::Invalid)?;
                let snapshot = vault.load(&self.credential_id).await.map_err(cirrove_icloud::mutation_error)?.ok_or(MutationError::Uncertain)?;
                let mut session = ICloudReadSession::from_session_snapshot(&snapshot, &self.apple_id).map_err(cirrove_icloud::mutation_error)?;
                session.hash_file_in_folder_for_revision(parent, &before.id, etag, before.size).await.map_err(cirrove_icloud::mutation_error)
            } => result,
        }
    }

    fn mutation_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
    ) -> MutationResult<Uuid> {
        request.validate()?;
        if request.scope != self.scope {
            return Err(MutationError::Invalid);
        }
        let id = Uuid::parse_str(operation).map_err(|_| MutationError::Invalid)?;
        let journal = self.journal.lock().map_err(|_| MutationError::Uncertain)?;
        let row = journal.mutation(id).map_err(|_| MutationError::Invalid)?;
        if row.request != *request
            || !matches!(
                row.state,
                MutationState::Pending
                    | MutationState::Applying
                    | MutationState::Verifying
                    | MutationState::VerifyRequired
                    | MutationState::Failed
            )
        {
            return Err(MutationError::Invalid);
        }
        Ok(id)
    }

    #[cfg(test)]
    async fn folder_plan(&self, request: &MutationRequest) -> MutationResult<FolderPlan> {
        self.folder_plan_with_operation(request, None).await
    }

    async fn validate_source(
        &self,
        request: &MutationRequest,
        operation: Option<Uuid>,
    ) -> MutationResult<()> {
        request.validate()?;
        if matches!(request.intent, MutationIntent::TrashNativeDocument { .. }) {
            return Err(MutationError::Unsupported(
                "native document Trash adapter unavailable",
            ));
        }
        if request.scope != self.scope {
            return Err(MutationError::Invalid);
        }
        if let Some(before) = request.intent.before() {
            if !matches!(before.kind, NodeKind::Folder | NodeKind::File)
                || before.package
                || before.target.is_some()
                || before.id == ROOT_ID
            {
                return Err(MutationError::Invalid);
            }
            let mut current = self.mutation_source(before, request, operation).await?;
            let mut expected = before.clone();
            if before.kind == NodeKind::File {
                // Listings and upload receipts use different local content
                // annotations. Apple's ETag is the mutation precondition;
                // independent digest verification still precedes any request.
                current.content_version = None;
                expected.content_version = None;
            } else if matches!(
                request.intent,
                MutationIntent::Relocate { .. } | MutationIntent::RemoveFolder { .. }
            ) {
                // A folder's ETag also advances when a child is added, moved out
                // or trashed, which neither moves, renames nor populates an
                // empty folder. The adapter observes the current revision (and,
                // for removal, verifies emptiness under it) and sends that one
                // as its precondition.
                current.etag = None;
                expected.etag = None;
            }
            if current != expected {
                return Err(MutationError::Conflict);
            }
        }
        Ok(())
    }

    async fn folder_plan_with_operation(
        &self,
        request: &MutationRequest,
        operation: Option<Uuid>,
    ) -> MutationResult<FolderPlan> {
        self.validate_source(request, operation).await?;
        let destination = match &request.intent {
            MutationIntent::CreateFolder { parent, .. } => Some(
                self.parent_excluding(parent, None, operation)
                    .await
                    .map_err(local_error)?,
            ),
            MutationIntent::Relocate {
                before,
                parent,
                name,
            } if before.parent_id.as_deref() != Some(parent) => {
                if name != &before.name {
                    return Err(MutationError::Unsupported(
                        "combined iCloud move and rename",
                    ));
                }
                Some(
                    self.parent_excluding(parent, Some(before.id.clone()), operation)
                        .await
                        .map_err(local_error)?,
                )
            }
            MutationIntent::Relocate { .. }
            | MutationIntent::RemoveFolder { .. }
            | MutationIntent::RemoveFile { .. }
            | MutationIntent::TrashNativeDocument { .. } => None,
        };
        let plan = FolderPlan {
            version: 1,
            request: request.clone(),
            destination,
            original_sha256: None,
        };
        if !request
            .intent
            .before()
            .is_some_and(|node| node.kind == NodeKind::File)
        {
            self.folder_adapter(&plan)?;
        }
        Ok(plan)
    }

    async fn folder_plan_for_operation(
        &self,
        operation: Uuid,
        request: &MutationRequest,
    ) -> MutationResult<FolderPlan> {
        let operation = self.mutation_operation(&operation.to_string(), request)?;
        // A completed predecessor can assign a new ID before listings index it.
        // Only this exact resolved ordinary removal or relocation may supply the missing leaf;
        // indexed changes and independent cloud content/revision checks still win.
        self.folder_plan_with_operation(request, Some(operation))
            .await
    }

    fn folder_adapter(&self, plan: &FolderPlan) -> MutationResult<Arc<dyn MutationProvider>> {
        if plan.version != 1 || plan.request.scope != self.scope {
            return Err(MutationError::Invalid);
        }
        plan.request.validate()?;
        let scope = self.scope.clone();
        let apple = self.apple_id.clone();
        let credential = self.credential_id.clone();
        if plan
            .request
            .intent
            .before()
            .is_some_and(|node| node.kind == NodeKind::File)
        {
            let digest = plan.original_sha256.clone().ok_or(MutationError::Invalid)?;
            return match &plan.request.intent {
                MutationIntent::Relocate {
                    before,
                    parent,
                    name,
                } if before.parent_id.as_deref() == Some(parent) && plan.destination.is_none() => {
                    Ok(Arc::new(ICloudFileRename::from_sealed_session(
                        scope,
                        apple,
                        credential,
                        &self.state,
                        before.clone(),
                        name.clone(),
                        digest,
                    )?))
                }
                MutationIntent::Relocate {
                    before,
                    parent,
                    name,
                } if name == &before.name => {
                    let destination = plan
                        .destination
                        .as_ref()
                        .filter(|node| &node.id == parent)
                        .ok_or(MutationError::Invalid)?;
                    Ok(Arc::new(ICloudFileMove::from_sealed_session(
                        scope,
                        apple,
                        credential,
                        &self.state,
                        before.clone(),
                        destination.clone(),
                        digest,
                    )?))
                }
                MutationIntent::RemoveFile { before } if plan.destination.is_none() => {
                    Ok(Arc::new(
                        ICloudFileTrash::from_sealed_session(
                            scope,
                            apple,
                            credential,
                            &self.state,
                            before.clone(),
                        )?
                        .with_expected_sha256(digest)?,
                    ))
                }
                _ => Err(MutationError::Unsupported("iCloud file mutation")),
            };
        }
        if plan.original_sha256.is_some() {
            return Err(MutationError::Invalid);
        }
        match &plan.request.intent {
            MutationIntent::CreateFolder { parent, .. } => {
                let destination = plan
                    .destination
                    .as_ref()
                    .filter(|node| &node.id == parent)
                    .ok_or(MutationError::Invalid)?;
                #[cfg(test)]
                if let Some(adapter) = &self.folder_create_test_adapter {
                    return Ok(adapter.clone());
                }
                Ok(Arc::new(ICloudFolderCreate::from_sealed_session(
                    scope,
                    apple,
                    credential,
                    &self.state,
                    destination.clone(),
                    self.folder_vault.clone(),
                )?))
            }
            MutationIntent::Relocate {
                before,
                parent,
                name,
            } if before.parent_id.as_deref() == Some(parent) && plan.destination.is_none() => {
                Ok(Arc::new(ICloudFolderRename::from_sealed_session(
                    scope,
                    apple,
                    credential,
                    &self.state,
                    before.clone(),
                    name.clone(),
                )?))
            }
            MutationIntent::Relocate {
                before,
                parent,
                name,
            } if name == &before.name => {
                let destination = plan
                    .destination
                    .as_ref()
                    .filter(|node| &node.id == parent)
                    .ok_or(MutationError::Invalid)?;
                Ok(Arc::new(ICloudFolderMove::from_sealed_session(
                    scope,
                    apple,
                    credential,
                    &self.state,
                    before.clone(),
                    destination.clone(),
                )?))
            }
            MutationIntent::RemoveFolder { before } if plan.destination.is_none() => {
                Ok(Arc::new(ICloudFolderTrash::from_sealed_session(
                    scope,
                    apple,
                    credential,
                    &self.state,
                    before.clone(),
                )?))
            }
            _ => Err(MutationError::Unsupported("iCloud namespace request")),
        }
    }

    fn plan_key(&self, operation: Uuid) -> String {
        format!("icloud-folder-plan/{}/{operation}", self.scope.account)
    }

    async fn saved_plan(
        &self,
        operation: Uuid,
        request: &MutationRequest,
        prepared: Option<&str>,
    ) -> MutationResult<Option<SavedPlan>> {
        let Some(value) = self
            .folder_vault
            .load(&self.plan_key(operation))
            .await
            .map_err(|_| MutationError::Uncertain)?
        else {
            return Ok(None);
        };
        if value.expose_secret().len() > 32 * 1024 {
            return Err(MutationError::Invalid);
        }
        let mut saved: SavedPlan =
            serde_json::from_str(value.expose_secret()).map_err(|_| MutationError::Invalid)?;
        if saved.operation != operation
            || saved.plan.request != *request
            || (saved.prepared.as_deref() != prepared
                && !(saved.phase == PlanPhase::Prepared && prepared.is_none()))
            || saved.prepared.as_deref() != request.intent.before().map(|node| node.id.as_str())
        {
            return Err(MutationError::Invalid);
        }
        if let Some(destination) = &saved.plan.destination {
            saved.plan.destination = Some(self.follow_destination(operation, destination)?);
        }
        self.folder_adapter(&saved.plan)?;
        Ok(Some(saved))
    }

    fn follow_destination(&self, operation: Uuid, captured: &Node) -> MutationResult<Node> {
        let sequence = self
            .journal
            .lock()
            .map_err(|_| MutationError::Uncertain)?
            .mutation(operation)
            .map_err(|_| MutationError::Invalid)?
            .sequence;
        self.follow(sequence, captured).map_err(local_error)
    }

    /// Let uploads and moves already writing into a folder finish first.
    fn yield_to_writers(&self, operation: &str, request: &MutationRequest) -> MutationResult<()> {
        let (MutationIntent::Relocate { before, .. } | MutationIntent::RemoveFolder { before }) =
            &request.intent
        else {
            return Ok(());
        };
        let operation = self.mutation_operation(operation, request)?;
        if before.kind == NodeKind::Folder
            && self
                .folder_in_use(&before.id, operation)
                .map_err(local_error)?
        {
            // Preparation sends nothing, so the queue simply tries again.
            return Err(MutationError::Uncertain);
        }
        Ok(())
    }

    async fn save_plan(&self, saved: &SavedPlan) -> MutationResult<()> {
        let value = serde_json::to_string(saved).map_err(|_| MutationError::Invalid)?;
        if value.len() > 32 * 1024 {
            return Err(MutationError::Invalid);
        }
        self.folder_vault
            .save(&self.plan_key(saved.operation), SecretString::from(value))
            .await
            .map_err(|_| MutationError::Uncertain)
    }
}

// These adapters verify full file bytes against the digest captured under the
// original ETag. Carry that stronger evidence across the provider-neutral journal
// boundary instead of manufacturing an iCloud content-version token.
fn verified_relocation_receipt(
    request: &MutationRequest,
    receipt: MutationReceipt,
    digest: Option<&str>,
) -> MutationResult<MutationReconciliation> {
    if matches!(&request.intent, MutationIntent::Relocate { before, .. } if before.kind == NodeKind::File)
    {
        let proof = VerifiedMutationContent::for_relocation(
            request,
            &receipt,
            digest.ok_or(MutationError::Invalid)?.into(),
        )?;
        Ok(MutationReconciliation::AppliedWithVerifiedContent { receipt, proof })
    } else {
        Ok(MutationReconciliation::Applied(receipt))
    }
}

#[async_trait]
impl MutationProvider for ICloudWriteProvider {
    fn deletion(&self) -> cirrove_core::mutation::DeletionSupport {
        cirrove_core::mutation::DeletionSupport {
            recycle_bin: true,
            permanent: false,
        }
    }

    async fn prepare_mutation(
        &self,
        _: &MutationRequest,
        _: &CancellationToken,
    ) -> MutationResult<Option<String>> {
        Err(MutationError::Unsupported(
            "durable iCloud preparation operation required",
        ))
    }

    async fn prepare_mutation_for_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> MutationResult<Option<String>> {
        if matches!(request.intent, MutationIntent::TrashNativeDocument { .. }) {
            self.mutation_operation(operation, request)?;
            let before = request.intent.before().ok_or(MutationError::Invalid)?;
            self.parent(before.parent_id.as_deref().ok_or(MutationError::Invalid)?)
                .await
                .map_err(local_error)?;
            return self
                .native_trash_adapter(request)?
                .prepare_mutation_for_operation(operation, request, cancel)
                .await;
        }
        self.yield_to_writers(operation, request)?;
        if relocations::combined(request) {
            return self.prepare_combined(operation, request, cancel).await;
        }
        let operation = self.mutation_operation(operation, request)?;
        let saved = match self.saved_plan(operation, request, None).await? {
            Some(saved) if saved.phase == PlanPhase::Prepared => saved,
            Some(_) => return Err(MutationError::Uncertain),
            None => {
                let mut plan = self.folder_plan_for_operation(operation, request).await?;
                if let Some(before) = request
                    .intent
                    .before()
                    .filter(|node| node.kind == NodeKind::File)
                {
                    plan.original_sha256 =
                        Some(self.capture_original_digest(before, cancel).await?);
                }
                self.folder_adapter(&plan)?;
                let saved = SavedPlan {
                    phase: PlanPhase::Prepared,
                    operation,
                    prepared: request.intent.before().map(|node| node.id.clone()),
                    plan,
                };
                self.save_plan(&saved).await?;
                saved
            }
        };
        let prepared = self
            .folder_adapter(&saved.plan)?
            .prepare_mutation_for_operation(&operation.to_string(), request, cancel)
            .await?;
        if prepared != saved.prepared {
            return Err(MutationError::Invalid);
        }
        Ok(prepared)
    }

    async fn mutate(
        &self,
        _: &MutationRequest,
        _: &CancellationToken,
    ) -> MutationResult<MutationReceipt> {
        Err(MutationError::Unsupported(
            "durable iCloud mutation operation required",
        ))
    }

    async fn mutate_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
        prepared: Option<&str>,
        cancel: &CancellationToken,
    ) -> MutationResult<MutationReceipt> {
        if matches!(request.intent, MutationIntent::TrashNativeDocument { .. }) {
            self.mutation_operation(operation, request)?;
            return self
                .native_trash_adapter(request)?
                .mutate_operation(operation, request, prepared, cancel)
                .await;
        }
        if relocations::combined(request) {
            return self
                .mutate_combined(operation, request, prepared, cancel)
                .await;
        }
        let operation = self.mutation_operation(operation, request)?;
        let mut saved = self
            .saved_plan(operation, request, prepared)
            .await?
            .ok_or(MutationError::Uncertain)?;
        if saved.phase != PlanPhase::Prepared {
            return Err(MutationError::Uncertain);
        }
        if saved.prepared.as_deref() != prepared {
            return Err(MutationError::Invalid);
        }
        let adapter = self.folder_adapter(&saved.plan)?;
        if cancel.is_cancelled() {
            return Err(MutationError::Uncertain);
        }
        if !matches!(request.intent, MutationIntent::CreateFolder { .. }) {
            let preflight = adapter
                .prepare_mutation_for_operation(&operation.to_string(), request, cancel)
                .await?;
            if preflight != saved.prepared {
                return Err(MutationError::Invalid);
            }
            if cancel.is_cancelled() {
                return Err(MutationError::Uncertain);
            }
        }
        // Persist the possibly-sent boundary before dispatch. A crash beyond
        // here authorizes inspection only, including legacy plans with no phase.
        saved.phase = PlanPhase::Sent;
        self.save_plan(&saved).await?;
        adapter
            .mutate_operation(&operation.to_string(), request, prepared, cancel)
            .await
    }

    async fn reconcile_mutation(
        &self,
        _: &MutationRequest,
        _: &CancellationToken,
    ) -> MutationResult<MutationReconciliation> {
        Ok(MutationReconciliation::Indeterminate)
    }

    async fn reconcile_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
        prepared: Option<&str>,
        cancel: &CancellationToken,
    ) -> MutationResult<MutationReconciliation> {
        if matches!(request.intent, MutationIntent::TrashNativeDocument { .. }) {
            self.mutation_operation(operation, request)?;
            return self
                .native_trash_adapter(request)?
                .reconcile_operation(operation, request, prepared, cancel)
                .await;
        }
        if relocations::combined(request) {
            return self
                .reconcile_combined(operation, request, prepared, cancel)
                .await;
        }
        let operation = self.mutation_operation(operation, request)?;
        let Some(mut saved) = self.saved_plan(operation, request, prepared).await? else {
            return Ok(MutationReconciliation::Indeterminate);
        };
        if saved.phase == PlanPhase::Prepared {
            return Ok(MutationReconciliation::Uncommitted);
        }
        match self
            .folder_adapter(&saved.plan)?
            .reconcile_operation(&operation.to_string(), request, prepared, cancel)
            .await?
        {
            MutationReconciliation::Applied(receipt) => {
                verified_relocation_receipt(request, receipt, saved.plan.original_sha256.as_deref())
            }
            MutationReconciliation::Uncommitted
                if matches!(request.intent, MutationIntent::CreateFolder { .. }) =>
            {
                // Only the adapter's bound NotSent checkpoint permits returning
                // to preparation. Persist before the journal queues another try.
                saved.phase = PlanPhase::Prepared;
                self.save_plan(&saved).await?;
                if self
                    .saved_plan(operation, request, prepared)
                    .await?
                    .is_none_or(|restored| restored.phase != PlanPhase::Prepared)
                {
                    return Err(MutationError::Uncertain);
                }
                Ok(MutationReconciliation::Uncommitted)
            }
            other => Ok(other),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{fixture, folder};
    use super::*;

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn ordinary_folder_plan_refuses_explicit_native_trash() {
        let (_temp, provider) = fixture();
        let before = Node {
            id: "FILE::com.apple.CloudDocs::native".into(),
            parent_id: Some(ROOT_ID.into()),
            name: "Original.pages".into(),
            package: true,
            ..folder(ROOT_ID)
        };
        let request = MutationRequest {
            scope: provider.scope.clone(),
            intent: MutationIntent::TrashNativeDocument { before },
        };
        assert!(request.validate().is_ok());
        assert!(matches!(
            provider.folder_plan(&request).await,
            Err(MutationError::Unsupported(_))
        ));
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn saved_folder_plan_survives_index_change_and_refuses_replay_or_rebinding() {
        let (_temp, p) = fixture();
        let parent = folder(ROOT_ID);
        let mut store = Store::open(&p.metadata).unwrap();
        store.observe_node(&p.scope, &parent).unwrap();
        let request = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::CreateFolder {
                parent: parent.id.clone(),
                name: "Child".into(),
            },
        };
        let row = p
            .journal
            .lock()
            .unwrap()
            .enqueue_mutation(request.clone())
            .unwrap();
        let plan = p.folder_plan(&request).await.unwrap();
        p.save_plan(&SavedPlan {
            phase: PlanPhase::Sent,
            operation: row.id,
            prepared: None,
            plan,
        })
        .await
        .unwrap();
        store
            .observe_node(
                &p.scope,
                &Node {
                    package: true,
                    ..parent.clone()
                },
            )
            .unwrap();
        assert!(p.folder_plan(&request).await.is_err());
        let saved = p.saved_plan(row.id, &request, None).await.unwrap().unwrap();
        assert_eq!(saved.plan.destination.unwrap(), parent);
        assert!(matches!(
            p.mutate_operation(
                &row.id.to_string(),
                &request,
                None,
                &CancellationToken::new()
            )
            .await,
            Err(MutationError::Uncertain)
        ));
        assert!(
            p.saved_plan(row.id, &request, Some("wrong-id"))
                .await
                .is_err()
        );
        let mut foreign = request.clone();
        foreign.scope.account = Uuid::new_v4().to_string();
        assert!(p.mutation_operation(&row.id.to_string(), &foreign).is_err());
        let other = p
            .journal
            .lock()
            .unwrap()
            .enqueue_mutation(request.clone())
            .unwrap();
        let serialized = p
            .folder_vault
            .load(&p.plan_key(row.id))
            .await
            .unwrap()
            .unwrap();
        p.folder_vault
            .save(&p.plan_key(other.id), serialized)
            .await
            .unwrap();
        assert!(p.saved_plan(other.id, &request, None).await.is_err());
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn folder_plans_route_rename_move_trash_and_reject_descendant_moves() {
        let (_temp, p) = fixture();
        let source = folder(ROOT_ID);
        let destination = Node {
            id: "FOLDER::com.apple.CloudDocs::destination".into(),
            ..folder(ROOT_ID)
        };
        let child = Node {
            id: "FOLDER::com.apple.CloudDocs::child".into(),
            ..folder(&source.id)
        };
        let mut store = Store::open(&p.metadata).unwrap();
        let grandchild = Node {
            id: "FOLDER::com.apple.CloudDocs::grandchild".into(),
            ..folder(&child.id)
        };
        for node in [&source, &destination, &child, &grandchild] {
            store.observe_node(&p.scope, node).unwrap();
        }
        for intent in [
            MutationIntent::Relocate {
                before: source.clone(),
                parent: ROOT_ID.into(),
                name: "Renamed".into(),
            },
            MutationIntent::Relocate {
                before: source.clone(),
                parent: destination.id.clone(),
                name: source.name.clone(),
            },
            MutationIntent::RemoveFolder {
                before: source.clone(),
            },
        ] {
            let request = MutationRequest {
                scope: p.scope.clone(),
                intent,
            };
            let plan = p.folder_plan(&request).await.unwrap();
            assert!(p.folder_adapter(&plan).is_ok());
        }
        let request = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::Relocate {
                before: source.clone(),
                parent: grandchild.id,
                name: source.name.clone(),
            },
        };
        assert!(p.folder_plan(&request).await.is_err());
        let combined = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::Relocate {
                before: source,
                parent: destination.id,
                name: "New name".into(),
            },
        };
        assert!(matches!(
            p.folder_plan(&combined).await,
            Err(MutationError::Unsupported(_))
        ));
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn read_only_preparation_can_resume_but_legacy_plans_remain_potentially_sent() {
        let (_temp, p) = fixture();
        let request = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::CreateFolder {
                parent: ROOT_ID.into(),
                name: "Child".into(),
            },
        };
        let row = p
            .journal
            .lock()
            .unwrap()
            .enqueue_mutation(request.clone())
            .unwrap();
        let operation = row.id.to_string();
        let cancel = CancellationToken::new();
        assert!(matches!(
            p.mutate_operation(&operation, &request, None, &cancel)
                .await,
            Err(MutationError::Uncertain)
        ));
        assert!(
            p.prepare_mutation_for_operation(&operation, &request, &cancel)
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            p.reconcile_operation(&operation, &request, None, &cancel)
                .await
                .unwrap(),
            MutationReconciliation::Uncommitted
        ));
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(
            p.mutate_operation(&operation, &request, None, &cancelled)
                .await
                .is_err()
        );
        assert!(matches!(
            p.reconcile_operation(&operation, &request, None, &cancel)
                .await
                .unwrap(),
            MutationReconciliation::Uncommitted
        ));
        let saved = p
            .folder_vault
            .load(&p.plan_key(row.id))
            .await
            .unwrap()
            .unwrap();
        let mut legacy: serde_json::Value = serde_json::from_str(saved.expose_secret()).unwrap();
        legacy.as_object_mut().unwrap().remove("phase");
        p.folder_vault
            .save(&p.plan_key(row.id), SecretString::from(legacy.to_string()))
            .await
            .unwrap();
        assert!(
            p.saved_plan(row.id, &request, None)
                .await
                .unwrap()
                .unwrap()
                .phase
                == PlanPhase::Sent
        );
        assert!(matches!(
            p.prepare_mutation_for_operation(&operation, &request, &cancel)
                .await,
            Err(MutationError::Uncertain)
        ));
        assert!(matches!(
            p.mutate_operation(&operation, &request, None, &cancel)
                .await,
            Err(MutationError::Uncertain)
        ));
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn interrupted_preparation_does_not_require_prepared_id_to_have_reached_journal() {
        let (_temp, p) = fixture();
        let before = folder(ROOT_ID);
        Store::open(&p.metadata)
            .unwrap()
            .observe_node(&p.scope, &before)
            .unwrap();
        let request = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::RemoveFolder {
                before: before.clone(),
            },
        };
        let row = p
            .journal
            .lock()
            .unwrap()
            .enqueue_mutation(request.clone())
            .unwrap();
        let saved = SavedPlan {
            phase: PlanPhase::Prepared,
            operation: row.id,
            prepared: Some(before.id.clone()),
            plan: p.folder_plan(&request).await.unwrap(),
        };
        p.save_plan(&saved).await.unwrap();
        let cancel = CancellationToken::new();
        assert!(matches!(
            p.reconcile_operation(&row.id.to_string(), &request, None, &cancel)
                .await
                .unwrap(),
            MutationReconciliation::Uncommitted
        ));
        assert!(
            p.mutate_operation(&row.id.to_string(), &request, None, &cancel)
                .await
                .is_err()
        );
        assert!(
            p.saved_plan(row.id, &request, Some("wrong-id"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn ordinary_mutation_uses_provider_etag_not_projection_content_version() {
        let (_temp, p) = fixture();
        let parent = folder(ROOT_ID);
        let before = Node {
            id: "FILE::com.apple.CloudDocs::temporary".into(),
            parent_id: Some(parent.id.clone()),
            name: "Temporary.txt".into(),
            kind: NodeKind::File,
            size: 4,
            etag: Some("provider-etag".into()),
            content_version: Some("receipt-content-version".into()),
            ..folder(ROOT_ID)
        };
        let mut store = Store::open(&p.metadata).unwrap();
        store.observe_node(&p.scope, &parent).unwrap();
        let listed = Node {
            content_version: None,
            ..before.clone()
        };
        store.observe_node(&p.scope, &listed).unwrap();
        let request = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::RemoveFile {
                before: before.clone(),
            },
        };
        let plan = p.folder_plan(&request).await.unwrap();
        assert!(
            p.folder_adapter(&plan).is_err(),
            "digest preflight must remain required"
        );
        assert!(plan.request == request);
        for changed in [
            Node {
                etag: Some("different-etag".into()),
                ..listed.clone()
            },
            Node {
                size: 5,
                ..listed.clone()
            },
            Node {
                name: "Other.txt".into(),
                ..listed.clone()
            },
            Node {
                package: true,
                ..listed.clone()
            },
        ] {
            store.observe_node(&p.scope, &changed).unwrap();
            assert!(p.folder_plan(&request).await.is_err());
        }
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn file_operations_require_and_restore_the_original_digest_and_revision() {
        let (_temp, p) = fixture();
        let parent = folder(ROOT_ID);
        let before = Node {
            id: "FILE::com.apple.CloudDocs::synthetic-file".into(),
            parent_id: Some(parent.id.clone()),
            name: "Original.txt".into(),
            kind: NodeKind::File,
            size: 4,
            etag: Some("original-etag".into()),
            ..folder(ROOT_ID)
        };
        let mut store = Store::open(&p.metadata).unwrap();
        store.observe_node(&p.scope, &parent).unwrap();
        store.observe_node(&p.scope, &before).unwrap();
        for intent in [
            MutationIntent::Relocate {
                before: before.clone(),
                parent: parent.id.clone(),
                name: "Renamed.txt".into(),
            },
            MutationIntent::Relocate {
                before: before.clone(),
                parent: ROOT_ID.into(),
                name: before.name.clone(),
            },
            MutationIntent::RemoveFile {
                before: before.clone(),
            },
        ] {
            let request = MutationRequest {
                scope: p.scope.clone(),
                intent,
            };
            let mut plan = p.folder_plan(&request).await.unwrap();
            assert!(p.folder_adapter(&plan).is_err());
            plan.original_sha256 = Some("malformed-digest".into());
            assert!(p.folder_adapter(&plan).is_err());
            plan.original_sha256 = Some("a".repeat(64));
            assert!(p.folder_adapter(&plan).is_ok());
            let row = p
                .journal
                .lock()
                .unwrap()
                .enqueue_mutation(request.clone())
                .unwrap();
            p.save_plan(&SavedPlan {
                phase: PlanPhase::Prepared,
                operation: row.id,
                prepared: Some(before.id.clone()),
                plan,
            })
            .await
            .unwrap();
            store
                .observe_node(
                    &p.scope,
                    &Node {
                        etag: Some("later-etag".into()),
                        ..before.clone()
                    },
                )
                .unwrap();
            assert!(p.folder_plan(&request).await.is_err());
            let restored = p
                .saved_plan(row.id, &request, Some(&before.id))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                restored.plan.original_sha256.as_deref(),
                Some("a".repeat(64).as_str())
            );
            assert_eq!(restored.plan.request.intent.before().unwrap(), &before);
            store.observe_node(&p.scope, &before).unwrap();
        }
        store
            .observe_node(
                &p.scope,
                &Node {
                    package: true,
                    ..parent
                },
            )
            .unwrap();
        let request = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::RemoveFile { before },
        };
        assert!(p.folder_plan(&request).await.is_err());
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn cancelled_file_preparation_publishes_no_digest_or_mutation_plan() {
        let (_temp, p) = fixture();
        let before = Node {
            id: "FILE::com.apple.CloudDocs::cancelled-file".into(),
            parent_id: Some(ROOT_ID.into()),
            name: "Cancel.txt".into(),
            kind: NodeKind::File,
            size: 4,
            etag: Some("original-etag".into()),
            ..folder(ROOT_ID)
        };
        Store::open(&p.metadata)
            .unwrap()
            .observe_node(&p.scope, &before)
            .unwrap();
        let request = MutationRequest {
            scope: p.scope.clone(),
            intent: MutationIntent::RemoveFile { before },
        };
        let row = p
            .journal
            .lock()
            .unwrap()
            .enqueue_mutation(request.clone())
            .unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            p.prepare_mutation_for_operation(&row.id.to_string(), &request, &cancel)
                .await,
            Err(MutationError::Uncertain)
        ));
        assert!(
            p.folder_vault
                .load(&p.plan_key(row.id))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[derive(Default)]
    pub(crate) struct MemoryVault(Mutex<std::collections::HashMap<String, String>>);
    #[async_trait]
    impl CredentialVault for MemoryVault {
        async fn load(&self, key: &str) -> anyhow::Result<Option<SecretString>> {
            Ok(self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!("test vault lock"))?
                .get(key)
                .cloned()
                .map(SecretString::from))
        }
        async fn save(&self, key: &str, value: SecretString) -> anyhow::Result<()> {
            self.0
                .lock()
                .map_err(|_| anyhow::anyhow!("test vault lock"))?
                .insert(key.into(), value.expose_secret().to_string());
            Ok(())
        }
        async fn remove(&self, key: &str) -> anyhow::Result<()> {
            self.0
                .lock()
                .map_err(|_| anyhow::anyhow!("test vault lock"))?
                .remove(key);
            Ok(())
        }
    }

    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn capture_original_digest_maps_session_rejection_and_elapsed_max_age_cookie_to_authentication()
     {
        use base64::Engine as _;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        use tokio_rustls::{
            TlsAcceptor,
            rustls::{
                ServerConfig,
                pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
            },
        };

        let cert = base64::engine::general_purpose::STANDARD
            .decode(
                include_str!("../../../cirrove-icloud/src/package_create/fixtures/server-cert.b64")
                    .trim(),
            )
            .unwrap();
        let key = base64::engine::general_purpose::STANDARD
            .decode(
                include_str!("../../../cirrove-icloud/src/package_create/fixtures/server-key.b64")
                    .trim(),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(cert.clone())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
                )
                .unwrap(),
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = reqwest::Client::builder()
            .no_proxy()
            .resolve("fixture.icloud-content.com", listener.local_addr().unwrap())
            .tls_certs_only([reqwest::Certificate::from_der(&cert).unwrap()])
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let server = tokio::spawn(async move {
            for check_absent_cookie in [false, true] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut stream = acceptor.accept(socket).await.unwrap();
                let mut req = Vec::new();
                loop {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    req.extend_from_slice(&buf[..n]);
                    if let Some(end) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr = std::str::from_utf8(&req[..end]).unwrap().to_lowercase();
                        if check_absent_cookie {
                            assert!(
                                !hdr.contains("x-apple-webauth-token"),
                                "elapsed Max-Age cookie must not be replayed: {hdr}"
                            );
                        }
                        break;
                    }
                }
                stream
                    .write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
                let _ = stream.shutdown().await;
            }
        });

        struct SwitchableKeys {
            inner: Mutex<std::collections::HashMap<String, SecretString>>,
            reject_load: AtomicBool,
            rejected_factory: Mutex<Option<anyhow::Error>>,
        }
        #[async_trait]
        impl CredentialVault for SwitchableKeys {
            async fn load(&self, key: &str) -> anyhow::Result<Option<SecretString>> {
                if self.reject_load.load(Ordering::SeqCst) {
                    return Err(self
                        .rejected_factory
                        .lock()
                        .unwrap()
                        .take()
                        .expect("typed SessionRejected error"));
                }
                Ok(self.inner.lock().unwrap().get(key).cloned())
            }
            async fn save(&self, key: &str, value: SecretString) -> anyhow::Result<()> {
                self.inner.lock().unwrap().insert(key.into(), value);
                Ok(())
            }
            async fn remove(&self, key: &str) -> anyhow::Result<()> {
                self.inner.lock().unwrap().remove(key);
                Ok(())
            }
        }

        let (temp, mut p) = fixture();
        p.apple_id = format!("{}@example.invalid", p.scope.account);
        let keys = Arc::new(SwitchableKeys {
            inner: Mutex::new(std::collections::HashMap::new()),
            reject_load: AtomicBool::new(false),
            rejected_factory: Mutex::new(None),
        });
        let _bound = cirrove_icloud::SyntheticAccount::bind(
            temp.path(),
            &p.scope.account,
            &p.apple_id,
            &p.credential_id,
            keys.clone(),
            client,
        )
        .await
        .unwrap();

        // Produce a genuine `cirrove_icloud` SessionRejected error and confirm
        // `capture_original_digest` maps `vault.load` via `cirrove_icloud::mutation_error`.
        let vault = SealedSessionVault::new(&p.state, &p.scope.account).unwrap();
        let initial_snap = vault.load(&p.credential_id).await.unwrap().unwrap();
        let mut probe_session =
            ICloudReadSession::from_session_snapshot(&initial_snap, &p.apple_id).unwrap();
        let session_rejected_err = probe_session.list_root().await.unwrap_err();
        *keys.rejected_factory.lock().unwrap() = Some(session_rejected_err);
        keys.reject_load.store(true, Ordering::SeqCst);

        let before = Node {
            id: "FILE::com.apple.CloudDocs::digest-file".into(),
            parent_id: Some(ROOT_ID.into()),
            name: "Digest.txt".into(),
            kind: NodeKind::File,
            size: 4,
            etag: Some("v1".into()),
            ..folder(ROOT_ID)
        };
        let err = p
            .capture_original_digest(&before, &CancellationToken::new())
            .await
            .expect_err("SessionRejected from vault.load must fail");
        assert!(
            matches!(
                err,
                MutationError::Provider(cirrove_core::ProviderError::Authentication)
            ),
            "expected Authentication from capture_original_digest vault.load, got {err:?}"
        );

        // Seal a snapshot with an elapsed Max-Age auth cookie and verify
        // `capture_original_digest` omits the expired cookie and surfaces Authentication.
        keys.reject_load.store(false, Ordering::SeqCst);
        let mut snap_val: serde_json::Value =
            serde_json::from_str(initial_snap.expose_secret()).unwrap();
        snap_val["cookies"] = serde_json::json!([{
            "source": "https://setup.icloud.com/setup/ws/1/accountLogin",
            "set_cookie": "X-APPLE-WEBAUTH-TOKEN=expired; Max-Age=60; Domain=.icloud.com; Path=/; Secure; HttpOnly",
            "lifetime": {
                "received_at_unix": 1_000_000,
                "expires_at_unix": 1_000_060
            }
        }]);
        vault
            .save(
                &p.credential_id,
                SecretString::from(serde_json::to_string(&snap_val).unwrap()),
            )
            .await
            .unwrap();

        let err = p
            .capture_original_digest(&before, &CancellationToken::new())
            .await
            .expect_err("elapsed Max-Age cookie snapshot must fail");
        assert!(
            matches!(
                err,
                MutationError::Provider(cirrove_core::ProviderError::Authentication)
            ),
            "expected Authentication for elapsed Max-Age cookie snapshot, got {err:?}"
        );
        server.await.unwrap();
    }
}

#[cfg(test)]
mod create_recovery_tests;
