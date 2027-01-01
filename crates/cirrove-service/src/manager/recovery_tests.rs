//! Recovery is available on an enabled read-only account without opening writers.
use super::*;
use crate::journal::{JournalError, UploadJournal};
use cirrove_core::{Node, NodeKind};
use sha2::Digest;
fn account(mount_path: PathBuf, budget: u64) -> Account {
    Account {
        id: uuid::Uuid::new_v4().to_string(),
        label: "write-budget-fixture".into(),
        registration: cirrove_auth::AppRegistration::Microsoft {
            client_id: uuid::Uuid::new_v4().to_string(),
            authority: "common".into(),
        },
        identity: cirrove_auth::Identity {
            tenant_id: String::new(),
            subject: "synthetic".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "fixture".into(),
            display_name: "Fixture".into(),
        },
        credential_id: uuid::Uuid::new_v4().to_string(),
        access: cirrove_auth::AccessMode::ReadWrite,
        drive: cirrove_core::CollectionInfo {
            id: "fixture".into(),
            name: "Fixture".into(),
            drive_type: "business".into(),
            web_url: "https://example.invalid".into(),
        },
        root_id: "root".into(),
        mount_path,
        enabled: false,
        poll_seconds: 3600,
        cache_bytes: budget,
    }
}

async fn fixture() -> Result<(tempfile::TempDir, Manager, Arc<Engine>)> {
    fixture_with_access(cirrove_auth::AccessMode::ReadOnly).await
}

async fn fixture_with_access(
    access: cirrove_auth::AccessMode,
) -> Result<(tempfile::TempDir, Manager, Arc<Engine>)> {
    let temp = tempfile::tempdir()?;
    let mut account = account(temp.path().join("mount"), 64 * 1024 * 1024);
    account.access = access;
    account.enabled = true;
    let read = Arc::new(cirrove_onedrive::OneDrive::synthetic_loopback(
        account.id.clone(),
        "http://127.0.0.1:9/",
    )?);
    let engine = Engine::new(account.clone(), read, temp.path().to_owned()).await?;
    let manager = Manager::default();
    manager.status.write().await.push(AccountStatus {
        account_id: account.id.clone(),
        label: account.label.clone(),
        enabled: true,
        mount_path: account.mount_path.clone(),
        ..Default::default()
    });
    manager
        .engines
        .write()
        .await
        .insert(account.id.clone(), engine.clone());
    Ok((temp, manager, engine))
}
fn node() -> Node {
    Node {
        package: false,
        id: "retained-remote-id".into(),
        parent_id: Some("root".into()),
        name: "private.txt".into(),
        kind: NodeKind::File,
        size: 6,
        modified_unix: 1,
        etag: Some("old".into()),
        content_version: Some("old".into()),
        target: None,
    }
}
async fn completed(engine: &Engine, initial: &crate::jobs::Job) -> crate::jobs::Job {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let job = engine.jobs.find(&initial.id).expect("registered job");
            if !job.running() && engine.recovery_journal.lock().await.strong_count() == 0 {
                // Weak expiry precedes payload destruction; wait for the actual
                // close boundary before assertions that open the raw journal.
                let gate = engine.recovery_journal_gate.clone();
                tokio::task::spawn_blocking(move || {
                    drop(gate.lock().unwrap_or_else(|e| e.into_inner()));
                })
                .await
                .expect("recovery close barrier");
                return job;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bounded local copy")
}
#[tokio::test]
async fn read_only_missing_journal_is_empty_without_creating_it() -> Result<()> {
    let (_temp, manager, engine) = fixture().await?;
    let label = &engine.account.label;
    assert!(manager.recent(label, usize::MAX).await?.local.is_empty());
    assert!(
        manager
            .recovery_working(&crate::RecoveryWorkingRequest {
                label: label.clone(),
                after: None,
                limit: 200
            })
            .await?
            .0
            .is_empty()
    );
    assert!(
        !engine
            .db
            .parent()
            .expect("fixture database has an account directory")
            .join("journal")
            .exists()
    );
    assert!(manager.writers.read().await.is_empty());
    assert!(manager.retry_stuck(label).await.is_err());
    assert!(manager.discard_stuck(label).await.is_err());
    Ok(())
}
#[tokio::test]
async fn read_only_exports_exact_saved_and_dirty_versions_without_changing_journal() -> Result<()> {
    let (temp, manager, engine) = fixture().await?;
    let root = engine
        .db
        .parent()
        .expect("fixture database has an account directory")
        .join("journal");
    let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
    for name in ["older-a", "older-b"] {
        journal.enqueue(
            engine.scope("fixture"),
            cirrove_core::upload::UploadIntent::Create {
                parent: "root".into(),
                name: name.into(),
            },
            &b"old"[..],
        )?;
    }
    let file = journal.create_working(engine.scope("fixture"), node(), false, &b"sealed"[..])?;
    journal.write_working(file.id, 0, b"sealed")?;
    let saved = journal.seal_working(file.id)?.expect("saved");
    let (_, dirty) = journal.write_working(file.id, 0, b"latest")?;
    let before_records = serde_json::to_value(journal.list(0, 200)?)?;
    drop(journal);
    let before_db = std::fs::read(root.join("uploads.db"))?;
    let label = engine.account.label.clone();
    let recent = manager
        .recent(&label, 1)
        .await
        .context("recovery stage: recent")?;
    assert_eq!(recent.local[0].operation, Some(saved.id));
    assert_eq!(recent.local[0].name, "private.txt"); // persisted working name, no provider lookup
    let listed = manager
        .recovery_working(&crate::RecoveryWorkingRequest {
            label: label.clone(),
            after: None,
            limit: 1,
        })
        .await
        .context("recovery stage: working listing")?;
    assert_eq!(listed.0.len(), 1);
    let export = crate::ExportSaveRequest {
        label: label.clone(),
        operation: saved.id,
        destination: temp.path().join("saved-copy"),
    };
    let initial = manager
        .export_save(&export)
        .await
        .context("recovery stage: saved export")?;
    let job = completed(&engine, &initial).await;
    let receipt = job.export.expect("saved receipt");
    assert_eq!(receipt.operation, saved.id);
    assert_eq!(receipt.sha256, saved.sha256);
    assert_eq!(std::fs::read(&export.destination)?, b"sealed");
    let request = crate::ExportWorkingRequest {
        label: label.clone(),
        file: dirty.id,
        generation: dirty.generation,
        destination: temp.path().join("working-copy"),
    };
    let initial = manager
        .export_working(&request)
        .await
        .context("recovery stage: working export")?;
    let job = completed(&engine, &initial).await;
    let receipt = request
        .confirmed_receipt(&initial, &job)
        .expect("exact working receipt");
    assert_eq!(receipt.source.generation, dirty.generation);
    assert_eq!(receipt.source.size, 6);
    assert_eq!(receipt.sha256, hex::encode(sha2::Sha256::digest(b"latest")));
    assert_eq!(std::fs::read(&request.destination)?, b"latest");
    assert_eq!(std::fs::read(root.join("uploads.db"))?, before_db);
    assert!(manager.writers.read().await.is_empty());
    let recovery = crate::journal::RecoveryJournal::open(&root, &engine.account.id)
        .context("recovery stage: final raw journal reopen")?;
    assert_eq!(
        serde_json::to_value(recovery.list(0, 200)?)?,
        before_records
    );
    Ok(())
}
#[tokio::test]
async fn read_only_control_retains_both_owners_and_rejects_stopped_engine() -> Result<()> {
    let (_temp, manager, engine) = fixture().await?;
    let root = engine
        .db
        .parent()
        .expect("fixture database has an account directory")
        .join("journal");
    drop(UploadJournal::open(&root, &engine.account.id, 1024)?);
    let a = manager.recovery_control(engine.clone()).await?;
    let b = manager.recovery_control(engine.clone()).await?;
    manager.engines.write().await.clear();
    let account_dir = engine
        .db
        .parent()
        .expect("fixture database has an account directory")
        .to_owned();
    let account_id = engine.account.id.clone();
    engine.cancel.cancel();
    assert!(manager.recovery_control(engine.clone()).await.is_err());
    drop(engine);
    assert!(crate::accounts::account_lock(&account_dir).is_err());
    assert!(matches!(
        UploadJournal::open(&root, &account_id, 1024),
        Err(JournalError::Busy)
    ));
    drop(a);
    assert!(crate::accounts::account_lock(&account_dir).is_err());
    drop(b);
    assert!(crate::accounts::account_lock(&account_dir).is_ok());
    assert!(UploadJournal::open(&root, &account_id, 1024).is_ok());
    Ok(())
}

#[tokio::test]
async fn detached_blocking_recovery_holds_owners_until_it_actually_returns() -> Result<()> {
    let (_temp, manager, engine) = fixture().await?;
    let root = engine
        .db
        .parent()
        .expect("fixture database has an account directory")
        .join("journal");
    drop(UploadJournal::open(&root, &engine.account.id, 1024)?);
    let control = manager.recovery_control(engine.clone()).await?;
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let _control = control;
        let _ = started_tx.send(());
        release_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("release blocked local operation");
    });
    started_rx.await?;
    worker.abort(); // A running blocking operation cannot be aborted.
    manager.engines.write().await.clear();
    let account_dir = engine
        .db
        .parent()
        .expect("fixture database has an account directory")
        .to_owned();
    let account_id = engine.account.id.clone();
    engine.cancel.cancel();
    drop(engine);
    assert!(crate::accounts::account_lock(&account_dir).is_err());
    assert!(matches!(
        UploadJournal::open(&root, &account_id, 1024),
        Err(JournalError::Busy)
    ));
    release_tx.send(())?;
    worker.await?;
    assert!(crate::accounts::account_lock(&account_dir).is_ok());
    assert!(UploadJournal::open(&root, &account_id, 1024).is_ok());
    Ok(())
}

