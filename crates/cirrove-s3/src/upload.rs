use crate::{
    S3, model, sigv4,
    transport::{Request, field, header, parse, xml},
};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, ProviderError,
    upload::{
        Reconciliation, Result, UploadError as Error, UploadIntent, UploadProgress, UploadProvider,
        UploadRequest, UploadStep,
    },
};
use reqwest::Method;
use ring::hmac;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, digest::common::hazmat::SerializableState};

const PART: u64 = 8 * 1024 * 1024;
const MARKER: &str = "x-amz-meta-cirrove-upload";

/// Only confirmed parts advance the digest. After a lost UploadPart response
/// we re-send that part at the same ordinal, never adopt bytes by size alone.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    #[serde(skip_serializing_if = "String::is_empty")]
    seal: String,
    nonce: uuid::Uuid,
    upload_id: Option<String>,
    parts: Vec<String>,
    digest: String,
}
impl Session {
    fn offset(&self, size: u64) -> u64 {
        (self.parts.len() as u64 * PART).min(size)
    }
    fn step(mut self, s3: &S3, request: &UploadRequest) -> Result<UploadStep> {
        let size = request.size;
        let bytes = serde_json::to_vec(&self).map_err(|_| Error::Invalid)?;
        self.seal = hex::encode(hmac::sign(&s3.checkpoint_key(request)?, &bytes).as_ref());
        let offset = self.offset(size);
        let checkpoint =
            SecretString::from(serde_json::to_string(&self).map_err(|_| Error::Invalid)?);
        if offset == size {
            return Ok(UploadStep::Commit(checkpoint));
        }
        Ok(UploadStep::Continue(UploadProgress {
            checkpoint,
            offset,
            length: PART.min(size - offset) as u32,
        }))
    }
    fn restore(&self) -> Result<Sha256> {
        let bytes = hex::decode(&self.digest).map_err(|_| Error::CheckpointInvalid)?;
        <Sha256 as SerializableState>::deserialize(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| Error::CheckpointInvalid)?,
        )
        .map_err(|_| Error::CheckpointInvalid)
    }
}

