//! Close edit admission atomically before awaiting the admitted callbacks.
mod native_abandon;
mod native_import;
mod native_trash;
use super::*;
use tokio_util::task::{TaskTracker, task_tracker::TaskTrackerToken};

pub(super) struct EditAdmission {
    open: Mutex<bool>,
    tasks: TaskTracker,
}
impl EditAdmission {
    pub fn new() -> Self {
        Self {
            open: Mutex::new(true),
            tasks: TaskTracker::new(),
        }
    }
    pub fn admit(&self) -> Result<TaskTrackerToken, Errno> {
        let open = self.open.lock().map_err(|_| Errno::EIO)?;
        if !*open {
            return Err(Errno::ENODEV);
        }
        Ok(self.tasks.token())
    }
    pub fn is_idle(&self) -> bool {
        self.tasks.is_empty()
    }
    fn close(&self) {
        if let Ok(mut open) = self.open.lock() {
            *open = false;
        }
        self.tasks.close();
    }
}

#[derive(Clone)]
pub(crate) struct WriteControl {
    inner: Arc<Inner>,
    writer: Arc<super::writeback::Writeback>,
    /// Set once the writers exist, for the one operation that is not queued
    /// work: permanent deletion (ADR 0008). Everything else here drains a
    /// journal, because a save or a rename must survive a restart. A permanent
    /// delete must not survive anything: it is a person at the machine saying
    /// "destroy this one, now", and a durable queue for destruction would retry
    /// it after the item had moved.
    provider: Option<Arc<dyn cirrove_core::mutation::MutationProvider>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisiblePathLookup {
    Cached,
    Normal,
    Browser,
    BrowserCached,
    Pin,
    Unpin,
}

/// A pending local rename can hide the original path before Graph sees it.
pub(crate) struct AccessSelection {
    control: WriteControl,
    frontier: u64,
    pub visible: (Scope, Node),
    pub links: crate::item_access::ShortcutRoute,
}

impl AccessSelection {
    pub(crate) async fn resolve(
        control: WriteControl,
        engine: &Arc<Engine>,
        path: &str,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(control.belongs_to(engine), "mount changed");
        let frontier = control.access_frontier()?;
        let mut links = crate::item_access::ShortcutRoute::default();
        let visible = if path == "." {
            engine.access_root().await?
        } else {
            control
                .resolve_access_path(engine, path, &mut links)
                .await?
        };
        Ok(Self {
            control,
            frontier,
            visible,
            links,
        })
    }

    pub(crate) async fn recheck(&mut self, engine: &Arc<Engine>, path: &str) -> anyhow::Result<()> {
        let now = self.control.access_frontier()?;
        if now != self.frontier && path != "." {
            // A sibling may have changed. Repeat only the selected walk,
            // using indexed data and the current writable projection.
            let mut links = crate::item_access::ShortcutRoute::default();
            let current = self
                .control
                .resolve_path(engine, path, VisiblePathLookup::Cached, Some(&mut links))
                .await?;
            anyhow::ensure!(
                current == self.visible && links == self.links,
                "local selection changed"
            );
        }
        self.frontier = now;
        Ok(())
    }

    pub(crate) async fn failed_creation_permission(&self) -> std::io::Result<bool> {
        let (scope, node) = &self.visible;
        self.control
            .writer
            .failed_creation_permission(scope.clone(), node.id.clone())
            .await
            .map_err(|_| std::io::Error::other("could not check previous saves"))
    }

    pub(crate) async fn pending_item_changes(&self) -> std::io::Result<bool> {
        let (scope, node) = &self.visible;
        if self.links.selected || node.kind != NodeKind::File || node.package {
            return Ok(false);
        }
        self.control
            .writer
            .pending_item_changes(scope.clone(), node.id.clone())
            .await
            .map_err(|_| std::io::Error::other("could not check local changes"))
    }