#[tokio::test]
async fn read_only_busy_or_invalid_journal_is_not_silently_treated_as_empty() -> Result<()> {
    let (_temp, manager, engine) = fixture().await?;
    let root = engine
        .db
        .parent()
        .expect("fixture database has an account directory")
        .join("journal");
    let journal = UploadJournal::open(&root, &engine.account.id, 1024)?;
    assert!(manager.recent(&engine.account.label, 10).await.is_err());
    drop(journal);
    let wrong_account = "different-account";
    assert!(crate::journal::RecoveryJournal::open(&root, wrong_account).is_err());
    assert!(
        manager
            .recent(&engine.account.label, 10)
            .await?
            .local
            .is_empty()
    );
    Ok(())
}
#[tokio::test]
async fn read_only_replacement_names_use_local_namespace_then_index_then_id() -> Result<()> {
    let (_temp, manager, engine) = fixture().await?;
    let root = engine
        .db
        .parent()
        .expect("fixture database has an account directory")
        .join("journal");
    let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
    let scope = engine.scope("fixture");
    let mut store = cirrove_store::Store::open(&engine.db)?;
    let mut namespace = node();
    namespace.id = "namespace-id".into();
    namespace.name = "Locally renamed.txt".into();
    journal.observe_namespace_file(scope.clone(), namespace.clone())?;
    let mut older = namespace.clone();
    older.name = "Old indexed name.txt".into();
    store.observe_node(&scope, &older)?;
    let mut indexed = node();
    indexed.id = "indexed-id".into();
    indexed.name = "Indexed Grüße.txt".into();
    store.observe_node(&scope, &indexed)?;
    // Same raw ID in another collection must not confer a display name.
    let mut unrelated = node();
    unrelated.id = "unknown-id".into();
    unrelated.name = "Wrong collection.txt".into();
    store.observe_node(&engine.scope("another-collection"), &unrelated)?;
    for id in ["namespace-id", "indexed-id", "unknown-id"] {
        journal.enqueue(
            scope.clone(),
            cirrove_core::upload::UploadIntent::Replace {
                item: id.into(),
                expected_etag: "old".into(),
            },
            &b"retained"[..],
        )?;
    }
    drop(journal);
    let before = std::fs::read(root.join("uploads.db"))?;
    let recent = manager.recent(&engine.account.label, 3).await?;
    let names: std::collections::HashMap<_, _> = recent
        .local
        .into_iter()
        .map(|record| (record.item.expect("replace identity"), record.name))
        .collect();
    assert_eq!(names["namespace-id"], "Locally renamed.txt");
    assert_eq!(names["indexed-id"], "Indexed Grüße.txt");
    assert_eq!(names["unknown-id"], "unknown-id");
    assert_eq!(std::fs::read(root.join("uploads.db"))?, before);
    assert!(manager.writers.read().await.is_empty());
    Ok(())
}

/// Pause after last-strong expiry, with the old journal's flock still held.
/// A new control must wait for close, not mistake Weak expiry for lock release.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_recovery_weak_waits_for_actual_journal_close_before_reopening() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let (_temp, manager, engine) = fixture().await?;
        let root = engine
            .db
            .parent()
            .context("account directory")?
            .join("journal");
        drop(UploadJournal::open(&root, &engine.account.id, 1024)?);
        let control = manager.recovery_control(engine.clone()).await?;
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *engine
            .recovery_test_hooks
            .closing
            .lock()
            .expect("recovery test hook is not poisoned") =
            Some(crate::recovery::RecoveryCloseProbe {
                entered: closed_tx,
                release: release_rx,
            });
        let closing = tokio::task::spawn_blocking(move || drop(control));
        closed_rx.await?;
        assert!(engine.recovery_journal.lock().await.upgrade().is_none());
        assert!(
            matches!(
                UploadJournal::open(&root, &engine.account.id, 1024),
                Err(JournalError::Busy)
            ),
            "old payload must still hold its journal lock"
        );
        let (opening_tx, opening_rx) = tokio::sync::oneshot::channel();
        *engine
            .recovery_test_hooks
            .opening
            .lock()
            .expect("recovery test hook is not poisoned") = Some(opening_tx);
        let next_engine = engine.clone();
        let mut reopening =
            tokio::spawn(
                async move { crate::recovery::RecoveryControl::read_only(next_engine).await },
            );
        opening_rx.await?;
        // A controlled held-destructor interval, not a scheduling sleep or a
        // retry of Busy. Removing the opener gate completes immediately with Busy.
        let early = tokio::time::timeout(Duration::from_millis(200), &mut reopening).await;
        release_tx.send(())?;
        closing.await?;
        assert!(
            early.is_err(),
            "recovery reopen did not wait for old journal teardown"
        );
        let next = reopening.await??;
        assert!(
            matches!(
                UploadJournal::open(&root, &engine.account.id, 1024),
                Err(JournalError::Busy)
            ),
            "new control must own the journal"
        );
        drop(next);
        drop(UploadJournal::open(&root, &engine.account.id, 1024)?);
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("bounded recovery teardown fixture")?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_payload_close_keeps_the_account_lease_until_journal_release() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let (_temp, manager, engine) = fixture().await?;
        let directory = engine.db.parent().context("account directory")?.to_owned();
        let root = directory.join("journal");
        let account = engine.account.id.clone();
        drop(UploadJournal::open(&root, &account, 1024)?);
        let control = manager.recovery_control(engine.clone()).await?;
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *engine
            .recovery_test_hooks
            .closing
            .lock()
            .expect("recovery test hook is not poisoned") =
            Some(crate::recovery::RecoveryCloseProbe {
                entered: entered_tx,
                release: release_rx,
            });
        manager.engines.write().await.clear();
        engine.cancel.cancel();
        drop(engine);
        let closing = tokio::task::spawn_blocking(move || drop(control));
        entered_rx.await?;
        let account_locked = crate::accounts::account_lock(&directory).is_err();
        let journal_locked = matches!(
            UploadJournal::open(&root, &account, 1024),
            Err(JournalError::Busy)
        );
        release_tx.send(())?;
        closing.await?;
        assert!(
            account_locked,
            "account lease ended before journal teardown"
        );
        assert!(journal_locked, "teardown probe did not retain the journal");
        assert!(crate::accounts::account_lock(&directory).is_ok());
        drop(UploadJournal::open(&root, &account, 1024)?);
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("bounded account/journal teardown fixture")?
}

/// Cancelling the async opener must not release its cache guard while the
/// blocking worker owns a live journal which has not yet been published.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_recovery_opener_publishes_before_successor_can_open() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let (_temp, _manager, engine) = fixture().await?;
        let root = engine
            .db
            .parent()
            .context("account directory")?
            .join("journal");
        drop(UploadJournal::open(&root, &engine.account.id, 1024)?);
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *engine
            .recovery_test_hooks
            .publishing
            .lock()
            .expect("recovery test hook is not poisoned") =
            Some(crate::recovery::RecoveryCloseProbe {
                entered: entered_tx,
                release: release_rx,
            });
        let opening_engine = engine.clone();
        let first = tokio::spawn(async move {
            crate::recovery::RecoveryControl::read_only(opening_engine).await
        });
        entered_rx.await?; // the real journal is open, but its Weak is unpublished
        first.abort();
        assert!(matches!(first.await, Err(error) if error.is_cancelled()));
        let cache_guard_retained = engine.recovery_journal.try_lock().is_err();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let next_engine = engine.clone();
        let next = tokio::spawn(async move {
            let _ = started_tx.send(());
            crate::recovery::RecoveryControl::read_only(next_engine).await
        });
        started_rx.await?;
        release_tx.send(())?;
        let control = next.await??;
        assert!(
            cache_guard_retained,
            "cancelled caller exposed an unpublished live journal"
        );
        assert!(matches!(
            UploadJournal::open(&root, &engine.account.id, 1024),
            Err(JournalError::Busy)
        ));
        // Existing control-retirement tests cover idle reopening after all leases
        // finish. Here the acceptance endpoint is successful successor ownership.
        drop(control);
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("bounded cancelled recovery opener fixture")?
}

/// Ordinary FileBytes with native-looking names are synthetic DATA-shaped
/// metadata, not Apple archives or an application/export-fidelity acceptance.
#[tokio::test]
async fn read_only_recent_completed_trash_handoff_uses_document_name_not_hidden_alias() -> Result<()>
{
    let mut observed = Vec::new();
    let expected = ["Report.txt", "Owned.pages", "Owned.numbers", "Owned.key"];
    for name in expected {
        let (_temp, manager, engine) = fixture().await?;
        let root = engine
            .db
            .parent()
            .context("account directory")?
            .join("journal");
        let scope = engine.scope("fixture");
        let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
        let mut original = node();
        original.name = name.into();
        original.size = 3;
        let working =
            journal.create_working(scope.clone(), original.clone(), false, &b"old"[..])?;
        journal.write_working(working.id, 0, b"new!")?;
        let saved = journal
            .seal_working(working.id)?
            .context("sealed replacement")?;
        let claimed = journal.claim_next()?.context("claimed replacement")?;
        assert_eq!(claimed.id, saved.id);
        let attempt = claimed.attempt.context("upload attempt")?;
        let alias = format!("recovery-by-cirrove-{}.txt", saved.id);
        let recovery_id = journal.reserve_identity_handoff(
            saved.id,
            attempt,
            cirrove_core::upload::RecoveryLocation::Trash {
                local_name: alias.clone(),
                parent: "synthetic-trash-root".into(),
            },
        )?;
        let mut current = original.clone();
        current.id = "replacement-remote-id".into();
        current.size = saved.size;
        current.etag = Some("current-v2".into());
        current.content_version = Some("current-v2".into());
        let mut backup = original.clone();
        backup.parent_id = Some("synthetic-trash-root".into());
        backup.etag = Some("trash-v2".into());
        backup.content_version = Some("trash-v2".into());
        journal.acknowledge_identity_handoff(saved.id, attempt, current.clone(), backup.clone())?;
        let recorded = journal.get(saved.id)?;
        assert_eq!(recorded.state, crate::journal::UploadState::Uploaded);
        assert_eq!(recorded.remote.as_ref(), Some(&current));
        let owner = journal
            .namespace_for_operation(saved.id)?
            .context("operation owner")?;
        assert_eq!(owner.scope, scope);
        assert_eq!(owner.remote.as_ref(), Some(&current));
        let recovery = journal.namespace_object(recovery_id)?;
        assert_eq!(recovery.scope, scope);
        assert!(recovery.unlinked && recovery.remote_owned);
        assert_eq!(recovery.node.name, alias);
        assert_eq!(recovery.remote.as_ref(), Some(&backup));
        assert_eq!(backup.name, name);
        let records_before = serde_json::to_value(journal.list(0, 200)?)?;
        drop(journal);
        let db_before = std::fs::read(root.join("uploads.db"))?;
        let recent = manager.recent(&engine.account.label, 1).await?;
        assert_eq!(recent.local.len(), 1);
        assert_eq!(recent.local[0].operation, Some(saved.id));
        assert_eq!(recent.local[0].item.as_deref(), Some(original.id.as_str()));
        assert_eq!(recent.local[0].state, "uploaded");
        observed.push(recent.local[0].name.clone());
        assert!(manager.writers.read().await.is_empty());
        assert_eq!(std::fs::read(root.join("uploads.db"))?, db_before);
        let recovery = crate::journal::RecoveryJournal::open(&root, &engine.account.id)?;
        assert_eq!(
            serde_json::to_value(recovery.list(0, 200)?)?,
            records_before
        );
    }
    assert_eq!(
        observed, expected,
        "all four completed activities must name their documents, not hidden Trash aliases"
    );
    Ok(())
}

