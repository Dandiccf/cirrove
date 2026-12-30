use super::{AccessItem, ChildrenResponse, OneDrive, map_item, upload::GraphBody};
use async_trait::async_trait;
use cirrove_core::mutation::{
    MutationError, MutationIntent, MutationProvider, MutationReceipt, MutationReconciliation,
    MutationRequest, Result,
};
use cirrove_core::upload::{CreateDispatch, UploadError};
use cirrove_core::{CancellationToken, Change, NodeKind, ProviderError};
use reqwest::{Method, StatusCode};
use serde_json::json;

fn error(error: UploadError) -> MutationError {
    match error {
        UploadError::Provider(p) => p.into(),
        UploadError::Conflict => MutationError::Conflict,
        UploadError::MetadataRestricted => MutationError::MetadataRestricted,
        UploadError::DeletionRestricted => MutationError::DeletionRestricted,
        UploadError::RetentionUnavailable => MutationError::RetentionUnavailable,
        UploadError::Quota => MutationError::Quota,
        UploadError::Locked => MutationError::Locked,
        UploadError::Invalid => MutationError::Invalid,
        UploadError::Unsupported(s) => MutationError::Unsupported(s),
        _ => MutationError::Uncertain,
    }
}

fn dispatch_error(failure: UploadError, dispatch: &CreateDispatch) -> MutationError {
    match failure {
        UploadError::Provider(reason) if *dispatch == CreateDispatch::Checking => {
            MutationError::CreateNotSent(reason)
        }
        UploadError::Uncertain if *dispatch == CreateDispatch::Checking => {
            MutationError::CreateNotSent(ProviderError::Unavailable)
        }
        other => error(other),
    }
}

impl OneDrive {
    async fn create_folder_receipt(
        &self,
        request: &MutationRequest,
        parent: &str,
        name: &str,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        self.check_mutation(request)?;
        *dispatch = CreateDispatch::Checking;
        let result = async {
            self.upload_call(cancel, self.check_destination(&request.scope, parent))
                .await?;
            self.post_folder(&request.scope, parent, name, cancel, dispatch)
                .await
        }
        .await;
        let node = result.map_err(|failure| dispatch_error(failure, dispatch))?;
        let receipt = MutationReceipt::Upsert(node);
        if request.accepts(&receipt) {
            Ok(receipt)
        } else {
            Err(MutationError::Uncertain)
        }
    }

    fn check_mutation(&self, request: &MutationRequest) -> Result<()> {
        request.validate()?;
        if matches!(request.intent, MutationIntent::TrashNativeDocument { .. }) {
            return Err(MutationError::Unsupported("native document Trash"));
        }
        if let MutationIntent::Relocate { before, .. } = &request.intent
            && before.kind == NodeKind::Folder
        {
            if before.package {
                return Err(MutationError::Unsupported("package relocation"));
            }
            // The same single-version requirement applies to a conditional PATCH.
            cirrove_core::mutation::permanent_delete_version(before.etag.as_deref())?;
        }
        if request.scope.account != self.account || request.scope.provider != "onedrive" {
            return Err(MutationError::Invalid);
        }
        Ok(())
    }
}
#[async_trait]
impl MutationProvider for OneDrive {
    async fn prepare_mutation(
        &self,
        request: &MutationRequest,
        _cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        self.check_mutation(request)?;
        Ok(None)
    }

    /// OneDrive answers yes to both. An ordinary `DELETE` puts the item in the
    /// drive's recycle bin, which was demonstrated on a live account on
    /// 2026-09-16 by deleting a file through the mount and finding it there;
    /// and Graph has a `permanentDelete` action for the second gesture.
    fn deletion(&self) -> cirrove_core::mutation::DeletionSupport {
        cirrove_core::mutation::DeletionSupport {
            recycle_bin: true,
            permanent: true,
        }
    }

