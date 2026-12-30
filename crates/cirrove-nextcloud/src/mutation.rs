use super::dav::{child as xml_child, property_ok};
use super::{NextcloudProvider, ROOT_ID, dav::Entry, instance::valid_segment, valid_id};
use async_trait::async_trait;
use cirrove_core::mutation::{
    DeletionSupport, MutationError, MutationIntent, MutationProvider, MutationReceipt,
    MutationReconciliation, MutationRequest, Result,
};
use cirrove_core::{
    CancellationToken, Node, NodeKind, Priority, ProviderError, ReadProvider, Scope,
    upload::CreateDispatch,
};
use reqwest::{Method, RequestBuilder, Response, StatusCode, Url, header};
use roxmltree::Document;
use std::time::Duration;

const DAV: &str = "DAV:";
const OC: &str = "http://owncloud.org/ns";
const NC: &str = "http://nextcloud.org/ns";
const MAX_TRASH_RESPONSE: usize = 8 * 1024 * 1024;
const TRASH_REQUIRED: &str = "Nextcloud Deleted files is required to remove an item";

// One serial account worker. Only the matching request consumes this
// short-lived read-only observation. No DAV path is a prepared item ID.
pub(super) struct Prepared {
    operation: String,
    request: MutationRequest,
    checked: tokio::time::Instant,
    action: Action,
}

enum Action {
    Move { source: Entry, path: Vec<String> },
    Remove { source: Entry, trash: Url },
}

fn preflight(error: ProviderError) -> MutationError {
    match error {
        ProviderError::NotFound | ProviderError::VersionChanged => MutationError::Conflict,
        error => error.into(),
    }
}

fn method(name: &'static [u8]) -> Result<Method> {
    Method::from_bytes(name).map_err(|_| MutationError::Invalid)
}

fn written_file_id(response: &Response) -> Result<&str> {
    response
        .headers()
        .get("oc-fileid")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .ok_or(MutationError::Uncertain)
}

fn same_version(before: &Node, observed: &Node) -> bool {
    observed.id == before.id
        && observed.kind == before.kind
        && observed.etag == before.etag
        && observed.size == before.size
        && observed.target == before.target
        && observed.package == before.package
}

fn valid_parent(parent: &str) -> bool {
    parent == ROOT_ID || valid_id(parent)
}

/// Check an occupied rename before journaling the replacement PUT and cleanup.
/// Pass the account's Nextcloud mutation provider and journal-resolved remote
/// nodes. Omit the source only for a purely local temporary. Ordinary in-place
/// saves do not call this helper and can still target writable shared files.
pub async fn validate_replacement(
    provider: &dyn MutationProvider,
    scope: &Scope,
    source: Option<&Node>,
    destination: &Node,
    cancel: &CancellationToken,
) -> Result<()> {
    if scope.provider != super::PROVIDER_ID {
        return Err(MutationError::Invalid);
    }
    if let Some(before) = source {
        provider
            .prepare_mutation(
                &MutationRequest {
                    scope: scope.clone(),
                    intent: MutationIntent::RemoveFile {
                        before: before.clone(),
                    },
                },
                cancel,
            )
            .await?;
    }
    // A move to the same location checks the occupied file's own storage
    // class, including a share mounted directly under a personal parent.
    provider
        .prepare_mutation(
            &MutationRequest {
                scope: scope.clone(),
                intent: MutationIntent::Relocate {
                    before: destination.clone(),
                    parent: destination
                        .parent_id
                        .clone()
                        .ok_or(MutationError::Invalid)?,
                    name: destination.name.clone(),
                },
            },
            cancel,
        )
        .await?;
    Ok(())
}