/// Ordinary FileBytes with native-looking names are synthetic DATA-shaped
/// metadata, not Apple archives or an application/export-fidelity acceptance.
#[tokio::test]
async fn read_only_recent_locally_created_then_replaced_uses_receipt_name_not_hidden_alias()
-> Result<()> {
    let mut observed = Vec::new();
    let expected = ["Report.txt", "Owned.pages", "Owned.numbers", "Owned.key"];
    for name in expected {
        let (_temp, manager, engine) = fixture().await?;
        let root = engine
            .db
            .parent()
            .context("account directory")?
            .join("journal");
        let scope = engine.scope("fixture");
        let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
        let mut original = node();
        original.name = name.into();
        original.size = 3;
        let mut local_create = original.clone();
        local_create.size = 0;
        local_create.etag = None;
        local_create.content_version = None;
        let working = journal.create_working(scope.clone(), local_create, true, &b""[..])?;
        assert_ne!(working.node.id, original.id);
        journal.write_working(working.id, 0, b"old")?;
        let created = journal
            .seal_working(working.id)?
            .context("sealed local create")?;
        assert!(
            matches!(&created.intent, cirrove_core::upload::UploadIntent::Create { name: target, .. } if target == name)
        );
        let create_attempt = journal.claim_next()?.context("claimed local create")?;
        assert_eq!(create_attempt.id, created.id);
        journal.acknowledge(
            created.id,
            create_attempt.attempt.context("create attempt")?,
            original.clone(),
        )?;
        let created_owner = journal
            .namespace_for_operation(created.id)?
            .context("created owner")?;
        assert_eq!(created_owner.scope, scope);
        assert_eq!(created_owner.node.id, working.node.id);
        assert_eq!(created_owner.remote.as_ref(), Some(&original));
        journal.write_working(working.id, 0, b"new!")?;
        let saved = journal
            .seal_working(working.id)?
            .context("sealed replacement")?;
        let claimed = journal.claim_next()?.context("claimed replacement")?;
        assert_eq!(claimed.id, saved.id);
        let attempt = claimed.attempt.context("upload attempt")?;
        let alias = format!("recovery-by-cirrove-{}.txt", saved.id);
        let recovery_id = journal.reserve_identity_handoff(
            saved.id,
            attempt,
            cirrove_core::upload::RecoveryLocation::Trash {
                local_name: alias.clone(),
                parent: "synthetic-trash-root".into(),
            },
        )?;
        let mut current = original.clone();
        current.id = "replacement-remote-id".into();
        current.size = saved.size;
        current.etag = Some("current-v2".into());
        current.content_version = Some("current-v2".into());
        let mut backup = original.clone();
        backup.parent_id = Some("synthetic-trash-root".into());
        backup.etag = Some("trash-v2".into());
        backup.content_version = Some("trash-v2".into());
        journal.acknowledge_identity_handoff(saved.id, attempt, current.clone(), backup.clone())?;
        let recorded = journal.get(saved.id)?;
        assert_eq!(recorded.state, crate::journal::UploadState::Uploaded);
        assert_eq!(recorded.remote.as_ref(), Some(&current));
        let owner = journal
            .namespace_for_operation(saved.id)?
            .context("operation owner")?;
        assert_eq!(owner.scope, scope);
        assert_eq!(owner.remote.as_ref(), Some(&current));
        assert_eq!(owner.node.id, working.node.id);
        assert_ne!(owner.node.id, original.id);
        assert!(journal.namespace_by_local(&scope, &original.id)?.is_none());
        let recovery = journal.namespace_object(recovery_id)?;
        assert_eq!(recovery.scope, scope);
        assert!(recovery.unlinked && recovery.remote_owned);
        assert_eq!(recovery.node.name, alias);
        assert_eq!(recovery.remote.as_ref(), Some(&backup));
        assert_eq!(backup.name, name);
        let records_before = serde_json::to_value(journal.list(0, 200)?)?;
        drop(journal);
        let db_before = std::fs::read(root.join("uploads.db"))?;
        let recent = manager.recent(&engine.account.label, 1).await?;
        assert_eq!(recent.local.len(), 1);
        assert_eq!(recent.local[0].operation, Some(saved.id));
        assert_eq!(recent.local[0].item.as_deref(), Some(original.id.as_str()));
        assert_eq!(recent.local[0].state, "uploaded");
        observed.push(recent.local[0].name.clone());
        assert!(manager.writers.read().await.is_empty());
        assert_eq!(std::fs::read(root.join("uploads.db"))?, db_before);
        let recovery = crate::journal::RecoveryJournal::open(&root, &engine.account.id)?;
        assert_eq!(
            serde_json::to_value(recovery.list(0, 200)?)?,
            records_before
        );
    }
    assert_eq!(
        observed, expected,
        "all four locally created replacement activities must name their documents, not hidden Trash aliases"
    );
    Ok(())
}

#[tokio::test]
async fn read_only_recent_same_identity_receipt_keeps_historical_name_after_namespace_rename()
-> Result<()> {
    let (_temp, manager, engine) = fixture().await?;
    let root = engine
        .db
        .parent()
        .context("account directory")?
        .join("journal");
    let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
    let original = node();
    let working = journal.create_working(
        engine.scope("fixture"),
        original.clone(),
        false,
        &b"sealed"[..],
    )?;
    journal.write_working(working.id, 0, b"edited")?;
    let saved = journal.seal_working(working.id)?.context("sealed save")?;
    let claimed = journal.claim_next()?.context("claimed save")?;
    let mut current = original.clone();
    current.etag = Some("same-item-v2".into());
    current.content_version = Some("same-item-v2".into());
    journal.acknowledge(
        saved.id,
        claimed.attempt.context("attempt")?,
        current.clone(),
    )?;
    assert!(journal.get(saved.id)?.identity_handoff.is_none());
    let owner = journal
        .namespace_for_operation(saved.id)?
        .context("save owner")?;
    let mut observed_later = current.clone();
    observed_later.name = "Renamed-later.txt".into();
    observed_later.etag = Some("later-v3".into());
    let following = journal.handoff_namespace(owner.id, owner.revision, observed_later.clone())?;
    assert!(following.follows_remote);
    assert_eq!(following.remote.as_ref(), Some(&observed_later));
    assert_eq!(journal.get(saved.id)?.remote.as_ref(), Some(&current));
    drop(journal);
    let reply = manager.recent(&engine.account.label, 1).await?;
    assert_eq!(reply.local[0].name, original.name);
    assert_eq!(reply.local[0].item.as_deref(), Some(original.id.as_str()));
    assert_eq!(reply.local[0].operation, Some(saved.id));
    Ok(())
}

