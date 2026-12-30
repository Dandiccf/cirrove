//! Nextcloud Files through account-scoped WebDAV.

mod dav;
mod instance;
pub mod login;
mod mutation;
mod sharing;
mod transport;
mod upload;

pub use instance::Instance;
pub use mutation::validate_replacement;

use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Change, ChangePage, CheckoutState, Checkpoint, Cursor, DirectoryPage,
    ItemAccessState, MetadataProvider, Node, NodeKind, Priority, ProviderError, ReadProvider,
    RequestBudget, Scope, TokenSource, WriteTargetOperation,
    notifications::{ChangeHintSender, WatchEnd},
};
use dav::Entry;
use reqwest::{Client, Url};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use tokio::{sync::Mutex, time::Instant};

pub const PROVIDER_ID: &str = "nextcloud";
pub const ROOT_ID: &str = "nextcloud-root";
const READY: &str = "nextcloud-on-demand-root-v1";
const MAX_PATH_HINTS: usize = 4096;

pub struct NextcloudProvider {
    scope: Scope,
    instance: Instance,
    login_name: String,
    user_id: String,
    tokens: Arc<dyn TokenSource>,
    client: Client,
    home: Url,
    budget: RequestBudget,
    watch_interval: Duration,
    index_php_urls: bool,
    cooldown: Mutex<Option<Instant>>,
    prepared: Mutex<Option<mutation::Prepared>>,
    #[cfg(any(test, feature = "test-support"))]
    test_chunk_size: Option<u32>,
    paths: Mutex<HashMap<String, PathHint>>,
}

#[derive(Clone)]
struct PathHint {
    path: Vec<String>,
    collection: bool,
}

