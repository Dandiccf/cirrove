//! Conditional WebDAV PUT and Nextcloud chunked upload v2.
mod chunks;
use super::{
    NextcloudProvider, ROOT_ID,
    dav::{Entry, conditional_etag},
    instance::valid_segment,
    valid_id,
};
use async_trait::async_trait;
use chunks::Transfer;
use cirrove_core::{
    CancellationToken, Node, Priority, ProviderError,
    upload::{
        CreateDispatch, Reconciliation, Result, UploadError, UploadIntent, UploadProvider,
        UploadRequest, UploadStep,
    },
};
use reqwest::{Body, RequestBuilder, Response, StatusCode, header};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::File, future::Future, time::Duration};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

const CHECKPOINT_VERSION: u8 = 3;
const STREAM_BUFFER: usize = 64 * 1024;
// The shared worker has a 15 minute stream deadline. Leave time to validate
// the receipt after a long body transfer.
const STREAM_TIMEOUT: Duration = Duration::from_secs(14 * 60);

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    version: u8,
    request: UploadRequest,
    #[serde(default)]
    phase: Phase,
}

// Version 1 was always persisted before streaming and may already have sent
// PUT. Only an explicit, request-bound ResolveParent permits another lookup.
#[derive(Default, Serialize, Deserialize)]
enum Phase {
    #[default]
    Stream,
    ResolveParent,
    NestedStream(Vec<String>),
    Allocate(Transfer),
    Parts(Transfer),
    // Persisted once all chunks are staged, before rechecking the destination
    // parent. No final MOVE has been dispatched yet.
    CheckParent(Transfer),
    // The worker persists this immediately before calling final MOVE. After a
    // crash we must assume MOVE may have reached the server, even if staging is gone.
    CommitSent(Transfer),
}

impl Checkpoint {
    fn new(request: &UploadRequest) -> Self {
        Self {
            version: CHECKPOINT_VERSION,
            request: request.clone(),
            phase: match &request.intent {
                UploadIntent::Create { parent, .. } if parent != ROOT_ID => Phase::ResolveParent,
                _ => Phase::Stream,
            },
        }
    }

    fn secret(&self) -> Result<SecretString> {
        serde_json::to_string(self)
            .map(SecretString::from)
            .map_err(|_| UploadError::CheckpointInvalid)
    }

    fn check(request: &UploadRequest, checkpoint: &SecretString, chunk_size: u32) -> Result<Self> {
        if checkpoint.expose_secret().len() > 32768 {
            return Err(UploadError::CheckpointInvalid);
        }
        let checkpoint: Self = serde_json::from_str(checkpoint.expose_secret())
            .map_err(|_| UploadError::CheckpointInvalid)?;
        let nested =
            matches!(&request.intent, UploadIntent::Create {parent, ..} if parent != ROOT_ID);
        let chunked_create = matches!(&request.intent, UploadIntent::Create { .. })
            && request.size > u64::from(chunk_size);
        // Legacy streams may be larger than the current threshold, and replacements
        // always use single-request conditional PUT so SabreDAV checks If-Match on
        // the target file rather than the virtual chunked staging source.
        let stream = checkpoint.version == 2
            || (checkpoint.version == CHECKPOINT_VERSION && !chunked_create);
        let valid = match (checkpoint.version, &checkpoint.phase) {
            (1, Phase::Stream) => true,
            (_, Phase::Stream) => stream && !nested,
            (_, Phase::ResolveParent | Phase::NestedStream(_)) => stream && nested,
            (CHECKPOINT_VERSION, Phase::Allocate(t)) => {
                t.valid(request, chunk_size) && t.offset == 0
            }
            (CHECKPOINT_VERSION, Phase::Parts(t)) => {
                t.valid(request, chunk_size) && t.offset < request.size
            }
            (CHECKPOINT_VERSION, Phase::CheckParent(t) | Phase::CommitSent(t)) => {
                t.valid(request, chunk_size) && t.offset == request.size
            }
            _ => false,
        };
        if !valid || checkpoint.request != *request {
            return Err(UploadError::CheckpointInvalid);
        }
        Ok(checkpoint)
    }
}