#[tokio::test]
async fn read_only_recent_unconfirmed_saves_keep_document_name_and_state() -> Result<()> {
    use crate::journal::UploadState;
    for state in [
        UploadState::Pending,
        UploadState::Uploading,
        UploadState::VerifyRequired,
        UploadState::Conflict,
        UploadState::Failed,
    ] {
        let (_temp, manager, engine) = fixture().await?;
        let root = engine
            .db
            .parent()
            .context("account directory")?
            .join("journal");
        let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
        let mut original = node();
        original.name = "Unconfirmed.numbers".into();
        let working = journal.create_working(
            engine.scope("fixture"),
            original.clone(),
            false,
            &b"sealed"[..],
        )?;
        journal.write_working(working.id, 0, b"edited")?;
        let saved = journal.seal_working(working.id)?.context("sealed save")?;
        if state != UploadState::Pending {
            let claimed = journal.claim_next()?.context("claimed save")?;
            if state != UploadState::Uploading {
                journal.stop_attempt(saved.id, claimed.attempt.context("attempt")?, state)?;
            }
        }
        assert!(journal.get(saved.id)?.remote.is_none());
        drop(journal);
        let before = std::fs::read(root.join("uploads.db"))?;
        let reply = manager.recent(&engine.account.label, 1).await?;
        assert_eq!(reply.local[0].name, original.name);
        assert_eq!(reply.local[0].operation, Some(saved.id));
        assert_eq!(
            reply.local[0].state,
            format!("{state:?}").to_ascii_lowercase()
        );
        assert_eq!(std::fs::read(root.join("uploads.db"))?, before);
        assert!(manager.writers.read().await.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn read_only_recent_rejects_foreign_scope_and_invalid_completed_receipt_name() -> Result<()> {
    for (path, value) in [
        ("$.scope.account", serde_json::json!("another-account")),
        ("$.scope.provider", serde_json::json!("another-provider")),
        ("$.scope.collection", serde_json::json!("")),
        ("$.remote.name", serde_json::json!("")),
        ("$.remote.name", serde_json::json!("not/a/basename.numbers")),
        ("$.remote.name", serde_json::json!("bad\0name.numbers")),
        ("$.remote", serde_json::Value::Null),
        (
            "$.identity_handoff.old_item",
            serde_json::json!("another-item"),
        ),
        ("$.identity_handoff.backup", serde_json::Value::Null),
    ] {
        let (_temp, manager, engine) = fixture().await?;
        let root = engine
            .db
            .parent()
            .context("account directory")?
            .join("journal");
        let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
        let original = node();
        let working = journal.create_working(
            engine.scope("fixture"),
            original.clone(),
            false,
            &b"sealed"[..],
        )?;
        journal.write_working(working.id, 0, b"edited")?;
        let saved = journal.seal_working(working.id)?.context("sealed save")?;
        let claimed = journal.claim_next()?.context("claimed save")?;
        let attempt = claimed.attempt.context("attempt")?;
        journal.reserve_identity_handoff(
            saved.id,
            attempt,
            cirrove_core::upload::RecoveryLocation::Trash {
                local_name: format!("recovery-by-cirrove-{}.txt", saved.id),
                parent: "synthetic-trash-root".into(),
            },
        )?;
        let mut current = original.clone();
        current.id = "replacement-remote-id".into();
        current.etag = Some("current-v2".into());
        let mut backup = original;
        backup.parent_id = Some("synthetic-trash-root".into());
        backup.etag = Some("trash-v2".into());
        journal.acknowledge_identity_handoff(saved.id, attempt, current, backup)?;
        drop(journal);
        let db = rusqlite::Connection::open(root.join("uploads.db"))?;
        db.execute(
            "UPDATE uploads SET body=json_set(body,?2,json(?3)) WHERE id=?1",
            rusqlite::params![saved.id.to_string(), path, serde_json::to_string(&value)?],
        )?;
        drop(db);
        let before = std::fs::read(root.join("uploads.db"))?;
        assert!(
            manager.recent(&engine.account.label, 1).await.is_err(),
            "invalid scope or completed historical receipt must be refused"
        );
        assert_eq!(std::fs::read(root.join("uploads.db"))?, before);
    }
    Ok(())
}

#[tokio::test]
async fn read_only_recent_keeps_legitimate_linked_collection_receipts_distinct() -> Result<()> {
    let (_temp, manager, engine) = fixture().await?;
    let root = engine
        .db
        .parent()
        .context("account directory")?
        .join("journal");
    let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
    let mut expected = Vec::new();
    for (collection, name) in [
        ("fixture", "Primary.txt"),
        ("linked-drive", "Linked.numbers"),
    ] {
        let scope = engine.scope(collection);
        let mut original = node();
        // Item strings can coincide across collections; the durable scope is
        // the identity, not the basename or the engine's primary drive.
        original.name = name.into();
        let working =
            journal.create_working(scope.clone(), original.clone(), false, &b"sealed"[..])?;
        journal.write_working(working.id, 0, b"edited")?;
        let saved = journal.seal_working(working.id)?.context("sealed save")?;
        let claimed = journal.claim_next()?.context("claimed save")?;
        assert_eq!(claimed.id, saved.id);
        let mut current = original.clone();
        current.etag = Some("current-v2".into());
        journal.acknowledge(
            saved.id,
            claimed.attempt.context("attempt")?,
            current.clone(),
        )?;
        assert_eq!(journal.get(saved.id)?.scope, scope);
        assert_eq!(journal.get(saved.id)?.remote.as_ref(), Some(&current));
        expected.push((saved.id, original.id, name));
    }
    drop(journal);
    let before = std::fs::read(root.join("uploads.db"))?;
    let reply = manager.recent(&engine.account.label, 2).await?;
    assert_eq!(reply.local.len(), 2);
    for (operation, item, name) in expected {
        let shown = reply
            .local
            .iter()
            .find(|change| change.operation == Some(operation))
            .context("exact scoped operation displayed")?;
        assert_eq!(shown.name, name);
        assert_eq!(shown.item.as_deref(), Some(item.as_str()));
        assert_eq!(shown.state, "uploaded");
    }
    assert_eq!(std::fs::read(root.join("uploads.db"))?, before);
    assert!(manager.writers.read().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn read_only_recent_google_receipt_keeps_permitted_lf_and_tab_basenames() -> Result<()> {
    for name in ["Line\nBreak.txt", "Tab\tName.txt"] {
        let temp = tempfile::tempdir()?;
        let mut account = account(temp.path().join("mount"), 64 * 1024 * 1024);
        account.registration = cirrove_auth::AppRegistration::Google {
            client_id: uuid::Uuid::new_v4().to_string(),
        };
        account.access = cirrove_auth::AccessMode::ReadOnly;
        account.enabled = true;
        let provider = Arc::new(cirrove_googledrive::GoogleDrive::synthetic_loopback(
            account.id.clone(),
            account.drive.id.clone(),
            "http://127.0.0.1:9/",
        )?);
        let engine = Engine::new(account.clone(), provider, temp.path().to_owned()).await?;
        assert_eq!(engine.provider.provider_id(), "googledrive");
        assert!(matches!(
            engine.account.registration,
            cirrove_auth::AppRegistration::Google { .. }
        ));
        let manager = Manager::default();
        manager.status.write().await.push(AccountStatus {
            account_id: account.id.clone(),
            label: account.label.clone(),
            enabled: true,
            mount_path: account.mount_path,
            ..Default::default()
        });
        manager
            .engines
            .write()
            .await
            .insert(account.id.clone(), engine.clone());
        let root = engine
            .db
            .parent()
            .context("account directory")?
            .join("journal");
        let mut journal = UploadJournal::open(&root, &engine.account.id, 1024 * 1024)?;
        let mut original = node();
        original.name = name.into();
        let working = journal.create_working(
            engine.scope("fixture"),
            original.clone(),
            false,
            &b"sealed"[..],
        )?;
        journal.write_working(working.id, 0, b"edited")?;
        let saved = journal
            .seal_working(working.id)?
            .context("sealed Google save")?;
        let claimed = journal.claim_next()?.context("claimed Google save")?;
        let mut current = original.clone();
        current.etag = Some("google-current-v2".into());
        journal.acknowledge(saved.id, claimed.attempt.context("attempt")?, current)?;
        drop(journal);
        let before = std::fs::read(root.join("uploads.db"))?;
        let reply = manager.recent(&engine.account.label, 1).await?;
        assert_eq!(reply.local[0].operation, Some(saved.id));
        assert_eq!(reply.local[0].item.as_deref(), Some(original.id.as_str()));
        assert_eq!(reply.local[0].name, name);
        assert_eq!(reply.local[0].state, "uploaded");
        assert_eq!(std::fs::read(root.join("uploads.db"))?, before);
        assert!(manager.writers.read().await.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn refused_linked_save_keeps_its_drive_in_history_and_keep_both() -> Result<()> {
    check_linked_save(true).await
}

#[tokio::test]
async fn missing_linked_item_never_uses_the_primary_drive_to_rescue_a_save() -> Result<()> {
    check_linked_save(false).await
}

const COPY_PARENT: &str = "shared/items/team-folder?access";
const UNKNOWN_ADD: &str = r#"{"id":"team-folder","name":"Team","folder":{},"parentReference":{"driveId":"shared","id":"root"},
    "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17"},
    "listItem":{"id":"17","fields":{"FileLeafRef":"Team"}}}"#;
const NO_ADD: &str = r#"{"id":"team-folder","name":"Team","folder":{},"parentReference":{"driveId":"shared","id":"root"},
    "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17"},
    "listItem":{"id":"17","fields":{"FileLeafRef":"Team","PermMask":"0x0d"}}}"#;
const ADD_ONLY: &str = r#"{"id":"team-folder","name":"Team","folder":{},"parentReference":{"driveId":"shared","id":"root"},
    "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17"},
    "listItem":{"id":"17","fields":{"FileLeafRef":"Team","PermMask":"0x02"}}}"#;

#[tokio::test]
async fn copy_preview_distinguishes_new_failed_save_with_identical_counts() -> Result<()> {
    use cirrove_core::upload::UploadIntent;
    let temp = tempfile::tempdir()?;
    let (engine, server) = crate::engine::onedrive_scope::engine_with_access(
        temp.path(),
        "recovery",
        vec![(COPY_PARENT, 200, ADD_ONLY); 4],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let account = &engine.account;
    let selected = crate::SelectedMountRequest {
        label: account.label.clone(),
        account: account.id.clone(),
        provider: engine.provider.provider_id().into(),
        drive: account.drive.id.clone(),
        root: account.root_id.clone(),
        mount: account.mount_path.clone(),
    };
    let mut journal = UploadJournal::open(&temp.path().join("journal"), &account.id, 4096)?;
    journal.enqueue(
        engine.scope("shared"),
        UploadIntent::Create {
            parent: "team-folder".into(),
            name: "First.txt".into(),
        },
        &b"edited"[..],
    )?;
    let fail = |journal: &mut UploadJournal| -> Result<_> {
        let row = journal.claim_next()?.expect("queued");
        journal.stop_attempt(
            row.id,
            row.attempt.expect("attempt"),
            crate::journal::UploadState::Failed,
        )?;
        Ok(row.id)
    };
    let first = fail(&mut journal)?;
    let journal = Arc::new(std::sync::Mutex::new(journal));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
    let before = manager
        .check_keep_both(&account.label, Some(&selected))
        .await?;
    let second = {
        let mut j = journal.lock().expect("journal");
        j.keep_both(first, "team-folder".into(), "Second.txt".into())?;
        fail(&mut j)?
    };
    assert_ne!(first, second);
    let after = manager
        .check_keep_both(&account.label, Some(&selected))
        .await?;
    assert_eq!(
        (
            before.considered,
            before.passed,
            after.considered,
            after.passed
        ),
        (1, 1, 1, 1)
    );
    assert_ne!(before.revision, after.revision);
    assert!(
        manager
            .confirm_keep_both(&selected, before.revision.expect("original"))
            .await
            .is_err()
    );
    journal
        .lock()
        .expect("journal")
        .local_export_source(second)?;
    let result = manager
        .confirm_keep_both(&selected, after.revision.expect("replacement"))
        .await?;
    assert_eq!((result.kept, result.considered), (1, 1));
    server.await?;
    Ok(())
}

#[tokio::test]
async fn keep_both_counts_saves_without_attributing_a_failed_lookup_to_rights() -> Result<()> {
    use cirrove_core::upload::UploadIntent;
    let temp = tempfile::tempdir()?;
    // Vary the parent response between saves. Count saves, not distinct folders.
    let (engine, server) = crate::engine::onedrive_scope::engine_with_access(
        temp.path(),
        "recovery",
        vec![
            (COPY_PARENT, 200, ADD_ONLY),
            (COPY_PARENT, 200, UNKNOWN_ADD),
            (COPY_PARENT, 403, "{}"),
            (COPY_PARENT, 200, NO_ADD),
            (COPY_PARENT, 200, ADD_ONLY),
            // Same totals, but the fourth save has replaced the first.
            (COPY_PARENT, 200, NO_ADD),
            (COPY_PARENT, 200, UNKNOWN_ADD),
            (COPY_PARENT, 403, "{}"),
            (COPY_PARENT, 200, ADD_ONLY),
            (COPY_PARENT, 200, ADD_ONLY),
            // The first save loses Add after the preview.
            (COPY_PARENT, 200, NO_ADD),
            (COPY_PARENT, 200, UNKNOWN_ADD),
            (COPY_PARENT, 403, "{}"),
            (COPY_PARENT, 200, NO_ADD),
            (COPY_PARENT, 200, ADD_ONLY),
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let mut journal = UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)?;
    for i in 0..5 {
        journal.enqueue(
            engine.scope("shared"),
            UploadIntent::Create {
                parent: "team-folder".into(),
                name: format!("Team-{i}.txt"),
            },
            &b"edited"[..],
        )?;
        let row = journal.claim_next()?.expect("queued");
        journal.stop_attempt(
            row.id,
            row.attempt.expect("attempt"),
            crate::journal::UploadState::Failed,
        )?;
    }
    let journal = Arc::new(std::sync::Mutex::new(journal));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
    let account = &engine.account;
    let selected = crate::SelectedMountRequest {
        label: account.label.clone(),
        account: account.id.clone(),
        provider: engine.provider.provider_id().into(),
        drive: account.drive.id.clone(),
        root: account.root_id.clone(),
        mount: account.mount_path.clone(),
    };
    let check = manager
        .check_keep_both(&engine.account.label, Some(&selected))
        .await?;
    assert_eq!(
        (
            check.passed,
            check.considered,
            check.owner_fallback,
            check.add_denied,
            check.add_unknown
        ),
        (2, 5, 0, 1, 1)
    );
    assert!(
        manager
            .confirm_keep_both(&selected, check.revision.expect("preview"))
            .await
            .is_err()
    );
    {
        let journal = journal.lock().expect("journal");
        let originals = journal.failed_upload_list(10)?;
        assert_eq!(originals.len(), 5);
        assert_eq!(journal.recent_uploads(10)?.len(), 5);
        for row in originals {
            journal.local_export_source(row.id)?;
        }
    }
    let reply = manager.keep_both_on(&engine.account.label, None).await?;
    server.await?;
    assert_eq!((reply.kept, reply.considered), (1, 5));
    assert_eq!((reply.add_denied, reply.add_unknown), (2, 1));
    let journal = journal.lock().expect("journal");
    let remaining = journal.failed_upload_list(10)?;
    assert_eq!(remaining.len(), 4);
    for row in remaining {
        journal.local_export_source(row.id)?;
    }
    Ok(())
}

#[tokio::test]
async fn keep_both_checks_the_failed_creates_own_parent_before_changing_export_id() -> Result<()> {
    check_failed_create_parent(
        "shared",
        "team-folder",
        vec![
            (COPY_PARENT, 200, NO_ADD),
            (COPY_PARENT, 403, "{}"),
            (COPY_PARENT, 200, r#"{"id":"team-folder","name":"Team","file":{},"size":0,"parentReference":{"driveId":"shared","id":"root"}}"#),
            (COPY_PARENT, 200, UNKNOWN_ADD),
            (COPY_PARENT, 200, ADD_ONLY),
        ],
        &["no add", "access denied", "not a folder", "unknown add"],
        true,
    )
    .await
}

#[tokio::test]
async fn keep_both_without_a_mask_only_preserves_the_configured_root_fallback() -> Result<()> {
    const ROOT: &str = r#"{"id":"root","name":"Root","folder":{}}"#;
    check_failed_create_parent(
        "shared",
        "root",
        vec![("shared/items/root?access", 200, ROOT)],
        &["same ID in another drive"],
        false,
    )
    .await?;
    check_failed_create_parent(
        "primary",
        "root",
        vec![
            ("primary/items/root?access", 200, r#"{"id":"root","name":"Root","folder":{},"parentReference":{"driveId":"primary"},
                "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17"},
                "listItem":{"id":"17","fields":{"FileLeafRef":"Root","PermMask":"0x0d"}}}"#),
            ("primary/items/root?access", 200, ROOT),
            ("primary/items/root/permissions?", 200, r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"other"}}}]}"#),
            ("primary/items/root?access", 200, ROOT),
            ("primary/items/root/permissions?", 403, "{}"),
            ("primary/items/root?access", 200, ROOT),
            ("primary/items/root/permissions?", 200, r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"recovery"}}}]}"#),
            ("primary/items/root?access", 200, ROOT),
            ("primary/items/root/permissions?", 200, r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"recovery"}}}]}"#),
            ("primary/items/root?access", 200, ROOT),
            ("primary/items/root/permissions?", 200, r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"recovery"}}}]}"#),
        ],
        &["explicit refusal at the configured root", "another owner", "role unavailable", "write without Add"],
        true,
    )
    .await
}

