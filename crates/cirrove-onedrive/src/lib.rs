//! Microsoft Graph reads and experimental upload adapter. Tokens, cursor
//! URLs and remote error bodies must never appear in logs.
mod mutation;
pub mod naming;
mod notifications;
pub mod read_probe;
mod read_sessions;
pub use read_sessions::{ReadCountersSnapshot, ReadSessionValidationReport};
mod upload;
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Change, ChangePage, Checkpoint, Cursor, DirectoryPage, MetadataProvider,
    Node, NodeKind, Priority, ProviderError, ReadProvider, RemoteRef, RequestBudget, Scope,
};
use reqwest::{Client, StatusCode, Url, redirect::Policy};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{sync::Mutex, time::Instant};

const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

pub use cirrove_core::{CollectionInfo as DriveInfo, StaticToken, TokenSource};

#[derive(Clone)]
pub struct OneDrive {
    account: String,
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
    async fn authorized_request(
        &self,
        url: Url,
    ) -> Result<(reqwest::Response, SecretString), ProviderError> {
        let token = self.tokens.access_token().await?;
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
        self.check_cooldown().await?;
        let (mut response, rejected) = self.authorized_request(url.clone()).await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            self.tokens.invalidate(&rejected).await;
            response = self.authorized_request(url).await?.0;
        }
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
        let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
        tokio::select! {biased;
            _=cancel.cancelled()=>Err(ProviderError::Cancelled),
            result=tokio::time::timeout(Duration::from_secs(45),self.request_bytes(url))=>{
                let body=result.map_err(|_|ProviderError::Unavailable)??;
                serde_json::from_slice(&body).map_err(|_|ProviderError::Protocol("invalid Graph resource"))
            }
        }
    }
    /// Present the default Documents drive first; never silently pick a cache library.
    pub async fn drives(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DriveInfo>, ProviderError> {
        let home: DriveInfo = self.resource(&["me", "drive"], cancel).await?;
        let mut result = vec![home];
        let mut url = self.resource_url(&["me", "drives"])?;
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
                if !result.iter().any(|v| v.id == drive.id) {
                    result.push(drive);
                }
            }
            let Some(next) = page.next else { break };
            url = Url::parse(&next)
                .map_err(|_| ProviderError::Protocol("invalid drive list continuation"))?;
            if url.origin() != self.endpoint.origin()
                || url.path() != self.resource_url(&["me", "drives"])?.path()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(ProviderError::Protocol("invalid drive list continuation"));
            }
            if result.len() > 1000 {
                return Err(ProviderError::Protocol("drive list exceeds limit"));
            }
        }
        Ok(result)
    }
    pub async fn drive(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<DriveInfo, ProviderError> {
        self.resource(&["drives", id], cancel).await
    }
    pub async fn root(
        &self,
        drive: &str,
        cancel: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        let item: DriveItem = self.resource(&["drives", drive, "root"], cancel).await?;
        match map_item(item)? {
            Change::Upsert(node) => Ok(node),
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
            .map(map_item)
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

#[async_trait]
impl ReadProvider for OneDrive {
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
        if item.id != id
            || item
                .parent_reference
                .as_ref()
                .and_then(|p| p.drive_id.as_ref())
                .is_some_and(|drive| drive != &scope.collection)
        {
            return Err(ProviderError::Protocol(
                "item response identity does not match request",
            ));
        }
        match map_item(item)? {
            Change::Upsert(node) => Ok(node),
            _ => Err(ProviderError::NotFound),
        }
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
            if let Change::Upsert(mut node) = map_item(item)? {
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
    fn matches_read(&self, scope: &Scope, node: &Node) -> bool {
        self.id == node.id
            && self.file.is_some()
            && self.folder.is_none()
            && self.deleted.is_none()
            && self.remote_item.is_none()
            && self
                .parent_reference
                .as_ref()
                .and_then(|p| p.drive_id.as_deref())
                .is_none_or(|drive| drive == scope.collection)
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
    Ok(Change::Upsert(Node {
        package,
        id: item.id,
        parent_id: item.parent_reference.and_then(|p| p.id),
        name: item
            .name
            .ok_or(ProviderError::Protocol("item missing name"))?,
        kind,
        size: item.size.unwrap_or(0),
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
        let body = body.replace("BASE", &base);
        let response = format!(
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
            body.len()
        );
        let task = tokio::spawn(async move {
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
        });
        (Url::parse(&base).unwrap(), task)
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
                    (
                        200,
                        String::new(),
                        format!(
                            r#"{{"id":"file","name":"file","size":10,"eTag":"{version}","cTag":"{content}","file":{{}},"@microsoft.graph.downloadUrl":"{origin}/download?synthetic-signed-url"}}"#
                        ),
                    )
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
        let body = r#"{"value":[{"id":"notebook","name":"Notes","package":{"type":"oneNote"}},{"id":"ordinary","name":"report.txt","file":{}},{"id":"linked-notebook","name":"Team notes","remoteItem":{"id":"target","parentReference":{"driveId":"team"},"package":{"type":"futurePackage"}}}],"@odata.deltaLink":"BASEdrives/drive/root/delta?token=next"}"#;
        let (url, task) = server(200, body, "").await;
        let graph = provider(url);
        let result = graph
            .changes(&scope(), None, &CancellationToken::new())
            .await;
        task.await.unwrap();
        let page = result.unwrap();
        assert_eq!(page.changes.len(), 3);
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
        let Change::Upsert(link) = &page.changes[2] else {
            panic!("missing linked notebook")
        };
        assert_eq!(link.target.as_ref().unwrap().kind, Some(NodeKind::Folder));

        let mut children: serde_json::Value = serde_json::from_str(body).unwrap();
        children.as_object_mut().unwrap().remove("@odata.deltaLink");
        let (url, task) = server(200, &children.to_string(), "").await;
        let graph = provider(url);
        let result = graph
            .children(&scope(), "root", None, &CancellationToken::new())
            .await;
        task.await.unwrap();
        let listing = result.unwrap();
        assert_eq!(listing.nodes.len(), 3);
        assert_eq!(listing.nodes[0].kind, NodeKind::Folder);
        assert!(
            listing
                .nodes
                .iter()
                .all(|node| node.parent_id.as_deref() == Some("root"))
        );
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
