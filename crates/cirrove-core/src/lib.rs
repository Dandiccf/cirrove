//! Provider-neutral metadata contracts. Paths are presentation; IDs are identity.
pub mod auth;
pub use auth::{StaticToken, TokenSource};
pub mod mutation;
pub mod notifications;
pub mod reads;
pub mod sharing;
pub mod upload;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
pub use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Scope {
    pub account: String,
    pub provider: String,
    /// One independently tracked change feed (a drive for Microsoft Graph).
    pub collection: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRef {
    pub collection: String,
    pub item: String,
    #[serde(default)]
    pub kind: Option<NodeKind>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    File,
    Folder,
    Shortcut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub kind: NodeKind,
    pub size: u64,
    #[serde(default)]
    pub modified_unix: u64,
    pub etag: Option<String>,
    /// Provider content revision, unaffected by metadata-only changes when available.
    #[serde(default)]
    pub content_version: Option<String>,
    /// A link across drives must retain the target identity, never just a path.
    // Keep the uncommon cross-drive target out of every ordinary node allocation.
    pub target: Option<Box<RemoteRef>>,
    /// A provider package: one thing to a person, a folder to the provider.
    ///
    /// A OneNote notebook is the case that forced this. Graph gives it a folder
    /// facet and a package facet, and beneath it are section files that only
    /// OneNote knows how to write. A filesystem that lets someone edit or
    /// rename one of those is offering to corrupt a notebook, so the mount
    /// shows the contents and refuses to change them.
    ///
    /// `#[serde(default)]` so a node written before this field reads back as
    /// false, which is what every node in an index written then was -- and
    /// skipped on the way out when it is false, so the stored form of every
    /// ordinary node is byte-for-byte what it was. An index holding 184,000
    /// nodes should not be rewritten, or grow, to record that almost none of
    /// them are notebooks.
    #[serde(default, skip_serializing_if = "not")]
    pub package: bool,
}
/// `skip_serializing_if` wants a predicate on a reference, which `bool` has no
/// inherent method for.
fn not(value: &bool) -> bool {
    !*value
}

impl Node {
    /// Retain the tag namespace: a content tag must not collide with an ETag.
    pub fn content_revision(&self) -> Option<(&'static str, &str)> {
        self.content_version
            .as_deref()
            .filter(|tag| !tag.is_empty())
            .map(|tag| ("content", tag))
            .or_else(|| {
                self.etag
                    .as_deref()
                    .filter(|tag| !tag.is_empty())
                    .map(|tag| ("etag", tag))
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Upsert(Node),
    Delete { id: String },
}

/// Opaque pagination/checkpoint material; never log the contents.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor(pub String);
impl std::fmt::Debug for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cursor([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checkpoint {
    Continue(Cursor),
    Complete(Cursor),
}
impl Checkpoint {
    pub fn cursor(&self) -> &Cursor {
        match self {
            Self::Continue(c) | Self::Complete(c) => c,
        }
    }
    pub fn complete(&self) -> bool {
        matches!(self, Self::Complete(_))
    }
}

#[derive(Clone, Debug)]
pub struct ChangePage {
    pub changes: Vec<Change>,
    pub checkpoint: Checkpoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedMode {
    Incremental,
    /// Every completed round replaces the collection's entire visible index.
    /// A continuation belongs to the in-progress round, not a change feed.
    FullSnapshot,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("remote file changed; reopen it to read the new version")]
    VersionChanged,
    #[error("operation cancelled")]
    Cancelled,
    #[error("sign-in required")]
    Authentication,
    #[error("access denied")]
    Permission,
    #[error("remote item not found")]
    NotFound,
    #[error("provider requested a new metadata baseline")]
    CursorExpired,
    #[error("provider throttled requests; retry after {0:?}")]
    Throttled(Duration),
    #[error("temporary provider failure")]
    Unavailable,
    #[error("invalid or unsupported provider response: {0}")]
    Protocol(&'static str),
}

/// Every provider owns its authentication and translates its API into this contract.
/// Read operations extend this contract separately. Mutation contracts require
/// journal and conflict semantics before introduction (see architecture.md).
#[async_trait]
pub trait MetadataProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn feed_mode(&self) -> FeedMode {
        FeedMode::Incremental
    }
    /// Drain any positive directory-change hints observed during recent feed
    /// polls. Empty means no positive hint was queued; callers must never treat
    /// emptiness as proof that unpolled subdirectories are unchanged.
    fn drain_polled_changed_directories(&self, _scope: &Scope) -> Vec<String> {
        Vec::new()
    }
    /// Maintain one collection's notification session until cancellation, renewal
    /// or failure. Implementations report connected only after subscribing, and
    /// turn remote hints into `changed`; metadata is still fetched via `changes`.
    async fn watch_changes(
        &self,
        _scope: &Scope,
        _hints: notifications::ChangeHintSender,
        _cancel: &CancellationToken,
    ) -> Result<notifications::WatchEnd, ProviderError> {
        Ok(notifications::WatchEnd::Unsupported)
    }
    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage, ProviderError>;
}

#[derive(Clone, Debug)]
pub struct DirectoryPage {
    pub nodes: Vec<Node>,
    pub next: Option<Cursor>,
}

/// What an adapter's read path has actually done since the process started.
///
/// This exists because a validator cannot observe it. The bounded sequential
/// window path runs only behind the service's content cache, so a check that
/// talks to an adapter directly reports zero windows however well the mounted
/// daemon is doing -- which is exactly the wrong conclusion to draw from a zero.
/// Reporting the counters from a running daemon is the only way to see whether
/// the optimized read session is working on real data.
#[derive(Debug, Default, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ReadPathCounters {
    /// Transport sessions established from cold.
    pub setups: u64,
    /// Sessions re-bound after their lease expired rather than set up again.
    pub renewals: u64,
    /// Exact ranges served against a live session binding.
    pub conditional_ranges: u64,
    /// Bounded sequential windows served against a live session binding.
    pub conditional_windows: u64,
    /// Ranges served without a usable session, on the conservative path.
    pub fallback_ranges: u64,
    /// Windows served without a usable session, on the conservative path. A
    /// session that degrades to fallback never re-binds, so this rising while
    /// `renewals` stays at zero is the expected shape rather than a puzzle.
    pub fallback_windows: u64,
    /// Every Graph metadata GET this adapter attempted, whether or not a read
    /// session was involved. Without it a read served outside the session paths
    /// is indistinguishable from no read at all.
    pub graph_gets: u64,
    /// Every content GET this adapter attempted, on any path.
    pub content_gets: u64,
}

/// Why a provider would refuse a name, decided before anything is written.
///
/// `TooLong` is a limit and maps to the limit's errno; `Invalid` carries the
/// offending part in words, for a journal line or a test failure that says
/// what was wrong rather than only that something was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    TooLong,
    Invalid(&'static str),
}
impl std::fmt::Display for NameProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLong => write!(f, "the name is too long"),
            Self::Invalid(what) => write!(f, "the name contains {what}"),
        }
    }
}

/// Strongest directly identified sharing role. Never an operation grant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectRole {
    #[default]
    Unknown,
    Read,
    Write,
    Owner,
}

/// Page counts for completed permission listings only. No grant or cursor data.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionPages {
    /// True only when the complete listing returned no entries at all.
    /// Older services omit this observation. It never establishes denial.
    #[serde(default, skip_serializing_if = "not")]
    pub empty: bool,
    /// A site group appeared in the listing. This says nothing about membership.
    #[serde(default, skip_serializing_if = "not")]
    pub site_groups: bool,
    pub initial: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<usize>,
}