async fn check_failed_create_parent(
    drive: &str,
    parent: &str,
    replies: Vec<(&'static str, u16, &'static str)>,
    refusals: &[&str],
    finally_allowed: bool,
) -> Result<()> {
    use cirrove_core::upload::UploadIntent;
    let temp = tempfile::tempdir()?;
    let (engine, server) = crate::engine::onedrive_scope::engine_with_access(
        temp.path(),
        "recovery",
        replies,
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let mut journal = UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)?;
    let original = journal.enqueue(
        engine.scope(drive),
        UploadIntent::Create {
            parent: parent.into(),
            name: "Team.txt".into(),
        },
        &b"edited"[..],
    )?;
    let row = journal.claim_next()?.expect("queued");
    journal.stop_attempt(
        row.id,
        row.attempt.expect("attempt"),
        crate::journal::UploadState::Failed,
    )?;
    let journal = Arc::new(std::sync::Mutex::new(journal));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
    for reason in refusals {
        assert_eq!(
            manager.keep_both(&engine.account.label).await?,
            (0, 1),
            "{reason}"
        );
        let journal = journal.lock().expect("journal");
        assert_eq!(journal.recent_uploads(10)?.len(), 1);
        journal.local_export_source(original.id)?;
    }
    if drive == "primary" {
        let check = manager.check_keep_both(&engine.account.label, None).await?;
        assert_eq!(
            (check.considered, check.passed, check.owner_fallback),
            (1, 1, 1)
        );
        journal
            .lock()
            .expect("journal")
            .local_export_source(original.id)?;
    }
    if finally_allowed {
        assert_eq!(manager.keep_both(&engine.account.label).await?, (1, 1));
    }
    server.await?;
    Ok(())
}

