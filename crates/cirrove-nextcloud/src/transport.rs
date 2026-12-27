use super::{
    NextcloudProvider,
    dav::{self, Entry},
    valid_id,
};
use cirrove_core::{Node, NodeKind, ProviderError, upload::CreateDispatch};
use reqwest::{Method, RequestBuilder, Response, StatusCode, Url, header};
use secrecy::ExposeSecret;
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

const MAX_DAV_BODY: usize = 8 * 1024 * 1024;

impl NextcloudProvider {
    pub(super) async fn propfind(
        &self,
        url: &Url,
        children: bool,
    ) -> Result<Vec<Entry>, ProviderError> {
        let method = Method::from_bytes(b"PROPFIND")
            .map_err(|_| ProviderError::Protocol("invalid DAV method"))?;
        let request = self
            .client
            .request(method, url.clone())
            .header("Depth", if children { "1" } else { "0" })
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(dav::propfind_body());
        self.multistatus(request).await
    }

    pub(super) async fn search(&self, id: &str) -> Result<Entry, ProviderError> {
        if !valid_id(id) {
            return Err(ProviderError::Protocol("invalid Nextcloud file ID"));
        }
        let method = Method::from_bytes(b"SEARCH")
            .map_err(|_| ProviderError::Protocol("invalid DAV method"))?;
        let url = self.instance.endpoint(&["remote.php", "dav", ""])?;
        let user = self
            .home
            .path_segments()
            .and_then(|mut segments| segments.nth_back(1))
            .ok_or(ProviderError::Protocol("invalid Nextcloud home path"))?;
        let request = self
            .client
            .request(method, url)
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(dav::search_body(user, id));
        let mut entries = self.multistatus(request).await?;
        match entries.pop() {
            None => Err(ProviderError::NotFound),
            Some(entry) if entries.is_empty() && entry.id == id && !entry.path.is_empty() => {
                Ok(entry)
            }
            _ => Err(ProviderError::Protocol(
                "ambiguous or unrelated Nextcloud search result",
            )),
        }
    }

