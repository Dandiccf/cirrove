use crate::{WebDav, dav, model};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, ProviderError,
    upload::{
        Reconciliation, Result, UploadError as Error, UploadIntent, UploadProgress, UploadProvider,
        UploadRequest, UploadStep,
    },
};
use reqwest::Method;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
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
}
impl Session {
    fn step(&self, checkpoint: &str) -> UploadStep {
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
        let session = Session {
            request: r.clone(),
            file,
            offset: 0,
            digest: Sha256::new(),
        };
        let key = Uuid::new_v4().to_string();
        let step = session.step(&key);
        let mut uploads = self.uploads.lock().await;
        if uploads.len() >= 32 {
            return Err(ProviderError::Unavailable.into());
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
        let path = self.target(r)?;
        let key = checkpoint.expose_secret();
        let step = || async {
            let uploads = self.uploads.lock().await;
            let session = uploads.get(key).ok_or(Error::Uncertain)?;
            if session.request != *r {
                return Err(Error::CheckpointInvalid);
            }
            Ok(session.step(key))
        };
        step().await?;
        match (&r.intent, self.stat(&path, false, cancel).await) {
            (UploadIntent::Create { .. }, Err(ProviderError::NotFound)) => (),
            (UploadIntent::Replace { expected_etag, .. }, Ok(current))
                if current.etag.as_ref() == Some(expected_etag) => {}
            (_, Ok(_) | Err(ProviderError::NotFound)) => return Err(Error::Conflict),
            (_, Err(e)) => return Err(e.into()),
        }
        step().await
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
        if session.offset != r.size || hex::encode(session.digest.finalize()) != r.sha256 {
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
        let node = if let Some(tag) = res.headers().get("etag") {
            let tag = tag.to_str().map_err(|_| Error::Uncertain)?;
            if !model::strong(tag) || res.headers().get_all("etag").iter().count() != 1 {
                return Err(Error::Uncertain);
            }
            model::node(&path, false, r.size, Some(tag.into()), 0)
        } else {
            let current = self
                .stat(&path, false, cancel)
                .await
                .map_err(|_| Error::Uncertain)?;
            if current.size != r.size || current.etag.is_none() {
                return Err(Error::Uncertain);
            }
            current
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
