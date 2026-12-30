//! A filesystem path must not wait on an adapter indefinitely. The service
//! enforces its own deadline rather than trusting a provider to honour the
//! cancellation token it was handed.
#![allow(clippy::unwrap_used)]
use super::discovery::fixture_account;
use super::*;
use cirrove_core::{ChangePage, Checkpoint, Cursor, DirectoryPage, MetadataProvider};

struct NeverAnswers {
    entered: Arc<tokio::sync::Notify>,
}
#[async_trait::async_trait]
impl MetadataProvider for NeverAnswers {
    fn provider_id(&self) -> &'static str {
        "fixture"
    }
    async fn changes(
        &self,
        _: &Scope,
        _: Option<&Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<ChangePage, ProviderError> {
        Ok(ChangePage {
            changes: vec![],
            checkpoint: Checkpoint::Complete(Cursor("fixture".into())),
        })
    }
}
#[async_trait::async_trait]
impl ReadProvider for NeverAnswers {
    async fn node(
        &self,
        _: &Scope,
        _: &str,
        _: &CancellationToken,
    ) -> std::result::Result<Node, ProviderError> {
        self.entered.notify_one();
        // Ignores the token entirely, which is the case the deadline exists for.
        std::future::pending().await
    }
    async fn children(
        &self,
        _: &Scope,
        _: &str,
        _: Option<&Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<DirectoryPage, ProviderError> {
        std::future::pending().await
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

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_unanswered_single_item_fetch_gives_up_instead_of_holding_the_caller() {
    let temp = tempfile::tempdir().unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(NeverAnswers {
        entered: entered.clone(),
    });
    let engine = Engine::new(
        fixture_account(temp.path().join("mount")),
        provider,
        temp.path().join("state"),
    )
    .await
    .unwrap();
    let scope = engine.scope("primary");

    // No row exists for this item, so the fetch is reached; the provider then
    // never answers and never observes its token.
    let waiting = tokio::spawn({
        let engine = engine.clone();
        let scope = scope.clone();
        async move { engine.node(&scope, "absent-item").await }
    });
    entered.notified().await;
    let outcome = tokio::time::timeout(Duration::from_secs(600), waiting)
        .await
        .expect("the fetch never gave up")
        .unwrap();
    assert!(
        matches!(outcome, Err(ProviderError::Unavailable)),
        "expected the deadline to surface as Unavailable, got {outcome:?}"
    );
    engine.stop().await;
}

#[derive(Default)]
struct OnDemand {
    hint: Notify,
    listed: Notify,
    polls: AtomicU64,
}

#[async_trait::async_trait]
impl MetadataProvider for OnDemand {
    fn provider_id(&self) -> &'static str {
        "fixture"
    }

    async fn watch_changes(
        &self,
        _: &Scope,
        hints: ChangeHintSender,
        cancel: &CancellationToken,
    ) -> Result<WatchEnd, ProviderError> {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                _ = self.hint.notified() => {
                    for _ in 0..50 { hints.changed(); }
                },
            }
        }
    }

    async fn changes(
        &self,
        _: &Scope,
        _: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage, ProviderError> {
        // A slow root lookup must not hold up the separate directory worker.
        self.polls.fetch_add(1, Ordering::SeqCst);
        cancel.cancelled().await;
        Err(ProviderError::Cancelled)
    }
}

#[async_trait::async_trait]
impl ReadProvider for OnDemand {
    fn unknown_directories_require_fetch(&self) -> bool {
        true
    }
    async fn node(&self, _: &Scope, _: &str, _: &CancellationToken) -> Result<Node, ProviderError> {
        Err(ProviderError::NotFound)
    }
    async fn children(
        &self,
        _: &Scope,
        _: &str,
        _: Option<&Cursor>,
        _: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.listed.notify_one();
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
    ) -> Result<Vec<u8>, ProviderError> {
        Err(ProviderError::Permission)
    }
}

#[tokio::test]
async fn on_demand_watch_hints_wake_active_folders_and_respect_throttling() {
    let temp = tempfile::tempdir().unwrap();
    let provider = Arc::new(OnDemand::default());
    let engine = Engine::new(
        fixture_account(temp.path().join("mount")),
        provider.clone(),
        temp.path().join("state"),
    )
    .await
    .unwrap();
    let scope = engine.scope("primary");
    engine.activity.touch(&scope, "root");
    engine.start().await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        provider.listed.notified().await;
        while engine.directory_freshness().refreshing > 0
            || provider.polls.load(Ordering::SeqCst) == 0
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        provider.hint.notify_one();
        tokio::time::timeout(Duration::from_millis(900), provider.listed.notified())
            .await
            .expect("hint waited for the periodic refresh");
        while engine.directory_freshness().refreshing > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(300), provider.listed.notified())
                .await
                .is_err()
        );
        engine.activity.observed(
            &crate::activity::DirectoryJob {
                scope: scope.clone(),
                parent: "root".into(),
            },
            &Err(ProviderError::Throttled(Duration::from_secs(20))),
        );
        engine.activity.touch(&scope, "other");
        provider.hint.notify_one();
        assert!(
            tokio::time::timeout(Duration::from_millis(500), provider.listed.notified())
                .await
                .is_err()
        );
    })
    .await;
    engine.stop().await;
    outcome.unwrap();
}
