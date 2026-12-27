//! On-demand inquiry. Never attach Graph requests to cached file-manager status.
use crate::{PinRequest, engine::Engine};
use anyhow::{Result, ensure};
use cirrove_core::{CheckoutState, DirectRole, ItemAccessState, Node, NodeKind, Scope};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessMount {
    pub account: String,
    pub drive: String,
    pub root: String,
    pub mount: std::path::PathBuf,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemAccessRequest {
    /// Compare a follow-up inquiry to the connection from the first reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_engine: Option<uuid::Uuid>,
    /// Optional comparison for a group inquiry following a direct lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<AccessMount>,
    pub label: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub groups: bool,
}

/// Identity the user inspected. This is a comparison value, never authority.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedFile {
    /// Older replies remain readable for diagnosis, but cannot confirm deletion.
    #[serde(default)]
    pub engine_instance: uuid::Uuid,
    /// If SharePoint reported Delete, a missing mask cannot replace that
    /// evidence at dispatch. This flag can only narrow the operation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_delete_right: bool,
    pub path: String,
    pub scope: Scope,
    pub item: String,
    pub version: String,
}

// Compare observations from one engine without exposing extra provider IDs.
// A folder comparison omits the version because editing a child can change it.
fn comparison_key(
    instance: uuid::Uuid,
    scope: &Scope,
    item: &str,
    version: Option<&str>,
) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(instance.as_bytes());
    for field in [
        scope.provider.as_str(),
        &scope.account,
        &scope.collection,
        item,
    ]
    .into_iter()
    .chain(version)
    {
        digest.update((field.len() as u64).to_le_bytes());
        digest.update(field.as_bytes());
    }
    hex::encode(digest.finalize())
}

impl CheckedFile {
    // Comparison only. Do not send a usable deletion target when a policy,
    // checkout or pending change has withheld it.
    fn source_revision(&self) -> String {
        comparison_key(
            self.engine_instance,
            &self.scope,
            &self.item,
            Some(&self.version),
        )
    }

    fn valid_identity(&self) -> bool {
        !self.engine_instance.is_nil()
            && self.scope.provider == cirrove_onedrive::PROVIDER_ID
            && [&self.scope.account, &self.scope.collection, &self.item]
                .iter()
                .all(|id| !id.is_empty() && !id.contains('\0'))
            && self.path != "."
            && !self.path.contains('\0')
            && valid_access_path(&self.path)
            && cirrove_core::mutation::permanent_delete_version(Some(&self.version)).is_ok()
    }

    pub(crate) fn matches(&self, path: &str, scope: &Scope, node: &Node) -> bool {
        self.valid_identity()
            && self.path == path
            && &self.scope == scope
            && self.item == node.id
            && node.kind == NodeKind::File
            && !node.package
            && node.target.is_none()
            && node.etag.as_ref() == Some(&self.version)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckedDelete {
    pub label: String,
    pub target: CheckedFile,
    pub confirmed: bool,
}

pub async fn delete_checked(
    socket: &std::path::Path,
    label: &str,
    target: CheckedFile,
) -> Result<crate::PermanentDeleteReply> {
    ensure!(target.valid_identity(), "invalid OneDrive file identity");
    // A separate verb prevents older daemons from silently ignoring the binding.
    let path = target.path.clone();
    let reply: crate::PermanentDeleteReply = crate::request(
        socket,
        "delete-checked",
        Some(CheckedDelete {
            label: label.into(),
            target,
            confirmed: true,
        }),
        "Cirrove delete-checked",
    )
    .await?;
    if reply.refusal.is_none() {
        ensure!(
            matches!(reply.deletions.as_slice(), [one] if one.path == path && one.removed == one.refusal.is_none()),
            "permanent deletion unconfirmed, check the file before retrying"
        );
    }
    Ok(reply)
}

/// Only the last component determines whether the user selected a link
/// itself. A file under a linked directory remains an ordinary file.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct ShortcutRoute {
    pub hops: Vec<(Scope, Node)>,
    // Traversed folders below the mount root, including the actual folder
    // behind each alias. An unchanged alias can lead into a package.
    pub folders: Vec<(Scope, Node)>,
    pub selected: bool,
}

impl ShortcutRoute {
    /// Keep projected names for location checks, but compare directory
    /// identities in the provider's scope, including each shortcut's parent.
    pub(crate) fn canonicalize_directories(
        &mut self,
        scope: &Scope,
        selected: &mut Node,
        resolve: impl Fn(&Scope, &str) -> std::io::Result<String>,
    ) -> std::io::Result<()> {
        for (drive, node) in self
            .folders
            .iter_mut()
            .chain(self.hops.iter_mut())
            .map(|(drive, node)| (&*drive, node))
            .chain(std::iter::once((scope, selected)))
        {
            if node.kind == NodeKind::Folder {
                node.id = resolve(drive, &node.id)?;
            }
            if let Some(parent) = &mut node.parent_id {
                *parent = resolve(drive, parent)?;
            }
        }
        Ok(())
    }
}

pub(crate) struct GroupInquiry<'a> {
    pub deadline: tokio::time::Instant,
    pub expected_item: Option<&'a str>,
}

