//! Ordinary iCloud folder rename and move through the regular `ICloudDrive` and
//! `ICloudWriteProvider`, over loopback TLS and (when asked for) kernel FUSE.
//! Everything here is synthetic: it is no evidence about Apple's service.
#![allow(clippy::unwrap_used)]
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::mutation::{
    MutationError, MutationIntent, MutationProvider, MutationReceipt, MutationRequest,
};
use cirrove_core::{CancellationToken, CollectionInfo, Node, NodeKind, Scope};
use cirrove_icloud::{ICloudDrive, ROOT_ID, SealedUploadCheckpointVault, SyntheticAccount};
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    icloud_writes::ICloudWriteProvider,
    journal::{JournalError, MutationRecord, MutationState, UploadJournal, UploadState},
    mutations::MutationWorker,
    writable::WritableSession,
};
use cirrove_store::Store;
use secrecy::{ExposeSecret, SecretString};
use std::{
    collections::HashMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[path = "icloud_mounted_folders/cloud.rs"]
mod cloud;
use cloud::Cloud;

/// Stands in for the desktop Secret Service. Only wrapping keys may reach it.
#[derive(Default)]
struct Keys(Mutex<HashMap<String, SecretString>>);
#[async_trait::async_trait]
impl CredentialVault for Keys {
    async fn load(&self, key: &str) -> anyhow::Result<Option<SecretString>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn save(&self, key: &str, value: SecretString) -> anyhow::Result<()> {
        assert!(value.expose_secret().starts_with("icloud-seal-v1:"));
        self.0.lock().unwrap().insert(key.into(), value);
        Ok(())
    }
    async fn remove(&self, key: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

struct Fixture {
    cloud: Cloud,
    account: Account,
    scope: Scope,
    keys: Arc<Keys>,
    state: tempfile::TempDir,
    mount: tempfile::TempDir,
    _bound: SyntheticAccount,
}
impl Fixture {
    async fn new() -> Self {
        let directory = || {
            tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .unwrap()
        };
        let (state, mount) = (directory(), directory());
        let cloud = Cloud::start().await;
        let id = Uuid::new_v4().to_string();
        let username = format!("{id}@example.invalid");
        let credential_id = Uuid::new_v4().to_string();
        let keys = Arc::new(Keys::default());
        let bound = SyntheticAccount::bind(
            state.path(),
            &id,
            &username,
            &credential_id,
            keys.clone(),
            cloud.client.clone(),
        )
        .await
        .unwrap();
        let account = Account {
            id: id.clone(),
            label: "synthetic iCloud folders".into(),
            registration: AppRegistration::ICloud,
            identity: Identity {
                tenant_id: "fixture".into(),
                subject: "fixture".into(),
                username,
                graph_user_id: "fixture".into(),
                display_name: "Fixture".into(),
            },
            credential_id,
            access: AccessMode::ReadWrite,
            drive: CollectionInfo {
                id: "drive".into(),
                name: "iCloud Drive".into(),
                drive_type: "icloud_drive".into(),
                web_url: "https://example.invalid".into(),
            },
            root_id: ROOT_ID.into(),
            mount_path: mount.path().into(),
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 8 * 1024 * 1024,
        };
        let scope = Scope {
            account: id,
            provider: "icloud".into(),
            collection: "drive".into(),
        };
        Self {
            cloud,
            account,
            scope,
            keys,
            state,
            mount,
            _bound: bound,
        }
    }
    /// The same constructors the account manager uses for a regular account.
    async fn engine(&self) -> Arc<Engine> {
        let drive = ICloudDrive::on_demand_from_sealed_session(
            self.scope.clone(),
            self.account.identity.username.clone(),
            self.account.credential_id.clone(),
            self.state.path(),
        )
        .unwrap()
        .with_package_artifacts(self.state.path(), self.account.cache_bytes)
        .unwrap();
        Engine::new(
            self.account.clone(),
            Arc::new(drive),
            self.state.path().to_owned(),
        )
        .await
        .unwrap()
    }
    async fn worker(&self) -> Worker {
        let engine = self.engine().await;
        let (provider, journal) =
            ICloudWriteProvider::open_for_synthetic_account(&engine, self.state.path())
                .await
                .unwrap();
        let provider = Arc::new(provider);
        let worker =
            MutationWorker::new(journal.clone(), provider.clone(), CancellationToken::new());
        Worker {
            _engine: engine,
            provider,
            journal,
            worker,
            scope: self.scope.clone(),
            metadata: self.metadata(),
        }
    }
    async fn mounted(&self) -> WritableSession {
        self.mounted_with_journal().await.0
    }
    async fn mounted_with_journal(&self) -> (WritableSession, Arc<Mutex<UploadJournal>>) {
        let engine = self.engine().await;
        let (provider, journal) =
            ICloudWriteProvider::open_for_synthetic_account(&engine, self.state.path())
                .await
                .unwrap();
        let vault = SealedUploadCheckpointVault::with_test_key_vault(
            self.state.path(),
            &self.account.id,
            self.keys.clone(),
        )
        .unwrap();
        let session =
            WritableSession::mount(engine, journal.clone(), Arc::new(provider), Arc::new(vault))
                .await
                .unwrap();
        // A first listing can overlap the initial metadata publication. That
        // start-up window is not what these scenarios are about.
        let root = self.mount.path().to_owned();
        let deadline = Instant::now() + Duration::from_secs(20);
        while let Err(error) = local({
            let root = root.clone();
            move || std::fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()
        })
        .await
        {
            assert!(
                Instant::now() < deadline,
                "mount never became ready: {error}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        (session, journal)
    }
    fn metadata(&self) -> PathBuf {
        let account = self.state.path().join("accounts").join(&self.account.id);
        account.join("metadata.db")
    }
    fn path(&self, path: &str) -> PathBuf {
        self.mount.path().join(path)
    }
}

/// The journal and regular provider without a mount or metadata refresh, so an
/// operation can only rely on receipts and explicitly published metadata.
struct Worker {
    _engine: Arc<Engine>,
    provider: Arc<ICloudWriteProvider>,
    journal: Arc<Mutex<UploadJournal>>,
    worker: MutationWorker,
    scope: Scope,
    metadata: PathBuf,
}
impl Worker {
    fn index(&self, node: &Node) {
        Store::open(&self.metadata)
            .unwrap()
            .observe_node(&self.scope, node)
            .unwrap();
    }
    fn mkdir(&self, parent: &str, name: &str) -> Uuid {
        self.journal
            .lock()
            .unwrap()
            .create_namespace_directory(self.scope.clone(), parent.into(), name.into())
            .unwrap()
            .id
    }
    fn local(&self, object: Uuid) -> String {
        let journal = self.journal.lock().unwrap();
        journal.namespace_object(object).unwrap().node.id
    }
    fn relocate(&self, object: Uuid, parent: &str, name: &str) -> Uuid {
        let mut journal = self.journal.lock().unwrap();
        let revision = journal.namespace_object(object).unwrap().revision;
        journal
            .relocate_namespace_item(object, revision, parent.into(), name.into())
            .unwrap()
            .id
    }
    fn submit(&self, before: Node, parent: &str, name: &str) -> Uuid {
        let request = MutationRequest {
            scope: self.scope.clone(),
            intent: MutationIntent::Relocate {
                before,
                parent: parent.into(),
                name: name.into(),
            },
        };
        let mut journal = self.journal.lock().unwrap();
        journal.enqueue_mutation(request).unwrap().id
    }
    fn record(&self, operation: Uuid) -> MutationRecord {
        self.journal.lock().unwrap().mutation(operation).unwrap()
    }
    /// Run until the operation settles, returning every state it passed.
    async fn settle(&self, operation: Uuid) -> Vec<MutationState> {
        let mut states = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(40);
        while Instant::now() < deadline {
            match self.worker.run_once().await.unwrap() {
                Some(result) if result.id == operation => {
                    states.push(result.state);
                    if !matches!(
                        result.state,
                        MutationState::Pending | MutationState::VerifyRequired
                    ) {
                        return states;
                    }
                }
                Some(_) => {}
                None => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        panic!("mutation did not settle: {states:?}");
    }
    async fn applied(&self, operation: Uuid) {
        let states = self.settle(operation).await;
        assert_eq!(states, [MutationState::Applied]);
    }
}
fn node(cloud: &Cloud, id: &str) -> Node {
    let state = cloud.state();
    let item = &state.items[id];
    Node {
        id: id.into(),
        parent_id: Some(item.parent.clone()),
        name: item.name.clone(),
        kind: if item.kind == "FILE" && !item.package {
            NodeKind::File
        } else {
            NodeKind::Folder
        },
        size: item.body.len() as u64,
        modified_unix: 0,
        etag: Some(state.etag(id)),
        content_version: None,
        target: None,
        package: item.package || matches!(item.kind, "APP_CONTAINER" | "APP_LIBRARY"),
    }
}

/// None of these folders is ever indexed: only completed receipts can say
/// where the sources, the destination and their ancestors are.
#[tokio::test]
async fn confirmed_receipts_carry_unindexed_folders_through_every_relocation() {
    let fixture = Fixture::new().await;
    let worker = fixture.worker().await;
    let source = worker.mkdir(ROOT_ID, "source");
    let target = worker.mkdir(ROOT_ID, "target");
    let shelf = worker.mkdir(ROOT_ID, "shelf");
    let (source_id, target_id) = (worker.local(source), worker.local(target));
    let nested = worker.mkdir(&source_id, "nested");
    let last = worker
        .journal
        .lock()
        .unwrap()
        .namespace_object(nested)
        .unwrap();
    worker.applied(last.latest.unwrap()).await;

    // Same parent; then a destination whose own latest receipt is a rename;
    // then a source below an unindexed ancestor, combined with a new name.
    worker
        .applied(worker.relocate(target, ROOT_ID, "renamed target"))
        .await;
    worker
        .applied(worker.relocate(source, &target_id, "source"))
        .await;
    worker
        .applied(worker.relocate(nested, &target_id, "renamed nested"))
        .await;
    worker
        .applied(worker.relocate(nested, &worker.local(shelf), "renamed nested"))
        .await;

    let state = fixture.cloud.state();
    assert!(state.at("renamed target/source").is_some());
    assert!(state.at("shelf/renamed nested").is_some());
    assert_eq!(state.items.len(), 4);
    assert_eq!((state.creates, state.relocations()), (4, 6));
    let store = Store::open(&worker.metadata).unwrap();
    for id in state.items.keys() {
        assert!(store.node(&worker.scope, id).unwrap().is_none());
    }
    drop(state);
    fixture.cloud.assert_rules_held();
}

/// The drive root is never captured. Only a caller that names it as the scope's
/// root may move a folder there; every other unknown destination stays refused.
#[tokio::test]
async fn only_the_trusted_scope_root_is_an_uncaptured_destination() {
    let fixture = Fixture::new().await;
    let worker = fixture.worker().await;
    let outer = worker.mkdir(ROOT_ID, "outer");
    let inner = worker.mkdir(&worker.local(outer), "inner");
    let created = worker
        .journal
        .lock()
        .unwrap()
        .namespace_object(inner)
        .unwrap();
    worker.applied(created.latest.unwrap()).await;
    let relocate = |parent: &str, root: Option<&str>| {
        let mut journal = worker.journal.lock().unwrap();
        let revision = journal.namespace_object(inner).unwrap().revision;
        journal.relocate_namespace_item_with_root(
            inner,
            revision,
            parent.into(),
            "inner".into(),
            root,
        )
    };
    let unknown = "FOLDER::com.apple.CloudDocs::never-captured";
    let own = worker.local(inner);
    for (parent, root) in [
        (unknown, None),
        (unknown, Some(ROOT_ID)),
        (ROOT_ID, None),
        (ROOT_ID, Some(unknown)),
        ("", Some("")),
        (own.as_str(), Some(own.as_str())),
    ] {
        assert!(
            matches!(relocate(parent, root), Err(JournalError::Intent)),
            "{parent:?} with root {root:?}"
        );
    }
    {
        let mut journal = worker.journal.lock().unwrap();
        let revision = journal.namespace_object(inner).unwrap().revision;
        let refused =
            journal.relocate_namespace_item(inner, revision, unknown.into(), "inner".into());
        assert!(matches!(refused, Err(JournalError::Intent)));
    }
    assert_eq!(fixture.cloud.state().relocations(), 0);

    let moved = relocate(ROOT_ID, Some(ROOT_ID)).unwrap();
    worker.applied(moved.id).await;
    assert!(fixture.cloud.state().at("inner").is_some());
    fixture.cloud.assert_rules_held();
}

/// Our own completed rename outdates the index until its next refresh.
#[tokio::test]
async fn own_receipt_supersedes_only_the_metadata_it_replaced() {
    let fixture = Fixture::new().await;
    let worker = fixture.worker().await;
    let (folder, destination) = {
        let mut state = fixture.cloud.state();
        (
            state.folder(ROOT_ID, "first"),
            state.folder(ROOT_ID, "destination"),
        )
    };
    let mut objects = Vec::new();
    for id in [&folder, &destination] {
        let node = node(&fixture.cloud, id);
        worker.index(&node);
        let mut journal = worker.journal.lock().unwrap();
        objects.push(
            journal
                .observe_namespace_file(worker.scope.clone(), node)
                .unwrap()
                .id,
        );
    }
    worker
        .applied(worker.relocate(objects[0], ROOT_ID, "second"))
        .await;
    worker
        .applied(worker.relocate(objects[1], ROOT_ID, "moved destination"))
        .await;
    // Both index rows still carry the names from before those renames.
    worker
        .applied(worker.relocate(objects[0], &destination, "second"))
        .await;
    assert!(
        fixture
            .cloud
            .state()
            .at("moved destination/second")
            .is_some()
    );

    // A competing remote rename that did reach the index is never overridden.
    fixture
        .cloud
        .state()
        .relocate_elsewhere(&folder, &destination, "someone else");
    worker.index(&node(&fixture.cloud, &folder));
    let before = fixture.cloud.state().relocations();
    let states = worker
        .settle(worker.relocate(objects[0], &destination, "third"))
        .await;
    assert_eq!(states, [MutationState::Conflict]);
    assert_eq!(fixture.cloud.state().relocations(), before);
    fixture.cloud.assert_rules_held();
}

/// Adding a child advances its folder's ETag. That is not a competing change to
/// the folder's own name or location.
#[tokio::test]
async fn folder_with_a_newly_added_child_still_relocates() {
    let fixture = Fixture::new().await;
    let worker = fixture.worker().await;
    let folder = worker.mkdir(ROOT_ID, "folder");
    let target = worker.mkdir(ROOT_ID, "target");
    let shelf = worker.mkdir(ROOT_ID, "shelf");
    let (target_id, shelf_id) = (worker.local(target), worker.local(shelf));
    let created = worker
        .journal
        .lock()
        .unwrap()
        .namespace_object(shelf)
        .unwrap();
    worker.applied(created.latest.unwrap()).await;
    let remote = fixture.cloud.state().at("folder").unwrap();
    for (parent, name) in [
        (ROOT_ID, "renamed"),
        (target_id.as_str(), "renamed"),
        (shelf_id.as_str(), "combined"),
    ] {
        let receipt = {
            let journal = worker.journal.lock().unwrap();
            journal.namespace_object(folder).unwrap().remote.unwrap()
        };
        fixture
            .cloud
            .state()
            .folder(&remote, &format!("child of {name}{parent}"));
        assert_ne!(Some(fixture.cloud.state().etag(&remote)), receipt.etag);
        worker.applied(worker.relocate(folder, parent, name)).await;
    }
    assert_eq!(fixture.cloud.state().at("shelf/combined"), Some(remote));
    fixture.cloud.assert_rules_held();
}

/// A move saves its plan before contacting the provider. If that contact fails,
/// a later rename of the destination overtakes it during the retry delay.
#[tokio::test]
async fn interrupted_move_follows_its_destination_through_our_own_rename() {
    for name in ["folder", "combined"] {
        let fixture = Fixture::new().await;
        let worker = fixture.worker().await;
        let folder = worker.mkdir(ROOT_ID, "folder");
        let target = worker.mkdir(ROOT_ID, "target");
        let created = worker
            .journal
            .lock()
            .unwrap()
            .namespace_object(target)
            .unwrap();
        worker.applied(created.latest.unwrap()).await;
        let id = fixture.cloud.state().at("folder").unwrap();
        fixture
            .cloud
            .state()
            .lose_next("/retrieveItemDetailsInFolders");
        let movement = worker.relocate(folder, &worker.local(target), name);
        let first = worker.worker.run_once().await.unwrap().unwrap();
        assert_eq!((first.id, first.state), (movement, MutationState::Pending));
        worker
            .applied(worker.relocate(target, ROOT_ID, "renamed target"))
            .await;
        assert_eq!(worker.record(movement).state, MutationState::Pending);
        worker.applied(movement).await;
        let path = format!("renamed target/{name}");
        assert_eq!(fixture.cloud.state().at(&path), Some(id));
        fixture.cloud.assert_rules_held();
    }
}

#[tokio::test]
async fn direct_submission_refuses_containers_packages_cycles_and_root() {
    let fixture = Fixture::new().await;
    let worker = fixture.worker().await;
    let ids = {
        let mut state = fixture.cloud.state();
        let folder = state.folder(ROOT_ID, "folder");
        let child = state.folder(&folder, "child");
        let grandchild = state.folder(&child, "grandchild");
        let container = state.add(
            "FOLDER::com.apple.CloudDocs::container",
            ROOT_ID,
            "Container",
            "APP_CONTAINER",
        );
        let library = state.add(
            "FOLDER::com.apple.Pages::documents",
            ROOT_ID,
            "Pages",
            "APP_LIBRARY",
        );
        let inside = state.folder(&container, "inside");
        let package = state.add(
            "FILE::com.apple.CloudDocs::package",
            ROOT_ID,
            "Report.pages",
            "FILE",
        );
        state.items.get_mut(&package).unwrap().package = true;
        [
            folder, child, grandchild, container, library, inside, package,
        ]
    };
    for id in &ids {
        worker.index(&node(&fixture.cloud, id));
    }
    let [
        folder,
        child,
        grandchild,
        container,
        library,
        inside,
        package,
    ] = &ids;
    let source = |id: &str| node(&fixture.cloud, id);
    let root = Node {
        id: ROOT_ID.into(),
        parent_id: Some(folder.clone()),
        name: "iCloud Drive".into(),
        ..source(folder)
    };
    // A stale caller may not know that an item is protected.
    let disguised = |id: &str| Node {
        package: false,
        ..source(id)
    };
    let mut cases = vec![
        (source(folder), child.as_str(), "folder"),
        (source(folder), grandchild.as_str(), "folder"),
        (source(folder), grandchild.as_str(), "combined"),
        (root.clone(), child.as_str(), "iCloud Drive"),
        (root, folder.as_str(), "renamed"),
        (source(inside), ROOT_ID, "inside"),
        (source(inside), container.as_str(), "renamed"),
    ];
    for protected in [container, library, package] {
        cases.extend([
            (disguised(protected), ROOT_ID, "renamed"),
            (
                disguised(protected),
                folder.as_str(),
                &source(protected).name.clone().leak()[..],
            ),
            (disguised(protected), folder.as_str(), "combined"),
            (source(folder), protected.as_str(), "folder"),
            (source(folder), protected.as_str(), "combined"),
        ]);
    }
    for (before, parent, name) in cases {
        let label = format!("{} -> {parent}/{name}", before.id);
        let request = MutationRequest {
            scope: worker.scope.clone(),
            intent: MutationIntent::Relocate {
                before: before.clone(),
                parent: parent.into(),
                name: name.into(),
            },
        };
        // The journal may refuse the shape itself; otherwise the provider must.
        let queued = {
            let mut journal = worker.journal.lock().unwrap();
            journal.enqueue_mutation(request.clone())
        };
        let Ok(row) = queued else { continue };
        let refused = worker
            .provider
            .prepare_mutation_for_operation(
                &row.id.to_string(),
                &request,
                &CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(
                refused,
                Err(MutationError::Invalid | MutationError::Conflict)
            ),
            "{label}: {refused:?}"
        );
    }
    // The queue reaches the same refusal and sends nothing.
    let first = worker.worker.run_once().await.unwrap().unwrap();
    assert!(matches!(
        first.state,
        MutationState::Failed | MutationState::Conflict
    ));
    assert_eq!(fixture.cloud.state().relocations(), 0);
    fixture.cloud.assert_rules_held();
}

#[tokio::test]
async fn ordinary_folder_moves_out_of_and_into_the_drive_root() {
    let fixture = Fixture::new().await;
    let worker = fixture.worker().await;
    let (folder, child) = {
        let mut state = fixture.cloud.state();
        let folder = state.folder(ROOT_ID, "folder");
        let child = state.folder(&folder, "child");
        (folder, child)
    };
    for (parent, name, path) in [
        (ROOT_ID, "child", "child"),
        (folder.as_str(), "child", "folder/child"),
        (ROOT_ID, "combined", "combined"),
        (folder.as_str(), "child", "folder/child"),
    ] {
        worker.index(&node(&fixture.cloud, &folder));
        let before = node(&fixture.cloud, &child);
        worker.index(&before);
        worker.applied(worker.submit(before, parent, name)).await;
        assert_eq!(fixture.cloud.state().at(path), Some(child.clone()));
    }
    fixture.cloud.assert_rules_held();
}

#[tokio::test]
async fn lost_relocation_responses_reconcile_by_identity_without_replay() {
    // Route to lose, new parent, new name, accepted renames and moves.
    for (route, moving, renaming, expected) in [
        ("/renameItems", false, true, (1, 0)),
        ("/moveItems", true, false, (0, 1)),
        ("/renameItems", true, true, (2, 1)),
        ("/moveItems", true, true, (2, 1)),
    ] {
        let fixture = Fixture::new().await;
        let worker = fixture.worker().await;
        let folder = worker.mkdir(ROOT_ID, "folder");
        let target = worker.mkdir(ROOT_ID, "target");
        let created = worker
            .journal
            .lock()
            .unwrap()
            .namespace_object(target)
            .unwrap();
        worker.applied(created.latest.unwrap()).await;
        let id = fixture.cloud.state().at("folder").unwrap();
        let parent = if moving {
            worker.local(target)
        } else {
            ROOT_ID.into()
        };
        let name = if renaming { "renamed" } else { "folder" };
        fixture.cloud.state().lose_next(route);
        let operation = worker.relocate(folder, &parent, name);
        let states = worker.settle(operation).await;
        assert_eq!(states[0], MutationState::VerifyRequired, "{route}");
        assert_eq!(states.last(), Some(&MutationState::Applied), "{route}");
        let record = worker.record(operation);
        assert!(
            matches!(&record.receipt, Some(MutationReceipt::Upsert(node))
                if node.id == id && node.kind == NodeKind::Folder && node.name == name)
        );
        let state = fixture.cloud.state();
        let path = if moving {
            format!("target/{name}")
        } else {
            name.into()
        };
        assert_eq!(state.at(&path), Some(id));
        assert_eq!(
            (state.renames.len(), state.moves.len()),
            expected,
            "{route}"
        );
        drop(state);
        fixture.cloud.assert_rules_held();
    }
}

#[tokio::test]
async fn competing_remote_relocation_is_a_conflict_before_and_after_dispatch() {
    for (moving, renaming, sent) in [
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (false, true, true),
        (true, false, true),
        (true, true, true),
    ] {
        let fixture = Fixture::new().await;
        let worker = fixture.worker().await;
        let folder = worker.mkdir(ROOT_ID, "folder");
        let target = worker.mkdir(ROOT_ID, "target");
        let created = worker
            .journal
            .lock()
            .unwrap()
            .namespace_object(target)
            .unwrap();
        worker.applied(created.latest.unwrap()).await;
        let id = fixture.cloud.state().at("folder").unwrap();
        let destination = fixture.cloud.state().at("target").unwrap();
        let parent = if moving {
            worker.local(target)
        } else {
            ROOT_ID.into()
        };
        let name = if renaming { "renamed" } else { "folder" };
        let operation = worker.relocate(folder, &parent, name);
        if sent {
            let route = if renaming {
                "/renameItems"
            } else {
                "/moveItems"
            };
            fixture.cloud.state().lose_next(route);
            let first = worker.worker.run_once().await.unwrap().unwrap();
            assert_eq!(first.state, MutationState::VerifyRequired);
        }
        let place = if sent && moving && !renaming {
            destination
        } else {
            ROOT_ID.into()
        };
        fixture
            .cloud
            .state()
            .relocate_elsewhere(&id, &place, "someone else");
        let dispatched = fixture.cloud.state().relocations();
        let states = worker.settle(operation).await;
        assert_eq!(
            states.last(),
            Some(&MutationState::Conflict),
            "moving={moving} renaming={renaming} sent={sent}"
        );
        let state = fixture.cloud.state();
        assert_eq!(state.relocations(), dispatched);
        assert_eq!(state.items[&id].name, "someone else");
        drop(state);
        fixture.cloud.assert_rules_held();
    }
}

async fn local<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap()
}
/// Wait for every queued operation, failing on the first terminal refusal.
async fn drained(session: &WritableSession) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let uploads = session.uploads(0, 100).await.unwrap();
        let mutations = session.mutations(0, 100).await.unwrap();
        let settled = uploads.iter().all(|row| row.state == UploadState::Uploaded)
            && mutations
                .iter()
                .all(|row| row.state == MutationState::Applied);
        if settled {
            return;
        }
        let states = format!(
            "uploads {:?}, mutations {:?}, issue {:?}",
            uploads.iter().map(|row| row.state).collect::<Vec<_>>(),
            mutations.iter().map(|row| row.state).collect::<Vec<_>>(),
            session.worker_issue()
        );
        let refused = uploads
            .iter()
            .any(|row| matches!(row.state, UploadState::Conflict | UploadState::Failed))
            || mutations.iter().any(|row| {
                matches!(
                    row.state,
                    MutationState::Conflict | MutationState::Failed | MutationState::NeedsReview
                )
            });
        assert!(!refused && Instant::now() < deadline, "{states}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Folder and content creation are acknowledged first. Every relocation is then
/// queued behind a held provider, so the metadata index can only ever describe
/// the places these folders had before the first of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_folders_relocate_before_reindexing_and_keep_their_children() {
    let fixture = Fixture::new().await;
    let session = fixture.mounted().await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::create_dir(root.join("one")).unwrap();
        std::fs::create_dir(root.join("two")).unwrap();
        std::fs::create_dir(root.join("shelf")).unwrap();
        std::fs::create_dir(root.join("one/inner")).unwrap();
        std::fs::write(root.join("one/note.txt"), b"kept by identity").unwrap();
    })
    .await;
    drained(&session).await;
    fixture.cloud.hold_mutations();
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::rename(root.join("one"), root.join("first")).unwrap();
        std::fs::rename(root.join("first"), root.join("two/first")).unwrap();
        std::fs::rename(root.join("two/first/inner"), root.join("shelf/lifted")).unwrap();
        std::fs::rename(root.join("two/first"), root.join("shelf/final")).unwrap();
        assert_eq!(
            std::fs::read(root.join("shelf/final/note.txt")).unwrap(),
            b"kept by identity"
        );
    })
    .await;
    assert_eq!(fixture.cloud.state().relocations(), 0);
    {
        let store = Store::open(fixture.metadata()).unwrap();
        let id = fixture.cloud.state().at("one").unwrap();
        let indexed = store.node(&fixture.scope, &id).unwrap();
        assert!(indexed.is_none_or(|node| node.name == "one"));
    }
    fixture.cloud.release_mutations();
    drained(&session).await;
    {
        let state = fixture.cloud.state();
        let note = state.at("shelf/final/note.txt").unwrap();
        assert_eq!(state.items[&note].body, b"kept by identity");
        assert!(state.at("shelf/lifted").is_some() && state.at("two").is_some());
        assert_eq!(state.items.len(), 5);
        assert_eq!((state.creates, state.registrations), (4, 1));
        assert_eq!((state.renames.len(), state.moves.len()), (5, 3));
    }
    // A second round starts from whatever the finished operations left indexed.
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::rename(root.join("shelf/final"), root.join("shelf/lifted/again")).unwrap();
        std::fs::write(root.join("shelf/lifted/again/later.txt"), b"later").unwrap();
        std::fs::rename(root.join("shelf/lifted/again"), root.join("two/settled")).unwrap();
    })
    .await;
    drained(&session).await;
    session.shutdown().await.unwrap();

    let session = fixture.mounted().await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        assert_eq!(
            std::fs::read(root.join("two/settled/note.txt")).unwrap(),
            b"kept by identity"
        );
        assert_eq!(
            std::fs::read(root.join("two/settled/later.txt")).unwrap(),
            b"later"
        );
        let mut names: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
        assert_eq!(names, ["shelf", "two"]);
    })
    .await;
    let relocations = fixture.cloud.state().relocations();
    drained(&session).await;
    assert_eq!(fixture.cloud.state().relocations(), relocations);
    session.shutdown().await.unwrap();
    fixture.cloud.assert_rules_held();
}