    async fn multistatus(&self, request: RequestBuilder) -> Result<Vec<Entry>, ProviderError> {
        let response = self.send(request).await?;
        if response.status() != StatusCode::MULTI_STATUS {
            return Err(ProviderError::Protocol(
                "Nextcloud DAV request did not return multistatus",
            ));
        }
        let body = bounded_body(response, MAX_DAV_BODY).await?;
        dav::parse_multi_status(&self.instance, &self.home, &body)
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, ProviderError> {
        let response = self.write_request(request).await?;
        match response.status() {
            StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::MULTI_STATUS => Ok(response),
            StatusCode::FORBIDDEN => Err(ProviderError::Permission),
            StatusCode::NOT_FOUND => Err(ProviderError::NotFound),
            StatusCode::PRECONDITION_FAILED | StatusCode::RANGE_NOT_SATISFIABLE => {
                Err(ProviderError::VersionChanged)
            }
            status if status.is_server_error() => Err(ProviderError::Unavailable),
            _ => Err(ProviderError::Protocol("unexpected Nextcloud DAV status")),
        }
    }

    // Keep method-specific receipts and DAV conflicts available to the write
    // adapters. Authentication and cooldown behavior are shared with reads.
    pub(super) async fn write_request(
        &self,
        request: RequestBuilder,
    ) -> Result<Response, ProviderError> {
        self.send_tracking_create(request, &mut CreateDispatch::Unknown)
            .await
    }

    pub(super) async fn send_tracking_create(
        &self,
        request: RequestBuilder,
        dispatch: &mut CreateDispatch,
    ) -> Result<Response, ProviderError> {
        if let Some(wait) = self
            .cooldown
            .lock()
            .await
            .and_then(|until| until.checked_duration_since(Instant::now()))
        {
            return Err(ProviderError::Throttled(wait));
        }
        let password = self.tokens.access_token().await?;
        let request = request
            .basic_auth(&self.login_name, Some(password.expose_secret()))
            .header(header::ACCEPT_ENCODING, "identity");
        *dispatch = CreateDispatch::Unknown;
        let response = request
            .send()
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        match response.status() {
            StatusCode::UNAUTHORIZED => {
                self.tokens.invalidate(&password).await;
                Err(ProviderError::Authentication)
            }
            status @ (StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE) => {
                let retry = response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(retry_after);
                if status == StatusCode::SERVICE_UNAVAILABLE && retry.is_none() {
                    return Err(ProviderError::Unavailable);
                }
                let delay = retry
                    .unwrap_or(Duration::from_secs(30))
                    .clamp(Duration::from_secs(1), Duration::from_secs(86_400));
                let mut cooldown = self.cooldown.lock().await;
                let until = Instant::now() + delay;
                *cooldown = Some(cooldown.map_or(until, |existing| existing.max(until)));
                Err(ProviderError::Throttled(delay))
            }
            _ => Ok(response),
        }
    }

    pub(super) async fn download_range(
        &self,
        node: &Node,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>, ProviderError> {
        if node.kind != NodeKind::File || !valid_id(&node.id) {
            return Err(ProviderError::Protocol(
                "Nextcloud content requires a valid file",
            ));
        }
        let version = node
            .etag
            .as_deref()
            .filter(|etag| dav::strong_etag(etag))
            .ok_or(ProviderError::VersionChanged)?;
        let length = node.size.saturating_sub(offset).min(u64::from(length));
        if length == 0 {
            return Ok(Vec::new());
        }

        // A path captured by a prior list can now belong to a different file.
        // Resolve it by stable ID, gate the bytes on the exact ETag, then check
        // ID and ETag again because the GET response does not return file ID.
        let current = self.resolve(&node.id).await.map_err(gone_revision)?;
        check_version(&current, node, version)?;
        let url = self.file_url(&current.path, false)?;
        let end = offset + length - 1;
        let response = self
            .send(
                self.client
                    .get(url)
                    .header(header::IF_MATCH, version)
                    .header(header::RANGE, format!("bytes={offset}-{end}")),
            )
            .await
            .map_err(gone_revision)?;
        if response
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            != Some(version)
        {
            return Err(ProviderError::VersionChanged);
        }
        if response
            .headers()
            .get(header::CONTENT_ENCODING)
            .is_some_and(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
        {
            return Err(ProviderError::Protocol("encoded Nextcloud download range"));
        }
        match response.status() {
            StatusCode::PARTIAL_CONTENT => {
                let expected = format!("bytes {offset}-{end}/{}", node.size);
                if response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                    != Some(expected.as_str())
                {
                    return Err(ProviderError::Protocol("Nextcloud download range mismatch"));
                }
            }
            StatusCode::OK if offset == 0 && length == node.size => {}
            _ => {
                return Err(ProviderError::Protocol(
                    "Nextcloud did not honor download range",
                ));
            }
        }
        let length = usize::try_from(length)
            .map_err(|_| ProviderError::Protocol("oversized Nextcloud download range"))?;
        let bytes = bounded_body(response, length).await?;
        if bytes.len() != length {
            return Err(ProviderError::Protocol(
                "Nextcloud download length mismatch",
            ));
        }
        let confirmed = self
            .stat(&current.path, false)
            .await
            .map_err(gone_revision)?;
        check_version(&confirmed, node, version)?;
        Ok(bytes)
    }
}

fn gone_revision(error: ProviderError) -> ProviderError {
    match error {
        ProviderError::NotFound => ProviderError::VersionChanged,
        other => other,
    }
}

fn check_version(entry: &Entry, node: &Node, version: &str) -> Result<(), ProviderError> {
    if entry.id == node.id
        && !entry.collection
        && entry.size == node.size
        && entry.etag.as_deref() == Some(version)
    {
        Ok(())
    } else {
        Err(ProviderError::VersionChanged)
    }
}

pub(super) async fn bounded_body(
    mut response: Response,
    max: usize,
) -> Result<Vec<u8>, ProviderError> {
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(ProviderError::Protocol("oversized Nextcloud response"));
    }
    let mut body = Vec::new();
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(|_| ProviderError::Unavailable)?
    {
        if bytes.len() > max - body.len() {
            return Err(ProviderError::Protocol("oversized Nextcloud response"));
        }
        body.extend_from_slice(&bytes);
    }
    Ok(body)
}

fn retry_after(value: &str) -> Option<Duration> {
    value
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
        .or_else(|| {
            httpdate::parse_http_date(value).ok().map(|date| {
                date.duration_since(SystemTime::now())
                    .unwrap_or(Duration::ZERO)
            })
        })
}
