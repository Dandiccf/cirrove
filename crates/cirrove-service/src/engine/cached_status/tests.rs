#![allow(clippy::unwrap_used)]
use super::*;
use cirrove_core::{MetadataProvider, NodeKind};

struct NoNetwork;
#[async_trait::async_trait]
impl MetadataProvider for NoNetwork {
    fn provider_id(&self) -> &'static str {
        "fixture"
    }
    async fn changes(
        &self,
        _: &Scope,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::ChangePage, ProviderError> {
        panic!("status contacted provider")
    }
}
#[async_trait::async_trait]
impl ReadProvider for NoNetwork {
    async fn node(
        &self,
        _: &Scope,
        _: &str,
        _: &CancellationToken,
    ) -> std::result::Result<Node, ProviderError> {
        panic!("status fetched metadata")
    }
    async fn children(
        &self,
        _: &Scope,
        _: &str,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::DirectoryPage, ProviderError> {
        panic!("status hydrated an export")
    }
    async fn read_range(
        &self,
        _: &Scope,
        _: &Node,
        _: u64,
        _: u32,
        _: &CancellationToken,
    ) -> std::result::Result<Vec<u8>, ProviderError> {
        panic!("status downloaded content")
    }
}
fn node(id: &str, folder: bool) -> Node {
    Node {
        id: id.into(),
        name: id.into(),
        parent_id: Some("root".into()),
        kind: if folder {
            NodeKind::Folder
        } else {
            NodeKind::File
        },
        size: 10,
        etag: Some("v1".into()),
        content_version: None,
        modified_unix: 0,
        target: None,
        package: false,
    }
}
#[tokio::test]
async fn cached_status_reports_pins_and_refuses_cold_exports_without_provider_calls() {
    let temp = tempfile::tempdir().unwrap();
    let mut account = crate::engine::discovery::fixture_account(temp.path().join("mount"));
    account.cache_bytes = 64 * 1024 * 1024;
    let engine = Engine::new(account, Arc::new(NoNetwork), temp.path().join("engine"))
        .await
        .unwrap();
    let scope = engine.scope(&engine.account.drive.id);
    let mut root = node("root", true);
    root.parent_id = None;
    let file = node("file", false);
    let mut package = node("export.gsheet", true);
    package.package = true;
    let mut store = Store::open(&engine.db).unwrap();
    store.observe_node(&scope, &root).unwrap();
    store
        .observe_directory(&scope, "root", &[file, package])
        .unwrap();
    engine
        .pin(scope.clone(), "file".into(), false, 1024)
        .await
        .unwrap()
        .unwrap();
    let states = engine
        .cached_path_states(&[
            "file".into(),
            "export.gsheet".into(),
            "export.gsheet/xlsx".into(),
            "missing".into(),
            "../file".into(),
        ])
        .await
        .unwrap();
    assert_eq!(states[0].pinned.as_deref(), Some("direct"));
    assert!(states[0].can_pin);
    assert!(!states[1].can_pin);
    assert!(states[2..].iter().all(|s| s.refusal.is_some()));
    assert!(
        engine
            .status_children(&scope, "export.gsheet", true)
            .await
            .is_err()
    );
    assert!(engine.status_node(&scope, "missing", true).await.is_err());
}

#[tokio::test]
async fn cached_status_does_not_fetch_missing_ancestors_when_checking_inherited_pins() {
    let temp = tempfile::tempdir().unwrap();
    let mut account = crate::engine::discovery::fixture_account(temp.path().join("mount"));
    account.cache_bytes = 64 * 1024 * 1024;
    let engine = Engine::new(account, Arc::new(NoNetwork), temp.path().join("engine"))
        .await
        .unwrap();
    let scope = engine.scope(&engine.account.drive.id);
    let mut root = node("root", true);
    root.parent_id = Some("unindexed-parent".into());
    Store::open(&engine.db)
        .unwrap()
        .observe_node(&scope, &root)
        .unwrap();
    engine
        .pin(scope, "unrelated-folder".into(), true, 1024)
        .await
        .unwrap()
        .unwrap();
    let states = engine.cached_path_states(&["".into()]).await.unwrap();
    assert_eq!(states[0].item, "root");
    assert_eq!(states[0].pinned, None);
}

struct NoNetworkOnDemand;
#[async_trait::async_trait]
impl MetadataProvider for NoNetworkOnDemand {
    fn provider_id(&self) -> &'static str {
        "icloud"
    }
    async fn changes(
        &self,
        _: &Scope,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::ChangePage, ProviderError> {
        panic!("wastebasket contacted provider changes")
    }
}
#[async_trait::async_trait]
impl ReadProvider for NoNetworkOnDemand {
    fn unknown_directories_require_fetch(&self) -> bool {
        true
    }
    async fn node(
        &self,
        _: &Scope,
        _: &str,
        _: &CancellationToken,
    ) -> std::result::Result<Node, ProviderError> {
        panic!("wastebasket fetched node")
    }
    async fn children(
        &self,
        _: &Scope,
        _: &str,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::DirectoryPage, ProviderError> {
        panic!("wastebasket fetched live root children")
    }
    async fn read_range(
        &self,
        _: &Scope,
        _: &Node,
        _: u64,
        _: u32,
        _: &CancellationToken,
    ) -> std::result::Result<Vec<u8>, ProviderError> {
        panic!("wastebasket read content")
    }
}

#[tokio::test]
async fn wastebasket_checks_only_cached_root_without_touching_activity_or_fetching_provider() {
    let temp = tempfile::tempdir().unwrap();
    let mut account = crate::engine::discovery::fixture_account(temp.path().join("mount"));
    account.cache_bytes = 64 * 1024 * 1024;
    let engine = Engine::new(
        account,
        Arc::new(NoNetworkOnDemand),
        temp.path().join("engine"),
    )
    .await
    .unwrap();
    let scope = engine.scope(&engine.account.drive.id);

    // Cold unindexed root: must return None without calling provider.children or touching activity.
    assert_eq!(engine.wastebasket().await, None);
    assert!(engine.active_directory_parents().is_empty());

    let mut root = node("root", true);
    root.parent_id = None;
    let trash = node(".Trash-1000", true);
    let mut store = Store::open(&engine.db).unwrap();
    store.observe_node(&scope, &root).unwrap();
    store.observe_directory(&scope, "root", &[trash]).unwrap();

    assert_eq!(engine.wastebasket().await.as_deref(), Some(".Trash-1000"));
    assert!(
        engine.active_directory_parents().is_empty(),
        "wastebasket status poll must never renew a DirectoryActivity lease on root"
    );
}

struct PolledDirectoriesProvider {
    changed: std::sync::Mutex<Vec<String>>,
    fetched: std::sync::Mutex<Vec<String>>,
    auth_expired: std::sync::atomic::AtomicBool,
    throttled_secs: std::sync::atomic::AtomicU64,
}

#[async_trait::async_trait]
impl MetadataProvider for PolledDirectoriesProvider {
    fn provider_id(&self) -> &'static str {
        "icloud"
    }
    fn feed_mode(&self) -> cirrove_core::FeedMode {
        cirrove_core::FeedMode::Incremental
    }
    fn drain_polled_changed_directories(&self, _: &Scope) -> Vec<String> {
        std::mem::take(&mut *self.changed.lock().unwrap())
    }
    async fn changes(
        &self,
        _: &Scope,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::ChangePage, ProviderError> {
        let mut root = node("root", true);
        root.parent_id = None;
        Ok(cirrove_core::ChangePage {
            changes: vec![cirrove_core::Change::Upsert(root)],
            checkpoint: cirrove_core::Checkpoint::Complete(cirrove_core::Cursor(
                "on-demand-root-ready".into(),
            )),
        })
    }
}

#[async_trait::async_trait]
impl ReadProvider for PolledDirectoriesProvider {
    fn unknown_directories_require_fetch(&self) -> bool {
        true
    }
    async fn node(
        &self,
        _: &Scope,
        _: &str,
        _: &CancellationToken,
    ) -> std::result::Result<Node, ProviderError> {
        Err(ProviderError::NotFound)
    }
    async fn children(
        &self,
        _: &Scope,
        parent: &str,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::DirectoryPage, ProviderError> {
        self.fetched.lock().unwrap().push(parent.to_owned());
        if self.auth_expired.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ProviderError::Authentication);
        }
        let throttle = self
            .throttled_secs
            .load(std::sync::atomic::Ordering::SeqCst);
        if throttle > 0 {
            return Err(ProviderError::Throttled(Duration::from_secs(throttle)));
        }
        let mut child = node(&format!("child-of-{parent}"), false);
        child.parent_id = Some(parent.to_owned());
        Ok(cirrove_core::DirectoryPage {
            nodes: vec![child],
            next: None,
        })
    }
    async fn read_range(
        &self,
        _: &Scope,
        _: &Node,
        _: u64,
        _: u32,
        _: &CancellationToken,
    ) -> std::result::Result<Vec<u8>, ProviderError> {
        Err(ProviderError::Unavailable)
    }
}

#[tokio::test]
async fn poll_drains_changed_directories_for_cached_and_active_folders_only_and_directory_auth_failure_marks_feed_sign_in_required()
 {
    let temp = tempfile::tempdir().unwrap();
    let mut account = crate::engine::discovery::fixture_account(temp.path().join("mount"));
    account.poll_seconds = 3600;
    account.cache_bytes = 64 * 1024 * 1024;
    let provider = Arc::new(PolledDirectoriesProvider {
        changed: std::sync::Mutex::new(Vec::new()),
        fetched: std::sync::Mutex::new(Vec::new()),
        auth_expired: std::sync::atomic::AtomicBool::new(false),
        throttled_secs: std::sync::atomic::AtomicU64::new(0),
    });
    let engine = Engine::new(account, provider.clone(), temp.path().join("engine"))
        .await
        .unwrap();
    let scope = engine.scope(&engine.account.drive.id);

    // Complete initial baseline cursor (poll #1), matching ICloudDrive's on-demand lifecycle.
    crate::refresh(
        provider.as_ref(),
        &scope,
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();

    // Seed a cached directory snapshot for cached-idle-folder WITHOUT touching DirectoryActivity.
    {
        let mut store = Store::open(&engine.db).unwrap();
        store
            .observe_node(&scope, &node("cached-idle-folder", true))
            .unwrap();
        store
            .observe_directory(&scope, "cached-idle-folder", &[])
            .unwrap();
        store
            .observe_node(&scope, &node("active-folder", true))
            .unwrap();
        store
            .observe_node(&scope, &node("cold-unvisited-folder", true))
            .unwrap();
    }
    // Visit active-folder so it holds an active DirectoryActivity lease, then clear initial fetch count.
    assert_eq!(
        engine
            .children(&scope, "active-folder")
            .await
            .unwrap()
            .len(),
        1
    );
    provider.fetched.lock().unwrap().clear();
    *provider.changed.lock().unwrap() = vec![
        "cached-idle-folder".into(),
        "active-folder".into(),
        "cold-unvisited-folder".into(),
    ];

    engine.start().await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let seen = provider.fetched.lock().unwrap().clone();
        if seen.iter().any(|d| d == "cached-idle-folder")
            && seen.iter().any(|d| d == "active-folder")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "polled changed directories were not refreshed: {seen:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !provider
            .fetched
            .lock()
            .unwrap()
            .iter()
            .any(|d| d == "cold-unvisited-folder"),
        "cold unvisited folder must never be fetched by root poll hints"
    );
    assert!(
        !engine
            .active_directory_parents()
            .iter()
            .any(|d| d == "cached-idle-folder"),
        "one-shot refresh of a cached idle folder must not acquire a DirectoryActivity lease"
    );
    assert_eq!(engine.health().await[0].state, "ready");

    // Expire session and trigger a directory fetch; feed health must immediately transition
    // to sign_in_required and DirectoryActivity must pause further active folder fetches.
    for i in 0..8 {
        engine
            .activity
            .touch(&scope, &format!("extra-active-folder-{i}"));
    }
    provider.fetched.lock().unwrap().clear();
    provider
        .auth_expired
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        engine.fetch_directory(&scope, "cached-idle-folder").await,
        Err(ProviderError::Authentication)
    ));
    let health = engine.health().await;
    assert_eq!(health[0].state, "sign_in_required");
    assert_eq!(
        health[0].message.as_deref(),
        Some(ProviderError::Authentication.to_string().as_str())
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        provider.fetched.lock().unwrap().as_slice(),
        &["cached-idle-folder"],
        "DirectoryActivity must pause all other active folders after Authentication failure"
    );
    engine.stop().await;
}

