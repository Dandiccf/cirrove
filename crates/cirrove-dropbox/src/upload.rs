//! Dropbox upload sessions stage bytes before a revision-checked final commit.
use super::{DropboxProvider, Entry, MAX_PATH, transport::WriteError, valid_id};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Node, NodeKind, Priority, ProviderError, ReadProvider,
    upload::{
        Reconciliation, Result, UploadError, UploadIntent, UploadProgress, UploadProvider,
        UploadRequest, UploadStep,
    },
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{
    Digest, Sha256,
    digest::common::hazmat::{SerializableState, SerializedState},
};
use std::time::Duration;

const PART: u32 = 4 * 1024 * 1024;
const MAX_SIZE: u64 = (1 << 41) - PART as u64;
const CHECKPOINT_VERSION: u8 = 1;

#[derive(Clone, Serialize, Deserialize)]
struct Checkpoint {
    version: u8,
    request: UploadRequest,
    session: Option<String>,
    offset: u64,
    // Dropbox's content hash is SHA-256 over the concatenated 4 MiB block
    // digests. Save that accumulator with the offset in the existing keyring
    // checkpoint so recovering a session never has to keep all block digests.
    digest: Vec<u8>,
}

impl Checkpoint {
    fn new(request: &UploadRequest) -> Self {
        Self {
            version: CHECKPOINT_VERSION,
            request: request.clone(),
            session: None,
            offset: 0,
            digest: Sha256::new().serialize().to_vec(),
        }
    }

    fn session(&self) -> Result<&str> {
        self.session
            .as_deref()
            .ok_or(UploadError::CheckpointInvalid)
    }

    fn hasher(&self) -> Result<Sha256> {
        let wire = SerializedState::<Sha256>::try_from(self.digest.as_slice())
            .map_err(|_| UploadError::CheckpointInvalid)?;
        Sha256::deserialize(&wire).map_err(|_| UploadError::CheckpointInvalid)
    }

    fn load(request: &UploadRequest, secret: &SecretString) -> Result<Self> {
        if secret.expose_secret().len() > 32768 {
            return Err(UploadError::CheckpointInvalid);
        }
        let checkpoint: Self = serde_json::from_str(secret.expose_secret())
            .map_err(|_| UploadError::CheckpointInvalid)?;
        if checkpoint.version != CHECKPOINT_VERSION
            || checkpoint.request != *request
            || checkpoint.offset > request.size
            || (checkpoint.offset != request.size
                && !checkpoint.offset.is_multiple_of(u64::from(PART)))
            || checkpoint
                .session
                .as_deref()
                .is_some_and(|id| !valid_session(id))
            || (checkpoint.session.is_none()
                && (checkpoint.offset != 0
                    || checkpoint.digest != Sha256::new().serialize().as_slice()))
        {
            return Err(UploadError::CheckpointInvalid);
        }
        checkpoint.hasher()?;
        Ok(checkpoint)
    }

    fn secret(&self) -> Result<SecretString> {
        serde_json::to_string(self)
            .map(SecretString::from)
            .map_err(|_| UploadError::CheckpointInvalid)
    }

    fn length(&self) -> u32 {
        (self.request.size - self.offset).min(u64::from(PART)) as u32
    }

    fn step(&self) -> Result<UploadStep> {
        let checkpoint = self.secret()?;
        if self.length() == 0 {
            Ok(UploadStep::Commit(checkpoint))
        } else {
            Ok(UploadStep::Continue(UploadProgress {
                checkpoint,
                offset: self.offset,
                length: self.length(),
            }))
        }
    }
}

fn valid_session(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1024 && value.bytes().all(|b| b.is_ascii_graphic())
}

fn destination(intent: &UploadIntent, root: &str) -> Result<String> {
    match intent {
        UploadIntent::Create { parent, name } => {
            if super::name_problem(name).is_some() {
                return Err(UploadError::Invalid);
            }
            let prefix = if parent == root {
                ""
            } else {
                valid_id(parent)?;
                parent
            };
            let path = format!("{prefix}/{name}");
            if path.len() > MAX_PATH {
                return Err(UploadError::Invalid);
            }
            Ok(path)
        }
        UploadIntent::Replace {
            item,
            expected_etag,
        } => {
            if item == root {
                return Err(UploadError::Invalid);
            }
            valid_id(item)?;
            super::valid_revision(expected_etag)?;
            Ok(item.clone())
        }
    }
}