/// Evidence about the strongest current role for the named principal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirectGrant {
    /// A users-scoped edit link lists this account. Never a direct grant.
    pub named_edit_link: bool,
    pub named_edit_link_expires_ms: Option<i64>,
    pub permission_pages: Option<PermissionPages>,
    pub role: DirectRole,
    /// At least one matching grant for this role names an ancestor.
    /// False leaves inheritance unknown.
    pub inheritance_reported: bool,
    /// Unix milliseconds for this role and inheritance marker, when finite.
    pub expires_ms: Option<i64>,
}

/// Membership evidence only. Keep it separate from a direct grant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupGrant {
    pub role: DirectRole,
    /// The confirmed grant selected for this role and expiry names an ancestor.
    pub inheritance_reported: bool,
    pub expires_ms: Option<i64>,
}

/// Optional follow-up for one permissions listing. Dropping this without
/// polling it must not start a directory request or expose group IDs.
pub type GroupLookup =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<GroupGrant, ProviderError>> + Send>>;

/// Document policy only. A positive flag never establishes a user's permission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetentionSettings {
    pub delete_allowed: Option<bool>,
    pub content_update_allowed: Option<bool>,
    pub metadata_update_allowed: Option<bool>,
    /// Retention record status is independent of document checkout.
    pub record_locked: Option<bool>,
}