#[tokio::test]
async fn poll_round_short_circuits_changed_directories_on_auth_or_throttle_without_clobbering_health()
 {
    for (auth_failure, expected_state) in [(true, "sign_in_required"), (false, "throttled")] {
        let temp = tempfile::tempdir().unwrap();
        let mut account = crate::engine::discovery::fixture_account(temp.path().join("mount"));
        account.poll_seconds = 3600;
        account.cache_bytes = 64 * 1024 * 1024;
        let provider = Arc::new(PolledDirectoriesProvider {
            changed: std::sync::Mutex::new(vec!["dir1".into(), "dir2".into(), "dir3".into()]),
            fetched: std::sync::Mutex::new(Vec::new()),
            auth_expired: std::sync::atomic::AtomicBool::new(auth_failure),
            throttled_secs: std::sync::atomic::AtomicU64::new(if auth_failure { 0 } else { 30 }),
        });
        let engine = Engine::new(account, provider.clone(), temp.path().join("engine"))
            .await
            .unwrap();
        let scope = engine.scope(&engine.account.drive.id);

        crate::refresh(
            provider.as_ref(),
            &scope,
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();

        {
            let mut store = Store::open(&engine.db).unwrap();
            for dir in ["dir1", "dir2", "dir3"] {
                store.observe_node(&scope, &node(dir, true)).unwrap();
                store.observe_directory(&scope, dir, &[]).unwrap();
            }
        }

        engine.start().await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if !provider.fetched.lock().unwrap().is_empty() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "Engine::poll never attempted dir1"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Allow Engine::poll to finish its post-drain health persistence step.
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert_eq!(
            provider.fetched.lock().unwrap().as_slice(),
            &["dir1"],
            "refresh_polled_changed_directories must short-circuit after dir1 ({expected_state})"
        );
        let live_health = engine.health().await;
        assert_eq!(
            live_health[0].state, expected_state,
            "Engine::poll must not clobber {expected_state} back to ready"
        );
        let persisted_json = Store::open(&engine.db)
            .unwrap()
            .health(&scope)
            .unwrap()
            .expect("persisted feed health");
        let persisted: serde_json::Value = serde_json::from_str(&persisted_json).unwrap();
        assert_eq!(persisted["state"].as_str(), Some(expected_state));

        engine.stop().await;
    }
}
