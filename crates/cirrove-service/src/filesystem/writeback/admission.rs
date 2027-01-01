//! Representation admission binds a metadata-only provider check to the exact
//! journal identity observed before it. No journal or projection lock crosses IO.
use super::*;

#[derive(Clone, PartialEq)]
struct Binding {
    id: Uuid,
    revision: u64,
    remote_owned: bool,
    remote: Option<Node>,
    unlinked: bool,
}
impl From<&NamespaceObject> for Binding {
    fn from(object: &NamespaceObject) -> Self {
        Self {
            id: object.id,
            revision: object.revision,
            remote_owned: object.remote_owned,
            remote: object.remote.clone(),
            unlinked: object.unlinked,
        }
    }
}
#[derive(Clone)]
pub(in crate::filesystem) struct WriteAdmission {
    scope: Scope,
    item: String,
    binding: Option<Binding>,
    checked_target: Option<Option<String>>,
    // A remote source and its parent can report rights independently.
    pub(super) check_rename_parent: bool,
}
fn object(
    journal: &UploadJournal,
    scope: &Scope,
    item: &str,
) -> crate::journal::Result<Option<NamespaceObject>> {
    if let Some(local) = journal.namespace_by_local(scope, item)? {
        return Ok(Some(local));
    }
    journal.namespace_by_remote(scope, item)
}
// A kernel ESTALE retry may reuse the old lookup view after a local rename.
// A fresh admission snapshot alone would then legitimize that stale pathname.
// Compare lookup location only while the journal owns the visible namespace;
// remote-following nodes may legitimately refresh their provider metadata.
fn check_pathname(
    journal: &UploadJournal,
    scope: &Scope,
    known: Option<&NamespaceObject>,
    pathname: Option<&Node>,
) -> crate::journal::Result<()> {
    let (Some(known), Some(pathname)) = (known, pathname) else {
        return Ok(());
    };
    if known.follows_remote {
        return Ok(());
    }
    let canonical_parent = |parent: &Option<String>| -> crate::journal::Result<Option<String>> {
        parent
            .as_ref()
            .map(|id| Ok(object(journal, scope, id)?.map_or_else(|| id.clone(), |p| p.node.id)))
            .transpose()
    };
    if known.node.name != pathname.name
        || canonical_parent(&known.node.parent_id)? != canonical_parent(&pathname.parent_id)?
    {
        return Err(JournalError::Stale);
    }
    Ok(())
}
impl WriteAdmission {
    pub(super) fn materialized(object: &NamespaceObject) -> Self {
        Self {
            scope: object.scope.clone(),
            item: object.node.id.clone(),
            binding: Some(Binding::from(object)),
            checked_target: None,
            check_rename_parent: false,
        }
    }
    pub(super) fn recheck(&self, journal: &UploadJournal) -> crate::journal::Result<()> {
        let current = object(journal, &self.scope, &self.item)?;
        if current.as_ref().map(Binding::from) != self.binding {
            return Err(JournalError::Stale);
        }
        if let Some(expected) = &self.checked_target {
            let actual = match &current {
                Some(known) => journal.target_remote_id(known)?,
                None => Some(self.item.clone()),
            };
            if &actual != expected {
                return Err(JournalError::Stale);
            }
        }
        Ok(())
    }
}
pub(super) enum RequiredRight {
    Add,
    Edit,
    Relocate,
    Delete,
}

impl Writeback {
    pub(in crate::filesystem) async fn admit_creation(
        &self,
        inner: &Inner,
        parent: &View,
    ) -> Result<Option<WriteAdmission>> {
        self.check_right(
            inner,
            &parent.scope,
            &parent.id,
            &NodeKind::Folder,
            RequiredRight::Add,
        )
        .await
    }