/// Publication observed on the selected item. Keep the principal private.
/// A matching checkout alone never establishes permission to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckoutState {
    Unknown,
    Published,
    CheckedOut { holder_matches: bool },
}

/// Operation kind for metadata-only write admission against an existing item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteTargetOperation {
    /// Changing file content or truncating bytes.
    EditContent,
    /// Same-parent rename.
    Rename,
    /// Cross-parent move.
    Move,
    /// Deleting or trashing an item.
    Remove,
}

/// Current user's SharePoint list rights. Positive bits never override
/// mount policy, checkout, retention or an operation-specific refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRights {
    pub add: bool,
    pub edit: bool,
    pub delete: bool,
}

/// Transient observations from the same item metadata response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemAccessState {
    /// SharePoint identified a list but returned neither a local item ID
    /// nor a list entry. This observation is never a grant or a denial.
    pub list_without_item: bool,
    pub item_rights: Option<ItemRights>,
    pub checkout: CheckoutState,
    pub pending_content_update: bool,
}

/// Read-only filesystem operations, deliberately separate from change feeds.
#[async_trait]
pub trait ReadProvider: MetadataProvider {
    /// Fresh metadata and any reported checkout state from the same observation.
    /// Only for an explicit inquiry or write preflight, never a browsing request.
    /// Compare any reported file tenant with the selected account.
    async fn access_metadata(
        &self,
        scope: &Scope,
        item: &str,
        _tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<(Node, ItemAccessState), ProviderError> {
        Ok((
            self.node(scope, item, cancel).await?,
            ItemAccessState {
                list_without_item: false,
                item_rights: None,
                checkout: CheckoutState::Unknown,
                pending_content_update: false,
            },
        ))
    }

    /// Explicit item inquiry or write preflight only. Never for ordinary reads or listings.
    async fn item_retention(
        &self,
        _scope: &Scope,
        _item: &str,
        _tenant: &str,
        _cancel: &CancellationToken,
    ) -> Result<RetentionSettings, ProviderError> {
        Ok(RetentionSettings::default())
    }

    /// Explicit user inquiry only. Do not query per entry during listing or badge rendering.
    /// Exclude grants expiring at or before valid_through, even if they are
    /// valid at lookup time. Revocation can still happen at any time.
    /// Match any reported user tenant against the signed-in tenant.
    async fn direct_item_role(
        &self,
        _scope: &Scope,
        _item: &str,
        _user: &str,
        _tenant: &str,
        _valid_through: std::time::SystemTime,
        _cancel: &CancellationToken,
    ) -> Result<DirectGrant, ProviderError> {
        Ok(DirectGrant::default())
    }

    /// Collect both kinds of evidence from the same listing. An optional
    /// membership check can run later under the caller's remaining budget.
    async fn item_roles_with_groups(
        &self,
        scope: &Scope,
        item: &str,
        user: &str,
        tenant: &str,
        valid_through: std::time::SystemTime,
        cancel: &CancellationToken,
    ) -> Result<(DirectGrant, Option<GroupLookup>), ProviderError> {
        let direct = self
            .direct_item_role(scope, item, user, tenant, valid_through, cancel)
            .await?;
        Ok((direct, None))
    }

    /// Optional group evidence for an explicit diagnostic. Never an operation grant.
    async fn diagnose_group_role(
        &self,
        _scope: &Scope,
        _item: &str,
        _tenant: &str,
        _valid_through: std::time::SystemTime,
        _cancel: &CancellationToken,
    ) -> Result<GroupGrant, ProviderError> {
        Ok(GroupGrant::default())
    }

    /// Return a permission-preserving browser URL for `id` in `scope`, if supported.
    /// Implementations must never create sharing links, change grants, or return
    /// signed content-download URLs. Explicit user request only, never per entry
    /// during a listing. Callers still validate the origin before opening it.
    async fn item_web_url(
        &self,
        _scope: &Scope,
        _id: &str,
        _cancel: &CancellationToken,
    ) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    /// Inspect current sharing metadata and native link capabilities for `id`.
    /// Read-only lookup of a mount root's browser/sharing page URL, preserving
    /// `ShareError::UntrustedUrl` when a provider returns an untrusted,
    /// malformed, or oversized root address.
    async fn root_sharing_url(
        &self,
        scope: &Scope,
        root_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, sharing::ShareError> {
        Ok(self.item_web_url(scope, root_id, cancel).await?)
    }

    /// Read-only: must never create sharing links or mutate grants.
    async fn item_sharing(
        &self,
        _scope: &Scope,
        _id: &str,
        _tenant: &str,
        _cancel: &CancellationToken,
    ) -> Result<sharing::ProviderSharingInquiry, sharing::ShareError> {
        Err(sharing::ShareError::UnsupportedProvider)
    }

    /// Phase 1 (read-only): validate parameters, re-fetch remote item metadata,
    /// confirm exact item identity, collection, tenant, and `confirmation.revision`,
    /// and return a prepared single-POST action without mutating remote grants.
    async fn prepare_share_link(
        &self,
        _scope: &Scope,
        _tenant: &str,
        _params: &sharing::ShareLinkParams,
        _cancel: &CancellationToken,
    ) -> Result<Box<dyn sharing::PreparedShareLink>, sharing::ShareError> {
        Err(sharing::ShareError::UnsupportedProvider)
    }

    /// Create a sharing link after explicit user confirmation, rechecking exact
    /// item identity and `confirmation.revision` before mutating grants.
    async fn create_share_link(
        &self,
        scope: &Scope,
        tenant: &str,
        params: &sharing::ShareLinkParams,
        cancel: &CancellationToken,
    ) -> Result<sharing::CreatedShareLink, sharing::ShareError> {
        let prepared = self
            .prepare_share_link(scope, tenant, params, cancel)
            .await?;
        prepared.dispatch(cancel).await
    }

    /// Resolve one selected native-document export archive, if supported. This
    /// may perform bounded content reads and semantic validation; never call it
    /// for menu rendering or while holding a journal/filesystem lock. None means
    /// this item has no supported archive binding, not ordinary-write approval.
    /// No provider mutation or write admission is performed by this operation.
    async fn resolve_native_archive(
        &self,
        _scope: &Scope,
        _node: &Node,
        _cancel: &CancellationToken,
    ) -> Result<Option<reads::NativeArchiveBinding>, ProviderError> {
        Ok(None)
    }
    /// Metadata-only or representation-only guard before serving an empty (`size == 0`)
    /// file read when no byte-range request would otherwise reach the provider.
    async fn validate_empty_read(
        &self,
        _scope: &Scope,
        _node: &Node,
        _cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        Ok(())
    }
    /// Look up a single active child by exact display name inside `parent`
    /// without necessarily classifying unrelated sibling packages. Returns
    /// `Ok(Some(node))` only when exactly one active child in `parent` matches `name`.
    async fn active_child_by_name(
        &self,
        scope: &Scope,
        parent: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<Node>, ProviderError> {
        let mut matches = self
            .children(scope, parent, None, cancel)
            .await?
            .nodes
            .into_iter()
            .filter(|node| node.name == name);
        let first = matches.next();
        if matches.next().is_some() {
            return Ok(None);
        }
        Ok(first)
    }
    /// Metadata-only admission before changing an existing remote item's local
    /// bytes or namespace. Providers may refuse representations that ordinary
    /// filesystem writes cannot preserve. This must not download file content or
    /// mutate the provider. The caller binds the result to this exact revision
    /// and rechecks its local identity binding before committing any local edit.
    async fn validate_write_target(
        &self,
        _scope: &Scope,
        _node: &Node,
        _cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        Ok(())
    }
    /// Operation-specific metadata admission before changing an existing item.
    /// Defaults to `validate_write_target` when an adapter checks representation
    /// eligibility uniformly across operations.
    async fn validate_write_target_for(
        &self,
        scope: &Scope,
        node: &Node,
        _operation: WriteTargetOperation,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        self.validate_write_target(scope, node, cancel).await
    }
    /// A completed change feed may cover only the root, while other folders
    /// become known through their own complete directory pages. In that case
    /// an absent directory snapshot must trigger a foreground fetch, even if
    /// the feed has a completed cursor.
    fn unknown_directories_require_fetch(&self) -> bool {
        false
    }
    /// A generated package child can require a bounded provider conversion
    /// before its directory entry has a trustworthy size. Ordinary folders
    /// retain the service's short directory deadline.
    fn directory_fetch_timeout(&self, _parent: Option<&Node>) -> Duration {
        Duration::from_secs(60)
    }
    /// Package contents generated by this adapter may change across app
    /// versions without a remote change. Recheck cached package listings once
    /// when a new service process first opens them.
    fn refresh_cached_packages_on_first_open(&self) -> bool {
        false
    }
    /// Whether a selected generated-package directory binds enumeration to the
    /// supplied source metadata and can reject a stale cached source revision.
    /// On VersionChanged the service may refresh that exact node and retry the
    /// whole listing once, within the original deadline. Identity, location and
    /// package shape must remain unchanged; partial pages/cursors are discarded.
    /// This does not request periodic/first-open refreshes or retarget existing
    /// opened artifacts. Ordinary directories and other providers default off.
    /// Successful generated snapshots also retain this source binding. When a
    /// later local metadata observation changes its content revision or child
    /// presentation inputs, the service revalidates the complete snapshot. This
    /// does not poll the provider on every read. Sources need a content revision;
    /// metadata-only changes with a stable content tag can reuse staged bytes.
    fn retry_package_source_on_version_change(&self, _parent: &Node) -> bool {
        false
    }
    /// Why this provider would refuse a file or folder name, or `None`. The
    /// mount asks before creating or renaming, so a name the cloud will not
    /// take fails at the application that chose it and not an hour later as a
    /// change the daemon gave up on. The default accepts everything; a
    /// provider with rules states them.
    fn name_problem(&self, _name: &str) -> Option<NameProblem> {
        None
    }
    /// Asynchronous name admission hook for out-of-process external plugins.
    /// Built-in adapters use the synchronous `name_problem` check by default.
    async fn validate_name_async(
        &self,
        name: &str,
        _cancel: &CancellationToken,
    ) -> Result<Option<NameProblem>, ProviderError> {
        Ok(self.name_problem(name))
    }
    /// Whether this provider supports identity-preserving mounted file rename/move.
    /// Key-addressed external object stores that cannot preserve `node.id` across
    /// relocation override this to `false` so mounted renames fail locally before
    /// journal admission.
    fn supports_file_relocate(&self) -> bool {
        true
    }
    /// Opt into same-parent folder renames through the writable namespace.
    /// The default keeps existing providers' folder behavior unchanged while
    /// an adapter validates conditional rename and recovery end to end.
    fn supports_same_parent_folder_rename(&self) -> bool {
        false
    }
    /// Opt into cross-parent folder moves after the provider's conditional
    /// mutation and recovery path has been validated. Existing providers keep
    /// refusing this operation unless they explicitly enable it.
    fn supports_cross_parent_folder_move(&self) -> bool {
        false
    }
    /// Read-path counters, for adapters that keep them. `None` means the adapter
    /// does not count, which is not the same as counting zero.
    fn read_path_counters(&self) -> Option<ReadPathCounters> {
        None
    }
    /// Deadline for a cache-miss content request, including session setup. A
    /// generated package may need a complete bounded transfer to recover one
    /// evicted range. Ordinary content retains the 30-second deadline.
    fn content_read_timeout(&self, _node: &Node) -> Duration {
        Duration::from_secs(30)
    }
    /// Optional version-bound transport. The shared service coalesces creation
    /// and bounds residency; adapters keep credentials and validators private.
    /// None uses the existing exact-range contract without a transport session.
    async fn open_read_session(
        &self,
        _scope: &Scope,
        _node: &Node,
        _cancel: &CancellationToken,
    ) -> Result<Option<Arc<dyn reads::ReadSession>>, ProviderError> {
        Ok(None)
    }
    async fn node(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Node, ProviderError>;
    async fn children(
        &self,
        scope: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError>;
    /// List a parent for which the service already has provider metadata.
    ///
    /// The default preserves the ordinary remote-directory contract. Providers
    /// may use the parent metadata to expand an opaque provider package into
    /// read-only representations whose identities are derived from the remote
    /// item rather than from a presentation path.
    async fn children_for_node(
        &self,
        scope: &Scope,
        parent: &Node,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.children(scope, &parent.id, cursor, cancel).await
    }
    /// A complete, already validated generated artifact backed by private storage.
    /// Its identity must exactly match the derived node. Every returned range
    /// must remain bound to that identity; partial/unvalidated downloads must
    /// never be exposed here. The service copies bounded ranges to its ordinary
    /// cache before publishing the node, without holding filesystem/DB locks
    /// across the provider call. This avoids a whole-artifact memory copy.
    /// None falls back to `staged_content` for existing in-memory exporters.
    async fn staged_content_session(
        &self,
        _scope: &Scope,
        _node: &Node,
        _cancel: &CancellationToken,
    ) -> Result<Option<Arc<dyn reads::ReadSession>>, ProviderError> {
        Ok(None)
    }

    /// Bytes already materialized while constructing a derived directory entry.
    ///
    /// Generated provider representations sometimes have no trustworthy size
    /// until the provider has produced the complete artifact. The service asks
    /// for those exact bytes before publishing the entry so its ordinary disk
    /// cache, rather than an adapter's bounded scratch memory, owns subsequent
    /// reads. Ordinary remote files return `None`.
    async fn staged_content(
        &self,
        _scope: &Scope,
        _node: &Node,
        _cancel: &CancellationToken,
    ) -> Result<Option<Arc<[u8]>>, ProviderError> {
        Ok(None)
    }
    /// Return exactly the requested range, bounded by EOF. Never return bytes of
    /// another version of `node`; a changed object must yield VersionChanged.
    async fn read_range(
        &self,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError>;
}

#[derive(Clone, Copy)]
pub enum Priority {
    Interactive,
    Background,
    Content,
    Upload,
}

/// Separate bounded pools reserve capacity for interactive work. These are per
/// provider account; provider cooldowns still apply to both pools.
#[derive(Clone)]
pub struct RequestBudget {
    interactive: Arc<Semaphore>,
    background: Arc<Semaphore>,
    content: Arc<Semaphore>,
    uploads: Arc<Semaphore>,
}
impl Default for RequestBudget {
    fn default() -> Self {
        Self {
            interactive: Arc::new(Semaphore::new(4)),
            background: Arc::new(Semaphore::new(1)),
            content: Arc::new(Semaphore::new(4)),
            uploads: Arc::new(Semaphore::new(2)),
        }
    }
}
impl RequestBudget {
    pub async fn acquire(
        &self,
        priority: Priority,
        cancel: &CancellationToken,
    ) -> Result<OwnedSemaphorePermit, ProviderError> {
        let pool = match priority {
            Priority::Interactive => &self.interactive,
            Priority::Background => &self.background,
            Priority::Content => &self.content,
            Priority::Upload => &self.uploads,
        };
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            permit = pool.clone().acquire_owned() => permit.map_err(|_| ProviderError::Unavailable),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn background_saturation_does_not_block_interactive_work() {
        let budget = RequestBudget::default();
        let cancel = CancellationToken::new();
        let _background = budget.acquire(Priority::Background, &cancel).await.unwrap();
        let _interactive = tokio::time::timeout(
            Duration::from_millis(100),
            budget.acquire(Priority::Interactive, &cancel),
        )
        .await
        .unwrap()
        .unwrap();
        cancel.cancel();
        assert!(matches!(
            budget.acquire(Priority::Background, &cancel).await,
            Err(ProviderError::Cancelled)
        ));
    }
    #[test]
    fn cursor_debug_does_not_leak_material() {
        assert!(!format!("{:?}", Cursor("secret-query".into())).contains("secret-query"));
    }
    #[tokio::test]
    async fn downloads_cannot_consume_folder_request_capacity() {
        let budget = RequestBudget::default();
        let cancel = CancellationToken::new();
        let mut downloads = vec![];
        for _ in 0..4 {
            downloads.push(budget.acquire(Priority::Content, &cancel).await.unwrap());
        }
        let _directory = tokio::time::timeout(
            Duration::from_millis(100),
            budget.acquire(Priority::Interactive, &cancel),
        )
        .await
        .unwrap()
        .unwrap();
        cancel.cancel();
        assert!(matches!(
            budget.acquire(Priority::Content, &cancel).await,
            Err(ProviderError::Cancelled)
        ));
    }
    #[tokio::test]
    async fn uploads_leave_directory_and_download_capacity_available() {
        let budget = RequestBudget::default();
        let cancel = CancellationToken::new();
        let _first = budget.acquire(Priority::Upload, &cancel).await.unwrap();
        let _second = budget.acquire(Priority::Upload, &cancel).await.unwrap();
        for priority in [
            Priority::Interactive,
            Priority::Content,
            Priority::Background,
        ] {
            let _permit = tokio::time::timeout(
                Duration::from_millis(100),
                budget.acquire(priority, &cancel),
            )
            .await
            .unwrap()
            .unwrap();
        }
        assert!(
            tokio::time::timeout(
                Duration::from_millis(10),
                budget.acquire(Priority::Upload, &cancel)
            )
            .await
            .is_err()
        );
        cancel.cancel();
        assert!(matches!(
            budget.acquire(Priority::Upload, &cancel).await,
            Err(ProviderError::Cancelled)
        ));
    }
}

/// A saved provider collection. The legacy JSON spelling remains readable by
/// existing OneDrive settings; the type itself belongs to no adapter.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionInfo {
    pub id: String,
    pub name: String,
    pub drive_type: String,
    #[serde(default)]
    pub web_url: String,
}
