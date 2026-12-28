//! Nextcloud WebDAV chunking v2. The vault stores only validated path
//! components. Every request is rebuilt against the configured instance.
use super::*;
use crate::{
    dav::{child, property_ok},
    transport::bounded_body,
};
use cirrove_core::upload::UploadProgress;
use reqwest::{Method, Url};
use roxmltree::Document;
use std::io::Read;

const CHUNK_SIZE: u32 = 10 * 1024 * 1024;
const MAX_CHUNKS: u64 = 10_000;
const DAV: &str = "DAV:";

#[derive(Serialize, Deserialize)]
pub(super) struct Transfer {
    transfer_id: String,
    path: Vec<String>,
    chunk_size: u32,
    next_chunk_index: u64,
    pub(super) offset: u64,
}

impl Transfer {
    pub(super) fn valid(&self, request: &UploadRequest, chunk_size: u32) -> bool {
        let size = u64::from(self.chunk_size);
        let Some((leaf, dir)) = self.path.split_last() else {
            return false;
        };
        self.transfer_id.len() == 32
            && self.transfer_id.bytes().all(|c| c.is_ascii_hexdigit())
            && self.path.iter().all(|s| valid_segment(s))
            && match &request.intent {
                UploadIntent::Create { parent, name } => {
                    leaf == name && (parent == ROOT_ID) == dir.is_empty()
                }
                UploadIntent::Replace { .. } => false,
            }
            && size > 0
            && self.chunk_size == chunk_size
            && request.size > size
            && request.size.div_ceil(size) <= MAX_CHUNKS
            && self.offset <= request.size
            && (self.offset == request.size || self.offset.is_multiple_of(size))
            && self.next_chunk_index == self.offset.div_ceil(size) + 1
    }

    fn url(&self, provider: &NextcloudProvider, part: &str) -> Result<Url> {
        Ok(provider
            .instance
            .upload_url(&provider.user_id, &self.transfer_id, part)?)
    }

    pub(super) fn length(&self, size: u64) -> u32 {
        (size - self.offset).min(u64::from(self.chunk_size)) as u32
    }

    fn next(self, request: &UploadRequest) -> Result<UploadStep> {
        let mut saved = Checkpoint::new(request);
        let offset = self.offset;
        let length = self.length(request.size);
        if length == 0 {
            saved.phase = Phase::CheckParent(self);
            Ok(UploadStep::Commit(saved.secret()?))
        } else {
            saved.phase = Phase::Parts(self);
            Ok(UploadStep::Continue(UploadProgress {
                checkpoint: saved.secret()?,
                offset,
                length,
            }))
        }
    }
}

fn method(name: &[u8]) -> Result<Method> {
    Method::from_bytes(name).map_err(|_| UploadError::Invalid)
}

impl NextcloudProvider {
    pub(super) fn chunk_size(&self) -> u32 {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(size) = self.test_chunk_size {
            return size;
        }
        CHUNK_SIZE
    }

