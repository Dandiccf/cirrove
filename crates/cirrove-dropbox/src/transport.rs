use super::{DropboxProvider, SharingMetadata, valid_id, valid_revision};
use cirrove_core::{Node, NodeKind, ProviderError, upload::CreateDispatch};
use reqwest::{RequestBuilder, Response, StatusCode, header};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

const MAX_RPC_BODY: usize = 8 * 1024 * 1024;
const MAX_ERROR_BODY: usize = 16 * 1024;

/// Write rejections can include paths and upload-session identifiers.
pub(super) enum WriteError {
    Provider(ProviderError),
    Rejected(serde_json::Value),
    Status(u16),
}

impl From<ProviderError> for WriteError {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

#[derive(Deserialize)]
struct WriteRejection {
    error: serde_json::Value,
}

fn ascii_json(args: &impl Serialize) -> Result<String, ProviderError> {
    use std::fmt::Write as _;
    let json = serde_json::to_string(args)
        .map_err(|_| ProviderError::Protocol("invalid Dropbox content arguments"))?;
    let mut ascii = String::with_capacity(json.len());
    for character in json.chars() {
        if character.is_ascii() && character != '\u{7f}' {
            ascii.push(character);
        } else {
            for unit in character.encode_utf16(&mut [0; 2]) {
                write!(ascii, "\\u{unit:04x}")
                    .map_err(|_| ProviderError::Protocol("invalid Dropbox content arguments"))?;
            }
        }
    }
    Ok(ascii)
}

impl DropboxProvider {
    pub(super) async fn rpc<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        args: &impl Serialize,
    ) -> Result<T, ProviderError> {
        self.rpc_in_namespace(&self.scope.collection, endpoint, args)
            .await
    }

    pub(super) async fn rpc_in_namespace<T: DeserializeOwned>(
        &self,
        namespace: &str,
        endpoint: &str,
        args: &impl Serialize,
    ) -> Result<T, ProviderError> {
        let url = self
            .metadata
            .join(endpoint)
            .map_err(|_| ProviderError::Protocol("invalid Dropbox RPC endpoint"))?;
        let response = self
            .send(namespace, self.client.post(url).json(args))
            .await?;
        if response.status() != StatusCode::OK {
            return Err(ProviderError::Protocol(
                "unexpected Dropbox metadata status",
            ));
        }
        serde_json::from_slice(&bounded_body(response, MAX_RPC_BODY).await?)
            .map_err(|_| ProviderError::Protocol("invalid Dropbox metadata"))
    }

