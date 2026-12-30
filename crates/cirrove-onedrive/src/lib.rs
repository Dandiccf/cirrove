//! Microsoft Graph reads and experimental upload adapter. Tokens, cursor
//! URLs and remote error bodies must never appear in logs.
#[cfg(test)]
mod group_tests;
mod mutation;
pub mod naming;
mod notifications;
mod permissions;
pub mod read_probe;
mod read_sessions;
#[cfg(test)]
mod retention_tests;
mod sharing;
#[cfg(test)]
mod sharing_tests;
pub use read_sessions::{ReadCountersSnapshot, ReadSessionValidationReport};
mod upload;
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Change, ChangePage, CheckoutState, Checkpoint, Cursor, DirectoryPage,
    MetadataProvider, Node, NodeKind, Priority, ProviderError, ReadProvider, RemoteRef,
    RequestBudget, Scope,
};
use reqwest::{Client, StatusCode, Url, redirect::Policy};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{sync::Mutex, time::Instant};

/// Whether this is a OneDrive or SharePoint page a browser may be sent to.
/// A pre-authenticated download address is refused even on a trusted host.
pub fn is_browser_url(url: &Url) -> bool {
    let subdomain = |host: &str, domain: &str| {
        host.strip_suffix(domain)
            .is_some_and(|tenant| tenant.len() > 1 && tenant.ends_with('.'))
    };
    let trusted_host = url.host_str().is_some_and(|host| {
        matches!(host, "onedrive.live.com" | "1drv.ms")
            || ["onedrive.live.com", "sharepoint.com", "sharepoint-df.com"]
                .iter()
                .any(|domain| subdomain(host, domain))
    });
    trusted_host
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && !url
            .path()
            .to_ascii_lowercase()
            .ends_with("/_layouts/15/download.aspx")
        && !url
            .query_pairs()
            .any(|(key, _)| ["tempauth", "access_token"].contains(&&*key.to_ascii_lowercase()))
}

/// Whether a sharing link or page returned by Graph may be opened or copied.
pub fn is_sharing_url(url: &Url) -> bool {
    is_browser_url(url)
}

/// Parse a raw Graph browser URL only after rejecting raw whitespace, control
/// characters, backslashes, userinfo, and normalized URLs over 2,048 bytes.
pub fn parse_browser_url(raw: &str) -> Option<Url> {
    if !cirrove_core::sharing::valid_raw_https_url(raw) {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    (url.as_str().len() <= cirrove_core::sharing::MAX_SHARING_URL_BYTES && is_browser_url(&url))
        .then_some(url)
}

/// Parse a raw Graph sharing URL with strict pre-`Url::parse` validation.
pub fn parse_sharing_url(raw: &str) -> Option<Url> {
    parse_browser_url(raw)
}

/// A named SharePoint Online site, never a request origin.
#[derive(Clone, Debug)]
pub struct SharePointSite {
    host: String,
    path: String,
    name: String,
}

impl SharePointSite {
    /// Validate a site address using the same rules as the CLI.
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        value.parse()
    }

    /// Canonical address for display, without a trailing slash.
    pub fn as_url(&self) -> String {
        format!("https://{}/{}/{}", self.host, self.path, self.name)
    }
}

impl std::str::FromStr for SharePointSite {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let error = "expected https://tenant.sharepoint.com/sites/name or /teams/name";
        let (scheme, value) = value.split_once("://").ok_or(error)?;
        if !scheme.eq_ignore_ascii_case("https") {
            return Err(error);
        }
        let value = value.strip_suffix('/').unwrap_or(value);
        let mut parts = value.split('/');
        let host = parts.next().ok_or(error)?.to_ascii_lowercase();
        let tenant = host.strip_suffix(".sharepoint.com").ok_or(error)?;
        let path = parts.next().ok_or(error)?;
        let name = parts.next().ok_or(error)?;
        if parts.next().is_some()
            || !matches!(path, "sites" | "teams")
            || tenant.is_empty()
            || tenant.len() > 63
            || tenant.starts_with('-')
            || tenant.ends_with('-')
            || !tenant
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || matches!(name, "" | "." | "..")
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Err(error);
        }
        Ok(Self {
            host,
            path: path.into(),
            name: name.into(),
        })
    }
}

const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

pub use cirrove_core::{CollectionInfo as DriveInfo, StaticToken, TokenSource};

