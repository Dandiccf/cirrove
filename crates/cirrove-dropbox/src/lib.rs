//! Dropbox Files API adapter for the home namespace and mounted shares.

mod feed;
mod mutation;
mod notifications;
mod share;
mod transport;
mod upload;

use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Cursor, DirectoryPage, NameProblem, Node, NodeKind, Priority, ProviderError,
    ReadProvider, RequestBudget, Scope, TokenSource,
};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};

pub use share::{MountedShare, valid_share_mount_id, valid_share_namespace};

pub const PROVIDER_ID: &str = "dropbox";
pub const ROOT_ID: &str = "dropbox-root";

const MAX_ID: usize = 256;
const MAX_PATH: usize = 8192;
const MAX_TOKEN: usize = 8192;
const MAX_PAGE: usize = 2000;
const PAGE_LIMIT: u16 = 200;

pub struct DropboxProvider {
    scope: Scope,
    mounted_share: Option<share::Binding>,
    tokens: Arc<dyn TokenSource>,
    client: Client,
    metadata: Url,
    content: Url,
    notify: Url,
    budget: RequestBudget,
    cooldown: Mutex<Option<Instant>>,
    prepared: Mutex<Option<mutation::Prepared>>,
}

impl DropboxProvider {
    pub fn new(
        account: String,
        collection: String,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, ProviderError> {
        Self::build(
            account,
            collection,
            tokens,
            "https://api.dropboxapi.com/2/files/",
            "https://content.dropboxapi.com/2/files/",
            "https://notify.dropboxapi.com/2/files/",
        )
    }

    /// Synthetic service fixtures can only target loopback and cannot supply credentials.
    #[doc(hidden)]
    pub fn loopback_fixture(account: String, port: u16) -> Result<Self, ProviderError> {
        let endpoint = format!("http://127.0.0.1:{port}/2/files/");
        Self::build(
            account,
            "31".into(),
            Arc::new(cirrove_core::StaticToken(secrecy::SecretString::from(
                "fixture",
            ))),
            &endpoint,
            &endpoint,
            &endpoint,
        )
    }

    /// Synthetic mounted shared-folder fixture targeting loopback only.
    #[doc(hidden)]
    pub fn loopback_mounted_share_fixture(
        account: String,
        port: u16,
        namespace: String,
        mount_id: String,
    ) -> Result<Self, ProviderError> {
        Self::loopback_fixture(account, port)?.bind_share(namespace, mount_id)
    }

    fn build(
        account: String,
        collection: String,
        tokens: Arc<dyn TokenSource>,
        metadata: &str,
        content: &str,
        notify: &str,
    ) -> Result<Self, ProviderError> {
        if account.is_empty()
            || account.len() > MAX_ID
            || collection.is_empty()
            || collection.len() > MAX_ID
            || !collection.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(ProviderError::Protocol("invalid Dropbox scope"));
        }
        let endpoint =
            |url| Url::parse(url).map_err(|_| ProviderError::Protocol("invalid Dropbox endpoint"));
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("Cirrove/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| ProviderError::Unavailable)?;
        Ok(Self {
            scope: Scope {
                account,
                collection,
                provider: PROVIDER_ID.into(),
            },
            mounted_share: None,
            tokens,
            client,
            metadata: endpoint(metadata)?,
            content: endpoint(content)?,
            notify: endpoint(notify)?,
            budget: RequestBudget::default(),
            cooldown: Mutex::new(None),
            prepared: Mutex::new(None),
        })
    }

    fn check_scope(&self, scope: &Scope) -> Result<(), ProviderError> {
        if scope == &self.scope {
            Ok(())
        } else {
            Err(ProviderError::Permission)
        }
    }

    async fn lookup(&self, path: &str) -> Result<Entry, ProviderError> {
        let entry: Entry = self
            .rpc("get_metadata", &serde_json::json!({"path": path}))
            .await?;
        self.check_location(&entry.item().sharing)?;
        // An ID can be looked up even when Dropbox has no mounted path for
        // it in this request root. Require a mounted path as well.
        let mounted = entry
            .item()
            .path_lower
            .as_deref()
            .ok_or(ProviderError::NotFound)?;
        parent_path(Some(mounted))?;
        Ok(entry)
    }

    async fn scoped_folder(&self, id: &str) -> Result<Item, ProviderError> {
        valid_id(id)?;
        let Entry::Folder { item } = self.lookup(id).await? else {
            return Err(ProviderError::VersionChanged);
        };
        if item.id != id {
            return Err(ProviderError::VersionChanged);
        }
        Ok(item)
    }

    async fn home_folder(&self, id: &str) -> Result<Item, ProviderError> {
        self.require_home()?;
        self.scoped_folder(id).await
    }

    async fn entry_with_parent(&self, entry: Entry) -> Result<Node, ProviderError> {
        self.check_location(&entry.item().sharing)?;
        let path = parent_path(entry.item().path_lower.as_deref())?;
        let nested = !path.is_empty();
        let parent = if path.is_empty() {
            self.root_id().to_owned()
        } else {
            let Entry::Folder { item } = self.lookup(path).await? else {
                return Err(ProviderError::VersionChanged);
            };
            if item.path_lower.as_deref() != Some(path) {
                return Err(ProviderError::VersionChanged);
            }
            valid_id(&item.id)?;
            item.id
        };
        let observed_path = entry.item().path_lower.clone();
        let node = entry
            .node_in(&parent, self.share_namespace())?
            .ok_or(ProviderError::NotFound)?;
        if nested {
            // The folder at the absolute path may have been replaced. Require
            // the same revision and location relative to its stable ID.
            if parent.len() + 1 + node.name.len() > MAX_PATH {
                return Err(ProviderError::Protocol("invalid Dropbox child path"));
            }
            let member = self
                .lookup(&format!("{parent}/{}", node.name))
                .await
                .map_err(|error| match error {
                    ProviderError::NotFound => ProviderError::VersionChanged,
                    other => other,
                })?;
            if member.item().path_lower != observed_path
                || member.node_in(&parent, self.share_namespace())?.as_ref() != Some(&node)
            {
                return Err(ProviderError::VersionChanged);
            }
        }
        Ok(node)
    }

    async fn list(&self, parent: &str, page: Option<&str>) -> Result<Listing, ProviderError> {
        self.check_mounted_carrier().await?;
        let path = if parent == self.root_id() {
            ""
        } else {
            valid_id(parent)?;
            // A folder may have moved across namespace boundaries since it
            // was indexed. Validate it before starting a new directory scan.
            if page.is_none() || self.mounted_share.is_some() {
                self.scoped_folder(parent).await?;
            }
            parent
        };
        self.list_entries(path, page, false, false).await
    }

    async fn list_entries(
        &self,
        path: &str,
        page: Option<&str>,
        recursive: bool,
        include_non_downloadable: bool,
    ) -> Result<Listing, ProviderError> {
        let result: Listing = if let Some(page) = page {
            valid_token(page)?;
            self.rpc("list_folder/continue", &serde_json::json!({"cursor": page}))
                .await?
        } else {
            self.rpc(
                "list_folder",
                &serde_json::json!({
                    "path": path,
                    "recursive": recursive,
                    "include_deleted": false,
                    "include_mounted_folders": false,
                    "include_non_downloadable_files": include_non_downloadable,
                    "limit": PAGE_LIMIT,
                }),
            )
            .await?
        };
        if result.entries.len() > MAX_PAGE {
            return Err(ProviderError::Protocol("oversized Dropbox listing"));
        }
        valid_token(&result.cursor)?;
        if result.has_more && page == Some(result.cursor.as_str()) {
            return Err(ProviderError::Protocol("repeated Dropbox listing cursor"));
        }
        Ok(result)
    }
}

#[derive(Deserialize)]
struct Listing {
    entries: Vec<Entry>,
    cursor: String,
    has_more: bool,
}

impl Listing {
    fn into_page(
        self,
        parent: &str,
        share_namespace: Option<&str>,
    ) -> Result<(Vec<Node>, Option<String>), ProviderError> {
        let mut ids = HashSet::with_capacity(self.entries.len());
        let mut nodes = Vec::with_capacity(self.entries.len());
        for entry in self.entries {
            if let Some(node) = entry.node_in(parent, share_namespace)? {
                if !ids.insert(node.id.clone()) {
                    return Err(ProviderError::Protocol("duplicate Dropbox directory item"));
                }
                nodes.push(node);
            }
        }
        Ok((nodes, self.has_more.then_some(self.cursor)))
    }
}

#[derive(Deserialize)]
#[serde(tag = ".tag", rename_all = "snake_case")]
enum Entry {
    File {
        #[serde(flatten)]
        item: Item,
        size: u64,
        rev: String,
        content_hash: Option<String>,
        server_modified: Option<String>,
        is_downloadable: Option<bool>,
    },
    Folder {
        #[serde(flatten)]
        item: Item,
    },
}

#[derive(Deserialize)]
struct Item {
    id: String,
    name: String,
    path_lower: Option<String>,
    path_display: Option<String>,
    #[serde(flatten)]
    sharing: SharingMetadata,
}

#[derive(Deserialize)]
struct SharingMetadata {
    // Older entries may still identify the mounted namespace at the top level.
    shared_folder_id: Option<String>,
    parent_shared_folder_id: Option<String>,
    sharing_info: Option<SharingInfo>,
}

#[derive(Deserialize)]
struct SharingInfo {
    shared_folder_id: Option<String>,
    parent_shared_folder_id: Option<String>,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    traverse_only: bool,
    #[serde(default)]
    no_access: bool,
}

impl SharingMetadata {
    fn is_home(&self) -> bool {
        self.shared_folder_id.is_none()
            && self.parent_shared_folder_id.is_none()
            && self.sharing_info.as_ref().is_none_or(|info| {
                info.shared_folder_id.is_none()
                    && info.parent_shared_folder_id.is_none()
                    && !info.read_only
                    && !info.traverse_only
                    && !info.no_access
            })
    }