    async fn delete_permanently(
        &self,
        scope: &cirrove_core::Scope,
        item: &str,
        etag: Option<&str>,
        deadline: Option<tokio::time::Instant>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if scope.account != self.account
            || scope.provider != "onedrive"
            || scope.collection.is_empty()
            || item.is_empty()
        {
            return Err(MutationError::Invalid);
        }
        let version = cirrove_core::mutation::permanent_delete_version(etag)?;
        let deadline = deadline.ok_or(MutationError::Invalid)?;
        if cancel.is_cancelled() || tokio::time::Instant::now() >= deadline {
            return Err(ProviderError::Cancelled.into());
        }
        let url = self.resource_url(&[
            "drives",
            &scope.collection,
            "items",
            item,
            "permanentDelete",
        ])?;
        // The eTag goes with it for the same reason it goes with every other
        // mutation: what is destroyed must be what was looked at. Without it a
        // person could ask to destroy the version they read and destroy one
        // they never saw.
        let response = self
            .authorized_upload_tracked(
                &mut CreateDispatch::Unknown,
                Method::POST,
                url,
                None,
                Some(version),
                Some((deadline, cancel)),
            )
            .await
            .map_err(error)?;
        match response.status() {
            // Only 204 confirms permanentDelete. Losing sight of the item
            // cannot establish that this request removed it permanently.
            StatusCode::NO_CONTENT => Ok(()),
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => Err(MutationError::Conflict),
            StatusCode::LOCKED => Err(MutationError::Locked),
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => {
                Err(MutationError::Provider(ProviderError::Permission))
            }
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                // Respect the account delay without inferring an unsent delete.
                let _ = self.throttle(&response).await;
                Err(MutationError::Uncertain)
            }
            _ => Err(MutationError::Uncertain),
        }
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
        _operation: &str,
        request: &MutationRequest,
        prepared_item: Option<&str>,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        *dispatch = CreateDispatch::Unknown;
        if prepared_item.is_some() {
            return Err(MutationError::Invalid);
        }
        if let MutationIntent::CreateFolder { parent, name } = &request.intent {
            return self
                .create_folder_receipt(request, parent, name, cancel, dispatch)
                .await;
        }
        self.check_mutation(request)?;
        let before = request.intent.before().ok_or(MutationError::Invalid)?;
        if before.kind == NodeKind::Folder
            && matches!(request.intent, MutationIntent::Relocate { .. })
        {
            *dispatch = CreateDispatch::Checking;
        }
        self.upload_call(cancel, async {
            // The journal can outlive a permission change or a move. Check
            // the selected source before PATCH as well as before DELETE.
            // A successful GET cannot establish write access. Keep If-Match.
            let url =
                self.resource_url(&["drives", &request.scope.collection, "items", &before.id])?;
            let mut probe = url.clone();
            probe
                .query_pairs_mut()
                .append_pair("$select", AccessItem::SELECT);
            self.expand_write_rights(&mut probe);
            let bytes = self.request_bytes(probe).await?;
            let observed: AccessItem =
                serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            let rights = observed.write_rights(self, &request.scope)?;
            let checkout = observed.checkout_state(self.checkout_identity.as_ref());
            let current = &observed.item;
            let parent = current.parent_reference.as_ref();
            if observed.root.is_some()
                || current.id != before.id
                || current.name.as_ref() != Some(&before.name)
                || parent.and_then(|p| p.id.as_ref()) != before.parent_id.as_ref()
                || parent.and_then(|p| p.drive_id.as_ref()) != Some(&request.scope.collection)
                || current.e_tag != before.etag
                || before.package
                || current.ordinary_kind().as_ref() != Some(&before.kind)
            {
                return Err(UploadError::Conflict);
            }
            if matches!(
                checkout?,
                cirrove_core::CheckoutState::CheckedOut {
                    holder_matches: false
                }
            ) {
                return Err(ProviderError::Permission.into());
            }
            if rights.is_some_and(|r| match &request.intent {
                // Graph also refused cross-parent moves with Delete alone,
                // even when the request kept the current name.
                MutationIntent::Relocate { .. } => !r.edit || !r.delete,
                _ => !r.delete,
            }) {
                return Err(ProviderError::Permission.into());
            }
            if let MutationIntent::Relocate { parent, .. } = &request.intent
                && (before.parent_id.as_ref() != Some(parent)
                    || self
                        .checkout_identity
                        .as_ref()
                        .is_some_and(|(_, tenant)| AccessItem::supports_item_rights(tenant)))
            {
                // Direct Write on a child can coexist with a read-only parent.
                // Probe by ID, never by listing the drive or its children.
                // The parent can report Add even if the child omits its mask.
                self.check_destination(&request.scope, parent).await?;
            }
            // Check the resolved item, including linked drives. Keep the
            // empty-folder observation last, immediately before DELETE.
            let personal_relocation = matches!(request.intent, MutationIntent::Relocate { .. })
                && observed.personal_drive();
            let policy = self
                .write_retention(&request.scope, &before.id, personal_relocation)
                .await?;
            match request.intent {
                MutationIntent::Relocate { .. }
                    if policy.metadata_update_allowed == Some(false) =>
                {
                    return Err(UploadError::MetadataRestricted);
                }
                MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. }
                    if policy.delete_allowed == Some(false) =>
                {
                    return Err(UploadError::DeletionRestricted);
                }
                _ => {}
            }
            if matches!(request.intent, MutationIntent::RemoveFolder { .. }) {
                // Emptiness is checked separately, last, and from the children
                // listing rather than the folder's own `childCount`. Graph's
                // DELETE on a folder is recursive, and a folder's eTag and
                // lastModifiedDateTime do not move when a child is added --
                // measured, see `folder_etag_and_mtime_ignore_their_children`.
                // So the eTag precondition below cannot detect a new child, and
                // the item's own counters are not trusted to either. The listing
                // was measured to be fresh immediately after a create.
                //
                // This narrows the window to one round trip. It does not close
                // it: a child created between this call and the DELETE is
                // destroyed by it. Nothing available over Graph closes it.
                let mut children = self.resource_url(&[
                    "drives",
                    &request.scope.collection,
                    "items",
                    &before.id,
                    "children",
                ])?;
                children
                    .query_pairs_mut()
                    .append_pair("$top", "1")
                    .append_pair("$select", "id");
                let bytes = self.request_bytes(children).await?;
                let page: ChildrenResponse =
                    serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
                if !page.value.is_empty() || page.next.is_some() {
                    return Err(UploadError::Conflict);
                }
            }
            let (method, body) = match &request.intent {
                MutationIntent::Relocate { parent, name, .. } => (
                    Method::PATCH,
                    Some(json!({
                        "name": name,
                        "parentReference": { "id": parent },
                        "@microsoft.graph.conflictBehavior": "fail"
                    })),
                ),
                MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. } => {
                    (Method::DELETE, None)
                }
                _ => return Err(UploadError::Invalid),
            };
            let response = self
                .authorized_upload_tracked(
                    dispatch,
                    method,
                    url,
                    body.map(GraphBody::Json),
                    before.etag.as_deref(),
                    None,
                )
                .await?;
            if matches!(
                request.intent,
                MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. }
            ) && response.status() == StatusCode::NO_CONTENT
            {
                return Ok(MutationReceipt::Removed {
                    item: before.id.clone(),
                });
            }
            let (status, bytes) = self.upload_body(response, false).await?;
            if status != StatusCode::OK
                || matches!(
                    request.intent,
                    MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. }
                )
            {
                return Err(UploadError::Uncertain);
            }
            let result: AccessItem =
                serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            if result.root.is_some() || !result.matches_connection(self) {
                return Err(UploadError::Uncertain);
            }
            let item = result.item;
            if item.ordinary_kind().as_ref() != Some(&before.kind)
                || item
                    .parent_reference
                    .as_ref()
                    .and_then(|p| p.drive_id.as_ref())
                    != Some(&request.scope.collection)
            {
                return Err(UploadError::Uncertain);
            }
            let Change::Upsert(node) = map_item(item).map_err(|_| UploadError::Uncertain)? else {
                return Err(UploadError::Uncertain);
            };
            let receipt = MutationReceipt::Upsert(node);
            if !request.accepts(&receipt) {
                return Err(UploadError::Uncertain);
            }
            Ok(receipt)
        })
        .await
        .map_err(|failure| dispatch_error(failure, dispatch))
    }

    async fn reconcile_mutation(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        self.check_mutation(request)?;
        let Some(before) = request.intent.before() else {
            // A matching folder name cannot prove which actor created it. Do not
            // adopt somebody else's directory or replay creation after a lost reply.
            return Ok(MutationReconciliation::Indeterminate);
        };
        let mut url =
            self.resource_url(&["drives", &request.scope.collection, "items", &before.id])?;
        if self.checkout_identity.is_some()
            && before.kind == NodeKind::Folder
            && matches!(request.intent, MutationIntent::Relocate { .. })
        {
            // Ask for tenant and root evidence explicitly on recovery as well.
            url.query_pairs_mut().append_pair(
                "$select",
                &format!("{},size,cTag,lastModifiedDateTime", AccessItem::SELECT),
            );
        }
        let observed: AccessItem = match self.resource_at(url, cancel).await {
            Ok(item) => item,
            Err(ProviderError::NotFound) => return Ok(MutationReconciliation::Indeterminate),
            Err(error) => return Err(error.into()),
        };
        if observed.root.is_some() || !observed.matches_connection(self) {
            return Ok(MutationReconciliation::Conflict);
        }
        let item = observed.item;
        if item.deleted.is_some()
            || item
                .parent_reference
                .as_ref()
                .and_then(|p| p.drive_id.as_ref())
                .is_none()
        {
            return Ok(MutationReconciliation::Indeterminate);
        }
        let kind = item.ordinary_kind();
        let node = item.into_requested_node(&request.scope, &before.id)?;
        if before.package || kind.as_ref() != Some(&before.kind) {
            return Ok(MutationReconciliation::Conflict);
        }
        let receipt = MutationReceipt::Upsert(node.clone());
        if request.accepts(&receipt) {
            // Same immutable item identity at the requested location is enough
            // for a namespace change. Content may have changed independently.
            return Ok(MutationReconciliation::Applied(receipt));
        }
        if node.etag == before.etag
            && node.name == before.name
            && node.parent_id == before.parent_id
            && node.kind == before.kind
            && node.target == before.target
        {
            Ok(MutationReconciliation::Uncommitted)
        } else {
            Ok(MutationReconciliation::Conflict)
        }
    }
}