/// The root's listing shows a returned folder before the provider confirms the
/// move, after it does, and from a new session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_folders_move_back_into_the_drive_root() {
    fn root_shows_both_folders(root: &Path) {
        let mut names: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
        assert_eq!(names, ["combined", "outer", "plain"]);
        for name in ["plain", "combined"] {
            let note = std::fs::read(root.join(name).join("note.txt")).unwrap();
            assert_eq!(note, b"kept by identity");
        }
        assert_eq!(std::fs::read_dir(root.join("outer")).unwrap().count(), 0);
    }
    let fixture = Fixture::new().await;
    let session = fixture.mounted().await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::create_dir(root.join("outer")).unwrap();
        for name in ["plain", "other"] {
            let folder = root.join("outer").join(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("note.txt"), b"kept by identity").unwrap();
        }
    })
    .await;
    drained(&session).await;
    fixture.cloud.hold_mutations();
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::rename(root.join("outer/plain"), root.join("plain")).unwrap();
        std::fs::rename(root.join("outer/other"), root.join("combined")).unwrap();
        root_shows_both_folders(&root);
    })
    .await;
    assert_eq!(fixture.cloud.state().relocations(), 0);
    fixture.cloud.release_mutations();
    drained(&session).await;
    {
        let state = fixture.cloud.state();
        assert!(state.at("plain/note.txt").is_some() && state.at("combined/note.txt").is_some());
        assert_eq!((state.renames.len(), state.moves.len()), (2, 2));
    }
    let root = fixture.mount.path().to_owned();
    local(move || root_shows_both_folders(&root)).await;
    session.shutdown().await.unwrap();
    let session = fixture.mounted().await;
    let root = fixture.mount.path().to_owned();
    local(move || root_shows_both_folders(&root)).await;
    session.shutdown().await.unwrap();
    fixture.cloud.assert_rules_held();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_containers_packages_and_cycles_are_refused_before_the_journal() {
    let fixture = Fixture::new().await;
    {
        let mut state = fixture.cloud.state();
        let folder = state.folder(ROOT_ID, "folder");
        state.folder(&folder, "child");
        for (id, name, kind) in [
            (
                "FOLDER::com.apple.CloudDocs::box",
                "Container",
                "APP_CONTAINER",
            ),
            (
                "FOLDER::com.apple.Pages::documents",
                "Library",
                "APP_LIBRARY",
            ),
        ] {
            let id = state.add(id, ROOT_ID, name, kind);
            state.folder(&id, "owned");
        }
        let id = state.add(
            "FILE::com.apple.CloudDocs::package",
            ROOT_ID,
            "Report.pages",
            "FILE",
        );
        let package = state.items.get_mut(&id).unwrap();
        package.package = true;
        package.body = cloud::package_archive("Report.pages/Document", b"synthetic");
    }
    let session = fixture.mounted().await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        let refused = |from: &str, to: &str| {
            std::fs::rename(root.join(from), root.join(to))
                .unwrap_err()
                .raw_os_error()
                .unwrap()
        };
        for name in ["Container", "Library", "Report.pages"] {
            for to in ["renamed", &format!("folder/{name}"), "folder/combined"] {
                assert_eq!(refused(name, to), libc::EOPNOTSUPP, "{name} -> {to}");
            }
        }
        for name in ["Container", "Library"] {
            for (from, to) in [
                ("folder".to_owned(), format!("{name}/folder")),
                ("folder".to_owned(), format!("{name}/combined")),
                (format!("{name}/owned"), format!("{name}/renamed")),
                (format!("{name}/owned"), "taken".to_owned()),
            ] {
                assert_eq!(refused(&from, &to), libc::EOPNOTSUPP, "{from} -> {to}");
            }
        }
        // Linux itself refuses this one before the request reaches the mount.
        assert_eq!(refused("folder", "folder/child/folder"), libc::EINVAL);
    })
    .await;
    assert!(session.mutations(0, 10).await.unwrap().is_empty());
    assert!(session.uploads(0, 10).await.unwrap().is_empty());
    assert_eq!(fixture.cloud.state().relocations(), 0);
    session.shutdown().await.unwrap();
    fixture.cloud.assert_rules_held();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_lost_move_response_recovers_once_and_keeps_the_child() {
    let fixture = Fixture::new().await;
    let session = fixture.mounted().await;
    fixture.cloud.state().lose_next("/moveItems");
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::create_dir(root.join("source")).unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        std::fs::write(root.join("source/note.txt"), b"survives").unwrap();
    })
    .await;
    drained(&session).await;
    let root = fixture.mount.path().to_owned();
    local(move || std::fs::rename(root.join("source"), root.join("target/source")))
        .await
        .unwrap();
    drained(&session).await;
    {
        let state = fixture.cloud.state();
        assert_eq!((state.renames.len(), state.moves.len()), (0, 1));
        assert!(state.at("target/source/note.txt").is_some());
        assert_eq!(state.registrations, 1);
    }
    session.shutdown().await.unwrap();
    let session = fixture.mounted().await;
    let note = fixture.path("target/source/note.txt");
    assert_eq!(
        local(move || std::fs::read(note)).await.unwrap(),
        b"survives"
    );
    session.shutdown().await.unwrap();
    assert_eq!(fixture.cloud.state().moves.len(), 1);
    fixture.cloud.assert_rules_held();
}

