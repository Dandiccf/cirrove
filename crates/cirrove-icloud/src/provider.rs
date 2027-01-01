//! Read-only adapter. A folder is one staged metadata page; the parent stack is
//! a bounded continuation, never a path-derived item identity.

use crate::{
    DriveEntry, ICloudReadSession, IncompleteFolder, MAX_RANGE, ROOT_ID, SealedSessionVault,
    SessionRejected, StaleRead,
};
use async_trait::async_trait;
use cirrove_auth::{CredentialVault, DesktopVault};
use cirrove_core::{
    CancellationToken, Change, ChangePage, Checkpoint, Cursor, DirectoryPage, FeedMode,
    MetadataProvider, Node, NodeKind, ProviderError, ReadProvider, Scope,
};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Semaphore};

#[cfg(test)]
mod cold_tests;
#[cfg(test)]
mod container_tests;
#[cfg(test)]
mod folder_node_tests;
mod folders;
mod ordinary;
mod packages;
#[cfg(test)]
mod session_health_tests;
#[cfg(test)]
mod session_writeback_tests;
mod write_target;

const PROVIDER_ID: &str = "icloud";
const COLLECTION: &str = "drive";
const MAX_CURSOR: usize = 128 * 1024;
const MAX_DEPTH: usize = 128;

/// Native iCloud Drive preview adapter. Its exact-range guard is implemented, but
/// Apple's ETag revision behavior needs broader validation. The service can
/// construct it for a saved read-only account; window connection and
/// re-sign-in each passed one isolated live run.
pub struct ICloudDrive {
    scope: Scope,
    session: Mutex<SessionState>,
    index_mode: IndexMode,
    keyring_backed: bool,
    writeback: Option<Arc<crate::sealed_session::OwnedSealedSession>>,
    writeback_gate: Mutex<()>,
    reads: Arc<Semaphore>,
    packages: Option<packages::Packages>,
    write_targets: std::sync::Mutex<write_target::Cache>,
    empty_reads: std::sync::Mutex<VecDeque<(String, String)>>,
    root_poll: std::sync::Mutex<RootPollState>,
}

#[derive(Default)]
struct RootPollState {
    previous: Option<RootPollSnapshot>,
    changed: Vec<String>,
}

struct RootPollSnapshot {
    root_etag: String,
    root_fingerprint: String,
    child_folders: BTreeMap<String, String>,
}

enum SessionState {
    Ready(Box<ICloudReadSession>),
    Keyring {
        apple_id: String,
        credential_id: String,
        vault: Arc<dyn CredentialVault>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexMode {
    FullSnapshot,
    OnDemand,
}

impl ICloudDrive {
    /// Restore only a Cirrove-owned keyring value. The caller owns vault access
    /// and must never log or serialize the supplied secret outside that vault.
    pub fn from_session_snapshot(
        scope: Scope,
        apple_id: &str,
        snapshot: &SecretString,
    ) -> Result<Self, ProviderError> {
        Self::new(scope, apple_id, snapshot, IndexMode::FullSnapshot)
    }

    /// Seed the root immediately and fetch complete folders only when opened.
    /// This bounds initial work for large accounts while the full snapshot
    /// protocol remains available to the offline metadata probe.
    pub fn on_demand_from_session_snapshot(
        scope: Scope,
        apple_id: &str,
        snapshot: &SecretString,
    ) -> Result<Self, ProviderError> {
        Self::new(scope, apple_id, snapshot, IndexMode::OnDemand)
    }

    /// An authenticated foreground probe can mount without persisting Apple
    /// session material. The session disappears when that process exits.
    pub fn on_demand_from_live_session(
        scope: Scope,
        session: ICloudReadSession,
    ) -> Result<Self, ProviderError> {
        if scope.provider != PROVIDER_ID
            || scope.collection != COLLECTION
            || scope.account.is_empty()
        {
            return Err(ProviderError::Permission);
        }
        Ok(Self {
            scope,
            session: Mutex::new(SessionState::Ready(Box::new(session))),
            index_mode: IndexMode::OnDemand,
            keyring_backed: false,
            writeback: None,
            writeback_gate: Mutex::new(()),
            reads: Arc::new(Semaphore::new(4)),
            packages: None,
            write_targets: std::sync::Mutex::new(write_target::Cache::default()),
            empty_reads: std::sync::Mutex::new(VecDeque::new()),
            root_poll: std::sync::Mutex::new(RootPollState::default()),
        })
    }

    /// Defer the Secret Service request until a directory or file is opened.
    /// Constructing a provider remains synchronous for the service manager;
    /// neither secrets nor network requests enter its settings lock.
    pub fn on_demand_from_keyring(
        scope: Scope,
        apple_id: String,
        credential_id: String,
    ) -> Result<Self, ProviderError> {
        Self::on_demand_from_vault(scope, apple_id, credential_id, Arc::new(DesktopVault))
    }

    /// Use the account's private sealed session, with its short desktop key.
    pub fn on_demand_from_sealed_session(
        scope: Scope,
        apple_id: String,
        credential_id: String,
        state: &Path,
    ) -> Result<Self, ProviderError> {
        let vault = SealedSessionVault::new(state, &scope.account)
            .map_err(|_| ProviderError::Permission)?;
        Self::on_demand_from_vault(scope, apple_id, credential_id, Arc::new(vault))
    }

    /// The caller must retain the exclusive account lifetime lock. Only this
    /// explicitly owned route persists changed cookies after successful polls;
    /// ordinary SDK and recovery constructors remain memory-only.
    pub fn on_demand_from_owned_sealed_session(
        scope: Scope,
        apple_id: String,
        credential_id: String,
        state: &Path,
        owner: Arc<std::fs::File>,
    ) -> Result<Self, ProviderError> {
        let vault = SealedSessionVault::new(state, &scope.account)
            .map_err(|_| ProviderError::Permission)?;
        let owned = Arc::new(crate::sealed_session::OwnedSealedSession::new(
            vault,
            credential_id.clone(),
            owner,
            Arc::new(DesktopVault),
        ));
        let mut provider =
            Self::on_demand_from_vault(scope, apple_id, credential_id, owned.clone())?;
        provider.writeback = Some(owned);
        Ok(provider)
    }

    async fn persist_poll_cookies(&self, cancel: &CancellationToken) -> Result<(), ProviderError> {
        let Some(vault) = &self.writeback else {
            return Ok(());
        };
        // Serialize capture and commit, not just writes: an older concurrent
        // poll must not commit a stale snapshot after a newer poll.
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _serial = self.writeback_gate.lock().await;
                let (snapshot, revision) = {
                    let mut state = self.session.lock().await;
                    Self::active_session(&mut state).await?
                        .snapshot_with_cookie_revision().map_err(|_| ProviderError::Unavailable)?
                };
                vault.store(snapshot, revision).await.map_err(|_| ProviderError::Unavailable)
            } => result,
        }
    }