    pub(crate) fn still_current(&self, writer: &WriteControl) -> bool {
        Arc::ptr_eq(&self.control.writer, &writer.writer)
            && writer
                .access_frontier()
                .is_ok_and(|now| now == self.frontier)
    }
}

impl WriteControl {
    pub(crate) fn access_frontier(&self) -> std::io::Result<u64> {
        self.writer
            .visible_frontier()
            .map_err(|_| std::io::Error::other("local view unavailable"))
    }
    pub(crate) fn belongs_to(&self, engine: &Arc<Engine>) -> bool {
        Arc::ptr_eq(&self.inner.engine, engine)
    }
    pub(crate) fn same_writer(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.writer, &other.writer)
    }
    pub(crate) fn with_provider(
        mut self,
        provider: Arc<dyn cirrove_core::mutation::MutationProvider>,
    ) -> Self {
        self.writer.set_provider(provider.clone());
        self.provider = Some(provider);
        self
    }
    pub(crate) fn with_checkpoints(
        self,
        checkpoints: Arc<dyn cirrove_auth::CredentialVault>,
    ) -> Self {
        self.writer.set_checkpoints(checkpoints);
        self
    }
    pub(crate) fn provider(&self) -> Option<Arc<dyn cirrove_core::mutation::MutationProvider>> {
        self.provider.clone()
    }

    /// Resolve the path a writable mount actually presents, including natural
    /// names retained by the durable writeback namespace after provider IDs are
    /// assigned. Control-socket features such as file-manager pinning must walk
    /// the same overlay as FUSE or a visible path can be rejected even while it
    /// is open in the file manager.
    pub(crate) async fn resolve_visible_path(
        &self,
        engine: &Arc<Engine>,
        path: &str,
    ) -> std::io::Result<(Scope, Node)> {
        self.resolve_visible_path_mode(engine, path, false).await
    }

    pub(crate) async fn resolve_visible_path_mode(
        &self,
        engine: &Arc<Engine>,
        path: &str,
        cached: bool,
    ) -> std::io::Result<(Scope, Node)> {
        let lookup = if cached {
            VisiblePathLookup::Cached
        } else {
            VisiblePathLookup::Normal
        };
        self.resolve_path(engine, path, lookup, None).await
    }

    /// Keep each shortcut in its source drive for the access check, including
    /// a shortcut selected as the final component of the path.
    pub(crate) async fn resolve_access_path(
        &self,
        engine: &Arc<Engine>,
        path: &str,
        links: &mut crate::item_access::ShortcutRoute,
    ) -> std::io::Result<(Scope, Node)> {
        self.resolve_path(engine, path, VisiblePathLookup::Normal, Some(links))
            .await
    }

    /// Resolve the visible path to an item the provider knows. None means the
    /// item exists only in this mount because its first upload or an atomic
    /// editor replacement is still awaiting remote confirmation.
    pub(crate) async fn resolve_remote_path(
        &self,
        engine: &Arc<Engine>,
        path: &str,
    ) -> std::io::Result<Option<(Scope, Node)>> {
        self.resolve_remote_path_mode(engine, path, false).await
    }

    pub(crate) async fn resolve_remote_path_cached(
        &self,
        engine: &Arc<Engine>,
        path: &str,
    ) -> std::io::Result<Option<(Scope, Node)>> {
        self.resolve_remote_path_mode(engine, path, true).await
    }

    pub(crate) async fn active_or_pending_write(
        &self,
        scope: Scope,
        remote_item: String,
        visible_item: String,
    ) -> std::io::Result<(bool, u64)> {
        self.writer
            .active_or_pending_write(scope, remote_item, visible_item)
            .await
            .map_err(|error| std::io::Error::from_raw_os_error(error.code()))
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    pub(crate) async fn register_test_open_handle(
        &self,
        node: Node,
        flags: i32,
    ) -> Arc<dyn Send + Sync> {
        let root = self.inner.view(1).unwrap();
        let view = self.inner.insert(&root, node.clone()).await.unwrap();
        let lease = if flags & libc::O_ACCMODE != libc::O_RDONLY {
            Some(self.writer.edit_lease(&self.inner, &view).await.unwrap())
        } else {
            Some(
                self.writer
                    .lease(&view.scope, &view.id, &self.inner.cancel)
                    .await
                    .unwrap(),
            )
        };
        self.writer
            .register_open(OpenFile {
                view,
                node,
                flags,
                _lease: lease,
                remote_reads: tokio_util::task::TaskTracker::new(),
                native_snapshot: std::sync::OnceLock::new(),
            })
            .unwrap()
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    pub(crate) async fn acquire_test_edit_lease(&self, node: Node) -> super::writeback::FileLease {
        let root = self.inner.view(1).unwrap();
        let view = self.inner.insert(&root, node).await.unwrap();
        self.writer.edit_lease(&self.inner, &view).await.unwrap()
    }

    async fn resolve_remote_path_mode(
        &self,
        engine: &Arc<Engine>,
        path: &str,
        cached: bool,
    ) -> std::io::Result<Option<(Scope, Node)>> {
        self.writer
            .refresh_projection()
            .await
            .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?;
        let lookup = if cached {
            VisiblePathLookup::BrowserCached
        } else {
            VisiblePathLookup::Browser
        };
        let mut remote_coordinates = false;
        let (scope, mut node) = self
            .resolve_path_with_origin(engine, path, lookup, None, &mut remote_coordinates)
            .await?;
        match self
            .writer
            .browser_remote_identity(
                scope.clone(),
                node.id.clone(),
                node.parent_id.clone(),
                remote_coordinates,
            )
            .await
        {
            Ok(None) => Ok(None),
            Ok(Some(target)) => {
                node.id = target.id;
                node.parent_id = target.parent_id;
                if let Some((etag, content_version)) = target.clean_remote_revision {
                    node.etag = etag;
                    node.content_version = content_version;
                }
                Ok(Some((scope, node)))
            }
            Err(Errno::ENOENT) => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "remote item not found",
            )),
            Err(error) => Err(std::io::Error::from_raw_os_error(error.code())),
        }
    }