/// Uploads run beside the namespace queue. A registration verifies its parent by
/// name, so our own rename of that parent must never commit underneath it,
/// whichever of the two was dispatched first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_child_upload_survives_a_concurrent_parent_relocation() {
    let fixture = Fixture::new().await;
    let session = fixture.mounted().await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        for name in ["parent", "target", "shelf"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
    })
    .await;
    drained(&session).await;
    for (round, from, to, child_first) in [
        (0, "parent", "renamed", true),
        (1, "renamed", "target/renamed", true),
        (2, "target/renamed", "shelf/combined", true),
        (3, "shelf/combined", "shelf/last", false),
    ] {
        fixture.cloud.hold_mutations();
        let (old, new) = (fixture.path(from), fixture.path(to));
        let write = move |folder: &Path| {
            let child = folder.join(format!("child-{round}.txt"));
            std::fs::write(child, format!("round {round}")).unwrap();
        };
        if child_first {
            local(move || {
                write(&old);
                std::fs::rename(old, new).unwrap();
            })
            .await;
            fixture.cloud.waiting_for(1).await;
        } else {
            let renamed = new.clone();
            local(move || std::fs::rename(old, new).unwrap()).await;
            fixture.cloud.waiting_for(1).await;
            local(move || write(&renamed)).await;
        }
        // Give the second request every chance to be dispatched too, then
        // commit in the order that breaks a name-bound registration.
        if fixture.cloud.also_waiting(2).await {
            fixture.cloud.release_relocations_first();
        } else {
            fixture.cloud.release_mutations();
        }
        drained(&session).await;
    }
    {
        let state = fixture.cloud.state();
        assert_eq!(state.registrations, 4);
        for round in 0..4 {
            let id = state.at(&format!("shelf/last/child-{round}.txt")).unwrap();
            assert_eq!(state.items[&id].body, format!("round {round}").as_bytes());
        }
    }
    session.shutdown().await.unwrap();
    fixture.cloud.assert_rules_held();
}