/// Location for comparing two roles when the deletion target is withheld.
/// Deliberately carries neither an item ID nor a version.
#[derive(Serialize, Deserialize)]
pub struct MoveSource {
    pub path: String,
    pub scope: Scope,
}

#[derive(Default, Serialize, Deserialize)]
pub struct ItemAccessReply {
    /// Checked mount and path, including for items without a versioned target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inquiry: Option<Box<ItemAccessRequest>>,
    /// Comparison only. Never persisted or accepted as authority for a write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_instance: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_source: Option<MoveSource>,
    /// Opaque selection for the group follow-up, including the shortcut route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_identity: Option<String>,
    /// Connection-local comparison across two inquiries. Never accepted for writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_revision: Option<String>,
    /// For an ordinary folder, its identity. For a versioned file, its parent.
    /// Only for matching access inquiries, never for mutation requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_identity: Option<String>,
    /// None means publication status is unavailable, including older services.
    #[serde(default)]
    pub checked_out: Option<bool>,
    /// Only present for a reported checkout. Older services omit this decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_blocks_replacement: Option<bool>,
    #[serde(default)]
    pub selected_shortcut: bool,
    /// Same ordered (source collection, shortcut ID) pairs as the mounted
    /// filesystem's alias. Missing on older services, empty on a direct path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_path: Option<Vec<(String, String)>>,
    #[serde(default)]
    pub retention: cirrove_core::RetentionSettings,
    #[serde(default)]
    pub retention_check_failed: bool,
    /// The cloud version does not describe all work still held locally.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_local_changes: bool,
    /// Graph reported an outstanding update to the selected file's contents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_content_update: bool,
    #[serde(default)]
    pub direct_role: DirectRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_rights: Option<cirrove_core::ItemRights>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root_without_list_item: bool,
    /// Historical hint from the selected writer, never an Add decision.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed_creation_permission: bool,
    /// A named recipient observation only. Do not combine with direct_role.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named_edit_link: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_edit_link_expires_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_pages: Option<cirrove_core::PermissionPages>,
    /// A finite deadline can invalidate an observation but never authorize an action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_role_expires_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_role_expires_ms: Option<i64>,
    /// Optional diagnostic only. Never merged into direct_role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_role: Option<DirectRole>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group_inheritance_reported: bool,
    #[serde(default)]
    pub inheritance_reported: bool,
    #[serde(default)]
    pub writable_mount: bool,
    #[serde(default)]
    pub versioned_file: bool,
    #[serde(default)]
    pub target: Option<CheckedFile>,
    /// Resolved scope of an ordinary folder, including across a shortcut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_scope: Option<Scope>,
    #[serde(default)]
    pub refusal: Option<String>,
}