    pub(super) async fn begin_chunks(
        &self,
        request: &UploadRequest,
        cancel: &CancellationToken,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        let chunk_size = self.chunk_size();
        if request.size.div_ceil(u64::from(chunk_size)) > MAX_CHUNKS {
            return Err(UploadError::Unsupported("Nextcloud chunk count limit"));
        }
        let path = match &request.intent {
            UploadIntent::Create { parent, name } => {
                *dispatch = CreateDispatch::Checking;
                if cancel.is_cancelled() {
                    return Err(UploadError::CreateNotSent(ProviderError::Cancelled));
                }
                let mut path = if parent == ROOT_ID {
                    Vec::new()
                } else {
                    let result = self
                        .upload_call(cancel, async {
                            self.resolve(parent).await.map_err(upload_lookup_error)
                        })
                        .await;
                    let entry = match result {
                        Err(UploadError::Uncertain) => {
                            return Err(UploadError::CreateNotSent(ProviderError::Cancelled));
                        }
                        Err(UploadError::Provider(e)) => return Err(UploadError::CreateNotSent(e)),
                        other => other?,
                    };
                    if !entry.collection {
                        return Err(UploadError::Conflict);
                    }
                    entry.path
                };
                path.push(name.clone());
                path
            }
            UploadIntent::Replace { .. } => return Err(UploadError::Invalid),
        };
        let mut random = [0u8; 16];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut random))
            .map_err(|_| ProviderError::Unavailable)?;
        let mut saved = Checkpoint::new(request);
        saved.phase = Phase::Allocate(Transfer {
            transfer_id: hex::encode(random),
            path,
            chunk_size,
            next_chunk_index: 1,
            offset: 0,
        });
        Ok(UploadStep::Allocate(saved.secret()?))
    }

    async fn recheck_target(&self, request: &UploadRequest, t: &Transfer) -> Result<()> {
        let valid = match &request.intent {
            UploadIntent::Create { parent, .. } => {
                let dir = &t.path[..t.path.len() - 1];
                let folder = self.stat(dir, true).await.map_err(upload_lookup_error)?;
                folder.collection && (parent == ROOT_ID || folder.id == *parent)
            }
            UploadIntent::Replace {
                item,
                expected_etag,
            } => {
                let file = self
                    .stat(&t.path, false)
                    .await
                    .map_err(upload_lookup_error)?;
                !file.collection && file.id == *item && entry_version(&file) == Some(expected_etag)
            }
        };
        if !valid {
            return Err(UploadError::Conflict);
        }
        Ok(())
    }

    pub(super) async fn allocate_chunks(
        &self,
        request: &UploadRequest,
        t: Transfer,
    ) -> Result<UploadStep> {
        self.recheck_target(request, &t).await?;
        let mkcol = self
            .client
            .request(method(b"MKCOL")?, t.url(self, "")?)
            .header("Destination", self.file_url(&t.path, false)?.as_str());
        let response = self
            .request_upload(mkcol, &mut CreateDispatch::Unknown)
            .await?;
        if response.status() != StatusCode::CREATED {
            upload_status(response.status(), &request.intent)?;
            return Err(UploadError::Uncertain);
        }
        t.next(request)
    }

    pub(super) async fn put_chunk(
        &self,
        request: &UploadRequest,
        mut t: Transfer,
        bytes: Vec<u8>,
    ) -> Result<UploadStep> {
        let url = t.url(self, &format!("{:016}", t.next_chunk_index))?;
        let length = bytes.len() as u64;
        let put = self
            .client
            .put(url)
            .header("Destination", self.file_url(&t.path, false)?.as_str())
            .header("OC-Total-Length", request.size)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes);
        let response = self
            .request_upload(put, &mut CreateDispatch::Unknown)
            .await?;
        match response.status() {
            StatusCode::CREATED | StatusCode::NO_CONTENT => {}
            StatusCode::NOT_FOUND => return Err(UploadError::SessionGone),
            status => upload_status(status, &request.intent)?,
        }
        t.offset += length;
        t.next_chunk_index += 1;
        t.next(request)
    }

    pub(super) async fn inspect_chunks(
        &self,
        request: &UploadRequest,
        mut t: Transfer,
        allocating: bool,
    ) -> Result<UploadStep> {
        let root = t.url(self, "")?;
        let listing = self
            .client
            .request(method(b"PROPFIND")?, root.clone())
            .header("Depth", "1")
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(concat!(
                r#"<d:propfind xmlns:d="DAV:"><d:prop>"#,
                "<d:resourcetype/><d:getcontentlength/></d:prop></d:propfind>"
            ));
        let response = self.write_request(listing).await?;
        match response.status() {
            StatusCode::NOT_FOUND => return Err(UploadError::SessionGone),
            StatusCode::FORBIDDEN => return Err(ProviderError::Permission.into()),
            StatusCode::MULTI_STATUS => {}
            status if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT => {
                return Err(ProviderError::Unavailable.into());
            }
            _ => return Err(UploadError::Uncertain),
        }
        let body = bounded_body(response, 8 * 1024 * 1024).await?;
        let text = std::str::from_utf8(&body).map_err(|_| UploadError::Uncertain)?;
        let document = Document::parse(text).map_err(|_| UploadError::Uncertain)?;
        let listing = document.root_element();
        if !listing.has_tag_name((DAV, "multistatus")) {
            return Err(UploadError::Uncertain);
        }
        let size = u64::from(t.chunk_size);
        let mut seen = vec![false; request.size.div_ceil(size) as usize];
        let mut roots = 0;
        let mut virtual_files = 0;
        let mut target_files = 0;
        for row in listing.children().filter(|n| n.is_element()) {
            if !row.has_tag_name((DAV, "response")) || child(row, (DAV, "status")).is_some() {
                return Err(UploadError::Uncertain);
            }
            let href = child(row, (DAV, "href"))
                .and_then(|n| n.text())
                .ok_or(UploadError::Uncertain)?;
            let path = self.instance.href_path(href, &root)?;
            let kind = property_ok(row, (DAV, "resourcetype")).ok_or(UploadError::Uncertain)?;
            let folder = child(kind, (DAV, "collection")).is_some();
            match path.as_slice() {
                [] if folder => roots += 1,
                [name] if !folder && name == ".file" => virtual_files += 1,
                [name] if !folder && name == ".target" => target_files += 1,
                [name]
                    if !folder
                        && !name.is_empty()
                        && name.len() <= 16
                        && name.bytes().all(|c| c.is_ascii_digit()) =>
                {
                    let index = name
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| n.checked_sub(1))
                        .ok_or(UploadError::Uncertain)?;
                    let present = seen.get_mut(index).ok_or(UploadError::Uncertain)?;
                    let length = property_ok(row, (DAV, "getcontentlength"))
                        .and_then(|n| n.text())
                        .and_then(|s| s.parse::<u64>().ok());
                    if *present || length != Some(size.min(request.size - index as u64 * size)) {
                        return Err(UploadError::Uncertain);
                    }
                    *present = true;
                }
                _ => return Err(UploadError::Uncertain),
            }
        }
        let count = seen.iter().take_while(|&&v| v).count();
        // Only the single in-flight part can have advanced without its
        // checkpoint. Never commit a foreign suffix, gap or duplicate.
        if roots != 1
            || virtual_files > 1
            || target_files > 1
            || seen[count..].contains(&true)
            || (allocating && count != 0)
            || count as u64 > t.next_chunk_index
        {
            return Err(UploadError::Uncertain);
        }
        t.next_chunk_index = count as u64 + 1;
        t.offset = (count as u64 * size).min(request.size);
        t.next(request)
    }

    async fn abort_chunks(&self, t: &Transfer) {
        if let Ok(url) = t.url(self, "") {
            let delete = self.client.delete(url).timeout(Duration::from_secs(5));
            let _ = self.write_request(delete).await;
        }
    }

    pub(super) async fn prepare_commit_chunks(
        &self,
        request: &UploadRequest,
        t: Transfer,
    ) -> Result<UploadStep> {
        if !matches!(request.intent, UploadIntent::Create { .. }) {
            return Err(UploadError::Invalid);
        }
        let check = self.recheck_target(request, &t).await;
        if matches!(check, Err(UploadError::Conflict)) {
            self.abort_chunks(&t).await;
        }
        check?;
        let mut saved = Checkpoint::new(request);
        saved.phase = Phase::CommitSent(t);
        Ok(UploadStep::Commit(saved.secret()?))
    }

    pub(super) async fn commit_chunks(
        &self,
        request: &UploadRequest,
        t: Transfer,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        let result = self.move_chunks(request, &t, dispatch).await;
        if matches!(result, Err(UploadError::Conflict)) {
            self.abort_chunks(&t).await;
        }
        result
    }

    async fn move_chunks(
        &self,
        request: &UploadRequest,
        t: &Transfer,
        dispatch: &mut CreateDispatch,
    ) -> Result<UploadStep> {
        if !matches!(request.intent, UploadIntent::Create { .. }) {
            return Err(UploadError::Invalid);
        }
        // SabreDAV checks If-Match and If-None-Match against the staging `.file`
        // source rather than Destination, while Overwrite: F checks Destination.
        let assemble = self
            .client
            .request(method(b"MOVE")?, t.url(self, ".file")?)
            .header("Destination", self.file_url(&t.path, false)?.as_str())
            .header("OC-Total-Length", request.size)
            .header("Overwrite", "F")
            .timeout(STREAM_TIMEOUT);
        let response = match self.request_upload(assemble, dispatch).await {
            Ok(response) => response,
            Err(error @ UploadError::Provider(ProviderError::Authentication)) => {
                // HTTP 401 came from the MOVE response itself before assembly.
                *dispatch = CreateDispatch::Checking;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        if matches!(
            response.status(),
            StatusCode::LOCKED | StatusCode::INSUFFICIENT_STORAGE | StatusCode::FORBIDDEN
        ) {
            // Explicit pre-assembly MOVE refusals leave staging intact; any
            // error during post-201 receipt readback keeps Unknown.
            *dispatch = CreateDispatch::Checking;
        }
        upload_status(response.status(), &request.intent)?;
        self.upload_receipt(request, &t.path, response, true).await
    }
}
