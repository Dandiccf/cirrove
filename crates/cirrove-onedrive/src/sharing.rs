//! Microsoft Graph item-sharing inquiry and two-phase confirmed `createLink` dispatch.
use super::*;
use cirrove_core::sharing::{
    CreatedShareLink, NativeSharingOptions, PreparedShareLink, ProviderSharingInquiry, ShareAccess,
    ShareAudience, ShareConfirmation, ShareError, ShareLinkParams, ShareTargetKind,
    validate_expiration,
};
use reqwest::Method;
use tokio::sync::OwnedSemaphorePermit;

const SHARING_SELECT: &str =
    "id,name,webUrl,parentReference,sharepointIds,eTag,cTag,file,folder,package,remoteItem,deleted";
const MAX_SHARE_REPLY_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharingDriveItem {
    id: String,
    name: Option<String>,
    web_url: Option<String>,
    parent_reference: Option<Parent>,
    sharepoint_ids: Option<serde_json::Value>,
    e_tag: Option<String>,
    c_tag: Option<String>,
    file: Option<serde_json::Value>,
    folder: Option<serde_json::Value>,
    package: Option<serde_json::Value>,
    remote_item: Option<serde_json::Value>,
    deleted: Option<serde_json::Value>,
}

impl SharingDriveItem {
    fn check_drive(&self, drive: &str) -> Result<(), ProviderError> {
        if self
            .parent_reference
            .as_ref()
            .and_then(|parent| parent.drive_id.as_deref())
            .is_some_and(|reported| reported != drive)
        {
            return Err(ProviderError::Protocol(
                "item response drive does not match request",
            ));
        }
        Ok(())
    }

    fn revision(&self) -> Option<String> {
        self.e_tag
            .as_deref()
            .filter(|tag| !tag.is_empty())
            .or_else(|| self.c_tag.as_deref().filter(|tag| !tag.is_empty()))
            .map(str::to_owned)
    }

    fn ordinary_target_kind(&self) -> Option<ShareTargetKind> {
        if self.deleted.is_some() || self.remote_item.is_some() || self.package.is_some() {
            return None;
        }
        match (&self.file, &self.folder) {
            (Some(file), None) if file.is_object() => Some(ShareTargetKind::File),
            (None, Some(folder)) if folder.is_object() => Some(ShareTargetKind::Folder),
            _ => None,
        }
    }

    fn matches_account_organization(&self, account_tenant: &str) -> bool {
        let Some(account_dir) = permissions::directory_id(account_tenant)
            .filter(|id| *id != permissions::PERSONAL_TENANT)
        else {
            return false;
        };
        let Some(target_dir) = self
            .sharepoint_ids
            .as_ref()
            .and_then(|ids| ids.get("tenantId"))
            .and_then(serde_json::Value::as_str)
            .and_then(permissions::directory_id)
        else {
            return false;
        };
        target_dir == account_dir
    }
}

fn supports_organization_sharing(tenant: &str) -> bool {
    permissions::directory_id(tenant).is_some_and(|id| id != permissions::PERSONAL_TENANT)
}

fn is_policy_error_code(code: &str) -> bool {
    let lower = code.to_ascii_lowercase();
    lower.contains("notallowed")
        || lower.contains("policy")
        || lower.contains("disabled")
        || lower.contains("sharing")
        || lower.contains("expiration")
}

struct PreparedOneDriveShareLink {
    graph: OneDrive,
    _permit: OwnedSemaphorePermit,
    initial_token: SecretString,
    url: Url,
    payload: Vec<u8>,
    expected_scope: &'static str,
    expected_type: &'static str,
    expected_expires_on: Option<String>,
}

#[async_trait::async_trait]
impl PreparedShareLink for PreparedOneDriveShareLink {
    async fn dispatch(
        self: Box<Self>,
        cancel: &CancellationToken,
    ) -> Result<CreatedShareLink, ShareError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled.into());
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ShareError::Uncertain),
            result = tokio::time::timeout(
                Duration::from_secs(45),
                self.graph.post_create_link(
                    self.initial_token,
                    self.url,
                    self.payload,
                    self.expected_scope,
                    self.expected_type,
                    self.expected_expires_on.as_deref(),
                ),
            ) => result.unwrap_or(Err(ShareError::Uncertain)),
        }
    }
}

fn verify_expiration_receipt(expected_date: Option<&str>, observed: Option<&str>) -> bool {
    match (expected_date, observed) {
        (None, None) => true,
        (None, Some(_)) | (Some(_), None) => false,
        (Some(expected_yyyy_mm_dd), Some(raw_rfc3339)) => {
            let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(raw_rfc3339) else {
                return false;
            };
            let utc_date = parsed
                .with_timezone(&chrono::Utc)
                .format("%Y-%m-%d")
                .to_string();
            utc_date == expected_yyyy_mm_dd
        }
    }
}