    fn check_home(&self) -> Result<(), ProviderError> {
        self.is_home().then_some(()).ok_or(ProviderError::NotFound)
    }
}

impl Entry {
    fn item(&self) -> &Item {
        match self {
            Self::File { item, .. } | Self::Folder { item } => item,
        }
    }

    fn node(self, parent: &str) -> Result<Option<Node>, ProviderError> {
        self.node_in(parent, None)
    }

    fn node_in(
        self,
        parent: &str,
        share_namespace: Option<&str>,
    ) -> Result<Option<Node>, ProviderError> {
        // include_mounted_folders=false still returns share mountpoints.
        if !self.item().sharing.is_in(share_namespace) || self.item().path_lower.is_none() {
            return Ok(None);
        }
        parent_path(self.item().path_lower.as_deref())?;
        let (item, kind, size, content_version, modified_unix) = match self {
            Self::File {
                is_downloadable: Some(false),
                ..
            } => return Ok(None),
            Self::File {
                item,
                size,
                rev,
                server_modified,
                ..
            } => {
                valid_revision(&rev)?;
                let modified = server_modified
                    .as_deref()
                    .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
                    .and_then(|date| u64::try_from(date.timestamp()).ok())
                    .unwrap_or(0);
                (item, NodeKind::File, size, Some(rev), modified)
            }
            Self::Folder { item } => (item, NodeKind::Folder, 0, None, 0),
        };
        valid_id(&item.id)?;
        if item.id == parent
            || matches!(item.name.as_str(), "" | "." | "..")
            || item.name.len() > MAX_PATH
            || item.name.contains(['/', '\0'])
        {
            return Err(ProviderError::Protocol("invalid Dropbox directory entry"));
        }
        // Dropbox reports file revisions but no directory revisions. The
        // folder tag binds the journal's observed parent and name for a move
        // preflight. It is never sent as a remote precondition.
        let etag = content_version.clone().or_else(|| {
            let mut location = Sha256::new();
            location.update(parent.as_bytes());
            location.update([0]);
            location.update(item.name.as_bytes());
            Some(format!(
                "dropbox-folder-{}",
                hex::encode(location.finalize())
            ))
        });
        Ok(Some(Node {
            id: item.id,
            parent_id: Some(parent.into()),
            name: item.name,
            kind,
            size,
            modified_unix,
            etag,
            content_version,
            target: None,
            package: false,
        }))
    }
}

fn root_node(id: &str) -> Node {
    Node {
        id: id.into(),
        parent_id: None,
        name: "Dropbox".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: None,
        content_version: None,
        target: None,
        package: false,
    }
}

fn valid_id(id: &str) -> Result<(), ProviderError> {
    if id.strip_prefix("id:").is_some_and(|suffix| {
        !suffix.is_empty()
            && id.len() <= MAX_ID
            // A slash turns this into a path relative to the ID.
            && !suffix.chars().any(|c| c == '/' || c.is_control() || c.is_whitespace())
    }) {
        Ok(())
    } else {
        Err(ProviderError::Protocol("invalid Dropbox item ID"))
    }
}

fn valid_token(value: &str) -> Result<(), ProviderError> {
    if value.trim().is_empty() || value.len() > MAX_TOKEN {
        Err(ProviderError::Protocol("invalid Dropbox continuation"))
    } else {
        Ok(())
    }
}

fn valid_revision(value: &str) -> Result<(), ProviderError> {
    if value.is_empty() || value.len() > MAX_ID || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Err(ProviderError::Protocol("invalid Dropbox revision"))
    } else {
        Ok(())
    }
}