async fn check_linked_save(indexed: bool) -> Result<()> {
    use cirrove_core::upload::UploadIntent;
    let temp = tempfile::tempdir()?;
    const PATH: &str = "shared/items/retained-remote-id";
    let replies = if indexed {
        vec![
            (PATH, 403, "{}"),
            (
                PATH,
                200,
                r#"{"id":"retained-remote-id","name":"Team.txt","file":{},"size":0,"parentReference":{"driveId":"shared","id":"moved"}}"#,
            ),
            (
                PATH,
                200,
                r#"{"id":"retained-remote-id","name":"Updated.txt","file":{},"size":0,"parentReference":{"driveId":"shared","id":"team-folder"}}"#,
            ),
            (PATH, 403, "{}"),
            (
                PATH,
                200,
                r#"{"id":"retained-remote-id","name":"Team.txt","file":{},"size":0,"parentReference":{"driveId":"shared","id":"moved"}}"#,
            ),
            (
                PATH,
                200,
                r#"{"id":"retained-remote-id","name":"Team.txt","file":{},"size":0,"parentReference":{"driveId":"shared","id":"team-folder"}}"#,
            ),
            (COPY_PARENT, 200, NO_ADD),
            (
                PATH,
                200,
                r#"{"id":"retained-remote-id","name":"Team.txt","file":{},"size":0,"parentReference":{"driveId":"shared","id":"team-folder"}}"#,
            ),
            (COPY_PARENT, 200, UNKNOWN_ADD),
            (
                PATH,
                200,
                r#"{"id":"retained-remote-id","name":"Team.txt","file":{},"size":0,"parentReference":{"driveId":"shared","id":"team-folder"}}"#,
            ),
            (COPY_PARENT, 200, ADD_ONLY),
        ]
    } else {
        vec![(PATH, 404, "{}")]
    };
    let (engine, server) = crate::engine::onedrive_scope::engine_with_access(
        temp.path(),
        "recovery",
        replies,
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let account = &engine.account;
    let linked = engine.scope("shared");
    let file = Node {
        name: "Team.txt".into(),
        parent_id: Some("team-folder".into()),
        ..node()
    };
    {
        let mut store = cirrove_store::Store::open(&engine.db)?;
        store.observe_node(&engine.scope(&account.drive.id), &node())?;
        if indexed {
            store.observe_node(&linked, &file)?;
        }
    }
    let mut journal = UploadJournal::open(&temp.path().join("journal"), &account.id, 4096)?;
    journal.enqueue(
        linked.clone(),
        UploadIntent::Replace {
            item: file.id.clone(),
            expected_etag: "old".into(),
        },
        &b"edited"[..],
    )?;
    let row = journal.claim_next()?.expect("pending edit");
    journal.stop_attempt(
        row.id,
        row.attempt.expect("claimed"),
        crate::journal::UploadState::Failed,
    )?;
    let journal = Arc::new(std::sync::Mutex::new(journal));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
    manager.status.write().await[0].root_id = "another-root".into();
    assert!(
        manager.keep_both(&account.label).await.is_err(),
        "stale mount must not queue copies"
    );
    manager.status.write().await[0].root_id = account.root_id.clone();
    journal
        .lock()
        .expect("journal")
        .local_export_source(row.id)?;
    let recent = manager.recent(&account.label, 10).await?;
    if !indexed {
        assert_eq!(recent.local[0].name, file.id);
        assert_eq!(recent.failed[0].name, file.id);
        assert!(recent.failed[0].path.is_none() && recent.failed[0].instead.is_none());
        assert_eq!(manager.keep_both(&account.label).await?, (0, 1));
        server.await?;
        let journal = journal.lock().expect("journal");
        assert_eq!(journal.recent_uploads(10)?.len(), 1);
        assert_eq!(
            journal.get(row.id)?.state,
            crate::journal::UploadState::Failed
        );
        journal.local_export_source(row.id)?;
        return Ok(());
    }
    assert_eq!(recent.local[0].name, file.name);
    assert_eq!(recent.failed[0].name, file.name);
    assert_eq!(recent.failed[0].path, None);
    let selected = crate::SelectedMountRequest {
        label: account.label.clone(),
        account: account.id.clone(),
        provider: engine.provider.provider_id().into(),
        drive: account.drive.id.clone(),
        root: account.root_id.clone(),
        mount: account.mount_path.clone(),
    };
    for key in ["account", "provider", "drive", "root", "mount", "label"] {
        let mut stale = selected.clone();
        match key {
            "account" => stale.account = uuid::Uuid::new_v4().to_string(),
            "provider" => stale.provider = "different".into(),
            "drive" => stale.drive = "different".into(),
            "root" => stale.root = "different".into(),
            "mount" => stale.mount = temp.path().join("different"),
            _ => stale.label.clear(),
        }
        let label = &stale.label;
        assert!(
            manager.check_keep_both(label, Some(&stale)).await.is_err(),
            "{key}"
        );
        assert!(
            manager.keep_both_on(label, Some(&stale)).await.is_err(),
            "{key}"
        );
        assert!(
            manager.retry_stuck_on(label, Some(&stale)).await.is_err(),
            "{key}"
        );
        assert!(
            manager.discard_stuck_on(label, Some(&stale)).await.is_err(),
            "{key}"
        );
        journal
            .lock()
            .expect("journal")
            .local_export_source(row.id)?;
    }
    for (reason, mismatches) in [("unreadable", 0), ("moved", 1), ("renamed", 1)] {
        let report = manager
            .check_keep_both(&selected.label, Some(&selected))
            .await?;
        assert_eq!(
            (
                report.considered,
                report.passed,
                report.add_denied,
                report.add_unknown
            ),
            (1, 0, 0, 0)
        );
        assert_eq!(report.location_mismatch, mismatches, "{reason}");
        journal
            .lock()
            .expect("journal")
            .local_export_source(row.id)?;
    }
    for (reason, denied, unknown) in [
        ("access denied", 0, 0),
        ("moved to another folder", 0, 0),
        ("no add right on parent", 1, 0),
        ("unknown add right on parent", 0, 1),
    ] {
        let reply = manager
            .keep_both_on(&selected.label, Some(&selected))
            .await?;
        assert_eq!(
            (
                reply.kept,
                reply.considered,
                reply.add_denied,
                reply.add_unknown
            ),
            (0, 1, denied, unknown),
            "{reason}"
        );
        let journal = journal.lock().expect("journal");
        assert_eq!(journal.recent_uploads(10)?.len(), 1);
        journal.local_export_source(row.id)?;
    }
    let reply = manager
        .keep_both_on(&selected.label, Some(&selected))
        .await?;
    assert_eq!(
        (
            reply.kept,
            reply.considered,
            reply.add_denied,
            reply.add_unknown
        ),
        (1, 1, 0, 0)
    );
    server.await?;
    let copy = journal
        .lock()
        .expect("journal")
        .recent_uploads(1)?
        .remove(0);
    assert_eq!(copy.scope, linked);
    assert!(matches!(copy.intent, UploadIntent::Create {parent, name}
        if parent == "team-folder" && name == conflicted_copy_name(&file.name)));
    Ok(())
}

#[tokio::test]
async fn older_failed_copy_keeps_its_export_id_outside_recent_window() -> Result<()> {
    use cirrove_core::upload::UploadIntent;
    let (temp, _, engine) = fixture_with_access(cirrove_auth::AccessMode::ReadWrite).await?;
    let mut journal = UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)?;
    let intent = UploadIntent::Create {
        parent: "folder".into(),
        name: "rescued.txt".into(),
    };
    let failed = journal.enqueue(engine.scope("linked"), intent.clone(), &b"edited"[..])?;
    let row = journal.claim_next()?.expect("queued");
    journal.stop_attempt(
        row.id,
        row.attempt.expect("attempt"),
        crate::journal::UploadState::Failed,
    )?;
    let newer = journal.enqueue(engine.scope(&engine.account.drive.id), intent, &b"new"[..])?;
    let journal = Arc::new(std::sync::Mutex::new(journal));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
    let recent = manager.recent(&engine.account.label, 1).await?;
    assert_eq!(recent.local.len(), 1);
    assert_eq!(recent.local[0].operation, Some(newer.id));
    assert_eq!(recent.failed.len(), 1);
    let response = serde_json::to_value(&recent.failed[0])?;
    assert_eq!(response["operation"], failed.id.to_string());
    assert_eq!(response["size"], 6);
    journal
        .lock()
        .expect("journal")
        .local_export_source(failed.id)?;
    Ok(())
}

#[tokio::test]
async fn folder_access_reports_only_matching_creation_permission_failures() -> Result<()> {
    use crate::journal::CreationFailure;
    use cirrove_core::upload::UploadIntent;
    for (drive, parent, failure, expected) in [
        ("primary", "root", Some(CreationFailure::Permission), true),
        (
            "primary",
            "root",
            Some(CreationFailure::MissingAddRight),
            true,
        ),
        (
            "primary",
            "root",
            Some(CreationFailure::PermissionBeforeDispatch),
            true,
        ),
        ("primary", "root", None, false),
        ("other", "root", Some(CreationFailure::Permission), false),
        ("primary", "child", Some(CreationFailure::Permission), false),
    ] {
        let temp = tempfile::tempdir()?;
        let root = r#"{"id":"root","name":"Documents","folder":{},"parentReference":{"driveId":"primary"}}"#;
        let (engine, server) = crate::engine::onedrive_scope::engine_with_access(
            temp.path(),
            "recovery",
            vec![
                ("primary/items/root", 200, root),
                ("primary/items/root/permissions?", 200, r#"{"value":[]}"#),
                ("primary/items/root?access", 200, root),
            ],
            cirrove_auth::AccessMode::ReadWrite,
        )
        .await;
        let mut journal =
            UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)?;
        let original = journal.enqueue(
            engine.scope(drive),
            UploadIntent::Create {
                parent: parent.into(),
                name: "private-failed-save.txt".into(),
            },
            &b"edited"[..],
        )?;
        let row = journal.claim_next()?.expect("queued");
        journal.defer_unsent_create(row.id, row.attempt.expect("attempt"), None, failure)?;
        let journal = Arc::new(std::sync::Mutex::new(journal));
        let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
        let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
        let reply =
            crate::item_access::handle(r#"{"label":"recovery","path":"."}"#, Some(&manager)).await;
        assert!(
            reply.refusal.is_none() && reply.item_rights.is_none() && reply.folder_scope.is_some()
        );
        let wire = serde_json::to_value(reply)?;
        assert_eq!(wire.get("failed_creation_permission").is_some(), expected);
        assert!(!wire.to_string().contains("private-failed-save"));
        {
            let mut journal = journal.lock().expect("journal");
            journal.local_export_source(original.id)?;
            journal.retry_verified_uncommitted(original.id)?;
            assert!(!journal.failed_creation_permission(&engine.scope("primary"), "root")?);
        }
        server.await?;
        engine.stop().await;
    }
    Ok(())
}

#[tokio::test]
async fn copy_preview_detects_later_working_edits_and_successors() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (engine, server) = crate::engine::onedrive_scope::engine_with_access(
        temp.path(),
        "recovery",
        vec![(COPY_PARENT, 200, ADD_ONLY); 4],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let account = &engine.account;
    let selected = crate::SelectedMountRequest {
        label: account.label.clone(),
        account: account.id.clone(),
        provider: engine.provider.provider_id().into(),
        drive: account.drive.id.clone(),
        root: account.root_id.clone(),
        mount: account.mount_path.clone(),
    };
    let mut j = UploadJournal::open(&temp.path().join("journal"), &account.id, 4096)?;
    let file = j.create_working(
        engine.scope("shared"),
        cirrove_core::Node {
            id: String::new(),
            parent_id: Some("team-folder".into()),
            name: "First.txt".into(),
            kind: cirrove_core::NodeKind::File,
            size: 0,
            modified_unix: 0,
            etag: None,
            content_version: None,
            target: None,
            package: false,
        },
        true,
        &b""[..],
    )?;
    j.write_working(file.id, 0, b"before")?;
    j.seal_working(file.id)?;
    let row = j.claim_next()?.expect("queued");
    j.stop_attempt(
        row.id,
        row.attempt.expect("attempt"),
        crate::journal::UploadState::Failed,
    )?;
    let journal = Arc::new(std::sync::Mutex::new(j));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
    let preview = || manager.check_keep_both(&account.label, Some(&selected));
    let before = preview().await?.revision.expect("preview");
    journal
        .lock()
        .expect("journal")
        .write_working(file.id, 0, b"edited")?;
    let dirty = preview().await?.revision.expect("dirty preview");
    journal.lock().expect("journal").seal_working(file.id)?;
    let successor = preview().await?.revision.expect("successor preview");
    assert!(
        before != dirty && dirty != successor && before != successor,
        "working edit reused the confirmation revision"
    );
    assert!(manager.confirm_keep_both(&selected, before).await.is_err());
    journal
        .lock()
        .expect("journal")
        .local_export_source(row.id)?;
    server.await?;
    Ok(())
}

#[derive(Default)]
struct TestWrappingKeys(std::sync::Mutex<std::collections::HashMap<String, secrecy::SecretString>>);

#[async_trait::async_trait]
impl cirrove_auth::CredentialVault for TestWrappingKeys {
    async fn load(&self, key: &str) -> Result<Option<secrecy::SecretString>> {
        Ok(self.0.lock().expect("keys").get(key).cloned())
    }
    async fn save(&self, key: &str, value: secrecy::SecretString) -> Result<()> {
        self.0.lock().expect("keys").insert(key.to_owned(), value);
        Ok(())
    }
    async fn remove(&self, key: &str) -> Result<()> {
        self.0.lock().expect("keys").remove(key);
        Ok(())
    }
}

struct ICloudRecoveryProvider {
    nodes: std::sync::Mutex<Vec<Node>>,
    package_token_ids: std::sync::Mutex<std::collections::HashSet<String>>,
    calls: std::sync::Mutex<Vec<String>>,
}

impl ICloudRecoveryProvider {
    fn new(nodes: Vec<Node>) -> Arc<Self> {
        Self::with_package_tokens(nodes, std::iter::empty())
    }
    fn with_package_tokens(
        nodes: Vec<Node>,
        package_tokens: impl IntoIterator<Item = String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            nodes: std::sync::Mutex::new(nodes),
            package_token_ids: std::sync::Mutex::new(package_tokens.into_iter().collect()),
            calls: std::sync::Mutex::new(Vec::new()),
        })
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("calls").clone()
    }
}