fn write_mode(intent: &UploadIntent) -> Value {
    match intent {
        UploadIntent::Create { .. } => json!("add"),
        UploadIntent::Replace { expected_etag, .. } => json!({
            ".tag":"update", "update":expected_etag,
        }),
    }
}

fn tag(error: &Value) -> &str {
    error[".tag"].as_str().unwrap_or("")
}

fn correct_offset(error: &Value) -> Option<u64> {
    error
        .get("correct_offset")
        .or_else(|| error.get("incorrect_offset")?.get("correct_offset"))
        .and_then(Value::as_u64)
}

fn upload_error(error: WriteError) -> UploadError {
    match error {
        // A dropped request may already have reached Dropbox.
        WriteError::Provider(ProviderError::Unavailable | ProviderError::Protocol(_)) => {
            UploadError::Uncertain
        }
        WriteError::Provider(error) => error.into(),
        WriteError::Status(400) => UploadError::Unsupported("Dropbox rejected upload arguments"),
        WriteError::Status(507) => UploadError::InsufficientStorage,
        WriteError::Status(status) => UploadError::UnexpectedStatus(status),
        WriteError::Rejected(error) => {
            let details = match tag(&error) {
                "lookup_failed" => &error["lookup_failed"],
                "path" => &error["path"],
                _ => &error,
            };
            match tag(details) {
                "conflict" | "not_file" | "not_folder" => UploadError::Conflict,
                "not_found" | "closed" => UploadError::SessionGone,
                "insufficient_space"
                | "team_folder_insufficient_space"
                | "member_folder_insufficient_space"
                | "upload_traffic_limit_reached" => UploadError::Quota,
                "no_write_permission" | "access_restricted" | "operation_suppressed" => {
                    ProviderError::Permission.into()
                }
                "locked" => UploadError::Locked,
                "too_many_write_operations" => {
                    ProviderError::Throttled(Duration::from_secs(5)).into()
                }
                "malformed_path" | "disallowed_name" | "too_large" | "payload_too_large" => {
                    UploadError::Invalid
                }
                "content_hash_mismatch" => UploadError::Invalid,
                "encryption_not_supported" => UploadError::Unsupported("Dropbox file encryption"),
                _ => UploadError::Uncertain,
            }
        }
    }
}

impl DropboxProvider {
    fn check_upload(&self, request: &UploadRequest) -> Result<()> {
        self.require_write()?;
        request.require_file_bytes()?;
        self.check_scope(&request.scope)?;
        if request.size > MAX_SIZE {
            return Err(UploadError::Unsupported("Dropbox file size limit"));
        }
        destination(&request.intent, self.root_id())?;
        Ok(())
    }