    fn acquire_view_edit_guard(&self, inner: &Inner, view: &View) -> Result<EditLeaseGuard> {
        let mut keys = vec![key(&view.scope, &view.id)];
        if let Ok(Some(route)) = inner.native_route(view) {
            keys.push(key(&route.source.scope, &route.source.id));
        }
        {
            let p = self.projection.lock().map_err(|_| Errno::EIO)?;
            let seed_len = keys.len();
            for idx in 0..seed_len {
                let candidate = keys[idx].clone();
                for obj_id in [
                    p.local_identities.get(&candidate).copied(),
                    p.remote_bindings.get(&candidate).copied(),
                ]
                .into_iter()
                .flatten()
                {
                    if let Some(obj) = p.objects.get(&obj_id) {
                        keys.push(key(&obj.scope, &obj.node.id));
                        if let Some(remote) = &obj.remote {
                            keys.push(key(&obj.scope, &remote.id));
                        }
                        if let Some(role) = &obj.native_archive
                            && let Some(owner) = p.objects.get(&role.source_owner)
                        {
                            keys.push(key(&owner.scope, &owner.node.id));
                            if let Some(remote) = &owner.remote {
                                keys.push(key(&owner.scope, &remote.id));
                            }
                        }
                        if let Some(local) = p.native_local.get(&obj.id)
                            && let Some(owner) = p.objects.get(&local.source_owner)
                        {
                            keys.push(key(&owner.scope, &owner.node.id));
                            if let Some(remote) = &owner.remote {
                                keys.push(key(&owner.scope, &remote.id));
                            }
                        }
                    }
                }
            }
        }
        self.register_active_edit_keys(keys)
    }

    /// Check before taking the handoff lease. The lease keeps the binding
    /// stable against remote publication after the journal recheck.
    pub(in crate::filesystem) async fn edit_lease(
        &self,
        inner: &Inner,
        view: &View,
    ) -> Result<FileLease> {
        view.check_write_route()?;
        let edit_guard = self.acquire_view_edit_guard(inner, view)?;
        let check = self
            .check_right(
                inner,
                &view.scope,
                &view.id,
                &view.kind,
                RequiredRight::Edit,
            )
            .await?;
        let lease = self
            .lease_with_edit(&view.scope, &view.id, &inner.cancel, Some(edit_guard))
            .await?;
        if let Some(check) = check {
            self.local(move |j| check.recheck(j)).await?;
        }
        Ok(lease)
    }