#[derive(Clone)]
pub struct OneDrive {
    account: String,
    mounted_drive: Option<String>,
    checkout_identity: Option<(String, String)>,
    endpoint: Url,
    client: Client,
    downloads: Client,
    uploads: Client,
    tokens: Arc<dyn TokenSource>,
    budget: RequestBudget,
    cooldown: Arc<Mutex<Option<Instant>>>,
    conditional_reads: bool,
    counters: Arc<read_sessions::ReadCounters>,
}
impl OneDrive {
    /// Synthetic loopback-only adapter for cross-crate integration tests.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn synthetic_loopback(account: String, endpoint: &str) -> Result<Self, ProviderError> {
        let endpoint = Url::parse(endpoint)
            .map_err(|_| ProviderError::Protocol("invalid synthetic endpoint"))?;
        if endpoint.scheme() != "http"
            || !endpoint
                .host_str()
                .and_then(|host| host.parse::<std::net::Ipv4Addr>().ok())
                .is_some_and(|ip| ip.is_loopback())
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
        {
            return Err(ProviderError::Protocol(
                "synthetic endpoint must be HTTP IPv4 loopback",
            ));
        }
        Self::build(
            account,
            Arc::new(StaticToken(SecretString::from("synthetic-test-token"))),
            endpoint,
        )
    }
    pub fn new(account: String, tokens: Arc<dyn TokenSource>) -> Result<Self, ProviderError> {
        let endpoint = Url::parse("https://graph.microsoft.com/v1.0/")
            .map_err(|_| ProviderError::Protocol("Graph endpoint"))?;
        Self::build(account, tokens, endpoint)
    }
    /// Identify the selected drive so linked items can be distinguished from
    /// ordinary files on this mount, regardless of their displayed path.
    pub fn with_mounted_drive(mut self, drive: &str) -> Self {
        self.mounted_drive = Some(drive.to_owned());
        self
    }

    /// Bind checkout and write tenant checks to the configured connection. Never store
    /// the provider's checkout holder in a session or upload checkpoint.
    pub fn with_checkout_identity(mut self, user: &str, tenant: &str) -> Self {
        self.checkout_identity = Some((user.to_owned(), tenant.to_owned()));
        self
    }

    fn build(
        account: String,
        tokens: Arc<dyn TokenSource>,
        endpoint: Url,
    ) -> Result<Self, ProviderError> {
        let client = Client::builder()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("Cirrove/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| ProviderError::Unavailable)?;
        Ok(Self {
            account,
            mounted_drive: None,
            checkout_identity: None,
            endpoint: endpoint.clone(),
            uploads: Client::builder()
                .https_only(endpoint.scheme() == "https")
                .redirect(Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(120))
                .build()
                .map_err(|_| ProviderError::Unavailable)?,
            downloads: Client::builder()
                .https_only(endpoint.scheme() == "https")
                .redirect(Policy::limited(5))
                // The download URL itself can carry credentials in its query.
                .referer(false)
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(40))
                .build()
                .map_err(|_| ProviderError::Unavailable)?,
            client,
            tokens,
            budget: RequestBudget::default(),
            cooldown: Arc::new(Mutex::new(None)),
            // On by default since 2026-09-10. Evidence in
            // docs/benchmarks/mount-level-read-bytes.json: identical bytes through
            // the mount at two sizes from cold, and Graph metadata GETs that stop
            // growing with the number of cache blocks -- 22 against 4 for 42 MB,
            // 7 against 3 for 9 MB. `without_read_sessions` is the way back.
            conditional_reads: true,
            counters: Arc::new(read_sessions::ReadCounters::default()),
        })
    }
    async fn fetch_range(
        &self,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>, ProviderError> {
        self.checked_read(scope, node, offset, length)
            .await
            .map(|range| range.bytes)
    }
    fn download_url(&self, item: &DriveItem) -> Result<Url, ProviderError> {
        let download = Url::parse(
            item.download_url
                .as_deref()
                .ok_or(ProviderError::Protocol("file is not downloadable"))?,
        )
        .map_err(|_| ProviderError::Protocol("invalid download URL"))?;
        if (download.scheme() != "https" && self.endpoint.scheme() == "https")
            || !download.username().is_empty()
            || download.password().is_some()
        {
            return Err(ProviderError::Protocol("unsafe download URL"));
        }
        Ok(download)
    }
    fn initial_url(&self, drive: &str) -> Result<Url, ProviderError> {
        if drive.is_empty() || drive == "." || drive == ".." {
            return Err(ProviderError::Protocol("invalid drive ID"));
        }
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| ProviderError::Protocol("Graph endpoint"))?
            .pop_if_empty()
            .extend(["drives", drive, "root", "delta"]);
        Ok(url)
    }
    /// Continuation URLs are untrusted provider input. Bearer tokens never follow
    /// redirects, cross origins, or switch to a different drive's feed.
    fn validate_cursor(&self, drive: &str, cursor: &str) -> Result<Url, ProviderError> {
        let url =
            Url::parse(cursor).map_err(|_| ProviderError::Protocol("invalid continuation URL"))?;
        let initial = self.initial_url(drive)?;
        let prefix = initial
            .path()
            .strip_suffix("root/delta")
            .ok_or(ProviderError::Protocol("invalid feed path"))?;
        if url.origin() != self.endpoint.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !url.path().starts_with(prefix)
        {
            return Err(ProviderError::Protocol(
                "continuation outside configured drive",
            ));
        }
        Ok(url)
    }
    // A concurrent request can start a retry interval during token refresh.
    // Check both sides of that wait, including after a rejected credential.
    async fn graph_token(&self) -> Result<SecretString, ProviderError> {
        self.check_cooldown().await?;
        let token = self.tokens.access_token().await?;
        self.check_cooldown().await?;
        Ok(token)
    }
    async fn authorized_request(
        &self,
        url: Url,
    ) -> Result<(reqwest::Response, SecretString), ProviderError> {
        let token = self.graph_token().await?;
        self.counters
            .graph_get_attempts
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let response = self
            .client
            .get(url)
            .bearer_auth(token.expose_secret())
            .header("Prefer", "Include-Feature=AddToOneDrive")
            .send()
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        Ok((response, token))
    }
    async fn request_bytes(&self, url: Url) -> Result<Vec<u8>, ProviderError> {
        let (mut response, rejected) = self.authorized_request(url.clone()).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.tokens.invalidate(&rejected).await;
            response = self.authorized_request(url).await?.0;
        }
        self.graph_response_bytes(response).await
    }

    async fn graph_response_bytes(
        &self,
        mut response: reqwest::Response,
    ) -> Result<Vec<u8>, ProviderError> {
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE {
            return Err(self.throttle(&response).await?);
        }
        match status {
            StatusCode::OK => (),
            StatusCode::UNAUTHORIZED => return Err(ProviderError::Authentication),
            StatusCode::FORBIDDEN => return Err(ProviderError::Permission),
            StatusCode::NOT_FOUND => return Err(ProviderError::NotFound),
            StatusCode::GONE => return Err(ProviderError::CursorExpired),
            s if s.is_server_error() => return Err(ProviderError::Unavailable),
            _ => return Err(ProviderError::Protocol("unexpected HTTP status")),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ProviderError::Unavailable)?
        {
            if chunk.len() > MAX_PAGE_BYTES.saturating_sub(body.len()) {
                return Err(ProviderError::Protocol("metadata page exceeds limit"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
    async fn check_cooldown(&self) -> Result<(), ProviderError> {
        if let Some(deadline) = *self.cooldown.lock().await {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                return Err(ProviderError::Throttled(remaining));
            }
        }
        Ok(())
    }
    async fn throttle(&self, response: &reqwest::Response) -> Result<ProviderError, ProviderError> {
        let delay = retry_after(
            response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()),
            SystemTime::now(),
        );
        let deadline = Instant::now()
            .checked_add(delay)
            .ok_or(ProviderError::Protocol("retry delay overflow"))?;
        let mut cooldown = self.cooldown.lock().await;
        *cooldown = Some(cooldown.map_or(deadline, |old| old.max(deadline)));
        Ok(ProviderError::Throttled(delay))
    }
    fn resource_url(&self, segments: &[&str]) -> Result<Url, ProviderError> {
        if segments
            .iter()
            .any(|s| s.is_empty() || *s == "." || *s == "..")
        {
            return Err(ProviderError::Protocol("invalid resource ID"));
        }
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| ProviderError::Protocol("Graph endpoint"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }
    pub async fn resource<T: serde::de::DeserializeOwned>(
        &self,
        segments: &[&str],
        cancel: &CancellationToken,
    ) -> Result<T, ProviderError> {
        let url = self.resource_url(segments)?;
        self.resource_at(url, cancel).await
    }

    async fn resource_at<T: serde::de::DeserializeOwned>(
        &self,
        url: Url,
        cancel: &CancellationToken,
    ) -> Result<T, ProviderError> {
        let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        tokio::select! {biased;
            _=cancel.cancelled()=>Err(ProviderError::Cancelled),
            result=tokio::time::timeout(Duration::from_secs(45),self.request_bytes(url))=>{
                let body=result.map_err(|_|ProviderError::Unavailable)??;
                serde_json::from_slice(&body).map_err(|_|ProviderError::Protocol("invalid Graph resource"))
            }
        }
    }
    /// An explicitly selected library does not require a personal drive.
    pub async fn connection_drives(
        &self,
        selected: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Vec<DriveInfo>, ProviderError> {
        match selected {
            Some(id) => Ok(vec![self.drive(id, cancel).await?]),
            None => self.drives(cancel).await,
        }
    }
    pub async fn drives_with_site(
        &self,
        site: &SharePointSite,
        cancel: &CancellationToken,
    ) -> Result<Vec<DriveInfo>, ProviderError> {
        let mut drives = self.drives(cancel).await?;
        let url = self.resource_url(&[
            "sites",
            &format!("{}:", site.host),
            &site.path,
            &format!("{}:", site.name),
            "drives",
        ])?;
        self.append_drives(&mut drives, url, cancel).await?;
        Ok(drives)
    }
    /// Present the default Documents drive first; never silently pick a cache library.
    pub async fn drives(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DriveInfo>, ProviderError> {
        let home: DriveInfo = self.resource(&["me", "drive"], cancel).await?;
        let mut result = vec![home];
        self.append_drives(&mut result, self.resource_url(&["me", "drives"])?, cancel)
            .await?;
        Ok(result)
    }

    async fn append_drives(
        &self,
        result: &mut Vec<DriveInfo>,
        mut url: Url,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        let path = url.path().to_owned();
        let mut drive_ids: std::collections::HashSet<_> =
            result.iter().map(|d| d.id.clone()).collect();
        let mut seen = std::collections::HashSet::new();
        loop {
            if !seen.insert(url.as_str().to_owned()) || seen.len() > 100 {
                return Err(ProviderError::Protocol(
                    "drive pagination exceeded limit or repeated a cursor",
                ));
            }
            let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
            let bytes = tokio::select! {biased; _=cancel.cancelled()=>return Err(ProviderError::Cancelled),r=tokio::time::timeout(Duration::from_secs(45),self.request_bytes(url))=>r.map_err(|_|ProviderError::Unavailable)??};
            let page: DriveList = serde_json::from_slice(&bytes)
                .map_err(|_| ProviderError::Protocol("invalid drive list"))?;
            for drive in page.value {
                if drive_ids.insert(drive.id.clone()) {
                    if drive_ids.len() > 1000 {
                        return Err(ProviderError::Protocol("drive list exceeds limit"));
                    }
                    result.push(drive);
                }
            }
            let Some(next) = page.next else { break };
            url = Url::parse(&next)
                .map_err(|_| ProviderError::Protocol("invalid drive list continuation"))?;
            if url.origin() != self.endpoint.origin()
                || url.path() != path
                || url.fragment().is_some()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(ProviderError::Protocol("invalid drive list continuation"));
            }
        }
        Ok(())
    }
    pub async fn drive(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<DriveInfo, ProviderError> {
        let drive: DriveInfo = self.resource(&["drives", id], cancel).await?;
        if drive.id != id {
            return Err(ProviderError::Protocol(
                "drive response identity does not match request",
            ));
        }
        Ok(drive)
    }
    pub async fn root(
        &self,
        drive: &str,
        cancel: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        let item: DriveItem = self.resource(&["drives", drive, "root"], cancel).await?;
        item.check_drive(drive)?;
        if item.file.is_some() {
            return Err(ProviderError::Protocol("invalid drive root"));
        }
        match map_item(item)? {
            Change::Upsert(node) if node.kind == NodeKind::Folder && !node.package => Ok(node),
            Change::Upsert(_) => Err(ProviderError::Protocol("invalid drive root")),
            _ => Err(ProviderError::NotFound),
        }
    }
    async fn fetch(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
    ) -> Result<ChangePage, ProviderError> {
        if scope.provider != "onedrive" || scope.account != self.account {
            return Err(ProviderError::Protocol("provider/account mismatch"));
        }
        let url = match cursor {
            Some(c) => self.validate_cursor(&scope.collection, &c.0)?,
            None => self.initial_url(&scope.collection)?,
        };
        let body = self.request_bytes(url).await?;
        let wire = decode_delta(&body)?;
        let checkpoint = match (wire.next, wire.delta) {
            (Some(next), None) => Checkpoint::Continue(Cursor(next)),
            (None, Some(delta)) => Checkpoint::Complete(Cursor(delta)),
            _ => {
                return Err(ProviderError::Protocol(
                    "expected exactly one continuation or delta link",
                ));
            }
        };
        self.validate_cursor(&scope.collection, &checkpoint.cursor().0)?;
        let changes = wire
            .value
            .into_iter()
            .map(|item| {
                item.check_drive(&scope.collection)?;
                map_item(item)
            })
            .collect::<Result<_, _>>()?;
        Ok(ChangePage {
            changes,
            checkpoint,
        })
    }
}
/// What this provider calls itself in a [`Scope`], and therefore part of every
/// key the metadata store is written under.
///
/// A constant rather than a literal repeated at each site: the engine derives
/// the scope from `provider_id()` while the pin and unpin paths built it by
/// hand, and the two spellings agreeing was a convention rather than a fact. A
/// divergence would not fail anywhere -- it would write pins under a key the
/// engine never reads, so pinning would quietly do nothing.
pub const PROVIDER_ID: &str = "onedrive";

#[async_trait]
impl MetadataProvider for OneDrive {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }
    async fn watch_changes(
        &self,
        scope: &Scope,
        hints: cirrove_core::notifications::ChangeHintSender,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::notifications::WatchEnd, ProviderError> {
        self.watch(scope, hints, cancel).await
    }
    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage, ProviderError> {
        let _permit = self.budget.acquire(Priority::Background, cancel).await?;
        tokio::select! { biased;
            _=cancel.cancelled()=>Err(ProviderError::Cancelled),
            result=tokio::time::timeout(Duration::from_secs(45),self.fetch(scope,cursor))=>result.unwrap_or(Err(ProviderError::Unavailable)),
        }
    }
}

#[derive(Deserialize)]
struct AccessItem {
    root: Option<serde::de::IgnoredAny>,
    #[serde(rename = "listItem")]
    list_item: Option<serde_json::Value>,
    #[serde(rename = "pendingOperations")]
    pending_operations: Option<PendingOperations>,
    publication: Option<Publication>,
    #[serde(rename = "sharepointIds")]
    sharepoint_ids: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(flatten)]
    item: DriveItem,
}
#[derive(Deserialize)]
struct PendingOperations {
    #[serde(rename = "pendingContentUpdate")]
    content_update: Option<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
struct Publication {
    level: Option<String>,
    #[serde(rename = "checkedOutBy")]
    checked_out_by: Option<serde_json::Value>,
}

impl AccessItem {
    const SELECT: &'static str = "id,name,parentReference,eTag,file,folder,package,remoteItem,deleted,publication,sharepointIds,root";

    // Keep only three WSS rights bits from the same response as the
    // selected drive item. A shortcut's own list entry is not its target.
    fn item_rights(
        &self,
        scope: &Scope,
        tenant: &str,
    ) -> Result<Option<cirrove_core::ItemRights>, ProviderError> {
        let Some(list) = self
            .list_item
            .as_ref()
            .filter(|_| self.item.ordinary_kind().is_some())
        else {
            return Ok(None);
        };
        let invalid = || ProviderError::Protocol("unverified SharePoint item rights");
        // JSON indexing also returns null on a wrong container type.
        // Reject malformed containers even when no mask is available.
        let list = list.as_object().ok_or_else(invalid)?;
        let fields = list
            .get("fields")
            .filter(|v| !v.is_null())
            .map(|v| v.as_object().ok_or_else(invalid))
            .transpose()?;
        let raw = fields.and_then(|f| f.get("PermMask"));
        // Missing rights can still leave a contradictory list identity.
        // Check every supplied binding before returning unknown rights.
        let ids = self.sharepoint_ids.as_ref();
        let list_id = ids
            .and_then(|v| v.get("listItemId"))
            .and_then(|v| v.as_str());
        if let Some(id) = list.get("id") {
            let id = id.as_str().ok_or_else(invalid)?;
            if Some(id) != list_id || id.parse::<std::num::NonZeroU32>().is_err() {
                return Err(invalid());
            }
        }
        if let Some(leaf) = fields.and_then(|f| f.get("FileLeafRef")) {
            let name = leaf.as_str().ok_or_else(invalid)?;
            if name.is_empty() || self.item.name.as_deref() != Some(name) {
                return Err(invalid());
            }
        }
        // A list item ID is local to one list. Check the expanded entry's
        // identifiers against the drive item whenever Graph supplies them.
        if let Some(expanded) = list.get("sharepointIds") {
            let expanded = expanded.as_object().ok_or_else(invalid)?;
            if expanded
                .get("listItemId")
                .is_some_and(|id| id.as_str().is_none() || id.as_str() != list_id)
            {
                return Err(invalid());
            }
            for key in ["tenantId", "siteId", "webId", "listId", "listItemUniqueId"] {
                if let Some(value) = expanded.get(key) {
                    let actual = value
                        .as_str()
                        .and_then(permissions::directory_id)
                        .ok_or_else(invalid)?;
                    if ids
                        .and_then(|v| v.get(key))
                        .and_then(|v| v.as_str())
                        .and_then(permissions::directory_id)
                        != Some(actual)
                    {
                        return Err(invalid());
                    }
                }
            }
        }
        let Some(raw) = raw else {
            return Ok(None);
        };
        let directory = permissions::directory_id(tenant)
            .filter(|id| *id != permissions::PERSONAL_TENANT)
            .ok_or_else(invalid)?;
        if ids
            .and_then(|v| v.get("tenantId"))
            .and_then(|v| v.as_str())
            .and_then(permissions::directory_id)
            != Some(directory)
            || !list.contains_key("id")
            || fields.is_none_or(|f| !f.contains_key("FileLeafRef"))
            || self
                .item
                .parent_reference
                .as_ref()
                .and_then(|p| p.drive_id.as_ref())
                != Some(&scope.collection)
        {
            return Err(invalid());
        }
        let hex = raw
            .as_str()
            .and_then(|s| s.strip_prefix("0x"))
            .filter(|s| s.len() <= 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(invalid)?;
        let mask = u64::from_str_radix(hex, 16).map_err(|_| invalid())?;
        // MS-WSSFO 2.2.2.13 AddListItems, EditListItems, DeleteListItems.
        Ok(Some(cirrove_core::ItemRights {
            add: mask & 2 != 0,
            edit: mask & 4 != 0,
            delete: mask & 8 != 0,
        }))
    }

    // A missing tenant is not a grant. Where Graph supplies the field,
    // a malformed or contradictory value rules out this connection.
    fn tenant_consistent(&self, tenant: &str) -> bool {
        self.sharepoint_ids
            .as_ref()
            .and_then(|ids| ids.get("tenantId"))
            .is_none_or(|reported| {
                permissions::directory_id(tenant).is_some_and(|expected| {
                    reported.as_str().and_then(permissions::directory_id) == Some(expected)
                })
            })
    }

    fn matches_connection(&self, connection: &OneDrive) -> bool {
        connection
            .checkout_identity
            .as_ref()
            .is_none_or(|(_, tenant)| self.tenant_consistent(tenant))
    }

    // Only the freshly checked item can identify the drive type. The mounted
    // drive may differ from the linked library containing the write target.
    fn personal_drive(&self) -> bool {
        self.item
            .parent_reference
            .as_ref()
            .and_then(|p| p.drive_type.as_deref())
            == Some("personal")
            && self.sharepoint_ids.is_none()
            && self.list_item.is_none()
    }

    fn write_rights(
        &self,
        connection: &OneDrive,
        scope: &Scope,
    ) -> Result<Option<cirrove_core::ItemRights>, ProviderError> {
        let Some((_, tenant)) = &connection.checkout_identity else {
            return Ok(None);
        };
        if !self.tenant_consistent(tenant) {
            return Err(ProviderError::Permission);
        }
        self.item_rights(scope, tenant)
    }

    fn supports_item_rights(tenant: &str) -> bool {
        permissions::directory_id(tenant).is_some_and(|id| id != permissions::PERSONAL_TENANT)
    }

    fn expand_rights(url: &mut Url, tenant: &str) {
        if Self::supports_item_rights(tenant) {
            url.query_pairs_mut().append_pair(
                "$expand",
                "listItem($select=id,sharepointIds;$expand=fields($select=FileLeafRef,PermMask))",
            );
        }
    }

    fn checkout_state(
        &self,
        identity: Option<&(String, String)>,
    ) -> Result<CheckoutState, ProviderError> {
        let Some(publication) = &self.publication else {
            return Ok(CheckoutState::Unknown);
        };
        match publication.level.as_deref() {
            Some("checkout") => Ok(CheckoutState::CheckedOut {
                holder_matches: Self::matches_holder(
                    publication,
                    self.sharepoint_ids
                        .as_ref()
                        .and_then(|ids| ids.get("tenantId")),
                    identity,
                ),
            }),
            // A recipient can see the published version while the owner
            // sees checkout on the same item. A directory user on that
            // published version is evidence for a hold only. Never infer
            // ownership from it, even if the user's ID matches.
            Some("published")
                if self.item.ordinary_kind() == Some(NodeKind::File)
                    && publication.checked_out_by.as_ref().is_some_and(|holder| {
                        holder["user"]["id"]
                            .as_str()
                            .and_then(permissions::directory_id)
                            .is_some()
                    }) =>
            {
                Ok(CheckoutState::CheckedOut {
                    holder_matches: false,
                })
            }
            _ if publication.checked_out_by.is_some() => {
                Err(ProviderError::Protocol("inconsistent checkout state"))
            }
            Some("published") => Ok(CheckoutState::Published),
            _ => Ok(CheckoutState::Unknown),
        }
    }

    fn matches_holder(
        publication: &Publication,
        item_tenant: Option<&serde_json::Value>,
        identity: Option<&(String, String)>,
    ) -> bool {
        let Some((user, tenant)) = identity else {
            return false;
        };
        let Some(holder) = publication.checked_out_by.as_ref() else {
            return false;
        };
        let principal = &holder["user"];
        let directory = permissions::directory_id(tenant);
        !user.trim().is_empty()
            && principal["id"].as_str() == Some(user.as_str())
            && [
                "application",
                "device",
                "group",
                "siteGroup",
                "sharePointGroup",
            ]
            .iter()
            .all(|key| holder[*key].is_null())
            && [principal.get("tenantId"), item_tenant]
                .into_iter()
                .flatten()
                .all(|reported| {
                    directory.is_some_and(|expected| {
                        reported.as_str().and_then(permissions::directory_id) == Some(expected)
                    })
                })
    }
}

#[async_trait]
impl ReadProvider for OneDrive {
    fn supports_same_parent_folder_rename(&self) -> bool {
        true
    }

    fn supports_cross_parent_folder_move(&self) -> bool {
        true
    }

    async fn access_metadata(
        &self,
        scope: &Scope,
        id: &str,
        tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<(Node, cirrove_core::ItemAccessState), ProviderError> {
        if scope.account != self.account || scope.provider != PROVIDER_ID {
            return Err(ProviderError::Protocol("provider/account mismatch"));
        }
        // Publication is opt-in. Keep the checkout principal out of the
        // result and do not add another request or change ordinary listings.
        let mut url = self.resource_url(&["drives", &scope.collection, "items", id])?;
        url.query_pairs_mut().append_pair(
            "$select",
            &format!("{},size,pendingOperations", AccessItem::SELECT),
        );
        AccessItem::expand_rights(&mut url, tenant);
        let current: AccessItem = self.resource_at(url, cancel).await?;
        // A linked document can report a different directory even when
        // the grant omits the user's tenant. Never infer guest rights from
        // matching IDs alone across a reported directory boundary.
        if !current.tenant_consistent(tenant) {
            return Err(ProviderError::Protocol("unverified file tenant"));
        }
        let checked_out = current.checkout_state(self.checkout_identity.as_ref())?;
        let state = cirrove_core::ItemAccessState {
            item_rights: current.item_rights(scope, tenant)?,
            list_without_item: AccessItem::supports_item_rights(tenant)
                && current.item.ordinary_kind() == Some(NodeKind::Folder)
                && current.list_item.is_none()
                && current.sharepoint_ids.as_ref().is_some_and(|ids| {
                    ids.contains_key("tenantId")
                        && !ids.contains_key("listItemId")
                        && ids
                            .get("listId")
                            .and_then(|v| v.as_str())
                            .and_then(permissions::directory_id)
                            .is_some()
                }),
            checkout: checked_out,
            pending_content_update: current
                .pending_operations
                .is_some_and(|p| p.content_update.is_some()),
        };
        Ok((current.item.into_checked_node(scope, id)?, state))
    }

    async fn item_retention(
        &self,
        scope: &Scope,
        item: &str,
        tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::RetentionSettings, ProviderError> {
        self.retention(scope, item, tenant, cancel).await
    }

    async fn diagnose_group_role(
        &self,
        scope: &Scope,
        item: &str,
        tenant: &str,
        valid_through: std::time::SystemTime,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::GroupGrant, ProviderError> {
        self.group_role(scope, item, tenant, valid_through, cancel, None)
            .await
    }

    async fn direct_item_role(
        &self,
        scope: &Scope,
        item: &str,
        user: &str,
        tenant: &str,
        valid_through: std::time::SystemTime,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::DirectGrant, ProviderError> {
        tokio::time::timeout(
            Duration::from_secs(8),
            self.sharing_role(scope, item, (user, tenant), valid_through, cancel, false),
        )
        .await
        .unwrap_or(Err(ProviderError::Unavailable))
        .map(|(direct, _)| direct)
    }

    async fn item_roles_with_groups(
        &self,
        scope: &Scope,
        item: &str,
        user: &str,
        tenant: &str,
        valid_through: std::time::SystemTime,
        cancel: &CancellationToken,
    ) -> Result<(cirrove_core::DirectGrant, Option<cirrove_core::GroupLookup>), ProviderError> {
        tokio::time::timeout(
            Duration::from_secs(8),
            self.sharing_role(scope, item, (user, tenant), valid_through, cancel, true),
        )
        .await
        .unwrap_or(Err(ProviderError::Unavailable))
    }

    /// One metadata read. `createLink` would grant access and is never used.
    async fn item_web_url(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, ProviderError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Located {
            id: String,
            web_url: Option<String>,
        }
        if scope.account != self.account || scope.provider != "onedrive" {
            return Err(ProviderError::Protocol("provider/account mismatch"));
        }
        let mut url = self.resource_url(&["drives", &scope.collection, "items", id])?;
        url.set_query(Some("$select=id,webUrl"));
        let item: Located = self.resource_at(url, cancel).await?;
        if item.id != id {
            return Err(ProviderError::Protocol(
                "item response identity does not match request",
            ));
        }
        item.web_url
            .as_deref()
            .and_then(parse_browser_url)
            .map(|url| Some(String::from(url)))
            .ok_or(ProviderError::Protocol(
                "Graph item has no trusted browser address",
            ))
    }

    async fn root_sharing_url(
        &self,
        scope: &Scope,
        root_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, cirrove_core::sharing::ShareError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Located {
            id: String,
            web_url: Option<String>,
        }
        if scope.account != self.account || scope.provider != PROVIDER_ID {
            return Err(ProviderError::Protocol("provider/account mismatch").into());
        }
        let mut url = self.resource_url(&["drives", &scope.collection, "items", root_id])?;
        url.set_query(Some("$select=id,webUrl"));
        let item: Located = self.resource_at(url, cancel).await?;
        if item.id != root_id {
            return Err(
                ProviderError::Protocol("item response identity does not match request").into(),
            );
        }
        item.web_url
            .as_deref()
            .and_then(parse_sharing_url)
            .map(|url| Some(String::from(url)))
            .ok_or(cirrove_core::sharing::ShareError::UntrustedUrl)
    }

    async fn item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::sharing::ProviderSharingInquiry, cirrove_core::sharing::ShareError>
    {
        self.inquire_item_sharing(scope, id, tenant, cancel).await
    }

    async fn prepare_share_link(
        &self,
        scope: &Scope,
        tenant: &str,
        params: &cirrove_core::sharing::ShareLinkParams,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn cirrove_core::sharing::PreparedShareLink>, cirrove_core::sharing::ShareError>
    {
        self.prepare_item_share_link(scope, tenant, params, cancel)
            .await
    }

    fn name_problem(&self, name: &str) -> Option<cirrove_core::NameProblem> {
        naming::name_problem(name)
    }
    fn read_path_counters(&self) -> Option<cirrove_core::ReadPathCounters> {
        let counters = self.read_counters();
        Some(cirrove_core::ReadPathCounters {
            setups: counters.setups,
            renewals: counters.renewals,
            conditional_ranges: counters.conditional_ranges,
            conditional_windows: counters.conditional_windows,
            fallback_ranges: counters.fallback_ranges,
            fallback_windows: counters.fallback_windows,
            graph_gets: counters.graph_get_attempts,
            content_gets: counters.content_get_attempts,
        })
    }
    async fn open_read_session(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<Option<Arc<dyn cirrove_core::reads::ReadSession>>, ProviderError> {
        if !self.conditional_reads {
            return Ok(None);
        }
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if scope.account != self.account || scope.provider != "onedrive" {
            return Err(ProviderError::Protocol("provider/account mismatch"));
        }
        Ok(Some(Arc::new(read_sessions::GraphReadSession::new(
            self.clone(),
            scope,
            node,
        )?)))
    }

    async fn node(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        if scope.account != self.account || scope.provider != "onedrive" {
            return Err(ProviderError::Protocol("provider/account mismatch"));
        }
        let item: DriveItem = self
            .resource(&["drives", &scope.collection, "items", id], cancel)
            .await?;
        item.into_checked_node(scope, id)
    }
    async fn children(
        &self,
        scope: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        if scope.account != self.account || scope.provider != "onedrive" {
            return Err(ProviderError::Protocol("provider/account mismatch"));
        }
        let base =
            self.resource_url(&["drives", &scope.collection, "items", parent, "children"])?;
        let url = match cursor {
            Some(c) => self.validate_cursor(&scope.collection, &c.0)?,
            None => base.clone(),
        };
        if url.path() != base.path() {
            return Err(ProviderError::Protocol(
                "directory continuation outside parent",
            ));
        }
        let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        let body = tokio::select! {biased;_=cancel.cancelled()=>return Err(ProviderError::Cancelled),r=tokio::time::timeout(Duration::from_secs(45),self.request_bytes(url))=>r.map_err(|_|ProviderError::Unavailable)??};
        let page: ChildrenResponse = serde_json::from_slice(&body)
            .map_err(|_| ProviderError::Protocol("invalid directory response"))?;
        if let Some(next) = &page.next {
            let parsed = self.validate_cursor(&scope.collection, next)?;
            if parsed.path() != base.path() {
                return Err(ProviderError::Protocol(
                    "directory continuation outside parent",
                ));
            }
        }
        let mut nodes = vec![];
        for item in page.value {
            item.check_drive(&scope.collection)?;
            if let Change::Upsert(mut node) = map_item(item)? {
                if node.parent_id.as_deref().is_some_and(|id| id != parent) {
                    return Err(ProviderError::Protocol(
                        "directory response parent does not match request",
                    ));
                }
                node.parent_id = Some(parent.into());
                nodes.push(node);
            }
        }
        Ok(DirectoryPage {
            nodes,
            next: page.next.map(Cursor),
        })
    }
    async fn read_range(
        &self,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        if scope.account != self.account || scope.provider != "onedrive" {
            return Err(ProviderError::Protocol("provider/account mismatch"));
        }
        if offset >= node.size || length == 0 {
            return Ok(vec![]);
        }
        if length > 8 * 1024 * 1024 {
            return Err(ProviderError::Protocol("range exceeds memory limit"));
        }
        let _permit = self.budget.acquire(Priority::Content, cancel).await?;
        tokio::select! {biased;
            _=cancel.cancelled()=>Err(ProviderError::Cancelled),
            result=tokio::time::timeout(Duration::from_secs(60),self.fetch_range(scope,node,offset,length))=>result.map_err(|_|ProviderError::Unavailable)?,
        }
    }
}
#[derive(Deserialize)]
pub(crate) struct ChildrenResponse {
    value: Vec<DriveItem>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

fn retry_after(header: Option<&str>, now: SystemTime) -> Duration {
    header
        .and_then(|v| {
            v.parse::<u64>().ok().map(Duration::from_secs).or_else(|| {
                httpdate::parse_http_date(v)
                    .ok()
                    .map(|date| date.duration_since(now).unwrap_or_default())
            })
        })
        .unwrap_or(Duration::from_secs(30))
        .max(Duration::from_secs(1))
}

#[derive(Deserialize)]
struct DriveList {
    value: Vec<DriveInfo>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct DeltaResponse {
    value: Vec<DriveItem>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
    #[serde(rename = "@odata.deltaLink")]
    delta: Option<String>,
}

fn decode_delta(body: &[u8]) -> Result<DeltaResponse, ProviderError> {
    use serde_path_to_error::Segment::{Map, Seq};

    let mut json = serde_json::Deserializer::from_slice(body);
    let response = serde_path_to_error::deserialize(&mut json).map_err(|error| {
        // This reaches feed status and the journal. Only report static schema
        // descriptions, never Serde's error text, keys, values or item positions.
        let path: Vec<_> = error.path().iter().collect();
        let message = match path.as_slice() {
            [Map { key }] if key == "@odata.nextLink" || key == "@odata.deltaLink" => {
                "invalid Graph delta continuation field"
            }
            [Map { key }] if key == "value" => "invalid Graph delta item list",
            [Map { key }, Seq { .. }, rest @ ..] if key == "value" => match rest.first() {
                Some(Map { key }) => match key.as_str() {
                    "id" => "invalid Graph delta item ID",
                    "name" => "invalid Graph delta item name",
                    "size" => "invalid Graph delta item size",
                    "eTag" | "cTag" => "invalid Graph delta item revision",
                    "lastModifiedDateTime" => "invalid Graph delta item modification timestamp",
                    "parentReference" => "invalid Graph delta item parent reference",
                    "remoteItem" => "invalid Graph delta shortcut metadata",
                    "@microsoft.graph.downloadUrl" => "invalid Graph delta download reference",
                    _ => "invalid Graph delta item metadata",
                },
                _ => "invalid Graph delta item metadata",
            },
            _ => "invalid Graph delta response envelope",
        };
        ProviderError::Protocol(message)
    })?;
    json.end()
        .map_err(|_| ProviderError::Protocol("invalid Graph delta response envelope"))?;
    Ok(response)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveItem {
    id: String,
    name: Option<String>,
    size: Option<u64>,
    e_tag: Option<String>,
    c_tag: Option<String>,
    last_modified_date_time: Option<String>,
    parent_reference: Option<Parent>,
    file: Option<serde_json::Value>,
    folder: Option<serde_json::Value>,
    package: Option<serde_json::Value>,
    deleted: Option<serde_json::Value>,
    remote_item: Option<RemoteItem>,
    #[serde(rename = "@microsoft.graph.downloadUrl")]
    download_url: Option<String>,
}
impl DriveItem {
    // Browsing projects notebooks as folders. A write receipt or a retry
    // needs the original facets before that projection loses information.
    fn ordinary_kind(&self) -> Option<NodeKind> {
        if self.deleted.is_some() || self.remote_item.is_some() || self.package.is_some() {
            return None;
        }
        match (&self.file, &self.folder) {
            (Some(file), None) if file.is_object() => Some(NodeKind::File),
            (None, Some(folder)) if folder.is_object() => Some(NodeKind::Folder),
            _ => None,
        }
    }

    fn into_checked_node(self, scope: &Scope, id: &str) -> Result<Node, ProviderError> {
        // A direct lookup can validate a selected item or an ancestor before
        // a write. Do not let the listing projection guess its ordinary type.
        if self.deleted.is_none()
            && self.remote_item.is_none()
            && self.package.is_none()
            && self.ordinary_kind().is_none()
        {
            return Err(ProviderError::Protocol("invalid item type"));
        }
        self.into_requested_node(scope, id)
    }

    fn into_requested_node(self, scope: &Scope, id: &str) -> Result<Node, ProviderError> {
        self.check_drive(&scope.collection)?;
        if self.id != id {
            return Err(ProviderError::Protocol(
                "item response identity does not match request",
            ));
        }
        match map_item(self)? {
            Change::Upsert(node) => Ok(node),
            _ => Err(ProviderError::NotFound),
        }
    }

    // The outer item belongs to the requested drive. Only the nested remoteItem
    // of a shortcut may point elsewhere. Graph can omit the parent on a root
    // or tombstone, so reject contradictions without requiring that field.
    fn check_drive(&self, drive: &str) -> Result<(), ProviderError> {
        if self
            .parent_reference
            .as_ref()
            .and_then(|p| p.drive_id.as_deref())
            .is_some_and(|id| id != drive)
        {
            return Err(ProviderError::Protocol(
                "item response drive does not match request",
            ));
        }
        Ok(())
    }

    fn matches_read(&self, scope: &Scope, node: &Node) -> bool {
        self.id == node.id
            && self.ordinary_kind() == Some(NodeKind::File)
            && self.check_drive(&scope.collection).is_ok()
            && node
                .content_revision()
                .is_some_and(|revision| self.matches_content(revision, node.size))
    }

    fn matches_content(&self, expected: (&str, &str), size: u64) -> bool {
        let revision = match expected.0 {
            "content" => self.c_tag.as_deref(),
            "etag" => self.e_tag.as_deref(),
            _ => None,
        };
        revision == Some(expected.1) && self.size == Some(size)
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parent {
    drive_type: Option<String>,
    id: Option<String>,
    drive_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteItem {
    // Delta can send an incomplete remoteItem facet on a deleted shortcut.
    // map_item checks its target fields only when projecting a live shortcut.
    id: Option<String>,
    file: Option<serde_json::Value>,
    folder: Option<serde_json::Value>,
    package: Option<serde_json::Value>,
    parent_reference: Option<Parent>,
}
fn map_item(item: DriveItem) -> Result<Change, ProviderError> {
    if item.id.is_empty() {
        return Err(ProviderError::Protocol("empty item ID"));
    }
    if item.deleted.is_some() {
        return Ok(Change::Delete { id: item.id });
    }
    let target = item
        .remote_item
        .map(|r| {
            let target_item =
                r.id.filter(|id| !id.is_empty())
                    .ok_or(ProviderError::Protocol("shortcut missing target item"))?;
            let collection = r
                .parent_reference
                .and_then(|parent| parent.drive_id)
                .filter(|id| !id.is_empty())
                .ok_or(ProviderError::Protocol("shortcut missing target drive"))?;
            Ok(Box::new(RemoteRef {
                collection,
                item: target_item,
                kind: if r.folder.is_some() || r.package.is_some() {
                    Some(NodeKind::Folder)
                } else if r.file.is_some() {
                    Some(NodeKind::File)
                } else {
                    None
                },
            }))
        })
        .transpose()?;
    // A package carries a folder facet too, and is mapped as a folder because
    // that is what its contents are. The fact that it is a package is carried
    // separately rather than folded into the kind: the mount needs to show it
    // as a folder and refuse to change anything inside it, and a fourth
    // NodeKind would make every match on kind answer a question it does not
    // care about.
    let package = item.package.is_some();
    let kind = if target.is_some() {
        NodeKind::Shortcut
    } else if item.folder.is_some() || item.package.is_some() {
        NodeKind::Folder
    } else if item.file.is_some() {
        NodeKind::File
    } else {
        return Err(ProviderError::Protocol("unsupported item facet"));
    };
    // A zero length allows writeback to skip fetching the original bytes.
    let size = match kind {
        NodeKind::File => item
            .size
            .ok_or(ProviderError::Protocol("file missing size"))?,
        NodeKind::Folder | NodeKind::Shortcut => item.size.unwrap_or(0),
    };
    Ok(Change::Upsert(Node {
        package,
        id: item.id,
        parent_id: item.parent_reference.and_then(|p| p.id),
        name: item
            .name
            .ok_or(ProviderError::Protocol("item missing name"))?,
        kind,
        size,
        modified_unix: item
            .last_modified_date_time
            .as_deref()
            .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
            .map(|t| t.timestamp().max(0) as u64)
            .unwrap_or(0),
        etag: item.e_tag,
        content_version: item.c_tag,
        target,
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    const USER_TENANT: &str = "aaaaaaaa-0000-4000-8000-000000000018";
    fn scope() -> Scope {
        Scope {
            account: "fixture".into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        }
    }
    fn provider(endpoint: Url) -> OneDrive {
        OneDrive::build(
            "fixture".into(),
            Arc::new(StaticToken(SecretString::from("fake-token"))),
            endpoint,
        )
        .unwrap()
    }
    async fn server(
        status: u16,
        body: &str,
        headers: &str,
    ) -> (Url, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/v1.0/");
        let url = Url::parse(&base).unwrap();
        let body = body.to_owned();
        let headers = headers.to_owned();
        let task =
            tokio::spawn(async move { respond(&listener, &base, status, &body, &headers).await });
        (url, task)
    }

    async fn respond(
        listener: &TcpListener,
        base: &str,
        status: u16,
        body: &str,
        headers: &str,
    ) -> String {
        let body = body.replace("BASE", base);
        let response = format!(
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
            body.len()
        );

        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0u8; 8192];
        let mut request = String::new();
        while !request.contains("\r\n\r\n") {
            let n = socket.read(&mut buffer).await.unwrap();
            if n == 0 {
                break;
            }
            request.push_str(&String::from_utf8_lossy(&buffer[..n]));
        }
        socket.write_all(response.as_bytes()).await.unwrap();
        request
    }

    #[tokio::test]
    async fn browser_url_is_one_read_of_the_selected_item() {
        for url in [
            "https://contoso.sharepoint.com/sites/Team/Shared%20Documents/Q%201.docx",
            "https://contoso-my.sharepoint.com/personal/me/Documents/a.txt",
            "https://contoso.sharepoint-df.com/sites/Team/a.txt",
            "https://onedrive.live.com/?cid=1&id=2",
            "https://1drv.ms/w/c/1/2",
        ] {
            let body = serde_json::json!({"id":"file","webUrl":url}).to_string();
            let (endpoint, request) = server(200, &body, "").await;
            let reply = provider(endpoint)
                .item_web_url(&scope(), "file", &CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(reply.as_deref(), Some(url));
            let request = request.await.unwrap();
            assert!(
                request.starts_with("GET /v1.0/drives/drive/items/file?$select=id,webUrl HTTP/1.1"),
                "{request}"
            );
            assert!(!request.contains("createLink"));
        }
    }

    #[tokio::test]
    async fn browser_url_refuses_other_items_origins_credentials_and_downloads() {
        for body in [
            serde_json::json!({"id":"other","webUrl":"https://contoso.sharepoint.com/a"}),
            serde_json::json!({"id":"file"}),
            serde_json::json!({"id":"file","webUrl":""}),
            serde_json::json!({"id":"file","webUrl":"http://contoso.sharepoint.com/a"}),
            serde_json::json!({"id":"file","webUrl":"https://me:pw@contoso.sharepoint.com/a"}),
            serde_json::json!({"id":"file","webUrl":"https://me@contoso.sharepoint.com/a"}),
            serde_json::json!({"id":"file","webUrl":"https://contoso.sharepoint.com:8443/a"}),
            serde_json::json!({"id":"file","webUrl":"https://sharepoint.com/a"}),
            serde_json::json!({"id":"file","webUrl":"https://contoso.sharepoint.com.example.test/a"}),
            serde_json::json!({"id":"file","webUrl":"https://evilsharepoint.com/a"}),
            serde_json::json!({"id":"file","webUrl":"https://notonedrive.live.com/a"}),
            serde_json::json!({"id":"file","webUrl":"https://contoso.sharepoint.com/_layouts/15/download.aspx?UniqueId=1"}),
            serde_json::json!({"id":"file","webUrl":"https://contoso.sharepoint.com/a?tempauth=secret"}),
            serde_json::json!({"id":"file","webUrl":"javascript:alert(1)"}),
            serde_json::json!({"id":"file","@microsoft.graph.downloadUrl":"https://contoso.sharepoint.com/a"}),
        ] {
            let (endpoint, request) = server(200, &body.to_string(), "").await;
            let reply = provider(endpoint)
                .item_web_url(&scope(), "file", &CancellationToken::new())
                .await;
            assert!(
                matches!(reply, Err(ProviderError::Protocol(_))),
                "{body}: {reply:?}"
            );
            request.await.unwrap();
        }
    }

    #[tokio::test]
    async fn browser_url_rejects_a_foreign_scope_without_a_request() {
        let graph = provider(Url::parse("http://127.0.0.1:9/v1.0/").unwrap());
        for foreign in [
            Scope {
                account: "other".into(),
                ..scope()
            },
            Scope {
                provider: "googledrive".into(),
                ..scope()
            },
        ] {
            assert!(matches!(
                graph
                    .item_web_url(&foreign, "file", &CancellationToken::new())
                    .await,
                Err(ProviderError::Protocol("provider/account mismatch"))
            ));
        }
    }

    #[tokio::test]
    async fn group_candidates_cannot_hide_a_later_direct_grant_or_start_early() {
        for count in [0, 1, 20, 21, 100, 101] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
            let graph = provider(Url::parse(&base).unwrap());
            let groups: Vec<_> = (1..=count).map(|id| serde_json::json!({
                "id":format!("group-{id}"),"roles":["owner"],"grantedToV2":{"group":{"id":format!("55555555-5555-4555-8555-{id:012}")}}
            })).collect();
            let first = serde_json::json!({"value":groups,
                "@odata.nextLink":"BASEdrives/drive/items/file/permissions?page=2"})
            .to_string();
            let second = r#"{"value":[{"id":"direct","roles":["read"],"grantedToV2":{"user":{"id":"me"}}}]}"#;
            let serve = async {
                for _ in 0..2 {
                    let one = respond(&listener, &base, 200, &first, "").await;
                    assert!(one.starts_with("GET /v1.0/drives/drive/items/file/permissions?"));
                    let two = respond(&listener, &base, 200, second, "").await;
                    assert!(
                        two.starts_with("GET /v1.0/drives/drive/items/file/permissions?page=2 ")
                    );
                }
            };
            let cancel = CancellationToken::new();
            let selected = scope();
            let query = graph.item_roles_with_groups(
                &selected,
                "file",
                "me",
                USER_TENANT,
                std::time::SystemTime::now(),
                &cancel,
            );
            let (_, result) =
                tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(serve, query) })
                    .await
                    .unwrap();
            let (direct, membership) = result.unwrap();
            assert_eq!(direct.role, cirrove_core::DirectRole::Read);
            assert_eq!(membership.is_some(), (1..=100).contains(&count));
            cancel.cancel();
            if let Some(lookup) = membership {
                assert!(matches!(lookup.await, Err(ProviderError::Cancelled)));
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(50), listener.accept())
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn list_item_rights_require_the_matching_directory_drive_name_and_list_item() {
        use serde_json::json;
        let reply = json!({
            "id":"report", "name":"report.txt", "file":{}, "eTag":"v1",
            "parentReference":{"driveId":"drive","id":"folder"},
            "sharepointIds":{"tenantId":USER_TENANT,"listItemId":"17"},
            "listItem":{"id":"17","fields":{"FileLeafRef":"report.txt","PermMask":"0x7FFFFFFFFFFFFFF5"}}
        });
        let parse = |value| {
            serde_json::from_value::<AccessItem>(value)
                .unwrap()
                .item_rights(&scope(), USER_TENANT)
        };
        let rights = parse(reply.clone()).unwrap().unwrap();
        assert!(rights.edit && !rights.add && !rights.delete);
        // A local item number and leaf name can recur in another list.
        let mut expanded = reply.clone();
        let other = "bbbbbbbb-1111-4000-8000-000000000022";
        let keys = ["listId", "siteId", "webId", "listItemUniqueId"];
        for key in keys {
            expanded["sharepointIds"][key] = json!(other);
        }
        expanded["listItem"]["sharepointIds"] = expanded["sharepointIds"].clone();
        for key in keys {
            expanded["listItem"]["sharepointIds"][key] = json!(other.to_uppercase());
        }
        assert_eq!(parse(expanded.clone()).unwrap(), Some(rights));
        for key in keys.into_iter().chain(["tenantId", "listItemId"]) {
            let mut bad = expanded.clone();
            bad["listItem"]["sharepointIds"][key] = match key {
                "listItemId" => json!("18"),
                "tenantId" => json!(other),
                _ => json!(USER_TENANT),
            };
            assert!(parse(bad).is_err(), "{key}");
        }
        for malformed in [
            json!(false),
            json!({"siteId":null}),
            json!({"listId":"bad"}),
        ] {
            let mut bad = expanded.clone();
            bad["listItem"]["sharepointIds"] = malformed;
            assert!(parse(bad).is_err());
        }
        for (pointer, value) in [
            ("/parentReference/driveId", json!("different")),
            (
                "/sharepointIds/tenantId",
                json!(permissions::PERSONAL_TENANT.to_string()),
            ),
            ("/sharepointIds/tenantId", json!(null)),
            ("/sharepointIds/listItemId", json!("18")),
            ("/listItem/id", json!(17)),
            ("/listItem/fields/FileLeafRef", json!("other.txt")),
            ("/listItem/fields/PermMask", json!("0x10000000000000000")),
            ("/listItem/fields/PermMask", json!("0x")),
            ("/listItem/fields/PermMask", json!("0x+8")),
            ("/listItem/fields/PermMask", json!(15)),
            ("/listItem/fields/PermMask", json!(null)),
        ] {
            let mut bad = reply.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(parse(bad).is_err(), "{pointer}");
        }
        for list in [
            json!(null),
            json!({"id":"17"}),
            json!({"id":"17","fields":null}),
            json!({"id":"17","fields":{}}),
        ] {
            let mut absent = reply.clone();
            absent["listItem"] = list;
            assert_eq!(parse(absent).unwrap(), None);
        }
        for (path, key) in [("/listItem", "id"), ("/listItem/fields", "FileLeafRef")] {
            let mut incomplete = reply.clone();
            incomplete
                .pointer_mut(path)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(parse(incomplete).is_err());
        }
        let mut ignored = reply.clone();
        ignored["remoteItem"] = json!({"id":"other"});
        assert_eq!(parse(ignored).unwrap(), None);
        let mut missing = reply;
        missing["listItem"]["fields"]
            .as_object_mut()
            .unwrap()
            .remove("PermMask");
        assert_eq!(parse(missing.clone()).unwrap(), None);
        for list in [
            json!({"id":"18"}),
            json!({"id":"17","fields":{"FileLeafRef":"other.txt"}}),
            json!({"id":"17","sharepointIds":{"listItemId":"18"}}),
        ] {
            let mut bad = missing.clone();
            bad["listItem"] = list;
            assert!(parse(bad).is_err());
        }
    }

    #[tokio::test]
    async fn named_edit_link_is_separate_from_direct_access() {
        let user = "aaaaaaaa-0000-4000-8000-000000000019";
        let link = serde_json::json!({
            "roles":["write"], "link":{"type":"edit","scope":"users"},
            "grantedToIdentitiesV2":[{"user":{"id":user}}],
            "expirationDateTime":"2099-01-01T00:00:00Z"
        });
        for (pointer, value, expected) in [
            ("/link/type", "edit", true),
            ("/link/type", "view", false),
            ("/link/scope", "anonymous", false),
            ("/link/scope", "organization", false),
            ("/roles/0", "read", false),
            ("/grantedToIdentitiesV2/0/user/id", USER_TENANT, false),
            ("/expirationDateTime", "2000-01-01T00:00:00Z", false),
        ] {
            let mut row = link.clone();
            *row.pointer_mut(pointer).unwrap() = value.into();
            let body = serde_json::json!({"value":[row,{"roles":["read"],"grantedToV2":{"user":{"id":user}}}]}).to_string();
            let (url, task) = server(200, &body, "").await;
            let grant = provider(url)
                .direct_item_role(
                    &scope(),
                    "file",
                    user,
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            task.await.unwrap();
            assert_eq!(grant.role, cirrove_core::DirectRole::Read);
            assert_eq!(grant.expires_ms, None);
            assert_eq!(grant.named_edit_link, expected);
            assert_eq!(
                grant.named_edit_link_expires_ms,
                expected.then_some(4070908800000)
            );
        }
    }

    #[tokio::test]
    async fn permission_inquiry_reports_only_current_inheritance_for_the_winning_role() {
        for (marker, reported) in [
            (r#"{"id":"parent"}"#, true),
            (r#"{"id":"file"}"#, false),
            (r#"{"id":"file","driveId":"drive"}"#, false),
            (r#"{"id":"file","driveId":"other"}"#, true),
            (r#"{"id":"parent","driveId":"drive"}"#, true),
            (r#"{"id":"parent","driveId":null}"#, false),
            (r#"{"id":"parent","driveId":" "}"#, false),
            (r#"{"id":"parent","driveId":42}"#, false),
            (r#"{"id":"","driveId":"other"}"#, false),
            (r#"{"driveId":"other"}"#, false),
            (r#"{"id":""}"#, false),
            ("null", false),
        ] {
            let body = r#"{"value":[
                {"roles":["write"],"grantedToV2":{"user":{"id":"me"}}},
                {"roles":["write"],"grantedToV2":{"user":{"id":"me"}},"inheritedFrom":MARKER,"expirationDateTime":"2099-01-01T00:00:00Z"},
                {"roles":["write"],"grantedToV2":{"user":{"id":"me"}},"inheritedFrom":{"id":"old"},"expirationDateTime":"2000-01-01T00:00:00Z"},
                {"roles":["read"],"grantedToV2":{"user":{"id":"me"}},"inheritedFrom":{"id":"parent"}},
                {"roles":["write"],"grantedToV2":{"user":{"id":"other"}},"inheritedFrom":{"id":"parent"}}
            ]}"#.replace("MARKER", marker);
            let (url, task) = server(200, &body, "").await;
            let grant = provider(url)
                .direct_item_role(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            task.await.unwrap();
            assert_eq!(grant.role, cirrove_core::DirectRole::Write);
            assert_eq!(grant.inheritance_reported, reported, "{marker}");
            assert_eq!(
                grant.expires_ms,
                reported.then_some(4070908800000),
                "{marker}"
            );
        }
    }

    #[tokio::test]
    async fn permission_inquiry_recognizes_graph_no_expiry_without_reviving_old_grants() {
        use cirrove_core::DirectRole::{Read, Write};
        let through = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        for (expiry, expected) in [
            ("0001-01-01T00:00:00Z", Write),
            ("0001-01-01T00:00:00.0000000+00:00", Write),
            ("0001-01-01T00:00:00.0000001Z", Read),
            ("0001-01-01T00:00:00.0000000001Z", Read),
            ("0001-01-01T00:00:00.Z", Read),
            ("0001-01-01T00:00:01Z", Read),
            ("0001-01-01T00:00:00+01:00", Read),
            ("0001-01-01T00:00:00", Read),
            ("invalid", Read),
        ] {
            let body = r#"{"value":[
                {"roles":["read"],"grantedToV2":{"user":{"id":"me"}}},
                {"roles":["write"],"expirationDateTime":"EXPIRY","grantedToV2":{"user":{"id":"me"}}},
                {"roles":["owner"],"expirationDateTime":"0001-01-01T00:00:00Z","grantedToV2":{"user":{"id":"other"}}}
            ]}"#.replace("EXPIRY", expiry);
            let (url, task) = server(200, &body, "").await;
            let role = provider(url)
                .direct_item_role(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    through,
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            task.await.unwrap();
            assert_eq!(role.role, expected, "{expiry}");
            assert_eq!(role.expires_ms, None);
        }
    }

    #[tokio::test]
    async fn permission_inquiry_excludes_write_expiring_during_preflight() {
        let until = chrono::Utc::now() + chrono::Duration::minutes(1);
        let body = r#"{"value":[{"roles":["write"],"expirationDateTime":"EXPIRY","grantedToV2":{"user":{"id":"me"}}},
                    {"roles":["read"],"grantedToV2":{"user":{"id":"me"}}}]}"#
            .replace("EXPIRY", &until.to_rfc3339());
        for (through, expected) in [
            (
                until - chrono::Duration::seconds(1),
                cirrove_core::DirectRole::Write,
            ),
            (until, cirrove_core::DirectRole::Read),
            (
                until + chrono::Duration::seconds(1),
                cirrove_core::DirectRole::Read,
            ),
        ] {
            let (url, task) = server(200, &body, "").await;
            let role = provider(url)
                .direct_item_role(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    through.into(),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            task.await.unwrap();
            assert_eq!(role.role, expected);
        }
    }

    #[tokio::test]
    async fn permission_inquiry_rejects_ambiguous_or_interrupted_pages() {
        for (status, last) in [
            (
                200,
                r#"{"id":"grant","roles":["read"],"grantedToV2":{"user":{"id":"me"}}}"#,
            ),
            (
                200,
                r#"{"id":"grant","roles":["write"],"grantedToV2":{"user":{"id":"me"}}}"#,
            ),
            (
                200,
                r#"{"id":"grant","roles":["read"],"link":{"type":"view"}}"#,
            ),
            (
                200,
                r#"{"id":"grant","roles":["read"],"expirationDateTime":"2000-01-01T00:00:00Z"}"#,
            ),
            (
                200,
                r#"{"roles":["read"],"grantedToV2":{"user":{"id":"me"}}}"#,
            ),
            (
                200,
                r#"{"id":"  ","roles":["read"],"grantedToV2":{"user":{"id":"me"}}}"#,
            ),
            (403, "denied"),
            (404, "gone"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
            let graph = provider(Url::parse(&base).unwrap());
            let first = r#"{"value":[{"id":"grant","roles":["write"],"grantedToV2":{"user":{"id":"me"}}}],
                "@odata.nextLink":"BASEdrives/drive/items/file/permissions?page=2"}"#;
            let serve = async {
                let request = respond(&listener, &base, 200, first, "").await;
                let second = format!(r#"{{"value":[{last}]}}"#);
                respond(&listener, &base, status, &second, "").await;
                request
            };
            let selected = scope();
            let cancel = CancellationToken::new();
            let query = graph.item_roles_with_groups(
                &selected,
                "file",
                "me",
                USER_TENANT,
                std::time::SystemTime::now(),
                &cancel,
            );
            let (request, result) =
                tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(serve, query) })
                    .await
                    .unwrap();
            assert!(
                matches!(
                    (status, result),
                    (200, Err(ProviderError::Protocol(_)))
                        | (403, Err(ProviderError::Permission))
                        | (404, Err(ProviderError::NotFound))
                ),
                "a changed permission listing must not publish the earlier write role"
            );
            let url = graph
                .endpoint
                .join(request.split_whitespace().nth(1).unwrap())
                .unwrap();
            assert!(url.query_pairs().any(
                |(key, value)| key == "$select" && value.split(',').any(|field| field == "id")
            ));
        }
    }

    #[tokio::test]
    async fn permission_inquiry_rechecks_paged_grants_before_returning_roles() {
        use serde_json::json;
        let direct = json!({"id":"direct","roles":["write"],"grantedToV2":{"user":{"id":"me"}}});
        let group = json!({"id":"team","roles":["owner"],"grantedToV2":{"group":{"id":"55555555-5555-4555-8555-000000000001"}}});
        let mut read = direct.clone();
        read["roles"] = json!(["read"]);
        let mut inherited = direct.clone();
        inherited["inheritedFrom"] = json!({"id":"parent"});
        let mut shorter = direct.clone();
        shorter["expirationDateTime"] = json!("2040-01-01T00:00:00Z");
        let mut other = group.clone();
        other["grantedToV2"]["group"]["id"] = json!("55555555-5555-4555-8555-000000000002");
        for (case, status, rows) in [
            ("removed", 200, json!([group])),
            ("downgraded", 200, json!([read, group])),
            ("origin", 200, json!([inherited, group])),
            ("expiry", 200, json!([shorter, group])),
            ("group", 200, json!([direct, other])),
            ("duplicate", 200, json!([direct, group, group])),
            ("unidentified", 200, json!([direct, {"roles":["read"]}])),
            ("denied", 403, json!([])),
            ("interrupted", 403, json!([])),
            ("reordered", 200, json!([group, direct])),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
            let graph = provider(Url::parse(&base).unwrap());
            let first = json!({"value":[direct],"@odata.nextLink":"BASEdrives/drive/items/file/permissions?page=2"});
            let second = json!({"value":[group]});
            let server = tokio::spawn(async move {
                let initial = respond(&listener, &base, 200, &first.to_string(), "").await;
                respond(&listener, &base, 200, &second.to_string(), "").await;
                if case == "interrupted" {
                    // Both original grants already matched. The remaining page
                    // must still succeed before either role can be returned.
                    let again = json!({"value":[first["value"][0], second["value"][0]],
                        "@odata.nextLink":"BASEdrives/drive/items/file/permissions?page=3"});
                    respond(&listener, &base, 200, &again.to_string(), "").await;
                    let last = respond(&listener, &base, status, "{}", "").await;
                    assert!(
                        last.starts_with("GET /v1.0/drives/drive/items/file/permissions?page=3 ")
                    );
                    return;
                }
                let check = respond(
                    &listener,
                    &base,
                    status,
                    &json!({"value":rows}).to_string(),
                    "",
                )
                .await;
                assert_eq!(initial.lines().next(), check.lines().next());
            });
            let cancel = CancellationToken::new();
            let result = graph
                .item_roles_with_groups(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &cancel,
                )
                .await;
            match case {
                "reordered" => {
                    let (grant, lookup) = result.unwrap();
                    assert_eq!(grant.role, cirrove_core::DirectRole::Write);
                    assert!(lookup.is_some());
                }
                "denied" | "interrupted" => {
                    assert!(matches!(result, Err(ProviderError::Permission)))
                }
                _ => assert!(
                    matches!(result, Err(ProviderError::Protocol(_))),
                    "{case} published a stale role"
                ),
            }
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn permission_recheck_compares_inheritance_source() {
        use serde_json::json;
        for (principal, is_group) in [
            (json!({"user":{"id":"me"}}), false),
            (
                json!({"group":{"id":"55555555-5555-4555-8555-000000000001"}}),
                true,
            ),
        ] {
            for (origin, changed) in [
                (
                    json!({"id":"parent","driveId":"drive","name":"renamed"}),
                    false,
                ),
                (json!({"id":"other","driveId":"drive"}), true),
                (json!({"id":"parent","driveId":"other"}), true),
            ] {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
                let graph = provider(Url::parse(&base).unwrap());
                let mut row = json!({"id":"grant","roles":["write"],"grantedToV2":principal,
                    "inheritedFrom":{"id":"parent"}});
                let first = json!({"value":[row],"@odata.nextLink":"BASEdrives/drive/items/file/permissions?page=2"});
                row["inheritedFrom"] = origin;
                let repeat = json!({"value":[row]});
                let server = tokio::spawn(async move {
                    respond(&listener, &base, 200, &first.to_string(), "").await;
                    respond(&listener, &base, 200, r#"{"value":[]}"#, "").await;
                    respond(&listener, &base, 200, &repeat.to_string(), "").await;
                });
                let result = graph
                    .item_roles_with_groups(
                        &scope(),
                        "file",
                        "me",
                        USER_TENANT,
                        std::time::SystemTime::now(),
                        &CancellationToken::new(),
                    )
                    .await;
                server.await.unwrap();
                if changed {
                    assert!(
                        matches!(
                            result,
                            Err(ProviderError::Protocol("permission listing changed"))
                        ),
                        "changed origin accepted (group={is_group})"
                    );
                } else {
                    let (direct, lookup) = result.unwrap();
                    assert_eq!(lookup.is_some(), is_group);
                    assert_eq!(direct.inheritance_reported, !is_group);
                }
            }
        }
    }

    #[tokio::test]
    async fn permission_inquiry_drops_grants_expiring_between_pages() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = provider(Url::parse(&base).unwrap());
        let task = tokio::spawn(async move {
            let expiry = chrono::Utc::now() + chrono::Duration::seconds(1);
            let first = r#"{"value":[{"id":"write-grant","roles":["write"],"expirationDateTime":"EXPIRY","grantedToV2":{"user":{"id":"me"}}},
                {"id":"read-grant","roles":["read"],"grantedToV2":{"user":{"id":"me"}}}],
                "@odata.nextLink":"BASEdrives/drive/items/file/permissions?page=2"}"#
                .replace("EXPIRY", &expiry.to_rfc3339());
            respond(&listener, &base, 200, &first, "").await;
            let (mut second, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                request.push(second.read_u8().await.unwrap());
            }
            // Prove page one was processed while the write grant was still valid.
            assert!(chrono::Utc::now() < expiry);
            tokio::time::sleep(Duration::from_millis(1050)).await;
            assert!(chrono::Utc::now() >= expiry);
            second.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 12\r\n\r\n{\"value\":[]}").await.unwrap();
            respond(&listener, &base, 200, &first, "").await;
            respond(&listener, &base, 200, r#"{"value":[]}"#, "").await;
        });
        let result = graph
            .direct_item_role(
                &scope(),
                "file",
                "me",
                USER_TENANT,
                std::time::SystemTime::now(),
                &CancellationToken::new(),
            )
            .await;
        task.await.unwrap();
        assert_eq!(result.unwrap().role, cirrove_core::DirectRole::Read);
    }

    #[tokio::test]
    async fn permission_inquiry_visits_all_pages_and_honours_cancellation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = provider(Url::parse(&base).unwrap());
        let task = tokio::spawn(async move {
            let first = r#"{"value":[{"id":"read-grant","roles":["read"],"grantedToV2":{"user":{"id":"me"}}}],
                "@odata.nextLink":"BASEdrives/drive/items/file/permissions?page=2"}"#;
            let last = r#"{"value":[{"id":"write-grant","roles":["write"],"inheritedFrom":{"id":"parent"},"grantedToV2":{"user":{"id":"me"}}}]}"#;
            for _ in 0..2 {
                let initial = respond(&listener, &base, 200, first, "").await;
                let request = respond(&listener, &base, 200, last, "").await;
                assert!(initial.lines().next().unwrap().contains("inheritedFrom"));
                assert!(
                    request.starts_with("GET /v1.0/drives/drive/items/file/permissions?page=2 ")
                );
            }
        });
        let cancel = CancellationToken::new();
        let role = graph
            .direct_item_role(
                &scope(),
                "file",
                "me",
                USER_TENANT,
                std::time::SystemTime::now(),
                &cancel,
            )
            .await
            .unwrap();
        assert_eq!(role.role, cirrove_core::DirectRole::Write);
        assert!(role.inheritance_reported);
        task.await.unwrap();
        cancel.cancel();
        assert!(matches!(
            graph
                .direct_item_role(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &cancel
                )
                .await,
            Err(ProviderError::Cancelled)
        ));
    }

    #[tokio::test]
    async fn permission_inquiry_keeps_read_when_stronger_grants_mix_principals() {
        use serde_json::json;
        for key in [
            "group",
            "siteGroup",
            "sharePointGroup",
            "application",
            "device",
        ] {
            for field in ["grantedToV2", "grantedTo"] {
                let mut stronger = json!({"roles":["owner"], "grantedToV2":{"user":{"id":"me"}}});
                stronger[field] = json!({"user":{"id":"me"}, (key):{"id":"other"}});
                let body = json!({"value":[stronger,
                    {"roles":["read"], "grantedToV2":{"user":{"id":"me"},"siteUser":{"id":"42"},"group":null}}
                ]});
                let (url, task) = server(200, &body.to_string(), "").await;
                let grant = provider(url)
                    .direct_item_role(
                        &scope(),
                        "file",
                        "me",
                        USER_TENANT,
                        std::time::SystemTime::now(),
                        &CancellationToken::new(),
                    )
                    .await
                    .unwrap();
                task.await.unwrap();
                assert_eq!(
                    grant.role,
                    cirrove_core::DirectRole::Read,
                    "{key} in {field}"
                );
            }
        }
    }

    #[tokio::test]
    async fn permission_inquiry_uses_only_the_matching_direct_user() {
        use cirrove_core::DirectRole;
        let cancel = CancellationToken::new();
        for (body, expected) in [
            (
                r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"me"}},"grantedToIdentitiesV2":[{"user":{"id":"me"}}]},
                  {"roles":["read"],"grantedToV2":{"user":{"id":"me"}},"grantedToIdentitiesV2":[]}]}"#,
                DirectRole::Read,
            ),
            (
                r#"{"value":[{"roles":["write"],"grantedTo":{"user":{"id":"me"}},"grantedToIdentities":[{"user":{"id":"other"}}]}]}"#,
                DirectRole::Unknown,
            ),
            (
                r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"me","tenantId":"AAAAAAAA-0000-4000-8000-000000000018"}}}]}"#,
                DirectRole::Write,
            ),
            (
                r#"{"value":[{"roles":["write"],"grantedTo":{"user":{"id":"me","tenantId":"invalid"}}},{"roles":["owner"],"grantedToV2":{"user":{"id":"me","tenantId":null}}}]}"#,
                DirectRole::Unknown,
            ),
            (
                r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"other"}}},{"roles":["read"],"grantedToV2":{"user":{"id":"me"}}}]}"#,
                DirectRole::Read,
            ),
            (
                r#"{"value":[{"roles":["write"],"grantedTo":{"user":{"id":"me"}}}]}"#,
                DirectRole::Write,
            ),
            (
                r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"me"}}}]}"#,
                DirectRole::Owner,
            ),
            (
                r#"{"value":[{"roles":["write"],"link":{},"grantedToV2":{"user":{"id":"me"}}},{"roles":["owner"],"grantedToV2":{"group":{"id":"me"}}}]}"#,
                DirectRole::Unknown,
            ),
            (
                r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"other"}},"grantedTo":{"user":{"id":"me"}}}]}"#,
                DirectRole::Unknown,
            ),
            (
                r#"{"value":[{"roles":["owner"],"expirationDateTime":"2000-01-01T00:00:00Z","grantedToV2":{"user":{"id":"me"}}}]}"#,
                DirectRole::Unknown,
            ),
        ] {
            let (url, task) = server(200, body, "").await;
            let role = provider(url)
                .direct_item_role(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &cancel,
                )
                .await
                .unwrap();
            assert_eq!(role.role, expected);
            let request = task.await.unwrap();
            assert!(request.starts_with("GET /v1.0/drives/drive/items/file/permissions?"));
            let target = request.split_whitespace().nth(1).unwrap();
            let url = Url::parse("http://localhost/")
                .unwrap()
                .join(target)
                .unwrap();
            let (_, select) = url.query_pairs().find(|(key, _)| key == "$select").unwrap();
            for field in ["grantedToIdentitiesV2", "grantedToIdentities"] {
                assert!(select.split(',').any(|value| value == field));
            }
        }
    }

    #[tokio::test]
    async fn permission_inquiry_refuses_foreign_scope_page_or_denial() {
        let cancel = CancellationToken::new();
        let (url, task) = server(403, "private-provider-detail", "").await;
        let graph = provider(url);
        let mut foreign = scope();
        foreign.account = "elsewhere".into();
        assert!(matches!(
            graph
                .direct_item_role(
                    &foreign,
                    "file",
                    "me",
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &cancel
                )
                .await,
            Err(ProviderError::Protocol(_))
        ));
        assert!(matches!(
            graph
                .direct_item_role(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &cancel
                )
                .await,
            Err(ProviderError::Permission)
        ));
        task.await.unwrap();
        let (url,_)=server(200,r#"{"value":[{"id":"owner-grant","roles":["owner"],"grantedToV2":{"user":{"id":"me"}}}],"@odata.nextLink":"BASEdrives/drive/items/other/permissions?page=2"}"#,"").await;
        assert!(matches!(
            provider(url)
                .direct_item_role(
                    &scope(),
                    "file",
                    "me",
                    USER_TENANT,
                    std::time::SystemTime::now(),
                    &cancel
                )
                .await,
            Err(ProviderError::Protocol(_))
        ));
    }

    #[test]
    fn sharepoint_site_normalizes_named_sites_only() {
        for path in ["sites", "teams"] {
            let canonical = format!("https://tenant.sharepoint.com/{path}/Our_Team-1");
            for suffix in ["", "/"] {
                let input = format!("HTTPS://Tenant.SharePoint.com/{path}/Our_Team-1{suffix}");
                assert_eq!(SharePointSite::parse(&input).unwrap().as_url(), canonical);
            }
            for invalid in [
                canonical.replace("https:", "http:"),
                format!("{canonical}?view=1"),
                format!("{canonical}#fragment"),
                format!("{canonical}//"),
            ] {
                assert!(SharePointSite::parse(&invalid).is_err());
            }
        }
    }

    #[test]
    fn selection_sharepoint_site_rejects_files_and_links() {
        for value in [
            "https://tenant.sharepoint.com/sites/..",
            "https://tenant.sharepoint.com/sites/site/channel",
            "https://tenant.sharepoint.com/sites/site?token=x",
            "https://me@tenant.sharepoint.com/sites/foo",
            "https://tenant.sharepoint.com/sites/a%2Fb",
            "https://tenant.sharepoint.com.invalid/sites/foo",
        ] {
            assert!(value.parse::<SharePointSite>().is_err());
        }
        assert!(
            "https://tenant.sharepoint.com/teams/test-1/"
                .parse::<SharePointSite>()
                .is_ok()
        );
    }

    #[tokio::test]
    async fn selection_sharepoint_site_adds_libraries_after_personal_drives() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = provider(Url::parse(&base).unwrap());
        let server = tokio::spawn(async move {
            let home = r#"{"id":"home","name":"Documents","driveType":"business"}"#;
            let first = format!(
                r#"{{"value":[{home}],"@odata.nextLink":"BASEsites/example.sharepoint.com:/sites/team:/drives?page=2"}}"#
            );
            for (path, body) in [
                ("me/drive", home),
                ("me/drives", r#"{"value":[]}"#),
                (
                    "sites/example.sharepoint.com:/sites/team:/drives",
                    first.as_str(),
                ),
                (
                    "sites/example.sharepoint.com:/sites/team:/drives?page=2",
                    r#"{"value":[{"id":"library","name":"Documents","driveType":"documentLibrary"}]}"#,
                ),
            ] {
                let request = respond(&listener, &base, 200, body, "").await;
                assert!(request.starts_with(&format!("GET /v1.0/{path} ")));
            }
        });
        let site = "https://example.sharepoint.com/sites/team".parse().unwrap();
        let choices = graph
            .drives_with_site(&site, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].id, "home");
        assert_eq!(choices[1].id, "library");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn selection_sharepoint_site_rejects_another_sites_continuation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = provider(Url::parse(&base).unwrap());
        let server = tokio::spawn(async move {
            for body in [
                r#"{"id":"home","name":"Documents","driveType":"business"}"#,
                r#"{"value":[]}"#,
                r#"{"value":[],"@odata.nextLink":"BASEsites/example.sharepoint.com:/sites/other:/drives?page=2"}"#,
            ] {
                respond(&listener, &base, 200, body, "").await;
            }
        });
        let site = "https://example.sharepoint.com/sites/team".parse().unwrap();
        assert!(matches!(
            graph
                .drives_with_site(&site, &CancellationToken::new())
                .await,
            Err(ProviderError::Protocol("invalid drive list continuation"))
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn selection_paged_same_name_drives_keep_distinct_ids_and_verify_second_root() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = provider(Url::parse(&base).unwrap());
        let server = tokio::spawn(async move {
            let home = r#"{"id":"home","name":"Documents","driveType":"business"}"#;
            let first = format!(r#"{{"value":[{home}],"@odata.nextLink":"BASEme/drives?page=2"}}"#);
            let second =
                r#"{"value":[{"id":"library","name":"Documents","driveType":"documentLibrary"}]}"#;
            let root = r#"{"id":"library-root","name":"root","folder":{},"parentReference":{"driveId":"library"}}"#;
            for (path, body) in [
                ("me/drive", home),
                ("me/drives", first.as_str()),
                ("me/drives?page=2", second),
                ("drives/library/root", root),
            ] {
                let request = respond(&listener, &base, 200, body, "").await;
                assert!(request.starts_with(&format!("GET /v1.0/{path} ")));
            }
        });
        let cancel = CancellationToken::new();
        let choices = graph.connection_drives(None, &cancel).await.unwrap();
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].id, "home");
        assert_eq!(choices[1].id, "library");
        assert_eq!(
            graph.root(&choices[1].id, &cancel).await.unwrap().id,
            "library-root"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn selection_counts_distinct_drives_on_the_final_page_including_home() {
        for additional in [999, 1000] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
            let graph = provider(Url::parse(&base).unwrap());
            let server = tokio::spawn(async move {
                let home =
                    serde_json::json!({"id":"home","name":"Documents","driveType":"business"});
                let mut drives = vec![home.clone()];
                for n in 0..additional {
                    drives.push(serde_json::json!({"id":n.to_string(),"name":"Documents","driveType":"documentLibrary"}));
                }
                respond(&listener, &base, 200, &home.to_string(), "").await;
                let page = serde_json::json!({"value":drives});
                respond(&listener, &base, 200, &page.to_string(), "").await;
            });
            let result = graph
                .connection_drives(None, &CancellationToken::new())
                .await;
            server.await.unwrap();
            if additional == 999 {
                assert_eq!(result.unwrap().len(), 1000);
            } else {
                assert!(matches!(
                    result,
                    Err(ProviderError::Protocol("drive list exceeds limit"))
                ));
            }
        }
    }

    #[tokio::test]
    async fn selection_explicit_library_skips_personal_drive() {
        let (url, task) = server(
            200,
            r#"{"id":"library","name":"Documents","driveType":"documentLibrary"}"#,
            "",
        )
        .await;
        let result = provider(url)
            .connection_drives(Some("library"), &CancellationToken::new())
            .await;
        assert!(task.await.unwrap().starts_with("GET /v1.0/drives/library "));
        let drives = result.unwrap();
        assert_eq!(drives.len(), 1);
        assert_eq!(drives[0].id, "library");
    }

    #[tokio::test]
    async fn selection_never_substitutes_a_different_drive() {
        let (url, _) = server(
            200,
            r#"{"id":"home","name":"Documents","driveType":"business"}"#,
            "",
        )
        .await;
        assert!(matches!(
            provider(url)
                .drive("library", &CancellationToken::new())
                .await,
            Err(ProviderError::Protocol(_))
        ));
    }

    #[tokio::test]
    async fn selection_root_must_be_an_ordinary_folder_on_the_selected_drive() {
        for body in [
            r#"{"id":"root","name":"Documents","folder":{},"parentReference":{"driveId":"home"}}"#,
            r#"{"id":"root","name":"Documents","folder":{},"file":{}}"#,
            r#"{"id":"file","name":"Documents","file":{}}"#,
            r#"{"id":"link","name":"Documents","remoteItem":{"id":"root","parentReference":{"driveId":"other"}}}"#,
            r#"{"id":"package","name":"Documents","package":{}}"#,
        ] {
            let (url, _) = server(200, body, "").await;
            assert!(matches!(
                provider(url)
                    .root("library", &CancellationToken::new())
                    .await,
                Err(ProviderError::Protocol(_))
            ));
        }
    }

    #[tokio::test]
    async fn selection_delta_rejects_foreign_source_even_for_deletions() {
        for facet in [r#""deleted":{}"#, r#""name":"test","file":{}"#] {
            let body = format!(
                r#"{{"value":[{{"id":"same","parentReference":{{"driveId":"other"}},{facet}}}],"@odata.deltaLink":"BASEdrives/drive/root/delta?token=finished"}}"#
            );
            let (url, _) = server(200, &body, "").await;
            assert!(matches!(
                provider(url)
                    .changes(&scope(), None, &CancellationToken::new())
                    .await,
                Err(ProviderError::Protocol(_))
            ));
        }
    }

    #[tokio::test]
    async fn selection_children_require_the_requested_parent_and_file_size() {
        for parent in [
            r#"{"driveId":"other","id":"folder"}"#,
            r#"{"driveId":"drive","id":"another"}"#,
        ] {
            let body = format!(
                r#"{{"value":[{{"id":"same","name":"report","file":{{}},"size":1,"parentReference":{parent}}}]}}"#
            );
            let (url, _) = server(200, &body, "").await;
            assert!(matches!(
                provider(url)
                    .children(&scope(), "folder", None, &CancellationToken::new())
                    .await,
                Err(ProviderError::Protocol(_))
            ));
        }
        for file in files_without_size() {
            let body = serde_json::json!({"value":[file]});
            let (url, _) = server(200, &body.to_string(), "").await;
            assert!(
                matches!(
                    provider(url)
                        .children(&scope(), "folder", None, &CancellationToken::new())
                        .await,
                    Err(ProviderError::Protocol("file missing size"))
                ),
                "directory accepted a file without a size"
            );
        }
    }

    fn files_without_size() -> [serde_json::Value; 2] {
        let file = serde_json::json!({"id":"file","name":"report","file":{},"eTag":"v1"});
        let mut null = file.clone();
        null["size"] = serde_json::Value::Null;
        [file, null]
    }

    #[tokio::test]
    async fn direct_lookup_requires_an_explicit_file_size() {
        let cancel = CancellationToken::new();
        let (url, _) = server(
            200,
            r#"{"id":"file","name":"report","file":{},"size":0,"eTag":"v1"}"#,
            "",
        )
        .await;
        assert_eq!(
            provider(url)
                .node(&scope(), "file", &cancel)
                .await
                .unwrap()
                .size,
            0
        );
        for file in files_without_size() {
            let (url, _) = server(200, &file.to_string(), "").await;
            assert!(
                matches!(
                    provider(url).node(&scope(), "file", &cancel).await,
                    Err(ProviderError::Protocol("file missing size"))
                ),
                "direct lookup accepted a file without a size"
            );
        }
    }

    #[tokio::test]
    async fn access_metadata_selects_the_size_of_the_returned_file() {
        let (url, task) = server(
            200,
            r#"{"id":"file","name":"report","file":{},"size":17,"eTag":"v1"}"#,
            "",
        )
        .await;
        let (node, _) = provider(url.clone())
            .access_metadata(&scope(), "file", USER_TENANT, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(node.size, 17);
        let request = task.await.unwrap();
        let query = url
            .join(request.split_whitespace().nth(1).unwrap())
            .unwrap();
        assert!(
            query
                .query_pairs()
                .any(|(key, value)| key == "$select"
                    && value.split(',').any(|field| field == "size")),
            "access metadata omitted size from $select"
        );
        for file in files_without_size() {
            let (url, _) = server(200, &file.to_string(), "").await;
            assert!(matches!(
                provider(url)
                    .access_metadata(&scope(), "file", USER_TENANT, &CancellationToken::new())
                    .await,
                Err(ProviderError::Protocol("file missing size"))
            ));
        }
    }

    #[tokio::test]
    async fn actual_http_maps_shortcuts_tombstones_and_delta() {
        let body = r#"{"value":[{"id":"link","name":"Team","remoteItem":{"id":"target","parentReference":{"driveId":"team-drive"}}},{"id":"gone","deleted":{}}],"@odata.deltaLink":"BASEdrives/drive/root/delta?token=next"}"#;
        let (url, task) = server(200, body, "").await;
        let p = provider(url);
        let result = p
            .changes(&scope(), None, &CancellationToken::new())
            .await
            .unwrap();
        assert!(result.checkpoint.complete());
        let Change::Upsert(node) = &result.changes[0] else {
            panic!("expected node")
        };
        assert_eq!(node.target.as_ref().unwrap().collection, "team-drive");
        assert!(matches!(result.changes[1], Change::Delete { .. }));
        let request = task.await.unwrap();
        assert!(request.contains("GET /v1.0/drives/drive/root/delta"));
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer fake-token")
        );
    }
    #[tokio::test]
    async fn graph_delta_accepts_deleted_shortcut_with_sparse_remote_item() {
        let body = r#"{"value":[
            {"id":"deleted-link","deleted":{},"remoteItem":{"file":{}}},
            {"id":"live-link","name":"Shared folder","remoteItem":{"id":"target","parentReference":{"driveId":"shared"},"folder":{}}},
            {"id":"sibling","name":"Updated.txt","file":{},"size":42}
        ],"@odata.deltaLink":"BASEdrives/drive/root/delta?token=finished"}"#;
        let (url, task) = server(200, body, "").await;
        let page = provider(url)
            .changes(&scope(), None, &CancellationToken::new())
            .await
            .unwrap();
        assert!(page.checkpoint.complete());
        assert!(page.checkpoint.cursor().0.ends_with("?token=finished"));
        assert_eq!(page.changes.len(), 3);
        assert!(matches!(&page.changes[0], Change::Delete { id } if id == "deleted-link"));
        let Change::Upsert(link) = &page.changes[1] else {
            panic!("expected a live shortcut");
        };
        let target = link.target.as_ref().unwrap();
        assert_eq!((&*target.collection, &*target.item), ("shared", "target"));
        assert_eq!(target.kind, Some(NodeKind::Folder));
        assert!(
            matches!(&page.changes[2], Change::Upsert(node) if node.id == "sibling" && node.size == 42)
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn graph_delta_requires_a_target_for_live_shortcuts() {
        for (remote, expected) in [
            (
                r#"{"parentReference":{"driveId":"shared"}}"#,
                "shortcut missing target item",
            ),
            (r#"{"id":"target"}"#, "shortcut missing target drive"),
            (
                r#"{"id":"target","parentReference":{"driveId":""}}"#,
                "shortcut missing target drive",
            ),
        ] {
            let body = format!(
                r#"{{"value":[{{"id":"link","name":"Shortcut","deleted":null,"remoteItem":{remote}}}],"@odata.deltaLink":"BASEdrives/drive/root/delta?token=finished"}}"#
            );
            let (url, task) = server(200, &body, "").await;
            let error = provider(url)
                .changes(&scope(), None, &CancellationToken::new())
                .await
                .unwrap_err();
            assert!(matches!(error, ProviderError::Protocol(message) if message == expected));
            task.await.unwrap();
        }
    }
    #[tokio::test]
    async fn malformed_delta_reports_only_a_known_schema_field() {
        let body = r#"{"value":[{"id":"private-id","name":"private-name","size":"private-size"}],"@odata.deltaLink":"BASEdrives/drive/root/delta?token=private-cursor"}"#;
        let (url, task) = server(200, body, "").await;
        let error = provider(url)
            .changes(&scope(), None, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            ProviderError::Protocol("invalid Graph delta item size")
        ));
        task.await.unwrap();
    }
    #[tokio::test]
    async fn throttling_sets_cooldown_without_a_second_network_call() {
        let (url, task) = server(429, "", "Retry-After: 60\r\n").await;
        let p = provider(url);
        let cancel = CancellationToken::new();
        assert!(matches!(
            p.changes(&scope(), None, &cancel).await,
            Err(ProviderError::Throttled(_))
        ));
        task.await.unwrap();
        assert!(matches!(
            p.changes(&scope(), None, &cancel).await,
            Err(ProviderError::Throttled(_))
        ));
    }
    #[tokio::test]
    async fn expired_cursor_is_explicit() {
        let (url, task) = server(410, "", "").await;
        let p = provider(url);
        assert!(matches!(
            p.changes(&scope(), None, &CancellationToken::new()).await,
            Err(ProviderError::CursorExpired)
        ));
        task.await.unwrap();
    }
    #[test]
    fn cursor_cannot_send_token_to_another_origin_or_drive() {
        let p = provider(Url::parse("https://graph.microsoft.com/v1.0/").unwrap());
        for url in [
            "https://evil.example/v1.0/drives/drive/root/delta",
            "https://graph.microsoft.com/v1.0/drives/other/root/delta",
            "http://graph.microsoft.com/v1.0/drives/drive/root/delta",
            "https://user@graph.microsoft.com/v1.0/drives/drive/root/delta",
        ] {
            assert!(p.validate_cursor("drive", url).is_err());
        }
    }
    #[test]
    fn retry_after_supports_dates_and_seconds() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        assert_eq!(retry_after(Some("17"), now), Duration::from_secs(17));
        assert_eq!(
            retry_after(
                Some(&httpdate::fmt_http_date(now + Duration::from_secs(23))),
                now
            ),
            Duration::from_secs(23)
        );
        assert_eq!(retry_after(Some("garbage"), now), Duration::from_secs(30));
    }
    #[tokio::test]
    async fn cancellation_interrupts_a_stalled_http_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = provider(
            Url::parse(&format!("http://{}/v1.0/", listener.local_addr().unwrap())).unwrap(),
        );
        let cancel = CancellationToken::new();
        let request_cancel = cancel.clone();
        let request = tokio::spawn(async move { p.changes(&scope(), None, &request_cancel).await });
        let (_socket, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        cancel.cancel();
        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(500), request)
                .await
                .unwrap()
                .unwrap(),
            Err(ProviderError::Cancelled)
        ));
    }
    #[tokio::test]
    async fn redirects_are_not_followed_and_error_bodies_are_not_exposed() {
        let (url, task) = server(
            302,
            "sensitive-provider-body",
            "Location: https://example.invalid/token-leak\r\n",
        )
        .await;
        let p = provider(url);
        let error = p
            .changes(&scope(), None, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(error, ProviderError::Protocol(_)));
        assert!(!format!("{error:?}").contains("sensitive-provider-body"));
        task.await.unwrap();
    }
    #[tokio::test]
    async fn response_cannot_store_a_foreign_continuation() {
        let (url, task) = server(
            200,
            r#"{"value":[],"@odata.nextLink":"https://example.invalid/leak"}"#,
            "",
        )
        .await;
        let p = provider(url);
        assert!(matches!(
            p.changes(&scope(), None, &CancellationToken::new()).await,
            Err(ProviderError::Protocol(_))
        ));
        task.await.unwrap();
    }
    async fn download_fixture(
        mode: &'static str,
    ) -> (
        OneDrive,
        Arc<Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let endpoint = Url::parse(&format!("{origin}/v1.0/")).unwrap();
        let requests = Arc::new(Mutex::new(vec![]));
        let seen = requests.clone();
        let task = tokio::spawn(async move {
            let mut metadata = 0;
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = String::new();
                let mut chunk = [0; 1024];
                while !request.contains("\r\n\r\n") {
                    let n = socket.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    request.push_str(&String::from_utf8_lossy(&chunk[..n]));
                }
                let download = request.starts_with("GET /download");
                seen.lock().await.push(request);
                let (status, headers, body) = if download {
                    match mode {
                        "throttle" => (
                            429,
                            "Retry-After: 20\r\n".into(),
                            "provider-private-error".into(),
                        ),
                        "wrong_range" => {
                            (206, "Content-Range: bytes 0-3/10\r\n".into(), "cdef".into())
                        }
                        "oversize" => (
                            206,
                            "Content-Range: bytes 2-5/10\r\n".into(),
                            "cdefg".into(),
                        ),
                        "ignored_range" => (200, String::new(), "abcdefghij".into()),
                        _ => (206, "Content-Range: bytes 2-5/10\r\n".into(), "cdef".into()),
                    }
                } else {
                    metadata += 1;
                    let version = if matches!(mode, "changed" | "metadata_changed") && metadata > 1
                    {
                        "v2"
                    } else {
                        "v1"
                    };
                    let content = if mode == "content_changed" && metadata > 1 {
                        "content-v2"
                    } else {
                        "content-v1"
                    };
                    let facet = match (mode, metadata) {
                        ("invalid_before", 1) | ("invalid_after", 2) => r#""file":false"#,
                        ("package_after", 2) => r#""file":{},"package":{}"#,
                        ("link_after", 2) => {
                            r#""file":{},"remoteItem":{"id":"other","parentReference":{"driveId":"shared"}}"#
                        }
                        _ => r#""file":{}"#,
                    };
                    if mode == "revoked_after" && metadata == 2 {
                        (403, String::new(), "private denial".into())
                    } else {
                        (
                            200,
                            String::new(),
                            format!(
                                r#"{{"id":"file","name":"file","size":10,"eTag":"{version}","cTag":"{content}",{facet},"@microsoft.graph.downloadUrl":"{origin}/download?synthetic-signed-url"}}"#
                            ),
                        )
                    }
                };
                let response = format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (provider(endpoint), requests, task)
    }
    fn download_node() -> Node {
        Node {
            package: false,
            id: "file".into(),
            name: "file".into(),
            parent_id: None,
            kind: NodeKind::File,
            size: 10,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: None,
            target: None,
        }
    }
    #[tokio::test]
    async fn content_is_exactly_ranged_and_bearer_tokens_never_reach_download_requests() {
        let (provider, requests, server) = download_fixture("ok").await;
        let result = provider
            .read_range(&scope(), &download_node(), 2, 4, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result, b"cdef");
        let requests = requests.lock().await;
        assert_eq!(requests.len(), 3);
        assert!(
            requests[0]
                .to_lowercase()
                .contains("authorization: bearer fake-token")
        );
        assert!(requests[1].to_lowercase().contains("range: bytes=2-5"));
        assert!(!requests[1].to_lowercase().contains("authorization:"));
        server.abort();
        let _ = server.await;
    }
    #[tokio::test]
    async fn signed_download_redirects_keep_credentials_and_referers_private() {
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1.0/", origin.local_addr().unwrap());
        let location = format!(
            "Location: http://{}/bytes\r\n",
            target.local_addr().unwrap()
        );
        let graph = provider(Url::parse(&base).unwrap());
        let serve = async {
            let metadata = r#"{"id":"file","file":{},"size":10,"eTag":"v1","@microsoft.graph.downloadUrl":"BASEdownload?sig=fixture"}"#;
            let headers = "Content-Range: bytes 0-8/10\r\nETag: \"strong\"\r\n";
            let mut referers = Vec::new();
            for (path, count) in [("range", 1), ("setup", 1), ("conditional", 1), ("probe", 5)] {
                if path != "conditional" {
                    let request = respond(&origin, &base, 200, metadata, "").await;
                    assert!(request.starts_with("GET /v1.0/drives/drive/items/file "));
                }
                for _ in 0..count {
                    let first = respond(&origin, &base, 302, "", &location).await;
                    assert!(first.starts_with("GET /v1.0/download?sig=fixture "));
                    assert!(!first.to_ascii_lowercase().contains("authorization:"));
                    let redirected = respond(&target, "", 206, "abcdefghi", headers)
                        .await
                        .to_ascii_lowercase();
                    assert!(redirected.starts_with("get /bytes "));
                    assert!(!redirected.contains("authorization:"));
                    if path == "conditional" {
                        assert!(redirected.contains("if-match: \"strong\""));
                    }
                    if redirected.contains("referer:") {
                        referers.push(path);
                    }
                }
                if path != "conditional" {
                    respond(&origin, &base, 200, metadata, "").await;
                }
            }
            referers
        };
        let read = async {
            let scope = scope();
            let node = download_node();
            let cancel = CancellationToken::new();
            assert_eq!(
                graph
                    .read_range(&scope, &node, 0, 9, &cancel)
                    .await
                    .unwrap(),
                b"abcdefghi"
            );
            let session = graph
                .open_read_session(&scope, &node, &cancel)
                .await
                .unwrap()
                .unwrap();
            for _ in 0..2 {
                assert_eq!(
                    session.read_range(0, 9, &cancel).await.unwrap(),
                    b"abcdefghi"
                );
            }
            let report = graph
                .inspect_read_validation(&scope, &node, &cancel)
                .await
                .unwrap();
            assert!(
                report
                    .observations
                    .iter()
                    .all(|sample| sample.redirected && sample.body_complete)
            );
        };
        let (referers, ()) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(serve, read) })
                .await
                .unwrap();
        assert!(
            referers.is_empty(),
            "redirect sent Referer for {referers:?}"
        );
    }

    #[tokio::test]
    async fn checked_range_requires_an_ordinary_accessible_file_on_both_sides() {
        for mode in [
            "revoked_after",
            "invalid_before",
            "invalid_after",
            "package_after",
            "link_after",
        ] {
            let (provider, requests, server) = download_fixture(mode).await;
            let mut node = download_node();
            node.content_version = Some("content-v1".into());
            let result = provider
                .read_range(&scope(), &node, 2, 4, &CancellationToken::new())
                .await;
            server.abort();
            let _ = server.await;
            assert!(result.is_err(), "{mode} returned bytes");
            if mode == "revoked_after" {
                assert!(matches!(result, Err(ProviderError::Permission)));
            } else {
                assert!(
                    matches!(result, Err(ProviderError::VersionChanged)),
                    "{mode} returned an unexpected error"
                );
            }
            assert_eq!(
                requests.lock().await.len(),
                if mode == "invalid_before" { 1 } else { 3 }
            );
        }
    }

    #[tokio::test]
    async fn content_rejects_changed_versions_bad_ranges_and_oversized_bodies() {
        for mode in [
            "changed",
            "wrong_range",
            "oversize",
            "ignored_range",
            "throttle",
        ] {
            let (provider, requests, server) = download_fixture(mode).await;
            let error = provider
                .read_range(&scope(), &download_node(), 2, 4, &CancellationToken::new())
                .await
                .unwrap_err();
            if mode == "changed" {
                assert!(matches!(error, ProviderError::VersionChanged));
            }
            if mode == "throttle" {
                assert!(matches!(error, ProviderError::Throttled(_)));
                assert!(matches!(
                    provider
                        .node(&scope(), "file", &CancellationToken::new())
                        .await,
                    Err(ProviderError::Throttled(_))
                ));
                assert_eq!(requests.lock().await.len(), 2);
            }
            assert!(!error.to_string().contains("provider-private-error"));
            server.abort();
            let _ = server.await;
        }
    }
    #[tokio::test]
    async fn packages_do_not_abort_delta_or_directory_enumeration() {
        let body = r#"{"value":[
            {"id":"notebook","name":"Notes","package":{"type":"oneNote"}},
            {"id":"ordinary","name":"report.txt","file":{},"size":0},
            {"id":"linked-notebook","name":"Team notes","remoteItem":{"id":"target","parentReference":{"driveId":"team"},"package":{"type":"futurePackage"}}},
            {"id":"folder","name":"Reports","folder":{}},
            {"id":"deleted","file":{},"deleted":{}}
        ],"@odata.deltaLink":"BASEdrives/drive/root/delta?token=next"}"#;
        let (url, task) = server(200, body, "").await;
        let graph = provider(url);
        let result = graph
            .changes(&scope(), None, &CancellationToken::new())
            .await;
        task.await.unwrap();
        let page = result.unwrap();
        assert_eq!(page.changes.len(), 5);
        let Change::Upsert(notebook) = &page.changes[0] else {
            panic!("missing notebook")
        };
        assert_eq!(notebook.kind, NodeKind::Folder);
        // A folder to the provider and one thing to a person: the kind says the
        // first so its contents can be listed, and this says the second so the
        // mount can refuse to change them. A fourth NodeKind would make every
        // match on kind answer a question it does not care about.
        assert!(notebook.package, "a notebook must be marked as a package");
        let Change::Upsert(ordinary) = &page.changes[1] else {
            panic!("missing ordinary file")
        };
        assert!(!ordinary.package, "an ordinary file is not a package");
        assert_eq!(ordinary.size, 0);
        let Change::Upsert(link) = &page.changes[2] else {
            panic!("missing linked notebook")
        };
        assert_eq!(link.target.as_ref().unwrap().kind, Some(NodeKind::Folder));
        assert!(
            matches!(&page.changes[3], Change::Upsert(node) if node.kind == NodeKind::Folder && !node.package)
        );
        assert!(matches!(&page.changes[4], Change::Delete { id } if id == "deleted"));

        let mut children: serde_json::Value = serde_json::from_str(body).unwrap();
        children.as_object_mut().unwrap().remove("@odata.deltaLink");
        let (url, task) = server(200, &children.to_string(), "").await;
        let graph = provider(url);
        let result = graph
            .children(&scope(), "root", None, &CancellationToken::new())
            .await;
        task.await.unwrap();
        let listing = result.unwrap();
        assert_eq!(listing.nodes.len(), 4);
        assert_eq!(listing.nodes[0].kind, NodeKind::Folder);
        assert_eq!(listing.nodes[1].size, 0);
        assert!(
            listing
                .nodes
                .iter()
                .all(|node| node.parent_id.as_deref() == Some("root"))
        );

        for file in files_without_size() {
            let mut delta: serde_json::Value = serde_json::from_str(body).unwrap();
            delta["value"][1] = file;
            let (url, _) = server(200, &delta.to_string(), "").await;
            assert!(
                matches!(
                    provider(url)
                        .changes(&scope(), None, &CancellationToken::new())
                        .await,
                    Err(ProviderError::Protocol("file missing size"))
                ),
                "delta accepted a file without a size"
            );
        }
    }
    #[tokio::test]
    async fn content_tags_allow_metadata_only_changes_but_reject_new_bytes() {
        for mode in ["metadata_changed", "content_changed"] {
            let (provider, _, server) = download_fixture(mode).await;
            let mut node = download_node();
            node.content_version = Some("content-v1".into());
            let result = provider
                .read_range(&scope(), &node, 2, 4, &CancellationToken::new())
                .await;
            server.abort();
            let _ = server.await;
            if mode == "metadata_changed" {
                assert_eq!(result.unwrap(), b"cdef");
            } else {
                assert!(matches!(result, Err(ProviderError::VersionChanged)));
            }
        }
    }
}
