//! Google Drive v3 sharing inquiry and two-phase confirmed `permissions.create` dispatch.
use super::*;
use cirrove_core::{
    CancellationToken, Priority,
    sharing::{
        CreatedShareLink, NativeSharingOptions, PreparedShareLink, ProviderSharingInquiry,
        ShareAccess, ShareAudience, ShareConfirmation, ShareError, ShareLinkParams,
        ShareRestrictionCode, ShareTargetKind,
    },
};
use reqwest::{Method, StatusCode};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use tokio::sync::OwnedSemaphorePermit;

const SHARING_FIELDS: &str =
    "id,name,mimeType,driveId,trashed,version,webViewLink,capabilities(canShare)";
const PERMISSION_FIELDS: &str = "id,type,role,allowFileDiscovery";
const DOMAIN_PERMISSION_FIELDS: &str = "id,type,role,domain,allowFileDiscovery";
const MAX_SHARE_REPLY_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrUint {
    Text(String),
    Number(u64),
}

impl StringOrUint {
    fn into_digits(self) -> Option<String> {
        match self {
            Self::Text(text)
                if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                Some(text)
            }
            Self::Number(num) => Some(num.to_string()),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareCapabilities {
    can_share: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharingFile {
    id: String,
    name: String,
    mime_type: String,
    drive_id: Option<String>,
    #[serde(default)]
    trashed: bool,
    version: Option<StringOrUint>,
    web_view_link: Option<String>,
    capabilities: Option<ShareCapabilities>,
}

/// The tenant comes from the authenticated account, never the email address,
/// the item owner, a sharing URL, or user input from the confirmation.
pub fn workspace_domain(tenant: &str) -> Option<&str> {
    let (_, tld) = tenant.rsplit_once('.')?;
    if tenant.len() > 253
        || matches!(tenant, "gmail.com" | "googlemail.com")
        || tld.len() < 2
        || !tld.bytes().all(|b| b.is_ascii_lowercase())
        || !tenant.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return None;
    }
    Some(tenant)
}

pub fn is_browser_url(url: &Url) -> bool {
    url.as_str().len() <= cirrove_core::sharing::MAX_SHARING_URL_BYTES
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(url.host_str(), Some("drive.google.com" | "docs.google.com"))
}

pub fn is_sharing_url(url: &Url) -> bool {
    is_browser_url(url)
}

fn parse_google_sharing_url(raw: &str) -> Option<String> {
    if !cirrove_core::sharing::valid_raw_https_url(raw) {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    is_sharing_url(&url).then(|| String::from(url))
}

struct CheckedSharingFile {
    id: String,
    name: String,
    mime_type: String,
    version: String,
    url: String,
    can_share: bool,
}

impl CheckedSharingFile {
    fn target_kind(&self) -> ShareTargetKind {
        if self.mime_type == files::FOLDER {
            ShareTargetKind::Folder
        } else if files::native_package_mime(&self.mime_type) {
            ShareTargetKind::Package
        } else {
            ShareTargetKind::File
        }
    }
}

struct PreparedGoogleShareLink {
    drive: GoogleDrive,
    _permit: OwnedSemaphorePermit,
    initial_token: SecretString,
    post_url: Url,
    payload: Vec<u8>,
    expected_role: &'static str,
    expected_domain: Option<String>,
    verified_url: String,
}

#[async_trait::async_trait]
impl PreparedShareLink for PreparedGoogleShareLink {
    async fn dispatch(
        self: Box<Self>,
        cancel: &CancellationToken,
    ) -> Result<CreatedShareLink, ShareError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled.into());
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ShareError::Uncertain),
            result = self.drive.post_permission(
                self.initial_token,
                self.post_url,
                self.payload,
                self.expected_role,
                self.expected_domain.as_deref(),
            ) => {
                result?;
                let url = parse_google_sharing_url(&self.verified_url)
                    .ok_or(ShareError::Uncertain)?;
                Ok(CreatedShareLink { url })
            }
        }
    }
}