/// Older services omit deadlines. The service still rechecks the grant on dispatch.
pub fn role_expired(expires_ms: Option<i64>) -> bool {
    expires_ms.is_some_and(|end| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(true, |now| end <= 0 || now.as_millis() >= end as u128)
    })
}

impl ItemAccessReply {
    pub fn roles_expired(&self) -> bool {
        role_expired(self.direct_role_expires_ms)
            || role_expired(self.group_role_expires_ms)
            || role_expired(self.named_edit_link_expires_ms)
    }

    /// This only determines whether to show the irreversible confirmation.
    /// The provider still decides whether the operation is allowed.
    pub fn can_ask_to_destroy(&self) -> bool {
        self.refusal.is_none()
            && !role_expired(self.direct_role_expires_ms)
            && self.checked_out != Some(true)
            && !self.selected_shortcut
            && !self.pending_local_changes
            && !self.pending_content_update
            && !self.retention_check_failed
            && self.retention.delete_allowed != Some(false)
            && self.item_rights.is_none_or(|rights| rights.delete)
            && self.writable_mount
            && self.versioned_file
            && self.folder_scope.is_none()
            && self.move_source.is_none()
            && self.target.as_ref().is_some_and(|file| {
                file.valid_identity()
                    && Some(file.engine_instance) == self.engine_instance
                    && file.require_delete_right == self.item_rights.is_some()
            })
            && matches!(self.direct_role, DirectRole::Write | DirectRole::Owner)
    }
}

pub async fn item_access(
    socket: &std::path::Path,
    request: &ItemAccessRequest,
) -> Result<ItemAccessReply> {
    let reply: ItemAccessReply =
        crate::request(socket, "item-access", Some(request), "Cirrove item-access").await?;
    // Older services omit the inquiry on standalone diagnostics. Never
    // accept a mismatched echo or downgrade a bound follow-up.
    if reply.refusal.is_none()
        && (request.selection.is_some()
            || request.expected_engine.is_some()
            || request.expected_item.is_some()
            || reply.inquiry.is_some())
    {
        ensure!(
            reply.inquiry.as_deref() == Some(request)
                && request
                    .expected_item
                    .as_ref()
                    .is_none_or(|key| Some(key) == reply.item_identity.as_ref())
                && request
                    .expected_engine
                    .is_none_or(|id| !id.is_nil() && Some(id) == reply.engine_instance),
            "OneDrive selection could not be verified. Select the file again."
        );
    }
    if reply.refusal.is_none() {
        if request.path == "." {
            ensure!(
                !reply.selected_shortcut
                    && reply.shortcut_path.as_ref().is_none_or(Vec::is_empty)
                    && reply.folder_scope.as_ref().is_some_and(|scope| {
                        request.selection.as_ref().is_none_or(|mount| {
                            scope.account == mount.account && scope.collection == mount.drive
                        })
                    }),
                "inconsistent OneDrive item in folder reply"
            );
        }
        if let Some(scope) = &reply.folder_scope {
            ensure!(
                scope.provider == cirrove_onedrive::PROVIDER_ID
                    && !scope.account.is_empty()
                    && !scope.collection.is_empty()
                    && !reply.versioned_file
                    && reply.target.is_none()
                    && reply.move_source.is_none(),
                "inconsistent OneDrive item in folder reply"
            );
        }
        ensure!(
            reply.target.is_none() || reply.move_source.is_none(),
            "inconsistent OneDrive item in file reply"
        );
    }
    Ok(reply)
}

