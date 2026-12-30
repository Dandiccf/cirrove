//! Google create, replacement and namespace mutations for writable My Drive mounts.
//! Prepared IDs and resumable session URLs stay inside opaque vault checkpoints.
use super::{files::File, transport::body, *};
use async_trait::async_trait;
use cirrove_core::mutation::{
    MutationError, MutationIntent, MutationProvider, MutationReceipt, MutationReconciliation,
    MutationRequest,
};
use cirrove_core::upload::{
    CreateDispatch, Reconciliation, Result, UploadError, UploadIntent, UploadProgress,
    UploadProvider, UploadRequest, UploadStep,
};
use cirrove_core::{CancellationToken, Node, NodeKind, Priority, ProviderError, ReadProvider};
use reqwest::{Method, Response, StatusCode, Url};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{future::Future, time::Duration};

const ALIGNMENT: u64 = 256 * 1024;
const PART_SIZE: u32 = 8 * 1024 * 1024;
const MAX_UPLOAD_RESPONSE: usize = 1024 * 1024;
const MAX_CHECKPOINT: usize = 64 * 1024;
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";

/// Exact identity for an isolated folder create. The caller persists this
/// before mutation, so a lost response can be inspected by ID rather than by
/// Google's non-unique sibling name.
#[derive(Clone, Serialize)]
pub struct PreparedFolder {
    id: String,
    parent: String,
    name: String,
}

/// Conditional namespace mutations shared by writable mounts and the validator.
///
/// Drive allows duplicate sibling names. Checking the destination before a
/// conditional rename or move cannot reserve it against a concurrent client.
#[derive(Clone)]
pub struct GoogleValidationMutations {
    drive: GoogleDrive,
}
impl PreparedFolder {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// Result of an isolated test against Drive's undocumented HTTP ETag behavior.
/// The ETag itself is deliberately not exposed or persisted in this result.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum MetadataPreconditionProbe {
    NoStrongEtag {
        item: String,
        version: String,
    },
    Tested {
        item: String,
        before_version: String,
        updated_version: String,
        final_version: String,
        stale_rejected: bool,
        final_name: String,
    },
}

/// Result of the isolated Drive v2 ETag capability probe. Drive v3 omits the
/// file ETag, while v2 still exposes one in the resource body. This result
/// deliberately records only the capability outcome, never the ETag itself.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum V2MetadataPreconditionProbe {
    NoStrongEtag {
        item: String,
        version: String,
    },
    Tested {
        item: String,
        before_version: String,
        updated_version: String,
        final_version: String,
        stale_rejected: bool,
        original_name_restored: bool,
    },
}

/// Result of the isolated Drive v2 resumable-content capability probe. Raw
/// ETags and resumable session URLs never leave the adapter.
#[derive(Clone, Debug, Serialize)]
pub struct V2ContentPreconditionProbe {
    pub item: String,
    pub before_version: String,
    pub race_version: String,
    pub updated_version: String,
    pub final_version: String,
    pub stale_session_rejected: bool,
    pub intervening_change_rejected_at_commit: bool,
    pub original_name_restored: bool,
    pub original_content_restored: bool,
}

/// Durable non-secret description of the Drive v2 final-commit probe.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct V2ContentPreconditionPlan {
    item: String,
    parent: String,
    name: String,
    original_size: u64,
    original_sha256: String,
    accepted_size: u64,
    accepted_sha256: String,
}
impl V2MetadataPreconditionProbe {
    pub fn stale_rejected(&self) -> Option<bool> {
        match self {
            Self::NoStrongEtag { .. } => None,
            Self::Tested { stale_rejected, .. } => Some(*stale_rejected),
        }
    }
}

#[derive(Deserialize)]
struct V2File {
    id: String,
    #[serde(rename = "teamDriveId")]
    team_drive_id: Option<String>,
    title: String,
    etag: Option<String>,
    #[serde(default)]
    parents: Vec<V2Parent>,
    version: String,
    #[serde(rename = "mimeType")]
    mime_type: Option<String>,
    #[serde(rename = "fileSize")]
    file_size: Option<String>,
    #[serde(default)]
    labels: V2Labels,
}

impl V2File {
    fn is_binary(&self) -> bool {
        !self.labels.trashed
            && self.parents.len() == 1
            && self.mime_type.as_deref().is_some_and(|mime| {
                !mime.is_empty() && !mime.starts_with("application/vnd.google-apps.")
            })
    }
}

const V2_FIELDS: &str =
    "id,title,etag,parents(id),version,labels(trashed),mimeType,fileSize,teamDriveId";

#[derive(Deserialize)]
struct V2Parent {
    id: String,
}

#[derive(Default, Deserialize)]
struct V2Labels {
    #[serde(default)]
    trashed: bool,
}
impl MetadataPreconditionProbe {
    pub fn stale_rejected(&self) -> Option<bool> {
        match self {
            Self::NoStrongEtag { .. } => None,
            Self::Tested { stale_rejected, .. } => Some(*stale_rejected),
        }
    }
}

/// Exact item and names for one isolated metadata-precondition probe. Persist
/// this value before calling `probe_metadata_precondition`.
#[derive(Clone, Serialize)]
pub struct MetadataPreconditionPlan {
    item: String,
    parent: String,
    original_name: String,
    accepted_name: String,
    stale_name: String,
}

/// Exact item and content digests for one isolated conditional-content probe.
/// The small deterministic payloads are supplied separately and never logged.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ContentPreconditionPlan {
    item: String,
    parent: String,
    name: String,
    accepted_size: u64,
    accepted_sha256: String,
    stale_size: u64,
    stale_sha256: String,
}