    fn on_demand_from_vault(
        scope: Scope,
        apple_id: String,
        credential_id: String,
        vault: Arc<dyn CredentialVault>,
    ) -> Result<Self, ProviderError> {
        if scope.provider != PROVIDER_ID
            || scope.collection != COLLECTION
            || scope.account.is_empty()
            || apple_id.trim().is_empty()
            || uuid::Uuid::parse_str(&credential_id).is_err()
        {
            return Err(ProviderError::Permission);
        }
        Ok(Self {
            scope,
            session: Mutex::new(SessionState::Keyring {
                apple_id,
                credential_id,
                vault,
            }),
            index_mode: IndexMode::OnDemand,
            keyring_backed: true,
            writeback: None,
            writeback_gate: Mutex::new(()),
            reads: Arc::new(Semaphore::new(4)),
            packages: None,
            write_targets: std::sync::Mutex::new(write_target::Cache::default()),
            empty_reads: std::sync::Mutex::new(VecDeque::new()),
            root_poll: std::sync::Mutex::new(RootPollState::default()),
        })
    }

    fn new(
        scope: Scope,
        apple_id: &str,
        snapshot: &SecretString,
        index_mode: IndexMode,
    ) -> Result<Self, ProviderError> {
        if scope.provider != PROVIDER_ID
            || scope.collection != COLLECTION
            || scope.account.is_empty()
        {
            return Err(ProviderError::Permission);
        }
        let session = ICloudReadSession::from_session_snapshot(snapshot, apple_id)
            .map_err(|_| ProviderError::Authentication)?;
        Ok(Self {
            scope,
            session: Mutex::new(SessionState::Ready(Box::new(session))),
            index_mode,
            keyring_backed: false,
            writeback: None,
            writeback_gate: Mutex::new(()),
            reads: Arc::new(Semaphore::new(4)),
            packages: None,
            write_targets: std::sync::Mutex::new(write_target::Cache::default()),
            empty_reads: std::sync::Mutex::new(VecDeque::new()),
            root_poll: std::sync::Mutex::new(RootPollState::default()),
        })
    }

    async fn active_session(
        state: &mut SessionState,
    ) -> Result<&mut ICloudReadSession, ProviderError> {
        if let SessionState::Keyring {
            apple_id,
            credential_id,
            vault,
        } = state
        {
            let saved = vault
                .load(credential_id)
                .await
                .map_err(|_| ProviderError::Authentication)?
                .ok_or(ProviderError::Authentication)?;
            let restored = ICloudReadSession::from_session_snapshot(&saved, apple_id)
                .map_err(|_| ProviderError::Authentication)?;
            *state = SessionState::Ready(Box::new(restored));
        }
        match state {
            SessionState::Ready(session) => Ok(session),
            SessionState::Keyring { .. } => Err(ProviderError::Authentication),
        }
    }

    fn check_scope(&self, scope: &Scope) -> Result<(), ProviderError> {
        if *scope == self.scope {
            Ok(())
        } else {
            Err(ProviderError::Permission)
        }
    }

    async fn folder_metadata(
        &self,
        folder: &str,
        cancel: &CancellationToken,
    ) -> Result<DriveEntry, ProviderError> {
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.reads.acquire().await.map_err(|_| ProviderError::Unavailable)?;
                let mut session = {
                    let mut state = self.session.lock().await;
                    Self::active_session(&mut state).await?.read_only_fork()
                };
                session.folder_metadata(folder).await.map_err(|error| map_read_error(&error))
            } => result,
        }
    }

    async fn list_folder(
        &self,
        folder: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<DriveEntry>, ProviderError> {
        Ok(self.folder_metadata(folder, cancel).await?.items)
    }

    fn record_root_poll(&self, envelope: &DriveEntry) -> Result<(), ProviderError> {
        const MAX_POLLED_CHANGED_DIRS: usize = 256;
        let root_fingerprint = fingerprint(&envelope.items)?;
        let child_folders: BTreeMap<String, String> = envelope
            .items
            .iter()
            .filter(|entry| entry.is_folder() && !entry.drivewsid.is_empty())
            .map(|entry| (entry.drivewsid.clone(), entry.etag.clone()))
            .collect();
        let mut guard = self
            .root_poll
            .lock()
            .map_err(|_| ProviderError::Unavailable)?;
        let poll = &mut *guard;
        let push_changed = |changed: &mut Vec<String>, id: String| {
            if !changed.iter().any(|existing| existing == &id) {
                if changed.len() >= MAX_POLLED_CHANGED_DIRS {
                    changed.remove(0);
                }
                changed.push(id);
            }
        };
        if let Some(previous) = &poll.previous {
            if previous.root_etag != envelope.etag || previous.root_fingerprint != root_fingerprint
            {
                push_changed(&mut poll.changed, ROOT_ID.to_string());
            }
            for (child_id, current_etag) in &child_folders {
                if let Some(previous_etag) = previous.child_folders.get(child_id)
                    && previous_etag != current_etag
                {
                    push_changed(&mut poll.changed, child_id.clone());
                }
            }
        }
        poll.previous = Some(RootPollSnapshot {
            root_etag: envelope.etag.clone(),
            root_fingerprint,
            child_folders,
        });
        Ok(())
    }

    async fn active_file_entry(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<(String, Vec<DriveEntry>, DriveEntry), ProviderError> {
        // Generated representations need their own projection context. Never
        // send them through the ordinary FILE lookup.
        if crate::split_file_id(id).is_err() {
            return Err(ProviderError::Unavailable);
        }
        let direct = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.reads.acquire().await.map_err(|_| ProviderError::Unavailable)?;
                let mut session = {
                    let mut state = self.session.lock().await;
                    Self::active_session(&mut state).await?.read_only_fork()
                };
                session.item_details(id).await.map_err(|e| map_read_error(&e))
            } => result?,
        };
        // A direct lookup can return recoverable Trash entries. They must not
        // reappear in the active namespace through a cold metadata observation.
        if direct
            .get("restorePath")
            .is_some_and(|value| !value.is_null())
        {
            return Err(ProviderError::NotFound);
        }
        if direct
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .is_none()
        {
            return Err(ProviderError::Protocol("iCloud file has no explicit size"));
        }
        let item: DriveEntry = serde_json::from_value(direct)
            .map_err(|_| ProviderError::Protocol("invalid iCloud file metadata"))?;
        let parent = &item.parent_id;
        if item.kind != "FILE" || item.etag.is_empty() {
            return Err(ProviderError::Protocol("invalid iCloud file revision"));
        }
        if parent == crate::write_transport::TRASH_ROOT || parent == "TRASH_ROOT" {
            return Err(ProviderError::NotFound);
        }
        // Require an actual provider folder identity, not a path or a guessed
        // namespace for an unqualified parent ID.
        let parts: Vec<_> = parent.split("::").collect();
        if !matches!(parts.as_slice(), ["FOLDER", zone, key] if !zone.is_empty() && !key.is_empty())
        {
            return Err(ProviderError::Unavailable);
        }
        let entries = self.list_folder(parent, cancel).await?;
        let matches: Vec<_> = entries
            .iter()
            .filter(|entry| entry.drivewsid == id)
            .collect();
        let [listed] = matches.as_slice() else {
            return Err(ProviderError::VersionChanged);
        };
        if listed.kind != item.kind
            || listed.etag != item.etag
            || listed.size != item.size
            || listed.display_name() != item.display_name()
            || (!listed.parent_id.is_empty() && listed.parent_id != *parent)
        {
            return Err(ProviderError::VersionChanged);
        }
        let listed = (*listed).clone();
        Ok((parent.clone(), entries, listed))
    }
}

