use crate::{WebDav, dav, model};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Node, ProviderError,
    upload::{
        Reconciliation, Result, UploadError as Error, UploadIntent, UploadProgress, UploadProvider,
        UploadRequest, UploadStep,
    },
};
use reqwest::Method;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, time::Instant};
use tokio::{
    fs::File,
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::Mutex,
};
use uuid::Uuid;

const PART: u64 = 4 * 1024 * 1024;
pub type Uploads = Mutex<HashMap<String, Session>>;
pub struct Session {
    request: UploadRequest,
    file: File,
    offset: u64,
    digest: Sha256,
    touched: Instant,
}
impl Session {
    fn step(&mut self, checkpoint: &str) -> UploadStep {
        self.touched = Instant::now();
        if self.offset == self.request.size {
            UploadStep::Commit(checkpoint.into())
        } else {
            UploadStep::Continue(UploadProgress {
                checkpoint: checkpoint.into(),
                offset: self.offset,
                length: PART.min(self.request.size - self.offset) as u32,
            })
        }
    }
}
impl WebDav {
    fn target(&self, r: &UploadRequest) -> Result<String> {
        self.check(&r.scope, true)?;
        r.require_file_bytes()?;
        match &r.intent {
            UploadIntent::Create { parent, name } => {
                model::destination(parent, name).map_err(|_| Error::Invalid)
            }
            UploadIntent::Replace {
                item,
                expected_etag,
            } => {
                if !model::strong(expected_etag) {
                    return Err(Error::Invalid);
                }
                let (path, folder) = model::parse_id(item).map_err(|_| Error::Invalid)?;
                if folder {
                    return Err(Error::Invalid);
                }
                Ok(path.into())
            }
        }
    }
    // A later PROPFIND can already describe another writer's revision.
    // Bind the entire read-back to that revision before publishing it.
    async fn verify_put(
        &self,
        path: &str,
        size: u64,
        staged: [u8; 32],
        cancel: &CancellationToken,
    ) -> Result<Node> {
        let node = self
            .stat(path, false, cancel)
            .await
            .map_err(|_| Error::Uncertain)?;
        // DAV metadata retains only strong validators.
        let tag = node.etag.as_deref().ok_or(Error::Uncertain)?;
        if node.size != size {
            return Err(Error::Uncertain);
        }
        let req = self
            .request(Method::GET, path, false)
            .map_err(|_| Error::Uncertain)?
            .header("if-match", tag);
        let mut res = dav::send(req, cancel).await.map_err(|_| Error::Uncertain)?;
        let headers = res.headers();
        let mut tags = headers.get_all("etag").iter();
        if res.status() != 200
            || tags.next().is_some_and(|v| v != tag)
            || tags.next().is_some()
            || headers.contains_key("content-range")
            || headers
                .get_all("content-encoding")
                .iter()
                .any(|v| v != "identity")
            || res.content_length().is_some_and(|n| n != size)
        {
            return Err(Error::Uncertain);
        }
        let mut remaining = size;
        let mut digest = Sha256::new();
        // Never accumulate the body. Reject the first excess byte, including
        // on chunked responses where Content-Length cannot enforce the limit.
        while let Some(chunk) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::Uncertain),
            chunk = res.chunk() => chunk.map_err(|_| Error::Uncertain)?,
        } {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or(Error::Uncertain)?;
            digest.update(chunk);
        }
        let actual: [u8; 32] = digest.finalize().into();
        if remaining != 0 || actual != staged {
            return Err(Error::Uncertain);
        }
        Ok(node)
    }
    async fn take(&self, r: &UploadRequest, key: &str) -> Result<Session> {
        let mut uploads = self.uploads.lock().await;
        let session = uploads.get(key).ok_or(Error::Uncertain)?;
        if session.request != *r {
            return Err(Error::CheckpointInvalid);
        }
        uploads.remove(key).ok_or(Error::CheckpointInvalid)
    }
    pub async fn abort(&self, r: &UploadRequest, key: &str) -> Result<()> {
        self.target(r)?;
        self.take(r, key).await?;
        Ok(())
    }
}
#[async_trait]
impl UploadProvider for WebDav {
    async fn begin_upload(&self, r: &UploadRequest, _: &CancellationToken) -> Result<UploadStep> {
        self.target(r)?;
        let file = File::from_std(tempfile::tempfile().map_err(|_| Error::InsufficientStorage)?);
        let mut session = Session {
            request: r.clone(),
            file,
            offset: 0,
            digest: Sha256::new(),
            touched: Instant::now(),
        };
        let key = Uuid::new_v4().to_string();
        let step = session.step(&key);
        let mut uploads = self.uploads.lock().await;
        // Only undispatched sessions are in the table. A chunk holds the
        // lock until staged and a commit takes its file before network I/O.
        if uploads.len() >= 32
            && let Some(oldest) = uploads
                .iter()
                .min_by_key(|(_, s)| s.touched)
                .map(|(key, _)| key.clone())
        {
            uploads.remove(&oldest);
        }
        uploads.insert(key, session);
        Ok(step)
    }
    async fn upload_part(
        &self,
        r: &UploadRequest,
        checkpoint: &SecretString,
        offset: u64,
        bytes: Vec<u8>,
        _: &CancellationToken,
    ) -> Result<UploadStep> {
        self.target(r)?;
        let key = checkpoint.expose_secret();
        let mut uploads = self.uploads.lock().await;
        let session = uploads.get_mut(key).ok_or(Error::CheckpointInvalid)?;
        if session.request != *r
            || offset != session.offset
            || offset >= r.size
            || bytes.len() as u64 != PART.min(r.size - offset)
        {
            return Err(Error::Invalid);
        }
        // A cancelled or failed local write must not leave resumable partial bytes.
        let mut session = uploads.remove(key).ok_or(Error::CheckpointInvalid)?;
        session
            .file
            .write_all(&bytes)
            .await
            .map_err(|_| Error::InsufficientStorage)?;
        session.offset += bytes.len() as u64;
        session.digest.update(bytes);
        let step = session.step(key);
        uploads.insert(key.into(), session);
        Ok(step)
    }
    async fn inspect_upload(
        &self,
        r: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        use ProviderError::{Cancelled, NotFound, Throttled, Unavailable, VersionChanged};

        let path = self.target(r)?;
        let key = checkpoint.expose_secret();
        let step = || async {
            let mut uploads = self.uploads.lock().await;
            let session = uploads.get_mut(key).ok_or(Error::Uncertain)?;
            if session.request != *r {
                return Err(Error::CheckpointInvalid);
            }
            Ok(session.step(key))
        };
        step().await?;
        let terminal = match (&r.intent, self.stat(&path, false, cancel).await) {
            (UploadIntent::Create { .. }, Err(NotFound)) => return step().await,
            (UploadIntent::Replace { expected_etag, .. }, Ok(current))
                if current.etag.as_ref() == Some(expected_etag) =>
            {
                return step().await;
            }
            (_, Ok(_) | Err(NotFound | VersionChanged)) => Error::Conflict,
            (_, Err(e @ (Unavailable | Throttled(_) | Cancelled))) => return Err(e.into()),
            (_, Err(e)) => e.into(),
        };
        // A concurrent commit may have consumed the checkpoint during PROPFIND.
        self.take(r, key).await?;
        Err(terminal)
    }
    async fn commit_upload(
        &self,
        r: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let path = self.target(r)?;
        // Consume before dispatch. No code path puts this checkpoint back.
        let mut session = self.take(r, checkpoint.expose_secret()).await?;
        let staged: [u8; 32] = session.digest.finalize().into();
        if session.offset != r.size || hex::encode(staged) != r.sha256 {
            return Err(Error::Invalid);
        }
        session
            .file
            .flush()
            .await
            .map_err(|_| Error::InsufficientStorage)?;
        session.file.rewind().await.map_err(|_| Error::Invalid)?;
        let req = self
            .request(Method::PUT, &path, false)?
            .header("content-length", r.size)
            .body(session.file);
        let req = match &r.intent {
            UploadIntent::Create { .. } => req.header("if-none-match", "*"),
            UploadIntent::Replace { expected_etag, .. } if model::strong(expected_etag) => {
                req.header("if-match", expected_etag)
            }
            _ => return Err(Error::Invalid),
        };
        let res = dav::send(req, cancel).await.map_err(|e| match e {
            ProviderError::VersionChanged => Error::Conflict,
            ProviderError::Authentication
            | ProviderError::Permission
            | ProviderError::Throttled(_) => e.into(),
            _ => Error::Uncertain,
        })?;
        if !matches!(res.status().as_u16(), 200 | 201 | 204) {
            return Err(Error::Uncertain);
        }
        let mut tags = res.headers().get_all("etag").iter();
        let tag = tags
            .next()
            .and_then(|v| std::str::from_utf8(v.as_bytes()).ok());
        if tags.next().is_some() {
            return Err(Error::Uncertain);
        }
        let node = if let Some(tag) = tag.filter(|tag| model::strong(tag)) {
            model::node(&path, false, r.size, Some(tag.into()), 0)
        } else {
            drop(res);
            self.verify_put(&path, r.size, staged, cancel).await?
        };
        Ok(UploadStep::Complete(node))
    }
    async fn reconcile_upload(
        &self,
        r: &UploadRequest,
        _: Option<&SecretString>,
        _: &CancellationToken,
    ) -> Result<Reconciliation> {
        self.target(r)?;
        Err(Error::Uncertain)
    }
}