fn entry_version(entry: &Entry) -> Option<&str> {
    entry
        .etag
        .as_deref()
        .filter(|value| conditional_etag(value))
}

fn header_text<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
}

fn receipt_etag(response: &Response) -> Option<&str> {
    header_text(response, "etag")
        .or_else(|| header_text(response, "oc-etag"))
        .filter(|value| conditional_etag(value))
}

fn upload_status(status: StatusCode, intent: &UploadIntent) -> Result<()> {
    match (status, intent) {
        (StatusCode::CREATED, UploadIntent::Create { .. })
        | (StatusCode::NO_CONTENT, UploadIntent::Replace { .. }) => Ok(()),
        (StatusCode::NOT_FOUND | StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED, _) => {
            Err(UploadError::Conflict)
        }
        (StatusCode::UNAUTHORIZED, _) => Err(ProviderError::Authentication.into()),
        (StatusCode::FORBIDDEN, _) => Err(ProviderError::Permission.into()),
        (StatusCode::LOCKED, _) => Err(UploadError::Locked),
        (StatusCode::INSUFFICIENT_STORAGE, _) => Err(UploadError::InsufficientStorage),
        (StatusCode::PAYLOAD_TOO_LARGE, _) => Err(UploadError::Unsupported(
            "Nextcloud server upload size limit",
        )),
        (StatusCode::BAD_REQUEST | StatusCode::UNSUPPORTED_MEDIA_TYPE, _) => {
            Err(UploadError::Invalid)
        }
        (StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED, _) => {
            Err(UploadError::Unsupported("Nextcloud WebDAV PUT"))
        }
        (status, _) => Err(UploadError::UnexpectedStatus(status.as_u16())),
    }
}

fn ambiguous_after_put(error: UploadError) -> UploadError {
    match error {
        UploadError::Provider(ProviderError::NotFound | ProviderError::VersionChanged) => {
            UploadError::Uncertain
        }
        other => other,
    }
}

impl NextcloudProvider {
    fn check_upload(&self, request: &UploadRequest) -> Result<()> {
        request.require_file_bytes()?;
        self.check_scope(&request.scope)?;
        let valid = match &request.intent {
            UploadIntent::Create { parent, name } => {
                (parent == ROOT_ID || valid_id(parent)) && valid_segment(name)
            }
            UploadIntent::Replace {
                item,
                expected_etag,
            } => valid_id(item) && conditional_etag(expected_etag),
        };
        if !valid {
            return Err(UploadError::Invalid);
        }
        Ok(())
    }

