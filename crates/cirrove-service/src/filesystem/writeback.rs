//! Experimental local edit projection. Network hydration never holds the journal
//! or namespace mutex. Ordinary daemon mounts do not construct this layer yet.
mod admission;
use admission::{RequiredRight, WriteAdmission};
mod ancestry;
mod handoff;
mod native_abandon;
mod native_atomic;
mod native_backup;
pub(super) mod native_edit;
mod native_import;
mod native_retirement;
mod native_trash;
mod native_trash_publication;
mod package_publication;
mod publication;
mod replacement;
mod sealing;
mod unlinked;
use super::*;
use crate::journal::{
    JournalError, NamespaceCollision, NamespaceObject, RetainedAncestors, UploadJournal,
    WorkingFile, project_retained_namespace,
};
use cirrove_core::WriteTargetOperation;
use handoff::EditLeaseGuard;
pub(super) use handoff::FileLease;
use std::sync::Weak;
pub(super) use unlinked::ReadSource;
use uuid::Uuid;

type Result<T> = std::result::Result<T, Errno>;
type EditKey = (String, String, String, String);

pub(super) struct Writeback {
    journal: Arc<Mutex<UploadJournal>>,
    refusals: Arc<crate::journal::SaveRefusals>,
    pub wake: Arc<tokio::sync::Notify>,
    projection: Arc<Mutex<Projection>>,
    hydrating: Mutex<HashMap<EditKey, Weak<tokio::sync::Mutex<()>>>>,
    sealing: sealing::Sealing,
    activity: Mutex<HashMap<EditKey, Weak<tokio::sync::RwLock<()>>>>,
    active_edits: Arc<Mutex<HashMap<EditKey, usize>>>,
    native_retirement: Arc<tokio::sync::Semaphore>,
    maintenance_cursor: Mutex<Option<Uuid>>,
    preserving_cursor: Mutex<u64>,
    maintenance_retries: Mutex<HashMap<Uuid, (u32, tokio::time::Instant)>>,
    provider: std::sync::OnceLock<Arc<dyn cirrove_core::mutation::MutationProvider>>,
    checkpoints: std::sync::OnceLock<Arc<dyn cirrove_auth::CredentialVault>>,
}
#[derive(Default)]
struct Projection {
    frontier: u64,
    ancestry: std::cell::OnceCell<RetainedAncestors>,
    objects: HashMap<Uuid, NamespaceObject>,
    native_archives: HashMap<Uuid, Uuid>,
    native_local: HashMap<Uuid, crate::journal::NativeLocalStream>,
    native_readers:
        HashMap<cirrove_core::reads::ReadIdentity, Weak<dyn cirrove_core::reads::ReadSession>>,
    local_identities: HashMap<EditKey, Uuid>,
    remote_bindings: HashMap<EditKey, Uuid>,
    files: HashMap<Uuid, WorkingFile>,
    conflicts: HashMap<EditKey, Vec<NamespaceCollision>>,
    streams: HashMap<EditKey, Vec<Weak<OpenFile>>>,
}
impl Projection {
    // A journal snapshot is published atomically, in revision order. A delayed
    // save callback cannot undo a newer rename or its confirmed remote alias.
    fn validate_snapshot(
        &self,
        object: &NamespaceObject,
        working: Option<&WorkingFile>,
        local: Option<&crate::journal::NativeLocalStream>,
    ) -> Result<bool> {
        let retired = object
            .native_archive
            .as_ref()
            .is_some_and(|role| role.retired);
        if retired && (!object.valid_retired_native_archive() || working.is_some()) {
            return Err(Errno::EIO);
        }
        if working.is_some_and(|file| file.native)
            != ((object.native_archive.is_some() && !retired) || local.is_some())
        {
            return Err(Errno::EIO);
        }
        if object.native_archive.is_some() && !retired {
            if !working.is_some_and(|file| object.valid_native_archive_shape(file)) {
                return Err(Errno::EIO);
            }
        } else if let Some(local) = local {
            if object.remote_owned
                || object.remote.is_some()
                || object.latest.is_some()
                || object.follows_remote
                || (!local.backup && object.unlinked != local.detached)
                || (local.backup && !local.detached)
                || object.node.kind != NodeKind::File
                || object.node.package
                || object.node.target.is_some()
                || object.working_file != Some(object.id)
                || object.node.id != format!("local-native-archive-{}", object.id)
            {
                return Err(Errno::EIO);
            }
        } else if !object.remote_owned && !object.unlinked {
            return Err(Errno::EIO);
        }
        if local.is_some() && object.native_archive.is_some() {
            return Err(Errno::EIO);
        }
        if object.follows_remote
            && (object.unlinked
                || object.working_file.is_some()
                || object.latest.is_some()
                || object.remote.is_none()
                || !object.remote_owned)
        {
            return Err(Errno::EIO);
        }
        let identity = key(&object.scope, &object.node.id);
        if let Some(old) = self.objects.get(&object.id) {
            if old.scope != object.scope
                || old.node.id != object.node.id
                || old.names != object.names
                || !self.valid_native_transition(old, object, local)
            {
                return Err(Errno::EIO);
            }
            if old.revision >= object.revision {
                return Ok(false);
            }
        }
        if self
            .local_identities
            .get(&identity)
            .is_some_and(|id| *id != object.id)
        {
            return Err(Errno::EIO);
        }
        match &working {
            Some(file)
                if object.working_file == Some(file.id)
                    && file.scope == object.scope
                    && file.node.id == object.node.id
                    && file.unlinked == object.unlinked
                    && file.node == object.node => {}
            None if object.working_file.is_none() => {}
            _ => return Err(Errno::EIO),
        }
        Ok(true)
    }
    fn validate_merge(
        &self,
        object: &NamespaceObject,
        working: Option<&WorkingFile>,
    ) -> Result<bool> {
        if !self.validate_snapshot(object, working, None)? {
            return Ok(false);
        }
        if let Some(role) = &object.native_archive {
            let owner = self.objects.get(&role.source_owner).ok_or(Errno::EIO)?;
            if !object.valid_native_archive_owner(owner)
                || self
                    .native_archives
                    .get(&role.source_owner)
                    .is_some_and(|id| *id != object.id)
            {
                return Err(Errno::EIO);
            }
        }
        if object.remote_owned
            && object.remote.as_ref().is_some_and(|remote| {
                self.remote_bindings
                    .get(&key(&object.scope, &remote.id))
                    .is_some_and(|id| *id != object.id)
            })
        {
            return Err(Errno::EIO);
        }
        Ok(true)
    }
    fn retained(&self) -> &RetainedAncestors {
        self.ancestry
            .get_or_init(|| RetainedAncestors::new(self.objects.values()))
    }
    fn valid_native_transition(
        &self,
        old: &NamespaceObject,
        new: &NamespaceObject,
        local: Option<&crate::journal::NativeLocalStream>,
    ) -> bool {
        let old_role = old
            .native_archive
            .as_ref()
            .map(|r| (r.source_owner, r.working));
        let new_role = new
            .native_archive
            .as_ref()
            .map(|r| (r.source_owner, r.working));
        if old_role == new_role {
            return self.native_local.get(&old.id) == local
                || (old_role.is_none()
                    && !old.unlinked
                    && new.unlinked
                    && self.native_local.get(&old.id).is_some_and(|before| {
                        !before.detached
                            && local.is_some_and(|after| {
                                after.detached && after.source_owner == before.source_owner
                            })
                    }));
        }
        match (old_role, new_role) {
            (Some((owner, id)), None) => {
                local.is_some_and(|r| r.detached && r.source_owner == owner && id == new.id)
            }
            (None, Some((owner, id))) => {
                local.is_none()
                    && self
                        .native_local
                        .get(&old.id)
                        .is_some_and(|r| !r.detached && r.source_owner == owner && id == new.id)
            }
            _ => false,
        }
    }
    fn apply(
        &mut self,
        object: NamespaceObject,
        working: Option<WorkingFile>,
        local: Option<crate::journal::NativeLocalStream>,
    ) {
        self.ancestry.take();
        let identity = key(&object.scope, &object.node.id);
        if let Some(old) = self.objects.get(&object.id)
            && let Some(old_file) = old.working_file
            && object.working_file != Some(old_file)
        {
            self.files.remove(&old_file);
        }
        // Only local identities address filesystem views and open streams.
        // Provider aliases are projected at the remote-listing boundary.
        self.local_identities.insert(identity, object.id);
        if let Some(old_remote) = self
            .objects
            .get(&object.id)
            .filter(|o| o.remote_owned)
            .and_then(|o| o.remote.as_ref())
        {
            let old_key = key(&object.scope, &old_remote.id);
            if self.remote_bindings.get(&old_key) == Some(&object.id) {
                self.remote_bindings.remove(&old_key);
            }
        }
        if object.remote_owned
            && let Some(remote) = &object.remote
        {
            self.remote_bindings
                .insert(key(&object.scope, &remote.id), object.id);
        }
        if let Some(file) = working {
            self.files.insert(file.id, file);
        }
        if let Some(role) = &object.native_archive {
            self.native_archives.insert(role.source_owner, object.id);
        }
        if let Some(local) = local {
            self.native_local.insert(object.id, local);
        } else {
            self.native_local.remove(&object.id);
        }
        self.objects.insert(object.id, object);
    }
    #[cfg(test)]
    fn merge(&mut self, object: NamespaceObject, working: Option<WorkingFile>) -> Result<()> {
        if self.validate_merge(&object, working.as_ref())? {
            self.apply(object, working, None);
        }
        Ok(())
    }
    fn local_object(&self, scope: &Scope, item: &str) -> Option<&NamespaceObject> {
        self.local_identities
            .get(&key(scope, item))
            .and_then(|id| self.objects.get(id))
    }
}
fn key(scope: &Scope, item: &str) -> EditKey {
    (
        scope.account.clone(),
        scope.provider.clone(),
        scope.collection.clone(),
        item.to_owned(),
    )
}
fn error(error: JournalError) -> Errno {
    match error {
        // Both are ENOSPC to the kernel, because that is what an application
        // can act on. The difference between them is kept by
        // `Writeback::local`, which records the refusal on the engine so that
        // `cirrove status` can say which of the two it was. That claim used to
        // sit here with nothing behind it: `AccountStatus` had no such field
        // and no code path filled one.
        JournalError::Quota | JournalError::DeviceFull => Errno::ENOSPC,
        JournalError::Missing => Errno::ENOENT,
        JournalError::Account => Errno::EACCES,
        JournalError::Intent => Errno::EINVAL,
        JournalError::Stale => Errno::ESTALE,
        _ => Errno::EIO,
    }
}
impl Writeback {
    pub async fn new(
        engine: &Engine,
        journal: Arc<Mutex<UploadJournal>>,
    ) -> std::io::Result<Arc<Self>> {
        // The explicit write grant is the opt-in, and it is the whole opt-in.
        //
        // This used to also require `!engine.account.enabled`, which made writable
        // mounts unreachable in ordinary use rather than merely deliberate: the
        // daemon does not mount a disabled account, so the only way to satisfy both
        // halves was a validator mounting a disabled account by hand. An interlock
        // that no supported configuration can pass is not a safety property, it is
        // a feature that is off.
        //
        // What remains is the property that was doing the work: an account reaches
        // this path only if someone signed in with `--write-access` for it. A
        // read-only grant cannot write, and Graph would refuse it anyway.
        if engine.account.access != cirrove_auth::AccessMode::ReadWrite {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "writes require an account connected with --write-access",
            ));
        }
        let owner = engine.account.id.clone();
        let load = journal.clone();
        let projection = tokio::task::spawn_blocking(move || {
            let j = load.lock().map_err(|_| JournalError::Storage)?;
            if !j.owns_account(&owner) {
                return Err(JournalError::Account);
            }
            let mut projection = Projection::default();
            projection.catch_up(&j).map_err(|_| JournalError::Corrupt)?;
            Ok(projection)
        })
        .await
        .map_err(std::io::Error::other)?
        .map_err(std::io::Error::other)?;
        Ok(Arc::new(Self {
            journal,
            refusals: engine.save_refusals.clone(),
            wake: Arc::new(tokio::sync::Notify::new()),
            projection: Arc::new(Mutex::new(projection)),
            hydrating: Mutex::new(HashMap::new()),
            sealing: Default::default(),
            activity: Mutex::new(HashMap::new()),
            active_edits: Arc::new(Mutex::new(HashMap::new())),
            native_retirement: Arc::new(tokio::sync::Semaphore::new(1)),
            maintenance_cursor: Mutex::new(None),
            preserving_cursor: Mutex::new(0),
            maintenance_retries: Mutex::new(HashMap::new()),
            provider: std::sync::OnceLock::new(),
            checkpoints: std::sync::OnceLock::new(),
        }))
    }
    pub(crate) fn set_provider(&self, provider: Arc<dyn cirrove_core::mutation::MutationProvider>) {
        let _ = self.provider.set(provider);
    }
    pub(crate) fn set_checkpoints(&self, checkpoints: Arc<dyn cirrove_auth::CredentialVault>) {
        let _ = self.checkpoints.set(checkpoints);
    }
    fn present_observation(&self, expected: &Node, observed: Node) -> Result<Node> {
        let Some(provider) = self.provider.get() else {
            return Ok(observed);
        };
        let presented = provider.present_observation(expected, observed.clone());
        let mut comparable = presented.clone();
        comparable.name = observed.name.clone();
        if comparable != observed {
            return Err(Errno::EIO);
        }
        Ok(presented)
    }
    pub fn present_node(&self, scope: &Scope, item: &str, observed: Node) -> Result<Node> {
        let expected = {
            let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
            projection
                .local_object(scope, item)
                .and_then(|object| object.remote.clone())
        };
        match expected {
            Some(expected) => self.present_observation(&expected, observed),
            None => Ok(observed),
        }
    }
    async fn local<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut UploadJournal) -> crate::journal::Result<T> + Send + 'static,
    ) -> Result<T> {
        let journal = self.journal.clone();
        tokio::task::spawn_blocking(move || {
            let mut j = journal.lock().map_err(|_| JournalError::Storage)?;
            action(&mut j)
        })
        .await
        .map_err(|_| Errno::EIO)?
        .inspect_err(|failure| self.refusals.note(failure))
        .map_err(error)
    }
    async fn publish(&self, record: WorkingFile) -> Result<WorkingFile> {
        self.refresh_projection().await?;
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        projection
            .local_object(&record.scope, &record.node.id)
            .and_then(|o| o.working_file)
            .and_then(|id| projection.files.get(&id))
            .cloned()
            .ok_or(Errno::EIO)
    }
    pub(super) async fn failed_creation_permission(
        &self,
        scope: Scope,
        parent: String,
    ) -> Result<bool> {
        self.local(move |journal| journal.failed_creation_permission(&scope, &parent))
            .await
    }

    pub(super) async fn pin_binding_pending(&self, scope: Scope, item: String) -> Result<bool> {
        let projection = self.projection.clone();
        self.local(move |j| {
            let _ = Self::publish_locked(j, &projection);
            j.pin_binding_pending(&scope, &item)
        })
        .await
    }
    pub(super) async fn browser_remote_identity(
        &self,
        scope: Scope,
        item: String,
        parent: Option<String>,
        remote_coordinates: bool,
    ) -> Result<Option<crate::journal::BrowserRemoteTarget>> {
        let projection = self.projection.clone();
        self.local(move |j| {
            Self::publish_locked(j, &projection).map_err(|_| JournalError::Storage)?;
            j.browser_remote_identity(&scope, &item, parent.as_deref(), remote_coordinates)
        })
        .await
    }
    pub(super) async fn pending_item_changes(&self, scope: Scope, item: String) -> Result<bool> {
        self.local(move |journal| journal.pending_item_changes(&scope, &item))
            .await
    }

    pub(super) async fn active_or_pending_write(
        &self,
        scope: Scope,
        remote_item: String,
        visible_item: String,
    ) -> Result<(bool, u64)> {
        let projection = self.projection.clone();
        let active_edits = self.active_edits.clone();
        self.local(move |j| {
            Self::publish_locked(j, &projection).map_err(|_| JournalError::Storage)?;
            if j.pending_content_upload(&scope, &remote_item)?
                || j.pin_binding_pending(&scope, &remote_item)?
                || (visible_item != remote_item
                    && (j.pending_content_upload(&scope, &visible_item)?
                        || j.pin_binding_pending(&scope, &visible_item)?))
            {
                let frontier = projection
                    .lock()
                    .map_err(|_| JournalError::Storage)?
                    .frontier;
                return Ok((true, frontier));
            }
            let (has_open_writable, candidate_keys, frontier) = {
                let mut p = projection.lock().map_err(|_| JournalError::Storage)?;
                p.streams.retain(|_, users| {
                    users.retain(|u| u.strong_count() > 0);
                    !users.is_empty()
                });
                let mut candidate_keys =
                    vec![key(&scope, &remote_item), key(&scope, &visible_item)];
                let mut object_ids = Vec::new();
                for lookup in [&candidate_keys[0], &candidate_keys[1]] {
                    if let Some(&id) = p.remote_bindings.get(lookup)
                        && !object_ids.contains(&id)
                    {
                        object_ids.push(id);
                    }
                    if let Some(&id) = p.local_identities.get(lookup)
                        && !object_ids.contains(&id)
                    {
                        object_ids.push(id);
                    }
                }
                let base_ids = object_ids.clone();
                for id in base_ids {
                    if let Some(&arch_id) = p.native_archives.get(&id)
                        && !object_ids.contains(&arch_id)
                    {
                        object_ids.push(arch_id);
                    }
                    for (&local_id, nl) in &p.native_local {
                        if nl.source_owner == id && !nl.backup && !object_ids.contains(&local_id) {
                            object_ids.push(local_id);
                        }
                    }
                }
                for obj_id in object_ids {
                    if let Some(obj) = p.objects.get(&obj_id) {
                        candidate_keys.push(key(&obj.scope, &obj.node.id));
                        if let Some(remote) = &obj.remote {
                            candidate_keys.push(key(&obj.scope, &remote.id));
                        }
                        if let Some(wf_id) = obj.working_file
                            && p.files.get(&wf_id).is_some_and(|wf| wf.dirty)
                        {
                            return Ok((true, p.frontier));
                        }
                    }
                }
                candidate_keys.sort();
                candidate_keys.dedup();
                let has_open_writable = candidate_keys.iter().any(|k| {
                    p.streams.get(k).is_some_and(|handles| {
                        handles
                            .iter()
                            .filter_map(Weak::upgrade)
                            .any(|open| (open.flags & libc::O_ACCMODE) != libc::O_RDONLY)
                    })
                });
                (has_open_writable, candidate_keys, p.frontier)
            };
            if has_open_writable {
                return Ok((true, frontier));
            }
            let edits = active_edits.lock().map_err(|_| JournalError::Storage)?;
            let has_active_edit = candidate_keys
                .iter()
                .any(|k| edits.get(k).copied().unwrap_or(0) > 0);
            Ok((has_active_edit, frontier))
        })
        .await
    }

    pub(super) fn visible_frontier(&self) -> Result<u64> {
        Ok(self.projection.lock().map_err(|_| Errno::EIO)?.frontier)
    }

    pub async fn refresh_operation(&self, _id: Uuid) -> Result<()> {
        // The operation is a wake hint. Its receipt can change several objects,
        // and a later replacement may already have transferred their bindings.
        self.refresh_projection().await?;
        Ok(())
    }
    pub fn node(&self, scope: &Scope, item: &str) -> Result<Option<Node>> {
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        Ok(projection
            .local_object(scope, item)
            .filter(|o| !o.follows_remote || projection.retained().contains(o.id))
            .map(|o| o.node.clone()))
    }
    pub fn directory_identity(&self, scope: &Scope, item: &str) -> Result<Option<String>> {
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        match projection.local_object(scope, item) {
            Some(folder) if folder.node.kind == NodeKind::Folder && !folder.unlinked => {
                Ok(folder.remote.as_ref().map(|n| n.id.clone()))
            }
            Some(_) => Err(Errno::ENOTDIR),
            None => Ok(Some(item.to_owned())),
        }
    }
    pub fn localize_parent(&self, scope: &Scope, node: &mut Node) -> Result<()> {
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        if let Some(parent) = &node.parent_id
            && let Some(folder) = projection
                .remote_bindings
                .get(&key(scope, parent))
                .and_then(|id| projection.objects.get(id))
                .filter(|o| o.node.kind == NodeKind::Folder && !o.unlinked)
        {
            node.parent_id = Some(folder.node.id.clone());
        }
        Ok(())
    }
    pub async fn create_directory(
        &self,
        scope: Scope,
        parent: String,
        name: String,
        admission: Option<WriteAdmission>,
    ) -> Result<Node> {
        let object = self
            .local(move |j| {
                if let Some(check) = admission {
                    check.recheck(j)?;
                }
                j.create_namespace_directory(scope, parent, name)
            })
            .await?;
        self.refresh_projection().await?;
        self.wake.notify_waiters();
        Ok(object.node)
    }
    pub fn working(&self, scope: &Scope, item: &str) -> Result<Option<WorkingFile>> {
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        Ok(projection
            .local_object(scope, item)
            .and_then(|o| o.working_file)
            .and_then(|id| projection.files.get(&id))
            .cloned())
    }
    /// Abandon every stuck removal, and report how many were abandoned.
    ///
    /// All of them rather than one: a caller looking at `stuck_changes` has a
    /// number and no ids, and giving them ids would mean putting paths on the
    /// control surface for something whose whole purpose is to stop hiding
    /// things. Discarding is safe to do in bulk precisely because it destroys
    /// nothing -- it drops a local intent the provider never took and lets the
    /// mount show what is really there.
    pub async fn discard_stuck(&self) -> Result<u64> {
        self.local(|j| {
            let mut discarded = 0;
            // One refusal must not abandon the rest. An object that moved on
            // since it was listed is exactly the case `discard_stuck_removal`
            // refuses, and it is no reason to leave the other stuck removals in
            // place; what is left is still counted by `stuck_changes`, so
            // nothing is hidden by skipping it here.
            for id in j.stuck_removals(1000)? {
                match j.discard_stuck_removal(id) {
                    Ok(()) => discarded += 1,
                    Err(
                        JournalError::RetainedStream | JournalError::Stale | JournalError::Missing,
                    ) => continue,
                    Err(error) => return Err(error),
                }
            }
            Ok(discarded)
        })
        .await
    }
    /// Ask the daemon to try the stuck changes again.
    ///
    /// Not all of them, and the difference is the whole point. A change that
    /// **failed** -- a quota, a permission, a connection that went away -- is
    /// one the provider never decided about, and trying it again is ordinary.
    /// A change in **conflict** is one the provider decided about: the remote
    /// moved, and re-sending would act on whatever is there now, which is how
    /// a rename nobody made or a deletion of a version nobody saw happens.
    /// `request_mutation_retry` has refused `Conflict` since it was written;
    /// this reports how many it refused rather than hiding them.
    ///
    /// Returns (queued, conflicts): what is going to be tried again, and what
    /// will not be until somebody decides.
    pub async fn retry_stuck(&self) -> Result<(u64, u64)> {
        let outcome = self
            .local(|j| {
                let (mut queued, mut conflicts) = (0u64, 0u64);
                for record in j.stuck_mutation_list(1000)? {
                    if record.state == crate::journal::MutationState::Conflict {
                        conflicts += 1;
                        continue;
                    }
                    // One refusal must not abandon the rest: a record that moved
                    // on since it was listed is no reason to leave the others.
                    if j.request_mutation_retry(record.id).is_ok() {
                        queued += 1;
                    }
                }
                // Saves the daemon gave up on, under the same rule and for the
                // same reason. A save that FAILED is one the cloud never
                // decided about -- a quota, a permission, a connection that
                // went away -- and sending it again is ordinary. A save in
                // CONFLICT is one the cloud did decide about, and re-sending
                // would overwrite whatever is there now. `request_retry` has
                // refused Conflict since it was written; until now nothing
                // outside the journal called it at all, so a stranded save
                // could be counted and never acted on. The owner had one
                // sitting on a machine for days.
                for record in j.failed_upload_list(1000)? {
                    if record.state == crate::journal::UploadState::Conflict {
                        conflicts += 1;
                        continue;
                    }
                    if j.request_retry(record.id).is_ok() {
                        queued += 1;
                    }
                }
                Ok((queued, conflicts))
            })
            .await?;
        // The worker sleeps between passes; a person who pressed a button
        // should not wait out its timer.
        self.wake.notify_waiters();
        Ok(outcome)
    }
    /// Namespace changes the daemon has given up on. See
    /// `UploadJournal::stuck_mutations` for why this is a count and not a list.
    pub async fn stuck_changes(&self) -> Result<u64> {
        self.local(|j| j.stuck_mutations()).await
    }
    pub(super) fn activity(&self) -> Option<crate::manager::MountActivity> {
        // A busy journal is not evidence of quiescence. Never block a status
        // reply behind a long local seal.
        self.journal.try_lock().ok()?.activity().ok()
    }
    pub async fn unconfirmed_changes(&self) -> Result<u64> {
        self.local(|j| j.unconfirmed_changes()).await
    }
    pub async fn failed_uploads(&self) -> Result<u64> {
        self.local(|j| j.failed_uploads()).await
    }
    /// The latest saves, latest first. A replace names its item, which the
    /// caller resolves to a name; a create carries the name itself.
    /// The changes the daemon has given up on, named.
    ///
    /// A create names itself; everything else names the node it was acting on.
    /// The path is filled in by the caller, which is the only place that has an
    /// index to resolve it against.
    pub async fn stuck_changes_named(
        &self,
        limit: usize,
    ) -> Result<Vec<(cirrove_core::Scope, crate::recent::StuckChange)>> {
        use cirrove_core::mutation::MutationIntent;
        let records = self.local(move |j| j.stuck_mutation_list(limit)).await?;
        Ok(records
            .into_iter()
            .map(|record| {
                let (what, name, id) = match &record.request.intent {
                    MutationIntent::CreateFolder { name, .. } => {
                        ("create folder", name.clone(), None)
                    }
                    MutationIntent::Relocate { before, name, .. } => {
                        ("move", name.clone(), Some(before.id.clone()))
                    }
                    MutationIntent::RemoveFile { before } => {
                        ("delete file", before.name.clone(), Some(before.id.clone()))
                    }
                    MutationIntent::TrashNativeDocument { before } => (
                        "trash native document",
                        before.name.clone(),
                        Some(before.id.clone()),
                    ),
                    MutationIntent::RemoveFolder { before } => (
                        "delete folder",
                        before.name.clone(),
                        Some(before.id.clone()),
                    ),
                };
                (
                    record.request.scope,
                    crate::recent::StuckChange {
                        replacement_failure: None,
                        creation_failure: None,
                        operation: None,
                        sequence: None,
                        size: None,
                        what: what.to_owned(),
                        name,
                        // The caller resolves this against the index; the id is
                        // carried in `path` only so it has something to resolve.
                        path: id,
                        state: format!("{:?}", record.state).to_ascii_lowercase(),
                        // Filled in by the caller, which has the index.
                        instead: None,
                    },
                )
            })
            .collect())
    }
    /// The saves the daemon has given up on, named.
    ///
    /// A create carries its own name; a replace names only the item it was
    /// acting on, so the caller resolves that against the index exactly as it
    /// does for a stuck mutation. These are kept apart from stuck mutations on
    /// purpose: discarding a refused folder removal loses nothing, and
    /// discarding a failed save loses what the person wrote.
    pub async fn failed_uploads_named(
        &self,
        limit: usize,
    ) -> Result<Vec<(cirrove_core::Scope, crate::recent::StuckChange)>> {
        use cirrove_core::upload::UploadIntent;
        let records = self.local(move |j| j.failed_upload_list(limit)).await?;
        Ok(records
            .into_iter()
            .map(|record| {
                let (what, name, id) = match &record.intent {
                    UploadIntent::Create { name, .. } => ("save new file", name.clone(), None),
                    UploadIntent::Replace { item, .. } => {
                        ("save", String::new(), Some(item.clone()))
                    }
                };
                (
                    record.scope,
                    crate::recent::StuckChange {
                        replacement_failure: record.replacement_failure,
                        creation_failure: record.creation_failure,
                        operation: Some(record.id),
                        sequence: Some(record.sequence),
                        size: Some(record.size),
                        what: what.to_owned(),
                        name,
                        path: id,
                        state: format!("{:?}", record.state).to_ascii_lowercase(),
                        // Filled in by the caller, which has the index.
                        instead: None,
                    },
                )
            })
            .collect())
    }
    /// Pin an immutable source under the journal lock; copy it after releasing the lock.
    pub async fn local_export_source(
        &self,
        id: uuid::Uuid,
    ) -> Result<crate::journal::LocalExportSource> {
        self.local(move |j| j.local_export_source(id)).await
    }
    pub async fn working_recovery_list(
        &self,
        after: Option<uuid::Uuid>,
        limit: u32,
    ) -> Result<(Vec<crate::journal::WorkingRecovery>, Option<uuid::Uuid>)> {
        self.local(move |j| j.working_recovery_list(after, limit))
            .await
    }
    /// Select working bytes without sealing; staging must run outside the journal lock.
    pub async fn working_export_source(
        &self,
        id: uuid::Uuid,
        generation: u64,
    ) -> Result<crate::journal::WorkingExportSource> {
        self.local(move |j| j.working_export_source(id, generation))
            .await
    }
    /// Verify that no byte mutation occurred while a private recovery copy was staged.
    pub async fn verify_working_export(
        &self,
        prepared: crate::journal::PreparedWorkingExport,
    ) -> Result<crate::journal::VerifiedWorkingExport> {
        self.local(move |j| j.verify_working_export(prepared)).await
    }
    /// The saves that could be kept beside the remote version, with what the
    /// caller needs to name the copy. A create already knows its parent and
    /// name; a replace knows only the item it was acting on, and the caller is
    /// the one with an index to resolve that against.
    pub async fn keep_both_plans(&self, limit: usize) -> Result<crate::recent::SavePlans> {
        use cirrove_core::upload::UploadIntent;
        self.local(move |j| {
            let records = j.failed_upload_list(limit)?;
            let revision = j.rescue_revision(&records)?;
            let plans = records
                .into_iter()
                .map(|record| {
                    let file_bytes = record.representation.is_file_bytes();
                    let confirmed_source = j.confirmed_replace_source(&record);
                    let scope = record.scope;
                    let plan = match record.intent {
                        UploadIntent::Create { parent, name } => {
                            let parent = if file_bytes {
                                j.provider_parent(&scope, &parent).unwrap_or(parent)
                            } else {
                                parent
                            };
                            crate::recent::SavePlan {
                                id: record.id,
                                item: None,
                                parent: Some(parent),
                                name: Some(name),
                                file_bytes,
                                confirmed_source: None,
                            }
                        }
                        UploadIntent::Replace { item, .. } => crate::recent::SavePlan {
                            id: record.id,
                            item: Some(item),
                            parent: None,
                            name: None,
                            file_bytes,
                            confirmed_source,
                        },
                    };
                    (scope, plan)
                })
                .collect();
            Ok((plans, revision))
        })
        .await
    }

    /// Keep both copies for each save named here. One that cannot be resolved
    /// does not stop the others: what is left is still counted, so nothing is
    /// hidden by skipping it.
    pub async fn keep_both(
        &self,
        plans: Vec<(uuid::Uuid, String, String)>,
        revision: Option<[u8; 32]>,
    ) -> Result<u64> {
        let (kept, resolved_ids) = self
            .local(move |j| {
                // All provider checks happened outside this lock. Compare the
                // entire batch again before resolving even the first save.
                if let Some(expected) = revision
                    && j.rescue_revision(&j.failed_upload_list(1000)?)? != expected
                {
                    return Err(JournalError::Stale);
                }
                let mut kept = 0u64;
                let mut resolved_ids = Vec::new();
                for (id, parent, name) in plans {
                    if j.keep_both(id, parent, name).is_ok() {
                        kept += 1;
                        resolved_ids.push(id);
                    }
                }
                Ok((kept, resolved_ids))
            })
            .await?;
        if let Some(checkpoints) = self.checkpoints.get() {
            for id in resolved_ids {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    checkpoints.remove(&format!("upload/{id}")),
                )
                .await;
            }
        }
        self.refresh_projection().await?;
        self.wake.notify_waiters();
        Ok(kept)
    }
    pub async fn recent_local(
        &self,
        limit: usize,
    ) -> Result<Vec<(cirrove_core::Scope, crate::recent::LocalChange)>> {
        let records = self
            .local(move |j| j.recent_uploads(limit.min(200) as u32))
            .await?;
        Ok(records
            .into_iter()
            .map(|record| {
                let (name, item) = match &record.intent {
                    cirrove_core::upload::UploadIntent::Create { name, .. } => (name.clone(), None),
                    cirrove_core::upload::UploadIntent::Replace { item, .. } => {
                        (item.clone(), Some(item.clone()))
                    }
                };
                (
                    record.scope,
                    crate::recent::LocalChange {
                        operation: Some(record.id),
                        sequence: record.sequence,
                        name,
                        item,
                        state: format!("{:?}", record.state).to_ascii_lowercase(),
                        size: record.size,
                        // Zero is a record from before the journal had a time, and
                        // that is not the same as having been saved in 1970.
                        saved_at: (record.saved_at > 0).then_some(record.saved_at),
                        transferred: record.transferred_bytes,
                        replacement_failure: record.replacement_failure,
                        creation_failure: record.creation_failure,
                    },
                )
            })
            .collect())
    }
    pub fn conflicts(&self) -> Result<Vec<NamespaceCollision>> {
        Ok(self
            .projection
            .lock()
            .map_err(|_| Errno::EIO)?
            .conflicts
            .values()
            .flatten()
            .cloned()
            .collect())
    }
    pub fn overlay(&self, scope: &Scope, parent: &str, mut nodes: Vec<Node>) -> Result<Vec<Node>> {
        let mut projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        for node in &mut nodes {
            let Some(object) = projection
                .remote_bindings
                .get(&key(scope, &node.id))
                .and_then(|id| projection.objects.get(id))
            else {
                continue;
            };
            let Some(expected) = object.remote.as_ref() else {
                continue;
            };
            *node = self.present_observation(expected, node.clone())?;
        }
        let listing = project_retained_namespace(
            projection.objects.values(),
            projection.retained(),
            scope,
            parent,
            nodes,
        )
        .map_err(error)?;
        let identity = key(scope, parent);
        if listing.conflicts.is_empty() {
            projection.conflicts.remove(&identity);
        } else {
            projection.conflicts.insert(identity, listing.conflicts);
        }
        Ok(listing.nodes)
    }
    pub(super) fn overlay_remote_ids(&self, scope: &Scope) -> Result<Vec<String>> {
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        let mut ids = Vec::new();
        for object in projection.objects.values() {
            if object.scope != *scope {
                continue;
            }
            if let Some(remote) = &object.remote {
                ids.push(remote.id.clone());
            }
            if let Some(role) = &object.native_archive {
                ids.push(role.artifact.clone());
            }
        }
        Ok(ids)
    }
    pub(super) fn overlay_child(
        &self,
        scope: &Scope,
        parent: &str,
        name: &str,
        mut nodes: Vec<Node>,
    ) -> Result<Option<Node>> {
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        for node in &mut nodes {
            let Some(object) = projection
                .remote_bindings
                .get(&key(scope, &node.id))
                .and_then(|id| projection.objects.get(id))
            else {
                continue;
            };
            let Some(expected) = object.remote.as_ref() else {
                continue;
            };
            *node = self.present_observation(expected, node.clone())?;
        }
        let listing = project_retained_namespace(
            projection.objects.values(),
            projection.retained(),
            scope,
            parent,
            nodes,
        )
        .map_err(error)?;
        Ok(listing.nodes.into_iter().find(|child| child.name == name))
    }
    async fn observed_folder_source(
        &self,
        engine: &Engine,
        scope: &Scope,
        selected: &Node,
        cancel: &CancellationToken,
    ) -> Result<(Node, Option<NamespaceObject>)> {
        if cancel.is_cancelled() {
            return Err(Errno::ENODEV);
        }
        let lookup_scope = scope.clone();
        let lookup_node = selected.clone();
        let (known, canonical) = self
            .local(move |j| {
                let known = j.namespace_by_local(&lookup_scope, &lookup_node.id)?;
                let mut canonical = lookup_node;
                if let Some(known) = &known
                    && known.node.kind == NodeKind::Folder
                    && !known.node.package
                    && known.follows_remote
                {
                    canonical.id = known
                        .remote
                        .as_ref()
                        .ok_or(JournalError::Corrupt)?
                        .id
                        .clone();
                    canonical.parent_id = canonical
                        .parent_id
                        .as_ref()
                        .map(|parent| j.provider_parent(&lookup_scope, parent))
                        .transpose()?;
                }
                Ok((known, canonical))
            })
            .await?;
        let Some(known) = known.filter(|o| o.node.kind == NodeKind::Folder && !o.node.package)
        else {
            return Ok((selected.clone(), None));
        };
        if !known.follows_remote {
            // Bind pending creation as well, so a concurrent handoff cannot
            // legitimize an old receipt view without a new source observation.
            return Ok((selected.clone(), Some(known)));
        }
        if known.scope != *scope
            || known.unlinked
            || !known.remote_owned
            || known.latest.is_some()
            || known.working_file.is_some()
        {
            return Err(Errno::ESTALE);
        }
        let expected = known.remote.as_ref().ok_or(Errno::EIO)?;
        let db = engine.db.clone();
        let read_scope = scope.clone();
        let item = expected.id.clone();
        // Existing filesystem activity leases may be held by the caller.
        // Read only scoped metadata already observed; no provider IO fallback.
        let cached = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(Errno::ENODEV),
            result = tokio::task::spawn_blocking(move || Store::open(db)?.node(&read_scope, &item)) =>
                result.map_err(|_| Errno::EIO)?.map_err(|_| Errno::EIO)?.ok_or(Errno::ESTALE)?,
        };
        let observed = self.present_observation(expected, cached)?;
        if observed.id != expected.id
            || observed.kind != NodeKind::Folder
            || observed.package
            || observed.target.is_some()
        {
            return Err(Errno::ESTALE);
        }
        // The cache may contain a genuine external rename/move. Validate the
        // selected path/shape against that observation, never the old receipt.
        let mut shape = canonical;
        shape.etag = observed.etag.clone();
        shape.content_version = observed.content_version.clone();
        shape.modified_unix = observed.modified_unix;
        if shape != observed {
            return Err(Errno::ESTALE);
        }
        if cancel.is_cancelled() {
            return Err(Errno::ENODEV);
        }
        Ok((observed, Some(known)))
    }
    fn recheck_folder_source(
        journal: &UploadJournal,
        snapshot: Option<&NamespaceObject>,
    ) -> crate::journal::Result<()> {
        if let Some(snapshot) = snapshot {
            let current = journal.namespace_object(snapshot.id)?;
            if serde_json::to_value(&current)? != serde_json::to_value(snapshot)? {
                return Err(JournalError::Stale);
            }
        }
        Ok(())
    }
    fn materialize(
        j: &mut UploadJournal,
        scope: Scope,
        mut node: Node,
    ) -> crate::journal::Result<NamespaceObject> {
        if let Some(object) = j.namespace_by_local(&scope, &node.id)? {
            if !object.follows_remote {
                return Ok(object);
            }
            node.id = object.remote.ok_or(JournalError::Corrupt)?.id;
        }
        if let Some(parent) = &node.parent_id {
            node.parent_id = Some(j.provider_parent(&scope, parent)?);
        }
        j.observe_namespace_file(scope, node)
    }
    pub async fn relocate(
        &self,
        inner: &Inner,
        scope: Scope,
        node: Node,
        source: (String, String),
        destination: &View,
        name: String,
    ) -> Result<Node> {
        let engine = &inner.engine;
        let parent = destination.id.to_string();
        let (source_parent, source_name) = source;
        let moving = parent != source_parent;
        let source_check = self
            .check_right(inner, &scope, &node.id, &node.kind, RequiredRight::Relocate)
            .await?;
        let destination_check = if moving
            || source_check
                .as_ref()
                .is_some_and(|check| check.check_rename_parent)
        {
            self.admit_creation(inner, destination).await?
        } else {
            None
        };
        let _lease = if scope.provider == cirrove_onedrive::PROVIDER_ID {
            Some(self.lease(&scope, &node.id, &inner.cancel).await?)
        } else {
            None
        };
        let admission = self
            .admit_write(
                engine,
                &scope,
                &node,
                if moving {
                    WriteTargetOperation::Move
                } else {
                    WriteTargetOperation::Rename
                },
                &engine.cancel,
            )
            .await?;
        let (node, folder_snapshot) = self
            .observed_folder_source(engine, &scope, &node, &engine.cancel)
            .await?;
        // Only the mount's own root, in the scope being changed. A shortcut target
        // or any other folder has to be captured before something moves into it.
        let scope_root = (destination.inode == ROOT_INODE && *destination.scope == scope)
            .then(|| parent.clone());
        let source_cancel = engine.cancel.clone();
        let object = self
            .local(move |j| {
                if source_cancel.is_cancelled() {
                    return Err(JournalError::Stale);
                }
                if let Some(check) = source_check {
                    check.recheck(j)?;
                }
                if let Some(check) = destination_check {
                    check.recheck(j)?;
                }
                admission.recheck(j)?;
                Self::recheck_folder_source(j, folder_snapshot.as_ref())?;
                let object = Self::materialize(j, scope, node)?;
                // Recheck the source at the journal's serialization point. Another
                // rename may have completed after the cached directory was read.
                if object.node.parent_id.as_ref() != Some(&source_parent)
                    || object.node.name != source_name
                {
                    return Err(JournalError::Stale);
                }
                j.relocate_namespace_item_with_root(
                    object.id,
                    object.revision,
                    parent,
                    name,
                    scope_root.as_deref(),
                )?;
                j.namespace_object(object.id)
            })
            .await?;
        let scope = object.scope.clone();
        let item = object.node.id.clone();
        self.refresh_projection().await?;
        let projection = self.projection.lock().map_err(|_| Errno::EIO)?;
        let node = projection
            .local_object(&scope, &item)
            .ok_or(Errno::EIO)?
            .node
            .clone();
        self.wake.notify_waiters();
        Ok(node)
    }
    pub async fn prepare(
        &self,
        engine: &Engine,
        view: &View,
        pathname: Option<&Node>,
        truncate: bool,
        cancel: &CancellationToken,
    ) -> Result<WorkingFile> {
        self.prepare_inner(
            engine,
            view,
            truncate.then_some(0),
            cancel,
            true,
            pathname.cloned(),
        )
        .await
    }
    /// Pathname truncation keeps admission and the final size mutation bound to
    /// one journal serialization point. Existing descriptors use `truncate`.
    pub async fn truncate_path(
        &self,
        engine: &Engine,
        view: &View,
        pathname: Option<&Node>,
        size: u64,
        cancel: &CancellationToken,
    ) -> Result<WorkingFile> {
        self.prepare_inner(engine, view, Some(size), cancel, true, pathname.cloned())
            .await
    }
    async fn prepare_inner(
        &self,
        engine: &Engine,
        view: &View,
        truncate: Option<u64>,
        cancel: &CancellationToken,
        write_admission: bool,
        pathname: Option<Node>,
    ) -> Result<WorkingFile> {
        let identity = key(&view.scope, &view.id);
        let gate = {
            let mut gates = self.hydrating.lock().map_err(|_| Errno::EIO)?;
            gates.retain(|_, v| v.strong_count() > 0);
            match gates.get(&identity).and_then(Weak::upgrade) {
                Some(gate) => gate,
                None => {
                    let gate = Arc::new(tokio::sync::Mutex::new(()));
                    gates.insert(identity, Arc::downgrade(&gate));
                    gate
                }
            }
        };
        let _guard = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Errno::ENODEV),
            guard = gate.lock() => guard,
        };
        let admission = if write_admission {
            let node = view.node.as_ref().ok_or(Errno::EINVAL)?;
            Some(
                self.admit_write_path(
                    engine,
                    &view.scope,
                    node,
                    pathname,
                    WriteTargetOperation::EditContent,
                    cancel,
                )
                .await?,
            )
        } else {
            None // Retaining bytes for existing read handles is not a new edit.
        };
        let working = match self.working(&view.scope, &view.id)? {
            Some(working) => {
                let record = self
                    .local(move |j| {
                        if let Some(admission) = &admission {
                            admission.recheck(j)?;
                        }
                        match truncate {
                            Some(size) => j.truncate_working(working.id, size),
                            None => j.working_file(working.id),
                        }
                    })
                    .await?;
                return self.publish(record).await;
            }
            None => {
                // A link is resolved at lookup to its target scope and local
                // owner. Only target file metadata may become a working copy;
                // the source-side shortcut itself is never mutated here.
                if view.kind != NodeKind::File
                    || view.node.as_ref().is_some_and(|n| n.target.is_some())
                {
                    return Err(Errno::EOPNOTSUPP);
                }
                let scope = view.scope.as_ref().clone();
                let node = view.node.as_ref().ok_or(Errno::EINVAL)?.as_ref().clone();
                let preparation_admission = admission.clone();
                let object = self
                    .local(move |j| {
                        if let Some(admission) = &preparation_admission {
                            admission.recheck(j)?;
                        }
                        Self::materialize(j, scope, node)
                    })
                    .await?;
                let expected = object.id;
                let materialized_admission = admission
                    .as_ref()
                    .map(|_| admission::WriteAdmission::materialized(&object));
                if let Some(id) = object.working_file {
                    let record = self
                        .local(move |j| {
                            if let Some(admission) = &materialized_admission {
                                admission.recheck(j)?;
                            }
                            match truncate {
                                Some(size) => j.truncate_working(id, size),
                                None => j.working_file(id),
                            }
                        })
                        .await?;
                    return self.publish(record).await;
                }
                let node = object.remote.ok_or(Errno::ESTALE)?;
                if truncate == Some(0) {
                    let scope = view.scope.as_ref().clone();
                    let record = self
                        .local(move |j| {
                            if let Some(admission) = &materialized_admission {
                                admission.recheck(j)?;
                            }
                            let current = j.namespace_object(expected)?;
                            if let Some(id) = current.working_file {
                                return j.truncate_working(id, 0);
                            }
                            if !current.remote_owned
                                || j.namespace_by_remote(&scope, &node.id)?
                                    .is_none_or(|o| o.id != expected)
                            {
                                return Err(JournalError::Stale);
                            }
                            j.create_truncated_working(scope, node)
                        })
                        .await?;
                    return self.publish(record).await;
                }
                let size = node.size;
                let source = self.local(move |j| j.reserve_working(size)).await?;
                let source = self
                    .download_source(engine, &view.scope, &node, cancel, source)
                    .await?;
                let scope = view.scope.as_ref().clone();
                let record = self
                    .local(move |j| {
                        // A background replacement preparation may have materialized
                        // this same stream while its read was in flight.
                        if let Some(admission) = &materialized_admission {
                            admission.recheck(j)?;
                        }
                        let current = j.namespace_object(expected)?;
                        let record = match current.working_file {
                            Some(id) => j.working_file(id)?,
                            None => j.publish_working_for(expected, scope, node, source)?,
                        };
                        match truncate {
                            Some(size) => j.truncate_working(record.id, size),
                            None => Ok(record),
                        }
                    })
                    .await?;
                self.publish(record).await?
            }
        };
        Ok(working)
    }
    pub async fn create(
        &self,
        scope: Scope,
        node: Node,
        admission: Option<WriteAdmission>,
    ) -> Result<WorkingFile> {
        let record = self
            .local(move |j| {
                if let Some(check) = admission {
                    check.recheck(j)?;
                }
                j.create_working(scope, node, true, &b""[..])
            })
            .await?;
        self.publish(record).await
    }
    pub async fn read(&self, id: Uuid, offset: u64, count: u32) -> Result<Vec<u8>> {
        self.local(move |j| j.read_working(id, offset, count)).await
    }
    pub async fn write(&self, id: Uuid, offset: u64, bytes: Vec<u8>, append: bool) -> Result<u32> {
        let (count, record) = self
            .local(move |j| {
                let offset = if append {
                    j.working_file(id)?.node.size
                } else {
                    offset
                };
                j.write_working(id, offset, &bytes)
            })
            .await?;
        self.publish(record).await?;
        Ok(count)
    }
    pub async fn truncate(&self, id: Uuid, size: u64) -> Result<WorkingFile> {
        let record = self.local(move |j| j.truncate_working(id, size)).await?;
        self.publish(record).await
    }
    pub async fn seal(&self, id: Uuid) -> Result<()> {
        self.seal_bounded(id).await
    }
    pub async fn seal_all(&self) -> Result<()> {
        // Each native copy must release the journal lock before any large IO.
        // Continue after one invalid archive so other dirty files remain savable.
        let files = self.local(|j| j.working_files()).await?;
        let mut failed = false;
        for file in files.into_iter().filter(|f| f.dirty) {
            if self.seal(file.id).await.is_err() {
                failed = true;
            }
        }
        self.refresh_projection().await?;
        self.wake.notify_waiters();
        if failed { Err(Errno::EIO) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::project_namespace;
    #[tokio::test]
    async fn recent_local_includes_newest_saves_beyond_the_first_thousand() {
        let temp = tempfile::tempdir().expect("fixture");
        let root = temp.path().join("journal");
        let mut journal = UploadJournal::open(&root, "fixture", 4096).expect("journal");
        let mut row = journal
            .enqueue(
                Scope {
                    account: "fixture".into(),
                    provider: "fixture".into(),
                    collection: "drive".into(),
                },
                cirrove_core::upload::UploadIntent::Create {
                    parent: "root".into(),
                    name: "saved.txt".into(),
                },
                &b"bytes"[..],
            )
            .expect("save");
        // Synthetic history only; no worker or provider observes these rows.
        let mut db = rusqlite::Connection::open(root.join("uploads.db")).expect("fixture database");
        let tx = db.transaction().expect("transaction");
        for sequence in 2..=1002 {
            row.id = Uuid::new_v4();
            row.sequence = sequence;
            tx.execute(
                "INSERT INTO uploads(id,resource,state,body) VALUES(?1,'fixture','pending',?2)",
                rusqlite::params![
                    row.id.to_string(),
                    serde_json::to_string(&row).expect("record")
                ],
            )
            .expect("history");
        }
        tx.commit().expect("fixture commit");
        let writeback = Writeback {
            journal: Arc::new(Mutex::new(journal)),
            refusals: Default::default(),
            wake: Default::default(),
            projection: Default::default(),
            hydrating: Default::default(),
            sealing: Default::default(),
            activity: Default::default(),
            active_edits: Default::default(),
            native_retirement: Arc::new(tokio::sync::Semaphore::new(1)),
            maintenance_cursor: Default::default(),
            preserving_cursor: Default::default(),
            maintenance_retries: Default::default(),
            provider: Default::default(),
            checkpoints: Default::default(),
        };
        let recent = writeback.recent_local(8).await.expect("recent");
        assert_eq!(
            recent.iter().map(|(_, r)| r.sequence).collect::<Vec<_>>(),
            (995..=1002).rev().collect::<Vec<_>>()
        );
        assert_eq!(recent[0].1.operation, Some(row.id));
        assert_eq!(
            writeback
                .recent_local(usize::MAX)
                .await
                .expect("bounded history")
                .len(),
            200
        );
        assert!(
            writeback
                .recent_local(0)
                .await
                .expect("empty history")
                .is_empty()
        );
    }

    #[test]
    fn delayed_save_publication_cannot_restore_an_old_name_or_drop_a_remote_alias() {
        let temp = tempfile::tempdir().expect("temporary state");
        let scope = Scope {
            account: "fixture".into(),
            provider: "fixture".into(),
            collection: "drive".into(),
        };
        let mut journal = UploadJournal::open(&temp.path().join("journal"), &scope.account, 1024)
            .expect("journal");
        let node = Node {
            package: false,
            id: String::new(),
            name: "original".into(),
            parent_id: Some("root".into()),
            kind: NodeKind::File,
            size: 0,
            modified_unix: 1,
            etag: None,
            content_version: None,
            target: None,
        };
        let working = journal
            .create_working(scope.clone(), node, true, &b""[..])
            .expect("create");
        let (_, working) = journal
            .write_working(working.id, 0, b"local")
            .expect("write");
        let old = journal
            .namespace_by_local(&scope, &working.node.id)
            .expect("lookup")
            .expect("object");
        journal
            .relocate_working(working.id, "folder".into(), "renamed".into())
            .expect("rename");
        let renamed = journal.namespace_object(old.id).expect("renamed object");
        let renamed_working = journal.working_file(working.id).expect("working");
        let upload = journal.claim_next().expect("claim").expect("first save");
        let remote = Node {
            id: "assigned-cloud-id".into(),
            etag: Some("etag".into()),
            content_version: Some("content".into()),
            ..working.node.clone()
        };
        journal
            .acknowledge(upload.id, upload.attempt.expect("attempt"), remote.clone())
            .expect("receipt");
        let confirmed = journal.namespace_object(old.id).expect("confirmed");
        let mut projection = Projection::default();
        projection
            .merge(confirmed, Some(renamed_working.clone()))
            .expect("receipt publication");
        projection
            .merge(renamed, Some(renamed_working))
            .expect("late rename publication");
        projection
            .merge(old, Some(working.clone()))
            .expect("late create publication");
        assert!(projection.local_object(&scope, &remote.id).is_none());
        let local = projection
            .local_object(&scope, &working.node.id)
            .expect("local identity retained");
        assert_eq!(local.remote.as_ref().expect("remote binding").id, remote.id);
        assert_eq!(local.node.name, "renamed");
        assert_eq!(local.node.parent_id.as_deref(), Some("folder"));
        assert!(
            project_namespace(projection.objects.values(), &scope, "root", vec![remote])
                .expect("old directory")
                .nodes
                .is_empty()
        );
        let listed = project_namespace(projection.objects.values(), &scope, "folder", vec![])
            .expect("new directory");
        assert_eq!(listed.nodes.len(), 1);
        assert_eq!(listed.nodes[0].name, "renamed");
    }
    #[test]
    fn provider_binding_cannot_redirect_an_existing_local_stream() {
        let temp = tempfile::tempdir().expect("temporary state");
        let scope = Scope {
            account: "fixture".into(),
            provider: "fixture".into(),
            collection: "drive".into(),
        };
        let mut journal = UploadJournal::open(&temp.path().join("journal"), &scope.account, 4096)
            .expect("journal");
        let node = Node {
            package: false,
            id: String::new(),
            name: "old".into(),
            parent_id: Some("root".into()),
            kind: NodeKind::File,
            size: 0,
            modified_unix: 1,
            etag: None,
            content_version: None,
            target: None,
        };
        let first = journal
            .create_working(scope.clone(), node.clone(), true, b"".as_slice())
            .expect("first");
        let second = journal
            .create_working(
                scope.clone(),
                Node {
                    name: "new".into(),
                    ..node
                },
                true,
                b"".as_slice(),
            )
            .expect("second");
        let first_object = journal
            .namespace_by_local(&scope, &first.node.id)
            .expect("lookup")
            .expect("object");
        let mut second_object = journal
            .namespace_by_local(&scope, &second.node.id)
            .expect("lookup")
            .expect("object");
        let mut p = Projection::default();
        p.merge(first_object.clone(), Some(first.clone()))
            .expect("publish first");
        p.merge(second_object.clone(), Some(second.clone()))
            .expect("publish second");
        let old_snapshot = second_object.clone();
        // Model the identity boundary needed by replacement. This does not
        // claim the journal already permits or commits a binding transfer.
        second_object.remote = Some(Node {
            id: first.node.id.clone(),
            etag: Some("ack".into()),
            ..second.node.clone()
        });
        second_object.revision += 1;
        p.merge(second_object.clone(), Some(second.clone()))
            .expect("provider binding has a separate domain");
        assert_eq!(
            p.local_object(&scope, &first.node.id)
                .expect("first stream")
                .working_file,
            Some(first.id)
        );
        assert_eq!(
            p.local_object(&scope, &second.node.id)
                .expect("second stream")
                .working_file,
            Some(second.id)
        );
        assert_eq!(
            p.remote_bindings.get(&key(&scope, &first.node.id)),
            Some(&second_object.id)
        );
        p.merge(old_snapshot, Some(second.clone()))
            .expect("delayed callback");
        assert_eq!(
            p.remote_bindings.get(&key(&scope, &first.node.id)),
            Some(&second_object.id)
        );
        // A provider identity may still have only one current owner.
        let mut duplicate = first_object;
        duplicate.revision += 1;
        duplicate.remote = second_object.remote.clone();
        assert_eq!(p.merge(duplicate, Some(first.clone())), Err(Errno::EIO));
        assert_eq!(
            p.local_object(&scope, &first.node.id)
                .expect("retained stream")
                .working_file,
            Some(first.id)
        );
        // The same opaque provider string in another collection is independent.
        let mut other = second_object;
        other.id = Uuid::new_v4();
        other.scope.collection = "other-drive".into();
        other.remote = Some(Node {
            id: first.node.id.clone(),
            ..second.node.clone()
        });
        other.working_file = None;
        p.merge(other, None).expect("separate scope");
    }
}

mod native_replace;

#[cfg(test)]
mod native_seal_tests;