impl NextcloudProvider {
    pub fn new(
        account: String,
        collection: String,
        instance: Instance,
        login_name: String,
        user_id: String,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, ProviderError> {
        if account.is_empty()
            || account.len() > 256
            || collection.is_empty()
            || collection.len() > 8192
            || !instance::valid_segment(&user_id)
            || user_id.len() > 256
            || login_name.is_empty()
            || login_name.len() > 1024
            || login_name.contains(':')
            || login_name.chars().any(char::is_control)
        {
            return Err(ProviderError::Protocol(
                "invalid Nextcloud account or DAV identity",
            ));
        }
        let home = instance.endpoint(&["remote.php", "dav", "files", &user_id, ""])?;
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
                provider: PROVIDER_ID.into(),
                collection,
            },
            instance,
            login_name,
            user_id,
            tokens,
            client,
            home,
            budget: RequestBudget::default(),
            watch_interval: Duration::from_secs(15),
            index_php_urls: false,
            cooldown: Mutex::new(None),
            prepared: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            test_chunk_size: None,
            paths: Mutex::new(HashMap::new()),
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn with_test_chunk_size(mut self, bytes: u32) -> Self {
        assert!((1..=10 * 1024 * 1024).contains(&bytes));
        self.test_chunk_size = Some(bytes);
        self
    }

    /// Override the interval between completed home collection probes.
    pub fn with_watch_interval(mut self, interval: Duration) -> Self {
        self.watch_interval = interval.max(Duration::from_millis(10));
        self
    }

    /// Use the front controller on servers without pretty URL rewrites.
    pub fn with_index_php_urls(mut self, enabled: bool) -> Self {
        self.index_php_urls = enabled;
        self
    }

    fn check_scope(&self, scope: &Scope) -> Result<(), ProviderError> {
        if scope == &self.scope {
            Ok(())
        } else {
            Err(ProviderError::Permission)
        }
    }

    fn file_url(&self, path: &[String], collection: bool) -> Result<Url, ProviderError> {
        let mut segments = vec!["remote.php", "dav", "files", self.user_id.as_str()];
        segments.extend(path.iter().map(String::as_str));
        if collection || path.is_empty() {
            segments.push("");
        }
        self.instance.endpoint(&segments)
    }

    async fn remember(&self, entry: &Entry) {
        let mut paths = self.paths.lock().await;
        if paths.len() >= MAX_PATH_HINTS && !paths.contains_key(&entry.id) {
            paths.clear();
        }
        paths.insert(
            entry.id.clone(),
            PathHint {
                path: entry.path.clone(),
                collection: entry.collection,
            },
        );
    }

    async fn stat(&self, path: &[String], collection: bool) -> Result<Entry, ProviderError> {
        let mut entries = self
            .propfind(&self.file_url(path, collection)?, false)
            .await?;
        match entries.pop() {
            Some(entry) if entries.is_empty() && entry.path == path => Ok(entry),
            _ => Err(ProviderError::Protocol(
                "Nextcloud stat does not match its path",
            )),
        }
    }

    /// Verify the signed-in user's home independently of directory size.
    /// A depth-zero stat also checks the exact origin, home href and row count.
    pub async fn check_home(
        &self,
        scope: &Scope,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        self.check_scope(scope)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let root = self.stat(&[], true).await?;
                if !root.collection || root.owner_id.as_deref() != Some(&self.user_id) {
                    return Err(ProviderError::Permission);
                }
                Ok(())
            } => result,
        }
    }

    async fn resolve(&self, id: &str) -> Result<Entry, ProviderError> {
        if !valid_id(id) {
            return Err(ProviderError::Protocol("invalid Nextcloud file ID"));
        }
        let hint = self.paths.lock().await.get(id).cloned();
        if let Some(hint) = hint {
            // The path is only a hint. A MOVE or path reuse can outlive it.
            match self.stat(&hint.path, hint.collection).await {
                Ok(entry) if entry.id == id => return Ok(entry),
                Ok(_) | Err(ProviderError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        let located = self.search(id).await?;
        let current = self.stat(&located.path, located.collection).await?;
        if current.id != id || current.collection != located.collection {
            return Err(ProviderError::VersionChanged);
        }
        self.remember(&current).await;
        Ok(current)
    }

    async fn list(&self, id: &str) -> Result<Vec<Node>, ProviderError> {
        let parent = if id == ROOT_ID {
            None
        } else {
            Some(self.resolve(id).await?)
        };
        if parent.as_ref().is_some_and(|entry| !entry.collection) {
            return Err(ProviderError::NotFound);
        }
        let path = parent
            .as_ref()
            .map_or(&[] as &[String], |node| node.path.as_slice());
        let entries = self.propfind(&self.file_url(path, true)?, true).await?;
        let mut saw_parent = false;
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut files = Vec::new();
        for entry in entries {
            if entry.path == path {
                if saw_parent
                    || !entry.collection
                    || parent.as_ref().is_some_and(|parent| parent.id != entry.id)
                    || !ids.insert(entry.id)
                {
                    return Err(ProviderError::VersionChanged);
                }
                saw_parent = true;
                continue;
            }
            let Some((name, actual_parent)) = entry.path.split_last() else {
                return Err(ProviderError::Protocol(
                    "Nextcloud directory entry has no name",
                ));
            };
            if actual_parent != path || !ids.insert(entry.id.clone()) || !names.insert(name.clone())
            {
                return Err(ProviderError::Protocol(
                    "unexpected Nextcloud directory entry",
                ));
            }
            files.push(entry);
        }
        if !saw_parent {
            return Err(ProviderError::Protocol(
                "Nextcloud listing lacks its parent",
            ));
        }
        let mut nodes = Vec::with_capacity(files.len());
        for entry in files {
            self.remember(&entry).await;
            nodes.push(entry.into_node(id.into())?);
        }
        Ok(nodes)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit())
}

fn root_node() -> Node {
    Node {
        id: ROOT_ID.into(),
        parent_id: None,
        name: "Nextcloud".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: None,
        content_version: None,
        target: None,
        package: false,
    }
}

#[async_trait]
impl MetadataProvider for NextcloudProvider {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn watch_changes(
        &self,
        scope: &Scope,
        hints: ChangeHintSender,
        cancel: &CancellationToken,
    ) -> Result<WatchEnd, ProviderError> {
        self.check_scope(scope)?;
        let mut baseline = None;
        loop {
            let home = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                result = async {
                    let _permit = self.budget.acquire(Priority::Background, cancel).await?;
                    self.stat(&[], true).await
                } => result?,
            };
            if !home.collection {
                return Err(ProviderError::Protocol(
                    "Nextcloud home is not a collection",
                ));
            }
            if let Some(tag) = home.etag {
                match &baseline {
                    None => hints.connected(),
                    Some(previous) if previous != &tag => hints.changed(),
                    _ => {}
                }
                baseline = Some(tag);
            }
            tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                _ = tokio::time::sleep(self.watch_interval) => {}
            }
        }
    }

    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage, ProviderError> {
        self.check_scope(scope)?;
        if cursor.is_some_and(|cursor| cursor.0 != READY) {
            return Err(ProviderError::CursorExpired);
        }
        // The feed publishes the mount root and checks credentials. Directory
        // snapshots come from direct lookups and the service's active-folder refresh.
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Background, cancel).await?;
                if !self.stat(&[], true).await?.collection {
                    return Err(ProviderError::Protocol("Nextcloud home is not a collection"));
                }
                Ok(ChangePage {
                    changes: if cursor.is_none() { vec![Change::Upsert(root_node())] } else { Vec::new() },
                    checkpoint: Checkpoint::Complete(Cursor(READY.into())),
                })
            } => result,
        }
    }
}