impl NextcloudProvider {
    fn check_mutation(&self, request: &MutationRequest) -> Result<()> {
        self.check_scope(&request.scope)?;
        match &request.intent {
            MutationIntent::TrashNativeDocument { .. } => {
                return Err(MutationError::Unsupported(
                    "Nextcloud native document Trash",
                ));
            }
            // SabreDAV reads ETags only for IFile, so collection MOVE and DELETE
            // reject If-Match with HTTP 412 and cannot bind a WebDAV path to a
            // verified folder identity or revision at execution time.
            MutationIntent::RemoveFolder { .. } => {
                return Err(MutationError::Unsupported(
                    "Nextcloud WebDAV rejects If-Match preconditions on folders",
                ));
            }
            MutationIntent::Relocate { before, .. } if before.kind == NodeKind::Folder => {
                return Err(MutationError::Unsupported(
                    "Nextcloud WebDAV rejects If-Match preconditions on folders",
                ));
            }
            _ => {}
        }
        request.validate()?;
        if let Some(before) = request.intent.before() {
            if before.package
                || !valid_id(&before.id)
                || !valid_segment(&before.name)
                || !before.parent_id.as_deref().is_some_and(valid_parent)
                || !before
                    .etag
                    .as_deref()
                    .is_some_and(super::dav::conditional_etag)
            {
                return Err(MutationError::Invalid);
            }
            if matches!(
                request.intent,
                MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. }
            ) && before.name.ends_with(".part")
            {
                return Err(MutationError::Unsupported(
                    "Nextcloud skips Deleted files for .part files",
                ));
            }
        }
        if let MutationIntent::CreateFolder { parent, name }
        | MutationIntent::Relocate { parent, name, .. } = &request.intent
            && (!valid_parent(parent) || !valid_segment(name))
        {
            return Err(MutationError::Invalid);
        }
        Ok(())
    }

    async fn namespace_request(
        &self,
        request: RequestBuilder,
        success: StatusCode,
        dispatch: &mut CreateDispatch,
    ) -> Result<Response> {
        let response = self
            .send_tracking_create(request, dispatch)
            .await
            .map_err(|error| match error {
                ProviderError::Unavailable | ProviderError::Throttled(_)
                    if *dispatch == CreateDispatch::Unknown
                        && success != StatusCode::MULTI_STATUS =>
                {
                    MutationError::Uncertain
                }
                other => other.into(),
            })?;
        match response.status() {
            status if status == success => Ok(response),
            StatusCode::NOT_FOUND
            | StatusCode::CONFLICT
            | StatusCode::PRECONDITION_FAILED
            | StatusCode::METHOD_NOT_ALLOWED => Err(MutationError::Conflict),
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                Err(MutationError::Invalid)
            }
            StatusCode::LOCKED => Err(MutationError::Locked),
            StatusCode::INSUFFICIENT_STORAGE => Err(MutationError::InsufficientStorage),
            StatusCode::UNAUTHORIZED => Err(ProviderError::Authentication.into()),
            StatusCode::FORBIDDEN => Err(ProviderError::Permission.into()),
            _ => Err(MutationError::Uncertain),
        }
    }

    async fn mutation_source(&self, intent: &MutationIntent) -> Result<Entry> {
        let before = intent.before().ok_or(MutationError::Invalid)?;
        let entry = self.resolve(&before.id).await.map_err(preflight)?;
        let personal = entry.in_personal_home(false);
        match intent {
            MutationIntent::Relocate { parent, name, .. } => {
                let same_parent = before.parent_id.as_ref() == Some(parent);
                // validate_replacement uses a same-location probe for the
                // occupied victim. Keep two-file cleanup personal-only.
                let replacement = same_parent && name == &before.name;
                if !personal && (replacement || entry.permissions.is_none()) {
                    return Err(MutationError::Unsupported(
                        "Nextcloud cannot verify personal storage for this operation",
                    ));
                }
                entry.require(if replacement {
                    'W'
                } else if same_parent {
                    'N'
                } else {
                    'V'
                })?;
            }
            MutationIntent::RemoveFile { .. } => {
                // A share may be unshared or bypass the signed-in user's trash.
                if !personal && entry.permissions.is_none() {
                    return Err(MutationError::Unsupported(
                        "Nextcloud could not confirm an item in personal home storage",
                    ));
                }
                entry.require('D')?;
                if !personal {
                    return Err(ProviderError::Permission.into());
                }
            }
            _ => return Err(MutationError::Invalid),
        }
        let (_, path) = entry.path.split_last().ok_or(MutationError::Conflict)?;
        let parent = if path.is_empty() {
            ROOT_ID.to_owned()
        } else {
            let parent = self.stat(path, true).await.map_err(preflight)?;
            if !parent.collection {
                return Err(MutationError::Conflict);
            }
            parent.id
        };
        let observed = entry.clone().into_node(parent)?;
        if !same_version(before, &observed)
            || before.parent_id != observed.parent_id
            || before.name != observed.name
        {
            return Err(MutationError::Conflict);
        }
        Ok(entry)
    }

    async fn namespace_target(
        &self,
        parent: &str,
        name: &str,
        right: Option<char>,
    ) -> Result<Vec<String>> {
        let entry = if parent == ROOT_ID {
            self.stat(&[], true).await.map_err(preflight)?
        } else {
            self.resolve(parent).await.map_err(preflight)?
        };
        if !entry.collection {
            return Err(MutationError::Conflict);
        }
        if right == Some('C')
            && entry.permissions.is_none()
            && !entry.in_personal_home(parent == ROOT_ID)
        {
            return Err(MutationError::Unsupported(
                "Nextcloud MOVE requires verified destination storage or create permission",
            ));
        }
        if let Some(flag) = right {
            entry.require(flag)?;
        }
        let mut path = entry.path;
        path.push(name.to_owned());
        Ok(path)
    }

    async fn receipt_target(
        &self,
        path: &[String],
        parent: &str,
        collection: bool,
        response: Response,
    ) -> Result<Entry> {
        let dav_id = written_file_id(&response)?.to_owned();
        drop(response);
        let observed = self
            .stat(path, collection)
            .await
            .map_err(|_| MutationError::Uncertain)?;
        if observed.collection != collection || observed.dav_id.as_deref() != Some(dav_id.as_str())
        {
            return Err(MutationError::Uncertain);
        }
        let (_, parent_path) = path.split_last().ok_or(MutationError::Uncertain)?;
        if parent != ROOT_ID {
            // DAV targets are paths. Verify the destination still belongs
            // to its intended stable parent before acknowledging the receipt.
            let confirmed = self
                .stat(parent_path, true)
                .await
                .map_err(|_| MutationError::Uncertain)?;
            if confirmed.id != parent || !confirmed.collection {
                return Err(MutationError::Uncertain);
            }
        }
        self.remember(&observed).await;
        Ok(observed)
    }

    async fn mkdir(
        &self,
        parent: &str,
        name: &str,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        let path = self.namespace_target(parent, name, Some('K')).await?;
        let target = self.file_url(&path, false)?;
        let response = self
            .namespace_request(
                self.client
                    .request(method(b"MKCOL")?, target)
                    .header(header::IF_NONE_MATCH, "*"),
                StatusCode::CREATED,
                dispatch,
            )
            .await?;
        let entry = self.receipt_target(&path, parent, true, response).await?;
        Ok(MutationReceipt::Upsert(entry.into_node(parent.into())?))
    }

    async fn relocate(
        &self,
        before: &Node,
        parent: &str,
        source: Entry,
        path: Vec<String>,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        if source.path == path {
            return Ok(MutationReceipt::Upsert(before.clone()));
        }
        let etag = before.etag.as_deref().ok_or(MutationError::Invalid)?;
        let folder = source.collection;
        let response = self
            .namespace_request(
                self.client
                    .request(method(b"MOVE")?, self.file_url(&source.path, folder)?)
                    .header(header::IF_MATCH, etag)
                    .header("Destination", self.file_url(&path, folder)?.as_str())
                    .header("Overwrite", "F"),
                StatusCode::CREATED,
                dispatch,
            )
            .await?;
        let observed = self.receipt_target(&path, parent, folder, response).await?;
        let node = observed.into_node(parent.into())?;
        // A follow-up PROPFIND can observe a different editor's upload;
        // never rebase pending journal saves onto that newer content.
        if !folder && !same_version(before, &node) {
            return Err(MutationError::Uncertain);
        }
        Ok(MutationReceipt::Upsert(node))
    }

    async fn prepare_action(&self, intent: &MutationIntent) -> Result<Action> {
        match intent {
            MutationIntent::Relocate {
                before,
                parent,
                name,
            } => {
                let source = self.mutation_source(intent).await?;
                let right = (before.parent_id.as_ref() != Some(parent)).then_some('C');
                let path = self.namespace_target(parent, name, right).await?;
                // Compare whole components, excluding the new leaf name.
                if source.collection && path[..path.len() - 1].starts_with(&source.path) {
                    return Err(MutationError::Invalid);
                }
                Ok(Action::Move { source, path })
            }
            MutationIntent::RemoveFile { .. } => {
                let trash = self.instance.endpoint(&[
                    "remote.php",
                    "dav",
                    "trashbin",
                    &self.user_id,
                    "trash",
                    "",
                ])?;
                self.trash_proof(&trash, None)
                    .await
                    .map_err(|error| match error {
                        MutationError::Conflict
                        | MutationError::Invalid
                        | MutationError::Provider(ProviderError::Permission) => {
                            MutationError::Unsupported(TRASH_REQUIRED)
                        }
                        error => error,
                    })?;
                Ok(Action::Remove {
                    source: self.mutation_source(intent).await?,
                    trash,
                })
            }
            _ => Err(MutationError::Invalid),
        }
    }

    async fn remove(
        &self,
        before: &Node,
        source: Entry,
        trash: Url,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        let etag = before.etag.as_deref().ok_or(MutationError::Invalid)?;
        let url = self.file_url(&source.path, source.collection)?;
        if source.collection {
            // Do this even when the worker just prepared the operation. DAV
            // DELETE is recursive, and preparation may have been cached.
            let rows = self.propfind(&url, true).await.map_err(preflight)?;
            let [root] = rows.as_slice() else {
                return Err(MutationError::Conflict);
            };
            if !root.collection
                || root.path != source.path
                || root.id != source.id
                || root.etag != source.etag
                || !root.in_personal_home(false)
            {
                return Err(MutationError::Conflict);
            }
        }
        self.namespace_request(
            self.client
                .delete(url)
                .header(header::IF_MATCH, etag)
                .header("X-NC-Skip-Trashbin", "false"),
            StatusCode::NO_CONTENT,
            dispatch,
        )
        .await?;
        // A backend can bypass Trash even when the user's Trash endpoint is
        // enabled. A 204 or a missing original file alone is insufficient.
        self.trash_proof(&trash, Some((&source, before.size)))
            .await
            .map_err(|_| MutationError::Uncertain)?;
        Ok(MutationReceipt::Removed {
            item: before.id.clone(),
        })
    }

    async fn trash_proof(&self, trash: &Url, removed: Option<(&Entry, u64)>) -> Result<()> {
        let request = self.client
            .request(method(b"PROPFIND")?, trash.clone())
            .header("Depth", if removed.is_some() { "1" } else { "0" })
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(r#"<d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns"><d:prop><d:resourcetype/><oc:fileid/><oc:size/><nc:trashbin-original-location/></d:prop></d:propfind>"#);
        let response = self
            .namespace_request(
                request,
                StatusCode::MULTI_STATUS,
                &mut CreateDispatch::Unknown,
            )
            .await?;
        let body = super::transport::bounded_body(response, MAX_TRASH_RESPONSE).await?;
        let body = std::str::from_utf8(&body).map_err(|_| MutationError::Uncertain)?;
        let document = Document::parse(body).map_err(|_| MutationError::Uncertain)?;
        let multistatus = document.root_element();
        if !multistatus.has_tag_name((DAV, "multistatus")) {
            return Err(MutationError::Uncertain);
        }
        let original = removed.map(|(entry, size)| {
            (
                entry.id.as_str(),
                entry.path.join("/"),
                entry.collection,
                size,
            )
        });
        let mut roots = 0;
        let mut matches = 0;
        for row in multistatus
            .children()
            .filter(|row| row.has_tag_name((DAV, "response")))
        {
            let href = xml_child(row, (DAV, "href"))
                .and_then(|element| element.text())
                .ok_or(MutationError::Uncertain)?;
            let path = self.instance.href_path(href, trash)?;
            let property = |name| property_ok(row, name);
            let Some(kind) = property((DAV, "resourcetype")) else {
                continue;
            };
            let collection = xml_child(kind, (DAV, "collection")).is_some();
            if collection && path.is_empty() {
                roots += 1;
            } else if let Some((id, original_path, folder, size)) = original.as_ref()
                && path.len() == 1
                && collection == *folder
                && property((OC, "fileid")).and_then(|value| value.text()) == Some(*id)
                && (collection
                    || property((OC, "size"))
                        .and_then(|value| value.text())
                        .and_then(|value| value.parse::<u64>().ok())
                        == Some(*size))
                && property((NC, "trashbin-original-location"))
                    .and_then(|value| value.text())
                    .is_some_and(|value| value.strip_prefix('/').unwrap_or(value) == original_path)
            {
                matches += 1;
            }
        }
        if roots != 1 || (original.is_some() && matches != 1) {
            return Err(MutationError::Uncertain);
        }
        Ok(())
    }
}

