//! Status rendering must never hydrate generated exports or ask a provider.
use super::*;

impl Engine {
    pub(crate) async fn status_node(
        self: &Arc<Self>,
        scope: &Scope,
        id: &str,
        cached: bool,
    ) -> Result<Node> {
        if !cached {
            return Ok(self.node(scope, id).await?);
        }
        self.check_scope(scope)?;
        let (db, scope, id) = (self.db.clone(), scope.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || Store::open(db)?.node(&scope, &id))
            .await??
            .ok_or_else(|| anyhow::anyhow!("metadata is not indexed"))
    }

    pub(crate) async fn status_children(
        self: &Arc<Self>,
        scope: &Scope,
        id: &str,
        cached: bool,
    ) -> Result<Vec<Node>> {
        if !cached {
            return Ok(self.children(scope, id).await?);
        }
        self.check_scope(scope)?;
        let (db, scope, id) = (self.db.clone(), scope.clone(), id.to_owned());
        // Writable projection needs a complete input view. Refuse exceptionally
        // large views instead of allocating an unbounded directory for a badge.
        tokio::task::spawn_blocking(move || -> Result<Vec<Node>> {
            let store = Store::open(db)?;
            let mut nodes = Vec::new();
            let known = store.visit_children(&scope, &id, |node| {
                if nodes.len() == 10_000 {
                    return Err(cirrove_store::StoreError::DirectoryLimit);
                }
                nodes.push(node);
                Ok(())
            })?;
            anyhow::ensure!(known, "metadata is not indexed");
            Ok(nodes)
        })
        .await?
    }

    pub(crate) async fn try_cached_overlay_children(
        self: &Arc<Self>,
        scope: &Scope,
        id: &str,
        name: &str,
        extra_ids: Vec<String>,
        require_snapshot: bool,
    ) -> Result<Option<Vec<Node>>> {
        self.check_scope(scope)?;
        let (db, s, p, n) = (
            self.db.clone(),
            scope.clone(),
            id.to_owned(),
            name.to_owned(),
        );
        let nodes = tokio::task::spawn_blocking(move || -> Result<Option<Vec<Node>>> {
            let store = Store::open(db)?;
            Ok(store.children_for_overlay(&s, &p, &n, &extra_ids, require_snapshot)?)
        })
        .await??;
        Ok(nodes)
    }

    pub(crate) async fn cached_overlay_children(
        self: &Arc<Self>,
        scope: &Scope,
        id: &str,
        name: &str,
        extra_ids: Vec<String>,
    ) -> Result<Vec<Node>> {
        let require_snapshot = self.provider.unknown_directories_require_fetch();
        self.try_cached_overlay_children(scope, id, name, extra_ids, require_snapshot)
            .await?
            .ok_or_else(|| anyhow::anyhow!("metadata is not indexed"))
    }

    pub(crate) async fn cached_path_states(
        self: &Arc<Self>,
        paths: &[String],
    ) -> Result<Vec<crate::PathState>> {
        let (db, root, scope, paths) = (
            self.db.clone(),
            self.account.root_id.clone(),
            self.scope(&self.account.drive.id),
            paths.to_vec(),
        );
        let resolved = tokio::task::spawn_blocking(move || -> Result<Vec<PathResolution>> {
            let store = Store::open(db)?;
            Ok(paths
                .into_iter()
                .map(|path| {
                    let result = cached_resolve(&store, scope.clone(), &root, &path)
                        .map_err(|_| "metadata is not indexed".to_string());
                    (path, result)
                })
                .collect())
        })
        .await??;
        self.path_states_resolved_mode(resolved, true).await
    }