fn map_read_error(error: &anyhow::Error) -> ProviderError {
    if error.downcast_ref::<SessionRejected>().is_some() {
        ProviderError::Authentication
    } else if let Some(crate::DriveThrottled(delay)) = error.downcast_ref::<crate::DriveThrottled>()
    {
        ProviderError::Throttled(*delay)
    } else if error
        .downcast_ref::<crate::PackageRepresentationRefused>()
        .is_some()
    {
        ProviderError::Permission
    } else if error.is::<crate::InactiveFolder>() || error.is::<crate::MissingItem>() {
        ProviderError::NotFound
    } else if error.downcast_ref::<IncompleteFolder>().is_some() {
        ProviderError::Protocol("incomplete iCloud folder listing")
    } else if error.downcast_ref::<StaleRead>().is_some() {
        ProviderError::VersionChanged
    } else {
        ProviderError::Unavailable
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Frame {
    folder: String,
    next_folder: usize,
    fingerprint: String,
}

#[derive(Serialize, Deserialize)]
struct Walk {
    scope: Scope,
    frames: Vec<Frame>,
}

impl Walk {
    fn new(scope: &Scope, items: &[DriveEntry]) -> Result<Self, ProviderError> {
        Ok(Self {
            scope: scope.clone(),
            frames: vec![Frame {
                folder: ROOT_ID.into(),
                next_folder: 0,
                fingerprint: fingerprint(items)?,
            }],
        })
    }

    fn decode(cursor: &Cursor, scope: &Scope) -> Result<Self, ProviderError> {
        if cursor.0.len() > MAX_CURSOR {
            return Err(ProviderError::Protocol("iCloud continuation exceeds limit"));
        }
        let walk: Self = serde_json::from_str(&cursor.0)
            .map_err(|_| ProviderError::Protocol("invalid iCloud continuation"))?;
        if walk.scope != *scope
            || walk.frames.is_empty()
            || walk.frames.len() > MAX_DEPTH
            || walk.frames[0].folder != ROOT_ID
        {
            return Err(ProviderError::Protocol("invalid iCloud continuation scope"));
        }
        let mut seen = HashSet::new();
        for frame in &walk.frames {
            if !frame.folder.starts_with("FOLDER::")
                || frame.folder.len() > 512
                || frame.fingerprint.len() != 64
                || !seen.insert(&frame.folder)
            {
                return Err(ProviderError::Protocol("invalid iCloud continuation frame"));
            }
        }
        Ok(walk)
    }

    fn encode(&self) -> Result<Cursor, ProviderError> {
        let value = serde_json::to_string(self)
            .map_err(|_| ProviderError::Protocol("iCloud continuation encoding"))?;
        if value.len() > MAX_CURSOR {
            return Err(ProviderError::Protocol("iCloud continuation exceeds limit"));
        }
        Ok(Cursor(value))
    }

    fn next_folder(&mut self, items: &[DriveEntry]) -> Result<Option<String>, ProviderError> {
        let frame = self
            .frames
            .last_mut()
            .ok_or(ProviderError::Protocol("empty iCloud continuation"))?;
        if fingerprint(items)? != frame.fingerprint {
            return Err(ProviderError::CursorExpired);
        }
        let mut folders: Vec<_> = items.iter().filter(|item| item.is_folder()).collect();
        folders.sort_unstable_by(|left, right| left.drivewsid.cmp(&right.drivewsid));
        if frame.next_folder > folders.len() {
            return Err(ProviderError::Protocol("invalid iCloud folder position"));
        }
        let next = folders
            .get(frame.next_folder)
            .map(|item| item.drivewsid.clone());
        if next.is_some() {
            frame.next_folder += 1;
        }
        Ok(next)
    }

    fn descend(&mut self, folder: String, items: &[DriveEntry]) -> Result<(), ProviderError> {
        if self.frames.len() >= MAX_DEPTH || self.frames.iter().any(|frame| frame.folder == folder)
        {
            return Err(ProviderError::Protocol(
                "iCloud folder ancestry is cyclic or too deep",
            ));
        }
        self.frames.push(Frame {
            folder,
            next_folder: 0,
            fingerprint: fingerprint(items)?,
        });
        Ok(())
    }
}

fn fingerprint(items: &[DriveEntry]) -> Result<String, ProviderError> {
    let mut ordered: Vec<_> = items.iter().collect();
    ordered.sort_unstable_by(|left, right| left.drivewsid.cmp(&right.drivewsid));
    let value = serde_json::to_vec(&ordered)
        .map_err(|_| ProviderError::Protocol("iCloud listing fingerprint"))?;
    Ok(hex::encode(Sha256::digest(value)))
}

fn directory_nodes(parent: &str, items: Vec<DriveEntry>) -> Result<Vec<Node>, ProviderError> {
    let mut nodes = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for item in items {
        if !seen.insert(item.drivewsid.clone()) || item.drivewsid == ROOT_ID {
            return Err(ProviderError::Protocol("duplicate iCloud item identity"));
        }
        let kind = match item.kind.as_str() {
            "FOLDER" | "APP_CONTAINER" | "APP_LIBRARY" => NodeKind::Folder,
            "FILE" => NodeKind::File,
            _ => return Err(ProviderError::Protocol("unsupported iCloud item kind")),
        };
        let name = item.display_name();
        if name.is_empty() || name.contains('/') {
            return Err(ProviderError::Protocol("invalid iCloud item name"));
        }
        // App-owned containers remain browsable, but their contents are not
        // ordinary writable folders. Preserve this provider evidence so the
        // shared filesystem and router ancestry guards protect every descendant.
        let package = matches!(item.kind.as_str(), "APP_CONTAINER" | "APP_LIBRARY");
        nodes.push(Node {
            id: item.drivewsid,
            parent_id: Some(parent.into()),
            name,
            kind,
            size: item.size,
            modified_unix: 0,
            etag: (!item.etag.is_empty()).then_some(item.etag),
            content_version: None,
            target: None,
            package,
        });
    }
    Ok(nodes)
}

fn nodes(parent: &str, items: Vec<DriveEntry>) -> Result<Vec<Change>, ProviderError> {
    Ok(directory_nodes(parent, items)?
        .into_iter()
        .map(Change::Upsert)
        .collect())
}

fn root_node() -> Node {
    Node {
        id: ROOT_ID.into(),
        parent_id: None,
        name: "iCloud Drive".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: None,
        content_version: None,
        target: None,
        package: false,
    }
}

fn root() -> Change {
    Change::Upsert(root_node())
}

fn on_demand_page(cursor: Option<&Cursor>) -> Result<ChangePage, ProviderError> {
    const READY: &str = "on-demand-root-ready";
    let changes = match cursor {
        None => vec![root()],
        Some(value) if value.0 == READY => Vec::new(),
        Some(_) => return Err(ProviderError::CursorExpired),
    };
    Ok(ChangePage {
        changes,
        checkpoint: Checkpoint::Complete(Cursor(READY.into())),
    })
}

#[async_trait]
impl MetadataProvider for ICloudDrive {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn feed_mode(&self) -> FeedMode {
        match self.index_mode {
            IndexMode::FullSnapshot => FeedMode::FullSnapshot,
            IndexMode::OnDemand => FeedMode::Incremental,
        }
    }

    fn drain_polled_changed_directories(&self, scope: &Scope) -> Vec<String> {
        if self.check_scope(scope).is_err() {
            return Vec::new();
        }
        let Ok(mut poll) = self.root_poll.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut poll.changed)
    }

    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage, ProviderError> {
        self.check_scope(scope)?;
        if self.index_mode == IndexMode::OnDemand {
            if self.keyring_backed {
                // The scheduled feed poll also observes saved-session health.
                // A once-only check would keep reporting Ready after Apple
                // rejects a session that was valid when this mount started.
                // Keep the existing listing timeout/cancellation and leave
                // cached directory publication and pending edits untouched.
                let root_envelope = self.folder_metadata(ROOT_ID, cancel).await?;
                self.persist_poll_cookies(cancel).await?;
                self.record_root_poll(&root_envelope)?;
            }
            return on_demand_page(cursor);
        }
        if let Some(cursor) = cursor {
            let mut walk = Walk::decode(cursor, scope)?;
            let parent = walk
                .frames
                .last()
                .ok_or(ProviderError::Protocol("empty iCloud continuation"))?
                .folder
                .clone();
            let entries = self.list_folder(&parent, cancel).await?;
            if let Some(folder) = walk.next_folder(&entries)? {
                let children = self.list_folder(&folder, cancel).await?;
                walk.descend(folder.clone(), &children)?;
                let changes = nodes(&folder, children)?;
                return Ok(ChangePage {
                    changes,
                    checkpoint: Checkpoint::Continue(walk.encode()?),
                });
            }
            walk.frames.pop();
            let checkpoint = if walk.frames.is_empty() {
                Checkpoint::Complete(Cursor("snapshot-complete".into()))
            } else {
                Checkpoint::Continue(walk.encode()?)
            };
            return Ok(ChangePage {
                changes: Vec::new(),
                checkpoint,
            });
        }
        let entries = self.list_folder(ROOT_ID, cancel).await?;
        let walk = Walk::new(scope, &entries)?;
        let mut changes = vec![root()];
        changes.extend(nodes(ROOT_ID, entries)?);
        Ok(ChangePage {
            changes,
            checkpoint: Checkpoint::Continue(walk.encode()?),
        })
    }
}

#[async_trait]
impl ReadProvider for ICloudDrive {
    // Ordinary CloudDocs folders relocate through the durable write router.
    // App containers, libraries and documents projected as packages stay
    // refused by the package guards of the mount, router and adapters.
    fn supports_same_parent_folder_rename(&self) -> bool {
        true
    }
    fn supports_cross_parent_folder_move(&self) -> bool {
        true
    }
    async fn resolve_native_archive(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<Option<cirrove_core::reads::NativeArchiveBinding>, ProviderError> {
        self.resolve_selected_native_archive(scope, node, cancel)
            .await
    }
    async fn validate_empty_read(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        const MAX_EMPTY_READ_CACHE: usize = 256;
        self.check_scope(scope)?;
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if node.package || node.target.is_some() {
            return Err(ProviderError::Permission);
        }
        if node.kind != NodeKind::File || packages::artifact(node) || node.size != 0 {
            return Ok(());
        }
        if crate::split_file_id(&node.id).is_err() {
            return Err(ProviderError::Protocol("invalid iCloud file request"));
        }
        let parent = node
            .parent_id
            .as_deref()
            .filter(|id| id.starts_with("FOLDER::"))
            .ok_or(ProviderError::Protocol("iCloud file has no known parent"))?;
        let etag = node
            .etag
            .as_deref()
            .filter(|etag| !etag.is_empty())
            .ok_or(ProviderError::Protocol("iCloud file has no revision"))?;
        if self
            .empty_reads
            .lock()
            .map_err(|_| ProviderError::Unavailable)?
            .iter()
            .any(|(id, cached_etag)| id == &node.id && cached_etag == etag)
        {
            return Ok(());
        }
        if let Some(packages) = &self.packages {
            let cache = packages.classifications.lock().await;
            if let Some((_, _, _, is_package)) = cache.iter().find(|(id, cached_etag, size, _)| {
                id == &node.id && cached_etag == etag && *size == 0
            }) {
                if *is_package {
                    return Err(ProviderError::Permission);
                }
                let mut empty_cache = self
                    .empty_reads
                    .lock()
                    .map_err(|_| ProviderError::Unavailable)?;
                empty_cache.retain(|(id, _)| id != &node.id);
                if empty_cache.len() >= MAX_EMPTY_READ_CACHE {
                    empty_cache.pop_front();
                }
                empty_cache.push_back((node.id.clone(), etag.to_owned()));
                return Ok(());
            }
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.reads.acquire().await.map_err(|_| ProviderError::Unavailable)?;
                if self
                    .empty_reads
                    .lock()
                    .map_err(|_| ProviderError::Unavailable)?
                    .iter()
                    .any(|(id, cached_etag)| id == &node.id && cached_etag == etag)
                {
                    return Ok(());
                }
                let mut session = {
                    let mut state = self.session.lock().await;
                    Self::active_session(&mut state).await?.read_only_fork()
                };
                let before = session
                    .item_for_read(&node.id, Some(parent))
                    .await
                    .map_err(|e| map_read_error(&e))?;
                crate::check_expected_revision(&before, Some((etag, 0)))
                    .map_err(|e| map_read_error(&e))?;
                let _ = session
                    .ordinary_download_url(&node.id)
                    .await
                    .map_err(|e| map_read_error(&e))?;
                let after = session
                    .item_for_read(&node.id, Some(parent))
                    .await
                    .map_err(|e| map_read_error(&e))?;
                crate::check_expected_revision(&after, Some((etag, 0)))
                    .map_err(|e| map_read_error(&e))?;
                let mut cache = self
                    .empty_reads
                    .lock()
                    .map_err(|_| ProviderError::Unavailable)?;
                cache.retain(|(id, _)| id != &node.id);
                if cache.len() >= MAX_EMPTY_READ_CACHE {
                    cache.pop_front();
                }
                cache.push_back((node.id.clone(), etag.to_owned()));
                Ok(())
            } => result,
        }
    }
    async fn validate_write_target(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        self.validate_ordinary_write_target(scope, node, cancel)
            .await
    }

    fn content_read_timeout(&self, _node: &Node) -> Duration {
        // Ordinary content requests have a bounded 300 s transfer budget.
        // Revision checks and session setup share this complete operation's
        // 360 s cap, which the service also enforces with cancellation.
        Duration::from_secs(360)
    }
    fn unknown_directories_require_fetch(&self) -> bool {
        self.index_mode == IndexMode::OnDemand
    }

    fn retry_package_source_on_version_change(&self, parent: &Node) -> bool {
        self.packages.is_some() && packages::package(parent)
    }

    fn directory_fetch_timeout(&self, parent: Option<&Node>) -> Duration {
        if parent.is_some_and(packages::package) {
            return Duration::from_secs(360);
        }
        // A live folder listing has already needed more than the shared 60 s
        // default. The transport itself caps each request at 90 s.
        Duration::from_secs(100)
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
        if id != ROOT_ID {
            // Generated archive children and app containers are local projections.
            if id.starts_with("FOLDER::com.apple.CloudDocs::") {
                self.plain_folder_node(id, cancel).await?;
            } else if id.starts_with("FILE::com.apple.CloudDocs::") {
                let (parent, _, listed) = self.active_file_entry(id, cancel).await?;
                let _ = directory_nodes(&parent, vec![listed])?;
            } else {
                return Err(ProviderError::NotFound);
            }
        }
        Ok(Some(format!("{}/", crate::DRIVE_PAGE)))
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
        if id == ROOT_ID {
            return Ok(root_node());
        }
        if id.starts_with("FOLDER::") {
            return self.plain_folder_node(id, cancel).await;
        }
        let (parent, entries, listed) = self.active_file_entry(id, cancel).await?;
        self.single_document_node(&parent, &entries, listed, cancel)
            .await
    }

    async fn active_child_by_name(
        &self,
        scope: &Scope,
        parent: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<Node>, ProviderError> {
        self.check_scope(scope)?;
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if !parent.starts_with("FOLDER::com.apple.CloudDocs::")
            || parent == crate::write_transport::TRASH_ROOT
        {
            return Err(ProviderError::NotFound);
        }
        let entries = self.list_folder(parent, cancel).await?;
        let mut matches = entries.iter().filter(|entry| entry.display_name() == name);
        let Some(listed) = matches.next().cloned() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Ok(None);
        }
        if listed.is_folder() {
            let mut nodes = directory_nodes(parent, vec![listed])?;
            return Ok(nodes.pop());
        }
        Ok(Some(
            self.single_document_node(parent, &entries, listed, cancel)
                .await?,
        ))
    }

    async fn children(
        &self,
        scope: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.check_scope(scope)?;
        if cursor.is_some() || !parent.starts_with("FOLDER::") {
            return Err(ProviderError::Protocol("invalid iCloud directory request"));
        }
        let nodes = self
            .document_nodes(parent, self.list_folder(parent, cancel).await?, cancel)
            .await?;
        Ok(DirectoryPage { nodes, next: None })
    }

    async fn children_for_node(
        &self,
        scope: &Scope,
        parent: &Node,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.check_scope(scope)?;
        if packages::package(parent) {
            if cursor.is_some() {
                return Err(ProviderError::Permission);
            }
            self.package_children(parent, cancel).await
        } else {
            self.children(scope, &parent.id, cursor, cancel).await
        }
    }

    async fn open_read_session(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<Option<Arc<dyn cirrove_core::reads::ReadSession>>, ProviderError> {
        self.check_scope(scope)?;
        if packages::artifact(node) || packages::package(node) {
            return Ok(None);
        }
        // Upload receipts also carry the same ETag in the content namespace.
        // Distinct synthetic revisions (e.g. owned move fixture digests) retain
        // the existing exact-range path instead of making the file unreadable.
        if node
            .content_version
            .as_deref()
            .is_some_and(|version| Some(version) != node.etag.as_deref())
        {
            return Ok(None);
        }
        ordinary::validate_node(node)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let transport = {
                    let mut state = self.session.lock().await;
                    Self::active_session(&mut state).await?.read_only_fork()
                };
                let session = ordinary::OrdinarySession::new(scope, node, transport, self.reads.clone())?;
                Ok(Some(Arc::new(session) as Arc<dyn cirrove_core::reads::ReadSession>))
            } => result,
        }
    }

    async fn staged_content_session(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<Option<Arc<dyn cirrove_core::reads::ReadSession>>, ProviderError> {
        self.check_scope(scope)?;
        if packages::artifact(node) {
            self.artifact_session(node, cancel).await.map(Some)
        } else {
            Ok(None)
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
        if packages::artifact(node) {
            return self
                .artifact_session(node, cancel)
                .await?
                .read_range(offset, length, cancel)
                .await;
        }
        if node.kind != NodeKind::File || !node.id.starts_with("FILE::") {
            return Err(ProviderError::Protocol("invalid iCloud file request"));
        }
        let parent = node
            .parent_id
            .as_deref()
            .filter(|id| id.starts_with("FOLDER::"))
            .ok_or(ProviderError::Protocol("iCloud file has no known parent"))?;
        let etag = node
            .etag
            .as_deref()
            .filter(|etag| !etag.is_empty())
            .ok_or(ProviderError::Protocol("iCloud file has no revision"))?;
        if length == 0 {
            return Ok(Vec::new());
        }
        if length > MAX_RANGE {
            return Err(ProviderError::Protocol("iCloud range exceeds limit"));
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.reads.acquire().await.map_err(|_| ProviderError::Unavailable)?;
                let mut session = {
                    let mut state = self.session.lock().await;
                    Self::active_session(&mut state).await?.read_only_fork()
                };
                session.read_range_in_folder_for_revision(parent, &node.id, offset, length, Some((etag, node.size))).await.map_err(|error| {
                    if std::env::var_os("CIRROVE_ICLOUD_PROBE_DIAGNOSTICS").is_some() {
                        // Only the fixed stage label is emitted, never provider bodies or URLs.
                        let stage = match error.to_string().as_str() {
                            "iCloud read: initial parent lookup" => "initial parent lookup",
                            "iCloud read: initial revision check" => "initial revision check",
                            "iCloud read: download lookup" => "download lookup",
                            "iCloud read: content response" => "content response",
                            "iCloud read: final parent lookup" => "final parent lookup",
                            "iCloud read: final revision check" => "final revision check",
                            _ => "other",
                        };
                        eprintln!("iCloud mounted read failed at: {stage}");
                    }
                    map_read_error(&error)
                })
            } => result,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn browser_url_accepts_only_the_drive_landing_page() {
        for url in [
            "https://www.icloud.com/iclouddrive",
            "https://www.icloud.com/iclouddrive/",
        ] {
            assert!(crate::is_browser_url(url), "Drive page rejected");
            for suffix in ["?query", "#fragment", "/other", " ", "\n"] {
                assert!(!crate::is_browser_url(&format!("{url}{suffix}")));
            }
        }
        for url in [
            "http://www.icloud.com/iclouddrive",
            "https://user@www.icloud.com/iclouddrive",
            "https://www.icloud.com.evil.test/iclouddrive",
            "https://www.icloud.com/other/../iclouddrive",
        ] {
            assert!(!crate::is_browser_url(url));
        }
    }

    #[tokio::test]
    async fn browser_page_verifies_scope_and_active_remote_identity() {
        const ID: &str = "FOLDER::com.apple.CloudDocs::sub";
        let endpoint = folder_fixture(ID,
            r#"[{"drivewsid":"FOLDER::com.apple.CloudDocs::sub","zone":"com.apple.CloudDocs","parentId":"FOLDER::com.apple.CloudDocs::root","name":"Folder","type":"FOLDER","etag":"v1","numberOfItems":0,"items":[]}]"#
        ).await;
        let scope = Scope {
            account: "fixture".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(endpoint.parse().unwrap());
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        let cancel = CancellationToken::new();
        let mut foreign = scope.clone();
        foreign.account.push('x');
        assert!(
            matches!(
                drive.item_web_url(&foreign, ROOT_ID, &cancel).await,
                Err(ProviderError::Permission)
            ),
            "foreign scope was not refused"
        );
        for id in [ROOT_ID, ID] {
            let url = drive.item_web_url(&scope, id, &cancel).await.unwrap();
            assert!(url.as_deref() == Some("https://www.icloud.com/iclouddrive/"));
        }
        assert!(matches!(
            drive
                .item_web_url(&scope, crate::write_transport::TRASH_ROOT, &cancel)
                .await,
            Err(ProviderError::NotFound)
        ));
        cancel.cancel();
        assert!(matches!(
            drive.item_web_url(&scope, ROOT_ID, &cancel).await,
            Err(ProviderError::Cancelled)
        ));
    }

    #[tokio::test]
    async fn browser_page_refuses_missing_file() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(
            format!("http://{}/", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        );
        let server = tokio::spawn(async move {
            let (mut peer, _) = listener.accept().await.unwrap();
            let mut reader = tokio::io::BufReader::new(&mut peer);
            use tokio::io::AsyncBufReadExt;
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("POST /retrieveItemDetails "));
            peer.write_all(
                b"HTTP/1.1 404 Missing\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        });
        let scope = Scope {
            account: "fixture".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        let result = drive
            .item_web_url(
                &scope,
                "FILE::com.apple.CloudDocs::missing",
                &CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(result, Err(ProviderError::NotFound)),
            "missing file did not return NotFound"
        );
        server.await.unwrap();
    }

    #[test]
    fn icloud_advertises_ordinary_folder_rename_and_move() {
        let scope = Scope {
            account: uuid::Uuid::new_v4().to_string(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive =
            ICloudDrive::on_demand_from_live_session(scope, ICloudReadSession::new().unwrap())
                .unwrap();
        assert!(drive.supports_same_parent_folder_rename());
        assert!(drive.supports_cross_parent_folder_move());
    }

    #[test]
    fn icloud_package_revision_retry_is_explicit_and_keeps_existing_fetch_deadline() {
        let scope = Scope {
            account: uuid::Uuid::new_v4().to_string(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive =
            ICloudDrive::on_demand_from_live_session(scope, ICloudReadSession::new().unwrap())
                .unwrap();
        let package = Node {
            id: "FILE::com.apple.CloudDocs::owned".into(),
            parent_id: Some(ROOT_ID.into()),
            name: "Owned.pages".into(),
            kind: NodeKind::Folder,
            size: 12,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: None,
            target: None,
            package: true,
        };
        assert!(!drive.retry_package_source_on_version_change(&package));
        let state = tempfile::tempdir().unwrap();
        let drive = drive
            .with_package_artifacts(state.path(), 64 * 1024 * 1024)
            .unwrap();
        assert!(drive.retry_package_source_on_version_change(&package));
        assert!(!drive.refresh_cached_packages_on_first_open());
        assert_eq!(
            drive.directory_fetch_timeout(Some(&package)),
            Duration::from_secs(360)
        );
        let mut plain = package.clone();
        plain.package = false;
        assert!(!drive.retry_package_source_on_version_change(&plain));
        let mut folder = package.clone();
        folder.id = ROOT_ID.into();
        assert!(!drive.retry_package_source_on_version_change(&folder));
    }

    #[tokio::test]
    async fn independent_folder_requests_reach_apple_without_serial_network_waits() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut peers = Vec::new();
            for _ in 0..2 {
                let (mut peer, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let count = peer.read(&mut chunk).await.unwrap();
                    assert!(count > 0 && request.len() + count < 16 * 1024);
                    request.extend_from_slice(&chunk[..count]);
                    if request.windows(4).any(|part| part == b"\r\n\r\n") {
                        break;
                    }
                }
                peers.push(peer);
            }
            let body = format!(
                "[{{\"drivewsid\":\"{ROOT_ID}\",\"type\":\"FOLDER\",\"numberOfItems\":0,\"items\":[]}}]"
            );
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            for mut peer in peers {
                peer.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(url::Url::parse(&endpoint).unwrap());
        assert!(session.read_only_fork().session_snapshot().is_err());
        let scope = Scope {
            account: "synthetic-account".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        let cancel = CancellationToken::new();
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::try_join!(
                drive.children(&scope, ROOT_ID, None, &cancel),
                drive.children(&scope, ROOT_ID, None, &cancel)
            )
        })
        .await;
        assert!(
            matches!(result, Ok(Ok(_))),
            "folder requests were serialized"
        );
        server.await.unwrap();
    }

    async fn listing_fixture(body: &'static str) -> String {
        folder_fixture(ROOT_ID, body).await
    }

    async fn folder_fixture(id: &'static str, body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut chunk = [0_u8; 4096];
                let count = stream.read(&mut chunk).await.unwrap();
                assert!(count > 0 && request.len() + count <= 16 * 1024);
                request.extend_from_slice(&chunk[..count]);
                let Some(header_end) = request.windows(4).position(|part| part == b"\r\n\r\n")
                else {
                    continue;
                };
                let header_end = header_end + 4;
                let headers = std::str::from_utf8(&request[..header_end]).unwrap();
                assert!(headers.starts_with("POST /retrieveItemDetailsInFolders HTTP/1.1"));
                let content_length: usize = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|value| value.parse().ok())
                    })
                    .unwrap();
                if request.len() - header_end < content_length {
                    continue;
                }
                let payload: serde_json::Value =
                    serde_json::from_slice(&request[header_end..header_end + content_length])
                        .unwrap();
                assert_eq!(payload[0]["drivewsid"], id);
                assert_eq!(payload[0]["partialData"], false);
                assert_eq!(payload[0]["includeHierarchy"], false);
                break;
            }
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn complete_apple_folder_becomes_one_provider_directory_page() {
        let endpoint = listing_fixture(
            r#"[{"drivewsid":"FOLDER::com.apple.CloudDocs::root","name":"root","type":"FOLDER","numberOfItems":2,"items":[{"drivewsid":"FOLDER::zone::opaque-a","name":"Projects","type":"FOLDER","etag":"folder-revision"},{"drivewsid":"FILE::zone::opaque-b","name":"Report","extension":"txt","type":"FILE","size":3,"etag":"file-revision"}]}]"#,
        )
        .await;
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(url::Url::parse(&endpoint).unwrap());
        let scope = Scope {
            account: "synthetic-account".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        let page = drive
            .children(&scope, ROOT_ID, None, &CancellationToken::new())
            .await
            .unwrap();
        assert!(page.next.is_none());
        assert_eq!(page.nodes.len(), 2);
        assert_eq!(page.nodes[0].id, "FOLDER::zone::opaque-a");
        assert_eq!(page.nodes[0].parent_id.as_deref(), Some(ROOT_ID));
        assert_eq!(page.nodes[0].kind, NodeKind::Folder);
        assert_eq!(page.nodes[1].name, "Report.txt");
        assert_eq!(page.nodes[1].etag.as_deref(), Some("file-revision"));
        assert_eq!(page.nodes[1].size, 3);
    }

    #[tokio::test]
    async fn incomplete_apple_folder_is_not_published_as_a_complete_page() {
        let endpoint = listing_fixture(
            r#"[{"drivewsid":"FOLDER::com.apple.CloudDocs::root","name":"root","type":"FOLDER","numberOfItems":2,"items":[{"drivewsid":"FILE::zone::only-one","name":"One","type":"FILE","size":1,"etag":"revision"}]}]"#,
        )
        .await;
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(url::Url::parse(&endpoint).unwrap());
        let scope = Scope {
            account: "synthetic-account".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        assert!(matches!(
            drive
                .children(&scope, ROOT_ID, None, &CancellationToken::new())
                .await,
            Err(ProviderError::Protocol("incomplete iCloud folder listing"))
        ));
    }

    #[tokio::test]
    async fn folder_without_announced_item_count_is_not_published() {
        let endpoint = listing_fixture(
            r#"[{"drivewsid":"FOLDER::com.apple.CloudDocs::root","name":"root","type":"FOLDER","items":[{"drivewsid":"FILE::zone::only-one","name":"One","type":"FILE","size":1,"etag":"revision"}]}]"#,
        )
        .await;
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(url::Url::parse(&endpoint).unwrap());
        let scope = Scope {
            account: "synthetic-account".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        assert!(matches!(
            drive
                .children(&scope, ROOT_ID, None, &CancellationToken::new())
                .await,
            Err(ProviderError::Protocol("incomplete iCloud folder listing"))
        ));
    }

    #[test]
    fn rejected_apple_session_requires_reauthentication() {
        for status in [
            reqwest::StatusCode::UNAUTHORIZED,
            reqwest::StatusCode::FORBIDDEN,
        ] {
            let error = crate::drive_request_failure(status, "iCloud Drive listing");
            assert!(matches!(
                map_read_error(&error),
                ProviderError::Authentication
            ));
        }
        let error = crate::drive_request_failure(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            "iCloud Drive listing",
        );
        assert!(matches!(map_read_error(&error), ProviderError::Unavailable));
    }

    struct MissingVault;

    #[async_trait]
    impl CredentialVault for MissingVault {
        async fn load(&self, _key: &str) -> anyhow::Result<Option<SecretString>> {
            Ok(None)
        }
        async fn save(&self, _key: &str, _value: SecretString) -> anyhow::Result<()> {
            panic!("read-only feed must not save credentials")
        }
        async fn remove(&self, _key: &str) -> anyhow::Result<()> {
            panic!("read-only feed must not remove credentials")
        }
    }

    #[tokio::test]
    async fn keyring_feed_does_not_publish_root_without_a_session() {
        let scope = Scope {
            account: "account".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let drive = ICloudDrive::on_demand_from_vault(
            scope.clone(),
            "person@example.com".into(),
            uuid::Uuid::new_v4().to_string(),
            Arc::new(MissingVault),
        )
        .unwrap();
        assert!(matches!(
            drive.changes(&scope, None, &CancellationToken::new()).await,
            Err(ProviderError::Authentication)
        ));
    }

    fn entry(id: &str, kind: &str) -> DriveEntry {
        DriveEntry {
            drivewsid: id.into(),
            docwsid: String::new(),
            item_id: String::new(),
            zone: String::new(),
            name: id.into(),
            extension: String::new(),
            parent_id: String::new(),
            etag: "v1".into(),
            kind: kind.into(),
            size: 1,
            items: Vec::new(),
            number_of_items: None,
        }
    }

    #[test]
    fn snapshot_cursor_resumes_folder_order_and_rejects_changed_listing() {
        let scope = Scope {
            account: "account".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let listing = vec![
            entry("FOLDER::zone::one", "FOLDER"),
            entry("FILE::zone::two", "FILE"),
        ];
        let mut walk = Walk::new(&scope, &listing).unwrap();
        assert_eq!(
            walk.next_folder(&listing).unwrap().as_deref(),
            Some("FOLDER::zone::one")
        );
        let mut resumed = Walk::decode(&walk.encode().unwrap(), &scope).unwrap();
        assert!(resumed.next_folder(&listing).unwrap().is_none());
        let changed = vec![entry("FOLDER::zone::other", "FOLDER")];
        assert!(matches!(
            resumed.next_folder(&changed),
            Err(ProviderError::CursorExpired)
        ));
    }

    #[test]
    fn snapshot_cursor_survives_reordered_unchanged_listing() {
        let scope = Scope {
            account: "account".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let first = vec![
            entry("FOLDER::zone::two", "FOLDER"),
            entry("FILE::zone::note", "FILE"),
            entry("FOLDER::zone::one", "FOLDER"),
        ];
        let mut reordered = first.clone();
        reordered.reverse();
        let mut walk = Walk::new(&scope, &first).unwrap();
        assert_eq!(
            walk.next_folder(&first).unwrap().as_deref(),
            Some("FOLDER::zone::one")
        );
        let mut resumed = Walk::decode(&walk.encode().unwrap(), &scope).unwrap();
        assert_eq!(
            resumed.next_folder(&reordered).unwrap().as_deref(),
            Some("FOLDER::zone::two")
        );
        assert!(resumed.next_folder(&first).unwrap().is_none());
    }

    #[test]
    fn nodes_keep_opaque_identity_and_refuse_duplicate_ids() {
        let item = entry("FILE::zone::opaque", "FILE");
        let changes = nodes(ROOT_ID, vec![item.clone()]).unwrap();
        let Change::Upsert(node) = &changes[0] else {
            panic!("expected item")
        };
        assert_eq!(node.id, item.drivewsid);
        assert_eq!(node.parent_id.as_deref(), Some(ROOT_ID));
        assert!(nodes(ROOT_ID, vec![item.clone(), item]).is_err());
    }

    #[test]
    fn on_demand_feed_seeds_root_once_and_rejects_other_cursors() {
        let first = on_demand_page(None).unwrap();
        assert_eq!(first.changes, vec![root()]);
        let cursor = first.checkpoint.cursor().clone();
        let repeat = on_demand_page(Some(&cursor)).unwrap();
        assert!(repeat.changes.is_empty());
        assert!(repeat.checkpoint.complete());
        assert!(matches!(
            on_demand_page(Some(&Cursor("unrelated".into()))),
            Err(ProviderError::CursorExpired)
        ));
    }
}