    pub(crate) async fn resolve_unpin_path(
        &self,
        engine: &Arc<Engine>,
        path: &str,
    ) -> std::io::Result<(Scope, Node)> {
        self.resolve_path(engine, path, VisiblePathLookup::Unpin, None)
            .await
    }

    pub(crate) async fn resolve_pin_path(
        &self,
        engine: &Arc<Engine>,
        path: &str,
    ) -> std::io::Result<(Scope, Node)> {
        self.resolve_path(engine, path, VisiblePathLookup::Pin, None)
            .await
    }

    async fn resolve_path(
        &self,
        engine: &Arc<Engine>,
        path: &str,
        lookup: VisiblePathLookup,
        links: Option<&mut crate::item_access::ShortcutRoute>,
    ) -> std::io::Result<(Scope, Node)> {
        let mut remote_coordinates = false;
        self.resolve_path_with_origin(engine, path, lookup, links, &mut remote_coordinates)
            .await
    }

    async fn resolve_path_with_origin(
        &self,
        engine: &Arc<Engine>,
        path: &str,
        lookup: VisiblePathLookup,
        mut links: Option<&mut crate::item_access::ShortcutRoute>,
        remote_coordinates: &mut bool,
    ) -> std::io::Result<(Scope, Node)> {
        let cached = matches!(
            lookup,
            VisiblePathLookup::Cached | VisiblePathLookup::BrowserCached
        );
        if cached
            && (path.len() > 16384
                || path.starts_with('/')
                || path.split('/').count() > 128
                || path.split('/').any(|p| matches!(p, "." | "..")))
        {
            return Err(std::io::Error::other("invalid status path"));
        }
        fn unavailable(error: impl std::fmt::Display) -> std::io::Error {
            std::io::Error::other(error.to_string())
        }

        let mut scope = engine.scope(&engine.account.drive.id);
        let mut node = engine
            .status_node(&scope, &engine.account.root_id, cached)
            .await
            .map_err(unavailable)?;
        let mut in_package = node.package;
        let mut parents = Vec::new();
        for name in path.split('/').filter(|part| !part.is_empty()) {
            if let Some(target) = node.target.clone() {
                crate::engine::check_shortcut(&parents, &target)?;
                if let Some(route) = &mut links {
                    route.hops.push((scope.clone(), node.clone()));
                }
                scope = engine.scope(&target.collection);
                let (local, retained) =
                    self.writer
                        .reference_view(&scope, &target.item)
                        .map_err(|error| {
                            if error == Errno::ENOENT {
                                std::io::Error::new(
                                    std::io::ErrorKind::NotFound,
                                    "remote item not found",
                                )
                            } else {
                                std::io::Error::from_raw_os_error(error.code())
                            }
                        })?;
                if let Some(local_id) = local {
                    if let Some(local_node) = self
                        .writer
                        .node(&scope, &local_id)
                        .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?
                    {
                        node = local_node;
                    } else {
                        node = engine
                            .status_node(&scope, &target.item, cached)
                            .await
                            .map_err(unavailable)?;
                        node.id = local_id;
                    }
                } else if target.kind == Some(NodeKind::Folder) && retained {
                    node = match engine.status_node(&scope, &target.item, cached).await {
                        Ok(found) => found,
                        Err(_) => Node {
                            id: target.item.clone(),
                            parent_id: None,
                            name: node.name.clone(),
                            kind: NodeKind::Folder,
                            size: 0,
                            etag: None,
                            content_version: None,
                            modified_unix: 0,
                            target: None,
                            package: false,
                        },
                    };
                } else {
                    node = engine
                        .status_node(&scope, &target.item, cached)
                        .await
                        .map_err(unavailable)?;
                }
                crate::engine::check_link_target(&node)?;
                in_package = node.package;
            }
            if !parents.is_empty()
                && let Some(route) = &mut links
            {
                route.folders.push((scope.clone(), node.clone()));
            }
            let parent = node.id.clone();
            let provider_parent = self
                .writer
                .directory_identity(&scope, &parent)
                .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?;
            if parents.len() <= 128 {
                parents.push((
                    scope.collection.clone(),
                    provider_parent.clone().unwrap_or_else(|| parent.clone()),
                ));
            }
            node = if matches!(
                lookup,
                VisiblePathLookup::Browser | VisiblePathLookup::BrowserCached
            ) {
                let candidates = match provider_parent {
                    Some(provider_parent) => {
                        if lookup == VisiblePathLookup::BrowserCached {
                            let extra_ids = self
                                .writer
                                .overlay_remote_ids(&scope)
                                .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?;
                            engine
                                .cached_overlay_children(&scope, &provider_parent, name, extra_ids)
                                .await
                                .map_err(unavailable)?
                        } else if in_package {
                            engine
                                .browser_children(&scope, &provider_parent, true)
                                .await
                                .map_err(|err| {
                                    if err
                                        .downcast_ref::<std::io::Error>()
                                        .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
                                    {
                                        std::io::Error::new(
                                            std::io::ErrorKind::NotFound,
                                            "generated export is not cached",
                                        )
                                    } else {
                                        unavailable(err)
                                    }
                                })?
                        } else {
                            let extra_ids = self
                                .writer
                                .overlay_remote_ids(&scope)
                                .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?;
                            match engine
                                .try_cached_overlay_children(
                                    &scope,
                                    &provider_parent,
                                    name,
                                    extra_ids,
                                    engine.provider.unknown_directories_require_fetch(),
                                )
                                .await
                                .map_err(unavailable)?
                            {
                                Some(candidates) => candidates,
                                None => engine
                                    .status_children(&scope, &provider_parent, false)
                                    .await
                                    .map_err(unavailable)?,
                            }
                        }
                    }
                    None => Vec::new(),
                };
                self.writer
                    .overlay_child(&scope, &parent, name, candidates)
                    .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?
                    .ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::NotFound, "remote item not found")
                    })?
            } else {
                let children = match provider_parent {
                    Some(provider_parent) => engine
                        .status_children(&scope, &provider_parent, cached)
                        .await
                        .map_err(unavailable)?,
                    None => Vec::new(),
                };
                self.writer
                    .overlay(&scope, &parent, children)
                    .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?
                    .into_iter()
                    .find(|child| child.name == name)
                    .ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::NotFound, "remote item not found")
                    })?
            };
            in_package |= node.package;
        }
        if let Some(target) = node.target.clone() {
            *remote_coordinates = true;
            crate::engine::check_shortcut(&parents, &target)?;
            if let Some(route) = &mut links {
                route.selected = true;
                route.hops.push((scope.clone(), node.clone()));
            }
            scope = engine.scope(&target.collection);
            node = engine
                .status_node(&scope, &target.item, cached)
                .await
                .map_err(unavailable)?;
            crate::engine::check_link_target(&node)?;
        }
        if matches!(lookup, VisiblePathLookup::Pin | VisiblePathLookup::Unpin)
            && self
                .writer
                .pin_binding_pending(scope.clone(), node.id.clone())
                .await
                .map_err(|_| std::io::Error::other("could not check replacement status"))?
        {
            return Err(std::io::Error::other(
                "file replacement is awaiting confirmation",
            ));
        }
        if lookup == VisiblePathLookup::Pin {
            if let Some(bound) = self
                .writer
                .remote_binding(&scope, &node.id)
                .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?
            {
                node = Self::current_pin_binding(engine, &scope, bound)
                    .await
                    .map_err(unavailable)?;
            }
        } else if !matches!(
            lookup,
            VisiblePathLookup::Browser | VisiblePathLookup::BrowserCached
        ) && let Some(item) = self
            .writer
            .remote_identity(&scope, &node.id)
            .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?
        {
            node = engine
                .status_node(&scope, &item, cached)
                .await
                .map_err(unavailable)?;
        }
        if let Some(route) = links {
            route.canonicalize_directories(&scope, &mut node, |drive, id| {
                self.writer
                    .directory_identity(drive, id)
                    .map_err(|error| std::io::Error::from_raw_os_error(error.code()))?
                    .ok_or_else(|| {
                        std::io::Error::other("folder has no confirmed provider identity")
                    })
            })?;
        }
        Ok((scope, node))
    }

    async fn current_pin_binding(
        engine: &Arc<Engine>,
        scope: &Scope,
        bound: Node,
    ) -> Result<Node, ProviderError> {
        let same_location = |node: &Node| {
            node.id == bound.id
                && node.kind == bound.kind
                && node.parent_id == bound.parent_id
                && node.name == bound.name
        };
        if let Ok(indexed) = engine.status_node(scope, &bound.id, true).await
            && same_location(&indexed)
            && indexed.size == bound.size
            && indexed.content_revision() == bound.content_revision()
        {
            return Ok(indexed);
        }
        // The journal can acknowledge a move or upload before the indexed
        // Node catches up. Pin the latest exact ID, using the usual observation
        // ticket so the refresh cannot replace a concurrent newer index row.
        match engine.refresh_node(scope, &bound.id).await {
            Ok(node) if same_location(&node) => Ok(node),
            Ok(_) => Err(ProviderError::VersionChanged),
            // While offline, the exact acknowledged bytes might already be
            // cached. The stale indexed revision must never satisfy this pin.
            Err(ProviderError::Unavailable | ProviderError::Throttled(_)) => Ok(bound),
            Err(error) => Err(error),
        }
    }
}
impl CloudFs {
    pub(crate) fn write_control(&self) -> std::io::Result<WriteControl> {
        let writer = self
            .inner
            .writeback
            .clone()
            .ok_or_else(|| std::io::Error::other("filesystem is not writable"))?;
        Ok(WriteControl {
            inner: self.inner.clone(),
            writer,
            provider: None,
        })
    }
}
impl WriteControl {
    pub async fn maintain(&self) -> std::io::Result<bool> {
        self.writer
            .maintain(&self.inner.engine)
            .await
            .map_err(|_| std::io::Error::other("local namespace maintenance failed"))
    }
    pub async fn maintain_urgent(&self) -> std::io::Result<bool> {
        self.writer
            .maintain_urgent(&self.inner.engine)
            .await
            .map_err(|_| std::io::Error::other("local namespace maintenance failed"))
    }
    pub(crate) async fn publish_completed_package(&self) -> std::io::Result<bool> {
        self.writer
            .publish_completed_package(&self.inner.engine)
            .await
            .map_err(|_| std::io::Error::other("native package metadata refresh is pending"))
    }
    pub(crate) async fn publish_completed_native_trash(&self) -> std::io::Result<bool> {
        self.writer
            .publish_completed_native_trash(&self.inner.engine)
            .await
            .map_err(|_| std::io::Error::other("native Trash metadata refresh is pending"))
    }
    pub(crate) async fn native_trash_publication(
        &self,
        id: uuid::Uuid,
    ) -> std::io::Result<crate::journal::PackagePublicationStatus> {
        self.writer
            .native_trash_publication(id)
            .await
            .map_err(|_| std::io::Error::other("native Trash metadata publication is unavailable"))
    }
    pub async fn refresh_operation(&self, id: uuid::Uuid) -> std::io::Result<()> {
        self.writer
            .refresh_operation(id)
            .await
            .map_err(|_| std::io::Error::other("local namespace refresh failed"))?;
        self.inner.engine.changed.notify_waiters();
        Ok(())
    }
    /// Try the stuck changes again, where trying again is a sensible thing to
    /// do. See [`super::writeback::Writeback::retry_stuck`].
    pub async fn retry_stuck(&self) -> std::io::Result<(u64, u64)> {
        self.writer
            .retry_stuck()
            .await
            .map_err(|_| std::io::Error::other("the stuck changes could not be queued again"))
    }
    pub async fn discard_stuck(&self) -> std::io::Result<u64> {
        self.writer
            .discard_stuck()
            .await
            .map_err(|_| std::io::Error::other("could not discard the stuck changes"))
    }
    pub async fn working_recovery_list(
        &self,
        after: Option<uuid::Uuid>,
        limit: u32,
    ) -> std::io::Result<(Vec<crate::journal::WorkingRecovery>, Option<uuid::Uuid>)> {
        self.writer
            .working_recovery_list(after, limit)
            .await
            .map_err(|_| std::io::Error::other("working versions are unavailable"))
    }
    pub async fn working_export_source(
        &self,
        id: uuid::Uuid,
        generation: u64,
    ) -> std::io::Result<crate::journal::WorkingExportSource> {
        self.writer
            .working_export_source(id, generation)
            .await
            .map_err(|_| std::io::Error::other("the working version changed or is unavailable"))
    }
    pub async fn verify_working_export(
        &self,
        prepared: crate::journal::PreparedWorkingExport,
    ) -> std::io::Result<crate::journal::VerifiedWorkingExport> {
        self.writer
            .verify_working_export(prepared)
            .await
            .map_err(|_| std::io::Error::other("the working version changed while copying"))
    }
    pub async fn local_export_source(
        &self,
        id: uuid::Uuid,
    ) -> std::io::Result<crate::journal::LocalExportSource> {
        self.writer.local_export_source(id).await.map_err(|_| {
            std::io::Error::other("the saved generation is unavailable or cannot be exported")
        })
    }
    pub async fn stuck_changes(&self) -> std::io::Result<u64> {
        self.writer
            .stuck_changes()
            .await
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub async fn unconfirmed_changes(&self) -> std::io::Result<u64> {
        self.writer
            .unconfirmed_changes()
            .await
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub async fn failed_uploads(&self) -> std::io::Result<u64> {
        self.writer
            .failed_uploads()
            .await
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub async fn stuck_changes_named(
        &self,
        limit: usize,
    ) -> std::io::Result<Vec<(cirrove_core::Scope, crate::recent::StuckChange)>> {
        self.writer
            .stuck_changes_named(limit)
            .await
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub async fn failed_uploads_named(
        &self,
        limit: usize,
    ) -> std::io::Result<Vec<(cirrove_core::Scope, crate::recent::StuckChange)>> {
        self.writer
            .failed_uploads_named(limit)
            .await
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub async fn keep_both_plans(&self, limit: usize) -> std::io::Result<crate::recent::SavePlans> {
        self.writer
            .keep_both_plans(limit)
            .await
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub async fn keep_both(
        &self,
        plans: Vec<(uuid::Uuid, String, String)>,
        revision: Option<[u8; 32]>,
    ) -> std::io::Result<u64> {
        let kept = self
            .writer
            .keep_both(plans, revision)
            .await
            .map_err(|error| {
                std::io::Error::other(if error == Errno::ESTALE {
                    "saves changed, review the copies again"
                } else {
                    "local namespace is unavailable"
                })
            })?;
        self.inner.engine.changed.notify_waiters();
        Ok(kept)
    }
    pub async fn recent_local(
        &self,
        limit: usize,
    ) -> std::io::Result<Vec<(cirrove_core::Scope, crate::recent::LocalChange)>> {
        self.writer
            .recent_local(limit)
            .await
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub fn conflicts(&self) -> std::io::Result<Vec<crate::journal::NamespaceCollision>> {
        self.writer
            .conflicts()
            .map_err(|_| std::io::Error::other("local namespace is unavailable"))
    }
    pub fn pending(&self) -> usize {
        self.inner.edits.tasks.len()
    }
    pub fn freeze(&self) {
        self.inner.edits.close();
        self.inner.cancel.cancel();
    }
    pub async fn drain(&self) -> std::io::Result<()> {
        self.inner.edits.tasks.wait().await;
        // Keep the errno. Sealing fails for two unrelated reasons -- a working
        // file that would not fsync, or a publication that failed afterwards --
        // and collapsing both into one sentence cost a CI failure that could
        // not be told apart from the other.
        self.writer.seal_all().await.map_err(|error| {
            std::io::Error::other(format!(
                "some local edits could not be sealed; working bytes remain retained ({error:?})"
            ))
        })
    }
    pub fn wake(&self) -> Arc<tokio::sync::Notify> {
        self.writer.wake.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn frozen_admission_waits_for_the_last_accepted_edit() {
        let gate = EditAdmission::new();
        let first = gate.admit().expect("admission");
        let second = gate.admit().expect("admission");
        gate.close();
        assert!(gate.admit().is_err());
        drop(first);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), gate.tasks.wait())
                .await
                .is_err()
        );
        drop(second);
        tokio::time::timeout(Duration::from_secs(1), gate.tasks.wait())
            .await
            .expect("drained");
        assert!(gate.admit().is_err());
    }
}

mod native_replace;
