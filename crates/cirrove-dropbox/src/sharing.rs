//! Read-only inquiry and preparation, followed by one confirmed Dropbox POST.
use super::{
    DropboxProvider, Entry, dropbox_browser_url, map_dropbox_url_error, parent_path,
    transport::bounded_body, valid_id, valid_revision,
};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Priority, ProviderError, ReadProvider, Scope, TokenSource,
    sharing::{
        CreatedShareLink, MAX_SHARING_URL_BYTES, NativeSharingOptions, PreparedShareLink,
        ProviderSharingInquiry, ShareAccess, ShareAudience, ShareConfirmation, ShareError,
        ShareLinkParams, ShareRestrictionCode, ShareTargetKind, valid_raw_https_url,
        validate_expiration,
    },
};
use reqwest::{Client, Request, Response, StatusCode, Url};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use tokio::sync::OwnedSemaphorePermit;

const SCOPE_NOTICE: &str = "Creating Dropbox links requires sharing.read and sharing.write. Open this item in Dropbox to manage sharing with the current grant.";

/// Only interactive Dropbox link routes may leave the adapter as newly created links.
pub fn is_sharing_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("www.dropbox.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.as_str().len() <= MAX_SHARING_URL_BYTES
        && url.path_segments().is_some_and(|mut segments| {
            matches!(segments.next(), Some("scl" | "s" | "sh"))
                && segments.next().is_some_and(|key| !key.is_empty())
        })
}

impl Entry {
    fn confirmation(&self, scope: &Scope) -> Result<ShareConfirmation, ProviderError> {
        let (kind, revision) = match self {
            Entry::File { rev, .. } => {
                valid_revision(rev)?;
                (ShareTargetKind::File, rev.clone())
            }
            Entry::Folder { item } => {
                // Dropbox has no folder revision. Bind the exact ID plus its
                // observed location and spelling, without exposing a path.
                let path = item.path_lower.as_deref().ok_or(ProviderError::NotFound)?;
                let digest = Sha256::new()
                    .chain_update(path)
                    .chain_update([0])
                    .chain_update(&item.name)
                    .finalize();
                (
                    ShareTargetKind::Folder,
                    format!("dropbox-folder-{}", hex::encode(digest)),
                )
            }
        };
        Ok(ShareConfirmation {
            collection: scope.collection.clone(),
            item_id: self.item().id.clone(),
            revision: Some(revision),
            kind,
        })
    }
}

impl DropboxProvider {
    pub(super) async fn browser_item(
        &self,
        id: &str,
    ) -> Result<(Entry, String, bool), ProviderError> {
        let carrier = self.carrier().await?;
        let entry = self.lookup(id).await?;
        let item = entry.item();
        if item.id != id {
            return Err(ProviderError::Protocol("Dropbox metadata ID mismatch"));
        }
        let path = item
            .path_display
            .as_deref()
            .filter(|display| parent_path(Some(display)).is_ok())
            .or(item.path_lower.as_deref())
            .ok_or(ProviderError::NotFound)?;
        let url = dropbox_browser_url(
            carrier.as_ref().map(|(share, _)| share.path.as_str()),
            Some((path, &item.name, matches!(entry, Entry::Folder { .. }))),
        )?;
        let writable = self.write_access
            && carrier.is_none_or(|(_, writable)| writable)
            && item.sharing.check_writable().is_ok();
        Ok((entry, url, writable))
    }

    async fn team_member(&self) -> Result<bool, ProviderError> {
        let account: Value = self.rpc("../users/get_current_account", &()).await?;
        let home = self
            .mounted_share
            .as_ref()
            .map_or(self.scope.collection.as_str(), |binding| {
                &binding.home_namespace
            });
        if account["root_info"]["home_namespace_id"].as_str() != Some(home) {
            return Err(ProviderError::Permission);
        }
        Ok(account["team"]["id"]
            .as_str()
            .is_some_and(|id| !id.trim().is_empty()))
    }