/// Moving or trashing a direct child advances the enclosing folder's CloudDocs
/// ETag on Apple's service (observed live on 2026-12-27 during Arm 3 cleanup).
/// Removing a now-empty folder through the mount must observe the folder's
/// current ETag, verify emptiness under it, and send that ETag to Trash rather
/// than failing with `Conflict` against the pre-empty indexed ETag.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_emptied_folder_removal_succeeds_after_child_unlink_or_move_bumps_folder_etag() {
    let fixture = Fixture::new().await;
    let (src_id, child_id, dst_id) = {
        let mut state = fixture.cloud.state();
        let src = state.folder(ROOT_ID, "src");
        let child = state.folder(&src, "child");
        let dst = state.folder(ROOT_ID, "dst");
        let file = state.add(
            "FILE::com.apple.CloudDocs::seeded-payload",
            &child,
            "payload.bin",
            "FILE",
        );
        state.items.get_mut(&file).unwrap().body = b"seeded-bytes".to_vec();
        (src, child, dst)
    };
    let session = fixture.mounted().await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        assert!(root.join("src/child/payload.bin").is_file());
        assert!(root.join("dst").is_dir());
    })
    .await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::rename(root.join("src/child"), root.join("dst/child")).unwrap();
    })
    .await;
    drained(&session).await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::remove_file(root.join("dst/child/payload.bin")).unwrap();
    })
    .await;
    drained(&session).await;
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::remove_dir(root.join("dst/child")).unwrap();
        std::fs::remove_dir(root.join("src")).unwrap();
        std::fs::remove_dir(root.join("dst")).unwrap();
    })
    .await;
    drained(&session).await;
    {
        let state = fixture.cloud.state();
        for id in [src_id, child_id, dst_id] {
            assert_eq!(
                state.items[&id].parent,
                "FOLDER::com.apple.CloudDocs::TRASH_ROOT"
            );
        }
    }
    session.shutdown().await.unwrap();
    fixture.cloud.assert_rules_held();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_non_iwork_package_token_bundles_refuse_ordinary_reads_and_mutations_and_follow_external_revision_changes()
 {
    let fixture = Fixture::new().await;
    {
        let mut state = fixture.cloud.state();
        state.folder(ROOT_ID, "move-dest");
        for (doc, name, body) in [
            ("pkg-rtfd", "Notes.rtfd", &b"rtfd-bundle-bytes"[..]),
            ("pkg-band", "Song.band", &b"garageband-bundle"[..]),
            ("pkg-raw", "RawBundle", &b"extensionless-bundle"[..]),
            ("pkg-empty", "EmptyBundle.rtfd", &b""[..]),
        ] {
            let id = state.add(
                &format!("FILE::com.apple.CloudDocs::{doc}"),
                ROOT_ID,
                name,
                "FILE",
            );
            let item = state.items.get_mut(&id).unwrap();
            item.package = true;
            item.body = body.to_vec();
        }
    }

    let (session, journal) = fixture.mounted_with_journal().await;

    // Seed draft.tmp and drain it so baseline journal operation counts are settled.
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::write(root.join("draft.tmp"), b"atomic-draft-bytes").unwrap();
    })
    .await;
    drained(&session).await;

    let uploads_before = session.uploads(0, 100).await.unwrap().len();
    let mutations_before = session.mutations(0, 100).await.unwrap().len();

    // 1 & 2. Reads and all write/namespace mutations on non-iWork package_token
    // bundles (including 0-byte EmptyBundle.rtfd) fail with EACCES and 0 journal writes.
    let root = fixture.mount.path().to_owned();
    local(move || {
        let assert_eacces = |res: std::io::Result<()>, ctx: &str| {
            let err = res.expect_err(ctx);
            assert_eq!(
                err.raw_os_error(),
                Some(libc::EACCES),
                "{ctx}: expected EACCES, got {err:?}"
            );
        };
        for name in ["Notes.rtfd", "EmptyBundle.rtfd"] {
            assert_eacces(
                std::fs::read(root.join(name)).map(|_| ()),
                &format!("read {name}"),
            );
        }
        for name in ["Notes.rtfd", "Song.band", "RawBundle", "EmptyBundle.rtfd"] {
            let target = root.join(name);
            assert_eacces(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&target)
                    .map(|_| ()),
                &format!("open(O_WRONLY) {name}"),
            );
            assert_eacces(
                std::fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(&target)
                    .map(|_| ()),
                &format!("truncate {name}"),
            );
            assert_eacces(
                std::fs::rename(root.join("draft.tmp"), &target),
                &format!("atomic replace {name}"),
            );
            assert_eq!(
                std::fs::read(root.join("draft.tmp")).unwrap(),
                b"atomic-draft-bytes",
                "draft.tmp must remain intact after refused replace of {name}"
            );
            assert_eacces(
                std::fs::rename(&target, root.join(format!("renamed-{name}"))),
                &format!("rename {name}"),
            );
            assert_eacces(
                std::fs::rename(&target, root.join("move-dest").join(name)),
                &format!("move {name}"),
            );
            assert_eacces(std::fs::remove_file(&target), &format!("unlink {name}"));
        }
    })
    .await;

    assert_eq!(
        session.uploads(0, 100).await.unwrap().len(),
        uploads_before,
        "package_token refusals must not enqueue journal uploads"
    );
    assert_eq!(
        session.mutations(0, 100).await.unwrap().len(),
        mutations_before,
        "package_token refusals must not enqueue journal mutations"
    );

    // 3. Locally mkdir'd-and-drained folder ("local-directory-<uuid>"):
    // ordinary DATA file edits/renames/unlinks succeed, while package_token .rtfd fails with EACCES.
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::create_dir(root.join("local-created")).unwrap();
    })
    .await;
    drained(&session).await;

    {
        let mut state = fixture.cloud.state();
        let remote_dir = state.at("local-created").expect("confirmed local-created");
        for (doc, name) in [
            ("nested-edit", "edit-me.txt"),
            ("nested-rename", "rename-me.txt"),
            ("nested-unlink", "unlink-me.txt"),
        ] {
            let data_id = state.add(
                &format!("FILE::com.apple.CloudDocs::{doc}"),
                &remote_dir,
                name,
                "FILE",
            );
            state.items.get_mut(&data_id).unwrap().body = b"remote-data".to_vec();
        }
        let pkg_id = state.add(
            "FILE::com.apple.CloudDocs::nested-rtfd",
            &remote_dir,
            "nested.rtfd",
            "FILE",
        );
        let pkg_item = state.items.get_mut(&pkg_id).unwrap();
        pkg_item.package = true;
        pkg_item.body = b"nested-pkg".to_vec();
    }

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let dir = fixture.path("local-created");
        let visible = local(move || {
            dir.join("edit-me.txt").exists()
                && dir.join("rename-me.txt").exists()
                && dir.join("unlink-me.txt").exists()
                && dir.join("nested.rtfd").exists()
        })
        .await;
        if visible {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "remote children inside local-created did not appear"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let local_dir = fixture.path("local-created");
    local(move || {
        for op in [
            std::fs::read(local_dir.join("nested.rtfd")).map(|_| ()),
            std::fs::OpenOptions::new()
                .write(true)
                .open(local_dir.join("nested.rtfd"))
                .map(|_| ()),
            std::fs::rename(
                local_dir.join("nested.rtfd"),
                local_dir.join("renamed-nested.rtfd"),
            ),
            std::fs::remove_file(local_dir.join("nested.rtfd")),
        ] {
            let err = op.expect_err("nested.rtfd inside local-directory must fail");
            assert_eq!(err.raw_os_error(), Some(libc::EACCES), "got {err:?}");
        }

        assert_eq!(
            std::fs::read(local_dir.join("edit-me.txt")).unwrap(),
            b"remote-data"
        );
        std::fs::write(local_dir.join("edit-me.txt"), b"edited-in-local-dir").unwrap();
        std::fs::rename(
            local_dir.join("rename-me.txt"),
            local_dir.join("renamed-ordinary.txt"),
        )
        .unwrap();
        std::fs::remove_file(local_dir.join("unlink-me.txt")).unwrap();
    })
    .await;
    drained(&session).await;

    // 4. External v1 (DATA) -> v2 (DATA) and v1 (DATA) -> v2 (PACKAGE) transitions
    // on follows_remote files validate v2 instead of wedging on stale v1.
    let root = fixture.mount.path().to_owned();
    local(move || {
        std::fs::write(root.join("follow-data.txt"), b"v1").unwrap();
        std::fs::write(root.join("follow-pkg.rtfd"), b"v1").unwrap();
    })
    .await;
    drained(&session).await;

    // Wait for local-copy maintenance to release both clean working files into follows_remote.
    let deadline = Instant::now() + Duration::from_secs(15);
    let (follow_data_remote_id, follow_pkg_remote_id) = loop {
        let root = fixture.mount.path().to_owned();
        let _ = local(move || std::fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()).await;
        let ids = {
            let state = fixture.cloud.state();
            (
                state.at("follow-data.txt").unwrap(),
                state.at("follow-pkg.rtfd").unwrap(),
            )
        };
        let ready = {
            let j = journal.lock().unwrap();
            let a = j.namespace_by_remote(&fixture.scope, &ids.0).unwrap();
            let b = j.namespace_by_remote(&fixture.scope, &ids.1).unwrap();
            a.is_some_and(|o| o.follows_remote && o.working_file.is_none())
                && b.is_some_and(|o| o.follows_remote && o.working_file.is_none())
        };
        if ready {
            break ids;
        }
        assert!(
            Instant::now() < deadline,
            "working files did not release into follows_remote"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    };

    {
        let mut state = fixture.cloud.state();
        state.edit_elsewhere(&follow_data_remote_id, false, b"v2-external-data".to_vec());
        state.edit_elsewhere(
            &follow_pkg_remote_id,
            true,
            b"v2-external-package-bundle".to_vec(),
        );
    }

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let root = fixture.mount.path().to_owned();
        let refreshed = local(move || {
            let d = std::fs::metadata(root.join("follow-data.txt"))
                .map(|m| m.len())
                .unwrap_or(0);
            let p = std::fs::metadata(root.join("follow-pkg.rtfd"))
                .map(|m| m.len())
                .unwrap_or(0);
            d == b"v2-external-data".len() as u64 && p == b"v2-external-package-bundle".len() as u64
        })
        .await;
        if refreshed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "external v2 revisions did not appear in directory listing"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let root = fixture.mount.path().to_owned();
    local(move || {
        assert_eq!(
            std::fs::read(root.join("follow-data.txt")).unwrap(),
            b"v2-external-data"
        );
        std::fs::write(root.join("follow-data.txt"), b"v3-local-after-v2").unwrap();

        for op in [
            std::fs::read(root.join("follow-pkg.rtfd")).map(|_| ()),
            std::fs::OpenOptions::new()
                .write(true)
                .open(root.join("follow-pkg.rtfd"))
                .map(|_| ()),
            std::fs::rename(
                root.join("follow-pkg.rtfd"),
                root.join("renamed-follow-pkg.rtfd"),
            ),
            std::fs::remove_file(root.join("follow-pkg.rtfd")),
        ] {
            let err = op.expect_err("v2 PACKAGE follows_remote file must fail with EACCES");
            assert_eq!(err.raw_os_error(), Some(libc::EACCES), "got {err:?}");
        }
    })
    .await;
    drained(&session).await;

    {
        let state = fixture.cloud.state();
        let final_id = state.at("follow-data.txt").unwrap();
        assert_eq!(state.items[&final_id].body, b"v3-local-after-v2");
    }

    session.shutdown().await.unwrap();
    fixture.cloud.assert_rules_held();
}

#[tokio::test]
async fn expired_session_before_dispatch_recovers_on_retry_without_needs_review_for_removes_and_relocations()
 {
    for expire_after_prepare in [false, true] {
        let fixture = Fixture::new().await;
        let worker = fixture.worker().await;
        let (
            dest_dir,
            remove_file_id,
            remove_folder_id,
            rename_file_id,
            move_file_id,
            combined_file_id,
            rename_folder_id,
            move_folder_id,
            combined_folder_id,
        ) = {
            let mut state = fixture.cloud.state();
            let dest = state.folder(ROOT_ID, "dest");
            let rf = state.add(
                "FILE::com.apple.CloudDocs::rm-file",
                ROOT_ID,
                "rm-file.txt",
                "FILE",
            );
            state.items.get_mut(&rf).unwrap().body = b"rm-bytes".to_vec();
            let rdir = state.folder(ROOT_ID, "rm-folder");
            let ren_f = state.add(
                "FILE::com.apple.CloudDocs::ren-file",
                ROOT_ID,
                "ren-file.txt",
                "FILE",
            );
            state.items.get_mut(&ren_f).unwrap().body = b"ren-bytes".to_vec();
            let mv_f = state.add(
                "FILE::com.apple.CloudDocs::mv-file",
                ROOT_ID,
                "mv-file.txt",
                "FILE",
            );
            state.items.get_mut(&mv_f).unwrap().body = b"mv-bytes".to_vec();
            let cmb_f = state.add(
                "FILE::com.apple.CloudDocs::cmb-file",
                ROOT_ID,
                "cmb-file.txt",
                "FILE",
            );
            state.items.get_mut(&cmb_f).unwrap().body = b"cmb-bytes".to_vec();
            let ren_d = state.folder(ROOT_ID, "ren-folder");
            let mv_d = state.folder(ROOT_ID, "mv-folder");
            let cmb_d = state.folder(ROOT_ID, "cmb-folder");
            (dest, rf, rdir, ren_f, mv_f, cmb_f, ren_d, mv_d, cmb_d)
        };

        for id in [
            &dest_dir,
            &remove_file_id,
            &remove_folder_id,
            &rename_file_id,
            &move_file_id,
            &combined_file_id,
            &rename_folder_id,
            &move_folder_id,
            &combined_folder_id,
        ] {
            worker.index(&node(&fixture.cloud, id));
        }

        let requests = vec![
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::RemoveFile {
                    before: node(&fixture.cloud, &remove_file_id),
                },
            },
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::RemoveFolder {
                    before: node(&fixture.cloud, &remove_folder_id),
                },
            },
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::Relocate {
                    before: node(&fixture.cloud, &rename_file_id),
                    parent: ROOT_ID.into(),
                    name: "ren-file-after.txt".into(),
                },
            },
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::Relocate {
                    before: node(&fixture.cloud, &move_file_id),
                    parent: dest_dir.clone(),
                    name: "mv-file.txt".into(),
                },
            },
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::Relocate {
                    before: node(&fixture.cloud, &combined_file_id),
                    parent: dest_dir.clone(),
                    name: "cmb-file-after.txt".into(),
                },
            },
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::Relocate {
                    before: node(&fixture.cloud, &rename_folder_id),
                    parent: ROOT_ID.into(),
                    name: "ren-folder-after".into(),
                },
            },
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::Relocate {
                    before: node(&fixture.cloud, &move_folder_id),
                    parent: dest_dir.clone(),
                    name: "mv-folder".into(),
                },
            },
            MutationRequest {
                scope: worker.scope.clone(),
                intent: MutationIntent::Relocate {
                    before: node(&fixture.cloud, &combined_folder_id),
                    parent: dest_dir.clone(),
                    name: "cmb-folder-after".into(),
                },
            },
        ];

        let mut op_ids = Vec::new();
        for req in &requests {
            let mut j = worker.journal.lock().unwrap();
            op_ids.push(j.enqueue_mutation(req.clone()).unwrap().id);
        }
        if expire_after_prepare {
            for (req, &id) in requests.iter().zip(&op_ids) {
                fixture.cloud.state().reject_auth_status = None;
                let prepared = worker
                    .provider
                    .prepare_mutation_for_operation(&id.to_string(), req, &CancellationToken::new())
                    .await
                    .unwrap()
                    .expect("prepared item");
                {
                    let mut j = worker.journal.lock().unwrap();
                    let claimed = j.claim_mutation().unwrap().unwrap();
                    assert_eq!(claimed.id, id);
                    j.record_prepared_mutation(claimed.id, claimed.attempt.unwrap(), prepared)
                        .unwrap();
                    j.defer_mutation(
                        claimed.id,
                        claimed.attempt.unwrap(),
                        MutationState::Failed,
                        Duration::ZERO,
                    )
                    .unwrap();
                    j.request_mutation_retry(id).unwrap();
                }
                let reconciled = worker.worker.run_once().await.unwrap().unwrap();
                assert_eq!(reconciled.id, id);
                assert_eq!(reconciled.state, MutationState::Pending);

                fixture.cloud.state().reject_auth_status = Some(421);
                let res = worker
                    .worker
                    .run_once()
                    .await
                    .unwrap()
                    .expect("mutation attempted in mutate_operation under 421");
                assert_eq!(res.id, id);
                assert_eq!(
                    res.state,
                    MutationState::Failed,
                    "post-prepare expired session must surface Failed, never {:?} (issue={:?})",
                    res.state,
                    res.issue
                );
                assert_eq!(
                    res.issue.as_deref(),
                    Some(
                        cirrove_core::ProviderError::Authentication
                            .to_string()
                            .as_str()
                    )
                );
            }
        } else {
            fixture.cloud.state().reject_auth_status = Some(401);
            for &id in &op_ids {
                let res = worker
                    .worker
                    .run_once()
                    .await
                    .unwrap()
                    .expect("mutation attempted under expired session");
                assert_eq!(res.id, id);
                assert_eq!(
                    res.state,
                    MutationState::Failed,
                    "pre-prepare expired session must surface Failed, never {:?} (issue={:?})",
                    res.state,
                    res.issue
                );
                assert_eq!(
                    res.issue.as_deref(),
                    Some(
                        cirrove_core::ProviderError::Authentication
                            .to_string()
                            .as_str()
                    )
                );
            }
        }
        assert_eq!(fixture.cloud.state().relocations(), 0);

        // Restore valid session and click "Try again" (request_mutation_retry).
        fixture.cloud.state().reject_auth_status = None;
        {
            let mut j = worker.journal.lock().unwrap();
            for &id in &op_ids {
                j.request_mutation_retry(id).unwrap();
            }
        }

        for &id in &op_ids {
            let states = worker.settle(id).await;
            assert_eq!(
                states.last().copied(),
                Some(MutationState::Applied),
                "mutation {id} wedged in {states:?} after reauth retry (expire_after_prepare={expire_after_prepare})"
            );
        }

        {
            let state = fixture.cloud.state();
            assert_eq!(
                state.items[&remove_file_id].parent,
                "FOLDER::com.apple.CloudDocs::TRASH_ROOT"
            );
            assert_eq!(
                state.items[&remove_folder_id].parent,
                "FOLDER::com.apple.CloudDocs::TRASH_ROOT"
            );
            assert!(state.at("ren-file-after.txt").is_some());
            assert!(state.at("dest/mv-file.txt").is_some());
            assert!(state.at("dest/cmb-file-after.txt").is_some());
            assert!(state.at("ren-folder-after").is_some());
            assert!(state.at("dest/mv-folder").is_some());
            assert!(state.at("dest/cmb-folder-after").is_some());
        }
        fixture.cloud.assert_rules_held();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn keep_both_against_real_icloud_drive_refuses_conflicted_bundle_flipped_to_package_token_and_preserves_export_uuid()
 {
    use cirrove_service::{
        SelectedMountRequest,
        accounts::Settings,
        check_keep_both_selected, keep_both_selected,
        manager::{Manager, ProviderFactory, WriteFactory},
        serve_managed,
    };

    let mut fixture = Fixture::new().await;
    fixture.account.enabled = true;
    fixture.account.label = "synthetic-icloud-keep-both".into();
    fixture.account.identity.tenant_id.clear();
    fixture.account.identity.graph_user_id.clear();

    let (bundle_id, ordinary_id) = {
        let mut state = fixture.cloud.state();
        let bundle = state.add(
            "FILE::com.apple.CloudDocs::flipped-rtfd",
            ROOT_ID,
            "Bundle.rtfd",
            "FILE",
        );
        state.items.get_mut(&bundle).unwrap().body = b"v1-data-rtfd".to_vec();
        let ordinary = state.add(
            "FILE::com.apple.CloudDocs::ordinary-note",
            ROOT_ID,
            "Ordinary.txt",
            "FILE",
        );
        state.items.get_mut(&ordinary).unwrap().body = b"v1-ordinary".to_vec();
        (bundle, ordinary)
    };

    {
        std::fs::create_dir_all(fixture.metadata().parent().unwrap()).unwrap();
        let mut store = Store::open(fixture.metadata()).unwrap();
        store
            .observe_node(&fixture.scope, &node(&fixture.cloud, &bundle_id))
            .unwrap();
        store
            .observe_node(&fixture.scope, &node(&fixture.cloud, &ordinary_id))
            .unwrap();
    }

    let journal_dir = fixture
        .state
        .path()
        .join("accounts")
        .join(&fixture.account.id)
        .join("journal");
    let (bundle_op, ordinary_op) = {
        let mut j =
            UploadJournal::open(&journal_dir, &fixture.account.id, 64 * 1024 * 1024).unwrap();
        let bundle_wf = j
            .create_working(
                fixture.scope.clone(),
                node(&fixture.cloud, &bundle_id),
                false,
                &b"v1-data-rtfd"[..],
            )
            .unwrap();
        j.write_working(bundle_wf.id, 0, b"local-edited-rtfd-bytes")
            .unwrap();
        j.seal_working(bundle_wf.id).unwrap();
        let bundle_claimed = j.claim_next().unwrap().expect("bundle replace queued");
        j.stop_attempt(
            bundle_claimed.id,
            bundle_claimed.attempt.unwrap(),
            UploadState::Conflict,
        )
        .unwrap();

        let ordinary_wf = j
            .create_working(
                fixture.scope.clone(),
                node(&fixture.cloud, &ordinary_id),
                false,
                &b"v1-ordinary"[..],
            )
            .unwrap();
        j.write_working(ordinary_wf.id, 0, b"local-edited-ordinary")
            .unwrap();
        j.seal_working(ordinary_wf.id).unwrap();
        let ordinary_claimed = j.claim_next().unwrap().expect("ordinary replace queued");
        j.stop_attempt(
            ordinary_claimed.id,
            ordinary_claimed.attempt.unwrap(),
            UploadState::Conflict,
        )
        .unwrap();
        (bundle_claimed.id, ordinary_claimed.id)
    };

    // Another device flips Bundle.rtfd from data_token to package_token, and
    // edits Ordinary.txt while keeping data_token.
    {
        let mut state = fixture.cloud.state();
        state.edit_elsewhere(&bundle_id, true, b"v2-package-rtfd".to_vec());
        state.edit_elsewhere(&ordinary_id, false, b"v2-ordinary-remote".to_vec());
    }

    let settings = Settings {
        version: 2,
        accounts: vec![fixture.account.clone()],
    };
    settings.validate().unwrap();
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(fixture.state.path().join("accounts.json"))
            .unwrap();
        f.write_all(&serde_json::to_vec(&settings).unwrap())
            .unwrap();
        f.sync_all().unwrap();
    }

    let cancel = CancellationToken::new();
    let read_factory: ProviderFactory = Arc::new({
        let state_dir = fixture.state.path().to_owned();
        move |account| {
            let scope = Scope {
                account: account.id.clone(),
                provider: "icloud".into(),
                collection: account.drive.id.clone(),
            };
            let drive = ICloudDrive::on_demand_from_sealed_session(
                scope,
                account.identity.username.clone(),
                account.credential_id.clone(),
                &state_dir,
            )?
            .with_package_artifacts(&state_dir, account.cache_bytes)?;
            Ok(Arc::new(drive))
        }
    });
    let write_factory: WriteFactory = Arc::new(|account, context| {
        cirrove_service::accounts::write_provider_with_context(account, context)
    });
    let (manager, manager_worker) = Manager::start_with_providers(
        fixture.state.path().to_owned(),
        cancel.clone(),
        read_factory,
        Some(write_factory),
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let status = manager.status.read().await;
            if status
                .first()
                .is_some_and(|a| a.mounted && a.writable_mount == Some(true))
            {
                break;
            }
            drop(status);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("writable iCloud Manager mount became ready");

    let socket = fixture.state.path().join("run/control");
    let status_db = fixture.state.path().join("status.sqlite");
    let server = tokio::spawn({
        let (socket, manager, cancel) = (socket.clone(), manager.clone(), cancel.clone());
        async move { serve_managed(status_db, socket, cancel, Some(manager)).await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !socket.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("control socket ready");

    let selected = SelectedMountRequest {
        label: fixture.account.label.clone(),
        account: fixture.account.id.clone(),
        provider: "icloud".into(),
        drive: fixture.account.drive.id.clone(),
        root: fixture.account.root_id.clone(),
        mount: fixture.account.mount_path.clone(),
    };

    let check = check_keep_both_selected(&socket, &selected).await.unwrap();
    assert_eq!(
        (check.considered, check.passed, check.location_mismatch),
        (2, 1, 0),
        "Bundle.rtfd flipped to package_token must fail validate_write_target in check_keep_both"
    );

    let reply = keep_both_selected(&socket, &selected).await.unwrap();
    assert_eq!(
        (reply.considered, reply.kept),
        (2, 1),
        "only Ordinary.txt may be rescued; flipped Bundle.rtfd must stay untouched"
    );

    cancel.cancel();
    manager_worker.await.unwrap();
    let _ = server.await;

    let j = UploadJournal::open(&journal_dir, &fixture.account.id, 64 * 1024 * 1024).unwrap();
    let bundle_row = j.get(bundle_op).unwrap();
    assert_eq!(bundle_row.state, UploadState::Conflict);
    assert_eq!(bundle_row.size, b"local-edited-rtfd-bytes".len() as u64);
    j.local_export_source(bundle_op)
        .expect("Bundle.rtfd original export-save UUID must remain exportable");
    assert_eq!(j.get(ordinary_op).unwrap().state, UploadState::Resolved);
    drop(j);

    fixture.cloud.assert_rules_held();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback TLS; no Apple credentials"]
async fn mounted_keep_both_rescues_two_identity_replacement_and_refuses_deleted_or_package_successor()
 {
    use cirrove_service::{
        SelectedMountRequest,
        accounts::Settings,
        check_keep_both_selected, keep_both_selected,
        manager::{Manager, ProviderFactory, WriteFactory},
        serve_managed,
    };

    let mut fixture = Fixture::new().await;
    fixture.account.enabled = true;
    fixture.account.label = "synthetic-icloud-two-id-keep-both".into();
    fixture.account.identity.tenant_id.clear();
    fixture.account.identity.graph_user_id.clear();

    const TRASH: &str = "FOLDER::com.apple.CloudDocs::TRASH_ROOT";
    let (sub_id, report_old, deleted_old, bundle_old, folder_old) = {
        let mut state = fixture.cloud.state();
        let sub = state.folder(ROOT_ID, "Projects");
        let report = state.add(
            "FILE::com.apple.CloudDocs::two-id-report-v1",
            &sub,
            "report.txt",
            "FILE",
        );
        state.items.get_mut(&report).unwrap().body = b"v1-report".to_vec();
        let deleted = state.add(
            "FILE::com.apple.CloudDocs::two-id-deleted-v1",
            &sub,
            "deleted.txt",
            "FILE",
        );
        state.items.get_mut(&deleted).unwrap().body = b"v1-deleted".to_vec();
        let bundle = state.add(
            "FILE::com.apple.CloudDocs::two-id-bundle-v1",
            &sub,
            "bundle.rtfd",
            "FILE",
        );
        state.items.get_mut(&bundle).unwrap().body = b"v1-bundle-data".to_vec();
        let turned = state.add(
            "FILE::com.apple.CloudDocs::two-id-turned-v1",
            &sub,
            "turned-folder",
            "FILE",
        );
        state.items.get_mut(&turned).unwrap().body = b"v1-flat".to_vec();
        (sub, report, deleted, bundle, turned)
    };

    {
        std::fs::create_dir_all(fixture.metadata().parent().unwrap()).unwrap();
        let mut store = Store::open(fixture.metadata()).unwrap();
        for id in [&report_old, &deleted_old, &bundle_old, &folder_old] {
            store
                .observe_node(&fixture.scope, &node(&fixture.cloud, id))
                .unwrap();
        }
    }

    let journal_dir = fixture
        .state
        .path()
        .join("accounts")
        .join(&fixture.account.id)
        .join("journal");
    let (report_op, deleted_op, bundle_op, folder_op) = {
        let mut j =
            UploadJournal::open(&journal_dir, &fixture.account.id, 64 * 1024 * 1024).unwrap();
        let mut conflict = |item_id: &str, orig: &[u8], local: &[u8]| {
            let wf = j
                .create_working(
                    fixture.scope.clone(),
                    node(&fixture.cloud, item_id),
                    false,
                    orig,
                )
                .unwrap();
            j.write_working(wf.id, 0, local).unwrap();
            j.seal_working(wf.id).unwrap();
            let claimed = j.claim_next().unwrap().expect("replace queued");
            j.stop_attempt(claimed.id, claimed.attempt.unwrap(), UploadState::Conflict)
                .unwrap();
            claimed.id
        };
        (
            conflict(&report_old, b"v1-report", b"local-report-conflict"),
            conflict(&deleted_old, b"v1-deleted", b"local-deleted-conflict"),
            conflict(&bundle_old, b"v1-bundle-data", b"local-bundle-conflict"),
            conflict(&folder_old, b"v1-flat", b"local-turned-folder-conflict"),
        )
    };

    {
        let mut state = fixture.cloud.state();
        state.relocate_elsewhere(&report_old, TRASH, "report 2.txt");
        let report_new = state.add(
            "FILE::com.apple.CloudDocs::two-id-report-v2",
            &sub_id,
            "report.txt",
            "FILE",
        );
        state.items.get_mut(&report_new).unwrap().body = b"v2-remote-report".to_vec();

        state.relocate_elsewhere(&deleted_old, TRASH, "deleted 2.txt");

        state.relocate_elsewhere(&bundle_old, TRASH, "bundle 2.rtfd");
        let bundle_new = state.add(
            "FILE::com.apple.CloudDocs::two-id-bundle-v2",
            &sub_id,
            "bundle.rtfd",
            "FILE",
        );
        state.items.get_mut(&bundle_new).unwrap().package = true;
        state.items.get_mut(&bundle_new).unwrap().body = b"v2-remote-bundle-pkg".to_vec();

        state.relocate_elsewhere(&folder_old, TRASH, "turned-folder 2");
        state.folder(&sub_id, "turned-folder");
    }

    let settings = Settings {
        version: 2,
        accounts: vec![fixture.account.clone()],
    };
    settings.validate().unwrap();
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(fixture.state.path().join("accounts.json"))
            .unwrap();
        f.write_all(&serde_json::to_vec(&settings).unwrap())
            .unwrap();
        f.sync_all().unwrap();
    }

    let cancel = CancellationToken::new();
    let read_factory: ProviderFactory = Arc::new({
        let state_dir = fixture.state.path().to_owned();
        move |account| {
            let scope = Scope {
                account: account.id.clone(),
                provider: "icloud".into(),
                collection: account.drive.id.clone(),
            };
            let drive = ICloudDrive::on_demand_from_sealed_session(
                scope,
                account.identity.username.clone(),
                account.credential_id.clone(),
                &state_dir,
            )?
            .with_package_artifacts(&state_dir, account.cache_bytes)?;
            Ok(Arc::new(drive))
        }
    });
    let write_factory: WriteFactory = Arc::new(|account, context| {
        cirrove_service::accounts::write_provider_with_context(account, context)
    });
    let (manager, manager_worker) = Manager::start_with_providers(
        fixture.state.path().to_owned(),
        cancel.clone(),
        read_factory,
        Some(write_factory),
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let status = manager.status.read().await;
            if status
                .first()
                .is_some_and(|a| a.mounted && a.writable_mount == Some(true))
            {
                break;
            }
            drop(status);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("writable iCloud Manager mount became ready");

    let socket = fixture.state.path().join("run/control");
    let status_db = fixture.state.path().join("status.sqlite");
    let server = tokio::spawn({
        let (socket, manager, cancel) = (socket.clone(), manager.clone(), cancel.clone());
        async move { serve_managed(status_db, socket, cancel, Some(manager)).await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !socket.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("control socket ready");

    let selected = SelectedMountRequest {
        label: fixture.account.label.clone(),
        account: fixture.account.id.clone(),
        provider: "icloud".into(),
        drive: fixture.account.drive.id.clone(),
        root: fixture.account.root_id.clone(),
        mount: fixture.account.mount_path.clone(),
    };

    let check = check_keep_both_selected(&socket, &selected).await.unwrap();
    assert_eq!(
        (check.considered, check.passed, check.location_mismatch),
        (4, 1, 0),
        "two-ID DATA replacement must pass while deleted, package_token and folder successors are refused"
    );

    let reply = keep_both_selected(&socket, &selected).await.unwrap();
    assert_eq!(
        (reply.considered, reply.kept),
        (4, 1),
        "only report.txt two-ID DATA replacement may be rescued"
    );

    cancel.cancel();
    manager_worker.await.unwrap();
    let _ = server.await;

    let j = UploadJournal::open(&journal_dir, &fixture.account.id, 64 * 1024 * 1024).unwrap();
    assert_eq!(j.get(report_op).unwrap().state, UploadState::Resolved);
    for untouched_op in [deleted_op, bundle_op, folder_op] {
        assert_eq!(j.get(untouched_op).unwrap().state, UploadState::Conflict);
        j.local_export_source(untouched_op)
            .expect("refused conflict export-save UUID must remain valid");
    }
    drop(j);

    fixture.cloud.assert_rules_held();
}