impl OneDrive {
    async fn fetch_sharing_item(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<(SharingDriveItem, String), ShareError> {
        if scope.account != self.account
            || scope.provider != PROVIDER_ID
            || scope.collection.is_empty()
        {
            return Err(ProviderError::Protocol("provider/account mismatch").into());
        }
        let mut url = self.resource_url(&["drives", &scope.collection, "items", id])?;
        url.set_query(Some(&format!("$select={SHARING_SELECT}")));
        let item: SharingDriveItem = self.resource_at(url, cancel).await?;
        if item.id != id {
            return Err(
                ProviderError::Protocol("item response identity does not match request").into(),
            );
        }
        item.check_drive(&scope.collection)?;
        if item.deleted.is_some() {
            return Err(ProviderError::NotFound.into());
        }
        let web_url = item
            .web_url
            .as_deref()
            .and_then(|raw| Url::parse(raw).ok())
            .filter(is_sharing_url)
            .map(String::from)
            .ok_or(ShareError::UntrustedUrl)?;
        Ok((item, web_url))
    }

    pub(super) async fn inquire_item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<ProviderSharingInquiry, ShareError> {
        let (item, web_url) = self.fetch_sharing_item(scope, id, cancel).await?;
        let item_name = item
            .name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.to_owned());
        if item.package.is_some() {
            return Ok(ProviderSharingInquiry {
                item_name,
                url: Some(web_url),
                native: None,
                restriction: Some(
                    "OneNote notebooks and cloud packages cannot be shared with a link here. Open this item in the browser to manage notebook sharing."
                        .into(),
                ),
            });
        }
        if item.remote_item.is_some() {
            return Ok(ProviderSharingInquiry {
                item_name,
                url: Some(web_url),
                native: None,
                restriction: Some(
                    "Shortcuts cannot be shared directly. Open this item in the browser to manage sharing on its target."
                        .into(),
                ),
            });
        }
        let kind = item
            .ordinary_target_kind()
            .ok_or(ProviderError::Protocol("invalid Graph item type"))?;
        let revision = item
            .revision()
            .ok_or(ProviderError::Protocol("missing Graph item revision"))?;
        let audiences = if item.matches_account_organization(tenant) {
            vec![ShareAudience::Organization, ShareAudience::Anyone]
        } else {
            vec![ShareAudience::Anyone]
        };
        Ok(ProviderSharingInquiry {
            item_name,
            url: Some(web_url),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: scope.collection.clone(),
                    item_id: item.id,
                    revision: Some(revision),
                    kind,
                },
                audiences,
                access_levels: vec![ShareAccess::View, ShareAccess::Edit],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
        })
    }

    pub(super) async fn prepare_item_share_link(
        &self,
        scope: &Scope,
        tenant: &str,
        params: &ShareLinkParams,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn PreparedShareLink>, ShareError> {
        if scope.account != self.account
            || scope.provider != PROVIDER_ID
            || scope.collection.is_empty()
        {
            return Err(ProviderError::Protocol("provider/account mismatch").into());
        }
        if params.confirmation.collection != scope.collection
            || params.confirmation.item_id.is_empty()
            || params
                .confirmation
                .revision
                .as_deref()
                .is_none_or(str::is_empty)
            || params.confirmation.kind == ShareTargetKind::Package
        {
            return Err(ShareError::InvalidRequest);
        }
        if params.audience == ShareAudience::Organization && !supports_organization_sharing(tenant)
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
        if let Some(until) = *self.cooldown.lock().await
            && until > Instant::now()
        {
            return Err(ProviderError::Throttled(until - Instant::now()).into());
        }

        let (current, _) = self
            .fetch_sharing_item(scope, &params.confirmation.item_id, cancel)
            .await?;
        if params.audience == ShareAudience::Organization
            && !current.matches_account_organization(tenant)
        {
            return Err(ShareError::PolicyRestricted);
        }
        if current.ordinary_target_kind() != Some(params.confirmation.kind)
            || current.revision() != params.confirmation.revision
        {
            return Err(ShareError::ItemChanged);
        }

        let url = self.resource_url(&[
            "drives",
            &scope.collection,
            "items",
            &params.confirmation.item_id,
            "createLink",
        ])?;
        let expected_type = match params.access {
            ShareAccess::View => "view",
            ShareAccess::Edit => "edit",
        };
        let expected_scope = match params.audience {
            ShareAudience::Organization => "organization",
            ShareAudience::Anyone => "anonymous",
        };
        let mut payload = serde_json::Map::new();
        payload.insert(
            "type".into(),
            serde_json::Value::String(expected_type.into()),
        );
        payload.insert(
            "scope".into(),
            serde_json::Value::String(expected_scope.into()),
        );
        if let Some(date) = &params.expires_on {
            payload.insert(
                "expirationDateTime".into(),
                serde_json::Value::String(format!("{date}T23:59:59Z")),
            );
        }
        let body = serde_json::to_vec(&payload)
            .map_err(|_| ProviderError::Protocol("invalid createLink request"))?;

        let permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        let initial_token = self.graph_token().await?;
        Ok(Box::new(PreparedOneDriveShareLink {
            graph: self.clone(),
            _permit: permit,
            initial_token,
            url,
            payload: body,
            expected_scope,
            expected_type,
            expected_expires_on: params.expires_on.clone(),
        }))
    }

    async fn post_create_link(
        &self,
        initial_token: SecretString,
        url: Url,
        payload: Vec<u8>,
        expected_scope: &str,
        expected_type: &str,
        expected_expires_on: Option<&str>,
    ) -> Result<CreatedShareLink, ShareError> {
        let mut next_token = Some(initial_token);
        let mut response = None;
        for attempt in 0..2 {
            let token = match next_token.take() {
                Some(tok) => tok,
                None => self.graph_token().await?,
            };
            let reply = self
                .client
                .request(Method::POST, url.clone())
                .bearer_auth(token.expose_secret())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(payload.clone())
                .send()
                .await
                .map_err(|_| ShareError::Uncertain)?;
            if reply.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                self.tokens.invalidate(&token).await;
                continue;
            }
            response = Some(reply);
            break;
        }
        let mut response = response.ok_or(ProviderError::Authentication)?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(self.throttle(&response).await?.into());
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(ProviderError::Authentication.into());
        }
        if status == StatusCode::NOT_FOUND {
            return Err(ProviderError::NotFound.into());
        }
        if status == StatusCode::PRECONDITION_FAILED {
            return Err(ShareError::ItemChanged);
        }
        if status.is_server_error() {
            return Err(ShareError::Uncertain);
        }

        if status == StatusCode::FORBIDDEN || status == StatusCode::BAD_REQUEST {
            let mut bytes = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                if chunk.len() > MAX_SHARE_REPLY_BYTES.saturating_sub(bytes.len()) {
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct InnerError {
                code: Option<String>,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct GraphErrorDetail {
                code: Option<String>,
                inner_error: Option<InnerError>,
            }
            #[derive(Deserialize)]
            struct GraphErrorEnvelope {
                error: Option<GraphErrorDetail>,
            }
            let detail = serde_json::from_slice::<GraphErrorEnvelope>(&bytes)
                .ok()
                .and_then(|env| env.error);
            let policy = detail.as_ref().is_some_and(|err| {
                err.code.as_deref().is_some_and(is_policy_error_code)
                    || err
                        .inner_error
                        .as_ref()
                        .and_then(|inner| inner.code.as_deref())
                        .is_some_and(is_policy_error_code)
            });
            if policy {
                return Err(ShareError::PolicyRestricted);
            }
            return if status == StatusCode::FORBIDDEN {
                Err(ProviderError::Permission.into())
            } else {
                Err(ShareError::InvalidRequest)
            };
        }

        if status.is_client_error() {
            return Err(ShareError::InvalidRequest);
        }
        if !matches!(status, StatusCode::OK | StatusCode::CREATED) {
            return Err(ShareError::Uncertain);
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ShareError::Uncertain)? {
            if chunk.len() > MAX_SHARE_REPLY_BYTES.saturating_sub(bytes.len()) {
                return Err(ShareError::Uncertain);
            }
            bytes.extend_from_slice(&chunk);
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct CreatedLink {
            web_url: Option<String>,
            #[serde(rename = "type")]
            kind: Option<String>,
            scope: Option<String>,
            has_password: Option<bool>,
            expiration_date_time: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct CreateLinkReply {
            link: Option<CreatedLink>,
            has_password: Option<bool>,
            expiration_date_time: Option<String>,
        }
        let parsed: CreateLinkReply =
            serde_json::from_slice(&bytes).map_err(|_| ShareError::Uncertain)?;
        let link = parsed.link.ok_or(ShareError::Uncertain)?;
        if parsed.has_password == Some(true)
            || link.has_password == Some(true)
            || link.scope.as_deref() != Some(expected_scope)
            || link.kind.as_deref() != Some(expected_type)
        {
            return Err(ShareError::Uncertain);
        }
        if let (Some(outer), Some(inner)) = (
            parsed.expiration_date_time.as_deref(),
            link.expiration_date_time.as_deref(),
        ) && outer != inner
        {
            return Err(ShareError::Uncertain);
        }
        let observed_expiration = parsed
            .expiration_date_time
            .as_deref()
            .or(link.expiration_date_time.as_deref());
        if !verify_expiration_receipt(expected_expires_on, observed_expiration) {
            return Err(ShareError::Uncertain);
        }
        let raw_url = link.web_url.ok_or(ShareError::Uncertain)?;
        let url = Url::parse(&raw_url)
            .ok()
            .filter(is_sharing_url)
            .map(String::from)
            .ok_or(ShareError::UntrustedUrl)?;
        Ok(CreatedShareLink { url })
    }
}