#[async_trait]
impl MutationProvider for NextcloudProvider {
    fn deletion(&self) -> DeletionSupport {
        DeletionSupport {
            recycle_bin: true,
            permanent: false,
        }
    }

    fn supports_empty_folder_removal(&self) -> bool {
        false
    }

    // Read-only admission through the service's dyn MutationProvider.
    // The worker independently repeats the full preflight at dispatch time.
    async fn prepare_mutation(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        self.check_mutation(request)?;
        if request.intent.before().is_some() {
            let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
            tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled.into()),
                result = self.mutation_source(&request.intent) => result?,
            };
        }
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
            // MOVE and DELETE preflight runs in the worker's retryable preparation
            // phase; unsent failures before dispatch also report CreateNotSent.
            let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
            let action = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled.into()),
                result = self.prepare_action(&request.intent) => result?,
            };
            *self.prepared.lock().await = Some(Prepared {
                operation: operation.into(),
                request: request.clone(),
                checked: tokio::time::Instant::now(),
                action,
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
                let receipt = if let MutationIntent::CreateFolder { parent, name } = &request.intent {
                    self.mkdir(parent, name, dispatch).await?
                } else {
                    let prepared = self.prepared.lock().await.take_if(|p|
                        !operation.is_empty() && p.operation == operation && p.request == *request);
                    let action = match prepared {
                        Some(p) if p.checked.elapsed() < Duration::from_secs(5) => p.action,
                        _ => self.prepare_action(&request.intent).await?,
                    };
                    match (&request.intent, action) {
                        (MutationIntent::Relocate { before, parent, .. }, Action::Move { source, path }) =>
                            self.relocate(before, parent, source, path, dispatch).await?,
                        (MutationIntent::RemoveFile { before } | MutationIntent::RemoveFolder { before }, Action::Remove { source, trash }) =>
                            self.remove(before, source, trash, dispatch).await?,
                        _ => return Err(MutationError::Invalid),
                    }
                };
                if !request.accepts(&receipt) {
                    return Err(MutationError::Uncertain);
                }
                Ok(receipt)
            } => result,
        };
        match result {
            Err(MutationError::Uncertain) if *dispatch == CreateDispatch::Checking => {
                Err(MutationError::CreateNotSent(ProviderError::Cancelled))
            }
            Err(MutationError::Provider(
                reason @ (ProviderError::Throttled(_)
                | ProviderError::Unavailable
                | ProviderError::Cancelled),
            )) if *dispatch == CreateDispatch::Checking => {
                Err(MutationError::CreateNotSent(reason))
            }
            Err(MutationError::Provider(reason))
                if *dispatch == CreateDispatch::Checking
                    && matches!(request.intent, MutationIntent::CreateFolder { .. }) =>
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
        let MutationIntent::Relocate { before, .. } = &request.intent else {
            // Name-only observations and missing files or folders cannot prove
            // which actor applied a mutation. Keep the operation for review.
            return Ok(MutationReconciliation::Indeterminate);
        };
        let observed = match self.node(&request.scope, &before.id, cancel).await {
            Ok(node) => node,
            Err(ProviderError::NotFound | ProviderError::VersionChanged) => {
                return Ok(MutationReconciliation::Indeterminate);
            }
            Err(error) => return Err(error.into()),
        };
        // A collection ETag may change during MOVE. The exact ID, folder
        // kind, new name and parent are checked by request.accepts below.
        if before.kind == NodeKind::File && !same_version(before, &observed) {
            return Ok(MutationReconciliation::Conflict);
        }
        let receipt = MutationReceipt::Upsert(observed);
        if request.accepts(&receipt) {
            return Ok(MutationReconciliation::Applied(receipt));
        }
        Ok(MutationReconciliation::Indeterminate)
    }
}

#[cfg(test)]
#[path = "mutation_tests.rs"]
mod tests;