    async fn check_upload_target(
        &self,
        intent: &UploadIntent,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if matches!(intent, UploadIntent::Create { parent, .. } if parent == self.root_id()) {
            return Ok(());
        }
        let result = tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                match intent {
                    UploadIntent::Create { parent, .. } => self.writable_folder(parent).await,
                    UploadIntent::Replace { item, expected_etag } => {
                        match self.lookup(item).await? {
                            Entry::File { item: metadata, rev, .. }
                                if metadata.id == *item && rev == *expected_etag => metadata.sharing.check_writable(),
                            _ => Err(ProviderError::VersionChanged),
                        }
                    }
                }
            } => result,
        };
        match result {
            Ok(()) => Ok(()),
            Err(ProviderError::NotFound | ProviderError::VersionChanged) => {
                Err(UploadError::Conflict)
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn upload_call(
        &self,
        endpoint: &str,
        args: &Value,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> std::result::Result<Vec<u8>, WriteError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled.into()),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                self.write_content(endpoint, args, bytes).await
            } => result,
        }
    }

    async fn probe_upload(&self, session: &Checkpoint, cancel: &CancellationToken) -> Result<()> {
        // There is no separate Dropbox session inspection endpoint.
        // Appending no bytes at the saved offset tests availability without
        // adding payload. The server may already have the next whole part
        // from an append whose reply was lost.
        let args = json!({
            "cursor":{"session_id":session.session()?, "offset":session.offset},
        });
        match self
            .upload_call("upload_session/append_v2", &args, Vec::new(), cancel)
            .await
        {
            Ok(_) => Ok(()),
            Err(WriteError::Rejected(error)) if tag(&error) == "incorrect_offset" => {
                let expected_next = session.offset + u64::from(session.length());
                if session.length() != 0 && correct_offset(&error) == Some(expected_next) {
                    Ok(())
                } else {
                    Err(UploadError::Uncertain)
                }
            }
            Err(error) => Err(upload_error(error)),
        }
    }

    async fn upload_lookup(&self, path: &str, cancel: &CancellationToken) -> Result<Option<Entry>> {
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                self.lookup(path).await
            } => result,
        };
        match result {
            Ok(entry) => Ok(Some(entry)),
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Check a response or recovered target against the intended ID, parent,
    /// revision and complete content. Use a revision-pinned SHA-256 readback
    /// when Dropbox omitted its own hash or a checkpoint could not be decoded.
    async fn matching_upload_node(
        &self,
        request: &UploadRequest,
        entry: Entry,
        expected_hash: Option<String>,
        cancel: &CancellationToken,
    ) -> Result<Option<Node>> {
        if !entry.item().sharing.is_in(self.share_namespace()) {
            return Ok(None);
        }
        let Entry::File {
            ref item,
            ref rev,
            size,
            ref content_hash,
            ..
        } = entry
        else {
            return Ok(None);
        };
        let parent = match &request.intent {
            UploadIntent::Create { parent, name } if item.name == *name => Some(parent),
            UploadIntent::Replace { item: expected, .. } if item.id == *expected => None,
            _ => return Ok(None),
        };
        if size != request.size {
            return Ok(None);
        }
        let metadata_hash_verified = match (expected_hash.as_deref(), content_hash.as_deref()) {
            (Some(expected), Some(actual)) if expected != actual => return Ok(None),
            (Some(_), Some(_)) => true,
            _ => false,
        };
        let current = self.node(&request.scope, &item.id, cancel).await?;
        if current.kind != NodeKind::File
            || current.content_version.as_ref() != Some(rev)
            || current.etag.as_ref() != Some(rev)
            || current.size != request.size
            || parent.is_some_and(|parent| {
                current.parent_id.as_ref() != Some(parent) || current.name != item.name
            })
        {
            return Ok(None);
        }
        if metadata_hash_verified {
            return Ok(Some(current));
        }
        let mut digest = Sha256::new();
        let mut offset = 0;
        while offset < current.size {
            let bytes = self
                .read_range(&request.scope, &current, offset, PART, cancel)
                .await?;
            if bytes.is_empty() {
                return Err(UploadError::Uncertain);
            }
            offset += bytes.len() as u64;
            digest.update(bytes);
        }
        if hex::encode(digest.finalize()) != request.sha256 {
            return Ok(None);
        }
        let after = self.node(&request.scope, &item.id, cancel).await?;
        if after.id == current.id
            && after.content_revision() == current.content_revision()
            && after.size == current.size
            && after.parent_id == current.parent_id
            && after.name == current.name
        {
            Ok(Some(after))
        } else {
            Err(UploadError::Uncertain)
        }
    }
}

#[async_trait]
impl UploadProvider for DropboxProvider {
    fn begin_is_mutation_free_until_checkpoint(&self, _request: &UploadRequest) -> bool {
        true
    }