fn condition(request: &mut Request<'_>, r: &UploadRequest) {
    match &r.intent {
        UploadIntent::Create { .. } => request.headers.insert("if-none-match", "*".into()),
        UploadIntent::Replace { expected_etag, .. } => {
            request.headers.insert("if-match", expected_etag.clone())
        }
    };
}
fn upload_error(e: ProviderError) -> Error {
    match e {
        ProviderError::VersionChanged => Error::Conflict,
        ProviderError::NotFound => Error::SessionGone,
        _ => e.into(),
    }
}
fn commit_error(e: ProviderError) -> Error {
    match e {
        ProviderError::VersionChanged => Error::Conflict,
        ProviderError::Permission | ProviderError::Authentication | ProviderError::Throttled(_) => {
            e.into()
        }
        _ => Error::Uncertain,
    }
}
impl S3 {
    fn upload_key(&self, r: &UploadRequest) -> Result<String> {
        self.check(&r.scope, true)?;
        r.require_file_bytes()?;
        let key = match &r.intent {
            UploadIntent::Create { parent, name } => {
                model::destination(parent, name).map_err(|_| Error::Invalid)?
            }
            UploadIntent::Replace {
                item,
                expected_etag,
            } => {
                model::etag(expected_etag).map_err(|_| Error::Invalid)?;
                model::object(item).map_err(|_| Error::Invalid)?.into()
            }
        };
        if self.prefix.len() + key.len() > 1024 || r.size > PART * 10000 {
            return Err(Error::Invalid);
        }
        Ok(key)
    }
    // Bind all saved progress (including the provider upload ID and SHA-256
    // state) to these credentials, the configured target and the sealed edit.
    // A changed secret invalidates the session instead of authorizing a replay.
    fn checkpoint_key(&self, r: &UploadRequest) -> Result<hmac::Key> {
        let master = hmac::Key::new(
            hmac::HMAC_SHA256,
            self.signer.secret.expose_secret().as_bytes(),
        );
        let context = format!(
            "cirrove-s3-checkpoint-v1/{}/{}",
            self.subject(),
            serde_json::to_string(r).map_err(|_| Error::Invalid)?
        );
        Ok(hmac::Key::new(
            hmac::HMAC_SHA256,
            hmac::sign(&master, context.as_bytes()).as_ref(),
        ))
    }
    fn session(&self, r: &UploadRequest, checkpoint: &SecretString) -> Result<Session> {
        let mut s: Session = serde_json::from_str(checkpoint.expose_secret())
            .map_err(|_| Error::CheckpointInvalid)?;
        let seal =
            hex::decode(std::mem::take(&mut s.seal)).map_err(|_| Error::CheckpointInvalid)?;
        let bytes = serde_json::to_vec(&s).map_err(|_| Error::CheckpointInvalid)?;
        if hmac::verify(&self.checkpoint_key(r)?, &bytes, &seal).is_err()
            || (r.size > PART) != s.upload_id.is_some()
            || s.upload_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 4096)
            || s.parts.len() as u64 > r.size.div_ceil(PART)
            || (r.size <= PART && !s.parts.is_empty())
            || s.parts.iter().any(|tag| model::etag(tag).is_err())
            || (r.size > PART && s.digest.is_empty() != (s.offset(r.size) == r.size))
        {
            return Err(Error::CheckpointInvalid);
        }
        Ok(s)
    }
    pub async fn abort_upload(
        &self,
        r: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let key = self.upload_key(r)?;
        let session = self.session(r, checkpoint)?;
        if let Some(id) = session.upload_id {
            let mut req = Request::new(Method::DELETE, Some(&key));
            req.query.push(("uploadId", &id));
            match req.send(self, cancel).await {
                Ok(_) | Err(ProviderError::NotFound) => (),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    async fn put(
        &self,
        r: &UploadRequest,
        key: &str,
        s: &Session,
        data: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        if sigv4::sha256(&data) != r.sha256 {
            return Err(Error::Invalid);
        }
        let mut req = Request::new(Method::PUT, Some(key));
        condition(&mut req, r);
        req.headers.insert(MARKER, s.nonce.to_string());
        req.body = data;
        let res = req.send(self, cancel).await.map_err(commit_error)?;
        let tag = header(&res, "etag").ok_or(Error::Uncertain)?;
        let node = model::node(key, r.size, Some(tag), 0).map_err(|_| Error::Uncertain)?;
        Ok(UploadStep::Complete(node))
    }
    // Metadata can survive a replacement. Hash only the revision observed by HEAD,
    // with an exact byte budget even when the response is chunked.
    async fn verify_content(
        &self,
        key: &str,
        tag: &str,
        request: &UploadRequest,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let mut get = Request::new(Method::GET, Some(key));
        get.headers.insert("if-match", tag.into());
        let mut response = get.send(self, cancel).await.map_err(|_| Error::Uncertain)?;
        if response.status() != 200
            || header(&response, "etag") != Some(tag)
            || response.content_length().is_some_and(|n| n != request.size)
            || header(&response, "content-encoding").is_some_and(|v| v != "identity")
        {
            return Err(Error::Uncertain);
        }
        let mut remaining = request.size;
        let mut digest = Sha256::new();
        while let Some(chunk) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::Uncertain),
            chunk = response.chunk() => chunk.map_err(|_| Error::Uncertain)?,
        } {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or(Error::Uncertain)?;
            digest.update(&chunk);
        }
        if remaining != 0 || hex::encode(digest.finalize()) != request.sha256 {
            return Err(Error::Uncertain);
        }
        Ok(())
    }
    async fn recover_upload(
        &self,
        key: &str,
        r: &UploadRequest,
        s: &Session,
        cancel: &CancellationToken,
    ) -> Result<Reconciliation> {
        // A completed multipart upload retires its ID. Neither a missing key
        // nor the original ETag rules out a commit followed by a restore.
        let open = if let Some(id) = &s.upload_id {
            match self.list_parts(key, r, s, id, cancel).await {
                Ok(()) => true,
                Err(Error::SessionGone) => false,
                Err(e) => return Err(e),
            }
        } else {
            false
        };
        let precondition_holds = match self.head(key, cancel).await {
            Ok((node, headers)) => {
                if node.size == r.size
                    && headers
                        .get(MARKER)
                        .is_some_and(|v| v == s.nonce.to_string().as_str())
                {
                    self.verify_content(
                        key,
                        node.etag.as_deref().ok_or(Error::Uncertain)?,
                        r,
                        cancel,
                    )
                    .await?;
                    return Ok(Reconciliation::Committed(node));
                }
                matches!(&r.intent, UploadIntent::Replace { expected_etag, .. }
                    if node.etag.as_ref() == Some(expected_etag))
            }
            Err(ProviderError::NotFound) => matches!(r.intent, UploadIntent::Create { .. }),
            Err(e) => return Err(e.into()),
        };
        if !open {
            Err(Error::Uncertain)
        } else if precondition_holds {
            Ok(Reconciliation::Uncommitted)
        } else {
            Ok(Reconciliation::Conflict)
        }
    }
    async fn list_parts(
        &self,
        key: &str,
        r: &UploadRequest,
        s: &Session,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let mut count = 0usize;
        loop {
            let start = count;
            let mut req = Request::new(Method::GET, Some(key));
            let marker = start.to_string();
            req.query.push(("uploadId", id));
            if start > 0 {
                req.query.push(("part-number-marker", &marker))
            }
            let body = xml(req.send(self, cancel).await.map_err(upload_error)?, cancel).await?;
            let doc = parse(&body, "ListPartsResult")?;
            let root = doc.root_element();
            if field(root, "UploadId")? != id
                || field(root, "Key")? != format!("{}{key}", self.prefix)
                || field(root, "Bucket")? != self.scope.collection
            {
                return Err(Error::CheckpointInvalid);
            }
            for part in root.children().filter(|n| n.has_tag_name("Part")) {
                let offset = count as u64 * PART;
                if offset >= r.size
                    || field(part, "PartNumber")?.parse::<usize>() != Ok(count + 1)
                    || field(part, "Size")?.parse::<u64>() != Ok(PART.min(r.size - offset))
                    || count > s.parts.len()
                {
                    return Err(Error::CheckpointInvalid);
                }
                let tag = model::etag(field(part, "ETag")?)?;
                if s.parts.get(count).is_some_and(|expected| tag != expected) {
                    return Err(Error::CheckpointInvalid);
                }
                count += 1;
            }
            match field(root, "IsTruncated")? {
                "false" if count >= s.parts.len() => return Ok(()),
                "true"
                    if count > start
                        && field(root, "NextPartNumberMarker")?.parse::<usize>() == Ok(count) => {}
                _ => return Err(Error::CheckpointInvalid),
            }
        }
    }
}