#[async_trait::async_trait]
impl cirrove_core::MetadataProvider for ICloudRecoveryProvider {
    fn provider_id(&self) -> &'static str {
        "icloud"
    }
    async fn changes(
        &self,
        _: &cirrove_core::Scope,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::ChangePage, cirrove_core::ProviderError> {
        Err(cirrove_core::ProviderError::Unavailable)
    }
}

#[async_trait::async_trait]
impl cirrove_core::ReadProvider for ICloudRecoveryProvider {
    fn unknown_directories_require_fetch(&self) -> bool {
        true
    }
    async fn node(
        &self,
        _: &cirrove_core::Scope,
        id: &str,
        _: &CancellationToken,
    ) -> std::result::Result<Node, cirrove_core::ProviderError> {
        self.calls.lock().expect("calls").push(id.to_owned());
        if !id.starts_with("FOLDER::") && !id.starts_with("FILE::") {
            return Err(cirrove_core::ProviderError::Unavailable);
        }
        self.nodes
            .lock()
            .expect("nodes")
            .iter()
            .find(|n| n.id == id)
            .cloned()
            .ok_or(cirrove_core::ProviderError::NotFound)
    }
    async fn children(
        &self,
        _: &cirrove_core::Scope,
        _: &str,
        _: Option<&cirrove_core::Cursor>,
        _: &CancellationToken,
    ) -> std::result::Result<cirrove_core::DirectoryPage, cirrove_core::ProviderError> {
        Err(cirrove_core::ProviderError::Unavailable)
    }
    async fn read_range(
        &self,
        _: &cirrove_core::Scope,
        _: &Node,
        _: u64,
        _: u32,
        _: &CancellationToken,
    ) -> std::result::Result<Vec<u8>, cirrove_core::ProviderError> {
        Err(cirrove_core::ProviderError::Unavailable)
    }
    async fn validate_write_target(
        &self,
        _: &cirrove_core::Scope,
        node: &Node,
        _: &CancellationToken,
    ) -> std::result::Result<(), cirrove_core::ProviderError> {
        if node.kind != NodeKind::File
            || node.package
            || self
                .package_token_ids
                .lock()
                .expect("package_token_ids")
                .contains(&node.id)
        {
            return Err(cirrove_core::ProviderError::Permission);
        }
        Ok(())
    }
}

fn icloud_recovery_account(mount_path: PathBuf) -> Account {
    Account {
        id: uuid::Uuid::new_v4().to_string(),
        label: "icloud-recovery".into(),
        registration: cirrove_auth::AppRegistration::ICloud,
        identity: cirrove_auth::Identity {
            tenant_id: String::new(),
            subject: "synthetic-icloud".into(),
            username: "icloud@example.invalid".into(),
            graph_user_id: "synthetic-icloud".into(),
            display_name: "Synthetic iCloud".into(),
        },
        credential_id: uuid::Uuid::new_v4().to_string(),
        access: cirrove_auth::AccessMode::ReadWrite,
        drive: cirrove_core::CollectionInfo {
            id: "drive".into(),
            name: "iCloud Drive".into(),
            drive_type: "icloud_drive".into(),
            web_url: "https://www.icloud.com/iclouddrive/".into(),
        },
        root_id: cirrove_icloud::ROOT_ID.into(),
        mount_path,
        enabled: true,
        poll_seconds: 3600,
        cache_bytes: 64 * 1024 * 1024,
    }
}

fn capture_test_package_archive(
    dir: &Path,
    package_name: &str,
) -> Result<crate::native_import::ValidatedPackageArchive> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let zip_path = dir.join(format!("pkg-{}.zip", uuid::Uuid::new_v4()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&zip_path)?;
    file.write_all(&crate::native_import::synthetic_package_archive(
        &format!("{package_name}/Document"),
        b"synthetic native package bytes",
    ))?;
    file.sync_all()?;
    Ok(crate::native_import::ValidatedPackageArchive::capture(
        &zip_path,
        dir,
        package_name,
        &CancellationToken::new(),
    )?)
}