fn parent_path(path: Option<&str>) -> Result<&str, ProviderError> {
    let path = path.ok_or(ProviderError::Protocol("Dropbox item is outside the mount"))?;
    if path.len() > MAX_PATH
        || !path.starts_with('/')
        || path[1..]
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.contains('\0'))
    {
        return Err(ProviderError::Protocol("invalid Dropbox metadata path"));
    }
    path.rsplit_once('/')
        .map(|(parent, _)| parent)
        .ok_or(ProviderError::Protocol("Dropbox metadata lacks parent"))
}

fn name_problem(name: &str) -> Option<NameProblem> {
    if matches!(name, "" | "." | "..") || name.contains('/') || name.chars().any(char::is_control) {
        Some(NameProblem::Invalid("an invalid Dropbox path component"))
    } else if name.ends_with(char::is_whitespace) {
        Some(NameProblem::Invalid("trailing whitespace"))
    } else {
        None
    }
}

// Brent's cycle detection, one fingerprint per folder. Compare with
// continuations 1, 3, 7, ... over successively doubled intervals. Once an
// interval spans a full cycle it must revisit the saved continuation.
#[derive(Default, Serialize, Deserialize)]
struct PageHistory {
    pages: u32,
    anchor: String,
}

impl PageHistory {
    fn record(&mut self, token: &str) -> Result<(), ProviderError> {
        let fingerprint = hex::encode(Sha256::digest(token.as_bytes()));
        if self.pages >= 65_536 || self.anchor == fingerprint {
            return Err(ProviderError::Protocol(
                "Dropbox continuation cycle or page limit",
            ));
        }
        self.pages += 1;
        if (self.pages + 1).is_power_of_two() {
            self.anchor = fingerprint;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct DirectoryCursor {
    scope: Scope,
    parent: String,
    page: String,
    #[serde(default)]
    history: PageHistory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    share_root: Option<String>,
}

fn dropbox_path_segments(path: &str) -> Result<Vec<&str>, ProviderError> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let Some(relative) = path.strip_prefix('/') else {
        return Err(ProviderError::Protocol("invalid Dropbox display path"));
    };
    if path.len() > MAX_PATH || path.chars().any(char::is_control) {
        return Err(ProviderError::Protocol("invalid Dropbox display path"));
    }
    let segments: Vec<&str> = relative.split('/').collect();
    if segments
        .iter()
        .any(|segment| matches!(*segment, "" | "." | ".."))
    {
        return Err(ProviderError::Protocol("invalid Dropbox display path"));
    }
    Ok(segments)
}

fn dropbox_browser_url(
    prefix: Option<&str>,
    relative: Option<(&str, &str, bool)>,
) -> Result<String, ProviderError> {
    let mut url = reqwest::Url::parse("https://www.dropbox.com/home")
        .map_err(|_| ProviderError::Protocol("invalid Dropbox browser base"))?;
    if let Some(prefix) = prefix {
        let segments = dropbox_path_segments(prefix)?;
        url.path_segments_mut()
            .map_err(|_| ProviderError::Protocol("invalid Dropbox browser base"))?
            .extend(segments);
    }
    if let Some((path, name, is_folder)) = relative {
        if matches!(name, "" | "." | "..")
            || name.len() > MAX_PATH
            || name.contains(['/', '\0'])
            || name.chars().any(char::is_control)
        {
            return Err(ProviderError::Protocol("invalid Dropbox item name"));
        }
        let segments = dropbox_path_segments(path)?;
        let Some((leaf, parents)) = segments.split_last() else {
            return Err(ProviderError::Protocol("missing Dropbox item segment"));
        };
        if leaf.to_lowercase() != name.to_lowercase() {
            return Err(ProviderError::Protocol("Dropbox display path mismatch"));
        }
        {
            let mut target = url
                .path_segments_mut()
                .map_err(|_| ProviderError::Protocol("invalid Dropbox browser base"))?;
            target.extend(parents.iter().copied());
            if is_folder {
                target.push(name);
            }
        }
        if !is_folder {
            url.query_pairs_mut().append_pair("preview", name);
        }
    }
    let rendered = String::from(url);
    if !cirrove_core::sharing::valid_raw_https_url(&rendered) {
        return Err(ProviderError::Protocol("oversized Dropbox browser URL"));
    }
    Ok(rendered)
}

fn map_dropbox_url_error(err: ProviderError) -> cirrove_core::sharing::ShareError {
    match err {
        ProviderError::Protocol("oversized Dropbox browser URL") => {
            cirrove_core::sharing::ShareError::UntrustedUrl
        }
        other => other.into(),
    }
}

#[async_trait]
impl ReadProvider for DropboxProvider {
    fn supports_same_parent_folder_rename(&self) -> bool {
        self.mounted_share.is_none()
    }

    fn supports_cross_parent_folder_move(&self) -> bool {
        self.mounted_share.is_none()
    }

    fn name_problem(&self, name: &str) -> Option<NameProblem> {
        name_problem(name)
    }

    async fn item_web_url(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, ProviderError> {
        self.check_scope(scope)?;
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if id == self.root_id() {
            if self.mounted_share.is_none() {
                return dropbox_browser_url(None, None).map(Some);
            }
            return tokio::select! { biased;
                _ = cancel.cancelled() => Err(ProviderError::Cancelled),
                result = async {
                    let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                    let share = self.mounted_carrier_share().await?.ok_or(ProviderError::Permission)?;
                    self.list_entries("", None, false, false).await?;
                    dropbox_browser_url(Some(&share.path), None).map(Some)
                } => result,
            };
        }
        valid_id(id)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let share = self.mounted_carrier_share().await?;
                let entry = self.lookup(id).await?;
                let item = entry.item();
                if item.id != id {
                    return Err(ProviderError::Protocol("Dropbox metadata ID mismatch"));
                }
                self.check_location(&item.sharing)?;
                let Some(lower) = item.path_lower.as_deref() else {
                    return Err(ProviderError::Protocol("missing Dropbox path"));
                };
                parent_path(Some(lower))?;
                let path = item
                    .path_display
                    .as_deref()
                    .filter(|display| parent_path(Some(display)).is_ok())
                    .unwrap_or(lower);
                let is_folder = matches!(entry, Entry::Folder { .. });
                dropbox_browser_url(
                    share.as_ref().map(|s| s.path.as_str()),
                    Some((path, &item.name, is_folder)),
                )
                .map(Some)
            } => result,
        }
    }

    async fn root_sharing_url(
        &self,
        scope: &Scope,
        root_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, cirrove_core::sharing::ShareError> {
        self.item_web_url(scope, root_id, cancel)
            .await
            .map_err(map_dropbox_url_error)
    }

    async fn item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        _tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::sharing::ProviderSharingInquiry, cirrove_core::sharing::ShareError>
    {
        const DROPBOX_RESTRICTION: &str = "Creating Dropbox shared links requires the Dropbox sharing.write permission, which Cirrove does not request by default so existing read and file-write grants need no extra scope. Open this item in Dropbox in your browser to create or manage shared links.";
        self.check_scope(scope)?;
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled.into());
        }
        if id == self.root_id() {
            let url = self
                .item_web_url(scope, id, cancel)
                .await
                .map_err(map_dropbox_url_error)?
                .ok_or(cirrove_core::sharing::ShareError::UnsupportedProvider)?;
            return Ok(cirrove_core::sharing::ProviderSharingInquiry {
                item_name: "Dropbox".into(),
                url: Some(url),
                native: None,
                restriction: Some(DROPBOX_RESTRICTION.into()),
                restriction_code: Some(
                    cirrove_core::sharing::ShareRestrictionCode::DropboxOauthScope,
                ),
            });
        }
        valid_id(id)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled.into()),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let share = self.mounted_carrier_share().await?;
                let entry = self.lookup(id).await?;
                let item = entry.item();
                if item.id != id {
                    return Err(ProviderError::Protocol("Dropbox metadata ID mismatch").into());
                }
                self.check_location(&item.sharing)?;
                let Some(lower) = item.path_lower.as_deref() else {
                    return Err(ProviderError::Protocol("missing Dropbox path").into());
                };
                parent_path(Some(lower))?;
                let path = item
                    .path_display
                    .as_deref()
                    .filter(|display| parent_path(Some(display)).is_ok())
                    .unwrap_or(lower);
                let is_folder = matches!(entry, Entry::Folder { .. });
                let url = dropbox_browser_url(
                    share.as_ref().map(|s| s.path.as_str()),
                    Some((path, &item.name, is_folder)),
                )
                .map_err(map_dropbox_url_error)?;
                Ok(cirrove_core::sharing::ProviderSharingInquiry {
                    item_name: item.name.clone(),
                    url: Some(url),
                    native: None,
                    restriction: Some(DROPBOX_RESTRICTION.into()),
                    restriction_code: Some(
                        cirrove_core::sharing::ShareRestrictionCode::DropboxOauthScope,
                    ),
                })
            } => result,
        }
    }

    async fn prepare_share_link(
        &self,
        scope: &Scope,
        _tenant: &str,
        _params: &cirrove_core::sharing::ShareLinkParams,
        _cancel: &CancellationToken,
    ) -> Result<Box<dyn cirrove_core::sharing::PreparedShareLink>, cirrove_core::sharing::ShareError>
    {
        self.check_scope(scope)?;
        Err(cirrove_core::sharing::ShareError::PolicyRestricted)
    }

    async fn node(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        self.check_scope(scope)?;
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if id == self.root_id() {
            if self.mounted_share.is_some() {
                self.verify_mounted_share(cancel).await?;
            }
            return Ok(root_node(id));
        }
        valid_id(id)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                self.check_mounted_carrier().await?;
                let entry = self.lookup(id).await?;
                if entry.item().id != id {
                    return Err(ProviderError::Protocol("Dropbox metadata ID mismatch"));
                }
                self.entry_with_parent(entry).await
            } => result,
        }
    }

    async fn children(
        &self,
        scope: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.check_scope(scope)?;
        let page: Option<DirectoryCursor> = cursor
            .map(|cursor| {
                if cursor.0.len() > 2 * MAX_TOKEN {
                    return Err(ProviderError::Protocol(
                        "oversized Dropbox directory cursor",
                    ));
                }
                serde_json::from_str(&cursor.0)
                    .map_err(|_| ProviderError::Protocol("invalid Dropbox directory cursor"))
            })
            .transpose()?;
        let share_root = self.mounted_share.as_ref().map(|_| self.root_id());
        if page.as_ref().is_some_and(|page| {
            page.scope != *scope
                || page.parent != parent
                || page.share_root.as_deref() != share_root
        }) {
            return Err(ProviderError::Permission);
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let listing = self.list(parent, page.as_ref().map(|page| page.page.as_str())).await?;
                let (nodes, next_page) = listing.into_page(parent, self.share_namespace())?;
                let mut history = page.map(|cursor| cursor.history).unwrap_or_default();
                let next = next_page.map(|page| {
                    history.record(&page)?;
                    serde_json::to_string(&DirectoryCursor {
                        scope: scope.clone(), parent: parent.into(), page, history,
                        share_root: share_root.map(str::to_owned),
                    }).map(Cursor).map_err(|_| ProviderError::Protocol("Dropbox directory cursor encoding"))
                }).transpose()?;
                Ok(DirectoryPage { nodes, next })
            } => result,
        }
    }

    async fn read_range(
        &self,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        self.check_scope(scope)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Content, cancel).await?;
                self.check_mounted_carrier().await?;
                self.download_range(node, offset, length).await
            } => result,
        }
    }
}

#[cfg(test)]
mod tests;