#[async_trait]
impl ReadProvider for NextcloudProvider {
    fn unknown_directories_require_fetch(&self) -> bool {
        true
    }

    async fn node(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        self.check_scope(scope)?;
        if id == ROOT_ID {
            return if cancel.is_cancelled() {
                Err(ProviderError::Cancelled)
            } else {
                Ok(root_node())
            };
        }
        Ok(self.access_metadata(scope, id, "", cancel).await?.0)
    }

    async fn access_metadata(
        &self,
        scope: &Scope,
        id: &str,
        _tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<(Node, ItemAccessState), ProviderError> {
        self.check_scope(scope)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let entry = if id == ROOT_ID {
                    self.stat(&[], true).await?
                } else {
                    self.resolve(id).await?
                };
                let state = ItemAccessState {
                    list_without_item: false,
                    item_rights: entry.rights(),
                    checkout: CheckoutState::Unknown,
                    pending_content_update: false,
                };
                if id == ROOT_ID {
                    if !entry.collection {
                        return Err(ProviderError::Protocol("Nextcloud home is not a collection"));
                    }
                    return Ok((root_node(), state));
                }
                let (_, parent) = entry.path.split_last().ok_or(ProviderError::VersionChanged)?;
                let parent = if parent.is_empty() {
                    ROOT_ID.into()
                } else {
                    let row = self.stat(parent, true).await?;
                    if !row.collection || row.id == id { return Err(ProviderError::VersionChanged); }
                    let parent_id = row.id.clone();
                    self.remember(&row).await;
                    parent_id
                };
                Ok((entry.into_node(parent)?, state))
            } => result,
        }
    }

    async fn validate_write_target(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        self.validate_write_target_for(scope, node, WriteTargetOperation::EditContent, cancel)
            .await
    }

    async fn validate_write_target_for(
        &self,
        scope: &Scope,
        node: &Node,
        operation: WriteTargetOperation,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        self.check_scope(scope)?;
        // DAV cannot condition a collection mutation on the folder's ETag.
        if node.kind != NodeKind::File {
            return Err(ProviderError::Permission);
        }
        let result = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            result = tokio::time::timeout(Duration::from_millis(2500), async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                self.resolve(&node.id).await
            }) => result.unwrap_or(Err(ProviderError::Unavailable)),
        };
        match result {
            // Preserve offline writeback. No grant is cached or inferred.
            Err(ProviderError::Unavailable | ProviderError::Throttled(_)) => Ok(()),
            Err(error) => Err(error),
            Ok(entry) if entry.collection || entry.etag != node.etag => {
                Err(ProviderError::VersionChanged)
            }
            Ok(entry) => match operation {
                WriteTargetOperation::EditContent => entry.require('W'),
                WriteTargetOperation::Rename => entry.require('N'),
                WriteTargetOperation::Move => entry.require('V'),
                // Deleting a received share may unshare it or bypass Trash.
                WriteTargetOperation::Remove if entry.in_personal_home(false) => entry.require('D'),
                WriteTargetOperation::Remove => Err(ProviderError::Permission),
            },
        }
    }

    async fn item_web_url(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, ProviderError> {
        use cirrove_core::sharing::ShareError;
        // The inquiry only verifies the DAV identity and constructs a page.
        // Keep both browser actions on exactly the same route.
        match self.inquire_item_sharing(scope, id, cancel).await {
            Ok(inquiry) => Ok(inquiry.url),
            Err(ShareError::Provider(error)) => Err(error),
            Err(ShareError::ItemChanged) => Err(ProviderError::VersionChanged),
            Err(_) => Err(ProviderError::Permission),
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
        if cursor.is_some() {
            return Err(ProviderError::CursorExpired);
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                Ok(DirectoryPage { nodes: self.list(parent).await?, next: None })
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
                self.download_range(node, offset, length).await
            } => result,
        }
    }

    async fn item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        _tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::sharing::ProviderSharingInquiry, cirrove_core::sharing::ShareError>
    {
        self.inquire_item_sharing(scope, id, cancel).await
    }

    async fn prepare_share_link(
        &self,
        scope: &Scope,
        _tenant: &str,
        params: &cirrove_core::sharing::ShareLinkParams,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn cirrove_core::sharing::PreparedShareLink>, cirrove_core::sharing::ShareError>
    {
        self.prepare_item_share_link(scope, params, cancel).await
    }
}

#[cfg(test)]
mod sharing_tests;
#[cfg(test)]
mod tests;