    pub(super) async fn sharing_inquiry(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<ProviderSharingInquiry, ShareError> {
        if id == self.root_id() {
            return Ok(ProviderSharingInquiry {
                item_name: "Dropbox".into(),
                url: self.root_sharing_url(scope, id, cancel).await?,
                restriction: Some("Open the mount root in Dropbox to manage sharing.".into()),
                restriction_code: Some(ShareRestrictionCode::MountRoot),
                ..Default::default()
            });
        }
        valid_id(id)?;
        let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        let (entry, url, writable) = self.browser_item(id).await.map_err(map_dropbox_url_error)?;
        let mut inquiry = ProviderSharingInquiry {
            item_name: entry.item().name.clone(),
            url: Some(url),
            ..Default::default()
        };
        if !self.native_sharing.load(Ordering::Relaxed) {
            inquiry.restriction_code = Some(ShareRestrictionCode::DropboxOauthScope);
            inquiry.restriction = Some(SCOPE_NOTICE.into());
            return Ok(inquiry);
        }
        if !writable {
            inquiry.restriction_code = Some(ShareRestrictionCode::PermissionDenied);
            inquiry.restriction = Some("Manage sharing for this read-only item in Dropbox.".into());
            return Ok(inquiry);
        }
        // Check sharing.read on this item only. Never consume existing links
        // as receipts or copy their capabilities into the status response.
        let probe = self
            .sharing_request("list_shared_links", json!({"path":id,"direct_only":true}))
            .await?;
        match probe.send().await {
            Ok(_) => {}
            Err(ShareError::PolicyRestricted) if !self.native_sharing.load(Ordering::Relaxed) => {
                inquiry.restriction_code = Some(ShareRestrictionCode::DropboxOauthScope);
                inquiry.restriction = Some(SCOPE_NOTICE.into());
                return Ok(inquiry);
            }
            Err(error) => return Err(error),
        }
        let mut audiences = vec![ShareAudience::Anyone];
        if self.team_member().await? {
            audiences.push(ShareAudience::Organization);
        }
        inquiry.native = Some(NativeSharingOptions {
            confirmation: entry.confirmation(scope)?,
            audiences,
            access_levels: vec![ShareAccess::View],
            supports_expiration: true,
            expiration_required: false,
            max_expiration_days: None,
        });
        Ok(inquiry)
    }

    pub(super) async fn prepare_link(
        &self,
        params: &ShareLinkParams,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn PreparedShareLink>, ShareError> {
        let confirmation = &params.confirmation;
        let id = &confirmation.item_id;
        if !self.native_sharing.load(Ordering::Relaxed)
            || !self.write_access
            || id == self.root_id()
        {
            return Err(ShareError::PolicyRestricted);
        }
        if confirmation.collection != self.scope.collection {
            return Err(ShareError::ItemChanged);
        }
        if valid_id(id).is_err()
            || params.access != ShareAccess::View
            || confirmation
                .revision
                .as_deref()
                .is_none_or(|rev| rev.trim().is_empty())
        {
            return Err(ShareError::InvalidRequest);
        }
        validate_expiration(
            params.expires_on.as_deref(),
            true,
            false,
            None,
            SystemTime::now(),
        )?;
        let permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        let (visibility, audience) = match params.audience {
            ShareAudience::Anyone => ("public", "public"),
            ShareAudience::Organization if self.team_member().await? => ("team_only", "team"),
            ShareAudience::Organization => return Err(ShareError::PolicyRestricted),
        };
        self.check_write_carrier().await?;
        let entry = self.lookup(id).await.map_err(|error| match error {
            ProviderError::NotFound => ShareError::ItemChanged,
            other => other.into(),
        })?;
        if entry.confirmation(&self.scope)? != *confirmation {
            return Err(ShareError::ItemChanged);
        }
        entry.item().sharing.check_writable()?;
        let expires = params
            .expires_on
            .as_ref()
            .map(|date| format!("{date}T23:59:59Z"));
        let mut settings = json!({"requested_visibility":visibility,"access":"viewer"});
        if let Some(date) = &expires {
            settings["expires"] = json!(date);
        }
        let request = self
            .sharing_request(
                "create_shared_link_with_settings",
                json!({"path":id,"settings":settings}),
            )
            .await?;
        Ok(Box::new(Prepared {
            _permit: permit,
            request,
            confirmation: confirmation.clone(),
            visibility,
            audience,
            expires,
        }))
    }

    async fn sharing_request(
        &self,
        endpoint: &str,
        payload: Value,
    ) -> Result<SharingRequest, ProviderError> {
        let url = self
            .metadata
            .join(&format!("../sharing/{endpoint}"))
            .map_err(|_| ProviderError::Protocol("invalid Dropbox sharing endpoint"))?;
        let request = self
            .rooted(&self.scope.collection, self.client.post(url).json(&payload))
            .await?;
        let token = self.tokens.access_token().await?;
        let request = request
            .bearer_auth(token.expose_secret())
            .build()
            .map_err(|_| ProviderError::Protocol("invalid Dropbox sharing request"))?;
        Ok(SharingRequest {
            client: self.client.clone(),
            request,
            token,
            tokens: self.tokens.clone(),
            enabled: self.native_sharing.clone(),
        })
    }
}

struct SharingRequest {
    client: Client,
    request: Request,
    token: SecretString,
    tokens: Arc<dyn TokenSource>,
    enabled: Arc<AtomicBool>,
}

impl SharingRequest {
    async fn send(self) -> Result<Response, ShareError> {
        if !self.enabled.load(Ordering::Relaxed) {
            return Err(ShareError::PolicyRestricted);
        }
        // Deliberately bypass the ordinary 401 refresh-and-replay path.
        let response = self
            .client
            .execute(self.request)
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        let status = response.status();
        if status == StatusCode::OK {
            return Ok(response);
        }
        if status.is_client_error() {
            let rejection = bounded_body(response, 16 * 1024)
                .await
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let tag = rejection
                .as_ref()
                .and_then(|body| body["error"][".tag"].as_str());
            if tag == Some("missing_scope") {
                self.enabled.store(false, Ordering::Relaxed);
                return Err(ShareError::PolicyRestricted);
            }
            if status == StatusCode::UNAUTHORIZED {
                self.tokens.invalidate(&self.token).await;
                return Err(ProviderError::Authentication.into());
            }
            if matches!(
                tag,
                Some(
                    "shared_link_already_exists"
                        | "settings_error"
                        | "access_denied"
                        | "email_not_verified"
                        | "banned_member"
                        | "permission_denied"
                )
            ) {
                return Err(ShareError::PolicyRestricted);
            }
            if status == StatusCode::FORBIDDEN {
                return Err(ProviderError::Permission.into());
            }
        }
        Err(ProviderError::Unavailable.into())
    }
}

struct Prepared {
    _permit: OwnedSemaphorePermit,
    request: SharingRequest,
    confirmation: ShareConfirmation,
    visibility: &'static str,
    audience: &'static str,
    expires: Option<String>,
}

#[derive(Deserialize)]
struct Receipt {
    #[serde(rename = ".tag")]
    kind: String,
    id: String,
    rev: Option<String>,
    url: String,
    expires: Option<String>,
    link_permissions: Permissions,
}

#[derive(Deserialize)]
struct Permissions {
    resolved_visibility: Tag,
    effective_audience: Option<Tag>,
    link_access_level: Tag,
}

#[derive(Deserialize)]
struct Tag {
    #[serde(rename = ".tag")]
    tag: String,
}

#[async_trait]
impl PreparedShareLink for Prepared {
    async fn dispatch(
        self: Box<Self>,
        cancel: &CancellationToken,
    ) -> Result<CreatedShareLink, ShareError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled.into());
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ShareError::Uncertain),
            result = async {
                let response = self.request.send().await.map_err(|err| match err {
                    ShareError::Provider(ProviderError::Unavailable) => ShareError::Uncertain,
                    other => other,
                })?;
                let body = bounded_body(response, 64*1024).await.map_err(|_|ShareError::Uncertain)?;
                let receipt: Receipt = serde_json::from_slice(&body).map_err(|_|ShareError::Uncertain)?;
                let kind_matches = match self.confirmation.kind {
                    ShareTargetKind::File => receipt.kind == "file" && receipt.rev == self.confirmation.revision,
                    ShareTargetKind::Folder => receipt.kind == "folder",
                    ShareTargetKind::Package => false,
                };
                let permissions = receipt.link_permissions;
                if !kind_matches || receipt.id != self.confirmation.item_id
                    || receipt.expires != self.expires
                    || permissions.resolved_visibility.tag != self.visibility
                    || permissions.effective_audience.is_some_and(|effective| effective.tag != self.audience)
                    || permissions.link_access_level.tag != "viewer" {
                    return Err(ShareError::Uncertain);
                }
                if !valid_raw_https_url(&receipt.url) || !Url::parse(&receipt.url).is_ok_and(|url| is_sharing_url(&url)) {
                    return Err(ShareError::UntrustedUrl);
                }
                Ok(CreatedShareLink {url:receipt.url})
            } => result,
        }
    }
}