    async fn upload_call<T>(
        &self,
        cancel: &CancellationToken,
        action: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(UploadError::Uncertain),
            result = async {
                let _permit = self.budget.acquire(Priority::Upload, cancel).await?;
                action.await
            } => result,
        }
    }

    async fn inspect_call<T>(
        &self,
        cancel: &CancellationToken,
        action: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled.into()),
            result = async {
                let _permit = self.budget.acquire(Priority::Upload, cancel).await?;
                action.await
            } => result,
        }
    }

    async fn verify_create_parent(&self, parent: &str, path: &[String]) -> Result<()> {
        let folder = self.stat(path, true).await.map_err(upload_lookup_error)?;
        if !folder.collection || (parent != ROOT_ID && folder.id != parent) {
            return Err(UploadError::Conflict);
        }
        folder.require('C')?;
        if parent != ROOT_ID {
            self.remember(&folder).await;
        }
        Ok(())
    }

    async fn upload_destination(&self, checkpoint: Checkpoint) -> Result<Vec<String>> {
        match &checkpoint.request.intent {
            UploadIntent::Create { parent, name } => {
                let mut path = match checkpoint.phase {
                    Phase::Stream if parent == ROOT_ID => Vec::new(),
                    Phase::NestedStream(path)
                        if !path.is_empty() && path.iter().all(|part| valid_segment(part)) =>
                    {
                        path
                    }
                    _ => return Err(UploadError::CheckpointInvalid),
                };
                // The path can be reused between inspection and streaming.
                // This read leaves the PUT's dispatch marker untouched.
                self.verify_create_parent(parent, &path).await?;
                path.push(name.clone());
                Ok(path)
            }
            UploadIntent::Replace {
                item,
                expected_etag,
            } => {
                let entry = self.resolve(item).await.map_err(upload_lookup_error)?;
                if entry.collection || entry_version(&entry) != Some(expected_etag) {
                    return Err(UploadError::Conflict);
                }
                entry.require('W')?;
                Ok(entry.path)
            }
        }
    }

    async fn request_upload(
        &self,
        request: RequestBuilder,
        dispatch: &mut CreateDispatch,
    ) -> Result<Response> {
        match self.send_tracking_create(request, dispatch).await {
            Err(ProviderError::Unavailable | ProviderError::VersionChanged)
                if *dispatch == CreateDispatch::Unknown =>
            {
                Err(UploadError::Uncertain)
            }
            result => Ok(result?),
        }
    }

    async fn upload_node(&self, entry: Entry, intent: &UploadIntent) -> Result<Node> {
        let (_, directory) = entry.path.split_last().ok_or(UploadError::Uncertain)?;
        let parent = if directory.is_empty() {
            ROOT_ID.to_owned()
        } else {
            let folder = self.stat(directory, true).await?;
            if !folder.collection || folder.id == entry.id {
                return Err(UploadError::Uncertain);
            }
            folder.id
        };
        if let UploadIntent::Create {
            parent: intended,
            name,
        } = intent
            && (&parent != intended || entry.path.last() != Some(name))
        {
            return Err(UploadError::Uncertain);
        }
        self.remember(&entry).await;
        Ok(entry.into_node(parent)?)
    }

    /// The server may omit its upload checksum header. Verify the complete
    /// persisted representation under the exact version before acknowledging.
    async fn verify_uploaded_bytes(&self, entry: &Entry, request: &UploadRequest) -> Result<bool> {
        let etag = entry_version(entry).ok_or(UploadError::Uncertain)?;
        let url = self.file_url(&entry.path, false)?;
        let mut response = self
            .request_upload(
                self.client
                    .get(url)
                    .header(header::IF_MATCH, etag)
                    .timeout(STREAM_TIMEOUT),
                &mut CreateDispatch::Unknown,
            )
            .await?;
        if response.status() != StatusCode::OK
            || receipt_etag(&response) != Some(etag)
            || response
                .content_length()
                .is_some_and(|size| size != request.size)
            || header_text(&response, "content-encoding")
                .is_some_and(|enc| !enc.eq_ignore_ascii_case("identity"))
        {
            return Err(UploadError::Uncertain);
        }
        let mut size = 0u64;
        let mut digest = Sha256::new();
        while let Some(bytes) = response.chunk().await.map_err(|_| UploadError::Uncertain)? {
            size = size
                .checked_add(bytes.len() as u64)
                .ok_or(UploadError::Uncertain)?;
            if size > request.size {
                return Err(UploadError::Uncertain);
            }
            digest.update(bytes);
        }
        if size != request.size {
            return Err(UploadError::Uncertain);
        }
        let after = self.stat(&entry.path, false).await?;
        if after.id != entry.id
            || entry_version(&after) != Some(etag)
            || after.size != entry.size
            || after.collection
        {
            return Err(UploadError::Uncertain);
        }
        Ok(hex::encode(digest.finalize()) == request.sha256)
    }

    async fn put_upload(
        &self,
        request: &UploadRequest,
        checkpoint: Checkpoint,
        payload: File,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        let path = self.upload_destination(checkpoint).await?;
        let url = self.file_url(&path, false)?;
        let size = payload.metadata().map_err(|_| UploadError::Invalid)?.len();
        if size != request.size {
            return Err(UploadError::Invalid);
        }
        let body = if size == 0 {
            Body::from(Vec::new())
        } else {
            let file = tokio::fs::File::from_std(payload).take(size);
            Body::wrap_stream(ReaderStream::with_capacity(file, STREAM_BUFFER))
        };
        let put = self
            .client
            .put(url)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, size)
            .header("X-Hash", "sha256")
            .timeout(STREAM_TIMEOUT)
            .body(body);
        let put = match &request.intent {
            UploadIntent::Create { .. } => put.header(header::IF_NONE_MATCH, "*"),
            UploadIntent::Replace { expected_etag, .. } => {
                put.header(header::IF_MATCH, expected_etag)
            }
        };
        let response = self.request_upload(put, dispatch).await?;
        upload_status(response.status(), &request.intent)?;
        self.upload_receipt(request, &path, response, false).await
    }

    async fn upload_receipt(
        &self,
        request: &UploadRequest,
        path: &[String],
        response: Response,
        chunked: bool,
    ) -> Result<UploadStep> {
        let etag = receipt_etag(&response);
        if etag.is_none()
            && (!chunked
                || response.headers().contains_key(header::ETAG)
                || response.headers().contains_key("oc-etag"))
        {
            return Err(UploadError::Uncertain);
        }
        let stored = self
            .stat(path, false)
            .await
            .map_err(UploadError::from)
            .map_err(ambiguous_after_put)?;
        if stored.collection
            || stored.size != request.size
            || entry_version(&stored).is_none()
            || etag.is_some_and(|tag| entry_version(&stored) != Some(tag))
            || match (
                &request.intent,
                header_text(&response, "oc-fileid"),
                stored.dav_id.as_deref(),
            ) {
                (UploadIntent::Create { .. }, Some(returned), Some(observed)) => {
                    returned != observed
                }
                (UploadIntent::Create { .. }, _, _) => true,
                (
                    UploadIntent::Replace {
                        item,
                        expected_etag,
                    },
                    returned,
                    observed,
                ) => {
                    item != &stored.id
                        || (chunked && entry_version(&stored) == Some(expected_etag))
                        || returned.zip(observed).is_some_and(|(a, b)| a != b)
                }
            }
        {
            return Err(UploadError::Uncertain);
        }
        let verified = match header_text(&response, "x-hash-sha256") {
            Some(hash) if !chunked => hash.eq_ignore_ascii_case(&request.sha256),
            _ => self
                .verify_uploaded_bytes(&stored, request)
                .await
                .map_err(ambiguous_after_put)?,
        };
        if !verified {
            return Err(UploadError::Uncertain);
        }
        Ok(UploadStep::Complete(
            self.upload_node(stored, &request.intent)
                .await
                .map_err(ambiguous_after_put)?,
        ))
    }

    async fn reconcile_replacement(
        &self,
        request: &UploadRequest,
        item: &str,
        expected_etag: &str,
    ) -> Result<Reconciliation> {
        let stored = match self.resolve(item).await {
            Ok(entry) => entry,
            Err(ProviderError::NotFound) => return Ok(Reconciliation::Conflict),
            Err(error) => return Err(error.into()),
        };
        let observed = entry_version(&stored);
        if stored.collection || observed.is_none() {
            return Ok(Reconciliation::Conflict);
        }
        if observed == Some(expected_etag) {
            return Ok(Reconciliation::Uncommitted);
        }
        if stored.size != request.size || !self.verify_uploaded_bytes(&stored, request).await? {
            return Ok(Reconciliation::Conflict);
        }
        Ok(Reconciliation::Committed(
            self.upload_node(stored, &request.intent).await?,
        ))
    }
}

