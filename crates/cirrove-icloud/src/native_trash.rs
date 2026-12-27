//! Journal-bound recoverable removal of an exact native PACKAGE revision.
//! This adapter is not a filesystem/public admission API. Possibly dispatched
//! operations are inspect-only forever; absence never proves removal.
use crate::write_staging::WriteStagingFile;
use crate::{ICloudReadSession, PackageSemanticIdentity, SealedSessionVault};
use async_trait::async_trait;
use cirrove_auth::CredentialVault;
use cirrove_core::mutation::{
    DeletionSupport, MutationError, MutationIntent, MutationProvider, MutationReceipt,
    MutationReconciliation, MutationRequest, Result,
};
use cirrove_core::{
    CancellationToken, Node, NodeKind, ProviderError, Scope, reads::ReadWindowSink,
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;
use uuid::Uuid;
const LIMIT: usize = 96 * 1024;
const ARCHIVE_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
enum ArchiveRoot {
    Exact,
    AllowNumberedCopy,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Prepared,
    MayHaveSent,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u8,
    operation: Uuid,
    request: MutationRequest,
    account_hash: String,
    semantic: PackageSemanticIdentity,
    phase: Phase,
}
pub(super) enum Session {
    Ready(Box<ICloudReadSession>),
    Vault {
        apple_id: String,
        credential_id: String,
        vault: Arc<dyn CredentialVault>,
    },
}
/// An internal, exact-operation adapter. The service must admit the explicit
/// native-document intent; ordinary unlink/rmdir do not acquire this capability.
pub struct ICloudNativeTrash {
    scope: Scope,
    before: Node,
    apple_id: String,
    staging: PathBuf,
    pub(super) staging_budget: crate::ICloudWriteStagingBudget,
    session: Mutex<Session>,
    pub(super) checkpoint: Arc<dyn CredentialVault>,
    operation_lock: Mutex<()>,
}
impl ICloudNativeTrash {
    pub fn from_sealed_session(
        scope: Scope,
        apple_id: String,
        credential_id: String,
        state: &Path,
        before: Node,
        staging: PathBuf,
    ) -> Result<Self> {
        Self::identity(&scope, &before)?;
        if apple_id.trim().is_empty() || Uuid::parse_str(&credential_id).is_err() {
            return Err(MutationError::Invalid);
        }
        let session =
            SealedSessionVault::new(state, &scope.account).map_err(|_| MutationError::Invalid)?;
        let checkpoint = crate::SealedNativeTrashCheckpointVault::new(state, &scope.account)
            .map_err(|_| MutationError::Invalid)?;
        Ok(Self {
            scope,
            before,
            apple_id: apple_id.clone(),
            staging,
            staging_budget: crate::ICloudWriteStagingBudget::new(),
            session: Mutex::new(Session::Vault {
                apple_id,
                credential_id,
                vault: Arc::new(session),
            }),
            checkpoint: Arc::new(checkpoint),
            operation_lock: Mutex::new(()),
        })
    }
    /// Share the account runtime's staging reservations across native adapters.
    pub fn with_write_staging_budget(mut self, budget: crate::ICloudWriteStagingBudget) -> Self {
        self.staging_budget = budget;
        self
    }
    /// Replace transport only after normal identity/factory validation. This new
    /// fixture session carries no credentials, cookies or inherited headers.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn with_synthetic_native_transport(mut self, client: reqwest::Client) -> Result<Self> {
        let mut session = ICloudReadSession::new().map_err(crate::mutation_error)?;
        session.account_hash =
            Some(crate::account_hash(&self.apple_id).map_err(crate::mutation_error)?);
        session.http = client;
        session.drive_endpoint = Some(
            "https://fixture.icloud-content.com/"
                .parse()
                .map_err(|_| MutationError::Invalid)?,
        );
        session.docs_endpoint = session.drive_endpoint.clone();
        session.write_staging_budget = self.staging_budget.clone();
        *self.session.get_mut() = Session::Ready(Box::new(session));
        Ok(self)
    }
    /// Fixture checkpoint vault installed after normal construction/identity validation.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn with_synthetic_checkpoint_vault(mut self, vault: Arc<dyn CredentialVault>) -> Self {
        self.checkpoint = vault;
        self
    }
    pub(super) fn identity(scope: &Scope, before: &Node) -> Result<()> {
        let id = before.id.strip_prefix("FILE::com.apple.CloudDocs::");
        let parent = before
            .parent_id
            .as_deref()
            .and_then(|v| v.strip_prefix("FOLDER::com.apple.CloudDocs::"));
        if Uuid::parse_str(&scope.account).is_err()
            || scope.provider != "icloud"
            || scope.collection != "drive"
            || before.kind != NodeKind::Folder
            || !before.package
            || before.target.is_some()
            || id.is_none_or(|v| v.is_empty() || v.len() > 4096 || v.contains(['/', '\0', ':']))
            || parent.is_none_or(|v| {
                v.is_empty() || v == "TRASH_ROOT" || v.len() > 4096 || v.contains(['/', '\0', ':'])
            })
            || before.name.len() > 255
            || cirrove_core::upload::native_package_suffix(&before.name).is_none()
            || before.name.contains(['/', '\0'])
            || before.etag.as_deref().is_none_or(|v| {
                v.is_empty() || v.len() > 4096 || v.contains(['\0', '\r', '\n', '*'])
            })
            || before
                .content_version
                .as_ref()
                .is_some_and(|v| Some(v) != before.etag.as_ref())
        {
            return Err(MutationError::Invalid);
        }
        Ok(())
    }
    fn binding(
        &self,
        operation: &str,
        request: &MutationRequest,
        prepared: Option<&str>,
    ) -> Result<Uuid> {
        request.validate()?;
        Self::identity(&request.scope, &self.before)?;
        if request.scope != self.scope
            || !matches!(&request.intent, MutationIntent::TrashNativeDocument{before} if before==&self.before)
            || prepared.is_some_and(|v| v != self.before.id)
        {
            return Err(MutationError::Invalid);
        }
        Uuid::parse_str(operation).map_err(|_| MutationError::Invalid)
    }
    async fn load(&self, operation: Uuid, request: &MutationRequest) -> Result<Option<Checkpoint>> {
        let key = crate::SealedNativeTrashCheckpointVault::key(&self.scope.account, operation);
        let Some(value) = self
            .checkpoint
            .load(&key)
            .await
            .map_err(|_| MutationError::Uncertain)?
        else {
            return Ok(None);
        };
        if value.expose_secret().len() > LIMIT {
            return Err(MutationError::Invalid);
        }
        let saved: Checkpoint =
            serde_json::from_str(value.expose_secret()).map_err(|_| MutationError::Invalid)?;
        if saved.version != 1
            || saved.operation != operation
            || &saved.request != request
            || saved.account_hash
                != crate::account_hash(&self.apple_id).map_err(crate::mutation_error)?
            || saved.semantic.validate().is_err()
        {
            return Err(MutationError::Invalid);
        }
        Ok(Some(saved))
    }
    pub(super) async fn restore_semantic(
        &self,
        operation: Uuid,
    ) -> Result<PackageSemanticIdentity> {
        let request = MutationRequest {
            scope: self.scope.clone(),
            intent: MutationIntent::TrashNativeDocument {
                before: self.before.clone(),
            },
        };
        let saved = self
            .load(operation, &request)
            .await?
            .ok_or(MutationError::Uncertain)?;
        if saved.phase != Phase::MayHaveSent {
            return Err(MutationError::Invalid);
        }
        Ok(saved.semantic)
    }
    async fn save(&self, saved: &Checkpoint) -> Result<()> {
        let value = serde_json::to_string(saved).map_err(|_| MutationError::Invalid)?;
        if value.len() > LIMIT {
            return Err(MutationError::Invalid);
        }
        self.checkpoint
            .save(
                &crate::SealedNativeTrashCheckpointVault::key(&self.scope.account, saved.operation),
                SecretString::from(value),
            )
            .await
            .map_err(|_| MutationError::Uncertain)
    }
    pub(super) async fn active(state: &mut Session) -> Result<&mut ICloudReadSession> {
        if let Session::Vault {
            apple_id,
            credential_id,
            vault,
        } = state
        {
            let saved = vault
                .load(credential_id)
                .await
                .map_err(crate::mutation_error)?
                .ok_or(MutationError::Uncertain)?;
            let restored = ICloudReadSession::from_session_snapshot(&saved, apple_id)
                .map_err(crate::mutation_error)?;
            *state = Session::Ready(Box::new(restored));
        }
        match state {
            Session::Ready(session) => Ok(session),
            _ => Err(MutationError::Uncertain),
        }
    }
    pub(super) async fn staging(&self) -> Result<Arc<WriteStagingFile>> {
        self.staging_budget
            .create(&self.staging)
            .await
            .map_err(|error| match error {
                ProviderError::Permission => MutationError::Invalid,
                _ => MutationError::Uncertain,
            })
    }
    fn observed(&self, value: &serde_json::Value) -> Result<()> {
        let entry: crate::DriveEntry =
            serde_json::from_value(value.clone()).map_err(|_| MutationError::Conflict)?;
        if entry.drivewsid != self.before.id
            || entry.docwsid
                != self
                    .before
                    .id
                    .rsplit("::")
                    .next()
                    .ok_or(MutationError::Invalid)?
            || entry.kind != "FILE"
            || entry.zone != "com.apple.CloudDocs"
            || Some(&entry.parent_id) != self.before.parent_id.as_ref()
            || entry.display_name() != self.before.name
            || Some(&entry.etag) != self.before.etag.as_ref()
            || entry.size != self.before.size
            || value.get("restorePath").is_some_and(|v| !v.is_null())
        {
            return Err(MutationError::Conflict);
        }
        Ok(())
    }
    /// Read active native contents with the numbered-copy allowance used by Trash.
    pub async fn capture_active_semantic(
        &self,
        cancel: &CancellationToken,
    ) -> Result<PackageSemanticIdentity> {
        self.capture_active(ArchiveRoot::AllowNumberedCopy, cancel)
            .await
    }

    /// Replacement admission must match the worker's exact original archive root.
    /// This performs only revision-fenced reads, without a checkpoint or mutation.
    pub async fn capture_active_semantic_strict_root(
        &self,
        cancel: &CancellationToken,
    ) -> Result<PackageSemanticIdentity> {
        self.capture_active(ArchiveRoot::Exact, cancel).await
    }

    async fn capture_active(
        &self,
        policy: ArchiveRoot,
        cancel: &CancellationToken,
    ) -> Result<PackageSemanticIdentity> {
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(cirrove_core::ProviderError::Cancelled.into()),
            result = tokio::time::timeout(crate::VERIFICATION_TRANSFER_TIMEOUT, async {
                let mut state = self.session.lock().await;
                let session = Self::active(&mut state).await?;
                self.capture_with_root(session, 2, policy, cancel).await
            }) => result.map_err(|_| MutationError::Uncertain)?,
        }
    }
    async fn capture(
        &self,
        session: &mut ICloudReadSession,
        version: u32,
        cancel: &CancellationToken,
    ) -> Result<PackageSemanticIdentity> {
        self.capture_with_root(session, version, ArchiveRoot::AllowNumberedCopy, cancel)
            .await
    }
    async fn capture_with_root(
        &self,
        session: &mut ICloudReadSession,
        version: u32,
        policy: ArchiveRoot,
        cancel: &CancellationToken,
    ) -> Result<PackageSemanticIdentity> {
        if session.account_hash.as_deref()
            != Some(
                crate::account_hash(&self.apple_id)
                    .map_err(crate::mutation_error)?
                    .as_str(),
            )
        {
            return Err(MutationError::Invalid);
        }
        session.write_staging_budget = self.staging_budget.clone();
        let file = self.staging().await?;
        self.observed(
            &session
                .item_details(&self.before.id)
                .await
                .map_err(crate::mutation_error)?,
        )?;
        let crate::ContentRepresentation::Package(url) = session
            .download_representation(&self.before.id)
            .await
            .map_err(crate::mutation_error)?
        else {
            return Err(MutationError::Conflict);
        };
        check(cancel)?;
        let mut sink = Sink {
            file: file.clone(),
            offset: 0,
        };
        let response = session
            .http
            .get(url)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .timeout(crate::VERIFICATION_TRANSFER_TIMEOUT)
            .send()
            .await
            .map_err(|_| MutationError::Uncertain)?;
        let archive =
            crate::package_download::stage_response(response, &mut sink, ARCHIVE_LIMIT, cancel)
                .await
                .map_err(crate::mutation_error)?;
        drop(sink);
        self.observed(
            &session
                .item_details(&self.before.id)
                .await
                .map_err(crate::mutation_error)?,
        )?;
        let root = self.before.name.clone();
        let token = cancel.clone();
        let semantic = tokio::task::spawn_blocking(move || {
            let verify = match policy {
                ArchiveRoot::Exact => crate::package_archive_semantic_identity_versioned,
                ArchiveRoot::AllowNumberedCopy => {
                    crate::package_semantic::native_package_semantic_identity
                }
            };
            verify(file.borrowed_file(), &archive, &root, version, &token)
        })
        .await
        .map_err(|_| MutationError::Uncertain)??;
        check(cancel)?;
        Ok(semantic)
    }
    async fn recover(
        &self,
        session: &mut ICloudReadSession,
        saved: &Checkpoint,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt> {
        check(cancel)?;
        let expected_account =
            crate::account_hash(&self.apple_id).map_err(crate::mutation_error)?;
        session.write_staging_budget = self.staging_budget.clone();
        let staging = self.staging().await?;
        session
            .verify_package_in_trash_for_account_hash(
                crate::package_trash::OwnedPackageTrashRequest {
                    apple_account: self.apple_id.clone(),
                    drive_id: self.before.id.clone(),
                    document_id: self
                        .before
                        .id
                        .rsplit("::")
                        .next()
                        .ok_or(MutationError::Invalid)?
                        .into(),
                    expected_root: self.before.name.clone(),
                    semantic: saved.semantic.clone(),
                },
                &expected_account,
                staging,
                cancel,
            )
            .await
            .map_err(crate::mutation_error)?;
        check(cancel)?;
        Ok(MutationReceipt::Removed {
            item: self.before.id.clone(),
        })
    }
}
fn check(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(ProviderError::Cancelled.into())
    } else {
        Ok(())
    }
}
struct Sink {
    file: Arc<WriteStagingFile>,
    offset: u64,
}
#[async_trait]
impl ReadWindowSink for Sink {
    async fn write_chunk(&mut self, bytes: &[u8]) -> std::result::Result<(), ProviderError> {
        // Preserve one bounded blocking write even when a transport emits a
        // chunk larger than the file API's 64 KiB positional-write contract.
        for chunk in bytes.chunks(64 * 1024) {
            self.file.write_at(self.offset, chunk.to_vec()).await?;
            self.offset += chunk.len() as u64;
        }
        Ok(())
    }
}
#[async_trait]
impl MutationProvider for ICloudNativeTrash {
    fn deletion(&self) -> DeletionSupport {
        DeletionSupport {
            recycle_bin: true,
            permanent: false,
        }
    }
    async fn prepare_mutation_for_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        let operation = self.binding(operation, request, None)?;
        let _guard = self.operation_lock.lock().await;
        tokio::select! { biased; _=cancel.cancelled()=>Err(ProviderError::Cancelled.into()), result=async {
            if let Some(saved)=self.load(operation,request).await? {
                return if saved.phase==Phase::Prepared {Ok(Some(self.before.id.clone()))} else {Err(MutationError::Uncertain)};
            }
            let mut state=self.session.lock().await; let session=Self::active(&mut state).await?;
            check(cancel)?;
            let semantic=self.capture(session,2,cancel).await?;
            self.save(&Checkpoint {version:1,operation,request:request.clone(),account_hash:crate::account_hash(&self.apple_id).map_err(crate::mutation_error)?,semantic,phase:Phase::Prepared}).await?;
            check(cancel)?;
            Ok(Some(self.before.id.clone()))
        }=>result }
    }
    async fn mutate(&self, _: &MutationRequest, _: &CancellationToken) -> Result<MutationReceipt> {
        Err(MutationError::Unsupported(
            "durable native Trash operation required",
        ))
    }
    async fn mutate_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
        prepared: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt> {
        let operation = self.binding(operation, request, prepared)?;
        if prepared != Some(self.before.id.as_str()) {
            return Err(MutationError::Invalid);
        }
        let _guard = self.operation_lock.lock().await;
        tokio::select! { biased; _=cancel.cancelled()=>Err(ProviderError::Cancelled.into()), result=async {
            let mut saved=self.load(operation,request).await?.ok_or(MutationError::Uncertain)?;
            if saved.phase!=Phase::Prepared {return Err(MutationError::Uncertain);}
            let mut state=self.session.lock().await; let session=Self::active(&mut state).await?;
            check(cancel)?;
            if self.capture(session,saved.semantic.version,cancel).await?!=saved.semantic {return Err(MutationError::Conflict);}
            saved.phase=Phase::MayHaveSent;
            self.save(&saved).await?;
            check(cancel)?;
            if !session.send_trash(&self.before.id,self.before.etag.as_deref().ok_or(MutationError::Invalid)?)
                .await.map_err(crate::mutation_error)? { return Err(MutationError::Conflict); }
            self.recover(session,&saved,cancel).await
        }=>result }
    }
    async fn reconcile_mutation(
        &self,
        _: &MutationRequest,
        _: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        Ok(MutationReconciliation::Indeterminate)
    }
    async fn reconcile_operation(
        &self,
        operation: &str,
        request: &MutationRequest,
        prepared: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        let operation = self.binding(operation, request, prepared)?;
        let _guard = self.operation_lock.lock().await;
        tokio::select! { biased; _=cancel.cancelled()=>Err(ProviderError::Cancelled.into()), result=async {
            let Some(saved)=self.load(operation,request).await? else {return Ok(MutationReconciliation::Indeterminate);};
            if saved.phase==Phase::Prepared {return Ok(MutationReconciliation::Uncommitted);}
            let mut state=self.session.lock().await; let session=Self::active(&mut state).await?;
            check(cancel)?;
            match self.recover(session,&saved,cancel).await {
                Ok(receipt)=>Ok(MutationReconciliation::Applied(receipt)),
                Err(error @ MutationError::Provider(_)) | Err(error @ MutationError::InsufficientStorage)=>Err(error),
                Err(_)=>Ok(MutationReconciliation::Indeterminate),
            }
        }=>result }
    }
}
#[cfg(test)]
mod tests;