fn valid_access_path(path: &str) -> bool {
    path == "." || path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn same_location(selected: &Node, current: &Node) -> bool {
    selected.kind != NodeKind::Shortcut
        && selected.target.is_none()
        && current.id == selected.id
        && current.name == selected.name
        && current.parent_id == selected.parent_id
        && current.kind == selected.kind
        && current.package == selected.package
        && current.target.is_none()
}

impl Engine {
    // The mount root has no directory entry in the writer overlay. Look it
    // up by the saved collection and root ID, never by a child named ".".
    pub(crate) async fn access_root(&self) -> Result<(Scope, Node)> {
        let scope = self.scope(&self.account.drive.id);
        let root = self.node(&scope, &self.account.root_id).await?;
        Ok((scope, root))
    }

    // A directly mounted library can still have a filtered root. Without
    // an Add mask, restrict the recovery fallback to the current owner.
    pub(crate) async fn owns_recovery_root(
        &self,
        scope: &Scope,
        parent: &str,
        deadline: tokio::time::Instant,
    ) -> bool {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if parent != self.account.root_id
            || *scope != self.scope(&self.account.drive.id)
            || remaining.is_zero()
        {
            return false;
        }
        let role = self.provider.direct_item_role(
            scope,
            parent,
            &self.account.identity.graph_user_id,
            &self.account.identity.tenant_id,
            std::time::SystemTime::now() + remaining,
            &self.cancel,
        );
        matches!(
            tokio::time::timeout_at(deadline, role).await,
            Ok(Ok(grant)) if grant.role == DirectRole::Owner
        )
    }

    async fn item_retention(
        &self,
        scope: &Scope,
        item: &str,
    ) -> Result<cirrove_core::RetentionSettings, &'static str> {
        self.provider
            .item_retention(scope, item, &self.account.identity.tenant_id, &self.cancel)
            .await
            .map_err(|_| "could not check OneDrive retention policy")
    }

    // A selected file may omit its tenant even when its parent or an
    // intervening shortcut reports one. Apply the same tenant check on
    // each existing route read without publishing the result to the index.
    async fn route_node(&self, scope: &Scope, id: &str) -> Option<Node> {
        self.provider
            .access_metadata(scope, id, &self.account.identity.tenant_id, &self.cancel)
            .await
            .ok()
            .map(|(node, _)| node)
    }

    async fn verify_folder(&self, scope: &Scope, folder: &Node) -> Result<(), &'static str> {
        let current = self.route_node(scope, &folder.id).await;
        if folder.kind != NodeKind::Folder
            || folder.package
            || !current.is_some_and(|fresh| same_location(folder, &fresh))
        {
            return Err("could not verify a folder in the selected OneDrive path");
        }
        Ok(())
    }

    // A grant belongs to an item. The old item can still have a valid grant
    // and version after a shortcut changes or a parent folder moves.
    async fn verify_route(&self, route: &ShortcutRoute) -> Result<(), &'static str> {
        // A single path uses at most two of the account's four interactive
        // slots. Keep both reads in this future so refusal or timeout drops
        // outstanding work and never starts the next pair.
        let mut folders = route.folders.iter().rev();
        while let Some((scope, folder)) = folders.next() {
            let nearest = self.verify_folder(scope, folder);
            if let Some((parent_scope, parent)) = folders.next() {
                tokio::try_join!(nearest, self.verify_folder(parent_scope, parent))?;
            } else {
                nearest.await?;
            }
        }
        for (scope, link) in &route.hops {
            let current = self.route_node(scope, &link.id).await;
            if !current.is_some_and(|fresh| {
                fresh.id == link.id
                    && fresh.parent_id == link.parent_id
                    && fresh.name == link.name
                    && fresh.kind == link.kind
                    && fresh.target == link.target
                    && fresh.target.is_some()
            }) {
                return Err("could not verify the selected OneDrive shortcut");
            }
        }
        Ok(())
    }

    pub(crate) async fn verify_for_delete(
        &self,
        file: &CheckedFile,
        selected: &Node,
        deadline: tokio::time::Instant,
        links: &ShortcutRoute,
    ) -> Result<(), &'static str> {
        // A metadata request follows the role query. A grant must still be
        // valid at the last instant when dispatch is allowed.
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let valid_through = std::time::SystemTime::now() + remaining;
        let grant = self
            .provider
            .direct_item_role(
                &file.scope,
                &file.item,
                &self.account.identity.graph_user_id,
                &self.account.identity.tenant_id,
                valid_through,
                &self.cancel,
            )
            .await;
        if !grant.is_ok_and(|grant| matches!(grant.role, DirectRole::Owner | DirectRole::Write)) {
            return Err("no current direct OneDrive write role could be verified");
        }
        if self
            .item_retention(&file.scope, &file.item)
            .await?
            .delete_allowed
            == Some(false)
        {
            return Err("OneDrive retention policy blocks deletion");
        }
        let state = self.verify_current_file(file, selected).await?;
        if state.item_rights.is_some_and(|rights| !rights.delete) {
            return Err("SharePoint does not report deletion rights for this file");
        }
        if file.require_delete_right && state.item_rights.is_none() {
            return Err("could not recheck the previously reported SharePoint delete right");
        }
        if state.pending_content_update {
            return Err("OneDrive reports a pending content update");
        }
        if matches!(state.checkout, CheckoutState::CheckedOut { .. }) {
            return Err("Cirrove cannot permanently delete a checked-out file");
        }
        self.verify_route(links).await
    }

    async fn verify_current_file(
        &self,
        file: &CheckedFile,
        selected: &Node,
    ) -> Result<ItemAccessState, &'static str> {
        // Compare the resolved name, not the last path component: a link
        // can have a different name from its target. Never publish this
        // single observation into the index ahead of the delta cursor.
        let (fresh, state) = self
            .provider
            .access_metadata(
                &file.scope,
                &file.item,
                &self.account.identity.tenant_id,
                &self.cancel,
            )
            .await
            .map_err(|_| "could not check OneDrive file metadata")?;
        if !(file.matches(&file.path, &file.scope, &fresh)
            && fresh.name == selected.name
            && fresh.parent_id == selected.parent_id)
        {
            return Err("could not verify the OneDrive file version and location");
        }
        Ok(state)
    }

    pub(crate) async fn inspect_item(
        self: &Arc<Self>,
        path: &str,
        visible: Option<(Scope, Node)>,
        mut links: ShortcutRoute,
        groups: Option<GroupInquiry<'_>>,
    ) -> Result<ItemAccessReply> {
        ensure!(
            self.provider.provider_id() == cirrove_onedrive::PROVIDER_ID,
            "item access inquiry requires OneDrive"
        );

        ensure!(valid_access_path(path), "invalid item path");
        let writable_mount = visible.is_some();
        let (scope, node) = match visible {
            Some(pair) => pair,
            None if path == "." => self.access_root().await?,
            None => {
                self.resolve_tracking_links(
                    &PinRequest {
                        path: Some(path.into()),
                        ..Default::default()
                    },
                    Some(&mut links),
                )
                .await?
            }
        };
        ensure!(
            scope.account == self.account.id && scope.provider == self.provider.provider_id(),
            "item scope changed"
        );
        let target = node
            .etag
            .as_ref()
            .map(|version| CheckedFile {
                require_delete_right: false,
                engine_instance: self.instance,
                scope: scope.clone(),
                item: node.id.clone(),
                version: version.clone(),
                path: path.into(),
            })
            .filter(|file| file.matches(path, &scope, &node));
        let ordinary_folder =
            node.kind == NodeKind::Folder && !node.package && node.target.is_none();
        if path == "." {
            ensure!(
                ordinary_folder
                    && scope.collection == self.account.drive.id
                    && node.id == self.account.root_id
                    && !links.selected
                    && links.hops.is_empty()
                    && links.folders.is_empty(),
                "invalid mount root"
            );
        }
        // A path may now refer to another object on the same connection.
        // Check the resolved selection before looking up grants or membership.
        // Folder eTags can change just because a child changed.
        let route = links
            .hops
            .iter()
            .map(|(drive, link)| (&drive.collection, &link.id))
            .collect::<Vec<_>>();
        let selection = serde_json::to_string(&(
            path,
            &node.kind,
            &node.parent_id,
            links.selected,
            route,
            if ordinary_folder {
                None
            } else {
                node.etag.as_ref()
            },
        ))?;
        let item_identity = comparison_key(self.instance, &scope, &node.id, Some(&selection));
        if let Some(expected) = groups.as_ref().and_then(|check| check.expected_item) {
            ensure!(
                expected == item_identity,
                "OneDrive selection changed before group inquiry"
            );
        }
        let group_deadline = groups.map(|check| check.deadline);
        // Every role inquiry also verifies the current location.
        let valid_through = std::time::SystemTime::now() + CHECK_WINDOW;
        let identity = &self.account.identity;
        let (grant, membership) = if group_deadline.is_some() {
            self.provider
                .item_roles_with_groups(
                    &scope,
                    &node.id,
                    &identity.graph_user_id,
                    &identity.tenant_id,
                    valid_through,
                    &self.cancel,
                )
                .await?
        } else {
            let grant = self
                .provider
                .direct_item_role(
                    &scope,
                    &node.id,
                    &identity.graph_user_id,
                    &identity.tenant_id,
                    valid_through,
                    &self.cancel,
                )
                .await?;
            (grant, None)
        };
        // A label can forbid deletion even for an owner. A failed policy
        // lookup must leave the role visible but suppress confirmation.
        // The label of a folder concerns removal of that folder, not
        // creation of children. Never apply a target label to an alias.
        let retention = if target.is_some() || (ordinary_folder && path != "." && !links.selected) {
            self.item_retention(&scope, &node.id).await
        } else {
            Ok(Default::default())
        };
        // Membership can take several requests. Reserve at least half the
        // remaining time for checking the selected item and its route after
        // the optional lookup, even when the directory does not respond.
        let now = tokio::time::Instant::now();
        let group_role = if let (Some(deadline), Some(lookup)) = (group_deadline, membership)
            && deadline > now
        {
            let cutoff = now + (deadline - now) / 2;
            Some(
                tokio::time::timeout_at(cutoff, lookup)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default(),
            )
        } else {
            group_deadline.map(|_| cirrove_core::GroupGrant::default())
        };
        let state = if let Some(file) = &target {
            // Even a Read result can be used as the source of a move inquiry.
            self.verify_current_file(file, &node)
                .await
                .map_err(anyhow::Error::msg)?
        } else {
            // Permissions follow IDs even for packages and files without
            // usable versions. Check the resolved entry, not its alias, and
            // never turn this observation into a deletion target.
            // The final tenant check also applies to a destination folder
            // and to role-only items. Ignore publication for these entries.
            let (current, observed) = self
                .provider
                .access_metadata(&scope, &node.id, &identity.tenant_id, &self.cancel)
                .await?;
            ensure!(same_location(&node, &current), "selected item changed");
            ItemAccessState {
                item_rights: observed.item_rights,
                list_without_item: observed.list_without_item,
                checkout: CheckoutState::Unknown,
                pending_content_update: false,
            }
        };
        let (checked_out, checkout_blocks_replacement) = match state.checkout {
            CheckoutState::Unknown => (None, None),
            CheckoutState::Published => (Some(false), None),
            CheckoutState::CheckedOut { holder_matches } => (Some(true), Some(!holder_matches)),
        };
        self.verify_route(&links)
            .await
            .map_err(anyhow::Error::msg)?;
        let withhold_target = state.item_rights.is_some_and(|rights| !rights.delete)
            || state.pending_content_update
            || checked_out == Some(true)
            || !retention
                .as_ref()
                .is_ok_and(|policy| policy.delete_allowed != Some(false));
        let mut target = target;
        if let Some(file) = &mut target {
            file.require_delete_right = state.item_rights.is_some_and(|rights| rights.delete);
        }
        Ok(ItemAccessReply {
            inquiry: None,
            item_identity: Some(item_identity),
            engine_instance: Some(self.instance),
            checked_out,
            checkout_blocks_replacement,
            pending_local_changes: false,
            pending_content_update: state.pending_content_update,
            retention_check_failed: retention.is_err(),
            retention: retention.unwrap_or_default(),
            group_role: group_role.map(|g| g.role),
            group_inheritance_reported: group_role.is_some_and(|g| g.inheritance_reported),
            group_role_expires_ms: group_role.and_then(|g| g.expires_ms),
            direct_role: grant.role,
            item_rights: state.item_rights,
            failed_creation_permission: false,
            root_without_list_item: path == "." && ordinary_folder && state.list_without_item,
            named_edit_link: grant.named_edit_link,
            named_edit_link_expires_ms: grant.named_edit_link_expires_ms,
            permission_pages: grant.permission_pages,
            direct_role_expires_ms: grant.expires_ms,
            inheritance_reported: grant.inheritance_reported,
            writable_mount,
            versioned_file: target.is_some(),
            source_revision: target
                .as_ref()
                .filter(|_| !links.selected)
                .map(CheckedFile::source_revision),
            move_source: (target.is_some() && withhold_target && !links.selected).then(|| {
                MoveSource {
                    path: path.into(),
                    scope: scope.clone(),
                }
            }),
            folder_identity: if ordinary_folder {
                Some(node.id.as_str())
            } else if target.is_some() && !links.selected {
                node.parent_id.as_deref()
            } else {
                None
            }
            .filter(|id| !id.is_empty())
            .map(|id| comparison_key(self.instance, &scope, id, None)),
            folder_scope: ordinary_folder.then_some(scope),
            selected_shortcut: links.selected,
            shortcut_path: Some(
                links
                    .hops
                    .into_iter()
                    .map(|(scope, link)| (scope.collection, link.id))
                    .collect(),
            ),
            // Withhold the checked target even from older clients.
            target: target.filter(|_| !links.selected && !withhold_target),
            refusal: None,
        })
    }
}

