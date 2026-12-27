use super::{DropboxProvider, Entry, Item, MAX_PATH, ROOT_ID, parent_path, transport::WriteError};
use async_trait::async_trait;
use cirrove_core::mutation::{
    DeletionSupport, MutationError, MutationIntent, MutationProvider, MutationReceipt,
    MutationReconciliation, MutationRequest, Result,
};
use cirrove_core::{
    CancellationToken, Node, NodeKind, Priority, ProviderError, upload::CreateDispatch,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

const EMPTY_FOLDER_REMOVAL: &str = "Dropbox cannot delete a folder only if it is still empty";

// The account worker prepares and dispatches serially. Only the matching
// operation can consume this one-shot observation. A missing or stale entry
// always requires a fresh preflight, including for direct mutate() callers.
pub(super) struct Prepared {
    operation: String,
    request: MutationRequest,
    checked: tokio::time::Instant,
    source_hash: Option<String>,
}

#[derive(Deserialize)]
struct Response<T = Entry> {
    metadata: T,
}

fn target_name(name: &str) -> Result<()> {
    if super::name_problem(name).is_some() {
        return Err(MutationError::Invalid);
    }
    Ok(())
}

fn child_path(parent: &str, name: &str) -> Result<String> {
    target_name(name)?;
    if parent.len() + 1 + name.len() > MAX_PATH {
        return Err(MutationError::Invalid);
    }
    Ok(format!("{parent}/{name}"))
}

fn preflight_error(error: ProviderError) -> MutationError {
    match error {
        ProviderError::NotFound | ProviderError::VersionChanged => MutationError::Conflict,
        error => error.into(),
    }
}

fn rejected(error: &Value) -> MutationError {
    let tag = error[".tag"].as_str().unwrap_or_default();
    let reason = error[tag][".tag"].as_str().unwrap_or(tag);
    match reason {
        "internal_error" => MutationError::Uncertain,
        "too_many_write_operations" => ProviderError::Throttled(Duration::from_secs(2)).into(),
        "conflict"
        | "not_found"
        | "not_file"
        | "not_folder"
        | "duplicated_or_nested_paths"
        | "cant_move_folder_into_itself"
        | "could_not_copy"
        | "cant_move_into_family" => MutationError::Conflict,
        "locked" => MutationError::Locked,
        "insufficient_space"
        | "team_folder_insufficient_space"
        | "member_folder_insufficient_space" => MutationError::Quota,
        "malformed_path" | "disallowed_name" | "cant_move_shared_folder" | "too_many_files" => {
            MutationError::Invalid
        }
        "no_write_permission"
        | "restricted_content"
        | "operation_suppressed"
        | "access_restricted"
        | "team_folder"
        | "cant_transfer_ownership" => ProviderError::Permission.into(),
        _ => MutationError::Unsupported("Dropbox rejected this namespace operation"),
    }
}

fn write_error(error: WriteError, dispatch: &CreateDispatch) -> MutationError {
    match error {
        // Keep the original cooldown or credential error until the caller can
        // distinguish a retryable pre-dispatch failure from a lost response.
        WriteError::Provider(reason) if *dispatch == CreateDispatch::Checking => reason.into(),
        WriteError::Rejected(error) => rejected(&error),
        WriteError::Status(400) => MutationError::Invalid,
        WriteError::Status(404 | 412) => MutationError::Conflict,
        WriteError::Status(423) => MutationError::Locked,
        WriteError::Status(507) => MutationError::InsufficientStorage,
        WriteError::Provider(
            error @ (ProviderError::Permission | ProviderError::Authentication),
        ) => error.into(),
        _ => MutationError::Uncertain,
    }
}

fn same_observation(before: &Node, observed: &Node) -> bool {
    before.id == observed.id
        && before.kind == observed.kind
        && before.parent_id == observed.parent_id
        && before.name == observed.name
        && before.etag == observed.etag
        && before.content_version == observed.content_version
        && before.size == observed.size
        && before.target == observed.target
        && before.package == observed.package
}

fn content_hash(entry: &Entry) -> Option<&str> {
    let Entry::File { content_hash, .. } = entry else {
        return None;
    };
    content_hash.as_deref().filter(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

impl DropboxProvider {
    fn check_mutation(&self, request: &MutationRequest) -> Result<()> {
        self.require_home()?;
        self.check_scope(&request.scope)?;
        match &request.intent {
            // create_folder_v2 accepts only absolute WritePath. No later
            // verification can undo creation under a recycled parent path.
            MutationIntent::CreateFolder { parent, .. } if parent != ROOT_ID => {
                return Err(MutationError::Unsupported(
                    "Dropbox folder creation outside the root",
                ));
            }
            MutationIntent::Relocate {
                before,
                parent,
                name,
            } if before.parent_id.as_ref() == Some(parent)
                && before.name != *name
                && before.name.to_lowercase() == name.to_lowercase() =>
            {
                return Err(MutationError::Unsupported("case-only Dropbox rename"));
            }
            MutationIntent::RemoveFolder { .. } => {
                return Err(MutationError::Unsupported(EMPTY_FOLDER_REMOVAL));
            }
            MutationIntent::TrashNativeDocument { .. } => {
                return Err(MutationError::Unsupported("Dropbox native document Trash"));
            }
            _ => {}
        }
        request.validate()?;
        if let Some(before) = request.intent.before() {
            super::valid_id(&before.id).map_err(|_| MutationError::Invalid)?;
            if before.kind == NodeKind::File {
                // A missing revision must never become an unconditional delete.
                let revision = before.etag.as_deref().ok_or(MutationError::Invalid)?;
                if revision.len() < 9
                    || !revision
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                    || before.content_version.as_deref() != Some(revision)
                {
                    return Err(MutationError::Invalid);
                }
            }
        }
        if let MutationIntent::CreateFolder { parent, name }
        | MutationIntent::Relocate { parent, name, .. } = &request.intent
        {
            if parent != ROOT_ID {
                super::valid_id(parent).map_err(|_| MutationError::Invalid)?;
            }
            target_name(name)?;
        }
        Ok(())
    }

    async fn check_source(&self, before: &Node) -> Result<Option<String>> {
        let entry = self.lookup(&before.id).await.map_err(preflight_error)?;
        let hash = content_hash(&entry).map(str::to_owned);
        let observed = self
            .entry_with_parent(entry)
            .await
            .map_err(preflight_error)?;
        if !same_observation(before, &observed) {
            return Err(MutationError::Conflict);
        }
        Ok(hash)
    }

    async fn preflight(&self, intent: &MutationIntent) -> Result<Option<String>> {
        let before = intent.before().ok_or(MutationError::Invalid)?;
        let hash = self.check_source(before).await?;
        if let MutationIntent::Relocate { parent, .. } = intent
            && before.parent_id.as_ref() != Some(parent)
            && parent != ROOT_ID
        {
            self.home_folder(parent).await.map_err(preflight_error)?;
        }
        Ok(hash)
    }

    async fn mkdir(&self, name: &str, dispatch: &mut CreateDispatch) -> Result<MutationReceipt> {
        let path = child_path("", name)?;
        // CreateFolderResult carries concrete FolderMetadata without a tag.
        // Move and delete instead return a tagged Metadata union.
        let Response { metadata: item }: Response<Item> = self
            .write_rpc(
                "create_folder_v2",
                &json!({"path": path, "autorename": false}),
                dispatch,
            )
            .await
            .map_err(|error| write_error(error, dispatch))?;
        item.sharing
            .check_home()
            .map_err(|_| MutationError::Uncertain)?;
        let returned_parent =
            parent_path(item.path_lower.as_deref()).map_err(|_| MutationError::Uncertain)?;
        if !returned_parent.is_empty() {
            return Err(MutationError::Uncertain);
        }
        let created = Entry::Folder { item }
            .node(ROOT_ID)
            .map_err(|_| MutationError::Uncertain)?
            .ok_or(MutationError::Uncertain)?;
        Ok(MutationReceipt::Upsert(created))
    }

    async fn relocate(
        &self,
        before: &Node,
        parent: &str,
        name: &str,
        source_hash: Option<String>,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        if before.parent_id.as_deref() == Some(parent) && before.name == name {
            return Ok(MutationReceipt::Upsert(before.clone()));
        }
        let to_path = child_path(if parent == ROOT_ID { "" } else { parent }, name)?;
        // Stable IDs bind the source and destination parent, and Dropbox
        // rejects collisions. The API does not atomically check the source's
        // earlier revision or location. Verify the actual response metadata
        // and its content before allowing the journal to rebase later edits.
        let response: Response = self
            .write_rpc(
                "move_v2",
                &json!({
                    "from_path": before.id,
                    "to_path": to_path,
                    "autorename": false,
                    "allow_ownership_transfer": false,
                }),
                dispatch,
            )
            .await
            .map_err(|error| write_error(error, dispatch))?;
        let result_hash = content_hash(&response.metadata).map(str::to_owned);
        let moved = self
            .entry_with_parent(response.metadata)
            .await
            .map_err(|_| MutationError::Uncertain)?;
        if before.kind == NodeKind::File {
            if before.size != moved.size
                || matches!(
                    (&source_hash, &result_hash),
                    (Some(original), Some(destination)) if original != destination
                )
            {
                return Err(MutationError::Conflict);
            }
            // Dropbox may assign a fresh revision to unchanged bytes on a move.
            if before.content_version != moved.content_version
                && (source_hash.is_none() || source_hash != result_hash)
            {
                return Err(MutationError::Uncertain);
            }
        }
        Ok(MutationReceipt::Upsert(moved))
    }

    async fn remove_file(
        &self,
        before: &Node,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        let response: Response = self
            .write_rpc(
                "delete_v2",
                &json!({"path": before.id, "parent_rev": before.etag}),
                dispatch,
            )
            .await
            .map_err(|error| write_error(error, dispatch))?;
        let Entry::File { item, rev, .. } = response.metadata else {
            return Err(MutationError::Uncertain);
        };
        item.sharing
            .check_home()
            .map_err(|_| MutationError::Uncertain)?;
        if item.id != before.id || before.etag.as_deref() != Some(rev.as_str()) {
            return Err(MutationError::Uncertain);
        }
        Ok(MutationReceipt::Removed { item: item.id })
    }
}

#[async_trait]
impl MutationProvider for DropboxProvider {
    fn supports_empty_folder_removal(&self) -> bool {
        false
    }

    fn deletion(&self) -> DeletionSupport {
        DeletionSupport {
            recycle_bin: self.mounted_share.is_none(),
            permanent: false,
        }
    }

    async fn prepare_mutation(
        &self,
        request: &MutationRequest,
        _cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        self.check_mutation(request)?;
        Ok(None)
    }

    async fn prepare_mutation_for_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        self.check_mutation(request)?;
        if request.intent.before().is_some() {
            // This phase has its own retry/backoff path for every mutation.
            let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
            let source_hash = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled.into()),
                result = self.preflight(&request.intent) => result?,
            };
            *self.prepared.lock().await = Some(Prepared {
                operation: operation.into(),
                request: request.clone(),
                checked: tokio::time::Instant::now(),
                source_hash,
            });
        }
        Ok(None)
    }

    async fn mutate(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt> {
        self.mutate_tracking_create("", request, None, cancel, &mut CreateDispatch::Unknown)
            .await
    }

    async fn mutate_tracking_create(
        &self,
        operation: &str,
        request: &MutationRequest,
        prepared_item: Option<&str>,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        *dispatch = CreateDispatch::Unknown;
        if prepared_item.is_some() {
            return Err(MutationError::Invalid);
        }
        self.check_mutation(request)?;
        *dispatch = CreateDispatch::Checking;
        let result = tokio::select! { biased;
            _ = cancel.cancelled() => Err(MutationError::Uncertain),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let source_hash = if request.intent.before().is_some() {
                    let prepared = self.prepared.lock().await.take_if(|p|
                        !operation.is_empty() && p.operation == operation && p.request == *request);
                    match prepared {
                        Some(p) if p.checked.elapsed() < Duration::from_secs(5) => p.source_hash,
                        _ => self.preflight(&request.intent).await?,
                    }
                } else {
                    None
                };
                let receipt = match &request.intent {
                    MutationIntent::CreateFolder { name, .. } => self.mkdir(name, dispatch).await?,
                    MutationIntent::Relocate { before, parent, name } => {
                        self.relocate(before, parent, name, source_hash, dispatch).await?
                    }
                    MutationIntent::RemoveFile { before } => self.remove_file(before, dispatch).await?,
                    _ => return Err(MutationError::Invalid),
                };
                if !request.accepts(&receipt) {
                    return Err(MutationError::Uncertain);
                }
                Ok(receipt)
            } => result,
        };
        if *dispatch == CreateDispatch::Unknown {
            return result;
        }
        match result {
            Err(MutationError::Uncertain) => {
                Err(MutationError::CreateNotSent(ProviderError::Cancelled))
            }
            Err(MutationError::Provider(reason))
                if matches!(request.intent, MutationIntent::CreateFolder { .. })
                    || matches!(
                        reason,
                        ProviderError::Throttled(_)
                            | ProviderError::Unavailable
                            | ProviderError::Cancelled
                    ) =>
            {
                Err(MutationError::CreateNotSent(reason))
            }
            other => other,
        }
    }

    async fn reconcile_mutation(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        self.check_mutation(request)?;
        let Some(before) = request.intent.before() else {
            // A Dropbox folder ID is assigned by the server, so a matching
            // path cannot identify our mkdir after a lost response.
            return Ok(MutationReconciliation::Indeterminate);
        };
        let observed = match cirrove_core::ReadProvider::node(
            self,
            &request.scope,
            &before.id,
            cancel,
        )
        .await
        {
            Ok(node) => node,
            Err(ProviderError::NotFound | ProviderError::VersionChanged) => {
                return Ok(MutationReconciliation::Indeterminate);
            }
            Err(error) => return Err(error.into()),
        };
        if same_observation(before, &observed) {
            // An observation cannot disprove a rename that was undone or a
            // removal followed by restoration. Never replay a lost reply.
            return Ok(MutationReconciliation::Indeterminate);
        }
        let receipt = MutationReceipt::Upsert(observed);
        if request.accepts(&receipt) {
            // The common journal validates a file's content lineage in
            // addition to this namespace observation before rebasing saves.
            return Ok(MutationReconciliation::Applied(receipt));
        }
        Ok(MutationReconciliation::Conflict)
    }
}

#[cfg(test)]
#[path = "mutation_tests.rs"]
mod tests;