    pub(super) async fn write_rpc<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        args: &impl Serialize,
        dispatch: &mut CreateDispatch,
    ) -> Result<T, WriteError> {
        let url = self
            .metadata
            .join(endpoint)
            .map_err(|_| ProviderError::Protocol("invalid Dropbox RPC endpoint"))?;
        let bytes = self
            .write_response(self.client.post(url).json(args), dispatch)
            .await?;
        serde_json::from_slice(&bytes)
            .map_err(|_| ProviderError::Protocol("invalid Dropbox write response").into())
    }

    pub(super) async fn write_content(
        &self,
        endpoint: &str,
        args: &impl Serialize,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, WriteError> {
        let url = self
            .content
            .join(endpoint)
            .map_err(|_| ProviderError::Protocol("invalid Dropbox content endpoint"))?;
        self.write_response(
            self.client
                .post(url)
                .header("Dropbox-API-Arg", ascii_json(args)?)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(bytes),
            &mut CreateDispatch::Unknown,
        )
        .await
    }

    async fn write_response(
        &self,
        request: RequestBuilder,
        dispatch: &mut CreateDispatch,
    ) -> Result<Vec<u8>, WriteError> {
        // The carrier belongs to Home. Every write, including a resumed
        // session or second move, stays rooted in the selected namespace.
        self.check_write_carrier().await?;
        let response = self
            .send_response(&self.scope.collection, request, dispatch)
            .await?;
        match response.status() {
            StatusCode::OK => Ok(bounded_body(response, MAX_RPC_BODY).await?),
            StatusCode::CONFLICT => {
                let rejection: WriteRejection =
                    serde_json::from_slice(&bounded_body(response, MAX_ERROR_BODY).await?)
                        .map_err(|_| ProviderError::Protocol("invalid Dropbox write rejection"))?;
                if access_denied(&rejection.error) {
                    return Err(ProviderError::Permission.into());
                }
                Err(WriteError::Rejected(rejection.error))
            }
            StatusCode::UNAUTHORIZED => Err(ProviderError::Authentication.into()),
            StatusCode::FORBIDDEN | StatusCode::UNPROCESSABLE_ENTITY => {
                Err(ProviderError::Permission.into())
            }
            StatusCode::TOO_MANY_REQUESTS => Err(self.throttled(response).await.into()),
            StatusCode::SERVICE_UNAVAILABLE
                if response.headers().contains_key(header::RETRY_AFTER) =>
            {
                Err(self.throttled(response).await.into())
            }
            status => Err(WriteError::Status(status.as_u16())),
        }
    }

    async fn send(
        &self,
        namespace: &str,
        request: RequestBuilder,
    ) -> Result<Response, ProviderError> {
        let response = self
            .send_response(namespace, request, &mut CreateDispatch::Unknown)
            .await?;
        match response.status() {
            StatusCode::OK | StatusCode::PARTIAL_CONTENT => Ok(response),
            StatusCode::UNAUTHORIZED => Err(ProviderError::Authentication),
            StatusCode::FORBIDDEN | StatusCode::UNPROCESSABLE_ENTITY => {
                Err(ProviderError::Permission)
            }
            StatusCode::NOT_FOUND => Err(ProviderError::NotFound),
            StatusCode::CONFLICT => Err(conflict(response).await?),
            StatusCode::PRECONDITION_FAILED | StatusCode::RANGE_NOT_SATISFIABLE => {
                Err(ProviderError::VersionChanged)
            }
            StatusCode::TOO_MANY_REQUESTS => Err(self.throttled(response).await),
            StatusCode::SERVICE_UNAVAILABLE
                if response.headers().contains_key(header::RETRY_AFTER) =>
            {
                Err(self.throttled(response).await)
            }
            status if status.is_server_error() => Err(ProviderError::Unavailable),
            _ => Err(ProviderError::Protocol(
                "unexpected Dropbox response status",
            )),
        }
    }

    pub(super) async fn rooted(
        &self,
        namespace: &str,
        request: RequestBuilder,
    ) -> Result<RequestBuilder, ProviderError> {
        if let Some(wait) = self
            .cooldown
            .lock()
            .await
            .and_then(|until| until.checked_duration_since(Instant::now()))
        {
            return Err(ProviderError::Throttled(wait));
        }

        // Never let a change to Dropbox's default root retarget a collection.
        let path_root = serde_json::json!({
            ".tag": "namespace_id",
            "namespace_id": namespace,
        })
        .to_string();
        Ok(request
            .header("Dropbox-API-Path-Root", path_root)
            .header(header::ACCEPT_ENCODING, "identity"))
    }

    async fn send_response(
        &self,
        namespace: &str,
        request: RequestBuilder,
        dispatch: &mut CreateDispatch,
    ) -> Result<Response, ProviderError> {
        let request = self.rooted(namespace, request).await?;
        let token = self.tokens.access_token().await?;
        let first = request
            .try_clone()
            .ok_or(ProviderError::Protocol("invalid Dropbox request body"))?
            .bearer_auth(token.expose_secret());
        *dispatch = CreateDispatch::Unknown;
        let mut response = first.send().await.map_err(|_| ProviderError::Unavailable)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.tokens.invalidate(&token).await;
            let token = self.tokens.access_token().await?;
            response = request
                .bearer_auth(token.expose_secret())
                .send()
                .await
                .map_err(|_| ProviderError::Unavailable)?;
        }
        Ok(response)
    }

    async fn throttled(&self, response: Response) -> ProviderError {
        let retry = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(retry_after);
        if response.status() == StatusCode::SERVICE_UNAVAILABLE && retry.is_none() {
            return ProviderError::Unavailable;
        }
        let retry = retry
            .unwrap_or(Duration::from_secs(30))
            .clamp(Duration::from_secs(1), Duration::from_secs(86_400));
        let mut cooldown = self.cooldown.lock().await;
        let until = Instant::now() + retry;
        *cooldown = Some(cooldown.map_or(until, |existing| existing.max(until)));
        ProviderError::Throttled(retry)
    }

    pub(super) async fn download_range(
        &self,
        node: &Node,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>, ProviderError> {
        if node.kind != NodeKind::File {
            return Err(ProviderError::Protocol("Dropbox content requires a file"));
        }
        valid_id(&node.id)?;
        let revision = node
            .content_version
            .as_deref()
            .ok_or(ProviderError::VersionChanged)?;
        valid_revision(revision)?;
        let length = node.size.saturating_sub(offset).min(u64::from(length));
        if length == 0 {
            return Ok(Vec::new());
        }
        if self.mounted_share.is_some() {
            // A cached revision can outlive a file's membership in this share.
            let entry = self.lookup(&node.id).await.map_err(|error| match error {
                ProviderError::NotFound => ProviderError::VersionChanged,
                other => other,
            })?;
            if !matches!(entry, super::Entry::File { ref item, .. } if item.id == node.id) {
                return Err(ProviderError::VersionChanged);
            }
        }

        // Range headers and GET are supported by the Dropbox content-download
        // API. Request the saved revision, not the file's current path or head.
        let url = self
            .content
            .join("download")
            .map_err(|_| ProviderError::Protocol("invalid Dropbox download endpoint"))?;
        let end = offset + length - 1;
        let arguments = serde_json::json!({"path": format!("rev:{revision}")}).to_string();
        let response = self
            .send(
                &self.scope.collection,
                self.client
                    .get(url)
                    .header("Dropbox-API-Arg", arguments)
                    .header(header::RANGE, format!("bytes={offset}-{end}")),
            )
            .await
            .map_err(|error| match error {
                ProviderError::NotFound => ProviderError::VersionChanged,
                other => other,
            })?;
        let metadata: DownloadMetadata = response
            .headers()
            .get("Dropbox-API-Result")
            .and_then(|value| serde_json::from_slice(value.as_bytes()).ok())
            .ok_or(ProviderError::Protocol("invalid Dropbox download metadata"))?;
        if metadata.id != node.id || metadata.rev != revision || metadata.size != node.size {
            return Err(ProviderError::VersionChanged);
        }
        self.check_location(&metadata.sharing)
            .map_err(|_| ProviderError::VersionChanged)?;
        if response
            .headers()
            .get(header::CONTENT_ENCODING)
            .is_some_and(|encoding| !encoding.as_bytes().eq_ignore_ascii_case(b"identity"))
        {
            return Err(ProviderError::Protocol("encoded Dropbox download range"));
        }
        match response.status() {
            StatusCode::PARTIAL_CONTENT => {
                let expected = format!("bytes {offset}-{end}/{}", node.size);
                if response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    != Some(expected.as_str())
                {
                    return Err(ProviderError::Protocol("Dropbox download range mismatch"));
                }
            }
            StatusCode::OK if offset == 0 && length == node.size => {}
            _ => {
                return Err(ProviderError::Protocol(
                    "Dropbox did not honor download range",
                ));
            }
        }
        let length = usize::try_from(length)
            .map_err(|_| ProviderError::Protocol("oversized Dropbox download range"))?;
        let body = bounded_body(response, length).await?;
        if body.len() != length {
            return Err(ProviderError::Protocol("Dropbox download length mismatch"));
        }
        Ok(body)
    }
}