fn upload_lookup_error(error: ProviderError) -> UploadError {
    match error {
        ProviderError::NotFound | ProviderError::VersionChanged => UploadError::Conflict,
        other => other.into(),
    }
}

#[async_trait]
impl UploadProvider for NextcloudProvider {
    fn begin_is_mutation_free_until_checkpoint(&self, _request: &UploadRequest) -> bool {
        true
    }

    async fn begin_upload(
        &self,
        request: &UploadRequest,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.begin_upload_tracking_create("", request, cancel, &mut CreateDispatch::Unknown)
            .await
    }

    async fn begin_upload_tracking_create(
        &self,
        _operation: &str,
        request: &UploadRequest,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        *dispatch = CreateDispatch::Unknown;
        self.check_upload(request)?;
        if matches!(request.intent, UploadIntent::Create { .. })
            && request.size > u64::from(self.chunk_size())
        {
            return self.begin_chunks(request, cancel, dispatch).await;
        }
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled.into());
        }
        let checkpoint = Checkpoint::new(request);
        if matches!(checkpoint.phase, Phase::ResolveParent) {
            Ok(UploadStep::Prepared(checkpoint.secret()?))
        } else {
            Ok(UploadStep::Stream(checkpoint.secret()?))
        }
    }

    async fn allocate_upload_for_operation(
        &self,
        _operation: &str,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        self.check_upload(request)?;
        let Phase::Allocate(transfer) =
            Checkpoint::check(request, checkpoint, self.chunk_size())?.phase
        else {
            return Err(UploadError::CheckpointInvalid);
        };
        self.upload_call(cancel, self.allocate_chunks(request, transfer))
            .await
    }

    fn inspection_timeout(&self, _request: &UploadRequest) -> Duration {
        Duration::from_secs(15 * 60)
    }

    async fn inspect_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let mut dispatch = CreateDispatch::Unknown;
        self.inspect_upload_tracking_create("", request, checkpoint, cancel, &mut dispatch)
            .await
    }

    async fn inspect_upload_tracking_create(
        &self,
        _operation: &str,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        *dispatch = CreateDispatch::Unknown;
        self.check_upload(request)?;
        let mut saved = Checkpoint::check(request, checkpoint, self.chunk_size())?;
        let allocating = matches!(saved.phase, Phase::Allocate(_));
        if let Phase::Allocate(t) | Phase::Parts(t) | Phase::CheckParent(t) = saved.phase {
            return self
                .inspect_call(cancel, self.inspect_chunks(request, t, allocating))
                .await;
        }
        if matches!(saved.phase, Phase::ResolveParent) {
            let UploadIntent::Create { parent, .. } = &request.intent else {
                return Err(UploadError::CheckpointInvalid);
            };
            *dispatch = CreateDispatch::Checking;
            // Until the worker persists Stream, a retry can only repeat this
            // read. It can never infer a create from a matching pathname.
            let entry = tokio::select! { biased;
                _ = cancel.cancelled() => Err(ProviderError::Cancelled),
                result = async {
                    let _permit = self.budget.acquire(Priority::Upload, cancel).await?;
                    self.resolve(parent).await
                } => result,
            }
            .map_err(upload_lookup_error)?;
            if !entry.collection {
                return Err(UploadError::Conflict);
            }
            entry.require('C').map_err(UploadError::CreateNotSent)?;
            saved.phase = Phase::NestedStream(entry.path);
            return Ok(UploadStep::Stream(saved.secret()?));
        }
        match self
            .reconcile_upload(request, Some(checkpoint), cancel)
            .await?
        {
            Reconciliation::Committed(node) => Ok(UploadStep::Complete(node)),
            Reconciliation::Uncommitted => match saved.phase {
                Phase::CommitSent(t) => {
                    self.upload_call(cancel, self.inspect_chunks(request, t, false))
                        .await
                }
                _ => Ok(UploadStep::Stream(checkpoint.clone())),
            },
            _ => Err(UploadError::Conflict),
        }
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
        let Phase::Parts(t) = Checkpoint::check(request, checkpoint, self.chunk_size())?.phase
        else {
            return Err(UploadError::CheckpointInvalid);
        };
        if offset != t.offset || bytes.len() != t.length(request.size) as usize {
            return Err(UploadError::Invalid);
        }
        self.upload_call(cancel, self.put_chunk(request, t, bytes))
            .await
    }

    fn stream_is_mutation_free_before_poll(&self, request: &UploadRequest) -> bool {
        matches!(request.intent, UploadIntent::Create { .. })
    }

    async fn upload_stream(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        payload: File,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let mut dispatch = CreateDispatch::Unknown;
        self.upload_stream_tracking_create("", request, checkpoint, payload, cancel, &mut dispatch)
            .await
    }

    async fn upload_stream_tracking_create(
        &self,
        _operation: &str,
        request: &UploadRequest,
        checkpoint: &SecretString,
        payload: File,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        *dispatch = CreateDispatch::Unknown;
        self.check_upload(request)?;
        let checkpoint = Checkpoint::check(request, checkpoint, self.chunk_size())?;
        if !matches!(checkpoint.phase, Phase::Stream | Phase::NestedStream(_)) {
            return Err(UploadError::CheckpointInvalid);
        }
        if matches!(request.intent, UploadIntent::Create { .. }) {
            *dispatch = CreateDispatch::Checking;
        }
        let result = self
            .upload_call(
                cancel,
                self.put_upload(request, checkpoint, payload, dispatch),
            )
            .await;
        match result {
            Err(UploadError::Uncertain) if *dispatch == CreateDispatch::Checking => {
                Err(UploadError::CreateNotSent(ProviderError::Cancelled))
            }
            Err(UploadError::Provider(reason)) if *dispatch == CreateDispatch::Checking => {
                Err(UploadError::CreateNotSent(reason))
            }
            other => other,
        }
    }

    fn commit_timeout(&self, _request: &UploadRequest) -> Duration {
        Duration::from_secs(15 * 60)
    }

    async fn commit_upload(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let mut dispatch = CreateDispatch::Unknown;
        self.commit_upload_tracking_create("", request, checkpoint, cancel, &mut dispatch)
            .await
    }

    fn unpolled_commit_checkpoint(
        &self,
        request: &UploadRequest,
        checkpoint: &SecretString,
    ) -> Option<SecretString> {
        let saved = Checkpoint::check(request, checkpoint, self.chunk_size()).ok()?;
        let Phase::CommitSent(t) = saved.phase else {
            return None;
        };
        let mut resumable = Checkpoint::new(request);
        resumable.phase = Phase::CheckParent(t);
        resumable.secret().ok()
    }

    async fn commit_upload_tracking_create(
        &self,
        _operation: &str,
        request: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        *dispatch = CreateDispatch::Unknown;
        self.check_upload(request)?;
        match Checkpoint::check(request, checkpoint, self.chunk_size())?.phase {
            Phase::CheckParent(t) => {
                self.inspect_call(cancel, self.prepare_commit_chunks(request, t))
                    .await
            }
            Phase::CommitSent(t) => {
                *dispatch = CreateDispatch::Checking;
                self.upload_call(cancel, self.commit_chunks(request, t, dispatch))
                    .await
            }
            _ => Err(UploadError::CheckpointInvalid),
        }
    }

    async fn reconcile_upload(
        &self,
        request: &UploadRequest,
        checkpoint: Option<&SecretString>,
        cancel: &CancellationToken,
    ) -> Result<Reconciliation> {
        self.check_upload(request)?;
        if checkpoint.is_some_and(|secret| {
            Checkpoint::check(request, secret, self.chunk_size()).is_ok_and(|saved| {
                matches!(
                    saved.phase,
                    Phase::ResolveParent
                        | Phase::Allocate(_)
                        | Phase::Parts(_)
                        | Phase::CheckParent(_)
                )
            })
        }) {
            return Ok(Reconciliation::Uncommitted);
        }
        let UploadIntent::Replace {
            item,
            expected_etag,
        } = &request.intent
        else {
            // A name plus matching bytes cannot identify our newly created file
            // after the response was lost. Keep the sealed edit for recovery.
            return Ok(Reconciliation::Conflict);
        };
        self.upload_call(
            cancel,
            self.reconcile_replacement(request, item, expected_etag),
        )
        .await
    }
}

#[cfg(test)]
mod tests;