/// Exact item and digests for the large-content variant of the conditional
/// write probe. Session URLs and payload bytes are never part of this plan.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ResumablePreconditionPlan {
    item: String,
    parent: String,
    name: String,
    accepted_size: u64,
    accepted_sha256: String,
    stale_size: u64,
    stale_sha256: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ContentPreconditionProbe {
    NoStrongEtag {
        item: String,
        version: String,
    },
    Tested {
        item: String,
        before_version: String,
        updated_version: String,
        final_version: String,
        stale_rejected: bool,
        final_size: u64,
        final_sha256: String,
    },
}
impl ContentPreconditionProbe {
    pub fn stale_rejected(&self) -> Option<bool> {
        match self {
            Self::NoStrongEtag { .. } => None,
            Self::Tested { stale_rejected, .. } => Some(*stale_rejected),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ResumablePreconditionProbe {
    NoStrongEtag {
        item: String,
        version: String,
    },
    Tested {
        item: String,
        before_version: String,
        updated_version: String,
        final_version: String,
        stale_rejected: bool,
        final_size: u64,
        final_sha256: String,
    },
}
impl ResumablePreconditionProbe {
    pub fn stale_rejected(&self) -> Option<bool> {
        match self {
            Self::NoStrongEtag { .. } => None,
            Self::Tested { stale_rejected, .. } => Some(*stale_rejected),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum SavedUpload {
    Prepared {
        version: u8,
        request: UploadRequest,
        id: String,
    },
    Session {
        version: u8,
        request: UploadRequest,
        id: String,
        url: String,
        offset: u64,
        length: u32,
    },
}
impl SavedUpload {
    fn request(&self) -> &UploadRequest {
        match self {
            Self::Prepared { request, .. } | Self::Session { request, .. } => request,
        }
    }
    fn id(&self) -> &str {
        match self {
            Self::Prepared { id, .. } | Self::Session { id, .. } => id,
        }
    }
}

#[derive(Deserialize)]
struct GeneratedIds {
    #[serde(default)]
    ids: Vec<String>,
    space: String,
    kind: String,
}

fn protocol(message: &'static str) -> UploadError {
    ProviderError::Protocol(message).into()
}

fn decimal_version_after(after: &str, before: &str) -> bool {
    let after = after.trim_start_matches('0');
    let before = before.trim_start_matches('0');
    let after = if after.is_empty() { "0" } else { after };
    let before = if before.is_empty() { "0" } else { before };
    after.len() > before.len() || (after.len() == before.len() && after > before)
}

fn strong_etag(response: &Response) -> Option<String> {
    response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .filter(|value| valid_strong_etag(value))
        .map(str::to_owned)
}

fn valid_strong_etag(value: &str) -> bool {
    value.len() <= 1024
        && value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .is_some_and(|tag| {
                !tag.is_empty() && tag.bytes().all(|b| b == b'!' || (b'#'..=b'~').contains(&b))
            })
}

fn mounted_name_matches(current: &Node, acknowledged: &Node) -> bool {
    current.name == acknowledged.name
        || files::projected_name(&current.name, &current.id, false) == acknowledged.name
}

/// Preserve the raw Drive title when moving an item whose mounted ID-projected
/// name was left unchanged; otherwise write the caller's chosen name.
fn relocation_target_name<'a>(
    current: &'a Node,
    before: &Node,
    requested_name: &'a str,
) -> (&'a str, bool) {
    let preserved_projection = requested_name == before.name
        && current.name != requested_name
        && files::projected_name(&current.name, &before.id, false) == requested_name;
    if preserved_projection {
        (&current.name, true)
    } else {
        (requested_name, false)
    }
}

fn present_relocated_node(mut node: Node, remote_name: &str, preserved_projection: bool) -> Node {
    if preserved_projection && node.name == remote_name {
        node.name = files::projected_name(&node.name, &node.id, false);
    }
    node
}

fn present_google_observation(acknowledged: &Node, mut observed: Node) -> Node {
    if acknowledged.id == observed.id
        && acknowledged.kind == observed.kind
        && acknowledged.target.is_none()
        && files::projected_name(&acknowledged.name, &observed.id, false) == observed.name
    {
        observed.name = acknowledged.name.clone();
    }
    observed
}

impl GoogleDrive {
    /// Build the conditional namespace half used by both the mounted writer and
    /// the explicit protocol validators.
    pub fn validation_mutations(&self) -> GoogleValidationMutations {
        GoogleValidationMutations {
            drive: self.clone(),
        }
    }

    fn check_folder_destination(&self, scope: &Scope, parent: &str, name: &str) -> Result<()> {
        self.check_scope(scope).map_err(UploadError::Provider)?;
        valid_id(parent).map_err(UploadError::Provider)?;
        if name.is_empty()
            || name.len() > 4096
            || matches!(name, "." | "..")
            || name.contains(['/', '\0'])
        {
            return Err(UploadError::Invalid);
        }
        Ok(())
    }

    fn check_folder_plan(&self, scope: &Scope, plan: &PreparedFolder) -> Result<()> {
        self.check_folder_destination(scope, &plan.parent, &plan.name)?;
        valid_id(&plan.id).map_err(UploadError::Provider)
    }

    fn check_upload_checksum(file: &File, request: &UploadRequest) -> Result<()> {
        if file
            .sha256_checksum
            .as_deref()
            .is_some_and(|digest| !digest.eq_ignore_ascii_case(&request.sha256))
        {
            return Err(UploadError::Conflict);
        }
        Ok(())
    }

    /// Google can advance a file version after returning a successful write
    /// receipt. A chained save must use the version that later reads observe,
    /// including when the first write was the zero-byte truncation of O_TRUNC.
    /// Wait for two equal exact-ID observations before the durable worker may
    /// expose this node as the predecessor of another operation.
    async fn settle_written_node(
        &self,
        initial: Node,
        upload: Option<&UploadRequest>,
        cancel: &CancellationToken,
    ) -> Result<Node> {
        if !self.settle_write_receipts {
            return Ok(initial);
        }
        let mut previous: Option<Node> = None;
        for _ in 0..5 {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled.into()),
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            let file = self
                .file(&initial.id)
                .await
                .map_err(UploadError::Provider)?;
            let raw_name = file.name.clone();
            let mut current = file.node(&self.collection).map_err(UploadError::Provider)?;
            current.name = raw_name;
            if current.id != initial.id
                || current.parent_id != initial.parent_id
                || current.name != initial.name
                || current.kind != initial.kind
                || current.target != initial.target
            {
                return Err(UploadError::Uncertain);
            }
            if current.kind == NodeKind::File {
                let request = upload.ok_or(UploadError::Invalid)?;
                if current.size != request.size
                    || file.mime_type.starts_with("application/vnd.google-apps.")
                {
                    return Err(UploadError::Conflict);
                }
                Self::check_upload_checksum(&file, request)?;
                // The receipt proves its own head revision. Each subsequent
                // revision needs its own proof, even after a successful probe.
                // A metadata-only version bump can reuse the same proof.
                let known = previous.as_ref().unwrap_or(&initial);
                if current.content_revision() != known.content_revision()
                    && file.sha256_checksum.is_none()
                    && self.probe_sha256(&request.scope, &current, cancel).await? != request.sha256
                {
                    return Err(UploadError::Conflict);
                }
            }
            if previous.as_ref() == Some(&current) {
                return Ok(current);
            }
            previous = Some(current);
        }
        Err(UploadError::Uncertain)
    }

    fn folder_receipt(
        &self,
        plan: &PreparedFolder,
        file: File,
        etag: Option<String>,
    ) -> Result<Node> {
        if file.id != plan.id
            || file.name != plan.name
            || file.parents.as_slice() != [plan.parent.as_str()]
            || file.mime_type != FOLDER_MIME
            || file.trashed
            || !self.accepts_file(&file)
        {
            return Err(UploadError::Uncertain);
        }
        let precondition = etag.or_else(|| file.version.as_deref().map(version_precondition));
        let mut node = file
            .node(&self.collection)
            .map_err(|_| UploadError::Uncertain)?;
        node.name = plan.name.clone();
        node.etag = precondition;
        if node.kind != NodeKind::Folder {
            return Err(UploadError::Uncertain);
        }
        Ok(node)
    }

    /// Reserve a provider identity without changing Drive. The returned value
    /// must be persisted before `create_prepared_folder` is called.
    pub async fn prepare_folder(
        &self,
        scope: &Scope,
        parent: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<PreparedFolder> {
        self.check_folder_destination(scope, parent, name)?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            let plan = PreparedFolder {
                id: self.generated_id().await?,
                parent: parent.into(),
                name: name.into(),
            };
            self.check_folder_plan(scope, &plan)?;
            Ok(plan)
        })
        .await
    }

    /// Create only the exact prepared folder identity. A transport error is
    /// uncertain; inspect the same plan before attempting anything else.
    pub async fn create_prepared_folder(
        &self,
        scope: &Scope,
        plan: &PreparedFolder,
        cancel: &CancellationToken,
    ) -> Result<Node> {
        self.check_folder_plan(scope, plan)?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            let mut url = self.url(&["files"])?;
            url.query_pairs_mut().append_pair("fields", files::FIELDS);
            let response = self
                .authorized_json_upload(
                    Method::POST,
                    url,
                    &json!({
                        "id": plan.id,
                        "name": plan.name,
                        "parents": [plan.parent],
                        "mimeType": FOLDER_MIME
                    }),
                    None,
                    None,
                    Some(&plan.parent),
                )
                .await?;
            let etag = strong_etag(&response);
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            let file: File = serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            let node = self.folder_receipt(plan, file, etag)?;
            self.settle_written_node(node, None, cancel).await
        })
        .await
    }

    /// Inspect the prepared ID after a lost response. `None` proves only that
    /// this exact identity is not currently present.
    pub async fn inspect_prepared_folder(
        &self,
        scope: &Scope,
        plan: &PreparedFolder,
        cancel: &CancellationToken,
    ) -> Result<Option<Node>> {
        self.check_folder_plan(scope, plan)?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            match self.file_with_strong_etag(&plan.id).await {
                Ok((file, etag)) => self.folder_receipt(plan, file, etag).map(Some),
                Err(UploadError::Provider(ProviderError::NotFound)) => Ok(None),
                Err(error) => Err(error),
            }
        })
        .await
    }

    /// Validate a no-network probe plan. The caller persists the returned value
    /// before the first metadata mutation.
    pub fn prepare_metadata_precondition_probe(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        original_name: &str,
        accepted_name: &str,
        stale_name: &str,
    ) -> Result<MetadataPreconditionPlan> {
        self.check_folder_destination(scope, parent, original_name)?;
        for name in [accepted_name, stale_name] {
            self.check_folder_destination(scope, parent, name)?;
        }
        valid_id(item).map_err(UploadError::Provider)?;
        if accepted_name == original_name
            || stale_name == original_name
            || stale_name == accepted_name
        {
            return Err(UploadError::Invalid);
        }
        Ok(MetadataPreconditionPlan {
            item: item.into(),
            parent: parent.into(),
            original_name: original_name.into(),
            accepted_name: accepted_name.into(),
            stale_name: stale_name.into(),
        })
    }

    /// Characterize whether Drive v3 honors a strong response ETag as an
    /// `If-Match` precondition. This changes only the exact item in a plan that
    /// the caller has already persisted and created for this isolated run.
    pub async fn probe_metadata_precondition(
        &self,
        scope: &Scope,
        plan: &MetadataPreconditionPlan,
        cancel: &CancellationToken,
    ) -> Result<MetadataPreconditionProbe> {
        let checked = self.prepare_metadata_precondition_probe(
            scope,
            &plan.item,
            &plan.parent,
            &plan.original_name,
            &plan.accepted_name,
            &plan.stale_name,
        )?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            let (before, etag) = self.file_with_strong_etag(&checked.item).await?;
            self.check_probe_file(
                &before,
                &checked.item,
                &checked.parent,
                &checked.original_name,
            )?;
            let before_version = self.file_version(&before)?;
            let Some(etag) = etag else {
                return Ok(MetadataPreconditionProbe::NoStrongEtag {
                    item: checked.item.clone(),
                    version: before_version,
                });
            };

            let updated = self
                .conditional_metadata_name(&checked.item, &checked.accepted_name, &etag)
                .await?;
            self.check_probe_file(
                &updated,
                &checked.item,
                &checked.parent,
                &checked.accepted_name,
            )?;
            let updated_version = self.file_version(&updated)?;
            if !decimal_version_after(&updated_version, &before_version) {
                return Err(UploadError::Uncertain);
            }

            let stale_rejected = match self
                .conditional_metadata_name(&checked.item, &checked.stale_name, &etag)
                .await
            {
                Err(UploadError::Conflict) => true,
                Ok(stale) => {
                    self.check_probe_file(
                        &stale,
                        &checked.item,
                        &checked.parent,
                        &checked.stale_name,
                    )?;
                    false
                }
                Err(error) => return Err(error),
            };
            let final_file = self.file(&checked.item).await?;
            let expected_name = if stale_rejected {
                checked.accepted_name.as_str()
            } else {
                checked.stale_name.as_str()
            };
            self.check_probe_file(&final_file, &checked.item, &checked.parent, expected_name)?;
            let final_version = self.file_version(&final_file)?;
            if final_version != updated_version
                && !decimal_version_after(&final_version, &updated_version)
            {
                return Err(UploadError::Uncertain);
            }
            Ok(MetadataPreconditionProbe::Tested {
                item: checked.item.clone(),
                before_version,
                updated_version,
                final_version,
                stale_rejected,
                final_name: expected_name.into(),
            })
        })
        .await
    }

    /// Characterize Drive v2's file-resource ETag on an item created by the
    /// isolated validator. The first rename uses the current ETag, the second
    /// deliberately reuses that now-stale value, and a final conditional
    /// rename restores the original name. No ETag value leaves this method.
    pub async fn probe_v2_metadata_precondition(
        &self,
        scope: &Scope,
        plan: &MetadataPreconditionPlan,
        cancel: &CancellationToken,
    ) -> Result<V2MetadataPreconditionProbe> {
        let checked = self.prepare_metadata_precondition_probe(
            scope,
            &plan.item,
            &plan.parent,
            &plan.original_name,
            &plan.accepted_name,
            &plan.stale_name,
        )?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            let before = self.v2_file(&checked.item).await?;
            self.check_v2_probe_file(
                &before,
                &checked.item,
                &checked.parent,
                &checked.original_name,
            )?;
            let before_version = self.v2_file_version(&before)?;
            let Some(etag) = before
                .etag
                .as_deref()
                .filter(|value| valid_strong_etag(value))
            else {
                return Ok(V2MetadataPreconditionProbe::NoStrongEtag {
                    item: checked.item.clone(),
                    version: before_version,
                });
            };

            let updated = self
                .conditional_v2_metadata_name(&checked.item, &checked.accepted_name, etag)
                .await?;
            self.check_v2_probe_file(
                &updated,
                &checked.item,
                &checked.parent,
                &checked.accepted_name,
            )?;
            let updated_version = self.v2_file_version(&updated)?;
            if !decimal_version_after(&updated_version, &before_version) {
                return Err(UploadError::Uncertain);
            }

            let stale_rejected = match self
                .conditional_v2_metadata_name(&checked.item, &checked.stale_name, etag)
                .await
            {
                Err(UploadError::Conflict) => true,
                Ok(stale) => {
                    self.check_v2_probe_file(
                        &stale,
                        &checked.item,
                        &checked.parent,
                        &checked.stale_name,
                    )?;
                    false
                }
                Err(error) => return Err(error),
            };

            // Re-read the exact identity before restoring it. This supplies the
            // current ETag even if a successful PATCH response omitted fields,
            // and refuses to overwrite an unexpected concurrent change.
            let current = self.v2_file(&checked.item).await?;
            let current_name = if stale_rejected {
                checked.accepted_name.as_str()
            } else {
                checked.stale_name.as_str()
            };
            self.check_v2_probe_file(&current, &checked.item, &checked.parent, current_name)?;
            let current_etag = current
                .etag
                .as_deref()
                .filter(|value| valid_strong_etag(value))
                .ok_or(UploadError::Uncertain)?;
            let restored = self
                .conditional_v2_metadata_name(&checked.item, &checked.original_name, current_etag)
                .await?;
            self.check_v2_probe_file(
                &restored,
                &checked.item,
                &checked.parent,
                &checked.original_name,
            )?;
            let final_version = self.v2_file_version(&restored)?;
            if !decimal_version_after(&final_version, &updated_version) {
                return Err(UploadError::Uncertain);
            }
            Ok(V2MetadataPreconditionProbe::Tested {
                item: checked.item,
                before_version,
                updated_version,
                final_version,
                stale_rejected,
                original_name_restored: true,
            })
        })
        .await
    }

    pub fn prepare_v2_content_precondition_probe(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        name: &str,
        original: &[u8],
        accepted: &[u8],
    ) -> Result<V2ContentPreconditionPlan> {
        self.check_folder_destination(scope, parent, name)?;
        valid_id(item).map_err(UploadError::Provider)?;
        if original.len() <= 5 * 1024 * 1024
            || accepted.len() <= 5 * 1024 * 1024
            || original.len() > u32::MAX as usize
            || accepted.len() > u32::MAX as usize
        {
            return Err(UploadError::Invalid);
        }
        let original_sha256 = hex::encode(Sha256::digest(original));
        let accepted_sha256 = hex::encode(Sha256::digest(accepted));
        if original_sha256 == accepted_sha256 {
            return Err(UploadError::Invalid);
        }
        Ok(V2ContentPreconditionPlan {
            item: item.into(),
            parent: parent.into(),
            name: name.into(),
            original_size: original.len() as u64,
            original_sha256,
            accepted_size: accepted.len() as u64,
            accepted_sha256,
        })
    }

    /// Characterize both points at which Drive v2 can enforce an ETag for a
    /// resumable replacement. The probe first opens a session and changes the
    /// metadata before sending bytes: accepting that session's final range
    /// would make resumable replacement unsafe. It then performs one ordinary
    /// conditional replacement, verifies that a stale session cannot start,
    /// and conditionally restores the original bytes and name.
    pub async fn probe_v2_content_precondition(
        &self,
        scope: &Scope,
        plan: &V2ContentPreconditionPlan,
        original: Vec<u8>,
        accepted: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<V2ContentPreconditionProbe> {
        let checked = self.prepare_v2_content_precondition_probe(
            scope,
            &plan.item,
            &plan.parent,
            &plan.name,
            &original,
            &accepted,
        )?;
        if &checked != plan {
            return Err(UploadError::Invalid);
        }
        let item = checked.item.as_str();
        let parent = checked.parent.as_str();
        let original_name = checked.name.as_str();
        let race_name = format!("{original_name}.cirrove-v2-race");
        self.check_folder_destination(scope, parent, &race_name)?;
        let original_size = checked.original_size;
        let accepted_size = checked.accepted_size;
        let original_sha256 = checked.original_sha256.clone();
        self.upload_call(cancel, Duration::from_secs(15 * 60), async {
            let before = self.v2_file(item).await?;
            self.check_v2_content_file(&before, item, parent, original_name, original_size)?;
            let before_version = self.v2_file_version(&before)?;
            let before_etag = self.v2_etag(&before)?;

            // Open the upload first, then change the file. The final range must
            // still reject the now-stale precondition or a long upload could
            // overwrite a concurrent edit made after its session began.
            let race_session = self
                .begin_v2_conditional_resumable(item, accepted_size, before_etag)
                .await?;
            let raced = self
                .conditional_v2_metadata_name(item, &race_name, before_etag)
                .await?;
            self.check_v2_content_file(&raced, item, parent, &race_name, original_size)?;
            let race_version = self.v2_file_version(&raced)?;
            if !decimal_version_after(&race_version, &before_version) {
                return Err(UploadError::Uncertain);
            }
            let intervening_change_rejected_at_commit = match self
                .upload_v2_probe_session(race_session, accepted.clone())
                .await
            {
                Err(UploadError::Conflict | UploadError::SessionGone) => true,
                Ok(file) => {
                    self.check_v2_content_file(&file, item, parent, &race_name, accepted_size)?;
                    false
                }
                Err(error) => return Err(error),
            };

            let after_race = self.v2_file(item).await?;
            self.check_v2_probe_file(&after_race, item, parent, &race_name)?;
            let after_race_etag = self.v2_etag(&after_race)?;
            let restored_name = self
                .conditional_v2_metadata_name(item, original_name, after_race_etag)
                .await?;
            self.check_v2_probe_file(&restored_name, item, parent, original_name)?;
            let restored_name_etag = self.v2_etag(&restored_name)?.to_owned();

            let accepted_session = self
                .begin_v2_conditional_resumable(item, accepted_size, &restored_name_etag)
                .await?;
            let updated = self
                .upload_v2_probe_session(accepted_session, accepted)
                .await?;
            self.check_v2_content_file(&updated, item, parent, original_name, accepted_size)?;
            let updated_version = self.v2_file_version(&updated)?;
            let stale_session_rejected = match self
                .begin_v2_conditional_resumable(item, original_size, &restored_name_etag)
                .await
            {
                Err(UploadError::Conflict) => true,
                Ok(session) => match self
                    .upload_v2_probe_session(session, original.clone())
                    .await
                {
                    Err(UploadError::Conflict | UploadError::SessionGone) => true,
                    Ok(file) => {
                        self.check_v2_content_file(
                            &file,
                            item,
                            parent,
                            original_name,
                            original_size,
                        )?;
                        false
                    }
                    Err(error) => return Err(error),
                },
                Err(error) => return Err(error),
            };

            let current = self.v2_file(item).await?;
            self.check_v2_content_file(
                &current,
                item,
                parent,
                original_name,
                if stale_session_rejected {
                    accepted_size
                } else {
                    original_size
                },
            )?;
            let current_etag = self.v2_etag(&current)?;
            let restore_session = self
                .begin_v2_conditional_resumable(item, original_size, current_etag)
                .await?;
            let restored = self
                .upload_v2_probe_session(restore_session, original)
                .await?;
            self.check_v2_content_file(&restored, item, parent, original_name, original_size)?;
            let final_version = self.v2_file_version(&restored)?;
            let mut verified = None;
            for attempt in 0..5 {
                let final_node = self.file(item).await?.node(&scope.collection)?;
                match self.probe_sha256(scope, &final_node, cancel).await {
                    Ok(sha256) => {
                        verified = Some((final_node, sha256));
                        break;
                    }
                    Err(UploadError::Provider(ProviderError::VersionChanged)) if attempt < 4 => {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return Err(UploadError::Uncertain),
                            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            let (final_node, final_sha256) = verified.ok_or(UploadError::Uncertain)?;
            let original_content_restored =
                final_node.size == original_size && final_sha256 == original_sha256;
            Ok(V2ContentPreconditionProbe {
                item: item.into(),
                before_version,
                race_version,
                updated_version,
                final_version,
                stale_session_rejected,
                intervening_change_rejected_at_commit,
                original_name_restored: restored.title == original_name,
                original_content_restored,
            })
        })
        .await
    }

    /// Build the durable, non-secret description of one content-precondition
    /// probe. Payload bytes remain caller-owned and are checked against this
    /// plan before any request is sent.
    pub fn prepare_content_precondition_probe(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        name: &str,
        accepted: &[u8],
        stale: &[u8],
    ) -> Result<ContentPreconditionPlan> {
        self.check_folder_destination(scope, parent, name)?;
        valid_id(item).map_err(UploadError::Provider)?;
        if accepted.is_empty()
            || stale.is_empty()
            || accepted.len() > 5 * 1024 * 1024
            || stale.len() > 5 * 1024 * 1024
        {
            return Err(UploadError::Invalid);
        }
        let accepted_sha256 = hex::encode(Sha256::digest(accepted));
        let stale_sha256 = hex::encode(Sha256::digest(stale));
        if accepted_sha256 == stale_sha256 {
            return Err(UploadError::Invalid);
        }
        Ok(ContentPreconditionPlan {
            item: item.into(),
            parent: parent.into(),
            name: name.into(),
            accepted_size: accepted.len() as u64,
            accepted_sha256,
            stale_size: stale.len() as u64,
            stale_sha256,
        })
    }

    /// Apply one small conditional content update, then try a distinct update
    /// with the now-stale ETag and read the exact item back by ID and SHA-256.
    pub async fn probe_content_precondition(
        &self,
        scope: &Scope,
        plan: &ContentPreconditionPlan,
        accepted: Vec<u8>,
        stale: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<ContentPreconditionProbe> {
        let checked = self.prepare_content_precondition_probe(
            scope,
            &plan.item,
            &plan.parent,
            &plan.name,
            &accepted,
            &stale,
        )?;
        if checked != *plan {
            return Err(UploadError::Invalid);
        }
        self.upload_call(cancel, Duration::from_secs(125), async {
            let (before, etag) = self.file_with_strong_etag(&checked.item).await?;
            self.check_probe_file(&before, &checked.item, &checked.parent, &checked.name)?;
            let before_version = self.file_version(&before)?;
            let Some(etag) = etag else {
                return Ok(ContentPreconditionProbe::NoStrongEtag {
                    item: checked.item.clone(),
                    version: before_version,
                });
            };

            let updated = self
                .conditional_content(&checked.item, accepted, &etag)
                .await?;
            self.check_probe_content(
                &updated,
                &checked.item,
                &checked.parent,
                &checked.name,
                checked.accepted_size,
            )?;
            let updated_version = self.file_version(&updated)?;
            if !decimal_version_after(&updated_version, &before_version) {
                return Err(UploadError::Uncertain);
            }

            let stale_rejected = match self.conditional_content(&checked.item, stale, &etag).await {
                Err(UploadError::Conflict) => true,
                Ok(stale) => {
                    self.check_probe_content(
                        &stale,
                        &checked.item,
                        &checked.parent,
                        &checked.name,
                        checked.stale_size,
                    )?;
                    false
                }
                Err(error) => return Err(error),
            };
            let (expected_size, expected_sha256) = if stale_rejected {
                (checked.accepted_size, checked.accepted_sha256.as_str())
            } else {
                (checked.stale_size, checked.stale_sha256.as_str())
            };
            let final_file = self.file(&checked.item).await?;
            self.check_probe_content(
                &final_file,
                &checked.item,
                &checked.parent,
                &checked.name,
                expected_size,
            )?;
            let final_version = self.file_version(&final_file)?;
            if final_version != updated_version
                && !decimal_version_after(&final_version, &updated_version)
            {
                return Err(UploadError::Uncertain);
            }
            let final_node = final_file
                .node(&scope.collection)
                .map_err(|_| UploadError::Uncertain)?;
            let bytes = self
                .read_range(
                    scope,
                    &final_node,
                    0,
                    u32::try_from(expected_size).map_err(|_| UploadError::Invalid)?,
                    cancel,
                )
                .await?;
            let final_sha256 = hex::encode(Sha256::digest(&bytes));
            if bytes.len() as u64 != expected_size || final_sha256 != expected_sha256 {
                return Err(UploadError::Uncertain);
            }
            Ok(ContentPreconditionProbe::Tested {
                item: checked.item.clone(),
                before_version,
                updated_version,
                final_version,
                stale_rejected,
                final_size: expected_size,
                final_sha256,
            })
        })
        .await
    }

    /// Build the durable description of a large conditional replacement. Both
    /// payloads must exercise the resumable path; their bytes remain outside
    /// the persisted plan.
    pub fn prepare_resumable_precondition_probe(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        name: &str,
        accepted: &[u8],
        stale: &[u8],
    ) -> Result<ResumablePreconditionPlan> {
        self.check_folder_destination(scope, parent, name)?;
        valid_id(item).map_err(UploadError::Provider)?;
        if accepted.len() <= 5 * 1024 * 1024
            || stale.len() <= 5 * 1024 * 1024
            || accepted.len() > u32::MAX as usize
            || stale.len() > u32::MAX as usize
        {
            return Err(UploadError::Invalid);
        }
        let accepted_sha256 = hex::encode(Sha256::digest(accepted));
        let stale_sha256 = hex::encode(Sha256::digest(stale));
        if accepted_sha256 == stale_sha256 {
            return Err(UploadError::Invalid);
        }
        Ok(ResumablePreconditionPlan {
            item: item.into(),
            parent: parent.into(),
            name: name.into(),
            accepted_size: accepted.len() as u64,
            accepted_sha256,
            stale_size: stale.len() as u64,
            stale_sha256,
        })
    }

    /// Replace one isolated test file through a resumable session, then try a
    /// second session with the now-stale ETag. A server that defers the
    /// precondition check until the final byte range is handled as well.
    pub async fn probe_resumable_precondition(
        &self,
        scope: &Scope,
        plan: &ResumablePreconditionPlan,
        accepted: Vec<u8>,
        stale: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<ResumablePreconditionProbe> {
        let checked = self.prepare_resumable_precondition_probe(
            scope,
            &plan.item,
            &plan.parent,
            &plan.name,
            &accepted,
            &stale,
        )?;
        if checked != *plan {
            return Err(UploadError::Invalid);
        }
        self.upload_call(cancel, Duration::from_secs(15 * 60), async {
            let (before, etag) = self.file_with_strong_etag(&checked.item).await?;
            self.check_probe_file(&before, &checked.item, &checked.parent, &checked.name)?;
            let before_version = self.file_version(&before)?;
            let Some(etag) = etag else {
                return Ok(ResumablePreconditionProbe::NoStrongEtag {
                    item: checked.item.clone(),
                    version: before_version,
                });
            };

            let session = self
                .begin_conditional_resumable(&checked.item, checked.accepted_size, &etag)
                .await?;
            let updated = self.upload_probe_session(session, accepted).await?;
            self.check_probe_content(
                &updated,
                &checked.item,
                &checked.parent,
                &checked.name,
                checked.accepted_size,
            )?;
            let updated_version = self.file_version(&updated)?;
            if !decimal_version_after(&updated_version, &before_version) {
                return Err(UploadError::Uncertain);
            }

            let stale_rejected = match self
                .begin_conditional_resumable(&checked.item, checked.stale_size, &etag)
                .await
            {
                Err(UploadError::Conflict) => true,
                Ok(session) => match self.upload_probe_session(session, stale).await {
                    Err(UploadError::Conflict) => true,
                    Ok(stale) => {
                        self.check_probe_content(
                            &stale,
                            &checked.item,
                            &checked.parent,
                            &checked.name,
                            checked.stale_size,
                        )?;
                        false
                    }
                    Err(error) => return Err(error),
                },
                Err(error) => return Err(error),
            };
            let (expected_size, expected_sha256) = if stale_rejected {
                (checked.accepted_size, checked.accepted_sha256.as_str())
            } else {
                (checked.stale_size, checked.stale_sha256.as_str())
            };
            let final_file = self.file(&checked.item).await?;
            self.check_probe_content(
                &final_file,
                &checked.item,
                &checked.parent,
                &checked.name,
                expected_size,
            )?;
            let final_version = self.file_version(&final_file)?;
            if final_version != updated_version
                && !decimal_version_after(&final_version, &updated_version)
            {
                return Err(UploadError::Uncertain);
            }
            let final_node = final_file
                .node(&scope.collection)
                .map_err(|_| UploadError::Uncertain)?;
            let final_sha256 = self.probe_sha256(scope, &final_node, cancel).await?;
            if final_sha256 != expected_sha256 {
                return Err(UploadError::Uncertain);
            }
            Ok(ResumablePreconditionProbe::Tested {
                item: checked.item.clone(),
                before_version,
                updated_version,
                final_version,
                stale_rejected,
                final_size: expected_size,
                final_sha256,
            })
        })
        .await
    }

    /// Read one exact validation-owned namespace item together with Google's
    /// strong HTTP ETag. Ordinary Google nodes deliberately continue to expose
    /// no writable ETag.
    pub async fn validation_namespace_base(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        name: &str,
        kind: NodeKind,
        cancel: &CancellationToken,
    ) -> Result<Node> {
        self.check_folder_destination(scope, parent, name)?;
        valid_id(item).map_err(UploadError::Provider)?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            let (file, etag) = self.file_with_strong_etag(item).await?;
            if file.id != item
                || file.name != name
                || file.parents.as_slice() != [parent]
                || file.trashed
                || !self.accepts_file(&file)
            {
                return Err(UploadError::Uncertain);
            }
            let node = self.validation_mutation_node(file, etag)?;
            if node.kind != kind {
                return Err(UploadError::Uncertain);
            }
            Ok(node)
        })
        .await
    }

    /// Read the exact validation-owned regular file together with Google's
    /// strong HTTP ETag so the provider-neutral upload journal can exercise a
    /// replacement.
    pub async fn validation_replacement_base(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Node> {
        self.validation_namespace_base(scope, item, parent, name, NodeKind::File, cancel)
            .await
    }

    /// Read a validation-owned item through the same v3-version/v2-ETag bridge
    /// used by writable mounts. The raw provider name is retained here because
    /// the isolated validator records its own exact cloud names rather than the
    /// duplicate-safe mounted projection.
    pub async fn validation_versioned_namespace_base(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        name: &str,
        kind: NodeKind,
        cancel: &CancellationToken,
    ) -> Result<Node> {
        let node = self
            .validation_versioned_item(scope, item, parent, kind, cancel)
            .await?;
        if node.name != name {
            return Err(UploadError::Uncertain);
        }
        Ok(node)
    }

    /// Exact versioned validation read without assuming the current raw name.
    /// This is used only to recover a run-owned fixture after an interrupted
    /// conditional rename whose durable evidence names the expected temporary.
    pub async fn validation_versioned_item(
        &self,
        scope: &Scope,
        item: &str,
        parent: &str,
        kind: NodeKind,
        cancel: &CancellationToken,
    ) -> Result<Node> {
        self.check_scope(scope).map_err(UploadError::Provider)?;
        valid_id(item).map_err(|_| UploadError::Invalid)?;
        valid_id(parent).map_err(|_| UploadError::Invalid)?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            let file = self.v2_file(item).await?;
            let node = self.v2_mutation_node(&file).await?;
            if node.id != item || node.parent_id.as_deref() != Some(parent) || node.kind != kind {
                return Err(UploadError::Uncertain);
            }
            Ok(node)
        })
        .await
    }

    fn check_upload(&self, request: &UploadRequest) -> Result<()> {
        request.require_file_bytes()?;
        self.check_scope(&request.scope)
            .map_err(|_| UploadError::Invalid)?;
        match &request.intent {
            UploadIntent::Create { parent, .. } => {
                valid_id(parent).map_err(|_| UploadError::Invalid)
            }
            UploadIntent::Replace {
                item,
                expected_etag,
            } => {
                valid_id(item).map_err(|_| UploadError::Invalid)?;
                if item == "root"
                    || item == &self.collection
                    || files::is_generated_representation_id(item)
                    || (!valid_strong_etag(expected_etag)
                        && precondition_version(expected_etag).is_none())
                {
                    return Err(UploadError::Invalid);
                }
                Ok(())
            }
        }
    }

    fn prepared_checkpoint(&self, request: &UploadRequest, id: String) -> Result<SecretString> {
        valid_id(&id).map_err(|_| UploadError::Invalid)?;
        serde_json::to_string(&SavedUpload::Prepared {
            version: 1,
            request: request.clone(),
            id,
        })
        .map(SecretString::from)
        .map_err(|_| UploadError::Invalid)
    }

    fn session_checkpoint(
        &self,
        request: &UploadRequest,
        id: String,
        url: String,
        offset: u64,
    ) -> Result<UploadStep> {
        self.session_url(&url)?;
        if offset >= request.size {
            return Err(protocol("Google session offset exceeds snapshot"));
        }
        let remaining = request.size - offset;
        let length = remaining.min(u64::from(PART_SIZE)) as u32;
        if u64::from(length) < remaining && !u64::from(length).is_multiple_of(ALIGNMENT) {
            return Err(protocol("unaligned Google upload range"));
        }
        let saved = SavedUpload::Session {
            version: 1,
            request: request.clone(),
            id,
            url,
            offset,
            length,
        };
        let checkpoint = serde_json::to_string(&saved)
            .map(SecretString::from)
            .map_err(|_| UploadError::Invalid)?;
        Ok(UploadStep::Continue(UploadProgress {
            checkpoint,
            offset,
            length,
        }))
    }

    fn load_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
    ) -> Result<SavedUpload> {
        if checkpoint.expose_secret().len() > MAX_CHECKPOINT {
            return Err(UploadError::CheckpointInvalid);
        }
        let saved: SavedUpload = serde_json::from_str(checkpoint.expose_secret())
            .map_err(|_| UploadError::CheckpointInvalid)?;
        let version = match &saved {
            SavedUpload::Prepared { version, .. } | SavedUpload::Session { version, .. } => {
                *version
            }
        };
        if version != 1
            || saved.request() != request
            || valid_id(saved.id()).is_err()
            || matches!(&request.intent, UploadIntent::Replace { item, .. } if item != saved.id())
        {
            return Err(UploadError::CheckpointInvalid);
        }
        if let SavedUpload::Session {
            url,
            offset,
            length,
            ..
        } = &saved
        {
            self.session_url(url)
                .map_err(|_| UploadError::CheckpointInvalid)?;
            if *length == 0
                || *length > PART_SIZE
                || *offset >= request.size
                || u64::from(*length) > request.size - *offset
                || (*offset + u64::from(*length) < request.size
                    && !u64::from(*length).is_multiple_of(ALIGNMENT))
            {
                return Err(UploadError::CheckpointInvalid);
            }
        }
        Ok(saved)
    }

    fn upload_endpoint(&self) -> Url {
        let mut url = self.endpoint.clone();
        url.set_path("/upload/drive/v3/files");
        url.set_query(None);
        url.set_fragment(None);
        self.shared_drive_query(&mut url);
        url
    }

    fn session_url(&self, value: &str) -> Result<Url> {
        let url = Url::parse(value).map_err(|_| protocol("invalid Google upload session URL"))?;
        let endpoint = self.upload_endpoint();
        let v2 = url.path().starts_with("/upload/drive/v2/files/");
        if !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.origin() != endpoint.origin()
            || (!v2 && url.path() != endpoint.path())
        {
            return Err(protocol("unsafe Google upload session URL"));
        }
        Ok(url)
    }

    async fn upload_call<T>(
        &self,
        cancel: &CancellationToken,
        timeout: Duration,
        call: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let _permit = self.budget.acquire(Priority::Upload, cancel).await?;
        if let Some(until) = *self.cooldown.lock().await
            && until > Instant::now()
        {
            return Err(ProviderError::Throttled(until - Instant::now()).into());
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(UploadError::Uncertain),
            result = tokio::time::timeout(timeout, call) => {
                result.unwrap_or(Err(UploadError::Uncertain))
            }
        }
    }

    /// A sibling scan is scoped to the selected drive, but an empty result
    /// says nothing about a destination moved out of it by another client.
    async fn check_destination_parent(&self, parent: &str) -> Result<()> {
        let folder = self.file(parent).await?;
        if folder.id != parent || folder.trashed || folder.mime_type != FOLDER_MIME {
            return Err(UploadError::Conflict);
        }
        Ok(())
    }

    async fn authorized_json_upload(
        &self,
        method: Method,
        url: Url,
        value: &serde_json::Value,
        size: Option<u64>,
        etag: Option<&str>,
        destination: Option<&str>,
    ) -> Result<Response> {
        for attempt in 0..2 {
            let token = self.tokens.access_token().await?;
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .bearer_auth(token.expose_secret())
                .header("Accept-Encoding", "identity")
                .json(value);
            if let Some(size) = size {
                request = request
                    .header("X-Upload-Content-Type", "application/octet-stream")
                    .header("X-Upload-Content-Length", size);
            }
            if let Some(etag) = etag {
                request = request.header(reqwest::header::IF_MATCH, etag);
            }
            if let Some(parent) = destination {
                self.check_destination_parent(parent).await?;
            }
            let response = request.send().await.map_err(|_| UploadError::Uncertain)?;
            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                self.tokens.invalidate(&token).await;
                continue;
            }
            return self.upload_response(response, false).await;
        }
        Err(ProviderError::Authentication.into())
    }

    async fn file_with_strong_etag(&self, item: &str) -> Result<(File, Option<String>)> {
        let mut url = self.url(&["files", item])?;
        url.query_pairs_mut().append_pair("fields", files::FIELDS);
        let response = self.response(url, None).await?;
        let etag = strong_etag(&response);
        let bytes = body(response, MAX_UPLOAD_RESPONSE)
            .await
            .map_err(UploadError::Provider)?;
        let file = serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
        Ok((file, etag))
    }

    fn v2_file_url(&self, item: &str) -> Result<Url> {
        valid_id(item).map_err(UploadError::Provider)?;
        let mut url = self.endpoint.clone();
        url.set_path("/drive/v2/files");
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| protocol("invalid Google v2 endpoint"))?
            .push(item);
        url.query_pairs_mut().append_pair("fields", V2_FIELDS);
        self.shared_drive_query(&mut url);
        Ok(url)
    }

    async fn v2_file(&self, item: &str) -> Result<V2File> {
        let response = self
            .response(self.v2_file_url(item)?, None)
            .await
            .map_err(UploadError::Provider)?;
        let bytes = body(response, MAX_UPLOAD_RESPONSE)
            .await
            .map_err(UploadError::Provider)?;
        let file: V2File = serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
        if file.id != item
            || if self.shared_drive {
                file.team_drive_id.as_deref() != Some(self.collection.as_str())
            } else {
                file.team_drive_id.is_some()
            }
        {
            return Err(UploadError::Uncertain);
        }
        Ok(file)
    }

    async fn conditional_v2_metadata_name(
        &self,
        item: &str,
        name: &str,
        etag: &str,
    ) -> Result<V2File> {
        if !valid_strong_etag(etag) {
            return Err(UploadError::Invalid);
        }
        let response = self
            .authorized_json_upload(
                Method::PATCH,
                self.v2_file_url(item)?,
                &json!({"title": name}),
                None,
                Some(etag),
                None,
            )
            .await?;
        let bytes = body(response, MAX_UPLOAD_RESPONSE)
            .await
            .map_err(UploadError::Provider)?;
        serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)
    }

    fn v2_etag<'a>(&self, file: &'a V2File) -> Result<&'a str> {
        file.etag
            .as_deref()
            .filter(|value| valid_strong_etag(value))
            .ok_or_else(|| protocol("missing strong Google v2 ETag"))
    }

    fn v2_upload_url(&self, item: &str) -> Result<Url> {
        valid_id(item).map_err(UploadError::Provider)?;
        let mut url = self.endpoint.clone();
        url.set_path("/upload/drive/v2/files");
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| protocol("invalid Google v2 upload endpoint"))?
            .push(item);
        url.query_pairs_mut()
            .append_pair("uploadType", "resumable")
            .append_pair("fields", V2_FIELDS);
        self.shared_drive_query(&mut url);
        Ok(url)
    }

    async fn replace_v2_empty(
        &self,
        request: &UploadRequest,
        item: &str,
        etag: &str,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let mut url = self.v2_upload_url(item)?;
        url.query_pairs_mut()
            .clear()
            .append_pair("uploadType", "media")
            .append_pair("fields", V2_FIELDS);
        self.shared_drive_query(&mut url);
        for attempt in 0..2 {
            let token = self.tokens.access_token().await?;
            let response = self
                .client
                .put(url.clone())
                .bearer_auth(token.expose_secret())
                .header("Accept-Encoding", "identity")
                .header(reqwest::header::IF_MATCH, etag)
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .header(reqwest::header::CONTENT_LENGTH, 0)
                .body(Vec::new())
                .send()
                .await
                .map_err(|_| UploadError::Uncertain)?;
            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                self.tokens.invalidate(&token).await;
                continue;
            }
            let response = self.upload_response(response, false).await?;
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            let file: V2File =
                serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            let node = self.v2_replacement_node(request, item, file).await?;
            return Ok(UploadStep::Complete(
                self.settle_written_node(node, Some(request), cancel)
                    .await?,
            ));
        }
        Err(ProviderError::Authentication.into())
    }

    fn v2_session_url(&self, value: &str) -> Result<Url> {
        let url =
            Url::parse(value).map_err(|_| protocol("invalid Google v2 upload session URL"))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.origin() != self.endpoint.origin()
            || !url.path().starts_with("/upload/drive/v2/files/")
        {
            return Err(protocol("unsafe Google v2 upload session URL"));
        }
        Ok(url)
    }

    async fn begin_v2_conditional_resumable(
        &self,
        item: &str,
        size: u64,
        etag: &str,
    ) -> Result<Url> {
        if size == 0 || !valid_strong_etag(etag) {
            return Err(UploadError::Invalid);
        }
        let response = self
            .authorized_json_upload(
                Method::PUT,
                self.v2_upload_url(item)?,
                &json!({}),
                Some(size),
                Some(etag),
                None,
            )
            .await?;
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| protocol("Google v2 upload session has no location"))?;
        self.v2_session_url(location)
    }

    async fn upload_v2_probe_session(&self, url: Url, bytes: Vec<u8>) -> Result<V2File> {
        let size = bytes.len() as u64;
        let mut offset = 0;
        while offset < size {
            let end = (offset + u64::from(PART_SIZE)).min(size);
            let response = self
                .client
                .put(url.clone())
                .header("Accept-Encoding", "identity")
                .header(reqwest::header::CONTENT_LENGTH, end - offset)
                .header(
                    reqwest::header::CONTENT_RANGE,
                    format!("bytes {offset}-{}/{size}", end - 1),
                )
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .body(bytes[offset as usize..end as usize].to_vec())
                .send()
                .await
                .map_err(|_| UploadError::Uncertain)?;
            if response.status() == StatusCode::PRECONDITION_FAILED {
                return Err(UploadError::Conflict);
            }
            if response.status() == StatusCode::PERMANENT_REDIRECT {
                if end == size || Self::received_offset(&response, size)? != end {
                    return Err(UploadError::Uncertain);
                }
                offset = end;
                continue;
            }
            let response = self.upload_response(response, false).await?;
            if end != size {
                return Err(UploadError::Uncertain);
            }
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            return serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain);
        }
        Err(UploadError::Invalid)
    }

    fn check_v2_probe_file(
        &self,
        file: &V2File,
        item: &str,
        parent: &str,
        name: &str,
    ) -> Result<()> {
        if file.id != item
            || file.title != name
            || file.labels.trashed
            || file.parents.len() != 1
            || file.parents[0].id != parent
        {
            return Err(UploadError::Uncertain);
        }
        self.v2_file_version(file)?;
        Ok(())
    }

    fn check_v2_content_file(
        &self,
        file: &V2File,
        item: &str,
        parent: &str,
        name: &str,
        size: u64,
    ) -> Result<()> {
        self.check_v2_probe_file(file, item, parent, name)?;
        if file
            .mime_type
            .as_deref()
            .is_none_or(|mime| mime.starts_with("application/vnd.google-apps."))
            || file
                .file_size
                .as_deref()
                .and_then(|value| value.parse().ok())
                != Some(size)
        {
            return Err(UploadError::Uncertain);
        }
        Ok(())
    }

    fn v2_file_version(&self, file: &V2File) -> Result<String> {
        let version = file.version.as_str();
        if version.is_empty() || !version.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(UploadError::Uncertain);
        }
        Ok(version.into())
    }

    async fn conditional_metadata_name(&self, item: &str, name: &str, etag: &str) -> Result<File> {
        let mut url = self.url(&["files", item])?;
        url.query_pairs_mut().append_pair("fields", files::FIELDS);
        for attempt in 0..2 {
            let token = self.tokens.access_token().await?;
            let response = self
                .client
                .patch(url.clone())
                .bearer_auth(token.expose_secret())
                .header("Accept-Encoding", "identity")
                .header(reqwest::header::IF_MATCH, etag)
                .json(&json!({"name": name}))
                .send()
                .await
                .map_err(|_| UploadError::Uncertain)?;
            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                self.tokens.invalidate(&token).await;
                continue;
            }
            let response = self.upload_response(response, false).await?;
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            return serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain);
        }
        Err(ProviderError::Authentication.into())
    }

    async fn conditional_content(&self, item: &str, bytes: Vec<u8>, etag: &str) -> Result<File> {
        let mut url = self.upload_endpoint();
        url.path_segments_mut()
            .map_err(|_| protocol("invalid Google upload endpoint"))?
            .push(item);
        url.query_pairs_mut()
            .append_pair("uploadType", "media")
            .append_pair("fields", files::FIELDS);
        for attempt in 0..2 {
            let token = self.tokens.access_token().await?;
            let response = self
                .client
                .patch(url.clone())
                .bearer_auth(token.expose_secret())
                .header("Accept-Encoding", "identity")
                .header(reqwest::header::IF_MATCH, etag)
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .body(bytes.clone())
                .send()
                .await
                .map_err(|_| UploadError::Uncertain)?;
            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                self.tokens.invalidate(&token).await;
                continue;
            }
            let response = self.upload_response(response, false).await?;
            let body = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            return serde_json::from_slice(&body).map_err(|_| UploadError::Uncertain);
        }
        Err(ProviderError::Authentication.into())
    }

    async fn begin_conditional_resumable(&self, item: &str, size: u64, etag: &str) -> Result<Url> {
        let mut url = self.upload_endpoint();
        url.path_segments_mut()
            .map_err(|_| protocol("invalid Google upload endpoint"))?
            .push(item);
        url.query_pairs_mut()
            .append_pair("uploadType", "resumable")
            .append_pair("fields", files::FIELDS);
        for attempt in 0..2 {
            let token = self.tokens.access_token().await?;
            let response = self
                .client
                .patch(url.clone())
                .bearer_auth(token.expose_secret())
                .header("Accept-Encoding", "identity")
                .header(reqwest::header::IF_MATCH, etag)
                .header("X-Upload-Content-Type", "application/octet-stream")
                .header("X-Upload-Content-Length", size)
                .json(&json!({}))
                .send()
                .await
                .map_err(|_| UploadError::Uncertain)?;
            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                self.tokens.invalidate(&token).await;
                continue;
            }
            let response = self.upload_response(response, false).await?;
            if response.status() != StatusCode::OK {
                return Err(UploadError::Uncertain);
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| protocol("Google upload session has no location"))?;
            return self.session_url(location);
        }
        Err(ProviderError::Authentication.into())
    }

    async fn upload_probe_session(&self, url: Url, bytes: Vec<u8>) -> Result<File> {
        let size = bytes.len() as u64;
        let mut offset = 0;
        while offset < size {
            let end = (offset + u64::from(PART_SIZE)).min(size);
            let range = format!("bytes {offset}-{}/{size}", end - 1);
            let response = self
                .client
                .put(url.clone())
                .header("Accept-Encoding", "identity")
                .header("Content-Length", end - offset)
                .header("Content-Range", range)
                .body(bytes[offset as usize..end as usize].to_vec())
                .send()
                .await
                .map_err(|_| UploadError::Uncertain)?;
            if response.status() == StatusCode::PERMANENT_REDIRECT {
                if end == size || Self::received_offset(&response, size)? != end {
                    return Err(UploadError::Uncertain);
                }
                offset = end;
                continue;
            }
            let response = self.upload_response(response, false).await?;
            if end != size {
                return Err(UploadError::Uncertain);
            }
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            return serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain);
        }
        Err(UploadError::Invalid)
    }

    async fn probe_sha256(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let mut digest = Sha256::new();
        let mut offset = 0;
        while offset < node.size {
            let length = (node.size - offset).min(4 * 1024 * 1024) as u32;
            let bytes = self.read_range(scope, node, offset, length, cancel).await?;
            if bytes.len() != length as usize {
                return Err(UploadError::Uncertain);
            }
            digest.update(&bytes);
            offset += bytes.len() as u64;
        }
        Ok(hex::encode(digest.finalize()))
    }

    fn check_probe_file(&self, file: &File, item: &str, parent: &str, name: &str) -> Result<()> {
        if file.id != item
            || file.name != name
            || file.parents.as_slice() != [parent]
            || file.mime_type == FOLDER_MIME
            || file.trashed
            || !self.accepts_file(file)
        {
            return Err(UploadError::Uncertain);
        }
        self.file_version(file).map(|_| ())
    }

    fn check_probe_content(
        &self,
        file: &File,
        item: &str,
        parent: &str,
        name: &str,
        size: u64,
    ) -> Result<()> {
        self.check_probe_file(file, item, parent, name)?;
        if file.mime_type != "application/octet-stream"
            || file
                .size
                .as_deref()
                .and_then(|value| value.parse::<u64>().ok())
                != Some(size)
        {
            return Err(UploadError::Uncertain);
        }
        Ok(())
    }

    fn replacement_node(
        &self,
        request: &UploadRequest,
        id: &str,
        file: File,
        etag: Option<String>,
    ) -> Result<Node> {
        let UploadIntent::Replace { item, .. } = &request.intent else {
            return Err(UploadError::Invalid);
        };
        if item != id
            || file.id != id
            || file.mime_type != "application/octet-stream"
            || file.parents.len() != 1
            || file.trashed
            || !self.accepts_file(&file)
        {
            return Err(UploadError::Uncertain);
        }
        let mut node = file
            .node(&request.scope.collection)
            .map_err(|_| UploadError::Uncertain)?;
        // Settlement compares raw Drive names. The mounted projection adds
        // an ID suffix that is absent from subsequent metadata reads.
        node.name = file.name;
        node.etag = Some(etag.ok_or_else(|| protocol("missing strong Google ETag"))?);
        if node.kind != NodeKind::File || node.target.is_some() || node.content_revision().is_none()
        {
            return Err(UploadError::Uncertain);
        }
        Ok(node)
    }

    async fn v2_replacement_node(
        &self,
        request: &UploadRequest,
        id: &str,
        file: V2File,
    ) -> Result<Node> {
        let UploadIntent::Replace { item, .. } = &request.intent else {
            return Err(UploadError::Invalid);
        };
        if item != id
            || file.id != id
            || file.labels.trashed
            || file.parents.len() != 1
            || file
                .mime_type
                .as_deref()
                .is_none_or(|mime| mime.starts_with("application/vnd.google-apps."))
            || file.file_size.as_deref().and_then(|size| size.parse().ok()) != Some(request.size)
        {
            return Err(UploadError::Uncertain);
        }
        let current = self.v3_file_for_v2(&file).await?;
        Self::check_upload_checksum(&current, request)?;
        let raw_name = current.name.clone();
        let mut node = current
            .node(&request.scope.collection)
            .map_err(|_| UploadError::Uncertain)?;
        node.name = raw_name;
        node.etag = Some(version_precondition(&file.version));
        if node.kind != NodeKind::File
            || node.target.is_some()
            || node.content_revision().is_none()
            || node.size != request.size
        {
            return Err(UploadError::Uncertain);
        }
        Ok(node)
    }

    fn file_version(&self, file: &File) -> Result<String> {
        file.version
            .as_deref()
            .filter(|version| {
                !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit())
            })
            .map(str::to_owned)
            .ok_or_else(|| protocol("missing Google file version"))
    }

    async fn upload_response(&self, response: Response, session: bool) -> Result<Response> {
        let status = response.status();
        if matches!(status, StatusCode::OK | StatusCode::CREATED)
            || (session && status == StatusCode::PERMANENT_REDIRECT)
        {
            return Ok(response);
        }
        match status {
            status
                if session
                    && status.is_client_error()
                    && !matches!(
                        status,
                        StatusCode::TOO_MANY_REQUESTS | StatusCode::FORBIDDEN
                    ) =>
            {
                Err(UploadError::SessionGone)
            }
            StatusCode::UNAUTHORIZED => Err(ProviderError::Authentication.into()),
            StatusCode::NOT_FOUND => Err(ProviderError::NotFound.into()),
            StatusCode::PRECONDITION_FAILED => Err(UploadError::Conflict),
            StatusCode::CONFLICT => Err(UploadError::Uncertain),
            StatusCode::BAD_REQUEST => Err(UploadError::Invalid),
            StatusCode::FORBIDDEN => {
                let bytes = body(response, 64 * 1024)
                    .await
                    .map_err(UploadError::Provider)?;
                #[derive(Deserialize)]
                struct Reason {
                    reason: String,
                }
                #[derive(Deserialize)]
                struct Detail {
                    #[serde(default)]
                    errors: Vec<Reason>,
                }
                #[derive(Deserialize)]
                struct ErrorBody {
                    error: Detail,
                }
                let reasons = serde_json::from_slice::<ErrorBody>(&bytes)
                    .map(|body| body.error.errors)
                    .unwrap_or_default();
                if reasons.iter().any(|e| e.reason == "storageQuotaExceeded") {
                    return Err(UploadError::Quota);
                }
                if reasons.iter().any(|e| {
                    matches!(
                        e.reason.as_str(),
                        "rateLimitExceeded"
                            | "userRateLimitExceeded"
                            | "sharingRateLimitExceeded"
                            | "quotaExceeded"
                    )
                }) {
                    return self
                        .throttle(Duration::from_secs(60))
                        .await
                        .map_err(Into::into);
                }
                if session {
                    Err(UploadError::SessionGone)
                } else {
                    Err(ProviderError::Permission.into())
                }
            }
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                let delay = response
                    .headers()
                    .get("retry-after")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .map(Duration::from_secs)
                    .unwrap_or(Duration::from_secs(30))
                    .clamp(Duration::from_secs(1), Duration::from_secs(86400));
                self.throttle(delay).await.map_err(Into::into)
            }
            status if status.is_server_error() => Err(UploadError::Uncertain),
            _ => Err(UploadError::UnexpectedStatus(status.as_u16())),
        }
    }

    async fn generated_id(&self) -> Result<String> {
        let mut url = self.url(&["files", "generateIds"])?;
        url.query_pairs_mut()
            .extend_pairs([("count", "1"), ("space", "drive"), ("type", "files")]);
        let generated: GeneratedIds = self.json(url).await?;
        if generated.kind != "drive#generatedIds"
            || generated.space != "drive"
            || generated.ids.len() != 1
        {
            return Err(protocol("invalid Google generated IDs response"));
        }
        let id = generated
            .ids
            .into_iter()
            .next()
            .ok_or_else(|| protocol("invalid Google generated IDs response"))?;
        valid_id(&id).map_err(UploadError::Provider)?;
        Ok(id)
    }

    fn create_metadata(request: &UploadRequest, id: &str) -> serde_json::Value {
        let UploadIntent::Create { parent, name } = &request.intent else {
            unreachable!("checked before metadata construction")
        };
        json!({
            "id": id,
            "name": name,
            "parents": [parent],
            "mimeType": "application/octet-stream"
        })
    }

    async fn begin_session(&self, request: &UploadRequest, id: &str) -> Result<UploadStep> {
        if let UploadIntent::Replace {
            item,
            expected_etag,
        } = &request.intent
            && let Some(expected_version) = precondition_version(expected_etag)
        {
            if item != id || request.size == 0 {
                return Err(UploadError::Invalid);
            }
            let current = self.v2_file(id).await?;
            if !current.is_binary() || self.v2_file_version(&current)? != expected_version {
                return Err(UploadError::Conflict);
            }
            let etag = self.v2_etag(&current)?;
            let session = self
                .begin_v2_conditional_resumable(id, request.size, etag)
                .await?;
            return self.session_checkpoint(request, id.to_owned(), session.to_string(), 0);
        }
        let mut url = self.upload_endpoint();
        let (method, metadata, etag, destination) = match &request.intent {
            UploadIntent::Create { parent, .. } => (
                Method::POST,
                Self::create_metadata(request, id),
                None,
                Some(parent.as_str()),
            ),
            UploadIntent::Replace {
                item,
                expected_etag,
            } => {
                if item != id {
                    return Err(UploadError::Invalid);
                }
                url.path_segments_mut()
                    .map_err(|_| protocol("invalid Google upload endpoint"))?
                    .push(item);
                (Method::PATCH, json!({}), Some(expected_etag.as_str()), None)
            }
        };
        url.query_pairs_mut()
            .append_pair("uploadType", "resumable")
            .append_pair("fields", files::FIELDS);
        let response = self
            .authorized_json_upload(
                method,
                url,
                &metadata,
                Some(request.size),
                etag,
                destination,
            )
            .await?;
        if response.status() != StatusCode::OK {
            return Err(UploadError::Uncertain);
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| protocol("Google upload session has no location"))?;
        self.session_checkpoint(request, id.to_owned(), location.to_owned(), 0)
    }

    async fn create_empty(
        &self,
        request: &UploadRequest,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let UploadIntent::Create { parent, .. } = &request.intent else {
            return Err(UploadError::Invalid);
        };
        let mut url = self.url(&["files"])?;
        url.query_pairs_mut().append_pair("fields", files::FIELDS);
        let response = self
            .authorized_json_upload(
                Method::POST,
                url,
                &Self::create_metadata(request, id),
                None,
                None,
                Some(parent),
            )
            .await?;
        Ok(UploadStep::Complete(
            self.receipt(request, id, response, cancel).await?,
        ))
    }

    async fn receipt(
        &self,
        request: &UploadRequest,
        id: &str,
        response: Response,
        cancel: &CancellationToken,
    ) -> Result<Node> {
        if matches!(
            &request.intent,
            UploadIntent::Replace { expected_etag, .. }
                if precondition_version(expected_etag).is_some()
        ) {
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            let file: V2File =
                serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            let node = self.v2_replacement_node(request, id, file).await?;
            return self.settle_written_node(node, Some(request), cancel).await;
        }
        let etag = strong_etag(&response);
        let bytes = body(response, MAX_UPLOAD_RESPONSE)
            .await
            .map_err(|_| UploadError::Uncertain)?;
        let file: File = serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
        Self::check_upload_checksum(&file, request)?;
        let node = match &request.intent {
            UploadIntent::Create { .. } => self.receipt_from_file(request, id, file)?,
            UploadIntent::Replace { .. } => self.replacement_node(request, id, file, etag)?,
        };
        if node.size != request.size {
            return Err(UploadError::Uncertain);
        }
        self.settle_written_node(node, Some(request), cancel).await
    }

    fn receipt_from_file(&self, request: &UploadRequest, id: &str, file: File) -> Result<Node> {
        if file.id != id || !self.accepts_file(&file)
            // Drive can sniff a more specific MIME type from uploaded bytes even
            // when the resumable session declares application/octet-stream. A
            // native Google type would mean conversion; an ordinary file MIME
            // does not change the exact identity, size or downloadable bytes.
            || file.mime_type.starts_with("application/vnd.google-apps.")
            || file
                .size
                .as_deref()
                .and_then(|size| size.parse::<u64>().ok())
                != Some(request.size)
        {
            return Err(UploadError::Uncertain);
        }
        let mut node = file
            .node(&request.scope.collection)
            .map_err(|_| UploadError::Uncertain)?;
        match &request.intent {
            UploadIntent::Create { parent, name } => {
                if &file.name != name
                    || file.parents.len() != 1
                    || file.parents.first() != Some(parent)
                {
                    return Err(UploadError::Uncertain);
                }
                // The upload journal confirms the requested provider name. The
                // read-only projection adds an ID suffix at the namespace edge.
                node.name = name.clone();
            }
            UploadIntent::Replace { item, .. } if item == id => {}
            UploadIntent::Replace { .. } => return Err(UploadError::Invalid),
        }
        if let Some(version) = file.version.as_deref() {
            node.etag = Some(version_precondition(version));
        }
        if node.kind != NodeKind::File || node.content_revision().is_none() {
            return Err(UploadError::Uncertain);
        }
        Ok(node)
    }

    fn received_offset(response: &Response, size: u64) -> Result<u64> {
        let Some(range) = response
            .headers()
            .get("range")
            .and_then(|value| value.to_str().ok())
        else {
            return Ok(0);
        };
        let end = range
            .strip_prefix("bytes=0-")
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| protocol("invalid Google upload status range"))?;
        let offset = end
            .checked_add(1)
            .ok_or_else(|| protocol("invalid Google upload status range"))?;
        if offset >= size {
            return Err(protocol("invalid Google upload status offset"));
        }
        Ok(offset)
    }

    async fn session_request(
        &self,
        method: Method,
        url: Url,
        range: String,
        bytes: Vec<u8>,
        conditional: bool,
    ) -> Result<Response> {
        let has_content = !bytes.is_empty();
        let mut request = self
            .client
            .request(method, url)
            .header("Accept-Encoding", "identity")
            .header("Content-Length", bytes.len())
            .header("Content-Range", range)
            .body(bytes);
        if has_content {
            request = request.header(reqwest::header::CONTENT_TYPE, "application/octet-stream");
        }
        let response = request.send().await.map_err(|_| UploadError::Uncertain)?;
        if conditional && response.status() == StatusCode::PRECONDITION_FAILED {
            return Err(UploadError::Conflict);
        }
        self.upload_response(response, true).await
    }

    async fn inspect_prepared(
        &self,
        request: &UploadRequest,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        match &request.intent {
            UploadIntent::Create { .. } => match self.file(id).await {
                Ok(file) => {
                    // A generated ID can outlive a lost create response and
                    // a later edit. Only the sealed bytes prove completion.
                    Self::check_upload_checksum(&file, request)?;
                    let node = self
                        .receipt_from_file(request, id, file)
                        .map_err(|_| UploadError::Conflict)?;
                    if self.probe_sha256(&request.scope, &node, cancel).await? != request.sha256 {
                        return Err(UploadError::Conflict);
                    }
                    Ok(UploadStep::Complete(
                        self.settle_written_node(node, Some(request), cancel)
                            .await?,
                    ))
                }
                Err(ProviderError::NotFound) if request.size == 0 => {
                    self.create_empty(request, id, cancel).await
                }
                Err(ProviderError::NotFound) => self.begin_session(request, id).await,
                Err(error) => Err(error.into()),
            },
            UploadIntent::Replace { expected_etag, .. } => {
                if let Some(expected_version) = precondition_version(expected_etag) {
                    let current = self.v2_file(id).await?;
                    let version = self.v2_file_version(&current)?;
                    if !current.is_binary() {
                        return Err(UploadError::Conflict);
                    }
                    let file = self.file(id).await.map_err(UploadError::Provider)?;
                    if file.mime_type.starts_with("application/vnd.google-apps.") {
                        return Err(UploadError::Conflict);
                    }
                    let parents: Vec<_> = current
                        .parents
                        .iter()
                        .map(|parent| parent.id.clone())
                        .collect();
                    if file.id != current.id
                        || file.name != current.title
                        || file.parents != parents
                        || file.version.as_deref() != Some(version.as_str())
                    {
                        return Err(UploadError::Uncertain);
                    }
                    let raw_name = file.name.clone();
                    let mut node = file
                        .node(&request.scope.collection)
                        .map_err(|_| UploadError::Uncertain)?;
                    node.name = raw_name;
                    node.etag = Some(version_precondition(&version));
                    if version == expected_version {
                        if request.size == 0 {
                            let etag = self.v2_etag(&current)?;
                            return self.replace_v2_empty(request, id, etag, cancel).await;
                        }
                        return self.begin_session(request, id).await;
                    }
                    if node.size == request.size
                        && self.probe_sha256(&request.scope, &node, cancel).await? == request.sha256
                    {
                        return Ok(UploadStep::Complete(
                            self.settle_written_node(node, Some(request), cancel)
                                .await?,
                        ));
                    }
                    return Err(UploadError::Conflict);
                }
                let (file, etag) = self.file_with_strong_etag(id).await?;
                let node = self.replacement_node(request, id, file, etag)?;
                if node.etag.as_deref() == Some(expected_etag) {
                    return self.begin_session(request, id).await;
                }
                if node.size == request.size
                    && self.probe_sha256(&request.scope, &node, cancel).await? == request.sha256
                {
                    Ok(UploadStep::Complete(
                        self.settle_written_node(node, Some(request), cancel)
                            .await?,
                    ))
                } else {
                    Err(UploadError::Conflict)
                }
            }
        }
    }

    fn validation_mutation_node(&self, file: File, etag: Option<String>) -> Result<Node> {
        if !matches!(
            file.mime_type.as_str(),
            "application/octet-stream" | FOLDER_MIME
        ) || file.parents.len() != 1
            || file.trashed
            || !self.accepts_file(&file)
        {
            return Err(UploadError::Uncertain);
        }
        let raw_name = file.name.clone();
        let mut node = file
            .node(&self.collection)
            .map_err(|_| UploadError::Uncertain)?;
        node.name = raw_name;
        node.etag = Some(etag.ok_or_else(|| protocol("missing strong Google ETag"))?);
        if node.target.is_some()
            || !matches!(node.kind, NodeKind::File | NodeKind::Folder)
            || (node.kind == NodeKind::File && node.content_revision().is_none())
        {
            return Err(UploadError::Uncertain);
        }
        Ok(node)
    }

    async fn v2_mutation_node(&self, file: &V2File) -> Result<Node> {
        if file.labels.trashed
            || file.parents.len() != 1
            || file.mime_type.as_deref().is_none_or(|mime| {
                mime != FOLDER_MIME && mime.starts_with("application/vnd.google-apps.")
            })
        {
            return Err(UploadError::Uncertain);
        }
        let current = self.v3_file_for_v2(file).await?;
        if current.mime_type != file.mime_type.as_deref().unwrap_or_default() {
            return Err(UploadError::Uncertain);
        }
        let raw_name = current.name.clone();
        let mut node = current
            .node(&self.collection)
            .map_err(|_| UploadError::Uncertain)?;
        node.name = raw_name;
        node.etag = Some(version_precondition(&file.version));
        if node.target.is_some()
            || !matches!(node.kind, NodeKind::File | NodeKind::Folder)
            || (node.kind == NodeKind::File && node.content_revision().is_none())
        {
            return Err(UploadError::Uncertain);
        }
        Ok(node)
    }

    async fn v3_file_for_v2(&self, file: &V2File) -> Result<File> {
        let parents: Vec<_> = file
            .parents
            .iter()
            .map(|parent| parent.id.as_str())
            .collect();
        for attempt in 0..5 {
            let current = self.file(&file.id).await.map_err(UploadError::Provider)?;
            if current.id == file.id
                && current.name == file.title
                && current
                    .parents
                    .iter()
                    .map(String::as_str)
                    .eq(parents.iter().copied())
                && current.version.as_deref() == Some(file.version.as_str())
                && !current.trashed
                && self.accepts_file(&current)
            {
                return Ok(current);
            }
            if attempt < 4 {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
        Err(UploadError::Uncertain)
    }

    async fn v2_relocate(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt> {
        let MutationIntent::Relocate {
            before,
            parent,
            name,
        } = &request.intent
        else {
            return Err(UploadError::Invalid);
        };
        self.upload_call(cancel, Duration::from_secs(125), async {
            let current_file = self.v2_file(&before.id).await?;
            let current = self.v2_mutation_node(&current_file).await?;
            if current.etag != before.etag
                || !mounted_name_matches(&current, before)
                || current.parent_id != before.parent_id
                || current.kind != before.kind
            {
                return Err(UploadError::Conflict);
            }
            let (remote_name, preserved_projection) =
                relocation_target_name(&current, before, name);
            self.validation_destination_free(parent, remote_name, &before.id)
                .await?;
            let mut url = self.v2_file_url(&before.id)?;
            if current.parent_id.as_deref() != Some(parent) {
                url.query_pairs_mut()
                    .append_pair("addParents", parent)
                    .append_pair(
                        "removeParents",
                        current.parent_id.as_deref().ok_or(UploadError::Invalid)?,
                    );
            }
            let response = self
                .authorized_json_upload(
                    Method::PATCH,
                    url,
                    &json!({"title": remote_name}),
                    None,
                    Some(self.v2_etag(&current_file)?),
                    Some(parent),
                )
                .await?;
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            let file: V2File =
                serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            let receipt_node = present_relocated_node(
                self.v2_mutation_node(&file).await?,
                remote_name,
                preserved_projection,
            );
            let receipt = MutationReceipt::Upsert(receipt_node);
            if request.accepts(&receipt) {
                Ok(receipt)
            } else {
                Err(UploadError::Uncertain)
            }
        })
        .await
    }

    // Use the unfiltered provider listing. A child hidden from the mounted
    // projection (including an unreadable shortcut) still makes a folder nonempty.
    async fn require_empty_folder(&self, id: &str) -> Result<()> {
        let mut token = None;
        loop {
            let page = self.list_files(Some(id), token.as_deref()).await?;
            if page.files.iter().any(|file| !file.trashed) {
                return Err(UploadError::Conflict);
            }
            let Some(next) = page.next_page_token else {
                return Ok(());
            };
            token = Some(next);
        }
    }

    async fn trash_patch(
        &self,
        url: Url,
        payload: serde_json::Value,
        etag: &str,
        dispatch: &mut CreateDispatch,
    ) -> Result<Response> {
        if *dispatch != CreateDispatch::Checking {
            return self
                .authorized_json_upload(Method::PATCH, url, &payload, None, Some(etag), None)
                .await;
        }
        let token = self.tokens.access_token().await?;
        let request = self
            .client
            .patch(url)
            .bearer_auth(token.expose_secret())
            .header("Accept-Encoding", "identity")
            .header(reqwest::header::IF_MATCH, etag)
            .json(&payload);
        // Any retry must go through the full empty-folder check again.
        *dispatch = CreateDispatch::Unknown;
        let response = request.send().await.map_err(|_| UploadError::Uncertain)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.tokens.invalidate(&token).await;
        }
        self.upload_response(response, false).await
    }

    async fn v2_remove(
        &self,
        before: &Node,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        self.upload_call(cancel, Duration::from_secs(125), async {
            if before.kind == NodeKind::Folder {
                self.require_empty_folder(&before.id).await?;
            }
            let current_file = self.v2_file(&before.id).await?;
            if before.kind == NodeKind::Folder
                && (current_file.mime_type.as_deref() != Some(FOLDER_MIME)
                    || current_file.labels.trashed
                    || before.etag.as_deref().and_then(precondition_version)
                        != Some(current_file.version.as_str()))
            {
                return Err(UploadError::Conflict);
            }
            let current = self.v2_mutation_node(&current_file).await?;
            if current.etag != before.etag
                || !mounted_name_matches(&current, before)
                || current.parent_id != before.parent_id
                || current.kind != before.kind
            {
                return Err(UploadError::Conflict);
            }
            let response = self
                .trash_patch(
                    self.v2_file_url(&before.id)?,
                    json!({"labels":{"trashed":true}}),
                    self.v2_etag(&current_file)?,
                    dispatch,
                )
                .await?;
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            let file: V2File =
                serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            if file.id != before.id
                || !file.labels.trashed
                || !self.accepts_drive_id(file.team_drive_id.as_deref())
                || file.mime_type != current_file.mime_type
            {
                return Err(UploadError::Uncertain);
            }
            Ok(MutationReceipt::Removed {
                item: before.id.clone(),
            })
        })
        .await
    }

    async fn validation_destination_free(
        &self,
        parent: &str,
        name: &str,
        item: &str,
    ) -> Result<()> {
        let folded = name.to_lowercase();
        let mut token = None;
        loop {
            let page = self.list_files(Some(parent), token.as_deref()).await?;
            if page
                .files
                .iter()
                .any(|file| file.id != item && !file.trashed && file.name.to_lowercase() == folded)
            {
                return Err(UploadError::Conflict);
            }
            let Some(next) = page.next_page_token else {
                return Ok(());
            };
            token = Some(next);
        }
    }

    async fn validation_relocate(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt> {
        let MutationIntent::Relocate {
            before,
            parent,
            name,
        } = &request.intent
        else {
            return Err(UploadError::Unsupported(
                "Google validation adapter only relocates files and folders",
            ));
        };
        self.upload_call(cancel, Duration::from_secs(125), async {
            let (file, etag) = self.file_with_strong_etag(&before.id).await?;
            let current = self.validation_mutation_node(file, etag)?;
            if current.etag != before.etag
                || !mounted_name_matches(&current, before)
                || current.parent_id != before.parent_id
                || current.kind != before.kind
            {
                return Err(UploadError::Conflict);
            }
            let (remote_name, preserved_projection) =
                relocation_target_name(&current, before, name);
            self.validation_destination_free(parent, remote_name, &before.id)
                .await?;

            let mut url = self.url(&["files", &before.id])?;
            url.query_pairs_mut().append_pair("fields", files::FIELDS);
            if current.parent_id.as_deref() != Some(parent) {
                url.query_pairs_mut()
                    .append_pair("addParents", parent)
                    .append_pair(
                        "removeParents",
                        current.parent_id.as_deref().ok_or(UploadError::Invalid)?,
                    );
            }
            let response = self
                .authorized_json_upload(
                    Method::PATCH,
                    url,
                    &json!({"name": remote_name}),
                    None,
                    before.etag.as_deref(),
                    Some(parent),
                )
                .await?;
            let response_etag = strong_etag(&response);
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            let file: File = serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            let receipt_node = present_relocated_node(
                self.validation_mutation_node(file, response_etag)?,
                remote_name,
                preserved_projection,
            );
            let receipt = MutationReceipt::Upsert(receipt_node);
            if request.accepts(&receipt) {
                Ok(receipt)
            } else {
                Err(UploadError::Uncertain)
            }
        })
        .await
    }

    async fn validation_remove(
        &self,
        before: &Node,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<MutationReceipt> {
        self.upload_call(cancel, Duration::from_secs(125), async {
            let (file, etag) = self.file_with_strong_etag(&before.id).await?;
            let current = self.validation_mutation_node(file, etag)?;
            if current.etag != before.etag
                || !mounted_name_matches(&current, before)
                || current.parent_id != before.parent_id
                || current.kind != before.kind
            {
                return Err(UploadError::Conflict);
            }
            if before.kind == NodeKind::Folder {
                self.require_empty_folder(&before.id).await?;
            }
            let mut url = self.url(&["files", &before.id])?;
            url.query_pairs_mut().append_pair("fields", files::FIELDS);
            let response = self
                .trash_patch(
                    url,
                    json!({"trashed": true}),
                    before.etag.as_deref().ok_or(UploadError::Invalid)?,
                    dispatch,
                )
                .await?;
            let bytes = body(response, MAX_UPLOAD_RESPONSE)
                .await
                .map_err(|_| UploadError::Uncertain)?;
            let file: File = serde_json::from_slice(&bytes).map_err(|_| UploadError::Uncertain)?;
            if file.id != before.id
                || !file.trashed
                || file.mime_type
                    != if before.kind == NodeKind::File {
                        "application/octet-stream"
                    } else {
                        FOLDER_MIME
                    }
                || !self.accepts_file(&file)
            {
                return Err(UploadError::Uncertain);
            }
            Ok(MutationReceipt::Removed {
                item: before.id.clone(),
            })
        })
        .await
    }
}

fn mutation_error(error: UploadError) -> MutationError {
    match error {
        UploadError::Provider(error) => error.into(),
        UploadError::Conflict => MutationError::Conflict,
        UploadError::Quota => MutationError::Quota,
        UploadError::Locked => MutationError::Locked,
        UploadError::Invalid | UploadError::CheckpointInvalid => MutationError::Invalid,
        UploadError::Unsupported(message) => MutationError::Unsupported(message),
        _ => MutationError::Uncertain,
    }
}

impl GoogleValidationMutations {
    fn check_mutation(&self, request: &MutationRequest) -> cirrove_core::mutation::Result<()> {
        request.validate()?;
        if matches!(request.intent, MutationIntent::TrashNativeDocument { .. }) {
            return Err(MutationError::Unsupported("native document Trash"));
        }
        self.drive
            .check_scope(&request.scope)
            .map_err(MutationError::Provider)?;
        if let MutationIntent::RemoveFolder { before } = &request.intent
            && (before.package
                || before.id == "root"
                || before.id == request.scope.collection
                || files::is_generated_representation_id(&before.id))
        {
            return Err(MutationError::Invalid);
        }
        Ok(())
    }
}

#[async_trait]
impl MutationProvider for GoogleValidationMutations {
    fn deletion(&self) -> cirrove_core::mutation::DeletionSupport {
        cirrove_core::mutation::DeletionSupport {
            recycle_bin: true,
            permanent: false,
        }
    }

    async fn prepare_mutation(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<Option<String>> {
        self.check_mutation(request)?;
        match &request.intent {
            MutationIntent::CreateFolder { parent, name } => self
                .drive
                .prepare_folder(&request.scope, parent, name, cancel)
                .await
                .map(|plan| Some(plan.id))
                .map_err(mutation_error),
            _ => Ok(None),
        }
    }

    async fn mutate(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReceipt> {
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
    ) -> cirrove_core::mutation::Result<MutationReceipt> {
        *dispatch = CreateDispatch::Unknown;
        if prepared_item.is_some() {
            return self.mutate_prepared(request, prepared_item, cancel).await;
        }
        self.check_mutation(request)?;
        let before = request.intent.before().ok_or(MutationError::Unsupported(
            "Google validation folder creation is prepared separately",
        ))?;
        valid_id(&before.id).map_err(|_| MutationError::Invalid)?;
        if !matches!(before.kind, NodeKind::File | NodeKind::Folder)
            || !before
                .etag
                .as_deref()
                .is_some_and(|etag| valid_strong_etag(etag) || precondition_version(etag).is_some())
        {
            return Err(MutationError::Invalid);
        }
        match &request.intent {
            MutationIntent::Relocate { parent, name, .. } => {
                valid_id(parent).map_err(|_| MutationError::Invalid)?;
                if name.is_empty()
                    || name.len() > 4096
                    || matches!(name.as_str(), "." | "..")
                    || name.contains(['/', '\0'])
                {
                    return Err(MutationError::Invalid);
                }
                if before
                    .etag
                    .as_deref()
                    .and_then(precondition_version)
                    .is_some()
                {
                    self.drive.v2_relocate(request, cancel).await
                } else {
                    self.drive.validation_relocate(request, cancel).await
                }
            }
            MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. } => {
                if before.kind == NodeKind::Folder {
                    *dispatch = CreateDispatch::Checking;
                }
                let result = if before
                    .etag
                    .as_deref()
                    .and_then(precondition_version)
                    .is_some()
                {
                    self.drive.v2_remove(before, cancel, dispatch).await
                } else {
                    self.drive.validation_remove(before, cancel, dispatch).await
                };
                if *dispatch == CreateDispatch::Checking {
                    match result {
                        Err(UploadError::Provider(error)) => {
                            return Err(MutationError::CreateNotSent(error));
                        }
                        Err(UploadError::Uncertain) => {
                            return Err(MutationError::CreateNotSent(ProviderError::Unavailable));
                        }
                        other => other,
                    }
                } else {
                    result
                }
            }
            MutationIntent::TrashNativeDocument { .. } => {
                Err(UploadError::Unsupported("native document Trash"))
            }
            MutationIntent::CreateFolder { .. } => Err(UploadError::Unsupported(
                "Google validation folder creation must carry a prepared identity",
            )),
        }
        .map_err(mutation_error)
    }

    async fn mutate_prepared(
        &self,
        request: &MutationRequest,
        prepared_item: Option<&str>,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReceipt> {
        if let MutationIntent::CreateFolder { parent, name } = &request.intent {
            request.validate()?;
            self.drive
                .check_scope(&request.scope)
                .map_err(MutationError::Provider)?;
            let id = prepared_item.ok_or(MutationError::Invalid)?;
            valid_id(id).map_err(|_| MutationError::Invalid)?;
            let plan = PreparedFolder {
                id: id.into(),
                parent: parent.clone(),
                name: name.clone(),
            };
            self.drive
                .validation_destination_free(parent, name, id)
                .await
                .map_err(mutation_error)?;
            let receipt = MutationReceipt::Upsert(
                self.drive
                    .create_prepared_folder(&request.scope, &plan, cancel)
                    .await
                    .map_err(mutation_error)?,
            );
            return if request.accepts(&receipt) {
                Ok(receipt)
            } else {
                Err(MutationError::Uncertain)
            };
        }
        if prepared_item.is_some() {
            return Err(MutationError::Invalid);
        }
        self.mutate(request, cancel).await
    }

    async fn reconcile_mutation(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReconciliation> {
        self.check_mutation(request)?;
        let Some(before) = request.intent.before() else {
            return Ok(MutationReconciliation::Indeterminate);
        };
        if before
            .etag
            .as_deref()
            .and_then(precondition_version)
            .is_some()
        {
            let file = match self
                .drive
                .upload_call(
                    cancel,
                    Duration::from_secs(125),
                    self.drive.v2_file(&before.id),
                )
                .await
            {
                Ok(file) => file,
                Err(UploadError::Provider(ProviderError::NotFound)) => {
                    return Ok(MutationReconciliation::Indeterminate);
                }
                Err(error) => return Err(mutation_error(error)),
            };
            if matches!(request.intent, MutationIntent::RemoveFolder { .. })
                && file.mime_type.as_deref() != Some(FOLDER_MIME)
            {
                return Ok(MutationReconciliation::Conflict);
            }
            if matches!(
                request.intent,
                MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. }
            ) && file.labels.trashed
            {
                return Ok(MutationReconciliation::Applied(MutationReceipt::Removed {
                    item: before.id.clone(),
                }));
            }
            let current = self
                .drive
                .upload_call(
                    cancel,
                    Duration::from_secs(125),
                    self.drive.v2_mutation_node(&file),
                )
                .await
                .map_err(mutation_error)?;
            if let MutationIntent::Relocate { parent, name, .. } = &request.intent {
                let (remote_name, preserved_projection) =
                    relocation_target_name(&current, before, name);
                if current.name == remote_name && current.parent_id.as_ref() == Some(parent) {
                    let presented =
                        present_relocated_node(current.clone(), remote_name, preserved_projection);
                    let receipt = MutationReceipt::Upsert(presented);
                    return if request.accepts(&receipt) {
                        Ok(MutationReconciliation::Applied(receipt))
                    } else {
                        Err(MutationError::Uncertain)
                    };
                }
            }
            return if current.etag == before.etag
                && mounted_name_matches(&current, before)
                && current.parent_id == before.parent_id
                && current.kind == before.kind
                && current.target == before.target
            {
                Ok(MutationReconciliation::Uncommitted)
            } else {
                Ok(MutationReconciliation::Conflict)
            };
        }
        let result = self
            .drive
            .upload_call(cancel, Duration::from_secs(125), async {
                let (file, etag) = self.drive.file_with_strong_etag(&before.id).await?;
                Ok((file, etag))
            })
            .await;
        let (file, etag) = match result {
            Ok(value) => value,
            Err(UploadError::Provider(ProviderError::NotFound)) => {
                return Ok(MutationReconciliation::Indeterminate);
            }
            Err(error) => return Err(mutation_error(error)),
        };
        if matches!(
            request.intent,
            MutationIntent::RemoveFile { .. } | MutationIntent::RemoveFolder { .. }
        ) && file.trashed
        {
            let expected_mime = if before.kind == NodeKind::File {
                "application/octet-stream"
            } else {
                FOLDER_MIME
            };
            if file.id != before.id
                || !self.drive.accepts_file(&file)
                || file.mime_type != expected_mime
            {
                return Err(MutationError::Uncertain);
            }
            return Ok(MutationReconciliation::Applied(MutationReceipt::Removed {
                item: before.id.clone(),
            }));
        }
        let current = self
            .drive
            .validation_mutation_node(file, etag)
            .map_err(mutation_error)?;
        if let MutationIntent::Relocate { parent, name, .. } = &request.intent {
            let (remote_name, preserved_projection) =
                relocation_target_name(&current, before, name);
            if current.name == remote_name && current.parent_id.as_ref() == Some(parent) {
                let presented =
                    present_relocated_node(current.clone(), remote_name, preserved_projection);
                let receipt = MutationReceipt::Upsert(presented);
                return if request.accepts(&receipt) {
                    Ok(MutationReconciliation::Applied(receipt))
                } else {
                    Err(MutationError::Uncertain)
                };
            }
        }
        if current.etag == before.etag
            && mounted_name_matches(&current, before)
            && current.parent_id == before.parent_id
            && current.kind == before.kind
            && current.target == before.target
        {
            Ok(MutationReconciliation::Uncommitted)
        } else {
            Ok(MutationReconciliation::Conflict)
        }
    }

    async fn reconcile_prepared_mutation(
        &self,
        request: &MutationRequest,
        prepared_item: Option<&str>,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReconciliation> {
        if let MutationIntent::CreateFolder { parent, name } = &request.intent {
            request.validate()?;
            self.drive
                .check_scope(&request.scope)
                .map_err(MutationError::Provider)?;
            let id = prepared_item.ok_or(MutationError::Invalid)?;
            valid_id(id).map_err(|_| MutationError::Invalid)?;
            let plan = PreparedFolder {
                id: id.into(),
                parent: parent.clone(),
                name: name.clone(),
            };
            return match self
                .drive
                .inspect_prepared_folder(&request.scope, &plan, cancel)
                .await
                .map_err(mutation_error)?
            {
                Some(node) => {
                    let receipt = MutationReceipt::Upsert(node);
                    if request.accepts(&receipt) {
                        Ok(MutationReconciliation::Applied(receipt))
                    } else {
                        Err(MutationError::Uncertain)
                    }
                }
                None => Ok(MutationReconciliation::Uncommitted),
            };
        }
        if prepared_item.is_some() {
            return Err(MutationError::Invalid);
        }
        self.reconcile_mutation(request, cancel).await
    }
}

// The same durable mutation implementation is used by the isolated validator
// and by an explicitly writable account. Strong v3 ETags remain accepted for
// old validation evidence; ordinary v3 metadata carries a version observation
// that is resolved to the current strong v2 ETag immediately before mutation.
#[async_trait]
impl MutationProvider for GoogleDrive {
    fn present_observation(&self, acknowledged: &Node, observed: Node) -> Node {
        present_google_observation(acknowledged, observed)
    }

    fn deletion(&self) -> cirrove_core::mutation::DeletionSupport {
        self.validation_mutations().deletion()
    }

    async fn prepare_mutation(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<Option<String>> {
        self.validation_mutations()
            .prepare_mutation(request, cancel)
            .await
    }

    async fn mutate(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReceipt> {
        self.validation_mutations().mutate(request, cancel).await
    }

    async fn mutate_tracking_create(
        &self,
        operation: &str,
        request: &MutationRequest,
        prepared_item: Option<&str>,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> cirrove_core::mutation::Result<MutationReceipt> {
        self.validation_mutations()
            .mutate_tracking_create(operation, request, prepared_item, cancel, dispatch)
            .await
    }

    async fn mutate_prepared(
        &self,
        request: &MutationRequest,
        prepared_item: Option<&str>,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReceipt> {
        self.validation_mutations()
            .mutate_prepared(request, prepared_item, cancel)
            .await
    }

    async fn reconcile_mutation(
        &self,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReconciliation> {
        self.validation_mutations()
            .reconcile_mutation(request, cancel)
            .await
    }

    async fn reconcile_prepared_mutation(
        &self,
        request: &MutationRequest,
        prepared_item: Option<&str>,
        cancel: &CancellationToken,
    ) -> cirrove_core::mutation::Result<MutationReconciliation> {
        self.validation_mutations()
            .reconcile_prepared_mutation(request, prepared_item, cancel)
            .await
    }
}

#[async_trait]
impl UploadProvider for GoogleDrive {
    fn begin_is_mutation_free_until_checkpoint(&self, request: &UploadRequest) -> bool {
        self.check_upload(request).is_ok()
    }

    async fn begin_upload_tracking_create(
        &self,
        _operation: &str,
        request: &UploadRequest,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        if !matches!(request.intent, UploadIntent::Create { .. }) {
            return self.begin_upload(request, cancel).await;
        }
        // generateIds reserves an unused ID only. No file can be created
        // until the worker persists Prepared and calls inspect_upload.
        *dispatch = CreateDispatch::Checking;
        match self.begin_upload(request, cancel).await {
            Err(UploadError::Provider(reason)) => Err(UploadError::CreateNotSent(reason)),
            other => other,
        }
    }

    async fn begin_upload(
        &self,
        request: &UploadRequest,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        match &request.intent {
            UploadIntent::Create { .. } => {
                self.upload_call(cancel, Duration::from_secs(125), async {
                    let id = self.generated_id().await?;
                    Ok(UploadStep::Prepared(self.prepared_checkpoint(request, id)?))
                })
                .await
            }
            UploadIntent::Replace { item, .. } => Ok(UploadStep::Prepared(
                self.prepared_checkpoint(request, item.clone())?,
            )),
        }
    }

    async fn inspect_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        let saved = self.load_upload(request, checkpoint)?;
        self.upload_call(cancel, Duration::from_secs(125), async {
            match saved {
                SavedUpload::Prepared { id, .. } => {
                    self.inspect_prepared(request, &id, cancel).await
                }
                SavedUpload::Session { id, url, .. } => {
                    let result = self
                        .session_request(
                            Method::PUT,
                            self.session_url(&url)?,
                            format!("bytes */{}", request.size),
                            Vec::new(),
                            matches!(request.intent, UploadIntent::Replace { .. }),
                        )
                        .await;
                    match result {
                        Ok(response) if response.status() == StatusCode::PERMANENT_REDIRECT => {
                            let offset = Self::received_offset(&response, request.size)?;
                            self.session_checkpoint(request, id, url, offset)
                        }
                        Ok(response) => Ok(UploadStep::Complete(
                            self.receipt(request, &id, response, cancel).await?,
                        )),
                        Err(UploadError::SessionGone) => {
                            Ok(UploadStep::Prepared(self.prepared_checkpoint(request, id)?))
                        }
                        Err(error) => Err(error),
                    }
                }
            }
        })
        .await
    }

    async fn upload_part(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        offset: u64,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        let saved = self.load_upload(request, checkpoint)?;
        let SavedUpload::Session {
            id,
            url,
            offset: expected,
            length,
            ..
        } = saved
        else {
            return Err(UploadError::CheckpointInvalid);
        };
        if offset != expected || bytes.len() != length as usize {
            return Err(UploadError::Invalid);
        }
        let end = offset + bytes.len() as u64;
        self.upload_call(cancel, Duration::from_secs(125), async {
            // A long-running create may still be open when its parent moves.
            if end == request.size
                && let UploadIntent::Create { parent, .. } = &request.intent
            {
                self.check_destination_parent(parent).await?;
            }
            let result = self
                .session_request(
                    Method::PUT,
                    self.session_url(&url)?,
                    format!("bytes {offset}-{}/{}", end - 1, request.size),
                    bytes,
                    matches!(request.intent, UploadIntent::Replace { .. }),
                )
                .await;
            match result {
                Ok(response) if response.status() == StatusCode::PERMANENT_REDIRECT => {
                    let next = Self::received_offset(&response, request.size)?;
                    if next != end {
                        return Err(UploadError::Uncertain);
                    }
                    self.session_checkpoint(request, id, url, next)
                }
                Ok(response) => Ok(UploadStep::Complete(
                    self.receipt(request, &id, response, cancel).await?,
                )),
                // Only inspection may transition back to Prepared. The worker
                // retains this session checkpoint and verifies the same ID.
                Err(UploadError::SessionGone) => Err(UploadError::Uncertain),
                Err(error) => Err(error),
            }
        })
        .await
    }

    async fn commit_upload(
        &self,
        request: &UploadRequest,
        _checkpoint: &SecretString,
        _cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        Err(UploadError::Unsupported(
            "Google uploads commit with their final byte range",
        ))
    }

    async fn reconcile_upload(
        &self,
        request: &UploadRequest,
        checkpoint: Option<&SecretString>,
        cancel: &CancellationToken,
    ) -> Result<Reconciliation> {
        self.check_upload(request)?;
        let id = match checkpoint {
            Some(checkpoint) => self.load_upload(request, checkpoint)?.id().to_owned(),
            None => match &request.intent {
                // A lost checkpoint could have contained the only copy of a
                // generated ID. A new ID would risk duplicating a committed file.
                UploadIntent::Create { .. } => return Err(UploadError::Uncertain),
                UploadIntent::Replace { item, .. } => item.clone(),
            },
        };
        self.upload_call(cancel, Duration::from_secs(15 * 60), async {
            if let UploadIntent::Replace { expected_etag, .. } = &request.intent
                && precondition_version(expected_etag).is_some()
            {
                for attempt in 0..8 {
                    let current = match self.v2_file(&id).await {
                        Ok(file) => file,
                        Err(UploadError::Provider(ProviderError::NotFound)) => {
                            return Ok(Reconciliation::Conflict);
                        }
                        Err(error) => return Err(error),
                    };
                    if !current.is_binary() {
                        return Ok(Reconciliation::Conflict);
                    }
                    let version = self.v2_file_version(&current)?;
                    let file = match self.v3_file_for_v2(&current).await {
                        Ok(file) => file,
                        Err(UploadError::Uncertain) if attempt < 7 => {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    if file.mime_type.starts_with("application/vnd.google-apps.") {
                        return Ok(Reconciliation::Conflict);
                    }
                    let raw_name = file.name.clone();
                    let mut node = file
                        .node(&request.scope.collection)
                        .map_err(|_| UploadError::Uncertain)?;
                    node.name = raw_name;
                    node.etag = Some(version_precondition(&version));
                    if node.size == request.size {
                        let digest = self.probe_sha256(&request.scope, &node, cancel).await;
                        match digest {
                            Ok(digest) if digest == request.sha256 => {
                                return Ok(Reconciliation::Committed(node));
                            }
                            Err(UploadError::Provider(ProviderError::VersionChanged))
                                if attempt < 7 =>
                            {
                                tokio::time::sleep(Duration::from_secs(2)).await;
                                continue;
                            }
                            Err(error) => return Err(error),
                            Ok(_) => {}
                        }
                    }
                    return if node.etag.as_deref() == Some(expected_etag) {
                        Ok(Reconciliation::Uncommitted)
                    } else {
                        Ok(Reconciliation::Conflict)
                    };
                }
                return Err(UploadError::Uncertain);
            }
            let (file, etag) = match &request.intent {
                UploadIntent::Create { .. } => match self.file(&id).await {
                    Ok(file) => (file, None),
                    // Preserve Prepared for the next inspection, which can
                    // retry the same ID. Uncommitted would discard it.
                    Err(ProviderError::NotFound) => return Err(UploadError::Uncertain),
                    Err(error) => return Err(error.into()),
                },
                UploadIntent::Replace { .. } => match self.file_with_strong_etag(&id).await {
                    Ok(result) => result,
                    Err(UploadError::Provider(ProviderError::NotFound)) => {
                        return Ok(Reconciliation::Conflict);
                    }
                    Err(error) => return Err(error),
                },
            };
            let node = match &request.intent {
                UploadIntent::Create { .. } => self.receipt_from_file(request, &id, file),
                UploadIntent::Replace { .. } => self.replacement_node(request, &id, file, etag),
            };
            let node = match node {
                Ok(node) => node,
                Err(_) => return Ok(Reconciliation::Conflict),
            };
            if node.size == request.size
                && self.probe_sha256(&request.scope, &node, cancel).await? == request.sha256
            {
                Ok(Reconciliation::Committed(node))
            } else {
                match &request.intent {
                    UploadIntent::Replace { expected_etag, .. }
                        if node.etag.as_deref() == Some(expected_etag) =>
                    {
                        Ok(Reconciliation::Uncommitted)
                    }
                    _ => Ok(Reconciliation::Conflict),
                }
            }
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use cirrove_core::upload::UploadProvider;
    use serde_json::Value;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn observed_node(name: &str) -> Node {
        Node {
            id: "google-id".into(),
            parent_id: Some("root".into()),
            name: name.into(),
            kind: NodeKind::File,
            size: 3,
            modified_unix: 1,
            etag: Some("google-version:2".into()),
            content_version: Some("google-revision:2".into()),
            target: None,
            package: false,
        }
    }

    #[test]
    fn a_matching_projected_observation_keeps_the_acknowledged_mount_name() {
        let acknowledged = observed_node("report.txt");
        let observed = observed_node("report [google-id].txt");
        assert_eq!(
            present_google_observation(&acknowledged, observed).name,
            "report.txt"
        );
    }

    #[test]
    fn an_external_google_rename_is_not_hidden_by_the_local_alias() {
        let acknowledged = observed_node("report.txt");
        let observed = observed_node("changed [google-id].txt");
        assert_eq!(
            present_google_observation(&acknowledged, observed).name,
            "changed [google-id].txt"
        );
    }

    #[test]
    fn projected_existing_names_match_the_raw_google_precondition() {
        let current = observed_node("report.txt");
        let mounted = observed_node("report [google-id].txt");
        assert!(mounted_name_matches(&current, &mounted));
        assert!(!mounted_name_matches(
            &observed_node("changed.txt"),
            &mounted
        ));
    }

    enum ExpectedBody {
        Json(Value),
        Bytes(Vec<u8>),
    }
    struct Exchange {
        method: &'static str,
        path: &'static str,
        query: Vec<(&'static str, &'static str)>,
        headers: Vec<String>,
        authorized: bool,
        body: Option<ExpectedBody>,
        status: u16,
        response_headers: String,
        response_body: Vec<u8>,
    }
    impl Exchange {
        fn json(method: &'static str, path: &'static str, status: u16, body: Value) -> Self {
            Self {
                method,
                path,
                query: vec![],
                headers: vec![],
                authorized: true,
                body: None,
                status,
                response_headers: String::new(),
                response_body: serde_json::to_vec(&body).unwrap(),
            }
        }
    }

    #[tokio::test]
    async fn native_trash_refused_before_any_google_request() {
        let (provider, server) = fixture(|_| vec![]).await;
        server.await.unwrap();
        let mut request = folder_removal_request("version-1");
        let mut before = request.intent.before().unwrap().clone();
        before.package = true;
        request.intent = MutationIntent::TrashNativeDocument { before };
        let cancel = CancellationToken::new();
        assert!(request.validate().is_ok());
        assert!(matches!(
            provider.prepare_mutation(&request, &cancel).await,
            Err(MutationError::Unsupported(_))
        ));
        assert!(matches!(
            provider.mutate(&request, &cancel).await,
            Err(MutationError::Unsupported(_))
        ));
        assert!(matches!(
            provider.reconcile_mutation(&request, &cancel).await,
            Err(MutationError::Unsupported(_))
        ));
    }

    fn scope() -> Scope {
        Scope {
            account: "account".into(),
            provider: PROVIDER_ID.into(),
            collection: "root-id".into(),
        }
    }
    fn request(bytes: &[u8]) -> UploadRequest {
        UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Create {
                parent: "root-id".into(),
                name: "report.txt".into(),
            },
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        }
    }
    fn named_file(id: &str, name: &str, version: &str, size: usize) -> Value {
        named_file_at(id, "root-id", name, version, size)
    }
    fn named_file_at(id: &str, parent: &str, name: &str, version: &str, size: usize) -> Value {
        json!({
            "id": id,
            "name": name,
            "mimeType": "application/octet-stream",
            "parents": [parent],
            "size": size.to_string(),
            "version": version,
            "headRevisionId": format!("revision-{version}"),
            "capabilities": {"canDownload": true}
        })
    }
    fn named_folder_at(id: &str, parent: &str, name: &str, version: &str) -> Value {
        json!({
            "id": id,
            "name": name,
            "mimeType": FOLDER_MIME,
            "parents": [parent],
            "version": version
        })
    }
    fn v2_named_file(name: &str, version: &str, etag: Option<&str>) -> Value {
        let mut value = json!({
            "id": "generated-id",
            "title": name,
            "parents": [{"id": "root-id"}],
            "version": version,
            "labels": {"trashed": false}
        });
        if let Some(etag) = etag {
            value["etag"] = json!(etag);
        }
        value
    }
    fn v2_content_file(name: &str, version: &str, etag: &str, size: usize) -> Value {
        let mut value = v2_named_file(name, version, Some(etag));
        value["mimeType"] = json!("application/octet-stream");
        value["fileSize"] = json!(size.to_string());
        value
    }
    fn mutation_request(parent: &str, name: &str, etag: &str) -> MutationRequest {
        MutationRequest {
            scope: scope(),
            intent: MutationIntent::Relocate {
                before: Node {
                    id: "generated-id".into(),
                    parent_id: Some("root-id".into()),
                    name: "report.txt".into(),
                    kind: NodeKind::File,
                    size: 6,
                    modified_unix: 0,
                    etag: Some(etag.into()),
                    content_version: Some("google-version:9".into()),
                    target: None,
                    package: false,
                },
                parent: parent.into(),
                name: name.into(),
            },
        }
    }
    fn removal_request(etag: &str) -> MutationRequest {
        let MutationIntent::Relocate { before, .. } =
            mutation_request("root-id", "unused.txt", etag).intent
        else {
            unreachable!()
        };
        MutationRequest {
            scope: scope(),
            intent: MutationIntent::RemoveFile { before },
        }
    }
    fn folder_mutation_request(parent: &str, name: &str, etag: &str) -> MutationRequest {
        MutationRequest {
            scope: scope(),
            intent: MutationIntent::Relocate {
                before: Node {
                    id: "generated-folder-id".into(),
                    parent_id: Some("root-id".into()),
                    name: "folder".into(),
                    kind: NodeKind::Folder,
                    size: 0,
                    modified_unix: 0,
                    etag: Some(etag.into()),
                    content_version: Some("google-version:3".into()),
                    target: None,
                    package: false,
                },
                parent: parent.into(),
                name: name.into(),
            },
        }
    }
    fn folder_removal_request(etag: &str) -> MutationRequest {
        let MutationIntent::Relocate { before, .. } =
            folder_mutation_request("root-id", "unused", etag).intent
        else {
            unreachable!()
        };
        MutationRequest {
            scope: scope(),
            intent: MutationIntent::RemoveFolder { before },
        }
    }
    fn file(id: &str, size: usize) -> Value {
        named_file(id, "report.txt", "7", size)
    }
    fn metadata(id: &str) -> Value {
        json!({
            "id": id,
            "name": "report.txt",
            "parents": ["root-id"],
            "mimeType": "application/octet-stream"
        })
    }
    fn folder(id: &str) -> Value {
        named_folder_at(id, "root-id", "Cirrove-Create-Validation", "3")
    }

    async fn fixture(
        build: impl FnOnce(std::net::SocketAddr) -> Vec<Exchange>,
    ) -> (GoogleDrive, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let exchanges = build(address);
        let task = tokio::spawn(async move {
            for exchange in exchanges {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let mut request = Vec::new();
                let header_end = loop {
                    let mut bytes = [0; 4096];
                    let read = socket.read(&mut bytes).await.unwrap();
                    assert!(read > 0);
                    request.extend_from_slice(&bytes[..read]);
                    assert!(request.len() < 16 * 1024 * 1024);
                    if let Some(position) =
                        request.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        break position + 4;
                    }
                };
                let head = String::from_utf8(request[..header_end].to_vec()).unwrap();
                let content_length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while request.len() - header_end < content_length {
                    let mut bytes = [0; 4096];
                    let read = socket.read(&mut bytes).await.unwrap();
                    assert!(read > 0);
                    request.extend_from_slice(&bytes[..read]);
                }
                let mut words = head.lines().next().unwrap().split_ascii_whitespace();
                assert_eq!(words.next(), Some(exchange.method));
                let target = words.next().unwrap();
                let url = Url::parse(&format!("http://fixture{target}")).unwrap();
                assert_eq!(url.path(), exchange.path);
                let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
                for (name, value) in exchange.query {
                    assert_eq!(query.get(name).map(|value| value.as_ref()), Some(value));
                }
                let lower = head.to_ascii_lowercase();
                assert_eq!(
                    lower.contains("authorization: bearer synthetic-token"),
                    exchange.authorized
                );
                for header in exchange.headers {
                    assert!(
                        lower.contains(&header.to_ascii_lowercase()),
                        "missing {header}"
                    );
                }
                let request_body = &request[header_end..header_end + content_length];
                match exchange.body {
                    Some(ExpectedBody::Json(expected)) => {
                        assert_eq!(
                            serde_json::from_slice::<Value>(request_body).unwrap(),
                            expected
                        )
                    }
                    Some(ExpectedBody::Bytes(expected)) => assert_eq!(request_body, expected),
                    None => assert!(request_body.is_empty()),
                }
                let reply = format!(
                    "HTTP/1.1 {} Synthetic\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
                    exchange.status,
                    exchange.response_body.len(),
                    exchange.response_headers
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
                socket.write_all(&exchange.response_body).await.unwrap();
            }
        });
        (
            GoogleDrive::build(
                "account".into(),
                "root-id".into(),
                Arc::new(cirrove_core::StaticToken(SecretString::from(
                    "synthetic-token",
                ))),
                Url::parse(&format!("http://{address}/drive/v3/")).unwrap(),
            )
            .unwrap(),
            task,
        )
    }

    mod reliability;

    fn parent_read(id: &'static str) -> Exchange {
        let path = match id {
            "root-id" => "/drive/v3/files/root-id",
            "shared-root" => "/drive/v3/files/shared-root",
            "destination-id" => "/drive/v3/files/destination-id",
            _ => panic!("unexpected fixture folder"),
        };
        let mut folder = json!({"id":id,"name":"Folder","mimeType":FOLDER_MIME,"version":"2"});
        if id == "shared-root" {
            folder["driveId"] = json!(id);
        }
        let mut read = Exchange::json("GET", path, 200, folder);
        if id == "shared-root" {
            read.query = vec![("supportsAllDrives", "true")];
        }
        read
    }

    fn session_for(provider: &GoogleDrive, request: &UploadRequest) -> SecretString {
        let mut url = provider.upload_endpoint();
        url.query_pairs_mut().append_pair("upload_id", "synthetic");
        let UploadStep::Continue(progress) = provider
            .session_checkpoint(request, "generated-id".into(), url.to_string(), 0)
            .unwrap()
        else {
            panic!("expected a session")
        };
        progress.checkpoint
    }

    fn completed_session() -> Exchange {
        let mut exchange = Exchange::json(
            "PUT",
            "/upload/drive/v3/files",
            200,
            named_file("generated-id", "report.txt", "6", 6),
        );
        exchange.authorized = false;
        exchange.headers = vec!["content-range: bytes */6".into()];
        exchange
    }

    #[tokio::test]
    async fn a_created_receipt_waits_for_two_matching_provider_observations() {
        let request = request(b"abcdef");
        for contradictory in [false, true] {
            let (mut provider, server) = fixture(|_| {
                let mut file = named_file("generated-id", "report.txt", "6", 6);
                file["version"] = json!("7");
                let first =
                    Exchange::json("GET", "/drive/v3/files/generated-id", 200, file.clone());
                if contradictory {
                    file["sha256Checksum"] = json!(hex::encode(Sha256::digest(b"edited")));
                }
                let second = Exchange::json("GET", "/drive/v3/files/generated-id", 200, file);
                vec![completed_session(), first, second]
            })
            .await;
            provider.settle_write_receipts = true;
            let result = provider
                .inspect_upload(
                    &request,
                    &session_for(&provider, &request),
                    &CancellationToken::new(),
                )
                .await;
            if contradictory {
                assert!(
                    matches!(result, Err(UploadError::Conflict)),
                    "settled despite a contradictory checksum"
                );
            } else {
                let UploadStep::Complete(settled) = result.unwrap() else {
                    panic!("missing settled receipt")
                };
                assert_eq!(settled.etag.as_deref(), Some("google-version:7"));
                assert_eq!(
                    settled.content_version.as_deref(),
                    Some("google-revision:revision-6")
                );
            }
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn an_empty_replacement_waits_for_the_post_receipt_version_before_a_successor() {
        let (mut provider, server) = fixture(|_| {
            let mut replace = Exchange::json(
                "PUT",
                "/upload/drive/v2/files/generated-id",
                200,
                v2_content_file("report.txt", "6", "\"v2-6\"", 0),
            );
            replace.query = vec![("uploadType", "media"), ("fields", V2_FIELDS)];
            replace.headers = vec![
                "if-match: \"v2-5\"".into(),
                "content-type: application/octet-stream".into(),
                "content-length: 0".into(),
            ];
            vec![
                replace,
                Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    named_file("generated-id", "report.txt", "6", 0),
                ),
                Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    named_file("generated-id", "report.txt", "7", 0),
                ),
                Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    named_file("generated-id", "report.txt", "7", 0),
                ),
            ]
        })
        .await;
        provider.settle_write_receipts = true;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "google-version:5".into(),
            },
            size: 0,
            sha256: hex::encode(Sha256::digest([])),
        };
        let step = provider
            .replace_v2_empty(
                &request,
                "generated-id",
                "\"v2-5\"",
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        let UploadStep::Complete(node) = step else {
            panic!("empty replacement did not complete");
        };
        assert_eq!(node.etag.as_deref(), Some("google-version:7"));
        assert_eq!(node.size, 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn mutation_free_begin_does_not_authorize_replacing_a_lost_create_checkpoint() {
        let (provider, server) = fixture(|_| vec![]).await;
        let create = request(b"data");
        let replace = UploadRequest {
            intent: UploadIntent::Replace {
                item: "existing-id".into(),
                expected_etag: "google-version:1".into(),
            },
            ..create.clone()
        };
        let mut invalid = create.clone();
        invalid.scope.account = "other".into();
        assert!(matches!(
            provider
                .reconcile_upload(&create, None, &CancellationToken::new())
                .await,
            Err(UploadError::Uncertain)
        ));
        assert_eq!(
            [&create, &replace, &invalid]
                .map(|r| provider.begin_is_mutation_free_until_checkpoint(r)),
            [true, true, false]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn generated_identity_is_persisted_before_session_and_used_for_exact_create() {
        let bytes = b"abcdef";
        let generated = "generated-id";
        let (provider, server) = fixture(|address| {
            let mut generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            generate.query = vec![("count", "1"), ("space", "drive"), ("type", "files")];
            let missing = Exchange::json("GET", "/drive/v3/files/generated-id", 404, json!({}));
            let mut start = Exchange::json("POST", "/upload/drive/v3/files", 200, json!({}));
            start.query = vec![("uploadType", "resumable"), ("fields", files::FIELDS)];
            start.headers = vec![
                "x-upload-content-type: application/octet-stream".into(),
                "x-upload-content-length: 6".into(),
            ];
            start.body = Some(ExpectedBody::Json(metadata(generated)));
            start.response_body.clear();
            start.response_headers = format!(
                "Location: http://{address}/upload/drive/v3/files?upload_id=PRIVATE-SESSION\r\n"
            );
            let mut uploaded = file(generated, bytes.len());
            uploaded["mimeType"] = json!("video/mp2t");
            let mut upload = Exchange::json("PUT", "/upload/drive/v3/files", 201, uploaded);
            upload.query = vec![("upload_id", "PRIVATE-SESSION")];
            upload.authorized = false;
            upload.headers = vec![
                "content-range: bytes 0-5/6".into(),
                "content-type: application/octet-stream".into(),
            ];
            upload.body = Some(ExpectedBody::Bytes(bytes.to_vec()));
            vec![
                generate,
                missing,
                parent_read("root-id"),
                start,
                parent_read("root-id"),
                upload,
            ]
        })
        .await;
        let request = request(bytes);
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("generated ID was not prepared")
        };
        assert!(prepared.expose_secret().contains(generated));
        assert!(!format!("{:?}", UploadStep::Prepared(prepared.clone())).contains(generated));
        let UploadStep::Continue(progress) = provider
            .inspect_upload(&request, &prepared, &cancel)
            .await
            .unwrap()
        else {
            panic!("session did not request content")
        };
        assert_eq!((progress.offset, progress.length), (0, 6));
        let UploadStep::Complete(node) = provider
            .upload_part(&request, &progress.checkpoint, 0, bytes.to_vec(), &cancel)
            .await
            .unwrap()
        else {
            panic!("final range was not acknowledged")
        };
        assert_eq!(node.id, generated);
        assert_eq!(node.name, "report.txt");
        assert_eq!(node.parent_id.as_deref(), Some("root-id"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_create_receipt_rejects_google_native_conversion() {
        let (provider, server) = fixture(|_| vec![]).await;
        let mut converted = file("generated-id", 6);
        converted["mimeType"] = json!("application/vnd.google-apps.document");
        let converted = serde_json::from_value(converted).unwrap();
        assert!(matches!(
            provider.receipt_from_file(&request(b"abcdef"), "generated-id", converted),
            Err(UploadError::Uncertain)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_validation_folder_is_prepared_before_create_and_inspected_by_exact_id() {
        let generated = "generated-folder-id";
        let (provider, server) = fixture(|_| {
            let mut generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            generate.query = vec![("count", "1"), ("space", "drive"), ("type", "files")];
            let mut create = Exchange::json("POST", "/drive/v3/files", 200, folder(generated));
            create.query = vec![("fields", files::FIELDS)];
            create.body = Some(ExpectedBody::Json(json!({
                "id": generated,
                "name": "Cirrove-Create-Validation",
                "parents": ["root-id"],
                "mimeType": FOLDER_MIME
            })));
            let mut inspect = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                folder(generated),
            );
            inspect.response_headers = "ETag: \"folder-3\"\r\n".into();
            vec![generate, parent_read("root-id"), create, inspect]
        })
        .await;
        let cancel = CancellationToken::new();
        let plan = provider
            .prepare_folder(&scope(), "root-id", "Cirrove-Create-Validation", &cancel)
            .await
            .unwrap();
        assert_eq!(plan.id(), generated);
        let created = provider
            .create_prepared_folder(&scope(), &plan, &cancel)
            .await
            .unwrap();
        assert_eq!(created.id, generated);
        assert_eq!(created.name, "Cirrove-Create-Validation");
        let inspected = provider
            .inspect_prepared_folder(&scope(), &plan, &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(inspected.id, generated);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn shared_drive_folder_create_is_scoped_and_rejects_foreign_receipts() {
        for receipt_drive in ["shared-root", "other-root"] {
            let (provider, server) = fixture(|_| {
                let mut generate = Exchange::json(
                    "GET", "/drive/v3/files/generateIds", 200,
                    json!({"ids":["generated-folder-id"],"space":"drive","kind":"drive#generatedIds"}),
                );
                generate.query = vec![("count", "1"), ("space", "drive"), ("type", "files")];
                let mut response = named_folder_at("generated-folder-id", "shared-root", "Test", "3");
                response["driveId"] = json!(receipt_drive);
                let mut create = Exchange::json("POST", "/drive/v3/files", 200, response);
                create.query = vec![("fields", files::FIELDS), ("supportsAllDrives", "true")];
                create.body = Some(ExpectedBody::Json(json!({
                    "id":"generated-folder-id", "name":"Test", "parents":["shared-root"],
                    "mimeType": FOLDER_MIME
                })));
                vec![generate, parent_read("shared-root"), create]
            }).await;
            let provider = provider
                .for_collection(&cirrove_core::CollectionInfo {
                    id: "shared-root".into(),
                    name: "Team".into(),
                    drive_type: "shared_drive".into(),
                    web_url: String::new(),
                })
                .unwrap();
            let shared = Scope {
                collection: "shared-root".into(),
                ..scope()
            };
            let cancel = CancellationToken::new();
            let plan = provider
                .prepare_folder(&shared, "shared-root", "Test", &cancel)
                .await
                .unwrap();
            let result = provider
                .create_prepared_folder(&shared, &plan, &cancel)
                .await;
            assert_eq!(result.is_ok(), receipt_drive == "shared-root");
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn validation_folder_creation_accepts_the_prepared_identity_without_an_etag() {
        let generated = "generated-folder-id";
        let (provider, server) = fixture(|_| {
            let mut generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            generate.query = vec![("count", "1"), ("space", "drive"), ("type", "files")];
            let mut scan = Exchange::json("GET", "/drive/v3/files", 200, json!({"files":[]}));
            scan.query = vec![("q", "'root-id' in parents and trashed = false")];
            let mut create = Exchange::json("POST", "/drive/v3/files", 200, folder(generated));
            create.query = vec![("fields", files::FIELDS)];
            create.body = Some(ExpectedBody::Json(json!({
                "id": generated,
                "name": "Cirrove-Create-Validation",
                "parents": ["root-id"],
                "mimeType": FOLDER_MIME
            })));
            let inspect = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                folder(generated),
            );
            vec![generate, scan, parent_read("root-id"), create, inspect]
        })
        .await;
        let adapter = provider.validation_mutations();
        let cancel = CancellationToken::new();
        let request = MutationRequest {
            scope: scope(),
            intent: MutationIntent::CreateFolder {
                parent: "root-id".into(),
                name: "Cirrove-Create-Validation".into(),
            },
        };
        let prepared = adapter
            .prepare_mutation(&request, &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(prepared, generated);
        let MutationReceipt::Upsert(created) = adapter
            .mutate_prepared(&request, Some(&prepared), &cancel)
            .await
            .unwrap()
        else {
            panic!("expected folder receipt")
        };
        assert_eq!(created.id, generated);
        assert_eq!(created.etag.as_deref(), Some("google-version:3"));
        assert!(matches!(
            adapter
                .reconcile_prepared_mutation(&request, Some(&prepared), &cancel)
                .await
                .unwrap(),
            MutationReconciliation::Applied(MutationReceipt::Upsert(node)) if node.id == generated
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_folder_creation_refuses_an_occupied_destination_before_post() {
        let generated = "generated-folder-id";
        let (provider, server) = fixture(|_| {
            let mut generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            generate.query = vec![("count", "1"), ("space", "drive"), ("type", "files")];
            let mut occupied = folder("occupied-folder-id");
            occupied["name"] = json!("cirrove-create-validation");
            let mut scan =
                Exchange::json("GET", "/drive/v3/files", 200, json!({"files":[occupied]}));
            scan.query = vec![("q", "'root-id' in parents and trashed = false")];
            vec![generate, scan]
        })
        .await;
        let adapter = provider.validation_mutations();
        let cancel = CancellationToken::new();
        let request = MutationRequest {
            scope: scope(),
            intent: MutationIntent::CreateFolder {
                parent: "root-id".into(),
                name: "Cirrove-Create-Validation".into(),
            },
        };
        let prepared = adapter
            .prepare_mutation(&request, &cancel)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            adapter
                .mutate_prepared(&request, Some(&prepared), &cancel)
                .await,
            Err(MutationError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_namespace_base_reads_an_exact_folder_with_a_strong_etag() {
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                named_folder_at("generated-folder-id", "root-id", "folder", "3"),
            );
            current.query = vec![("fields", files::FIELDS)];
            current.response_headers = "ETag: \"folder-3\"\r\n".into();
            vec![current]
        })
        .await;
        let node = provider
            .validation_namespace_base(
                &scope(),
                "generated-folder-id",
                "root-id",
                "folder",
                NodeKind::Folder,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(node.kind, NodeKind::Folder);
        assert_eq!(node.id, "generated-folder-id");
        assert_eq!(node.etag.as_deref(), Some("\"folder-3\""));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn metadata_probe_updates_once_and_rejects_the_now_stale_etag() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"metadata-9\"\r\n".into();
            let mut update = Exchange::json(
                "PATCH",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", "10", 6),
            );
            update.query = vec![("fields", files::FIELDS)];
            update.headers = vec!["if-match: \"metadata-9\"".into()];
            update.body = Some(ExpectedBody::Json(json!({"name":"renamed.txt"})));
            let mut stale = Exchange::json("PATCH", "/drive/v3/files/generated-id", 412, json!({}));
            stale.query = vec![("fields", files::FIELDS)];
            stale.headers = vec!["if-match: \"metadata-9\"".into()];
            stale.body = Some(ExpectedBody::Json(json!({"name":"stale.txt"})));
            let mut final_read = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", "10", 6),
            );
            final_read.query = vec![("fields", files::FIELDS)];
            vec![before, update, stale, final_read]
        })
        .await;
        let plan = provider
            .prepare_metadata_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "report.txt",
                "renamed.txt",
                "stale.txt",
            )
            .unwrap();
        let result = provider
            .probe_metadata_precondition(&scope(), &plan, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(true));
        let MetadataPreconditionProbe::Tested {
            before_version,
            updated_version,
            final_version,
            final_name,
            ..
        } = result
        else {
            panic!("strong ETag was not tested")
        };
        assert_eq!(before_version, "9");
        assert_eq!(updated_version, "10");
        assert_eq!(final_version, "10");
        assert_eq!(final_name, "renamed.txt");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn metadata_probe_reports_when_drive_accepts_the_stale_etag() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"metadata-9\"\r\n".into();
            let mut update = Exchange::json(
                "PATCH",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", "10", 6),
            );
            update.query = vec![("fields", files::FIELDS)];
            update.headers = vec!["if-match: \"metadata-9\"".into()];
            update.body = Some(ExpectedBody::Json(json!({"name":"renamed.txt"})));
            let mut stale = Exchange::json(
                "PATCH",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "stale.txt", "11", 6),
            );
            stale.query = vec![("fields", files::FIELDS)];
            stale.headers = vec!["if-match: \"metadata-9\"".into()];
            stale.body = Some(ExpectedBody::Json(json!({"name":"stale.txt"})));
            let mut final_read = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "stale.txt", "11", 6),
            );
            final_read.query = vec![("fields", files::FIELDS)];
            vec![before, update, stale, final_read]
        })
        .await;
        let plan = provider
            .prepare_metadata_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "report.txt",
                "renamed.txt",
                "stale.txt",
            )
            .unwrap();
        let result = provider
            .probe_metadata_precondition(&scope(), &plan, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(false));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn metadata_probe_does_not_mutate_without_a_strong_etag() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            vec![before]
        })
        .await;
        let plan = provider
            .prepare_metadata_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "report.txt",
                "renamed.txt",
                "stale.txt",
            )
            .unwrap();
        let result = provider
            .probe_metadata_precondition(&scope(), &plan, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), None);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn v2_metadata_probe_rejects_a_stale_etag_and_restores_the_original_name() {
        let fields = V2_FIELDS;
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2_named_file("report.txt", "9", Some("\"v2-9\"")),
            );
            before.query = vec![("fields", fields)];
            let mut update = Exchange::json(
                "PATCH",
                "/drive/v2/files/generated-id",
                200,
                v2_named_file("renamed.txt", "10", Some("\"v2-10\"")),
            );
            update.query = vec![("fields", fields)];
            update.headers = vec!["if-match: \"v2-9\"".into()];
            update.body = Some(ExpectedBody::Json(json!({"title":"renamed.txt"})));
            let mut stale = Exchange::json("PATCH", "/drive/v2/files/generated-id", 412, json!({}));
            stale.query = vec![("fields", fields)];
            stale.headers = vec!["if-match: \"v2-9\"".into()];
            stale.body = Some(ExpectedBody::Json(json!({"title":"stale.txt"})));
            let mut current = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2_named_file("renamed.txt", "10", Some("\"v2-10\"")),
            );
            current.query = vec![("fields", fields)];
            let mut restore = Exchange::json(
                "PATCH",
                "/drive/v2/files/generated-id",
                200,
                v2_named_file("report.txt", "11", Some("\"v2-11\"")),
            );
            restore.query = vec![("fields", fields)];
            restore.headers = vec!["if-match: \"v2-10\"".into()];
            restore.body = Some(ExpectedBody::Json(json!({"title":"report.txt"})));
            vec![before, update, stale, current, restore]
        })
        .await;
        let plan = provider
            .prepare_metadata_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "report.txt",
                "renamed.txt",
                "stale.txt",
            )
            .unwrap();
        let result = provider
            .probe_v2_metadata_precondition(&scope(), &plan, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(true));
        let V2MetadataPreconditionProbe::Tested {
            original_name_restored,
            final_version,
            ..
        } = result
        else {
            panic!("v2 ETag was not tested")
        };
        assert!(original_name_restored);
        assert_eq!(final_version, "11");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn v2_metadata_probe_does_not_mutate_without_a_strong_etag() {
        let fields = V2_FIELDS;
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2_named_file("report.txt", "9", None),
            );
            before.query = vec![("fields", fields)];
            vec![before]
        })
        .await;
        let plan = provider
            .prepare_metadata_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "report.txt",
                "renamed.txt",
                "stale.txt",
            )
            .unwrap();
        let result = provider
            .probe_v2_metadata_precondition(&scope(), &plan, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), None);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn v2_resumable_probe_requires_the_precondition_at_final_commit_and_restores_bytes() {
        let original = vec![0x47; 5 * 1024 * 1024 + 13];
        let accepted = vec![0x52; 5 * 1024 * 1024 + 29];
        let original_len = original.len();
        let accepted_len = accepted.len();
        let original_for_server = original.clone();
        let accepted_for_server = accepted.clone();
        let (provider, server) = fixture(move |address| {
            let mut exchanges = Vec::new();
            let v2_get = |name: &str, version: &str, etag: &str, size: usize| {
                let mut exchange = Exchange::json(
                    "GET",
                    "/drive/v2/files/generated-id",
                    200,
                    v2_content_file(name, version, etag, size),
                );
                exchange.query = vec![("fields", V2_FIELDS)];
                exchange
            };
            let start = |etag: &str, size: usize, session: &'static str, status: u16| {
                let mut exchange = Exchange::json(
                    "PUT",
                    "/upload/drive/v2/files/generated-id",
                    status,
                    json!({}),
                );
                exchange.query = vec![("uploadType", "resumable"), ("fields", V2_FIELDS)];
                exchange.headers = vec![
                    format!("if-match: {etag}"),
                    "x-upload-content-type: application/octet-stream".into(),
                    format!("x-upload-content-length: {size}"),
                ];
                exchange.body = Some(ExpectedBody::Json(json!({})));
                if status == 200 {
                    exchange.response_body.clear();
                    exchange.response_headers = format!(
                        "Location: http://{address}/upload/drive/v2/files/generated-id?upload_id={session}\r\n"
                    );
                }
                exchange
            };
            let upload = |session: &'static str,
                          body: Vec<u8>,
                          status: u16,
                          response: Value| {
                let size = body.len();
                let mut exchange = Exchange::json(
                    "PUT",
                    "/upload/drive/v2/files/generated-id",
                    status,
                    response,
                );
                exchange.query = vec![("upload_id", session)];
                exchange.authorized = false;
                exchange.headers = vec![
                    format!("content-range: bytes 0-{}/{size}", size - 1),
                    "content-type: application/octet-stream".into(),
                ];
                exchange.body = Some(ExpectedBody::Bytes(body));
                exchange
            };
            exchanges.push(v2_get("report.txt", "6", "\"e6\"", original_len));
            exchanges.push(start("\"e6\"", accepted_len, "RACE", 200));
            let mut rename = Exchange::json(
                "PATCH",
                "/drive/v2/files/generated-id",
                200,
                v2_content_file(
                    "report.txt.cirrove-v2-race",
                    "7",
                    "\"e7\"",
                    original_len,
                ),
            );
            rename.query = vec![("fields", V2_FIELDS)];
            rename.headers = vec!["if-match: \"e6\"".into()];
            rename.body = Some(ExpectedBody::Json(
                json!({"title":"report.txt.cirrove-v2-race"}),
            ));
            exchanges.push(rename);
            exchanges.push(upload("RACE", accepted_for_server.clone(), 412, json!({})));
            exchanges.push(v2_get(
                "report.txt.cirrove-v2-race",
                "7",
                "\"e7\"",
                original_len,
            ));
            let mut restore_name = Exchange::json(
                "PATCH",
                "/drive/v2/files/generated-id",
                200,
                v2_content_file("report.txt", "8", "\"e8\"", original_len),
            );
            restore_name.query = vec![("fields", V2_FIELDS)];
            restore_name.headers = vec!["if-match: \"e7\"".into()];
            restore_name.body = Some(ExpectedBody::Json(json!({"title":"report.txt"})));
            exchanges.push(restore_name);
            exchanges.push(start("\"e8\"", accepted_len, "ACCEPTED", 200));
            exchanges.push(upload(
                "ACCEPTED",
                accepted_for_server,
                200,
                v2_content_file("report.txt", "9", "\"e9\"", accepted_len),
            ));
            exchanges.push(start("\"e8\"", original_len, "STALE", 200));
            exchanges.push(upload(
                "STALE",
                original_for_server.clone(),
                412,
                json!({}),
            ));
            exchanges.push(v2_get("report.txt", "9", "\"e9\"", accepted_len));
            exchanges.push(start("\"e9\"", original_len, "RESTORE", 200));
            exchanges.push(upload(
                "RESTORE",
                original_for_server.clone(),
                200,
                v2_content_file("report.txt", "10", "\"e10\"", original_len),
            ));

            let v3 = || {
                let mut exchange = Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    named_file("generated-id", "report.txt", "10", original_len),
                );
                exchange.query = vec![("fields", files::FIELDS)];
                exchange
            };
            exchanges.push(v3());
            for (start_offset, bytes) in [
                (0usize, original_for_server[..4 * 1024 * 1024].to_vec()),
                (
                    4 * 1024 * 1024,
                    original_for_server[4 * 1024 * 1024..].to_vec(),
                ),
            ] {
                exchanges.push(v3());
                let end = start_offset + bytes.len() - 1;
                let mut media = Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    206,
                    json!({}),
                );
                media.query = vec![("alt", "media")];
                media.headers = vec![format!("range: bytes={start_offset}-{end}")];
                media.response_headers =
                    format!("Content-Range: bytes {start_offset}-{end}/{original_len}\r\n");
                media.response_body = bytes;
                exchanges.push(media);
                exchanges.push(v3());
            }
            exchanges
        })
        .await;
        let plan = provider
            .prepare_v2_content_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "report.txt",
                &original,
                &accepted,
            )
            .unwrap();
        let result = provider
            .probe_v2_content_precondition(
                &scope(),
                &plan,
                original,
                accepted,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(result.intervening_change_rejected_at_commit);
        assert!(result.stale_session_rejected);
        assert!(result.original_name_restored);
        assert!(result.original_content_restored);
        assert_eq!(result.final_version, "10");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn versioned_mutation_resolves_a_v2_etag_before_renaming() {
        let (provider, server) = fixture(|_| {
            let mut v2_current = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2_content_file("report.txt", "9", "\"v2-9\"", 6),
            );
            v2_current.query = vec![("fields", V2_FIELDS)];
            let mut v3_current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            v3_current.query = vec![("fields", files::FIELDS)];
            let mut destination =
                Exchange::json("GET", "/drive/v3/files", 200, json!({"files":[]}));
            destination.query = vec![("q", "'root-id' in parents and trashed = false")];
            let mut rename = Exchange::json(
                "PATCH",
                "/drive/v2/files/generated-id",
                200,
                v2_content_file("renamed.txt", "10", "\"v2-10\"", 6),
            );
            rename.query = vec![("fields", V2_FIELDS)];
            rename.headers = vec!["if-match: \"v2-9\"".into()];
            rename.body = Some(ExpectedBody::Json(json!({"title":"renamed.txt"})));
            let mut renamed_file = named_file("generated-id", "renamed.txt", "10", 6);
            renamed_file["headRevisionId"] = json!("revision-9");
            let mut v3_renamed =
                Exchange::json("GET", "/drive/v3/files/generated-id", 200, renamed_file);
            v3_renamed.query = vec![("fields", files::FIELDS)];
            let mut v3_lagging = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            v3_lagging.query = vec![("fields", files::FIELDS)];
            vec![
                v2_current,
                v3_current,
                destination,
                parent_read("root-id"),
                rename,
                v3_lagging,
                v3_renamed,
            ]
        })
        .await;
        let request = mutation_request("root-id", "renamed.txt", "google-version:9");
        let MutationReceipt::Upsert(node) = provider
            .mutate(&request, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("versioned rename did not return an upsert")
        };
        assert_eq!(node.name, "renamed.txt");
        assert_eq!(node.etag.as_deref(), Some("google-version:10"));
        assert_eq!(
            node.content_version.as_deref(),
            Some("google-revision:revision-9")
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn versioned_mutation_conflicts_before_destination_scan_when_version_changed() {
        let (provider, server) = fixture(|_| {
            let mut v2_current = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2_content_file("report.txt", "10", "\"v2-10\"", 6),
            );
            v2_current.query = vec![("fields", V2_FIELDS)];
            let mut v3_current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "10", 6),
            );
            v3_current.query = vec![("fields", files::FIELDS)];
            vec![v2_current, v3_current]
        })
        .await;
        let request = mutation_request("root-id", "renamed.txt", "google-version:9");
        assert!(matches!(
            provider.mutate(&request, &CancellationToken::new()).await,
            Err(MutationError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn shared_drive_rename_uses_scoped_v2_precondition_and_destination() {
        let v2 = |name: &str, version: &str, etag: &str| {
            let mut value = v2_content_file(name, version, etag, 6);
            value["parents"] = json!([{"id":"shared-root"}]);
            value["teamDriveId"] = json!("shared-root");
            value
        };
        let v3 = |name: &str, version: &str| {
            let mut value = named_file_at("generated-id", "shared-root", name, version, 6);
            value["driveId"] = json!("shared-root");
            value
        };
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2("report.txt", "9", "\"v2-9\""),
            );
            current.query = vec![("fields", V2_FIELDS), ("supportsAllDrives", "true")];
            let mut current_v3 = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                v3("report.txt", "9"),
            );
            current_v3.query = vec![("fields", files::FIELDS), ("supportsAllDrives", "true")];
            let mut destination =
                Exchange::json("GET", "/drive/v3/files", 200, json!({"files":[]}));
            destination.query = vec![
                ("corpora", "drive"),
                ("driveId", "shared-root"),
                ("includeItemsFromAllDrives", "true"),
                ("supportsAllDrives", "true"),
            ];
            let mut rename = Exchange::json(
                "PATCH",
                "/drive/v2/files/generated-id",
                200,
                v2("renamed.txt", "10", "\"v2-10\""),
            );
            rename.query = vec![("fields", V2_FIELDS), ("supportsAllDrives", "true")];
            rename.headers = vec!["if-match: \"v2-9\"".into()];
            rename.body = Some(ExpectedBody::Json(json!({"title":"renamed.txt"})));
            let mut renamed_v3 = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                v3("renamed.txt", "10"),
            );
            renamed_v3.query = vec![("fields", files::FIELDS), ("supportsAllDrives", "true")];
            vec![
                current,
                current_v3,
                destination,
                parent_read("shared-root"),
                rename,
                renamed_v3,
            ]
        })
        .await;
        let provider = provider
            .for_collection(&cirrove_core::CollectionInfo {
                id: "shared-root".into(),
                name: "Team".into(),
                drive_type: "shared_drive".into(),
                web_url: String::new(),
            })
            .unwrap();
        let mut request = mutation_request("shared-root", "renamed.txt", "google-version:9");
        request.scope.collection = "shared-root".into();
        if let MutationIntent::Relocate { before, .. } = &mut request.intent {
            before.parent_id = Some("shared-root".into());
        }
        let receipt = provider
            .mutate(&request, &CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(receipt, MutationReceipt::Upsert(node) if node.name == "renamed.txt"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_moves_by_exact_identity_with_a_strong_precondition() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"metadata-9\"\r\n".into();
            let mut destination = Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({"files":[],"incompleteSearch":false}),
            );
            destination.query = vec![
                ("q", "'destination-id' in parents and trashed = false"),
                ("spaces", "drive"),
                ("corpora", "user"),
                ("pageSize", "1000"),
                ("includeItemsFromAllDrives", "false"),
            ];
            let mut moved = Exchange::json(
                "PATCH",
                "/drive/v3/files/generated-id",
                200,
                named_file_at("generated-id", "destination-id", "moved.txt", "10", 6),
            );
            moved.query = vec![
                ("fields", files::FIELDS),
                ("addParents", "destination-id"),
                ("removeParents", "root-id"),
            ];
            moved.headers = vec!["if-match: \"metadata-9\"".into()];
            moved.body = Some(ExpectedBody::Json(json!({"name":"moved.txt"})));
            moved.response_headers = "ETag: \"metadata-10\"\r\n".into();
            vec![before, destination, parent_read("destination-id"), moved]
        })
        .await;
        let request = mutation_request("destination-id", "moved.txt", "\"metadata-9\"");
        let MutationReceipt::Upsert(node) = provider
            .validation_mutations()
            .mutate(&request, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("move returned no item")
        };
        assert_eq!(node.id, "generated-id");
        assert_eq!(node.parent_id.as_deref(), Some("destination-id"));
        assert_eq!(node.name, "moved.txt");
        assert_eq!(node.etag.as_deref(), Some("\"metadata-10\""));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_moves_a_folder_by_exact_identity_with_a_strong_precondition() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                named_folder_at("generated-folder-id", "root-id", "folder", "3"),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"folder-3\"\r\n".into();
            let mut destination = Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({"files":[],"incompleteSearch":false}),
            );
            destination.query = vec![("q", "'destination-id' in parents and trashed = false")];
            let mut moved = Exchange::json(
                "PATCH",
                "/drive/v3/files/generated-folder-id",
                200,
                named_folder_at("generated-folder-id", "destination-id", "moved-folder", "4"),
            );
            moved.query = vec![
                ("fields", files::FIELDS),
                ("addParents", "destination-id"),
                ("removeParents", "root-id"),
            ];
            moved.headers = vec!["if-match: \"folder-3\"".into()];
            moved.body = Some(ExpectedBody::Json(json!({"name":"moved-folder"})));
            moved.response_headers = "ETag: \"folder-4\"\r\n".into();
            vec![before, destination, parent_read("destination-id"), moved]
        })
        .await;
        let request = folder_mutation_request("destination-id", "moved-folder", "\"folder-3\"");
        let MutationReceipt::Upsert(node) = provider
            .validation_mutations()
            .mutate(&request, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("folder move returned no item")
        };
        assert_eq!(node.kind, NodeKind::Folder);
        assert_eq!(node.id, "generated-folder-id");
        assert_eq!(node.parent_id.as_deref(), Some("destination-id"));
        assert_eq!(node.name, "moved-folder");
        assert_eq!(node.etag.as_deref(), Some("\"folder-4\""));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_refuses_an_occupied_destination_before_patch() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"metadata-9\"\r\n".into();
            let mut destination = Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({
                    "files":[named_file_at("occupied-id","destination-id","MOVED.TXT","4",3)],
                    "incompleteSearch":false
                }),
            );
            destination.query = vec![("q", "'destination-id' in parents and trashed = false")];
            vec![before, destination]
        })
        .await;
        let request = mutation_request("destination-id", "moved.txt", "\"metadata-9\"");
        assert!(matches!(
            provider
                .validation_mutations()
                .mutate(&request, &CancellationToken::new())
                .await,
            Err(MutationError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_conflicts_before_destination_scan_when_the_etag_changed() {
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "10", 6),
            );
            current.query = vec![("fields", files::FIELDS)];
            current.response_headers = "ETag: \"metadata-10\"\r\n".into();
            vec![current]
        })
        .await;
        let request = mutation_request("destination-id", "moved.txt", "\"metadata-9\"");
        assert!(matches!(
            provider
                .validation_mutations()
                .mutate(&request, &CancellationToken::new())
                .await,
            Err(MutationError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_reconciles_a_lost_move_by_exact_identity() {
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file_at("generated-id", "destination-id", "moved.txt", "10", 6),
            );
            current.query = vec![("fields", files::FIELDS)];
            current.response_headers = "ETag: \"metadata-10\"\r\n".into();
            vec![current]
        })
        .await;
        let request = mutation_request("destination-id", "moved.txt", "\"metadata-9\"");
        let MutationReconciliation::Applied(MutationReceipt::Upsert(node)) = provider
            .validation_mutations()
            .reconcile_mutation(&request, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("lost move was not reconciled")
        };
        assert_eq!(node.parent_id.as_deref(), Some("destination-id"));
        assert_eq!(node.name, "moved.txt");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_reconciles_a_lost_folder_move_by_exact_identity() {
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                named_folder_at("generated-folder-id", "destination-id", "moved-folder", "4"),
            );
            current.query = vec![("fields", files::FIELDS)];
            current.response_headers = "ETag: \"folder-4\"\r\n".into();
            vec![current]
        })
        .await;
        let request = folder_mutation_request("destination-id", "moved-folder", "\"folder-3\"");
        let MutationReconciliation::Applied(MutationReceipt::Upsert(node)) = provider
            .validation_mutations()
            .reconcile_mutation(&request, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("lost folder move was not reconciled")
        };
        assert_eq!(node.kind, NodeKind::Folder);
        assert_eq!(node.id, "generated-folder-id");
        assert_eq!(node.parent_id.as_deref(), Some("destination-id"));
        assert_eq!(node.name, "moved-folder");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_reconciliation_retries_an_unchanged_source() {
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            current.query = vec![("fields", files::FIELDS)];
            current.response_headers = "ETag: \"metadata-9\"\r\n".into();
            vec![current]
        })
        .await;
        let request = mutation_request("destination-id", "moved.txt", "\"metadata-9\"");
        assert!(matches!(
            provider
                .validation_mutations()
                .reconcile_mutation(&request, &CancellationToken::new())
                .await,
            Ok(MutationReconciliation::Uncommitted)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_rejects_a_weak_etag_without_network() {
        let (provider, server) = fixture(|_| vec![]).await;
        for request in [
            mutation_request("destination-id", "moved.txt", "W/\"metadata-9\""),
            removal_request("W/\"metadata-9\""),
        ] {
            assert!(matches!(
                provider
                    .validation_mutations()
                    .mutate(&request, &CancellationToken::new())
                    .await,
                Err(MutationError::Invalid)
            ));
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_trashes_only_the_exact_conditional_file() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"metadata-9\"\r\n".into();
            let mut trashed_file = named_file("generated-id", "report.txt", "10", 6);
            trashed_file["trashed"] = true.into();
            let mut trash =
                Exchange::json("PATCH", "/drive/v3/files/generated-id", 200, trashed_file);
            trash.query = vec![("fields", files::FIELDS)];
            trash.headers = vec!["if-match: \"metadata-9\"".into()];
            trash.body = Some(ExpectedBody::Json(json!({"trashed":true})));
            vec![before, trash]
        })
        .await;
        let mutations = provider.validation_mutations();
        assert_eq!(
            mutations.deletion(),
            cirrove_core::mutation::DeletionSupport {
                recycle_bin: true,
                permanent: false
            }
        );
        assert!(matches!(
            mutations
                .mutate(
                    &removal_request("\"metadata-9\""),
                    &CancellationToken::new()
                )
                .await,
            Ok(MutationReceipt::Removed { item }) if item == "generated-id"
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_refuses_to_trash_a_nonempty_folder() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                named_folder_at("generated-folder-id", "root-id", "folder", "3"),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"folder-3\"\r\n".into();
            let mut children = Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({
                    "files":[named_file_at("child-id", "generated-folder-id", "child", "1", 1)]
                }),
            );
            children.query = vec![("q", "'generated-folder-id' in parents and trashed = false")];
            vec![before, children]
        })
        .await;
        assert!(matches!(
            provider
                .validation_mutations()
                .mutate(
                    &folder_removal_request("\"folder-3\""),
                    &CancellationToken::new()
                )
                .await,
            Err(MutationError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_checks_every_child_page_before_folder_trash() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                named_folder_at("generated-folder-id", "root-id", "folder", "3"),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"folder-3\"\r\n".into();
            let mut first_page = Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({"files":[],"nextPageToken":"next-page"}),
            );
            first_page.query = vec![("q", "'generated-folder-id' in parents and trashed = false")];
            let mut second_page = Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({
                    "files":[named_file_at("child-id", "generated-folder-id", "child", "1", 1)]
                }),
            );
            second_page.query = vec![
                ("q", "'generated-folder-id' in parents and trashed = false"),
                ("pageToken", "next-page"),
            ];
            vec![before, first_page, second_page]
        })
        .await;
        assert!(matches!(
            provider
                .validation_mutations()
                .mutate(
                    &folder_removal_request("\"folder-3\""),
                    &CancellationToken::new()
                )
                .await,
            Err(MutationError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_trashes_only_an_observed_empty_conditional_folder() {
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-folder-id",
                200,
                named_folder_at("generated-folder-id", "root-id", "folder", "3"),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"folder-3\"\r\n".into();
            let mut children = Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({"files":[],"incompleteSearch":false}),
            );
            children.query = vec![("q", "'generated-folder-id' in parents and trashed = false")];
            let mut trashed = named_folder_at("generated-folder-id", "root-id", "folder", "4");
            trashed["trashed"] = true.into();
            let mut trash =
                Exchange::json("PATCH", "/drive/v3/files/generated-folder-id", 200, trashed);
            trash.query = vec![("fields", files::FIELDS)];
            trash.headers = vec!["if-match: \"folder-3\"".into()];
            trash.body = Some(ExpectedBody::Json(json!({"trashed":true})));
            vec![before, children, trash]
        })
        .await;
        assert!(matches!(
            provider
                .validation_mutations()
                .mutate(
                    &folder_removal_request("\"folder-3\""),
                    &CancellationToken::new()
                )
                .await,
            Ok(MutationReceipt::Removed { item }) if item == "generated-folder-id"
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_reconciles_an_exact_trashed_item() {
        let (provider, server) = fixture(|_| {
            let mut trashed_file = named_file("generated-id", "report.txt", "10", 6);
            trashed_file["trashed"] = true.into();
            let mut current =
                Exchange::json("GET", "/drive/v3/files/generated-id", 200, trashed_file);
            current.query = vec![("fields", files::FIELDS)];
            vec![current]
        })
        .await;
        assert!(matches!(
            provider
                .validation_mutations()
                .reconcile_mutation(
                    &removal_request("\"metadata-9\""),
                    &CancellationToken::new()
                )
                .await,
            Ok(MutationReconciliation::Applied(MutationReceipt::Removed { item }))
                if item == "generated-id"
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_reconciles_an_exact_trashed_folder() {
        let (provider, server) = fixture(|_| {
            let mut trashed = named_folder_at("generated-folder-id", "root-id", "folder", "4");
            trashed["trashed"] = true.into();
            let mut current =
                Exchange::json("GET", "/drive/v3/files/generated-folder-id", 200, trashed);
            current.query = vec![("fields", files::FIELDS)];
            vec![current]
        })
        .await;
        assert!(matches!(
            provider
                .validation_mutations()
                .reconcile_mutation(
                    &folder_removal_request("\"folder-3\""),
                    &CancellationToken::new()
                )
                .await,
            Ok(MutationReconciliation::Applied(MutationReceipt::Removed { item }))
                if item == "generated-folder-id"
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn validation_mutation_does_not_treat_a_missing_file_as_confirmed_removal() {
        let (provider, server) = fixture(|_| {
            let mut missing = Exchange::json("GET", "/drive/v3/files/generated-id", 404, json!({}));
            missing.query = vec![("fields", files::FIELDS)];
            vec![missing]
        })
        .await;
        assert!(matches!(
            provider
                .validation_mutations()
                .reconcile_mutation(
                    &removal_request("\"metadata-9\""),
                    &CancellationToken::new()
                )
                .await,
            Ok(MutationReconciliation::Indeterminate)
        ));
        server.await.unwrap();
    }

    fn content_probe_exchanges(
        accepted: &[u8],
        stale: &[u8],
        stale_rejected: bool,
    ) -> Vec<Exchange> {
        let mut before = Exchange::json(
            "GET",
            "/drive/v3/files/generated-id",
            200,
            named_file("generated-id", "renamed.txt", "10", 6),
        );
        before.query = vec![("fields", files::FIELDS)];
        before.response_headers = "ETag: \"content-10\"\r\n".into();

        let mut update = Exchange::json(
            "PATCH",
            "/upload/drive/v3/files/generated-id",
            200,
            named_file("generated-id", "renamed.txt", "11", accepted.len()),
        );
        update.query = vec![("uploadType", "media"), ("fields", files::FIELDS)];
        update.headers = vec![
            "if-match: \"content-10\"".into(),
            "content-type: application/octet-stream".into(),
        ];
        update.body = Some(ExpectedBody::Bytes(accepted.to_vec()));

        let mut stale_update = if stale_rejected {
            Exchange::json(
                "PATCH",
                "/upload/drive/v3/files/generated-id",
                412,
                json!({}),
            )
        } else {
            Exchange::json(
                "PATCH",
                "/upload/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", "12", stale.len()),
            )
        };
        stale_update.query = vec![("uploadType", "media"), ("fields", files::FIELDS)];
        stale_update.headers = vec![
            "if-match: \"content-10\"".into(),
            "content-type: application/octet-stream".into(),
        ];
        stale_update.body = Some(ExpectedBody::Bytes(stale.to_vec()));

        let (final_bytes, final_version) = if stale_rejected {
            (accepted, "11")
        } else {
            (stale, "12")
        };
        let final_metadata = || {
            let mut exchange = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file(
                    "generated-id",
                    "renamed.txt",
                    final_version,
                    final_bytes.len(),
                ),
            );
            exchange.query = vec![("fields", files::FIELDS)];
            exchange
        };
        let mut content = Exchange::json("GET", "/drive/v3/files/generated-id", 206, json!({}));
        content.query = vec![("alt", "media")];
        content.headers = vec![format!("range: bytes=0-{}", final_bytes.len() - 1)];
        content.response_headers = format!(
            "Content-Range: bytes 0-{}/{}\r\n",
            final_bytes.len() - 1,
            final_bytes.len()
        );
        content.response_body = final_bytes.to_vec();
        vec![
            before,
            update,
            stale_update,
            final_metadata(),
            final_metadata(),
            content,
            final_metadata(),
        ]
    }

    #[tokio::test]
    async fn content_probe_updates_once_and_rejects_the_now_stale_etag() {
        let accepted = b"accepted replacement";
        let stale = b"stale replacement must not win";
        let (provider, server) = fixture(|_| content_probe_exchanges(accepted, stale, true)).await;
        let plan = provider
            .prepare_content_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "renamed.txt",
                accepted,
                stale,
            )
            .unwrap();
        let result = provider
            .probe_content_precondition(
                &scope(),
                &plan,
                accepted.to_vec(),
                stale.to_vec(),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(true));
        let ContentPreconditionProbe::Tested {
            final_size,
            final_sha256,
            ..
        } = result
        else {
            panic!("strong ETag was not tested")
        };
        assert_eq!(final_size, accepted.len() as u64);
        assert_eq!(final_sha256, hex::encode(Sha256::digest(accepted)));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn content_probe_reports_when_drive_accepts_the_stale_etag() {
        let accepted = b"accepted replacement";
        let stale = b"stale replacement wins";
        let (provider, server) = fixture(|_| content_probe_exchanges(accepted, stale, false)).await;
        let plan = provider
            .prepare_content_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "renamed.txt",
                accepted,
                stale,
            )
            .unwrap();
        let result = provider
            .probe_content_precondition(
                &scope(),
                &plan,
                accepted.to_vec(),
                stale.to_vec(),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(false));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn content_probe_does_not_mutate_without_a_strong_etag() {
        let accepted = b"accepted replacement";
        let stale = b"stale replacement";
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", "10", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            vec![before]
        })
        .await;
        let plan = provider
            .prepare_content_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "renamed.txt",
                accepted,
                stale,
            )
            .unwrap();
        let result = provider
            .probe_content_precondition(
                &scope(),
                &plan,
                accepted.to_vec(),
                stale.to_vec(),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), None);
        server.await.unwrap();
    }

    fn resumable_start(
        address: std::net::SocketAddr,
        session: &'static str,
        etag: &str,
        size: usize,
    ) -> Exchange {
        let mut start = Exchange::json(
            "PATCH",
            "/upload/drive/v3/files/generated-id",
            200,
            json!({}),
        );
        start.query = vec![("uploadType", "resumable"), ("fields", files::FIELDS)];
        start.headers = vec![
            format!("if-match: {etag}"),
            "x-upload-content-type: application/octet-stream".into(),
            format!("x-upload-content-length: {size}"),
        ];
        start.body = Some(ExpectedBody::Json(json!({})));
        start.response_body.clear();
        start.response_headers =
            format!("Location: http://{address}/upload/drive/v3/files?upload_id={session}\r\n");
        start
    }

    fn resumable_uploads(session: &'static str, bytes: &[u8], version: &str) -> Vec<Exchange> {
        let split = PART_SIZE as usize;
        let mut first = Exchange::json("PUT", "/upload/drive/v3/files", 308, json!({}));
        first.query = vec![("upload_id", session)];
        first.authorized = false;
        first.headers = vec![format!(
            "content-range: bytes 0-{}/{size}",
            split - 1,
            size = bytes.len()
        )];
        first.body = Some(ExpectedBody::Bytes(bytes[..split].to_vec()));
        first.response_body.clear();
        first.response_headers = format!("Range: bytes=0-{}\r\n", split - 1);

        let mut final_part = Exchange::json(
            "PUT",
            "/upload/drive/v3/files",
            200,
            named_file("generated-id", "renamed.txt", version, bytes.len()),
        );
        final_part.query = vec![("upload_id", session)];
        final_part.authorized = false;
        final_part.headers = vec![format!(
            "content-range: bytes {split}-{}/{size}",
            bytes.len() - 1,
            size = bytes.len()
        )];
        final_part.body = Some(ExpectedBody::Bytes(bytes[split..].to_vec()));
        vec![first, final_part]
    }

    fn resumable_readback(bytes: &[u8], version: &'static str) -> Vec<Exchange> {
        let metadata = || {
            let mut exchange = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", version, bytes.len()),
            );
            exchange.query = vec![("fields", files::FIELDS)];
            exchange
        };
        let mut result = vec![metadata()];
        let mut offset = 0;
        while offset < bytes.len() {
            let end = (offset + 4 * 1024 * 1024).min(bytes.len());
            result.push(metadata());
            let mut content = Exchange::json("GET", "/drive/v3/files/generated-id", 206, json!({}));
            content.query = vec![("alt", "media")];
            content.headers = vec![format!("range: bytes={offset}-{}", end - 1)];
            content.response_headers = format!(
                "Content-Range: bytes {offset}-{}/{total}\r\n",
                end - 1,
                total = bytes.len()
            );
            content.response_body = bytes[offset..end].to_vec();
            result.push(content);
            result.push(metadata());
            offset = end;
        }
        result
    }

    fn resumable_probe_exchanges(
        address: std::net::SocketAddr,
        accepted: &[u8],
        stale: &[u8],
        stale_rejected: bool,
    ) -> Vec<Exchange> {
        let mut before = Exchange::json(
            "GET",
            "/drive/v3/files/generated-id",
            200,
            named_file("generated-id", "renamed.txt", "10", 6),
        );
        before.query = vec![("fields", files::FIELDS)];
        before.response_headers = "ETag: \"resumable-10\"\r\n".into();
        let mut result = vec![
            before,
            resumable_start(address, "CURRENT", "\"resumable-10\"", accepted.len()),
        ];
        result.extend(resumable_uploads("CURRENT", accepted, "11"));
        if stale_rejected {
            let mut stale_start = Exchange::json(
                "PATCH",
                "/upload/drive/v3/files/generated-id",
                412,
                json!({}),
            );
            stale_start.query = vec![("uploadType", "resumable"), ("fields", files::FIELDS)];
            stale_start.headers = vec![
                "if-match: \"resumable-10\"".into(),
                "x-upload-content-type: application/octet-stream".into(),
                format!("x-upload-content-length: {}", stale.len()),
            ];
            stale_start.body = Some(ExpectedBody::Json(json!({})));
            result.push(stale_start);
            result.extend(resumable_readback(accepted, "11"));
        } else {
            result.push(resumable_start(
                address,
                "STALE",
                "\"resumable-10\"",
                stale.len(),
            ));
            result.extend(resumable_uploads("STALE", stale, "12"));
            result.extend(resumable_readback(stale, "12"));
        }
        result
    }

    #[tokio::test]
    async fn resumable_probe_uploads_multiple_ranges_and_rejects_the_stale_etag() {
        let accepted = vec![0x52; PART_SIZE as usize + 29];
        let stale = vec![0x53; PART_SIZE as usize + 31];
        let (provider, server) =
            fixture(|address| resumable_probe_exchanges(address, &accepted, &stale, true)).await;
        let plan = provider
            .prepare_resumable_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "renamed.txt",
                &accepted,
                &stale,
            )
            .unwrap();
        let result = provider
            .probe_resumable_precondition(
                &scope(),
                &plan,
                accepted.clone(),
                stale,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(true));
        let ResumablePreconditionProbe::Tested {
            final_size,
            final_sha256,
            ..
        } = result
        else {
            panic!("strong ETag was not tested")
        };
        assert_eq!(final_size, accepted.len() as u64);
        assert_eq!(final_sha256, hex::encode(Sha256::digest(&accepted)));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn resumable_probe_reports_when_drive_accepts_the_stale_etag() {
        let accepted = vec![0x52; PART_SIZE as usize + 29];
        let stale = vec![0x53; PART_SIZE as usize + 31];
        let (provider, server) =
            fixture(|address| resumable_probe_exchanges(address, &accepted, &stale, false)).await;
        let plan = provider
            .prepare_resumable_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "renamed.txt",
                &accepted,
                &stale,
            )
            .unwrap();
        let result = provider
            .probe_resumable_precondition(
                &scope(),
                &plan,
                accepted,
                stale,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(false));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn resumable_probe_accepts_a_session_but_rejects_stale_finalization() {
        let accepted = vec![0x52; PART_SIZE as usize + 29];
        let stale = vec![0x53; PART_SIZE as usize + 31];
        let (provider, server) = fixture(|address| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", "10", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"resumable-10\"\r\n".into();
            let mut exchanges = vec![
                before,
                resumable_start(address, "CURRENT", "\"resumable-10\"", accepted.len()),
            ];
            exchanges.extend(resumable_uploads("CURRENT", &accepted, "11"));
            exchanges.push(resumable_start(
                address,
                "STALE",
                "\"resumable-10\"",
                stale.len(),
            ));
            let mut stale_uploads = resumable_uploads("STALE", &stale, "12");
            let finalization = stale_uploads.last_mut().unwrap();
            finalization.status = 412;
            finalization.response_body = serde_json::to_vec(&json!({})).unwrap();
            exchanges.extend(stale_uploads);
            exchanges.extend(resumable_readback(&accepted, "11"));
            exchanges
        })
        .await;
        let plan = provider
            .prepare_resumable_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "renamed.txt",
                &accepted,
                &stale,
            )
            .unwrap();
        let result = provider
            .probe_resumable_precondition(
                &scope(),
                &plan,
                accepted,
                stale,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), Some(true));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn resumable_probe_does_not_start_a_session_without_a_strong_etag() {
        let accepted = vec![0x52; 5 * 1024 * 1024 + 1];
        let stale = vec![0x53; 5 * 1024 * 1024 + 2];
        let (provider, server) = fixture(|_| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "renamed.txt", "10", 6),
            );
            before.query = vec![("fields", files::FIELDS)];
            vec![before]
        })
        .await;
        let plan = provider
            .prepare_resumable_precondition_probe(
                &scope(),
                "generated-id",
                "root-id",
                "renamed.txt",
                &accepted,
                &stale,
            )
            .unwrap();
        let result = provider
            .probe_resumable_precondition(
                &scope(),
                &plan,
                accepted,
                stale,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.stale_rejected(), None);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn an_empty_file_uses_the_prepared_identity_without_a_session() {
        let generated = "generated-id";
        let (provider, server) = fixture(|_| {
            let generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            let missing = Exchange::json("GET", "/drive/v3/files/generated-id", 404, json!({}));
            let mut create = Exchange::json("POST", "/drive/v3/files", 200, file(generated, 0));
            create.query = vec![("fields", files::FIELDS)];
            create.body = Some(ExpectedBody::Json(metadata(generated)));
            vec![generate, missing, parent_read("root-id"), create]
        })
        .await;
        let request = request(b"");
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("missing prepared ID")
        };
        let UploadStep::Complete(node) = provider
            .inspect_upload(&request, &prepared, &cancel)
            .await
            .unwrap()
        else {
            panic!("empty file did not complete")
        };
        assert_eq!((node.id.as_str(), node.size), (generated, 0));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn replacement_uses_a_durable_target_and_conditional_resumable_session() {
        let bytes = b"abcdef";
        let (provider, server) = fixture(|address| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "10", 3),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"old-10\"\r\n".into();
            let mut start = Exchange::json(
                "PATCH",
                "/upload/drive/v3/files/generated-id",
                200,
                json!({}),
            );
            start.query = vec![("uploadType", "resumable"), ("fields", files::FIELDS)];
            start.headers = vec![
                "if-match: \"old-10\"".into(),
                "x-upload-content-type: application/octet-stream".into(),
                "x-upload-content-length: 6".into(),
            ];
            start.body = Some(ExpectedBody::Json(json!({})));
            start.response_body.clear();
            start.response_headers = format!(
                "Location: http://{address}/upload/drive/v3/files?upload_id=REPLACEMENT\r\n"
            );
            let mut upload = Exchange::json(
                "PUT",
                "/upload/drive/v3/files",
                200,
                named_file("generated-id", "report.txt", "11", bytes.len()),
            );
            upload.query = vec![("upload_id", "REPLACEMENT")];
            upload.authorized = false;
            upload.headers = vec!["content-range: bytes 0-5/6".into()];
            upload.body = Some(ExpectedBody::Bytes(bytes.to_vec()));
            upload.response_headers = "ETag: \"new-11\"\r\n".into();
            vec![before, start, upload]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "\"old-10\"".into(),
            },
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        };
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("replacement target was not persisted first")
        };
        assert!(prepared.expose_secret().contains("generated-id"));
        let UploadStep::Continue(progress) = provider
            .inspect_upload(&request, &prepared, &cancel)
            .await
            .unwrap()
        else {
            panic!("replacement session did not request content")
        };
        let UploadStep::Complete(node) = provider
            .upload_part(&request, &progress.checkpoint, 0, bytes.to_vec(), &cancel)
            .await
            .unwrap()
        else {
            panic!("replacement did not complete")
        };
        assert_eq!(node.id, "generated-id");
        assert_eq!(node.etag.as_deref(), Some("\"new-11\""));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn replacement_conflicts_before_starting_a_session_when_the_etag_changed() {
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "12", 3),
            );
            current.query = vec![("fields", files::FIELDS)];
            current.response_headers = "ETag: \"newer-12\"\r\n".into();
            vec![current]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "\"old-10\"".into(),
            },
            size: 6,
            sha256: hex::encode(Sha256::digest(b"abcdef")),
        };
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("replacement target was not prepared")
        };
        assert!(matches!(
            provider.inspect_upload(&request, &prepared, &cancel).await,
            Err(UploadError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn versioned_replacement_resolves_a_v2_etag_and_returns_the_new_version() {
        let bytes = b"abcdef";
        let (provider, server) = fixture(|address| {
            let v2_current = || {
                let mut exchange = Exchange::json(
                    "GET",
                    "/drive/v2/files/generated-id",
                    200,
                    v2_content_file("report.txt", "9", "\"v2-9\"", 3),
                );
                exchange.query = vec![("fields", V2_FIELDS)];
                exchange
            };
            let mut v3_current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 3),
            );
            v3_current.query = vec![("fields", files::FIELDS)];
            let mut start = Exchange::json(
                "PUT",
                "/upload/drive/v2/files/generated-id",
                200,
                json!({}),
            );
            start.query = vec![("uploadType", "resumable"), ("fields", V2_FIELDS)];
            start.headers = vec![
                "if-match: \"v2-9\"".into(),
                "x-upload-content-type: application/octet-stream".into(),
                "x-upload-content-length: 6".into(),
            ];
            start.body = Some(ExpectedBody::Json(json!({})));
            start.response_body.clear();
            start.response_headers = format!(
                "Location: http://{address}/upload/drive/v2/files/generated-id?upload_id=VERSIONED\r\n"
            );
            let mut upload = Exchange::json(
                "PUT",
                "/upload/drive/v2/files/generated-id",
                200,
                v2_content_file("report.txt", "10", "\"v2-10\"", bytes.len()),
            );
            upload.query = vec![("upload_id", "VERSIONED")];
            upload.authorized = false;
            upload.headers = vec![
                "content-range: bytes 0-5/6".into(),
                "content-type: application/octet-stream".into(),
            ];
            upload.body = Some(ExpectedBody::Bytes(bytes.to_vec()));
            let mut v3_updated = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "10", bytes.len()),
            );
            v3_updated.query = vec![("fields", files::FIELDS)];
            let mut v3_lagging = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "9", 3),
            );
            v3_lagging.query = vec![("fields", files::FIELDS)];
            vec![
                v2_current(),
                v3_current,
                v2_current(),
                start,
                upload,
                v3_lagging,
                v3_updated,
            ]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "google-version:9".into(),
            },
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        };
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("replacement target was not prepared")
        };
        let UploadStep::Continue(progress) = provider
            .inspect_upload(&request, &prepared, &cancel)
            .await
            .unwrap()
        else {
            panic!("versioned replacement session did not start")
        };
        let UploadStep::Complete(node) = provider
            .upload_part(&request, &progress.checkpoint, 0, bytes.to_vec(), &cancel)
            .await
            .unwrap()
        else {
            panic!("versioned replacement did not complete")
        };
        assert_eq!(node.id, "generated-id");
        assert_eq!(node.etag.as_deref(), Some("google-version:10"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn versioned_replacement_conflicts_before_mutation_when_the_version_changed() {
        let (provider, server) = fixture(|_| {
            let mut current = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2_content_file("report.txt", "10", "\"v2-10\"", 3),
            );
            current.query = vec![("fields", V2_FIELDS)];
            let mut v3_current = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "10", 3),
            );
            v3_current.query = vec![("fields", files::FIELDS)];
            vec![current, v3_current]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "google-version:9".into(),
            },
            size: 6,
            sha256: hex::encode(Sha256::digest(b"abcdef")),
        };
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("replacement target was not prepared")
        };
        assert!(matches!(
            provider.inspect_upload(&request, &prepared, &cancel).await,
            Err(UploadError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn replacement_rejects_weak_and_malformed_preconditions_without_network() {
        let (provider, server) = fixture(|_| vec![]).await;
        for etag in [
            "etag",
            "W/\"weak\"",
            "\"line\nfeed\"",
            "google-version:",
            "google-version:not-a-number",
        ] {
            let payload: &[u8] = b"abcdef";
            let request = UploadRequest {
                representation: Default::default(),
                scope: scope(),
                intent: UploadIntent::Replace {
                    item: "generated-id".into(),
                    expected_etag: etag.into(),
                },
                size: payload.len() as u64,
                sha256: hex::encode(Sha256::digest(payload)),
            };
            assert!(matches!(
                provider
                    .begin_upload(&request, &CancellationToken::new())
                    .await,
                Err(UploadError::Invalid)
            ));
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn replacement_maps_a_final_precondition_failure_to_conflict() {
        let bytes = b"abcdef";
        let (provider, server) = fixture(|address| {
            let mut before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                named_file("generated-id", "report.txt", "10", 3),
            );
            before.query = vec![("fields", files::FIELDS)];
            before.response_headers = "ETag: \"old-10\"\r\n".into();
            let mut start = resumable_start(address, "REPLACEMENT", "\"old-10\"", bytes.len());
            start.body = Some(ExpectedBody::Json(json!({})));
            let mut rejected = Exchange::json("PUT", "/upload/drive/v3/files", 412, json!({}));
            rejected.query = vec![("upload_id", "REPLACEMENT")];
            rejected.authorized = false;
            rejected.headers = vec!["content-range: bytes 0-5/6".into()];
            rejected.body = Some(ExpectedBody::Bytes(bytes.to_vec()));
            vec![before, start, rejected]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "\"old-10\"".into(),
            },
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        };
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("replacement target was not prepared")
        };
        let UploadStep::Continue(progress) = provider
            .inspect_upload(&request, &prepared, &cancel)
            .await
            .unwrap()
        else {
            panic!("replacement session did not start")
        };
        assert!(matches!(
            provider
                .upload_part(&request, &progress.checkpoint, 0, bytes.to_vec(), &cancel)
                .await,
            Err(UploadError::Conflict)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn replacement_reconciliation_hashes_the_exact_item_after_a_lost_response() {
        let bytes = b"abcdef";
        let (provider, server) = fixture(|_| {
            let metadata = || {
                let mut exchange = Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    named_file("generated-id", "report.txt", "11", bytes.len()),
                );
                exchange.query = vec![("fields", files::FIELDS)];
                exchange
            };
            let mut exact = metadata();
            exact.response_headers = "ETag: \"new-11\"\r\n".into();
            let mut content = Exchange::json("GET", "/drive/v3/files/generated-id", 206, json!({}));
            content.query = vec![("alt", "media")];
            content.headers = vec!["range: bytes=0-5".into()];
            content.response_headers = "Content-Range: bytes 0-5/6\r\n".into();
            content.response_body = bytes.to_vec();
            vec![exact, metadata(), content, metadata()]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "\"old-10\"".into(),
            },
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        };
        let UploadStep::Prepared(prepared) = provider
            .begin_upload(&request, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("replacement target was not prepared")
        };
        let Reconciliation::Committed(node) = provider
            .reconcile_upload(&request, Some(&prepared), &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("lost replacement success was not reconciled")
        };
        assert_eq!(node.id, "generated-id");
        assert_eq!(node.etag.as_deref(), Some("\"new-11\""));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn versioned_replacement_reconciliation_waits_for_v3_then_hashes_exact_bytes() {
        let bytes = b"abcdef";
        let (provider, server) = fixture(|_| {
            let mut v2 = Exchange::json(
                "GET",
                "/drive/v2/files/generated-id",
                200,
                v2_content_file("report.txt", "10", "\"v2-10\"", bytes.len()),
            );
            v2.query = vec![("fields", V2_FIELDS)];
            let metadata = |version: &'static str, size: usize| {
                let mut exchange = Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    named_file("generated-id", "report.txt", version, size),
                );
                exchange.query = vec![("fields", files::FIELDS)];
                exchange
            };
            let mut content = Exchange::json("GET", "/drive/v3/files/generated-id", 206, json!({}));
            content.query = vec![("alt", "media")];
            content.headers = vec!["range: bytes=0-5".into()];
            content.response_headers = "Content-Range: bytes 0-5/6\r\n".into();
            content.response_body = bytes.to_vec();
            vec![
                v2,
                metadata("9", 3),
                metadata("10", bytes.len()),
                metadata("10", bytes.len()),
                content,
                metadata("10", bytes.len()),
            ]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "generated-id".into(),
                expected_etag: "google-version:9".into(),
            },
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        };
        let checkpoint = provider
            .prepared_checkpoint(&request, "generated-id".into())
            .unwrap();
        let Reconciliation::Committed(node) = provider
            .reconcile_upload(&request, Some(&checkpoint), &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("versioned replacement was not reconciled")
        };
        assert_eq!(node.etag.as_deref(), Some("google-version:10"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_gone_session_returns_to_the_same_prepared_identity_without_its_old_url() {
        let generated = "generated-id";
        let bytes = b"abcdef";
        let (provider, server) = fixture(|address| {
            let mut generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            generate.query = vec![("count", "1")];
            let missing1 = Exchange::json("GET", "/drive/v3/files/generated-id", 404, json!({}));
            let mut start1 = Exchange::json("POST", "/upload/drive/v3/files", 200, json!({}));
            start1.body = Some(ExpectedBody::Json(metadata(generated)));
            start1.response_body.clear();
            start1.response_headers = format!(
                "Location: http://{address}/upload/drive/v3/files?upload_id=PRIVATE-ONE\r\n"
            );
            let mut gone = Exchange::json("PUT", "/upload/drive/v3/files", 404, json!({}));
            gone.query = vec![("upload_id", "PRIVATE-ONE")];
            gone.authorized = false;
            gone.headers = vec!["content-range: bytes */6".into()];
            gone.body = Some(ExpectedBody::Bytes(vec![]));
            let missing2 = Exchange::json("GET", "/drive/v3/files/generated-id", 404, json!({}));
            let mut start2 = Exchange::json("POST", "/upload/drive/v3/files", 200, json!({}));
            start2.body = Some(ExpectedBody::Json(metadata(generated)));
            start2.response_body.clear();
            start2.response_headers = format!(
                "Location: http://{address}/upload/drive/v3/files?upload_id=PRIVATE-TWO\r\n"
            );
            vec![
                generate,
                missing1,
                parent_read("root-id"),
                start1,
                gone,
                missing2,
                parent_read("root-id"),
                start2,
            ]
        })
        .await;
        let request = request(bytes);
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("missing prepared ID")
        };
        let UploadStep::Continue(session) = provider
            .inspect_upload(&request, &prepared, &cancel)
            .await
            .unwrap()
        else {
            panic!("missing first session")
        };
        let UploadStep::Prepared(restarted) = provider
            .inspect_upload(&request, &session.checkpoint, &cancel)
            .await
            .unwrap()
        else {
            panic!("gone session did not retain its identity")
        };
        assert!(restarted.expose_secret().contains(generated));
        assert!(!restarted.expose_secret().contains("PRIVATE-ONE"));
        let UploadStep::Continue(second) = provider
            .inspect_upload(&request, &restarted, &cancel)
            .await
            .unwrap()
        else {
            panic!("same identity did not start a replacement session")
        };
        assert!(second.checkpoint.expose_secret().contains("PRIVATE-TWO"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn every_non_throttle_session_4xx_restarts_with_the_same_identity() {
        for status in [400, 401, 403, 404, 408, 409, 410, 412, 416] {
            let (provider, server) = fixture(move |_| {
                let mut reply = Exchange::json("PUT", "/upload/drive/v3/files", status, json!({}));
                reply.query = vec![("upload_id", "PRIVATE-SESSION")];
                reply.authorized = false;
                reply.headers = vec!["content-range: bytes */6".into()];
                reply.body = Some(ExpectedBody::Bytes(vec![]));
                vec![reply]
            })
            .await;
            let request = request(b"abcdef");
            let session = SavedUpload::Session {
                version: 1,
                request: request.clone(),
                id: "generated-id".into(),
                url: format!(
                    "{}/upload/drive/v3/files?upload_id=PRIVATE-SESSION",
                    provider.endpoint.origin().ascii_serialization()
                ),
                offset: 0,
                length: 6,
            };
            let checkpoint = SecretString::from(serde_json::to_string(&session).unwrap());
            let UploadStep::Prepared(prepared) = provider
                .inspect_upload(&request, &checkpoint, &CancellationToken::new())
                .await
                .unwrap()
            else {
                panic!("session HTTP {status} did not restart")
            };
            assert!(prepared.expose_secret().contains("generated-id"));
            assert!(!prepared.expose_secret().contains("PRIVATE-SESSION"));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn session_rate_limiting_keeps_the_session_for_later_inspection() {
        let (provider, server) = fixture(|_| {
            let mut reply = Exchange::json("PUT", "/upload/drive/v3/files", 429, json!({}));
            reply.query = vec![("upload_id", "PRIVATE-SESSION")];
            reply.authorized = false;
            reply.headers = vec!["content-range: bytes */6".into()];
            reply.body = Some(ExpectedBody::Bytes(vec![]));
            reply.response_headers = "Retry-After: 1\r\n".into();
            vec![reply]
        })
        .await;
        let request = request(b"abcdef");
        let session = SavedUpload::Session {
            version: 1,
            request: request.clone(),
            id: "generated-id".into(),
            url: format!(
                "{}/upload/drive/v3/files?upload_id=PRIVATE-SESSION",
                provider.endpoint.origin().ascii_serialization()
            ),
            offset: 0,
            length: 6,
        };
        let checkpoint = SecretString::from(serde_json::to_string(&session).unwrap());
        assert!(matches!(
            provider
                .inspect_upload(&request, &checkpoint, &CancellationToken::new())
                .await,
            Err(UploadError::Provider(ProviderError::Throttled(_)))
        ));
        assert!(checkpoint.expose_secret().contains("PRIVATE-SESSION"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn status_uses_the_exact_server_offset_even_when_an_interrupted_chunk_is_partial() {
        let size = 20_000_000_u64;
        let (provider, server) = fixture(|_| {
            let mut status = Exchange::json("PUT", "/upload/drive/v3/files", 308, json!({}));
            status.query = vec![("upload_id", "PRIVATE-SESSION")];
            status.authorized = false;
            status.headers = vec![format!("content-range: bytes */{size}")];
            status.body = Some(ExpectedBody::Bytes(vec![]));
            status.response_headers = "Range: bytes=0-42\r\n".into();
            vec![status]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Create {
                parent: "root-id".into(),
                name: "report.txt".into(),
            },
            size,
            sha256: "0".repeat(64),
        };
        let session = SavedUpload::Session {
            version: 1,
            request: request.clone(),
            id: "generated-id".into(),
            url: format!(
                "{}/upload/drive/v3/files?upload_id=PRIVATE-SESSION",
                provider.endpoint.origin().ascii_serialization()
            ),
            offset: 0,
            length: PART_SIZE,
        };
        let checkpoint = SecretString::from(serde_json::to_string(&session).unwrap());
        let UploadStep::Continue(progress) = provider
            .inspect_upload(&request, &checkpoint, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("status did not return a range")
        };
        assert_eq!(progress.offset, 43);
        assert_eq!(progress.length, PART_SIZE);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_chunk_reply_cannot_advance_past_the_bytes_that_were_sent() {
        let size = ALIGNMENT + 10;
        let bytes = vec![b'x'; ALIGNMENT as usize];
        let (provider, server) = fixture(|_| {
            let mut reply = Exchange::json("PUT", "/upload/drive/v3/files", 308, json!({}));
            reply.query = vec![("upload_id", "PRIVATE-SESSION")];
            reply.authorized = false;
            reply.headers = vec![format!("content-range: bytes 0-{}/{size}", ALIGNMENT - 1)];
            reply.body = Some(ExpectedBody::Bytes(bytes.clone()));
            reply.response_headers = format!("Range: bytes=0-{ALIGNMENT}\r\n");
            vec![reply]
        })
        .await;
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Create {
                parent: "root-id".into(),
                name: "report.txt".into(),
            },
            size,
            sha256: "0".repeat(64),
        };
        let session = SavedUpload::Session {
            version: 1,
            request: request.clone(),
            id: "generated-id".into(),
            url: format!(
                "{}/upload/drive/v3/files?upload_id=PRIVATE-SESSION",
                provider.endpoint.origin().ascii_serialization()
            ),
            offset: 0,
            length: ALIGNMENT as u32,
        };
        let checkpoint = SecretString::from(serde_json::to_string(&session).unwrap());
        assert!(matches!(
            provider
                .upload_part(&request, &checkpoint, 0, bytes, &CancellationToken::new())
                .await,
            Err(UploadError::Uncertain)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn reconciliation_reads_back_the_exact_generated_identity_and_hash() {
        let generated = "generated-id";
        let bytes = b"abcdef";
        let (provider, server) = fixture(|_| {
            let mut generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            generate.query = vec![("count", "1")];
            let receipt = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                file(generated, bytes.len()),
            );
            let before = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                file(generated, bytes.len()),
            );
            let mut content = Exchange::json("GET", "/drive/v3/files/generated-id", 206, json!({}));
            content.query = vec![("alt", "media")];
            content.headers = vec!["range: bytes=0-5".into()];
            content.response_headers = "Content-Range: bytes 0-5/6\r\n".into();
            content.response_body = bytes.to_vec();
            let after = Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                file(generated, bytes.len()),
            );
            vec![generate, receipt, before, content, after]
        })
        .await;
        let request = request(bytes);
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("missing prepared ID")
        };
        let Reconciliation::Committed(node) = provider
            .reconcile_upload(&request, Some(&prepared), &cancel)
            .await
            .unwrap()
        else {
            panic!("exact content was not reconciled")
        };
        assert_eq!(node.id, generated);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_foreign_session_location_is_rejected_without_following_it() {
        let generated = "generated-id";
        let (provider, server) = fixture(|_| {
            let generate = Exchange::json(
                "GET",
                "/drive/v3/files/generateIds",
                200,
                json!({"ids":[generated],"space":"drive","kind":"drive#generatedIds"}),
            );
            let missing = Exchange::json("GET", "/drive/v3/files/generated-id", 404, json!({}));
            let mut start = Exchange::json("POST", "/upload/drive/v3/files", 200, json!({}));
            start.body = Some(ExpectedBody::Json(metadata(generated)));
            start.response_body.clear();
            start.response_headers =
                "Location: https://evil.invalid/upload/drive/v3/files?private=session\r\n".into();
            vec![generate, missing, parent_read("root-id"), start]
        })
        .await;
        let request = request(b"abcdef");
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(prepared) =
            provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("missing prepared ID")
        };
        assert!(matches!(
            provider.inspect_upload(&request, &prepared, &cancel).await,
            Err(UploadError::Provider(ProviderError::Protocol(_)))
        ));
        server.await.unwrap();
    }
    #[tokio::test]
    async fn package_archive_is_refused_before_any_ordinary_upload_request() {
        let (provider, server) = fixture(|_| vec![]).await;
        let mut request = request(b"x");
        request.representation = cirrove_core::upload::UploadRepresentation::PackageArchive {
            expected_root: "Source.pages".into(),
            semantic: cirrove_core::upload::PackageSemanticIdentity {
                version: 1,
                sha256: "a".repeat(64),
                entries: 1,
                files: 1,
                expanded_bytes: 1,
            },
        };
        let cancel = CancellationToken::new();
        let checkpoint = SecretString::from("not-a-provider-session");
        assert!(matches!(
            provider.begin_upload(&request, &cancel).await,
            Err(UploadError::Unsupported(_))
        ));
        assert!(matches!(
            provider
                .inspect_upload(&request, &checkpoint, &cancel)
                .await,
            Err(UploadError::Unsupported(_))
        ));
        assert!(matches!(
            provider
                .upload_part(&request, &checkpoint, 0, b"x".to_vec(), &cancel)
                .await,
            Err(UploadError::Unsupported(_))
        ));
        assert!(matches!(
            provider.commit_upload(&request, &checkpoint, &cancel).await,
            Err(UploadError::Unsupported(_))
        ));
        assert!(matches!(
            provider.reconcile_upload(&request, None, &cancel).await,
            Err(UploadError::Unsupported(_))
        ));
        server.await.unwrap();
    }
}