impl GoogleDrive {
    fn sharing_endpoint(&self, segments: &[&str], fields: &str) -> Result<Url, ProviderError> {
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| ProviderError::Protocol("Google endpoint"))?
            .pop_if_empty()
            .extend(segments);
        url.query_pairs_mut()
            .extend_pairs([("supportsAllDrives", "true"), ("fields", fields)]);
        Ok(url)
    }

    async fn fetch_sharing_file(&self, id: &str) -> Result<CheckedSharingFile, ShareError> {
        let requested = id;
        let id = files::lookup_source_id(requested)?;
        let url = self.sharing_endpoint(&["files", id], SHARING_FIELDS)?;
        let file: SharingFile = self.json(url).await?;
        if file.id != id {
            return Err(ProviderError::Protocol("Google returned a different item").into());
        }
        if !self.accepts_drive_id(file.drive_id.as_deref()) {
            return Err(ProviderError::Permission.into());
        }
        if file.trashed {
            return Err(ProviderError::NotFound.into());
        }
        if !files::matches_source_mime(requested, &file.mime_type) {
            return Err(ShareError::ItemChanged);
        }
        let version = file
            .version
            .and_then(StringOrUint::into_digits)
            .ok_or(ProviderError::Protocol("missing Google file version"))?;
        let url = match file.web_view_link {
            Some(link) => parse_google_sharing_url(&link).ok_or(ShareError::UntrustedUrl)?,
            None if file.mime_type == files::NATIVE_DRAWING => files::drawing_url(id),
            None if file.mime_type == files::FOLDER => {
                parse_google_sharing_url(&format!("https://drive.google.com/drive/folders/{id}"))
                    .ok_or(ShareError::UntrustedUrl)?
            }
            None => parse_google_sharing_url(&format!("https://drive.google.com/open?id={id}"))
                .ok_or(ShareError::UntrustedUrl)?,
        };
        let can_share = file
            .capabilities
            .and_then(|caps| caps.can_share)
            .unwrap_or(false);
        Ok(CheckedSharingFile {
            id: file.id,
            name: file.name,
            mime_type: file.mime_type,
            version,
            url,
            can_share,
        })
    }

    pub(super) async fn inquire_item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<ProviderSharingInquiry, ShareError> {
        self.check_scope(scope)?;
        let file = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled.into()),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                self.fetch_sharing_file(id).await
            } => result?,
        };
        let item_name = if file.name.is_empty() {
            id.to_owned()
        } else {
            file.name.clone()
        };
        if file.mime_type == files::SHORTCUT {
            return Ok(ProviderSharingInquiry {
                item_name,
                url: Some(file.url),
                native: None,
                restriction: Some(
                    "Shortcuts cannot be shared directly. Open this item in Google Drive to manage sharing on its target."
                        .into(),
                ),
                restriction_code: Some(ShareRestrictionCode::ShortcutTarget),
            });
        }
        if !file.can_share {
            return Ok(ProviderSharingInquiry {
                item_name,
                url: Some(file.url),
                native: None,
                restriction: Some(
                    "This account does not have permission to change sharing for this item. Open it in Google Drive to view current access."
                        .into(),
                ),
                restriction_code: Some(ShareRestrictionCode::PermissionDenied),
            });
        }
        let kind = file.target_kind();
        Ok(ProviderSharingInquiry {
            item_name,
            url: Some(file.url),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: scope.collection.clone(),
                    item_id: file.id,
                    revision: Some(file.version),
                    kind,
                },
                audiences: if workspace_domain(tenant).is_some() {
                    vec![ShareAudience::Organization, ShareAudience::Anyone]
                } else {
                    vec![ShareAudience::Anyone]
                },
                access_levels: vec![ShareAccess::View, ShareAccess::Edit],
                supports_expiration: false,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        })
    }

    pub(super) async fn prepare_item_share_link(
        &self,
        scope: &Scope,
        tenant: &str,
        params: &ShareLinkParams,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn PreparedShareLink>, ShareError> {
        self.check_scope(scope)?;
        let domain = match params.audience {
            ShareAudience::Organization => {
                Some(workspace_domain(tenant).ok_or(ShareError::InvalidRequest)?)
            }
            ShareAudience::Anyone => None,
        };
        if params.expires_on.is_some()
            || files::is_generated_representation_id(&params.confirmation.item_id)
            || params.confirmation.collection != scope.collection
            || params
                .confirmation
                .revision
                .as_deref()
                .is_none_or(str::is_empty)
        {
            return Err(ShareError::InvalidRequest);
        }
        valid_id(&params.confirmation.item_id).map_err(|_| ShareError::InvalidRequest)?;

        if let Some(until) = *self.cooldown.lock().await
            && until > Instant::now()
        {
            return Err(ProviderError::Throttled(until - Instant::now()).into());
        }

        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled.into()),
            result = async {
                let permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let current = self.fetch_sharing_file(&params.confirmation.item_id).await?;
                if current.mime_type == files::SHORTCUT {
                    return Err(ShareError::InvalidRequest);
                }
                if current.target_kind() != params.confirmation.kind
                    || Some(current.version.as_str()) != params.confirmation.revision.as_deref()
                {
                    return Err(ShareError::ItemChanged);
                }
                if !current.can_share {
                    return Err(ProviderError::Permission.into());
                }
                let expected_role = match params.access {
                    ShareAccess::View => "reader",
                    ShareAccess::Edit => "writer",
                };
                let post_url = self.sharing_endpoint(
                    &["files", &params.confirmation.item_id, "permissions"],
                    if domain.is_some() { DOMAIN_PERMISSION_FIELDS } else { PERMISSION_FIELDS },
                )?;
                let permission = match domain {
                    Some(domain) => serde_json::json!({"type":"domain", "domain":domain, "role":expected_role, "allowFileDiscovery":false}),
                    None => serde_json::json!({"type":"anyone", "role":expected_role, "allowFileDiscovery":false}),
                };
                let payload = serde_json::to_vec(&permission)
                    .map_err(|_| ProviderError::Protocol("invalid Google permission payload"))?;
                let initial_token = self.tokens.access_token().await?;
                Ok(Box::new(PreparedGoogleShareLink {
                    drive: self.clone(),
                    _permit: permit,
                    initial_token,
                    post_url,
                    payload,
                    expected_role,
                    expected_domain: domain.map(str::to_owned),
                    verified_url: current.url,
                }) as Box<dyn PreparedShareLink>)
            } => result,
        }
    }

    async fn post_permission(
        &self,
        initial_token: SecretString,
        url: Url,
        payload: Vec<u8>,
        expected_role: &str,
        expected_domain: Option<&str>,
    ) -> Result<(), ShareError> {
        // Strictly single-POST: never retry a 401 here without re-running the
        // daemon's local pre-POST fence first.
        let mut response = self
            .client
            .request(Method::POST, url)
            .bearer_auth(initial_token.expose_secret())
            .header("Accept-Encoding", "identity")
            .header("Content-Type", "application/json")
            .body(payload)
            .send()
            .await
            .map_err(|_| ShareError::Uncertain)?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            self.tokens.invalidate(&initial_token).await;
            return Err(ProviderError::Authentication.into());
        }
        match status {
            StatusCode::OK | StatusCode::CREATED => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct CreatedPermission {
                    id: String,
                    #[serde(rename = "type")]
                    kind: String,
                    role: String,
                    domain: Option<String>,
                    allow_file_discovery: Option<bool>,
                }
                let bytes = transport::body(response, MAX_SHARE_REPLY_BYTES)
                    .await
                    .map_err(|_| ShareError::Uncertain)?;
                let created: CreatedPermission =
                    serde_json::from_slice(&bytes).map_err(|_| ShareError::Uncertain)?;
                let audience_matches = match expected_domain {
                    Some(domain) => {
                        created.kind == "domain"
                            && created
                                .domain
                                .as_deref()
                                .is_some_and(|d| d.eq_ignore_ascii_case(domain))
                    }
                    None => created.kind == "anyone" && created.domain.is_none(),
                };
                if created.id.is_empty()
                    || !audience_matches
                    || created.role != expected_role
                    || created.allow_file_discovery != Some(false)
                {
                    return Err(ShareError::Uncertain);
                }
                Ok(())
            }
            StatusCode::UNAUTHORIZED => Err(ProviderError::Authentication.into()),
            StatusCode::NOT_FOUND => Err(ProviderError::NotFound.into()),
            StatusCode::PRECONDITION_FAILED => Err(ShareError::ItemChanged),
            StatusCode::TOO_MANY_REQUESTS => {
                let _ = self.throttle(Duration::from_secs(30)).await;
                Err(ProviderError::Throttled(Duration::from_secs(30)).into())
            }
            StatusCode::BAD_REQUEST => Err(ShareError::InvalidRequest),
            StatusCode::FORBIDDEN => {
                #[derive(Deserialize)]
                struct Reason {
                    reason: String,
                }
                #[derive(Deserialize)]
                struct Detail {
                    #[serde(default)]
                    errors: Vec<Reason>,
                }
                #[derive(Deserialize)]
                struct ErrorBody {
                    error: Detail,
                }
                let mut bytes = Vec::new();
                while let Ok(Some(chunk)) = response.chunk().await {
                    if chunk.len() > MAX_SHARE_REPLY_BYTES.saturating_sub(bytes.len()) {
                        break;
                    }
                    bytes.extend_from_slice(&chunk);
                }
                let reasons = serde_json::from_slice::<ErrorBody>(&bytes)
                    .map(|body| body.error.errors)
                    .unwrap_or_default();
                if reasons.iter().any(|e| {
                    matches!(
                        e.reason.as_str(),
                        "rateLimitExceeded" | "userRateLimitExceeded" | "sharingRateLimitExceeded"
                    )
                }) {
                    let _ = self.throttle(Duration::from_secs(60)).await;
                    return Err(ProviderError::Throttled(Duration::from_secs(60)).into());
                }
                if reasons.iter().any(|e| {
                    let lower = e.reason.to_ascii_lowercase();
                    lower.contains("policy") || lower.contains("restriction")
                }) {
                    return Err(ShareError::PolicyRestricted);
                }
                Err(ProviderError::Permission.into())
            }
            s if s.is_server_error() => Err(ShareError::Uncertain),
            s if s.is_client_error() => Err(ShareError::InvalidRequest),
            _ => Err(ShareError::Uncertain),
        }
    }
}