    /// Consult the remote identity behind the projection. Never reuse
    /// a shortcut's own rights or cache a successful observation.
    pub(super) async fn check_right(
        &self,
        inner: &Inner,
        scope: &Scope,
        item: &str,
        kind: &NodeKind,
        right: RequiredRight,
    ) -> Result<Option<WriteAdmission>> {
        let engine = &inner.engine;
        let cancel = &inner.cancel;
        if scope.provider != cirrove_onedrive::PROVIDER_ID
            || !matches!(
                engine.account.drive.drive_type.as_str(),
                "business" | "documentLibrary"
            )
        {
            return Ok(None);
        }
        let scope = scope.clone();
        engine.check_scope(&scope).map_err(|e| errno(&e))?;
        let item = item.to_string();
        let expected = kind.clone();
        let mut admission = self
            .local(move |j| {
                let known = object(j, &scope, &item)?;
                if known
                    .as_ref()
                    .is_some_and(|o| o.unlinked || o.node.kind != expected)
                {
                    return Err(JournalError::Stale);
                }
                let target = match &known {
                    Some(known) => j.target_remote_id(known)?,
                    None => Some(item.clone()),
                };
                Ok(WriteAdmission {
                    scope,
                    item,
                    binding: known.as_ref().map(Binding::from),
                    checked_target: Some(target),
                    check_rename_parent: false,
                })
            })
            .await?;
        let Some(id) = admission.checked_target.as_ref().and_then(Option::as_deref) else {
            // A new local object has no provider identity yet.
            return Ok(Some(admission));
        };
        let deadline = crate::item_access::check_deadline();
        let request = engine.provider.access_metadata(
            &admission.scope,
            id,
            &engine.account.identity.tenant_id,
            cancel,
        );
        let observed = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(Errno::ENODEV),
            result = tokio::time::timeout_at(deadline, request) => result,
        };
        match observed {
            // Preserve offline edits. This is local admission only. The worker
            // still checks the remote target before dispatch.
            Err(_) | Ok(Err(ProviderError::Unavailable)) => {}
            Ok(Err(ProviderError::Throttled(_))) => return Ok(Some(admission)),
            Ok(Err(error)) => return Err(errno(&error)),
            Ok(Ok((node, state))) => {
                if node.id != *id || node.kind != *kind || node.package || node.target.is_some() {
                    return Err(Errno::ESTALE);
                }
                // Even an Edit grant can coexist with another user's checkout.
                // Keep reads available without staging an undeliverable edit.
                if matches!(
                    state.checkout,
                    cirrove_core::CheckoutState::CheckedOut {
                        holder_matches: false
                    }
                ) {
                    return Err(Errno::EACCES);
                }
                if state.item_rights.is_some_and(|rights| match right {
                    RequiredRight::Add => !rights.add,
                    RequiredRight::Edit => !rights.edit,
                    RequiredRight::Relocate => !rights.edit || !rights.delete,
                    RequiredRight::Delete => !rights.delete,
                }) {
                    return Err(Errno::EACCES);
                }
                // A parent's own label says nothing about adding children.
                // Share the metadata deadline and preserve offline staging
                // for unknown policy. Dispatch checks the policy again.
                if !matches!(right, RequiredRight::Add) {
                    let request = engine.provider.item_retention(
                        &admission.scope,
                        id,
                        &engine.account.identity.tenant_id,
                        cancel,
                    );
                    let observed = tokio::select! { biased;
                        _ = cancel.cancelled() => return Err(Errno::ENODEV),
                        result = tokio::time::timeout_at(deadline, request) => result,
                    };
                    if let Ok(Ok(policy)) = observed {
                        let allowed = match right {
                            RequiredRight::Edit => policy.content_update_allowed,
                            RequiredRight::Relocate => policy.metadata_update_allowed,
                            RequiredRight::Delete => policy.delete_allowed,
                            RequiredRight::Add => None,
                        };
                        if allowed == Some(false) {
                            return Err(Errno::EACCES);
                        }
                    }
                }
            }
        }
        // A source outage does not imply a parent outage. Still ask
        // the folder about Add unless Graph asked us to back off.
        admission.check_rename_parent = matches!(right, RequiredRight::Relocate);
        Ok(Some(admission))
    }

    pub(super) async fn admit_write(
        &self,
        engine: &Engine,
        scope: &Scope,
        node: &Node,
        operation: WriteTargetOperation,
        cancel: &CancellationToken,
    ) -> Result<WriteAdmission> {
        self.admit_write_path(engine, scope, node, None, operation, cancel)
            .await
    }
    pub(super) async fn admit_write_path(
        &self,
        engine: &Engine,
        scope: &Scope,
        node: &Node,
        pathname: Option<Node>,
        operation: WriteTargetOperation,
        cancel: &CancellationToken,
    ) -> Result<WriteAdmission> {
        let scope = scope.clone();
        let node = node.clone();
        let (admission, remote) = self
            .local(move |journal| {
                let known = object(journal, &scope, &node.id)?;
                if known
                    .as_ref()
                    .is_some_and(|o| o.unlinked || !o.remote_owned)
                {
                    return Err(JournalError::Stale);
                }
                check_pathname(journal, &scope, known.as_ref(), pathname.as_ref())?;
                let remote = match &known {
                    Some(known) if known.follows_remote => {
                        let mut fresh = node.clone();
                        fresh.id = known
                            .remote
                            .as_ref()
                            .ok_or(JournalError::Corrupt)?
                            .id
                            .clone();
                        if let Some(parent) = &fresh.parent_id {
                            fresh.parent_id = Some(journal.provider_parent(&scope, parent)?);
                        }
                        Some(fresh)
                    }
                    Some(known) => known.remote.clone(),
                    None => {
                        let mut fresh = node.clone();
                        if let Some(parent) = &fresh.parent_id {
                            fresh.parent_id = Some(journal.provider_parent(&scope, parent)?);
                        }
                        Some(fresh)
                    }
                };
                // Only a journal-owned object with no remote backing is exempt.
                // An unknown/local-looking string must still reach provider validation.
                let admission = WriteAdmission {
                    scope,
                    item: node.id,
                    binding: known.as_ref().map(Binding::from),
                    checked_target: None,
                    check_rename_parent: false,
                };
                Ok((admission, remote))
            })
            .await?;
        if let Some(remote) = remote {
            tokio::select! { biased;
                _ = cancel.cancelled() => return Err(Errno::ENODEV),
                result = tokio::time::timeout(
                    std::time::Duration::from_secs(60),
                    engine.provider.validate_write_target_for(&admission.scope, &remote, operation, cancel),
                ) => result.map_err(|_| Errno::ETIMEDOUT)?.map_err(|e| errno(&e))?,
            }
        }
        Ok(admission)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn stale_lookup_location_is_refused_even_before_a_new_admission_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let scope = Scope {
            account: "fixture".into(),
            provider: "fixture".into(),
            collection: "drive".into(),
        };
        let mut journal =
            UploadJournal::open(&temp.path().join("journal"), &scope.account, 1024 * 1024).unwrap();
        let parent = Node {
            id: "parent".into(),
            parent_id: Some("root".into()),
            name: "Folder".into(),
            kind: NodeKind::Folder,
            size: 0,
            modified_unix: 0,
            etag: Some("p1".into()),
            content_version: None,
            target: None,
            package: false,
        };
        // Observing a pre-existing folder preserves its remote item ID. Create
        // and acknowledge one through the journal to establish a real local
        // directory ID bound to the distinct provider ID "parent".
        let local_parent = journal
            .create_namespace_directory(scope.clone(), "root".into(), "Folder".into())
            .unwrap();
        let creation = journal.claim_mutation().unwrap().unwrap();
        journal
            .acknowledge_mutation(
                creation.id,
                creation.attempt.unwrap(),
                cirrove_core::mutation::MutationReceipt::Upsert(parent),
            )
            .unwrap();
        let parent = journal.namespace_object(local_parent.id).unwrap();
        assert_ne!(parent.node.id, "parent");
        assert_eq!(parent.remote.as_ref().unwrap().id, "parent");
        let lookup = Node {
            id: "source".into(),
            parent_id: Some("parent".into()),
            name: "source.txt".into(),
            kind: NodeKind::File,
            size: 3,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: Some("v1".into()),
            target: None,
            package: false,
        };
        let original = journal
            .observe_namespace_file(scope.clone(), lookup.clone())
            .unwrap();
        assert_ne!(
            original.node.parent_id, lookup.parent_id,
            "exercise remote-to-local parent normalization"
        );
        check_pathname(&journal, &scope, Some(&original), Some(&lookup)).unwrap();
        journal
            .relocate_namespace_item(
                original.id,
                original.revision,
                parent.node.id,
                "raced.txt".into(),
            )
            .unwrap();
        let changed = journal.namespace_object(original.id).unwrap();
        assert!(
            matches!(
                check_pathname(&journal, &scope, Some(&changed), Some(&lookup)),
                Err(JournalError::Stale)
            ),
            "an already-stale lookup was admitted with a fresh journal snapshot"
        );
        check_pathname(&journal, &scope, Some(&changed), Some(&changed.node)).unwrap();
        // Content metadata refresh alone is not a pathname change.
        let mut refreshed = changed.node.clone();
        refreshed.etag = Some("v2".into());
        refreshed.content_version = Some("v2".into());
        refreshed.size = 5;
        check_pathname(&journal, &scope, Some(&changed), Some(&refreshed)).unwrap();
        // A file shortcut follows its target identity, not its target's old name.
        check_pathname(&journal, &scope, Some(&changed), None).unwrap();
        // A remote-following clean object may receive a genuine remote rename.
        let mut remote = changed;
        remote.follows_remote = true;
        check_pathname(&journal, &scope, Some(&remote), Some(&lookup)).unwrap();
    }

    #[test]
    fn pending_replacement_lineage_resolves_destination_remote_identity() {
        let temp = tempfile::tempdir().unwrap();
        let scope = Scope {
            account: "fixture".into(),
            provider: "fixture".into(),
            collection: "drive".into(),
        };
        let mut journal =
            UploadJournal::open(&temp.path().join("journal"), &scope.account, 1024 * 1024).unwrap();
        let remote_file = |id: &str, name: &str| Node {
            id: id.into(),
            parent_id: Some("root".into()),
            name: name.into(),
            kind: NodeKind::File,
            size: 3,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: Some("v1".into()),
            target: None,
            package: false,
        };
        let source = journal
            .observe_namespace_file(scope.clone(), remote_file("source", "source.txt"))
            .unwrap();
        let target = journal
            .observe_namespace_file(scope.clone(), remote_file("target", "document.txt"))
            .unwrap();
        let second_target = journal
            .observe_namespace_file(scope.clone(), remote_file("target-2", "second.txt"))
            .unwrap();
        assert_eq!(
            journal.target_remote_id(&source).unwrap().as_deref(),
            Some("source")
        );
        journal
            .replace_namespace_file(
                source.id,
                source.revision,
                target.id,
                target.revision,
                false,
            )
            .unwrap();
        let replaced = journal.namespace_object(source.id).unwrap();
        assert_eq!(
            replaced.remote.as_ref().map(|n| n.id.as_str()),
            Some("source")
        );
        assert_eq!(
            journal.target_remote_id(&replaced).unwrap().as_deref(),
            Some("target")
        );

        // Chaining a second replacement onto another document shifts the target.
        journal
            .replace_namespace_file(
                replaced.id,
                replaced.revision,
                second_target.id,
                second_target.revision,
                false,
            )
            .unwrap();
        let retargeted = journal.namespace_object(source.id).unwrap();
        assert_eq!(
            journal.target_remote_id(&retargeted).unwrap().as_deref(),
            Some("target-2")
        );

        // A brand-new local temporary file has no remote identity until it replaces a remote target.
        let draft = journal
            .create_working(
                scope.clone(),
                Node {
                    id: String::new(),
                    parent_id: Some("root".into()),
                    name: ".draft".into(),
                    kind: NodeKind::File,
                    size: 0,
                    modified_unix: 0,
                    etag: None,
                    content_version: None,
                    target: None,
                    package: false,
                },
                true,
                &b""[..],
            )
            .unwrap();
        journal.write_working(draft.id, 0, b"next").unwrap();
        journal.seal_working(draft.id).unwrap();
        journal
            .relocate_working(draft.id, "root".into(), ".draft-renamed".into())
            .unwrap();
        let draft_obj = journal
            .namespace_by_local(&scope, &draft.node.id)
            .unwrap()
            .unwrap();
        assert_eq!(journal.target_remote_id(&draft_obj).unwrap(), None);

        journal
            .replace_namespace_file(
                draft_obj.id,
                draft_obj.revision,
                retargeted.id,
                retargeted.revision,
                false,
            )
            .unwrap();
        let chained = journal.namespace_object(draft_obj.id).unwrap();
        assert!(chained.remote.is_none());
        assert_eq!(
            journal.target_remote_id(&chained).unwrap().as_deref(),
            Some("target-2")
        );

        // Subsequent in-place save and rename preserve the resolved destination target.
        journal.write_working(draft.id, 0, b"updated").unwrap();
        journal.seal_working(draft.id).unwrap();
        journal
            .relocate_working(draft.id, "root".into(), "renamed-second.txt".into())
            .unwrap();
        let relocated = journal.namespace_object(draft_obj.id).unwrap();
        assert_eq!(
            journal.target_remote_id(&relocated).unwrap().as_deref(),
            Some("target-2")
        );
    }
}
