//! A linked drive must still be subscribed after a transient store failure,
//! without waiting for the next successful feed poll.
#![allow(clippy::unwrap_used)]
use super::*;
use cirrove_auth::{AccessMode, AppRegistration, Identity};
use cirrove_core::{
    Change, ChangePage, Checkpoint, Cursor, DirectoryPage, MetadataProvider, NodeKind, RemoteRef,
};
use cirrove_onedrive::DriveInfo;
use std::time::Instant;

#[derive(Default)]
pub(super) struct LinkedLibrary {
    pub(super) linked: AtomicBool,
    pub(super) primary_changes: AtomicU64,
    /// Deliver the primary drive's baseline in two pages, the way a real
    /// drive with more items than one delta page holds arrives.
    pub(super) paged_baseline: AtomicBool,
}
impl LinkedLibrary {
    fn folder(id: &str, name: &str) -> Node {
        Node {
            package: false,
            id: id.into(),
            parent_id: None,
            name: name.into(),
            kind: NodeKind::Folder,
            size: 0,
            modified_unix: 0,
            etag: Some("1".into()),
            content_version: None,
            target: None,
        }
    }
    fn shortcut() -> Node {
        Node {
            package: false,
            id: "shared-library".into(),
            parent_id: Some("root".into()),
            name: "Shared library".into(),
            kind: NodeKind::Shortcut,
            size: 0,
            modified_unix: 0,
            etag: Some("1".into()),
            content_version: None,
            target: Some(Box::new(RemoteRef {
                collection: "linked".into(),
                item: "linked-root".into(),
                kind: Some(NodeKind::Folder),
            })),
        }
    }
}
#[async_trait::async_trait]
impl MetadataProvider for LinkedLibrary {
    fn provider_id(&self) -> &'static str {
        "fixture"
    }
    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<ChangePage, ProviderError> {
        let changes = match scope.collection.as_str() {
            "primary" => {
                self.primary_changes.fetch_add(1, Ordering::SeqCst);
                // A paged baseline: the first call, from no cursor, delivers
                // the root and says there is more; the call with that cursor
                // delivers the rest and completes.
                if self.paged_baseline.load(Ordering::SeqCst) {
                    match cursor.map(|c| c.0.as_str()) {
                        None => {
                            return Ok(ChangePage {
                                changes: vec![Change::Upsert(Self::folder("root", "Primary"))],
                                checkpoint: Checkpoint::Continue(Cursor("primary-page-1".into())),
                            });
                        }
                        Some("primary-page-1") => {
                            return Ok(ChangePage {
                                changes: vec![Change::Upsert(Self::folder(
                                    "second",
                                    "Second page",
                                ))],
                                checkpoint: Checkpoint::Complete(Cursor("primary-paged".into())),
                            });
                        }
                        Some(_) => {}
                    }
                }
                let mut changes = vec![Change::Upsert(Self::folder("root", "Primary"))];
                if self.linked.load(Ordering::SeqCst) {
                    changes.push(Change::Upsert(Self::shortcut()));
                }
                changes
            }
            "linked" => vec![Change::Upsert(Self::folder("linked-root", "Linked"))],
            _ => return Err(ProviderError::Permission),
        };
        Ok(ChangePage {
            changes,
            checkpoint: Checkpoint::Complete(Cursor(format!(
                "{}-{}",
                scope.collection,
                self.linked.load(Ordering::SeqCst)
            ))),
        })
    }
}
#[async_trait::async_trait]
impl ReadProvider for LinkedLibrary {
    async fn node(
        &self,
        _: &Scope,
        id: &str,
        _: &CancellationToken,
    ) -> std::result::Result<Node, ProviderError> {
        match id {
            "root" => Ok(Self::folder("root", "Primary")),
            "linked-root" => Ok(Self::folder("linked-root", "Linked")),
            "shared-library" => Ok(Self::shortcut()),
            _ => Err(ProviderError::NotFound),
        }
    }
    async fn children(
        &self,
        _: &Scope,
        _: &str,
        _: Option<&Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<DirectoryPage, ProviderError> {
        Ok(DirectoryPage {
            nodes: vec![],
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
        Err(ProviderError::Permission)
    }
}

pub(super) fn fixture_account(mount_path: std::path::PathBuf) -> crate::accounts::Account {
    crate::accounts::Account {
        id: "00000000-0000-4000-8000-000000000015".into(),
        label: "discovery-fixture".into(),
        registration: AppRegistration::Microsoft {
            client_id: "00000000-0000-4000-8000-000000000017".into(),
            authority: "common".into(),
        },
        identity: Identity {
            tenant_id: "00000000-0000-4000-8000-000000000018".into(),
            subject: "synthetic".into(),
            username: "discovery@example.invalid".into(),
            graph_user_id: "synthetic-user".into(),
            display_name: "Synthetic discovery fixture".into(),
        },
        credential_id: "00000000-0000-4000-8000-000000000016".into(),
        access: AccessMode::ReadOnly,
        drive: DriveInfo {
            id: "primary".into(),
            name: "Discovery fixture".into(),
            drive_type: "business".into(),
            web_url: "https://example.invalid".into(),
        },
        root_id: "root".into(),
        mount_path,
        enabled: true,
        // An hour of quiet is what makes this test meaningful: nothing but the
        // discovery worker itself can subscribe the linked drive afterwards.
        poll_seconds: 3600,
        cache_bytes: 8 * 1024 * 1024,
    }
}

async fn settle(engine: &Arc<Engine>, reason: &str, mut ready: impl FnMut(&[FeedHealth]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let health = engine.health().await;
        if ready(&health) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{reason}; last observed: {health:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_discovery_still_subscribes_the_linked_drive_without_another_poll() {
    let temp = tempfile::tempdir().unwrap();
    let provider = Arc::new(LinkedLibrary {
        linked: AtomicBool::new(false),
        primary_changes: AtomicU64::new(0),
        paged_baseline: AtomicBool::new(false),
    });
    let account = fixture_account(temp.path().join("mount"));
    let engine = Engine::new(account, provider.clone(), temp.path().join("state"))
        .await
        .unwrap();
    engine.start().await.unwrap();
    settle(&engine, "the primary feed never became ready", |health| {
        health.len() == 1 && health[0].state == "ready"
    })
    .await;

    // Publish the shortcut without waking any feed, so discovery is the only
    // path from here to a second subscription.
    provider.linked.store(true, Ordering::SeqCst);
    crate::refresh(
        provider.as_ref(),
        &engine.scope("primary"),
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    let polls = provider.primary_changes.load(Ordering::SeqCst);

    // A real held writer, not an injected error: every discovery write now
    // exhausts the store's busy timeout and fails.
    let held = tokio::task::spawn_blocking({
        let db = engine.db.clone();
        move || {
            let db = rusqlite::Connection::open(db).unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            db
        }
    })
    .await
    .unwrap();
    engine.discovery.notify_one();
    let deadline = Instant::now() + Duration::from_secs(20);
    while engine.discovery_failures.load(Ordering::SeqCst) == 0 {
        assert!(
            Instant::now() < deadline,
            "discovery did not fail while the writer was held"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        engine.health().await.len(),
        1,
        "a blocked write still subscribed a drive"
    );

    tokio::task::spawn_blocking(move || held.execute_batch("ROLLBACK").unwrap())
        .await
        .unwrap();
    // Nothing notifies discovery again: the only feed sleeps for an hour.
    settle(
        &engine,
        "the linked drive was never subscribed after the failure",
        |health| health.len() == 2 && health.iter().all(|feed| feed.state == "ready"),
    )
    .await;
    assert_eq!(
        provider.primary_changes.load(Ordering::SeqCst),
        polls,
        "the primary feed polled again and could have notified discovery itself"
    );
    engine.stop().await;
}

/// The recent list is activity, not a baseline: the first delta lists the
/// whole drive and records nothing, a delta continuing from a saved cursor
/// records what it delivered with names, and a re-baseline records nothing
/// again. Without the first rule, opening an account would "recently change"
/// every file it has.
#[tokio::test]
async fn recent_changes_are_recorded_from_the_second_delta_on_and_not_on_a_reset() {
    let temp = tempfile::tempdir().unwrap();
    let provider = Arc::new(LinkedLibrary {
        linked: AtomicBool::new(false),
        primary_changes: AtomicU64::new(0),
        paged_baseline: AtomicBool::new(false),
    });
    let engine = Engine::new(
        fixture_account(temp.path().join("mount")),
        provider.clone(),
        temp.path().join("engine"),
    )
    .await
    .unwrap();
    let scope = engine.scope("primary");
    let refresh = |reset: bool| {
        let (engine, provider, scope) = (engine.clone(), provider.clone(), scope.clone());
        async move {
            crate::refresh(
                provider.as_ref(),
                &scope,
                &engine.db,
                reset,
                &engine.cancel,
                Some(&engine.recent),
            )
            .await
            .unwrap();
        }
    };
    refresh(false).await;
    assert!(engine.recent.is_empty(), "the baseline is not activity");
    refresh(false).await;
    let recorded = engine.recent.list(10);
    assert_eq!(
        recorded.len(),
        1,
        "the continuation delivered the root once"
    );
    assert_eq!(
        (
            recorded[0].name.as_str(),
            recorded[0].kind.as_str(),
            recorded[0].removed
        ),
        ("Primary", "folder", false)
    );
    refresh(true).await;
    assert_eq!(engine.recent.len(), 1, "a re-baseline records nothing");
    engine.stop().await;
}

/// A baseline that takes two pages is still a baseline: nothing from either
/// page is activity. The first version recorded the second page of a whole
/// drive as "changed in the cloud" -- seen live on a fresh account, whose
/// window listed folders it had only just indexed.
#[tokio::test]
async fn a_baseline_of_several_pages_records_nothing_as_activity() {
    let temp = tempfile::tempdir().unwrap();
    let provider = Arc::new(LinkedLibrary {
        paged_baseline: AtomicBool::new(true),
        ..Default::default()
    });
    let engine = Engine::new(
        fixture_account(temp.path().join("mount")),
        provider.clone(),
        temp.path().join("engine"),
    )
    .await
    .unwrap();
    let scope = engine.scope("primary");
    let pages = crate::refresh(
        provider.as_ref(),
        &scope,
        &engine.db,
        false,
        &engine.cancel,
        Some(&engine.recent),
    )
    .await
    .unwrap();
    assert_eq!(pages, 2, "the baseline took two pages");
    assert!(
        engine.recent.is_empty(),
        "neither page of a baseline is activity: {:?}",
        engine.recent.list(5)
    );
    // The next refresh continues from the saved cursor and is activity.
    crate::refresh(
        provider.as_ref(),
        &scope,
        &engine.db,
        false,
        &engine.cancel,
        Some(&engine.recent),
    )
    .await
    .unwrap();
    assert!(!engine.recent.is_empty(), "a continuation is recorded");
    engine.stop().await;
}

#[tokio::test]
async fn retired_poll_cannot_republish_health_after_last_link_or_relink() {
    let temp = tempfile::tempdir().unwrap();
    let provider = Arc::new(LinkedLibrary::default());
    provider.linked.store(true, Ordering::SeqCst);
    let account = fixture_account(temp.path().join("mount"));
    let engine = Engine::new(account, provider, temp.path().join("state"))
        .await
        .unwrap();
    // Run discovery explicitly so the completion of the old poll can be
    // delivered deterministically on either side of re-subscribing.
    engine
        .ensure_feed("primary".into(), "root".into())
        .await
        .unwrap();
    settle(&engine, "primary baseline", |h| {
        h.len() == 1 && h[0].state == "ready"
    })
    .await;
    engine.discover().await.unwrap();
    let ready = |h: &[FeedHealth]| h.len() == 2 && h.iter().all(|f| f.state == "ready");
    settle(&engine, "linked baseline", ready).await;
    let retired = engine.feeds.read().await["linked"].cancel.clone();
    let scope = engine.scope("linked");
    let mut stale = engine
        .health()
        .await
        .into_iter()
        .find(|f| f.collection == "linked")
        .unwrap();
    stale.state = "unavailable".into();
    let primary = engine.scope("primary");
    let mut store = Store::open(&engine.db).unwrap();
    let change = |store: &mut Store, change: Change, checkpoint: &str| {
        let start = store.begin(&primary, false).unwrap();
        store
            .stage(
                &primary,
                start.as_ref(),
                &ChangePage {
                    changes: vec![change],
                    checkpoint: Checkpoint::Complete(Cursor(checkpoint.into())),
                },
            )
            .unwrap();
    };
    let mut alias = LinkedLibrary::shortcut();
    alias.id = "second".into();
    alias.name = "Second link".into();
    change(&mut store, Change::Upsert(alias), "two-links");
    engine.discover().await.unwrap();
    assert_eq!(store.shortcuts_under(&primary, "root").unwrap().len(), 2);
    assert_eq!(store.subscriptions(&engine.account.id).unwrap().len(), 2);
    change(
        &mut store,
        Change::Delete {
            id: "shared-library".into(),
        },
        "one-link",
    );
    engine.discover().await.unwrap();
    assert!(!retired.is_cancelled());
    assert!(ready(&engine.health().await));
    change(
        &mut store,
        Change::Delete {
            id: "second".into(),
        },
        "no-links",
    );
    engine.discover().await.unwrap();
    assert!(retired.is_cancelled());
    assert_eq!(
        store.subscriptions(&engine.account.id).unwrap(),
        vec![("primary".into(), "root".into())]
    );
    engine.set_health(&scope, &stale, &retired).await;
    assert_eq!(
        engine.health().await.len(),
        1,
        "retired poll revived a removed library"
    );

    change(
        &mut store,
        Change::Upsert(LinkedLibrary::shortcut()),
        "restored",
    );
    engine.discover().await.unwrap();
    settle(&engine, "relinked baseline", ready).await;
    engine.set_health(&scope, &stale, &retired).await;
    assert!(
        ready(&engine.health().await),
        "retired poll replaced the new worker's status"
    );
    // Also simulate a blocking worker queued before retirement, with the
    // successor already having persisted its own status.
    let active = engine.feeds.read().await["linked"].cancel.clone();
    let current = engine
        .health()
        .await
        .into_iter()
        .find(|f| f.collection == "linked")
        .unwrap();
    engine.set_health(&scope, &current, &active).await;
    engine.stop().await;
    store
        .set_health(&scope, &serde_json::to_string(&stale).unwrap(), &retired)
        .unwrap();
    let persisted: FeedHealth =
        serde_json::from_str(&store.health(&scope).unwrap().unwrap()).unwrap();
    assert_eq!(persisted.state, "ready");
}