#[async_trait]
impl UploadProvider for S3 {
    async fn begin_upload(
        &self,
        r: &UploadRequest,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let key = self.upload_key(r)?;
        // A folder collision requires space for at least one more slash.
        if matches!(r.intent, UploadIntent::Create { .. })
            && self.prefix.len() + key.len() < 1024
            && self.has_folder(&key, cancel).await?
        {
            return Err(Error::Conflict);
        }
        let mut s = Session {
            seal: String::new(),
            nonce: uuid::Uuid::new_v4(),
            upload_id: None,
            parts: Vec::new(),
            digest: String::new(),
        };
        if r.size > PART {
            let mut req = Request::new(Method::POST, Some(&key));
            req.query.push(("uploads", ""));
            req.headers.insert(MARKER, s.nonce.to_string());
            let body = xml(req.send(self, cancel).await.map_err(commit_error)?, cancel)
                .await
                .map_err(|_| Error::Uncertain)?;
            let doc =
                parse(&body, "InitiateMultipartUploadResult").map_err(|_| Error::Uncertain)?;
            let root = doc.root_element();
            let id = field(root, "UploadId").map_err(|_| Error::Uncertain)?;
            if id.is_empty()
                || id.len() > 4096
                || field(root, "Key")? != format!("{}{key}", self.prefix)
                || field(root, "Bucket")? != self.scope.collection
            {
                return Err(Error::Uncertain);
            }
            s.upload_id = Some(id.into());
            s.digest = hex::encode(Sha256::new().serialize());
        }
        s.step(self, r)
    }
    async fn inspect_upload(
        &self,
        r: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let key = self.upload_key(r)?;
        let s = self.session(r, checkpoint)?;
        match self.recover_upload(&key, r, &s, cancel).await? {
            Reconciliation::Committed(node) => Ok(UploadStep::Complete(node)),
            Reconciliation::Uncommitted => s.step(self, r),
            Reconciliation::Conflict => Err(Error::Conflict),
            _ => Err(Error::Uncertain),
        }
    }
    async fn upload_part(
        &self,
        r: &UploadRequest,
        checkpoint: &SecretString,
        offset: u64,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let key = self.upload_key(r)?;
        let mut s = self.session(r, checkpoint)?;
        if offset != s.offset(r.size)
            || offset >= r.size
            || bytes.len() as u64 != PART.min(r.size - offset)
        {
            return Err(Error::Invalid);
        }
        let Some(id) = &s.upload_id else {
            return self.put(r, &key, &s, bytes, cancel).await;
        };
        let mut digest = s.restore()?;
        digest.update(&bytes);
        if offset + bytes.len() as u64 == r.size {
            if hex::encode(digest.finalize()) != r.sha256 {
                let _ = self.abort_upload(r, checkpoint, cancel).await;
                return Err(Error::Invalid);
            }
            s.digest.clear();
        } else {
            s.digest = hex::encode(digest.serialize());
        }
        let number = (s.parts.len() + 1).to_string();
        let mut req = Request::new(Method::PUT, Some(&key));
        req.query = vec![("partNumber", &number), ("uploadId", id)];
        req.body = bytes;
        let res = match req.send(self, cancel).await.map_err(upload_error) {
            Err(Error::Conflict) => {
                let _ = self.abort_upload(r, checkpoint, cancel).await;
                return Err(Error::Conflict);
            }
            other => other?,
        };
        let tag = model::etag(header(&res, "etag").ok_or(Error::Uncertain)?)?;
        s.parts.push(tag.into());
        s.step(self, r)
    }
    async fn commit_upload(
        &self,
        r: &UploadRequest,
        checkpoint: &SecretString,
        cancel: &CancellationToken,
    ) -> Result<UploadStep> {
        let key = self.upload_key(r)?;
        let s = self.session(r, checkpoint)?;
        if s.offset(r.size) != r.size {
            return Err(Error::Invalid);
        }
        let Some(id) = &s.upload_id else {
            return self.put(r, &key, &s, vec![], cancel).await;
        };
        let mut body = String::from("<CompleteMultipartUpload>");
        for (i, tag) in s.parts.iter().enumerate() {
            let safe = tag
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            body.push_str(&format!(
                "<Part><PartNumber>{}</PartNumber><ETag>{safe}</ETag></Part>",
                i + 1
            ));
        }
        body.push_str("</CompleteMultipartUpload>");
        let mut req = Request::new(Method::POST, Some(&key));
        req.query.push(("uploadId", id));
        req.headers.insert("content-type", "application/xml".into());
        condition(&mut req, r);
        req.body = body.into_bytes();
        let result = async {
            let body = xml(req.send(self, cancel).await.map_err(commit_error)?, cancel)
                .await
                .map_err(|_| Error::Uncertain)?;
            // S3 may return HTTP 200 and stream an Error element after the headers.
            if let Ok(doc) = parse(body.trim_start(), "Error") {
                return match field(doc.root_element(), "Code") {
                    Ok("PreconditionFailed" | "ConditionalRequestConflict") => Err(Error::Conflict),
                    _ => Err(Error::Uncertain),
                };
            }
            let doc = parse(body.trim_start(), "CompleteMultipartUploadResult")
                .map_err(|_| Error::Uncertain)?;
            let root = doc.root_element();
            if field(root, "Bucket").ok() != Some(&self.scope.collection)
                || field(root, "Key").ok() != Some(format!("{}{key}", self.prefix).as_str())
            {
                return Err(Error::Uncertain);
            }
            let tag = field(root, "ETag").map_err(|_| Error::Uncertain)?;
            Ok(UploadStep::Complete(
                model::node(&key, r.size, Some(tag), 0).map_err(|_| Error::Uncertain)?,
            ))
        }
        .await;
        if matches!(result, Err(Error::Conflict)) {
            let _ = self.abort_upload(r, checkpoint, cancel).await;
        }
        result
    }
    async fn reconcile_upload(
        &self,
        r: &UploadRequest,
        checkpoint: Option<&SecretString>,
        cancel: &CancellationToken,
    ) -> Result<Reconciliation> {
        let key = self.upload_key(r)?;
        let s = self.session(r, checkpoint.ok_or(Error::Uncertain)?)?;
        self.recover_upload(&key, r, &s, cancel).await
    }
}
