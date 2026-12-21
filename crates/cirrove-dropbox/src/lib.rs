//! Dropbox Files API adapter for the personal namespace.

mod feed;
mod mutation;
mod transport;
mod upload;

use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Cursor, DirectoryPage, Node, NodeKind, Priority, ProviderError,
    ReadProvider, RequestBudget, Scope, TokenSource,
};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};

pub const PROVIDER_ID: &str = "dropbox";
pub const ROOT_ID: &str = "dropbox-root";

const MAX_ID: usize = 256;
const MAX_PATH: usize = 8192;
const MAX_TOKEN: usize = 8192;
const MAX_PAGE: usize = 2000;
const PAGE_LIMIT: u16 = 200;

pub struct DropboxProvider {
    scope: Scope,
    tokens: Arc<dyn TokenSource>,
    client: Client,
    metadata: Url,
    content: Url,
    budget: RequestBudget,
    cooldown: Mutex<Option<Instant>>,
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
        )
    }

    fn build(
        account: String,
        collection: String,
        tokens: Arc<dyn TokenSource>,
        metadata: &str,
        content: &str,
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
            tokens,
            client,
            metadata: endpoint(metadata)?,
            content: endpoint(content)?,
            budget: RequestBudget::default(),
            cooldown: Mutex::new(None),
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
        self.rpc("get_metadata", &serde_json::json!({"path": path}))
            .await
    }

    async fn entry_with_parent(&self, entry: Entry) -> Result<Node, ProviderError> {
        let path = parent_path(entry.item().path_lower.as_deref())?;
        let parent = if path.is_empty() {
            ROOT_ID.to_owned()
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
        entry.node(&parent)?.ok_or(ProviderError::NotFound)
    }

    async fn list(&self, parent: &str, page: Option<&str>) -> Result<Listing, ProviderError> {
        let path = if parent == ROOT_ID {
            ""
        } else {
            valid_id(parent)?;
            parent
        };
        let result: Listing = if let Some(page) = page {
            valid_token(page)?;
            self.rpc("list_folder/continue", &serde_json::json!({"cursor": page}))
                .await?
        } else {
            self.rpc(
                "list_folder",
                &serde_json::json!({
                    "path": path,
                    "recursive": false,
                    "include_deleted": false,
                    "include_mounted_folders": false,
                    "include_non_downloadable_files": false,
                    "limit": PAGE_LIMIT,
                }),
            )
            .await?
        };
        if result.entries.len() > MAX_PAGE {
            return Err(ProviderError::Protocol("oversized Dropbox listing"));
        }
        if result.has_more {
            valid_token(&result.cursor)?;
            if page == Some(result.cursor.as_str()) {
                return Err(ProviderError::Protocol("repeated Dropbox listing cursor"));
            }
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
    fn into_page(self, parent: &str) -> Result<(Vec<Node>, Option<String>), ProviderError> {
        let mut ids = HashSet::with_capacity(self.entries.len());
        let mut nodes = Vec::with_capacity(self.entries.len());
        for entry in self.entries {
            if let Some(node) = entry.node(parent)? {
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
}

impl Entry {
    fn item(&self) -> &Item {
        match self {
            Self::File { item, .. } | Self::Folder { item } => item,
        }
    }

    fn node(self, parent: &str) -> Result<Option<Node>, ProviderError> {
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

fn root_node() -> Node {
    Node {
        id: ROOT_ID.into(),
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
    if value.is_empty() || value.len() > MAX_TOKEN {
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

#[derive(Serialize, Deserialize)]
struct DirectoryCursor {
    scope: Scope,
    parent: String,
    page: String,
}

#[async_trait]
impl ReadProvider for DropboxProvider {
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
        if id == ROOT_ID {
            return Ok(root_node());
        }
        valid_id(id)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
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
        if page
            .as_ref()
            .is_some_and(|page| page.scope != *scope || page.parent != parent)
        {
            return Err(ProviderError::Permission);
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let listing = self.list(parent, page.as_ref().map(|page| page.page.as_str())).await?;
                let (nodes, next_page) = listing.into_page(parent)?;
                let next = next_page.map(|page| {
                    serde_json::to_string(&DirectoryCursor {
                        scope: scope.clone(), parent: parent.into(), page,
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
                self.download_range(node, offset, length).await
            } => result,
        }
    }
}

#[cfg(test)]
mod tests;