    async fn begin_upload(
        &self,
        request: &UploadRequest,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled.into());
        }
        Ok(UploadStep::Prepared(Checkpoint::new(request).secret()?))
    }

    async fn inspect_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        let mut session = Checkpoint::load(request, checkpoint)?;
        if session.session.is_none() {
            self.check_upload_target(&request.intent, cancel).await?;
            // Starting an anonymous staging session cannot publish any file.
            // If its reply is lost, the orphan expires and recovery can start
            // another empty session before any commit has been armed.
            #[derive(Deserialize)]
            struct Session {
                session_id: String,
            }
            let body = self
                .upload_call(
                    "upload_session/start",
                    &json!({"close": false}),
                    Vec::new(),
                    cancel,
                )
                .await
                .map_err(upload_error)?;
            let created: Session =
                serde_json::from_slice(&body).map_err(|_| UploadError::Uncertain)?;
            if !valid_session(&created.session_id) {
                return Err(UploadError::Uncertain);
            }
            session.session = Some(created.session_id);
        } else {
            if session.offset == request.size {
                // A persisted final offset may already have been committed.
                match self
                    .inspect_target(request, Some(&session), true, cancel)
                    .await?
                {
                    Reconciliation::Committed(node) => return Ok(UploadStep::Complete(node)),
                    Reconciliation::Uncommitted => {}
                    _ => return Err(UploadError::Conflict),
                }
            }
            self.probe_upload(&session, cancel).await?;
        }
        session.step()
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
        let mut session = Checkpoint::load(request, checkpoint)?;
        if offset != session.offset
            || session.length() == 0
            || bytes.len() != session.length() as usize
        {
            return Err(UploadError::Invalid);
        }
        let block = Sha256::digest(&bytes);
        let chunk_hash = hex::encode(Sha256::digest(block));
        let next_offset = offset + bytes.len() as u64;
        let args = json!({
            "cursor":{"session_id":session.session()?, "offset":offset},
            "content_hash":chunk_hash,
        });
        match self
            .upload_call("upload_session/append_v2", &args, bytes, cancel)
            .await
        {
            Ok(_) => {}
            Err(WriteError::Rejected(error)) if tag(&error) == "incorrect_offset" => {
                // A reply may be lost after Dropbox accepted this exact
                // offset and chunk. Only the next expected byte is proof.
                if correct_offset(&error) != Some(next_offset) {
                    return Err(UploadError::Uncertain);
                }
            }
            Err(error) => return Err(upload_error(error)),
        }
        let mut digest = session.hasher()?;
        digest.update(block);
        session.digest = digest.serialize().to_vec();
        session.offset = next_offset;
        session.step()
    }

    async fn commit_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        let session = Checkpoint::load(request, checkpoint)?;
        if session.offset != request.size {
            return Err(UploadError::Invalid);
        }
        // A persisted upload can outlive a folder's original location. Check
        // the namespace boundary again before finishing into a named destination.
        self.check_upload_target(&request.intent, cancel).await?;
        let args = json!({
            "cursor":{"session_id":session.session()?, "offset":session.offset},
            "commit":{
                "path":destination(&request.intent, self.root_id())?,
                "mode":write_mode(&request.intent),
                "autorename":false,
                "strict_conflict":true,
            },
        });
        let result = self
            .upload_call("upload_session/finish", &args, Vec::new(), cancel)
            .await
            .map_err(upload_error)?;
        let mut metadata: Value =
            serde_json::from_slice(&result).map_err(|_| UploadError::Uncertain)?;
        metadata
            .as_object_mut()
            .ok_or(UploadError::Uncertain)?
            .insert(".tag".into(), json!("file"));
        let entry = serde_json::from_value(metadata).map_err(|_| UploadError::Uncertain)?;
        let node = self
            .matching_upload_node(
                request,
                entry,
                Some(hex::encode(session.hasher()?.finalize())),
                cancel,
            )
            .await?
            .ok_or(UploadError::Uncertain)?;
        Ok(UploadStep::Complete(node))
    }

    async fn reconcile_upload(
        &self,
        request: &UploadRequest,
        checkpoint: Option<&SecretString>,
        cancel: &CancellationToken,
    ) -> Result<Reconciliation> {
        self.check_upload(request)?;
        let saved = checkpoint.and_then(|secret| Checkpoint::load(request, secret).ok());
        self.inspect_target(request, saved.as_ref(), false, cancel)
            .await
    }
}

impl DropboxProvider {
    async fn inspect_target(
        &self,
        request: &UploadRequest,
        saved: Option<&Checkpoint>,
        resume_same_session: bool,
        cancel: &CancellationToken,
    ) -> Result<Reconciliation> {
        if saved.is_some_and(|state| state.session.is_none() || state.offset < request.size) {
            return Ok(Reconciliation::Uncommitted);
        }
        let path = destination(&request.intent, self.root_id())?;
        let Some(entry) = self.upload_lookup(&path, cancel).await? else {
            return Ok(match request.intent {
                // A missing create may have been committed and later removed.
                // Only retry the same session while Dropbox can still fence it.
                UploadIntent::Create { .. } if resume_same_session => Reconciliation::Uncommitted,
                _ => Reconciliation::Conflict,
            });
        };
        // A name collision is still a conflict after an ambiguous create,
        // even if a different client wrote byte-identical data to that name.
        // Only a direct completion response gives the new operation its ID.
        if matches!(request.intent, UploadIntent::Create { .. }) {
            return Ok(Reconciliation::Conflict);
        }
        if let UploadIntent::Replace {
            item,
            expected_etag,
        } = &request.intent
            && let Entry::File {
                item: ref item_inner,
                ref rev,
                ..
            } = entry
            && item_inner.id == *item
            && rev == expected_etag
        {
            return Ok(Reconciliation::Uncommitted);
        }
        let expected = saved
            .map(|state| state.hasher().map(|digest| hex::encode(digest.finalize())))
            .transpose()?;
        Ok(
            match self
                .matching_upload_node(request, entry, expected, cancel)
                .await?
            {
                Some(node) => Reconciliation::Committed(node),
                None => Reconciliation::Conflict,
            },
        )
    }
}

#[cfg(test)]
mod tests;