const CHECK_WINDOW: std::time::Duration = std::time::Duration::from_millis(2500);

/// Reserve time for the response within the clients' three-second timeout.
pub(crate) fn check_deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + CHECK_WINDOW
}

pub(crate) async fn handle(
    body: &str,
    manager: Option<&crate::manager::Manager>,
) -> ItemAccessReply {
    let deadline = check_deadline();
    let result = async {
        let request: ItemAccessRequest = serde_json::from_str(body)
            .map_err(|_| anyhow::anyhow!("malformed item access request"))?;
        ensure!(
            !request.label.is_empty() && valid_access_path(&request.path),
            "use a label and mount-relative path"
        );
        let manager = manager.ok_or_else(|| anyhow::anyhow!("no active account manager"))?;
        manager.item_access(&request, deadline).await
    };
    match tokio::time::timeout_at(deadline, result).await {
        Ok(Ok(reply)) => reply,
        _ => ItemAccessReply {
            refusal: Some("Could not verify the direct OneDrive role. Check the connection, account and path.".into()),
            ..Default::default()
        },
    }
}

#[test]
fn source_revision_tracks_the_connection_and_versioned_provider_identity() {
    let source = CheckedFile {
        require_delete_right: false,
        engine_instance: uuid::Uuid::new_v4(),
        scope: Scope {
            provider: "onedrive".into(),
            account: "a".into(),
            collection: "bc".into(),
        },
        path: "report".into(),
        item: "item".into(),
        version: "v1".into(),
    };
    let revision = source.source_revision();
    assert_eq!(source.clone().source_revision(), revision);
    for change in 0..5 {
        let mut other = source.clone();
        match change {
            0 => other.engine_instance = uuid::Uuid::new_v4(),
            1 => other.item = "replacement".into(),
            2 => other.version = "v2".into(),
            3 => other.scope.collection = "other".into(),
            _ => {
                other.scope.account = "ab".into();
                other.scope.collection = "c".into();
            }
        }
        assert_ne!(other.source_revision(), revision);
    }
}