#[derive(Deserialize)]
struct DownloadMetadata {
    id: String,
    rev: String,
    size: u64,
    #[serde(flatten)]
    sharing: SharingMetadata,
}

pub(super) async fn bounded_body(
    mut response: Response,
    max: usize,
) -> Result<Vec<u8>, ProviderError> {
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(ProviderError::Protocol("oversized Dropbox response"));
    }
    let mut body = Vec::new();
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(|_| ProviderError::Unavailable)?
    {
        if bytes.len() > max - body.len() {
            return Err(ProviderError::Protocol("oversized Dropbox response"));
        }
        body.extend_from_slice(&bytes);
    }
    Ok(body)
}

fn access_denied(error: &serde_json::Value) -> bool {
    let tag = error[".tag"].as_str().unwrap_or_default();
    matches!(
        tag,
        "access_error" | "no_permission" | "no_write_permission"
    ) || matches!(
        error[tag][".tag"].as_str(),
        Some("access_error" | "no_permission" | "no_write_permission")
    )
}

pub(super) async fn conflict(response: Response) -> Result<ProviderError, ProviderError> {
    let data: serde_json::Value =
        serde_json::from_slice(&bounded_body(response, MAX_ERROR_BODY).await?)
            .map_err(|_| ProviderError::Protocol("invalid Dropbox error"))?;
    let error = &data["error"];
    if access_denied(error) {
        return Ok(ProviderError::Permission);
    }
    Ok(
        match (error[".tag"].as_str(), error["path"][".tag"].as_str()) {
            (Some("reset"), _) => ProviderError::CursorExpired,
            (Some("path"), Some("not_found" | "not_file" | "not_folder")) => {
                ProviderError::NotFound
            }
            (Some("path"), Some("restricted_content")) => ProviderError::Permission,
            _ => ProviderError::Protocol("unsupported Dropbox request error"),
        },
    )
}

pub(super) fn retry_after(value: &str) -> Option<Duration> {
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
