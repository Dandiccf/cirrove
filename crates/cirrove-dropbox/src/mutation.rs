use super::{DropboxProvider, Entry, Item, MAX_PATH, ROOT_ID, parent_path, transport::WriteError};
use async_trait::async_trait;
use cirrove_core::mutation::{
    DeletionSupport, MutationError, MutationIntent, MutationProvider, MutationReceipt,
    MutationReconciliation, MutationRequest, Result,
};
use cirrove_core::{CancellationToken, Node, NodeKind, Priority, ProviderError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

const EMPTY_FOLDER_REMOVAL: &str = "Dropbox cannot delete a folder only if it is still empty";

#[derive(Deserialize)]
struct Response<T = Entry> {
    metadata: T,
}

fn target_name(name: &str) -> Result<()> {
    if name.chars().any(char::is_control) || name.ends_with(char::is_whitespace) {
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

fn write_error(error: WriteError) -> MutationError {
    match error {
        WriteError::Rejected(error) => rejected(&error),
        WriteError::Status(400) => MutationError::Invalid,
        WriteError::Status(404 | 412) => MutationError::Conflict,
        WriteError::Status(423) => MutationError::Locked,
        WriteError::Status(507) => MutationError::InsufficientStorage,
        WriteError::Provider(
            error @ (ProviderError::Permission
            | ProviderError::Authentication
            | ProviderError::Throttled(_)),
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
        match request.intent {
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

    async fn mkdir_path(&self, parent: &str, name: &str) -> Result<String> {
        if parent == ROOT_ID {
            return child_path("", name);
        }
        // create_folder_v2 requires a path rather than a folder ID. Resolve
        // the intended parent before submitting and check the returned parent
        // again before recording a receipt.
        let item = self.home_folder(parent).await.map_err(preflight_error)?;
        child_path(
            item.path_lower.as_deref().ok_or(MutationError::Conflict)?,
            name,
        )
    }

    async fn mkdir(&self, parent: &str, name: &str) -> Result<MutationReceipt> {
        let path = self.mkdir_path(parent, name).await?;
        // CreateFolderResult carries concrete FolderMetadata without a tag.
        // Move and delete instead return a tagged Metadata union.
        let Response { metadata: item }: Response<Item> = self
            .write_rpc(
                "create_folder_v2",
                &json!({"path": path, "autorename": false}),
            )
            .await
            .map_err(write_error)?;
        item.sharing
            .check_home()
            .map_err(|_| MutationError::Uncertain)?;
        let returned_parent =
            parent_path(item.path_lower.as_deref()).map_err(|_| MutationError::Uncertain)?;
        if parent == ROOT_ID {
            if !returned_parent.is_empty() {
                return Err(MutationError::Uncertain);
            }
        } else {
            // Confirm the returned identity beneath the original parent ID,
            // even if its old absolute path has been recycled.
            let target = child_path(parent, name)?;
            let Entry::Folder { item: observed } = self
                .lookup(&target)
                .await
                .map_err(|_| MutationError::Uncertain)?
            else {
                return Err(MutationError::Uncertain);
            };
            if observed.id != item.id || observed.path_lower != item.path_lower {
                return Err(MutationError::Uncertain);
            }
        }
        let created = Entry::Folder { item }
            .node(parent)
            .map_err(|_| MutationError::Uncertain)?
            .ok_or(MutationError::Uncertain)?;
        Ok(MutationReceipt::Upsert(created))
    }

    async fn relocate(&self, before: &Node, parent: &str, name: &str) -> Result<MutationReceipt> {
        let same_parent = before.parent_id.as_deref() == Some(parent);
        if same_parent && before.name != name && before.name.to_lowercase() == name.to_lowercase() {
            return Err(MutationError::Unsupported("case-only Dropbox rename"));
        }
        let source_hash = self.check_source(before).await?;
        if same_parent && before.name == name {
            return Ok(MutationReceipt::Upsert(before.clone()));
        }
        if !same_parent && parent != ROOT_ID {
            self.home_folder(parent).await.map_err(preflight_error)?;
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
            )
            .await
            .map_err(write_error)?;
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

    async fn remove_file(&self, before: &Node) -> Result<MutationReceipt> {
        self.check_source(before).await?;
        let response: Response = self
            .write_rpc(
                "delete_v2",
                &json!({"path": before.id, "parent_rev": before.etag}),
            )
            .await
            .map_err(write_error)?;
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

    async fn mutate(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt> {
        self.check_mutation(request)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(MutationError::Uncertain),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let receipt = match &request.intent {
                    MutationIntent::CreateFolder { parent, name } => self.mkdir(parent, name).await?,
                    MutationIntent::Relocate { before, parent, name } => {
                        self.relocate(before, parent, name).await?
                    }
                    MutationIntent::RemoveFile { before } => self.remove_file(before).await?,
                    // Checked before acquiring a permit.
                    _ => return Err(MutationError::Invalid),
                };
                if !request.accepts(&receipt) {
                    return Err(MutationError::Uncertain);
                }
                Ok(receipt)
            } => result,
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