    /// Resolve children for `item-web-url` without materializing generated
    /// format exports or running first-open package refreshes on cached items.
    pub(crate) async fn browser_children(
        self: &Arc<Self>,
        scope: &Scope,
        id: &str,
        in_package: bool,
    ) -> Result<Vec<Node>> {
        if !in_package {
            return self.status_children(scope, id, false).await;
        }
        if let Ok(nodes) = self.status_children(scope, id, true).await {
            return Ok(nodes);
        }
        // Browser actions must never materialize an export or a cold iWork
        // package. iCloud only provides the Drive landing page.
        if id.starts_with("cirrove_format_") || self.provider.provider_id() == "icloud" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "package contents are not cached",
            )
            .into());
        }
        Ok(self.children(scope, id).await?)
    }

    pub(crate) async fn resolve_browser_path(
        self: &Arc<Self>,
        path: &str,
    ) -> Result<(Scope, Node)> {
        let mut scope = self.scope(&self.account.drive.id);
        let mut node = self.node(&scope, &self.account.root_id).await?;
        let mut in_package = node.package;
        let mut parents = Vec::new();
        for name in path.split('/').filter(|s| !s.is_empty()) {
            if let Some(target) = node.target.clone() {
                crate::engine::check_shortcut(&parents, &target)?;
                scope = self.scope(&target.collection);
                node = self.node(&scope, &target.item).await?;
                crate::engine::check_link_target(&node)?;
                in_package = node.package;
            }
            crate::engine::remember_parent(&mut parents, &scope, &node);
            node = if in_package {
                self.browser_children(&scope, &node.id, true)
                    .await?
                    .into_iter()
                    .find(|child| child.name == name)
                    .ok_or(ProviderError::NotFound)?
            } else {
                self.child(&scope, &node.id, name).await?
            };
            in_package |= node.package;
        }
        if !in_package && let Some(target) = node.target.clone() {
            crate::engine::check_shortcut(&parents, &target)?;
            scope = self.scope(&target.collection);
            node = self.node(&scope, &target.item).await?;
            crate::engine::check_link_target(&node)?;
        }
        Ok((scope, node))
    }

    pub(crate) async fn resolve_cached_browser_path(
        self: &Arc<Self>,
        path: &str,
    ) -> Result<(Scope, Node)> {
        let (db, root, scope, path, require_snapshot) = (
            self.db.clone(),
            self.account.root_id.clone(),
            self.scope(&self.account.drive.id),
            path.to_owned(),
            self.provider.unknown_directories_require_fetch(),
        );
        tokio::task::spawn_blocking(move || -> Result<(Scope, Node)> {
            let store = Store::open(db)?;
            cached_browser_resolve(&store, scope, &root, &path, require_snapshot)
        })
        .await?
    }
}
fn cached_browser_resolve(
    store: &Store,
    mut scope: Scope,
    root: &str,
    path: &str,
    require_snapshot: bool,
) -> Result<(Scope, Node)> {
    anyhow::ensure!(
        path.len() <= 16384
            && !path.starts_with('/')
            && path.split('/').count() <= 128
            && !path.split('/').any(|p| matches!(p, "." | "..")),
        "invalid path"
    );
    let unindexed = || anyhow::anyhow!("metadata is not indexed");
    let mut node = store.node(&scope, root)?.ok_or_else(unindexed)?;
    let mut parents = Vec::new();
    for name in path.split('/').filter(|s| !s.is_empty()) {
        if let Some(target) = &node.target {
            crate::engine::check_shortcut(&parents, target)?;
            scope.collection = target.collection.clone();
            node = store.node(&scope, &target.item)?.ok_or_else(unindexed)?;
            crate::engine::check_link_target(&node)?;
        }
        crate::engine::remember_parent(&mut parents, &scope, &node);
        let child = if require_snapshot {
            store.child_from_snapshot(&scope, &node.id, name)?
        } else {
            store.child(&scope, &node.id, name)?
        };
        node = child
            .ok_or_else(unindexed)?
            .ok_or(ProviderError::NotFound)?;
    }
    if let Some(target) = &node.target {
        crate::engine::check_shortcut(&parents, target)?;
        scope.collection = target.collection.clone();
        node = store.node(&scope, &target.item)?.ok_or_else(unindexed)?;
        crate::engine::check_link_target(&node)?;
    }
    Ok((scope, node))
}
fn cached_resolve(
    store: &Store,
    mut scope: Scope,
    root: &str,
    path: &str,
) -> Result<(Scope, Node)> {
    anyhow::ensure!(
        path.len() <= 16384
            && !path.starts_with('/')
            && path.split('/').count() <= 128
            && !path.split('/').any(|p| matches!(p, "." | "..")),
        "invalid path"
    );
    let missing = || anyhow::anyhow!("metadata is not indexed");
    let mut node = store.node(&scope, root)?.ok_or_else(missing)?;
    let mut parents = Vec::new();
    for name in path.split('/').filter(|s| !s.is_empty()) {
        if let Some(target) = &node.target {
            crate::engine::check_shortcut(&parents, target)?;
            scope.collection = target.collection.clone();
            node = store.node(&scope, &target.item)?.ok_or_else(missing)?;
            crate::engine::check_link_target(&node)?;
        }
        crate::engine::remember_parent(&mut parents, &scope, &node);
        node = store
            .child(&scope, &node.id, name)?
            .flatten()
            .ok_or_else(missing)?;
    }
    if let Some(target) = &node.target {
        crate::engine::check_shortcut(&parents, target)?;
        scope.collection = target.collection.clone();
        node = store.node(&scope, &target.item)?.ok_or_else(missing)?;
        crate::engine::check_link_target(&node)?;
    }
    Ok((scope, node))
}

#[cfg(test)]
mod tests;