#[tokio::test]
async fn icloud_keep_both_rescues_ordinary_conflicts_and_strictly_excludes_native_packages()
-> Result<()> {
    use cirrove_auth::CredentialVault;
    use cirrove_core::upload::{PackageSemanticIdentity, UploadIntent};
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir()?;
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700))?;
    let state = temp.path().join("state");
    crate::private_dir(&state)?;

    let root_folder = Node {
        id: cirrove_icloud::ROOT_ID.into(),
        parent_id: None,
        name: "iCloud Drive".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: Some("root-v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let docs_folder = Node {
        id: "FOLDER::com.apple.CloudDocs::docs".into(),
        parent_id: Some(cirrove_icloud::ROOT_ID.into()),
        name: "Docs".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: Some("docs-v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let unindexed_remote_v2 = Node {
        id: "FILE::com.apple.CloudDocs::unindexed-doc".into(),
        parent_id: Some(docs_folder.id.clone()),
        name: "Notes.md".into(),
        kind: NodeKind::File,
        size: 42,
        modified_unix: 0,
        etag: Some("notes-v2".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let native_pkg = Node {
        id: "FILE::com.apple.CloudDocs::native-pkg".into(),
        parent_id: Some(docs_folder.id.clone()),
        name: "Deck.pages".into(),
        kind: NodeKind::Folder,
        size: 128,
        modified_unix: 0,
        etag: Some("pkg-v1".into()),
        content_version: None,
        target: None,
        package: true,
    };

    let provider = ICloudRecoveryProvider::new(vec![
        root_folder,
        docs_folder.clone(),
        unindexed_remote_v2.clone(),
        native_pkg.clone(),
    ]);
    let account = icloud_recovery_account(temp.path().join("mount"));
    let engine = Engine::new(account.clone(), provider.clone(), state.clone()).await?;
    let scope = engine.scope(&account.drive.id);
    assert!(
        engine
            .cached_recovery_node(&scope, &unindexed_remote_v2.id)?
            .is_none()
    );

    let keys = Arc::new(TestWrappingKeys::default());
    let vault = Arc::new(
        cirrove_icloud::SealedUploadCheckpointVault::with_test_key_vault(
            &state,
            &account.id,
            keys,
        )?,
    );

    let mut j = UploadJournal::open(
        &state.join("accounts").join(&account.id).join("journal"),
        &account.id,
        64 * 1024 * 1024,
    )?;

    // 1. Conflicted ordinary Create in ROOT_ID.
    let created_wf = j.create_working(
        scope.clone(),
        Node {
            id: String::new(),
            parent_id: Some(cirrove_icloud::ROOT_ID.into()),
            name: "Report.txt".into(),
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
    )?;
    j.write_working(created_wf.id, 0, b"local report")?;
    j.seal_working(created_wf.id)?;
    let ordinary_create = j.claim_next()?.expect("create queued");
    j.stop_attempt(
        ordinary_create.id,
        ordinary_create.attempt.expect("attempt"),
        crate::journal::UploadState::Conflict,
    )?;
    vault
        .save(
            &format!("upload/{}", ordinary_create.id),
            secrecy::SecretString::from("{\"stage\":\"create\"}"),
        )
        .await?;

    // 2. Conflicted ordinary Replace whose folder/item is NOT in metadata.db,
    // backed by confirmed_upload_base from the preceding Create receipt.
    let notes_wf = j.create_working(
        scope.clone(),
        Node {
            id: String::new(),
            parent_id: Some(docs_folder.id.clone()),
            name: "Notes.md".into(),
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
    )?;
    j.write_working(notes_wf.id, 0, b"v1 notes")?;
    j.seal_working(notes_wf.id)?;
    let first_notes = j.claim_next()?.expect("first notes queued");
    let mut unindexed_remote_v1 = unindexed_remote_v2.clone();
    unindexed_remote_v1.size = 8;
    unindexed_remote_v1.etag = Some("notes-v1".into());
    j.acknowledge(
        first_notes.id,
        first_notes.attempt.expect("attempt"),
        unindexed_remote_v1,
    )?;
    j.write_working(notes_wf.id, 0, b"v2 conflicted local notes")?;
    j.seal_working(notes_wf.id)?;
    let ordinary_replace = j.claim_next()?.expect("replace queued");
    assert!(matches!(
        ordinary_replace.intent,
        UploadIntent::Replace { .. }
    ));
    j.stop_attempt(
        ordinary_replace.id,
        ordinary_replace.attempt.expect("attempt"),
        crate::journal::UploadState::Conflict,
    )?;
    vault
        .save(
            &format!("upload/{}", ordinary_replace.id),
            secrecy::SecretString::from("{\"stage\":\"replace\"}"),
        )
        .await?;

    // 3. Failed ImportNativePackage (PackageArchive).
    let import_archive = capture_test_package_archive(temp.path(), "Import.pages")?;
    let native_import = j.enqueue_validated_package_archive(
        scope.clone(),
        UploadIntent::Create {
            parent: cirrove_icloud::ROOT_ID.into(),
            name: "Import.pages".into(),
        },
        import_archive,
        &CancellationToken::new(),
    )?;
    let claimed_import = j.claim_next()?.expect("native import queued");
    assert_eq!(claimed_import.id, native_import.id);
    j.stop_attempt(
        claimed_import.id,
        claimed_import.attempt.expect("attempt"),
        crate::journal::UploadState::Failed,
    )?;
    vault
        .save(
            &format!("upload/{}", native_import.id),
            secrecy::SecretString::from("{\"stage\":\"native-import\"}"),
        )
        .await?;

    // 4. Conflicted ReplaceNativePackage (PackageReplacementArchive).
    let replace_archive = capture_test_package_archive(temp.path(), "Deck.pages")?;
    let native_replace = j.enqueue_validated_package_replacement(
        scope.clone(),
        native_pkg.clone(),
        PackageSemanticIdentity {
            version: 1,
            sha256: "a".repeat(64),
            entries: 1,
            files: 1,
            expanded_bytes: 128,
        },
        replace_archive,
        &CancellationToken::new(),
    )?;
    let claimed_native_replace = j.claim_next()?.expect("native replace queued");
    assert_eq!(claimed_native_replace.id, native_replace.id);
    j.stop_attempt(
        claimed_native_replace.id,
        claimed_native_replace.attempt.expect("attempt"),
        crate::journal::UploadState::Conflict,
    )?;

    let journal = Arc::new(std::sync::Mutex::new(j));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let control = fs.write_control()?.with_checkpoints(vault.clone());
    let manager = Manager::with_test_mount(engine.clone(), Some(control)).await;
    let selected = crate::SelectedMountRequest {
        label: account.label.clone(),
        account: account.id.clone(),
        provider: "icloud".into(),
        drive: account.drive.id.clone(),
        root: account.root_id.clone(),
        mount: account.mount_path.clone(),
    };

    let check = manager
        .check_keep_both(&account.label, Some(&selected))
        .await?;
    assert_eq!(super::describe_remote(&unindexed_remote_v2), "42 bytes");
    assert_eq!(
        crate::Capabilities::current()
            .capabilities
            .get("icloud-keep-both-check"),
        Some(&1)
    );
    assert_eq!(
        (check.considered, check.passed, check.location_mismatch),
        (4, 2, 0)
    );
    assert!(
        !provider.calls().iter().any(|id| id == &native_pkg.id),
        "native package rows must make zero network calls: {:?}",
        provider.calls()
    );

    let reply = manager
        .keep_both_on(&account.label, Some(&selected))
        .await?;
    assert_eq!((reply.considered, reply.kept), (4, 2));

    assert!(
        vault
            .load(&format!("upload/{}", ordinary_create.id))
            .await?
            .is_none(),
        "resolved ordinary create checkpoint must be cleaned up"
    );
    assert!(
        vault
            .load(&format!("upload/{}", ordinary_replace.id))
            .await?
            .is_none(),
        "resolved ordinary replace checkpoint must be cleaned up"
    );
    assert!(
        vault
            .load(&format!("upload/{}", native_import.id))
            .await?
            .is_some(),
        "untouched native package import checkpoint must remain intact"
    );

    let j = journal.lock().expect("journal");
    let remaining_failed = j.failed_upload_list(10)?;
    let remaining_ids: Vec<_> = remaining_failed.iter().map(|r| r.id).collect();
    assert_eq!(remaining_ids.len(), 2);
    assert!(remaining_ids.contains(&native_import.id));
    assert!(remaining_ids.contains(&native_replace.id));

    let all = j.list(0, 20)?;
    let pending_copies: Vec<_> = all
        .iter()
        .filter(|r| r.state == crate::journal::UploadState::Pending)
        .collect();
    assert_eq!(pending_copies.len(), 2);
    assert!(pending_copies.iter().any(|r| matches!(
        &r.intent,
        UploadIntent::Create { parent, name }
            if parent == cirrove_icloud::ROOT_ID
                && name.starts_with("Report (conflicted copy ")
                && name.ends_with(").txt")
    )));
    assert!(pending_copies.iter().any(|r| matches!(
        &r.intent,
        UploadIntent::Create { parent, name }
            if parent == &docs_folder.id
                && name.starts_with("Notes (conflicted copy ")
                && name.ends_with(").md")
    )));
    Ok(())
}

#[tokio::test]
async fn icloud_keep_both_preserves_original_export_uuid_on_moved_renamed_trashed_or_bad_parent()
-> Result<()> {
    use cirrove_core::upload::UploadIntent;

    let temp = tempfile::tempdir()?;
    let state = temp.path().join("state");
    crate::private_dir(&state)?;

    let root_folder = Node {
        id: cirrove_icloud::ROOT_ID.into(),
        parent_id: None,
        name: "iCloud Drive".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: Some("root-v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let other_folder = Node {
        id: "FOLDER::com.apple.CloudDocs::other".into(),
        parent_id: Some(cirrove_icloud::ROOT_ID.into()),
        name: "Other".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: Some("other-v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let app_container = Node {
        id: "FOLDER::com.apple.CloudDocs::app-container".into(),
        parent_id: Some(cirrove_icloud::ROOT_ID.into()),
        name: "Pages".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: Some("app-v1".into()),
        content_version: None,
        target: None,
        package: true,
    };
    let renamed_remote = Node {
        id: "FILE::com.apple.CloudDocs::renamed".into(),
        parent_id: Some(cirrove_icloud::ROOT_ID.into()),
        name: "RenamedOnPhone.txt".into(),
        kind: NodeKind::File,
        size: 10,
        modified_unix: 0,
        etag: Some("r-v2".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let moved_remote = Node {
        id: "FILE::com.apple.CloudDocs::moved".into(),
        parent_id: Some(other_folder.id.clone()),
        name: "Moved.txt".into(),
        kind: NodeKind::File,
        size: 10,
        modified_unix: 0,
        etag: Some("m-v2".into()),
        content_version: None,
        target: None,
        package: false,
    };
    // Non-iWork FILE items that flipped DATA -> PACKAGE return package: false
    // from /retrieveItemDetails (ICloudDrive::node) and are only uncovered via
    // /download/by_id in validate_write_target.
    let flipped_package_remote = Node {
        id: "FILE::com.apple.CloudDocs::flipped-pkg".into(),
        parent_id: Some(cirrove_icloud::ROOT_ID.into()),
        name: "Bundle.rtfd".into(),
        kind: NodeKind::File,
        size: 10,
        modified_unix: 0,
        etag: Some("p-v2".into()),
        content_version: None,
        target: None,
        package: false,
    };

    let provider = ICloudRecoveryProvider::with_package_tokens(
        vec![
            root_folder,
            other_folder,
            app_container.clone(),
            renamed_remote.clone(),
            moved_remote.clone(),
            flipped_package_remote.clone(),
        ],
        [flipped_package_remote.id.clone()],
    );
    let account = icloud_recovery_account(temp.path().join("mount"));
    let engine = Engine::new(account.clone(), provider, state.clone()).await?;
    let scope = engine.scope(&account.drive.id);

    let mut j = UploadJournal::open(
        &state.join("accounts").join(&account.id).join("journal"),
        &account.id,
        64 * 1024 * 1024,
    )?;

    let mut expected_exports = Vec::new();
    for (id, original_name) in [
        (renamed_remote.id.as_str(), "BeforeRename.txt"),
        (moved_remote.id.as_str(), "Moved.txt"),
        ("FILE::com.apple.CloudDocs::trashed-file", "Trashed.txt"),
        (flipped_package_remote.id.as_str(), "Bundle.rtfd"),
    ] {
        let initial = Node {
            id: id.into(),
            parent_id: Some(cirrove_icloud::ROOT_ID.into()),
            name: original_name.into(),
            kind: NodeKind::File,
            size: 4,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: None,
            target: None,
            package: false,
        };
        let wf = j.create_working(scope.clone(), initial, false, &b"base"[..])?;
        j.write_working(wf.id, 0, b"edited")?;
        j.seal_working(wf.id)?;
        let row = j.claim_next()?.expect("replace queued");
        j.stop_attempt(
            row.id,
            row.attempt.expect("attempt"),
            crate::journal::UploadState::Conflict,
        )?;
        expected_exports.push(row.id);
    }

    let unconfirmed_local_parent = format!("local-directory-{}", uuid::Uuid::new_v4());
    for (parent, name) in [
        (
            "FOLDER::com.apple.CloudDocs::trashed-folder",
            "InTrashed.txt",
        ),
        (app_container.id.as_str(), "InAppContainer.txt"),
        (unconfirmed_local_parent.as_str(), "InLocalDir.txt"),
    ] {
        let row = j.enqueue(
            scope.clone(),
            UploadIntent::Create {
                parent: parent.into(),
                name: name.into(),
            },
            &b"new bytes"[..],
        )?;
        let claimed = j.claim_next()?.expect("create queued");
        assert_eq!(claimed.id, row.id);
        j.stop_attempt(
            claimed.id,
            claimed.attempt.expect("attempt"),
            crate::journal::UploadState::Conflict,
        )?;
        expected_exports.push(row.id);
    }

    let journal = Arc::new(std::sync::Mutex::new(j));
    let fs = CloudFs::new_experimental_writable(engine.clone(), journal.clone()).await?;
    let manager = Manager::with_test_mount(engine.clone(), Some(fs.write_control()?)).await;
    let selected = crate::SelectedMountRequest {
        label: account.label.clone(),
        account: account.id.clone(),
        provider: "icloud".into(),
        drive: account.drive.id.clone(),
        root: account.root_id.clone(),
        mount: account.mount_path.clone(),
    };

    let reply = manager
        .keep_both_on(&account.label, Some(&selected))
        .await?;
    assert_eq!((reply.considered, reply.kept), (7, 0));

    let check = manager
        .check_keep_both(&account.label, Some(&selected))
        .await?;
    assert_eq!(
        (check.considered, check.passed, check.location_mismatch),
        (7, 0, 2)
    );

    let j = journal.lock().expect("journal");
    assert_eq!(j.failed_upload_list(10)?.len(), 7);
    for id in expected_exports {
        j.local_export_source(id)?;
    }
    Ok(())
}
