//! Conditional WebDAV PUT through Cirrove's sealed-payload upload worker.
use super::{
    NextcloudProvider, ROOT_ID,
    dav::{Entry, conditional_etag},
    instance::valid_segment,
    valid_id,
};
use async_trait::async_trait;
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

const CHECKPOINT_VERSION: u8 = 2;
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

    fn check(request: &UploadRequest, checkpoint: &SecretString) -> Result<Self> {
        if checkpoint.expose_secret().len() > 32768 {
            return Err(UploadError::CheckpointInvalid);
        }
        let checkpoint: Self = serde_json::from_str(checkpoint.expose_secret())
            .map_err(|_| UploadError::CheckpointInvalid)?;
        let nested =
            matches!(&request.intent, UploadIntent::Create {parent, ..} if parent != ROOT_ID);
        let valid = match (checkpoint.version, &checkpoint.phase) {
            (1, Phase::Stream) => true,
            (CHECKPOINT_VERSION, Phase::Stream) => !nested,
            (CHECKPOINT_VERSION, Phase::ResolveParent | Phase::NestedStream(_)) => nested,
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

    async fn upload_destination(&self, checkpoint: Checkpoint) -> Result<Vec<String>> {
        match &checkpoint.request.intent {
            UploadIntent::Create { parent, name } => {
                let mut path = match checkpoint.phase {
                    Phase::Stream if parent == ROOT_ID => Vec::new(),
                    Phase::ResolveParent | Phase::Stream => {
                        return Err(UploadError::CheckpointInvalid);
                    }
                    Phase::NestedStream(path) => {
                        if path.is_empty() || path.iter().any(|part| !valid_segment(part)) {
                            return Err(UploadError::CheckpointInvalid);
                        }
                        // The path can be reused between inspection and streaming.
                        // This read leaves the PUT's dispatch marker untouched.
                        let folder = self.stat(&path, true).await.map_err(upload_lookup_error)?;
                        if !folder.collection || &folder.id != parent {
                            return Err(UploadError::Conflict);
                        }
                        self.remember(&folder).await;
                        path
                    }
                };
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
        let etag = receipt_etag(&response).ok_or(UploadError::Uncertain)?;
        let stored = self
            .stat(&path, false)
            .await
            .map_err(UploadError::from)
            .map_err(ambiguous_after_put)?;
        if stored.collection
            || stored.size != size
            || entry_version(&stored) != Some(etag)
            || match (
                &request.intent,
                header_text(&response, "oc-fileid"),
                stored.dav_id.as_deref(),
            ) {
                (UploadIntent::Create { .. }, Some(returned), Some(observed)) => {
                    returned != observed
                }
                (UploadIntent::Create { .. }, _, _) => true,
                (UploadIntent::Replace { item, .. }, returned, observed) => {
                    item != &stored.id || returned.zip(observed).is_some_and(|(a, b)| a != b)
                }
            }
        {
            return Err(UploadError::Uncertain);
        }
        let verified = match header_text(&response, "x-hash-sha256") {
            Some(hash) => hash.eq_ignore_ascii_case(&request.sha256),
            None => self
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
        self.check_upload(request)?;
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
        let mut saved = Checkpoint::check(request, checkpoint)?;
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
            saved.phase = Phase::NestedStream(entry.path);
            return Ok(UploadStep::Stream(saved.secret()?));
        }
        match self
            .reconcile_upload(request, Some(checkpoint), cancel)
            .await?
        {
            Reconciliation::Committed(node) => Ok(UploadStep::Complete(node)),
            Reconciliation::Uncommitted => Ok(UploadStep::Stream(checkpoint.clone())),
            _ => Err(UploadError::Conflict),
        }
    }

    async fn upload_part(
        &self,
        _request: &UploadRequest,
        _checkpoint: &SecretString,
        _offset: u64,
        _bytes: Vec<u8>,
        _cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        Err(UploadError::Unsupported("Nextcloud upload parts"))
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
        let checkpoint = Checkpoint::check(request, checkpoint)?;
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

    async fn commit_upload(
        &self,
        _request: &UploadRequest,
        _checkpoint: &SecretString,
        _cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        Err(UploadError::Unsupported("separate Nextcloud upload commit"))
    }

    async fn reconcile_upload(
        &self,
        request: &UploadRequest,
        checkpoint: Option<&SecretString>,
        cancel: &CancellationToken,
    ) -> Result<Reconciliation> {
        self.check_upload(request)?;
        if checkpoint.is_some_and(|secret| {
            Checkpoint::check(request, secret)
                .is_ok_and(|saved| matches!(saved.phase, Phase::ResolveParent))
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
