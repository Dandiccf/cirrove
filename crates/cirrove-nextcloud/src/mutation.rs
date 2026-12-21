use super::{NextcloudProvider, ROOT_ID, dav::Entry, instance::valid_segment, valid_id};
use async_trait::async_trait;
use cirrove_core::mutation::{
    DeletionSupport, MutationError, MutationIntent, MutationProvider, MutationReceipt,
    MutationReconciliation, MutationRequest, Result,
};
use cirrove_core::{CancellationToken, Node, NodeKind, Priority, ProviderError, ReadProvider};
use reqwest::{Method, RequestBuilder, Response, StatusCode, Url, header};
use roxmltree::{Document, Node as XmlNode};

const DAV: &str = "DAV:";
const OC: &str = "http://owncloud.org/ns";
const NC: &str = "http://nextcloud.org/ns";
const MAX_TRASH_RESPONSE: usize = 8 * 1024 * 1024;
const FOLDER_RELOCATION: &str = "Nextcloud WebDAV cannot check a folder ETag when moving it";
const FOLDER_REMOVAL: &str = "Nextcloud WebDAV cannot delete a folder only if it is still empty";
const TRASH_REQUIRED: &str = "Nextcloud Deleted files is required to remove a file";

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

impl NextcloudProvider {
    fn check_mutation(&self, request: &MutationRequest) -> Result<()> {
        self.check_scope(&request.scope)?;
        match &request.intent {
            MutationIntent::RemoveFolder { .. } => {
                return Err(MutationError::Unsupported(FOLDER_REMOVAL));
            }
            MutationIntent::Relocate { before, .. } if before.kind == NodeKind::Folder => {
                return Err(MutationError::Unsupported(FOLDER_RELOCATION));
            }
            MutationIntent::TrashNativeDocument { .. } => {
                return Err(MutationError::Unsupported(
                    "Nextcloud native document Trash",
                ));
            }
            _ => {}
        }
        request.validate()?;
        if let Some(before) = request.intent.before() {
            if before.kind != NodeKind::File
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
            if matches!(request.intent, MutationIntent::RemoveFile { .. })
                && before.name.ends_with(".part")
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
    ) -> Result<Response> {
        let response = self.write_request(request).await?;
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

    async fn mutation_source(&self, before: &Node) -> Result<Entry> {
        let entry = self.resolve(&before.id).await.map_err(preflight)?;
        // A share mount root can be unshared by DAV removal, and external
        // storage moves can be implemented as copy followed by deletion.
        if !entry.in_personal_home(false) {
            return Err(MutationError::Unsupported(
                "Nextcloud could not confirm a file in personal home storage",
            ));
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
        home_only: bool,
    ) -> Result<Vec<String>> {
        let entry = match (parent, home_only) {
            (ROOT_ID, false) => None,
            (ROOT_ID, true) => Some(self.stat(&[], true).await.map_err(preflight)?),
            _ => Some(self.resolve(parent).await.map_err(preflight)?),
        };
        let mut path = if let Some(entry) = entry {
            if !entry.collection {
                return Err(MutationError::Conflict);
            }
            if home_only && !entry.in_personal_home(parent == ROOT_ID) {
                return Err(MutationError::Unsupported(
                    "Nextcloud MOVE requires a verified personal-home destination",
                ));
            }
            entry.path
        } else {
            Vec::new()
        };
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

    async fn mkdir(&self, parent: &str, name: &str) -> Result<MutationReceipt> {
        let path = self.namespace_target(parent, name, false).await?;
        let target = self.file_url(&path, false)?;
        let response = self
            .namespace_request(
                self.client
                    .request(method(b"MKCOL")?, target)
                    .header(header::IF_NONE_MATCH, "*"),
                StatusCode::CREATED,
            )
            .await?;
        let entry = self.receipt_target(&path, parent, true, response).await?;
        Ok(MutationReceipt::Upsert(entry.into_node(parent.into())?))
    }

    async fn relocate(&self, before: &Node, parent: &str, name: &str) -> Result<MutationReceipt> {
        let source = self.mutation_source(before).await?;
        let path = self.namespace_target(parent, name, true).await?;
        if source.path == path {
            return Ok(MutationReceipt::Upsert(before.clone()));
        }
        let etag = before.etag.as_deref().ok_or(MutationError::Invalid)?;
        let response = self
            .namespace_request(
                self.client
                    .request(method(b"MOVE")?, self.file_url(&source.path, false)?)
                    .header(header::IF_MATCH, etag)
                    .header("Destination", self.file_url(&path, false)?.as_str())
                    .header("Overwrite", "F"),
                StatusCode::CREATED,
            )
            .await?;
        let observed = self.receipt_target(&path, parent, false, response).await?;
        let node = observed.into_node(parent.into())?;
        // A follow-up PROPFIND can observe a different editor's upload;
        // never rebase pending journal saves onto that newer content.
        if !same_version(before, &node) {
            return Err(MutationError::Uncertain);
        }
        Ok(MutationReceipt::Upsert(node))
    }

    async fn remove_file(&self, before: &Node) -> Result<MutationReceipt> {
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
        let source = self.mutation_source(before).await?;
        let etag = before.etag.as_deref().ok_or(MutationError::Invalid)?;
        self.namespace_request(
            self.client
                .delete(self.file_url(&source.path, false)?)
                .header(header::IF_MATCH, etag)
                .header("X-NC-Skip-Trashbin", "false"),
            StatusCode::NO_CONTENT,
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
            .namespace_request(request, StatusCode::MULTI_STATUS)
            .await?;
        let body = super::transport::bounded_body(response, MAX_TRASH_RESPONSE).await?;
        let body = std::str::from_utf8(&body).map_err(|_| MutationError::Uncertain)?;
        let document = Document::parse(body).map_err(|_| MutationError::Uncertain)?;
        let multistatus = document.root_element();
        if !multistatus.has_tag_name((DAV, "multistatus")) {
            return Err(MutationError::Uncertain);
        }
        let original = removed.map(|(entry, size)| (entry.id.as_str(), entry.path.join("/"), size));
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
            let property = |name| trash_property(row, name);
            let Some(kind) = property((DAV, "resourcetype")) else {
                continue;
            };
            let collection = xml_child(kind, (DAV, "collection")).is_some();
            if collection && path.is_empty() {
                roots += 1;
            } else if let Some((id, original_path, size)) = original.as_ref()
                && path.len() == 1
                && !collection
                && property((OC, "fileid")).and_then(|value| value.text()) == Some(*id)
                && property((OC, "size"))
                    .and_then(|value| value.text())
                    .and_then(|value| value.parse::<u64>().ok())
                    == Some(*size)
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

fn xml_child<'a, 'input>(
    node: XmlNode<'a, 'input>,
    name: (&str, &str),
) -> Option<XmlNode<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

fn trash_property<'a, 'input>(
    row: XmlNode<'a, 'input>,
    name: (&str, &str),
) -> Option<XmlNode<'a, 'input>> {
    row.children()
        .filter(|node| node.has_tag_name((DAV, "propstat")))
        .filter(|node| {
            xml_child(*node, (DAV, "status"))
                .and_then(|status| status.text())
                .and_then(|status| status.split_ascii_whitespace().nth(1))
                == Some("200")
        })
        .filter_map(|node| xml_child(node, (DAV, "prop")))
        .find_map(|prop| xml_child(prop, name))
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
                    MutationIntent::Relocate { before, parent, name } => self.relocate(before, parent, name).await?,
                    MutationIntent::RemoveFile { before } => self.remove_file(before).await?,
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
        let MutationIntent::Relocate { before, .. } = &request.intent else {
            // Name-only folder observations and missing files cannot prove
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
        if !same_version(before, &observed) {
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
