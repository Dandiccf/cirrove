//! Namespace ordering, durable recovery and worker faults; no cloud access.
#![allow(clippy::unwrap_used)]
use async_trait::async_trait;
use cirrove_core::mutation::*;
use cirrove_core::{CancellationToken, Node, NodeKind, Scope};
use cirrove_service::journal::{JournalError, MutationState, UploadIntent, UploadJournal};
use cirrove_service::mutations::MutationWorker;
use std::{
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
fn scope() -> Scope {
    Scope {
        account: "fixture".into(),
        provider: "onedrive".into(),
        collection: "drive".into(),
    }
}
fn before() -> Node {
    Node {
        package: false,
        id: "file".into(),
        parent_id: Some("source".into()),
        name: "old.txt".into(),
        kind: NodeKind::File,
        size: 5,
        modified_unix: 0,
        etag: Some("original".into()),
        content_version: Some("content".into()),
        target: None,
    }
}
fn request() -> MutationRequest {
    MutationRequest {
        scope: scope(),
        intent: MutationIntent::Relocate {
            before: before(),
            parent: "destination".into(),
            name: "Grüße.txt".into(),
        },
    }
}
fn receipt(request: &MutationRequest) -> MutationReceipt {
    match &request.intent {
        MutationIntent::Relocate {
            before,
            parent,
            name,
        } => {
            let mut node = before.clone();
            node.parent_id = Some(parent.clone());
            node.name = name.clone();
            node.etag = Some("new".into());
            MutationReceipt::Upsert(node)
        }
        MutationIntent::CreateFolder { parent, name } => {
            let mut node = before();
            node.id = "new-folder".into();
            node.kind = NodeKind::Folder;
            node.parent_id = Some(parent.clone());
            node.name = name.clone();
            MutationReceipt::Upsert(node)
        }
        MutationIntent::RemoveFile { before }
        | MutationIntent::RemoveFolder { before }
        | MutationIntent::TrashNativeDocument { before } => MutationReceipt::Removed {
            item: before.id.clone(),
        },
    }
}
fn journal(root: &std::path::Path) -> UploadJournal {
    // This helper opens fresh/released owners. A concurrent fork can briefly
    // retain a CLOEXEC descriptor until exec; held-owner exclusion is tested
    // separately with direct opens and must still fail immediately.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match UploadJournal::open(root, "fixture", 1024 * 1024) {
            Err(JournalError::Busy) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(2))
            }
            result => return result.unwrap(),
        }
    }
}
#[test]
fn prepared_file_removal_accepts_only_its_exact_removed_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let mut journal = journal(&tmp.path().join("journal"));
    let request = MutationRequest {
        scope: scope(),
        intent: MutationIntent::RemoveFile { before: before() },
    };
    let queued = journal.enqueue_mutation(request).unwrap();
    let claimed = journal.claim_mutation().unwrap().unwrap();
    let attempt = claimed.attempt.unwrap();
    journal
        .record_prepared_mutation(queued.id, attempt, "file".into())
        .unwrap();
    assert_eq!(
        journal
            .acknowledge_mutation(
                queued.id,
                attempt,
                MutationReceipt::Removed {
                    item: "file".into(),
                },
            )
            .unwrap(),
        MutationState::Applied
    );
    assert_eq!(
        journal.mutation(queued.id).unwrap().state,
        MutationState::Applied
    );
}
#[test]
fn uploads_and_namespace_changes_share_item_and_destination_ordering() {
    let tmp = tempfile::tempdir().unwrap();
    let mut j = journal(&tmp.path().join("journal"));
    let upload = j
        .enqueue(
            scope(),
            UploadIntent::Replace {
                item: "file".into(),
                expected_etag: "original".into(),
            },
            b"hello".as_slice(),
        )
        .unwrap();
    let mutation = j.enqueue_mutation(request()).unwrap();
    let collision = j
        .enqueue(
            scope(),
            UploadIntent::Create {
                parent: "destination".into(),
                name: "GRÜßE.txt".into(),
            },
            b"hello".as_slice(),
        )
        .unwrap();
    let unrelated = j
        .enqueue(
            scope(),
            UploadIntent::Create {
                parent: "source".into(),
                name: "unrelated.txt".into(),
            },
            b"hello".as_slice(),
        )
        .unwrap();
    assert!(j.claim_mutation().unwrap().is_none());
    let active = j.claim_next().unwrap().unwrap();
    assert_eq!(active.id, upload.id);
    assert_eq!(j.claim_next().unwrap().unwrap().id, unrelated.id);
    assert!(j.claim_next().unwrap().is_none());
    let mut node = before();
    node.etag = Some("uploaded".into());
    j.acknowledge(active.id, active.attempt.unwrap(), node)
        .unwrap();
    let active = j.claim_mutation().unwrap().unwrap();
    assert_eq!(active.id, mutation.id);
    j.acknowledge_mutation(active.id, active.attempt.unwrap(), receipt(&active.request))
        .unwrap();
    assert_eq!(j.claim_next().unwrap().unwrap().id, collision.id);
}
#[test]
fn legacy_queue_migrates_and_stale_mutation_attempts_cannot_acknowledge() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("journal");
    let mut j = journal(&root);
    let upload = j
        .enqueue(
            scope(),
            UploadIntent::Create {
                parent: "source".into(),
                name: "a".into(),
            },
            b"hello".as_slice(),
        )
        .unwrap();
    drop(j);
    let db = rusqlite::Connection::open(root.join("uploads.db")).unwrap();
    db.execute_batch("DROP TABLE write_resources; DROP TABLE write_queue; DROP TABLE mutations; DROP TABLE namespace_operations; DROP TABLE namespace_remote; DROP TABLE namespace_entries; DROP TABLE namespace_objects; DROP TABLE namespace_scopes; PRAGMA user_version=2;").unwrap();
    drop(db);
    let mut j = journal(&root);
    assert_eq!(j.get(upload.id).unwrap().size, 5);
    let mutation = j.enqueue_mutation(request()).unwrap();
    assert!(mutation.sequence > upload.sequence);
    let old = j.claim_mutation().unwrap().unwrap();
    drop(j);
    let mut j = journal(&root);
    assert_eq!(
        j.mutation(old.id).unwrap().state,
        MutationState::VerifyRequired
    );
    let active = j.claim_mutation().unwrap().unwrap();
    assert_ne!(active.attempt, old.attempt);
    assert!(matches!(
        j.acknowledge_mutation(old.id, old.attempt.unwrap(), receipt(&old.request)),
        Err(JournalError::Stale)
    ));
    j.acknowledge_mutation(active.id, active.attempt.unwrap(), receipt(&active.request))
        .unwrap();
    drop(j);
    let j = journal(&root);
    assert_eq!(j.mutation(active.id).unwrap().state, MutationState::Applied);
}
#[test]
fn requests_reject_wildcards_recursive_delete_shortcuts_and_foreign_accounts() {
    let mut r = request();
    if let MutationIntent::Relocate { before, .. } = &mut r.intent {
        before.etag = Some("*".into());
    }
    assert!(r.validate().is_err());
    assert!(
        UploadIntent::Replace {
            item: "file".into(),
            expected_etag: "*".into()
        }
        .validate()
        .is_err()
    );
    let mut folder = before();
    folder.kind = NodeKind::Folder;
    r.intent = MutationIntent::RemoveFile { before: folder };
    assert!(r.validate().is_err());
    r = request();
    if let MutationIntent::Relocate { before, .. } = &mut r.intent {
        before.kind = NodeKind::Shortcut;
    }
    assert!(r.validate().is_err());
    let tmp = tempfile::tempdir().unwrap();
    let mut j = journal(&tmp.path().join("journal"));
    r = request();
    r.scope.account = "other".into();
    assert!(matches!(j.enqueue_mutation(r), Err(JournalError::Account)));
    let queued = j.enqueue_mutation(request()).unwrap();
    let active = j.claim_mutation().unwrap().unwrap();
    assert_eq!(active.id, queued.id);
    assert!(matches!(
        j.record_prepared_mutation(
            active.id,
            active.attempt.unwrap(),
            "https://signed.example/secret".into()
        ),
        Err(JournalError::Intent)
    ));
}
struct Provider {
    mode: &'static str,
    reject_session: AtomicBool,
    reject_storage: AtomicBool,
    preparations: AtomicUsize,
    mutations: AtomicUsize,
    checks: AtomicUsize,
    observed_operations: Mutex<Vec<String>>,
    journal: Weak<Mutex<UploadJournal>>,
    entered: tokio::sync::Notify,
}
impl Provider {
    fn unlocked(&self) {
        if let Some(j) = self.journal.upgrade() {
            assert!(
                j.try_lock().is_ok(),
                "journal lock held during provider request"
            );
        }
    }
}
#[async_trait]
impl MutationProvider for Provider {
    async fn prepare_mutation_for_operation(
        &self,
        operation: &str,
        r: &MutationRequest,
        c: &CancellationToken,
    ) -> Result<Option<String>> {
        self.unlocked();
        if self.mode == "operation_lost" {
            self.observed_operations
                .lock()
                .unwrap()
                .push(operation.into());
        }
        self.prepare_mutation(r, c).await
    }

    async fn mutate_operation(
        &self,
        operation: &str,
        r: &MutationRequest,
        prepared_item: Option<&str>,
        c: &CancellationToken,
    ) -> Result<MutationReceipt> {
        if self.mode == "operation_lost" {
            self.unlocked();
            assert!(prepared_item.is_none());
            self.observed_operations
                .lock()
                .unwrap()
                .push(operation.into());
            self.mutations.fetch_add(1, Ordering::SeqCst);
            return Err(MutationError::Uncertain);
        }
        self.mutate_prepared(r, prepared_item, c).await
    }

    async fn reconcile_operation(
        &self,
        operation: &str,
        r: &MutationRequest,
        prepared_item: Option<&str>,
        c: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        if self.reject_storage.load(Ordering::SeqCst) {
            return Err(MutationError::InsufficientStorage);
        }
        if self.reject_session.load(Ordering::SeqCst) {
            return Err(cirrove_core::ProviderError::Authentication.into());
        }
        if self.mode == "operation_lost" {
            self.unlocked();
            assert!(prepared_item.is_none());
            self.observed_operations
                .lock()
                .unwrap()
                .push(operation.into());
            self.checks.fetch_add(1, Ordering::SeqCst);
            return Ok(MutationReconciliation::Applied(receipt(r)));
        }
        self.reconcile_prepared_mutation(r, prepared_item, c).await
    }

    async fn prepare_mutation(
        &self,
        _: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        if self.mode == "cancel_before_apply" {
            cancel.cancel();
            return Ok(None);
        }
        self.unlocked();
        if matches!(self.mode, "prepare_conflict" | "prepare_version_changed") {
            self.preparations.fetch_add(1, Ordering::SeqCst);
            return Err(if self.mode == "prepare_version_changed" {
                cirrove_core::ProviderError::VersionChanged.into()
            } else {
                MutationError::Conflict
            });
        }
        if self.mode == "prepared_lost" {
            self.preparations.fetch_add(1, Ordering::SeqCst);
            Ok(Some("reserved-folder-id".into()))
        } else {
            Ok(None)
        }
    }

    async fn mutate(&self, r: &MutationRequest, c: &CancellationToken) -> Result<MutationReceipt> {
        self.unlocked();
        self.mutations.fetch_add(1, Ordering::SeqCst);
        if self.mode == "unsent_throttled" {
            return Err(MutationError::CreateNotSent(
                cirrove_core::ProviderError::Throttled(Duration::from_secs(3)),
            ));
        }
        if self.mode == "unsent_denied" {
            return Err(MutationError::CreateNotSent(
                cirrove_core::ProviderError::Permission,
            ));
        }
        if self.mode == "block" {
            self.entered.notify_one();
            c.cancelled().await;
        }
        if self.mode == "conflict" {
            return Err(MutationError::Conflict);
        }
        if self.mode == "success" {
            return Ok(receipt(r));
        }
        Err(MutationError::Uncertain)
    }
    async fn mutate_prepared(
        &self,
        r: &MutationRequest,
        prepared_item: Option<&str>,
        c: &CancellationToken,
    ) -> Result<MutationReceipt> {
        if self.mode != "prepared_lost" {
            return self.mutate(r, c).await;
        }
        self.unlocked();
        assert_eq!(prepared_item, Some("reserved-folder-id"));
        self.mutations.fetch_add(1, Ordering::SeqCst);
        Err(MutationError::Uncertain)
    }
    async fn reconcile_mutation(
        &self,
        r: &MutationRequest,
        _: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        self.unlocked();
        self.checks.fetch_add(1, Ordering::SeqCst);
        Ok(if self.mode == "indeterminate" {
            MutationReconciliation::Indeterminate
        } else if self.mode == "changed_content" {
            let MutationReceipt::Upsert(mut node) = receipt(r) else {
                panic!("expected rename fixture")
            };
            node.content_version = Some("external-content".into());
            MutationReconciliation::Applied(MutationReceipt::Upsert(node))
        } else {
            MutationReconciliation::Applied(receipt(r))
        })
    }
    async fn reconcile_prepared_mutation(
        &self,
        r: &MutationRequest,
        prepared_item: Option<&str>,
        c: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        if self.mode != "prepared_lost" {
            return self.reconcile_mutation(r, c).await;
        }
        self.unlocked();
        assert_eq!(prepared_item, Some("reserved-folder-id"));
        self.checks.fetch_add(1, Ordering::SeqCst);
        let MutationReceipt::Upsert(mut node) = receipt(r) else {
            panic!("expected prepared folder receipt")
        };
        node.id = "reserved-folder-id".into();
        Ok(MutationReconciliation::Applied(MutationReceipt::Upsert(
            node,
        )))
    }
}
fn provider(mode: &'static str, j: &Arc<Mutex<UploadJournal>>) -> Arc<Provider> {
    Arc::new(Provider {
        mode,
        reject_session: AtomicBool::new(false),
        reject_storage: AtomicBool::new(false),
        preparations: AtomicUsize::new(0),
        mutations: AtomicUsize::new(0),
        checks: AtomicUsize::new(0),
        observed_operations: Mutex::new(Vec::new()),
        journal: Arc::downgrade(j),
        entered: tokio::sync::Notify::new(),
    })
}

#[tokio::test]
async fn worker_passes_the_same_durable_operation_id_to_prepare_apply_and_reconcile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("journal");
    let j = Arc::new(Mutex::new(journal(&root)));
    let record = j.lock().unwrap().enqueue_mutation(request()).unwrap();
    let p = provider("operation_lost", &j);
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::VerifyRequired
    );
    drop(worker);
    drop(j);

    let j = Arc::new(Mutex::new(journal(&root)));
    j.lock().unwrap().request_mutation_retry(record.id).unwrap();
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::Applied
    );
    assert_eq!(
        *p.observed_operations.lock().unwrap(),
        vec![
            record.id.to_string(),
            record.id.to_string(),
            record.id.to_string()
        ]
    );
    assert_eq!(p.mutations.load(Ordering::SeqCst), 1);
    assert_eq!(p.checks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn prepared_identity_survives_restart_and_reconciles_without_a_second_reservation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("journal");
    let j = Arc::new(Mutex::new(journal(&root)));
    let mut create = request();
    create.intent = MutationIntent::CreateFolder {
        parent: "destination".into(),
        name: "new-folder".into(),
    };
    let record = j.lock().unwrap().enqueue_mutation(create).unwrap();
    let p = provider("prepared_lost", &j);
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::VerifyRequired
    );
    assert_eq!(
        j.lock()
            .unwrap()
            .mutation(record.id)
            .unwrap()
            .prepared_item
            .as_deref(),
        Some("reserved-folder-id")
    );
    drop(worker);
    drop(j);

    let j = Arc::new(Mutex::new(journal(&root)));
    j.lock().unwrap().request_mutation_retry(record.id).unwrap();
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::Applied
    );
    assert_eq!(p.preparations.load(Ordering::SeqCst), 1);
    assert_eq!(p.mutations.load(Ordering::SeqCst), 1);
    assert_eq!(p.checks.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn worker_exposes_content_conflict_after_a_lost_rename_instead_of_acknowledging_a_new_base() {
    let tmp = tempfile::tempdir().unwrap();
    let j = Arc::new(Mutex::new(journal(&tmp.path().join("journal"))));
    let moved = j.lock().unwrap().enqueue_mutation(request()).unwrap();
    let next = j
        .lock()
        .unwrap()
        .enqueue_after(moved.id, b"my saved bytes".as_slice())
        .unwrap();
    let p = provider("changed_content", &j);
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::VerifyRequired
    );
    j.lock().unwrap().request_mutation_retry(moved.id).unwrap();
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(result.state, MutationState::Conflict);
    assert!(result.issue.is_some());
    assert!(j.lock().unwrap().claim_next().unwrap().is_none());
    assert_eq!(
        j.lock().unwrap().get(next.id).unwrap().state,
        cirrove_service::journal::UploadState::Pending
    );
    assert_eq!(p.mutations.load(Ordering::SeqCst), 1);
    assert_eq!(p.checks.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn lost_success_reconciles_after_restart_without_a_second_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("journal");
    let j = Arc::new(Mutex::new(journal(&root)));
    let record = j.lock().unwrap().enqueue_mutation(request()).unwrap();
    let p = provider("lost", &j);
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::VerifyRequired
    );
    drop(worker);
    drop(j);
    let j = Arc::new(Mutex::new(journal(&root)));
    j.lock().unwrap().request_mutation_retry(record.id).unwrap();
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::Applied
    );
    assert_eq!(p.mutations.load(Ordering::SeqCst), 1);
    assert_eq!(p.checks.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn uncertain_deletion_needs_review_and_does_not_loop_or_block_other_files() {
    let tmp = tempfile::tempdir().unwrap();
    let j = Arc::new(Mutex::new(journal(&tmp.path().join("journal"))));
    let mut r = request();
    r.intent = MutationIntent::RemoveFile { before: before() };
    let record = j.lock().unwrap().enqueue_mutation(r).unwrap();
    let p = provider("indeterminate", &j);
    let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
    worker.run_once().await.unwrap();
    j.lock().unwrap().request_mutation_retry(record.id).unwrap();
    assert_eq!(
        worker.run_once().await.unwrap().unwrap().state,
        MutationState::NeedsReview
    );
    assert!(worker.run_once().await.unwrap().is_none());
    let later = j.lock().unwrap().enqueue_mutation(request()).unwrap();
    assert!(worker.run_once().await.unwrap().is_none());
    let mut independent = request();
    if let MutationIntent::Relocate { before, name, .. } = &mut independent.intent {
        before.id = "other".into();
        before.name = "other.txt".into();
        *name = "other.txt".into();
    }
    let other = j.lock().unwrap().enqueue_mutation(independent).unwrap();
    assert_eq!(worker.run_once().await.unwrap().unwrap().id, other.id);
    assert_eq!(
        j.lock().unwrap().mutation(later.id).unwrap().state,
        MutationState::Pending
    );
    assert_eq!(p.mutations.load(Ordering::SeqCst), 2);
}
#[tokio::test]
async fn cancelled_namespace_call_releases_the_worker_and_retains_uncertainty() {
    let tmp = tempfile::tempdir().unwrap();
    let j = Arc::new(Mutex::new(journal(&tmp.path().join("journal"))));
    j.lock().unwrap().enqueue_mutation(request()).unwrap();
    let p = provider("block", &j);
    let cancel = CancellationToken::new();
    let worker = MutationWorker::new(j, p.clone(), cancel.clone());
    let running = tokio::spawn(async move { worker.run_once().await });
    tokio::time::timeout(Duration::from_secs(3), p.entered.notified())
        .await
        .unwrap();
    cancel.cancel();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), running)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap()
            .state,
        MutationState::VerifyRequired
    );
}
#[test]
#[ignore = "child process entry point for namespace SIGKILL fixture"]
fn namespace_crash_child() {
    let root = std::env::var("CIRROVE_MUTATION_FIXTURE_ROOT").unwrap();
    let root = std::path::Path::new(&root);
    let mut j = journal(&root.join("journal"));
    let record = j.enqueue_mutation(request()).unwrap();
    let active = j.claim_mutation().unwrap().unwrap();
    let phase = std::env::var("CIRROVE_MUTATION_FIXTURE_PHASE").unwrap();
    if phase == "applied" || phase == "resolved" {
        j.acknowledge_mutation(active.id, active.attempt.unwrap(), receipt(&active.request))
            .unwrap();
    }
    if phase == "resolved" {
        // A successor mutation resolves against its predecessor's receipt, and
        // only the claim that follows performs that resolution. It is the one
        // path through resolve_mutation.
        let mut successor = request();
        if let MutationIntent::Relocate { name, .. } = &mut successor.intent {
            *name = "renamed-again.txt".into();
        }
        j.enqueue_mutation_after(record.id, successor).unwrap();
        let _ = j.claim_mutation().unwrap();
    }
    std::fs::write(
        root.join("reached"),
        cirrove_service::journal::durable::reached().join("\n"),
    )
    .unwrap();
    std::fs::write(root.join("ready"), record.id.to_string()).unwrap();
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}
fn ready_marker_uuid(path: &std::path::Path) -> Option<uuid::Uuid> {
    std::fs::read_to_string(path).ok()?.parse().ok()
}

#[test]
fn crash_readiness_requires_a_complete_uuid_not_an_existing_file() {
    let temp = tempfile::tempdir().unwrap();
    let ready = temp.path().join("ready");
    assert!(ready_marker_uuid(&ready).is_none());
    std::fs::write(&ready, "").unwrap();
    assert!(ready_marker_uuid(&ready).is_none());
    std::fs::write(&ready, "00000000-").unwrap();
    assert!(ready_marker_uuid(&ready).is_none());
    let expected = uuid::Uuid::new_v4();
    std::fs::write(&ready, expected.to_string()).unwrap();
    assert_eq!(ready_marker_uuid(&ready), Some(expected));
}

#[test]
fn actual_sigkill_preserves_pending_outcome_and_acknowledged_receipt() {
    for phase in ["applying", "applied", "resolved"] {
        let tmp = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "namespace_crash_child", "--ignored"])
            .env("CIRROVE_MUTATION_FIXTURE_ROOT", tmp.path())
            .env("CIRROVE_MUTATION_FIXTURE_PHASE", phase)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let id = loop {
            // Creation is visible before fs::write has published the UUID.
            // Do not kill the child in that interval or parse an empty marker.
            if let Some(id) = ready_marker_uuid(&tmp.path().join("ready")) {
                break id;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("fixture did not become ready");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        child.kill().unwrap();
        child.wait().unwrap();
        let j = journal(&tmp.path().join("journal"));
        let record = j.mutation(id).unwrap();
        assert_eq!(
            record.state,
            if phase == "applying" {
                MutationState::VerifyRequired
            } else {
                MutationState::Applied
            }
        );
        assert_eq!(record.receipt.is_some(), phase != "applying");
    }
}

/// Changes the daemon has given up on are counted, and the ones it is still
/// working on are not.
///
/// A terminal namespace mutation is a disagreement the mount has already acted
/// on locally and the provider never took. Fourteen of them sat in a live
/// account's journal while `cirrove status` reported nothing of the kind -- the
/// directories were hidden in the mount and present in the drive, and no field
/// anywhere said so. This is the number that says so.
///
/// Counting `Pending` or `Applying` would make the figure useless: those are the
/// ordinary state of a working daemon and it would never read zero.
#[test]
fn only_changes_the_daemon_has_stopped_retrying_are_counted_as_stuck() {
    let tmp = tempfile::tempdir().unwrap();
    let mut j = journal(&tmp.path().join("journal"));
    assert_eq!(
        j.stuck_mutations().unwrap(),
        0,
        "a fresh journal is stuck on nothing"
    );

    // Queued and in flight: the daemon is still working, so nothing is stuck.
    let queued = j.enqueue_mutation(request()).unwrap();
    assert_eq!(j.stuck_mutations().unwrap(), 0);
    let active = j.claim_mutation().unwrap().unwrap();
    assert_eq!(active.id, queued.id);
    assert_eq!(j.stuck_mutations().unwrap(), 0);

    // Given up on: counted.
    j.defer_mutation(
        active.id,
        active.attempt.unwrap(),
        MutationState::Conflict,
        Duration::from_secs(0),
    )
    .unwrap();
    assert_eq!(
        j.stuck_mutations().unwrap(),
        1,
        "a conflicted change is one the provider never took"
    );

    // Applied: not stuck, and it must not be double-counted against the one
    // that is. A different item, because a conflict deliberately blocks the
    // linear chain on the resource it touched -- claiming another change to the
    // same file is exactly what must not happen.
    let mut other = request();
    if let MutationIntent::Relocate { before, name, .. } = &mut other.intent {
        before.id = "second-file".into();
        before.name = "second.txt".into();
        // The destination slot is a resource too, so it has to differ as well.
        *name = "second-destination.txt".into();
    }
    let second = j.enqueue_mutation(other).unwrap();
    let claimed = j.claim_mutation().unwrap().unwrap();
    assert_eq!(claimed.id, second.id);
    j.acknowledge_mutation(
        claimed.id,
        claimed.attempt.unwrap(),
        receipt(&claimed.request),
    )
    .unwrap();
    assert_eq!(
        j.stuck_mutations().unwrap(),
        1,
        "an applied change must not be counted, and must not hide the stuck one"
    );
}

/// What it refuses, and why each refusal is the right answer rather than a gap.
#[test]
fn discarding_refuses_anything_it_cannot_unwind_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let mut j = journal(&tmp.path().join("journal"));

    // Still being worked on: not stuck, and discarding would race the worker.
    let live = j.enqueue_mutation(request()).unwrap();
    assert!(matches!(
        j.discard_stuck_removal(live.id),
        Err(JournalError::Stale)
    ));

    // A stuck creation leaves the local tree depending on it -- children
    // parented to a folder that was never made -- which is a different problem
    // from clearing a flag, and is refused rather than half-handled. Its own
    // journal, so that the claim above cannot pick the wrong pending change.
    let other = tempfile::tempdir().unwrap();
    let mut j = journal(&other.path().join("journal"));
    let object = j
        .create_namespace_directory(scope(), "root".into(), "never-made".into())
        .unwrap();
    let creation = j.claim_mutation().unwrap().unwrap();
    assert_eq!(creation.id, object.latest.unwrap());
    j.defer_mutation(
        creation.id,
        creation.attempt.unwrap(),
        MutationState::Conflict,
        Duration::from_secs(0),
    )
    .unwrap();
    assert!(matches!(
        j.discard_stuck_removal(creation.id),
        Err(JournalError::Intent)
    ));
    // It stays counted, so refusing to clear it never hides it.
    assert_eq!(j.stuck_mutations().unwrap(), 1);
}

/// A change that failed is one the cloud never decided about; a change in
/// conflict is one it did.
///
/// Until 2026-09-15 the only thing a person could do with either was discard
/// it, which throws away work for the first kind and is the right answer only
/// for the second. `request_mutation_retry` has refused `Conflict` since it was
/// written and nothing outside the journal ever called it, so the distinction
/// existed in the code and nowhere a user could reach.
#[test]
fn a_failed_change_can_be_tried_again_and_a_conflicted_one_cannot() {
    let tmp = tempfile::tempdir().unwrap();
    let mut j = journal(&tmp.path().join("journal"));

    // The conflict first, and on its own item: a conflict deliberately blocks
    // the linear chain on the resource it touched.
    let mut other = request();
    if let MutationIntent::Relocate { before, name, .. } = &mut other.intent {
        before.id = "another-item".into();
        before.name = "another.txt".into();
        // The destination slot is a resource too, so it has to differ as well.
        *name = "another-destination.txt".into();
    }
    let conflicted = j.enqueue_mutation(other).unwrap();
    let active = j.claim_mutation().unwrap().unwrap();
    assert_eq!(active.id, conflicted.id);
    j.defer_mutation(
        active.id,
        active.attempt.unwrap(),
        MutationState::Conflict,
        Duration::from_secs(0),
    )
    .unwrap();
    assert!(
        j.request_mutation_retry(conflicted.id).is_err(),
        "re-sending a conflict would act on whatever is at that path now"
    );

    let failed = j.enqueue_mutation(request()).unwrap();
    let active = j.claim_mutation().unwrap().unwrap();
    assert_eq!(active.id, failed.id);
    j.defer_mutation(
        active.id,
        active.attempt.unwrap(),
        MutationState::Failed,
        Duration::from_secs(0),
    )
    .unwrap();
    assert_eq!(
        j.stuck_mutations().unwrap(),
        2,
        "both kinds are changes the daemon has stopped retrying"
    );
    j.request_mutation_retry(failed.id)
        .expect("a failure is worth another try");
    assert_eq!(
        j.stuck_mutations().unwrap(),
        1,
        "the failure is queued again; the conflict stays stuck until somebody decides"
    );
    // And it is the conflict that is left, not the other way round.
    let left = j.stuck_mutation_list(10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, conflicted.id);
}

#[test]
fn verified_content_is_bound_to_both_revisions_and_survives_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("journal");
    let mut j = journal(&root);
    let mut r = request();
    if let MutationIntent::Relocate { before, .. } = &mut r.intent {
        before.content_version = None;
    }
    let queued = j.enqueue_mutation(r.clone()).unwrap();
    let active = j.claim_mutation().unwrap().unwrap();
    let result = receipt(&r);
    let proof = VerifiedMutationContent::for_relocation(&r, &result, "a".repeat(64)).unwrap();
    assert!(
        j.acknowledge_verified_mutation(
            queued.id,
            active.attempt.unwrap(),
            result.clone(),
            proof.clone()
        )
        .is_err(),
        "proof acknowledgement is a recovery-only path"
    );
    drop(j);
    let mut j = journal(&root);
    let active = j.claim_mutation().unwrap().unwrap();
    assert_eq!(active.state, MutationState::Verifying);
    for field in [
        "account",
        "provider",
        "collection",
        "item",
        "source_etag",
        "result_etag",
        "size",
        "digest",
    ] {
        let mut wrong = proof.clone();
        match field {
            "account" => wrong.scope.account = "foreign".into(),
            "provider" => wrong.scope.provider = "foreign".into(),
            "collection" => wrong.scope.collection = "foreign".into(),
            "item" => wrong.item = "foreign".into(),
            "source_etag" => wrong.source_etag = "changed".into(),
            "result_etag" => wrong.result_etag = "changed".into(),
            "size" => wrong.size += 1,
            _ => wrong.sha256 = "invalid".into(),
        }
        assert!(
            matches!(
                j.acknowledge_verified_mutation(
                    queued.id,
                    active.attempt.unwrap(),
                    result.clone(),
                    wrong
                ),
                Err(JournalError::Corrupt)
            ),
            "{field}"
        );
        let still = j.mutation(queued.id).unwrap();
        assert_eq!(still.state, MutationState::Verifying);
        assert!(still.receipt.is_none() && still.verified_content.is_none());
    }
    assert!(
        j.acknowledge_verified_mutation(
            queued.id,
            uuid::Uuid::new_v4(),
            result.clone(),
            proof.clone()
        )
        .is_err()
    );
    assert_eq!(
        j.acknowledge_verified_mutation(
            queued.id,
            active.attempt.unwrap(),
            result.clone(),
            proof.clone()
        )
        .unwrap(),
        MutationState::Applied
    );
    drop(j);
    let mut j = journal(&root);
    let saved = j.mutation(queued.id).unwrap();
    assert!(saved.verified_content.as_ref() == Some(&proof));
    assert!(saved.receipt.as_ref() == Some(&result));
    let next = j.enqueue_after(queued.id, b"later".as_slice()).unwrap();
    let claimed = j.claim_next().unwrap().unwrap();
    assert_eq!(claimed.id, next.id);
    assert_eq!(
        claimed.intent,
        UploadIntent::Replace {
            item: "file".into(),
            expected_etag: "new".into()
        }
    );
}

#[test]
fn namespace_observation_without_lineage_or_verified_content_still_requires_review() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("journal");
    let mut j = journal(&root);
    let mut r = request();
    if let MutationIntent::Relocate { before, .. } = &mut r.intent {
        before.content_version = None;
    }
    let queued = j.enqueue_mutation(r.clone()).unwrap();
    j.claim_mutation().unwrap().unwrap();
    drop(j);
    let mut j = journal(&root);
    let active = j.claim_mutation().unwrap().unwrap();
    assert_eq!(
        j.acknowledge_mutation(queued.id, active.attempt.unwrap(), receipt(&r))
            .unwrap(),
        MutationState::NeedsReview
    );
    assert!(j.mutation(queued.id).unwrap().verified_content.is_none());
}

#[test]
fn verified_content_never_authorizes_packages_folders_or_different_size() {
    let r = request();
    let result = receipt(&r);
    for change in ["size", "package", "folder"] {
        let mut modified = result.clone();
        if let MutationReceipt::Upsert(n) = &mut modified {
            match change {
                "size" => n.size += 1,
                "package" => n.package = true,
                _ => n.kind = NodeKind::Folder,
            }
        }
        assert!(VerifiedMutationContent::for_relocation(&r, &modified, "a".repeat(64)).is_err());
    }
}

#[tokio::test]
async fn session_rejection_preserves_namespace_intent_and_prepared_identity_across_restart() {
    namespace_refusal_preserves_intent(false).await;
}

#[tokio::test]
async fn storage_refusal_preserves_namespace_intent_until_explicit_verified_retry() {
    namespace_refusal_preserves_intent(true).await;
}

async fn namespace_refusal_preserves_intent(storage: bool) {
    let mut folder = before();
    folder.kind = NodeKind::Folder;
    folder.size = 0;
    for intent in [
        request().intent,
        MutationIntent::RemoveFile { before: before() },
        MutationIntent::RemoveFolder { before: folder },
        MutationIntent::CreateFolder {
            parent: "destination".into(),
            name: "new-folder".into(),
        },
    ] {
        let create = matches!(intent, MutationIntent::CreateFolder { .. });
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("journal");
        let j = Arc::new(Mutex::new(journal(&root)));
        let record = j
            .lock()
            .unwrap()
            .enqueue_mutation(MutationRequest {
                scope: scope(),
                intent: intent.clone(),
            })
            .unwrap();
        let p = provider(if create { "prepared_lost" } else { "lost" }, &j);
        let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            MutationState::VerifyRequired
        );
        let prepared = j.lock().unwrap().mutation(record.id).unwrap().prepared_item;
        if create {
            assert_eq!(prepared.as_deref(), Some("reserved-folder-id"));
        }
        j.lock().unwrap().request_mutation_retry(record.id).unwrap();
        if storage {
            p.reject_storage.store(true, Ordering::SeqCst);
        } else {
            p.reject_session.store(true, Ordering::SeqCst);
        }
        let result = worker.run_once().await.unwrap().unwrap();
        assert_eq!(result.state, MutationState::Failed);
        let expected = if storage {
            MutationError::InsufficientStorage.to_string()
        } else {
            cirrove_core::ProviderError::Authentication.to_string()
        };
        assert_eq!(result.issue.as_deref(), Some(expected.as_str()));
        assert!(worker.run_once().await.unwrap().is_none());
        drop(worker);
        drop(j);
        let j = Arc::new(Mutex::new(journal(&root)));
        let retained = j.lock().unwrap().mutation(record.id).unwrap();
        assert!(retained.request.intent == intent);
        assert_eq!(retained.prepared_item, prepared);
        p.reject_session.store(false, Ordering::SeqCst);
        p.reject_storage.store(false, Ordering::SeqCst);
        let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
        assert!(worker.run_once().await.unwrap().is_none());
        j.lock().unwrap().request_mutation_retry(record.id).unwrap();
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            MutationState::Applied
        );
        assert_eq!(p.mutations.load(Ordering::SeqCst), 1);
        assert_eq!(p.checks.load(Ordering::SeqCst), 1);
        assert_eq!(
            j.lock().unwrap().mutation(record.id).unwrap().prepared_item,
            prepared
        );
    }
}

#[tokio::test]
async fn preparation_conflict_stops_without_dispatch_and_survives_restart() {
    for mode in ["prepare_conflict", "prepare_version_changed"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("journal");
        let j = Arc::new(Mutex::new(journal(&root)));
        let mut r = request();
        let mut folder = before();
        folder.id = "folder".into();
        folder.kind = NodeKind::Folder;
        folder.name = "Owned".into();
        r.intent = MutationIntent::RemoveFolder { before: folder };
        let record = j.lock().unwrap().enqueue_mutation(r.clone()).unwrap();
        let p = provider(mode, &j);
        let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
        let outcome = worker.run_once().await.unwrap().unwrap();
        assert_eq!(outcome.id, record.id);
        assert_eq!(outcome.state, MutationState::Conflict);
        assert!(outcome.issue.is_some());
        assert!(worker.run_once().await.unwrap().is_none());
        assert_eq!(p.preparations.load(Ordering::SeqCst), 1);
        assert_eq!(p.mutations.load(Ordering::SeqCst), 0);
        assert_eq!(p.checks.load(Ordering::SeqCst), 0);
        drop(worker);
        drop(j);
        let j = Arc::new(Mutex::new(journal(&root)));
        let restored = j.lock().unwrap().mutation(record.id).unwrap();
        assert_eq!(restored.state, MutationState::Conflict);
        assert!(restored.request == r);
        assert!(restored.prepared_item.is_none());
        assert!(restored.attempt.is_none());
        assert!(matches!(
            j.lock().unwrap().request_mutation_retry(record.id),
            Err(JournalError::Stale)
        ));
        let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
        assert!(worker.run_once().await.unwrap().is_none());
        // An unrelated item still progresses while this exact revision is held.
        let other = j.lock().unwrap().enqueue_mutation(request()).unwrap();
        assert_eq!(worker.run_once().await.unwrap().unwrap().id, other.id);
    }
}

#[tokio::test]
async fn onedrive_recycling_rechecks_retention_after_restart_and_explicit_retry() {
    check_retention_retry(false).await;
}

#[tokio::test]
async fn onedrive_rename_rechecks_retention_after_restart_and_explicit_retry() {
    check_retention_retry(true).await;
}

async fn check_retention_retry(rename: bool) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let j = Arc::new(Mutex::new(journal(&root)));
    let mut change = if rename {
        MutationRequest {
            scope: scope(),
            intent: MutationIntent::Relocate {
                before: before(),
                parent: "source".into(),
                name: "new.txt".into(),
            },
        }
    } else {
        MutationRequest {
            scope: scope(),
            intent: MutationIntent::RemoveFile { before: before() },
        }
    };
    change.scope.collection = "shared".into();
    let id = j.lock().unwrap().enqueue_mutation(change).unwrap().id;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = Arc::new(
        cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint)
            .unwrap()
            .with_checkout_identity("me", "00000000-0000-4000-8000-000000000018"),
    );
    let server = tokio::spawn(async move {
        let file = r#"{"id":"file","name":"old.txt","file":{},"size":5,"eTag":"original","parentReference":{"driveId":"shared","id":"source"}}"#;
        let probe = ("GET /v1.0/drives/shared/items/file?%24select=", 200, file);
        let parent = (
            "GET /v1.0/drives/shared/items/source?%24select=",
            200,
            r#"{"id":"source","name":"Folder","folder":{},"parentReference":{"driveId":"shared"}}"#,
        );
        let verify = ("GET /v1.0/drives/shared/items/file ", 200, file);
        let policy = "GET /v1.0/drives/shared/items/file/retentionLabel ";
        for (expected, status, body) in [
            probe,
            (
                policy,
                200,
                r#"{"retentionSettings":{"isDeleteAllowed":false,"isMetadataUpdateAllowed":false}}"#,
            ),
            verify,
            probe,
            (policy, 403, "private"),
            verify,
            probe,
            (
                policy,
                200,
                r#"{"retentionSettings":{"isDeleteAllowed":true,"isMetadataUpdateAllowed":true,"isContentUpdateAllowed":false}}"#,
            ),
            if rename {
                (
                    "PATCH /v1.0/drives/shared/items/file ",
                    200,
                    r#"{"id":"file","name":"new.txt","file":{},"size":5,"eTag":"new","parentReference":{"driveId":"shared","id":"source"}}"#,
                )
            } else {
                ("DELETE /v1.0/drives/shared/items/file ", 204, "")
            },
        ].into_iter().flat_map(|step| {
            // Business renames recheck the current folder even without file rights.
            std::iter::once(step).chain((rename && step == probe).then_some(parent))
        }).collect::<Vec<_>>() {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(8), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                assert!(header.len() < 8192);
                header.push(socket.read_u8().await.unwrap());
            }
            assert!(
                header.starts_with(expected.as_bytes()),
                "unexpected namespace request"
            );
            if expected.starts_with("PATCH ") {
                let header = String::from_utf8(header).unwrap().to_ascii_lowercase();
                let length = header
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                assert!(length < 1024);
                socket.read_exact(&mut vec![0; length]).await.unwrap();
            }
            let response = format!(
                "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let worker = MutationWorker::new(j.clone(), graph.clone(), CancellationToken::new());
    let first = worker.run_once().await.unwrap().unwrap();
    assert_eq!(first.state, MutationState::Failed);
    assert!(first.issue.unwrap().contains(if rename {
        "retention policy blocks metadata updates"
    } else {
        "retention policy blocks deletion"
    }));
    drop(worker);
    drop(j);
    let reopened = Arc::new(Mutex::new(journal(&root)));
    let worker = MutationWorker::new(reopened.clone(), graph, CancellationToken::new());
    for state in [MutationState::Failed, MutationState::Applied] {
        assert!(worker.run_once().await.unwrap().is_none());
        assert!(
            reopened
                .lock()
                .unwrap()
                .mutation(id)
                .unwrap()
                .receipt
                .is_none()
        );
        reopened.lock().unwrap().request_mutation_retry(id).unwrap();
        assert_eq!(
            worker.run_once().await.unwrap().unwrap().state,
            MutationState::Pending
        );
        let result = worker.run_once().await.unwrap().unwrap();
        assert_eq!(result.state, state);
        if state == MutationState::Failed {
            let issue = result.issue.unwrap();
            assert!(issue.contains("cannot verify the retention policy"));
            assert!(!issue.contains("private"));
        }
    }
    server.await.unwrap();
    let receipt = reopened.lock().unwrap().mutation(id).unwrap().receipt;
    if rename {
        assert!(
            matches!(receipt,Some(MutationReceipt::Upsert(node)) if node.id=="file" && node.name=="new.txt")
        );
    } else {
        assert!(matches!(receipt,Some(MutationReceipt::Removed{item}) if item=="file"));
    }
}

#[tokio::test]
async fn onedrive_refused_folder_move_rechecks_the_kind_after_restart() {
    for (moved, package, expected) in [
        (true, true, MutationState::Conflict),
        (false, true, MutationState::Conflict),
        (true, false, MutationState::Applied),
        (false, false, MutationState::Pending),
    ] {
        check_denied_folder_change(false, moved, package, expected).await;
    }
}

#[tokio::test]
async fn onedrive_refused_folder_removal_cannot_replay_against_a_notebook() {
    check_denied_folder_change(true, false, true, MutationState::Conflict).await;
    check_denied_folder_change(true, false, false, MutationState::Pending).await;
}

async fn check_denied_folder_change(
    remove: bool,
    moved: bool,
    package: bool,
    expected: MutationState,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("journal");
    let j = Arc::new(Mutex::new(journal(&root)));
    let mut folder = before();
    folder.kind = NodeKind::Folder;
    folder.size = 0;
    let change = MutationRequest {
        scope: scope(),
        intent: if remove {
            MutationIntent::RemoveFolder { before: folder }
        } else {
            MutationIntent::Relocate {
                before: folder,
                parent: "destination".into(),
                name: "Team".into(),
            }
        },
    };
    let id = j.lock().unwrap().enqueue_mutation(change).unwrap().id;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = Arc::new(
        cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint).unwrap(),
    );
    let server = tokio::spawn(async move {
        let item = "GET /v1.0/drives/drive/items/file ";
        let folder = serde_json::json!({"id":"file","name":"old.txt","folder":{},"eTag":"original",
                "parentReference":{"driveId":"drive","id":"source"}});
        let mut observed = folder.clone();
        if moved {
            observed["name"] = "Team".into();
            observed["parentReference"]["id"] = "destination".into();
        }
        if package {
            observed["package"] = serde_json::json!({});
        }
        let (check, reply, change) = if remove {
            (
                "GET /v1.0/drives/drive/items/file/children?",
                r#"{"value":[]}"#,
                "DELETE /v1.0/drives/drive/items/file ",
            )
        } else {
            (
                "GET /v1.0/drives/drive/items/destination?%24select=",
                r#"{"id":"destination","folder":{}}"#,
                "PATCH /v1.0/drives/drive/items/file ",
            )
        };
        for (method, status, body) in [
            (
                "GET /v1.0/drives/drive/items/file?%24select=",
                200,
                folder.to_string(),
            ),
            (check, 200, reply.into()),
            (change, 403, "private".into()),
            (item, 403, "private".into()),
            (item, 200, observed.to_string()),
        ] {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(8), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                assert!(header.len() < 8192);
                header.push(socket.read_u8().await.unwrap());
            }
            assert!(
                header.starts_with(method.as_bytes()),
                "unexpected namespace request"
            );
            if method.starts_with("PATCH ") {
                let header = String::from_utf8(header).unwrap().to_ascii_lowercase();
                let length = header
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                assert!(length < 1024);
                socket.read_exact(&mut vec![0; length]).await.unwrap();
            }
            let response = format!(
                "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let worker = MutationWorker::new(j.clone(), graph.clone(), CancellationToken::new());
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(result.state, MutationState::Failed);
    assert_eq!(
        result.issue,
        Some(cirrove_core::ProviderError::Permission.to_string())
    );
    drop(worker);
    drop(j);
    let reopened = Arc::new(Mutex::new(journal(&root)));
    let worker = MutationWorker::new(reopened.clone(), graph, CancellationToken::new());
    for state in [MutationState::Failed, expected] {
        assert!(worker.run_once().await.unwrap().is_none());
        reopened.lock().unwrap().request_mutation_retry(id).unwrap();
        assert_eq!(worker.run_once().await.unwrap().unwrap().state, state);
    }
    server.await.unwrap();
    let retained = reopened.lock().unwrap().mutation(id).unwrap();
    assert_eq!(
        retained.receipt.is_some(),
        expected == MutationState::Applied
    );
    assert_eq!(retained.state, expected);
}

#[tokio::test]
async fn onedrive_cancelled_folder_create_is_pending_only_before_post() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (after_post, expected) in [
        (true, MutationState::VerifyRequired),
        (false, MutationState::Pending),
    ] {
        tokio::time::timeout(Duration::from_secs(8), async {
            let temp = tempfile::tempdir().unwrap();
            let j = Arc::new(Mutex::new(journal(&temp.path().join("journal"))));
            let id = j
                .lock()
                .unwrap()
                .enqueue_mutation(MutationRequest {
                    scope: scope(),
                    intent: MutationIntent::CreateFolder {
                        parent: "destination".into(),
                        name: "Team".into(),
                    },
                })
                .unwrap()
                .id;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
            let graph = Arc::new(
                cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint)
                    .unwrap(),
            );
            let cancel = CancellationToken::new();
            let worker = MutationWorker::new(j.clone(), graph, cancel.clone());
            let running = tokio::spawn(async move { worker.run_once().await });
            for method in [
                "GET /v1.0/drives/drive/items/destination?",
                "POST /v1.0/drives/drive/items/destination/children ",
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    assert!(header.len() < 8192);
                    header.push(socket.read_u8().await.unwrap());
                }
                assert!(header.starts_with(method.as_bytes()), "unexpected request");
                if method.starts_with("GET ") && after_post {
                    let body = r#"{"id":"destination","folder":{}}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                    continue;
                }
                if after_post {
                    let header = String::from_utf8(header).unwrap().to_ascii_lowercase();
                    let length = header
                        .lines()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    assert!((1..1024).contains(&length));
                    socket.read_exact(&mut vec![0; length]).await.unwrap();
                }
                // Only cancellation may end the request. Keep the peer open until then.
                cancel.cancel();
                let result = running.await.unwrap().unwrap().unwrap();
                drop(socket);
                assert_eq!(result.state, expected);
                assert_eq!(j.lock().unwrap().mutation(id).unwrap().state, expected);
                break;
            }
        })
        .await
        .expect("folder creation did not stop on cancellation");
    }
}

#[tokio::test]
async fn onedrive_denied_parent_read_allows_explicit_retry_but_lost_create_does_not() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (first_status, lost) in [(500, false), (403, false), (403, true)] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("journal");
        let j = Arc::new(Mutex::new(journal(&root)));
        let id = j
            .lock()
            .unwrap()
            .enqueue_mutation(MutationRequest {
                scope: scope(),
                intent: MutationIntent::CreateFolder {
                    parent: "destination".into(),
                    name: "Team".into(),
                },
            })
            .unwrap()
            .id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let graph = Arc::new(
            cirrove_onedrive::OneDrive::synthetic_loopback("fixture".into(), &endpoint).unwrap(),
        );
        let server = tokio::spawn(async move {
            for (method, status, body) in [
                (
                    "GET /v1.0/drives/drive/items/destination?",
                    first_status,
                    "private",
                ),
                (
                    "GET /v1.0/drives/drive/items/destination?",
                    200,
                    r#"{"id":"destination","folder":{}}"#,
                ),
                (
                    "POST /v1.0/drives/drive/items/destination/children ",
                    201,
                    r#"{"id":"fresh","name":"Team","folder":{},"parentReference":{"id":"destination","driveId":"drive"}}"#,
                ),
            ] {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(8), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    assert!(header.len() < 8192);
                    header.push(socket.read_u8().await.unwrap());
                }
                assert!(
                    header.starts_with(method.as_bytes()),
                    "unexpected create request"
                );
                if method.starts_with("POST ") {
                    let header = String::from_utf8(header).unwrap().to_ascii_lowercase();
                    let length = header
                        .lines()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    assert!(length < 1024);
                    socket.read_exact(&mut vec![0; length]).await.unwrap();
                    if lost {
                        return;
                    }
                }
                let response = format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                if status == 500 {
                    return;
                }
            }
        });
        let worker = MutationWorker::new(j.clone(), graph.clone(), CancellationToken::new());
        let first = worker.run_once().await.unwrap().unwrap();
        if first_status == 500 {
            assert_eq!(first.state, MutationState::Pending);
            assert!(worker.run_once().await.unwrap().is_none());
            server.await.unwrap();
            continue;
        }
        assert_eq!(first.state, MutationState::Failed);
        drop(worker);
        drop(j);
        let reopened = Arc::new(Mutex::new(journal(&root)));
        let worker = MutationWorker::new(reopened.clone(), graph, CancellationToken::new());
        assert!(worker.run_once().await.unwrap().is_none());
        reopened.lock().unwrap().request_mutation_retry(id).unwrap();
        let result = worker.run_once().await.unwrap().unwrap();
        assert_eq!(
            result.state,
            if lost {
                MutationState::VerifyRequired
            } else {
                MutationState::Applied
            }
        );
        server.await.unwrap();
        if lost {
            reopened.lock().unwrap().request_mutation_retry(id).unwrap();
            assert_eq!(
                worker.run_once().await.unwrap().unwrap().state,
                MutationState::NeedsReview
            );
        }
        assert!(worker.run_once().await.unwrap().is_none());
    }
}

#[tokio::test]
async fn folder_create_cancelled_before_first_provider_poll_is_pending() {
    let temp = tempfile::tempdir().unwrap();
    let j = Arc::new(Mutex::new(journal(&temp.path().join("journal"))));
    let id = j
        .lock()
        .unwrap()
        .enqueue_mutation(MutationRequest {
            scope: scope(),
            intent: MutationIntent::CreateFolder {
                parent: "destination".into(),
                name: "Team".into(),
            },
        })
        .unwrap()
        .id;
    let graph = provider("cancel_before_apply", &j);
    let worker = MutationWorker::new(j.clone(), graph.clone(), CancellationToken::new());
    let result = worker.run_once().await.unwrap().unwrap();
    assert_eq!(graph.mutations.load(Ordering::SeqCst), 0);
    assert_eq!(result.state, MutationState::Pending);
    assert_eq!(
        j.lock().unwrap().mutation(id).unwrap().state,
        MutationState::Pending
    );
}

#[tokio::test]
async fn unsent_relocation_retries_throttling_and_cancellation_before_dispatch() {
    for mode in ["unsent_throttled", "cancel_before_apply"] {
        let temp = tempfile::tempdir().unwrap();
        let j = Arc::new(Mutex::new(journal(&temp.path().join("journal"))));
        let id = j.lock().unwrap().enqueue_mutation(request()).unwrap().id;
        let p = provider(mode, &j);
        let worker = MutationWorker::new(j.clone(), p.clone(), CancellationToken::new());
        let result = worker.run_once().await.unwrap().unwrap();
        assert_eq!(result.state, MutationState::Pending, "{mode}");
        let record = j.lock().unwrap().mutation(id).unwrap();
        assert_eq!(record.state, MutationState::Pending);
        assert!(record.retry_at > 0 && record.attempt.is_none());
        assert_eq!(p.checks.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn unsent_removal_denied_before_dispatch_fails_without_create_proof() {
    let temp = tempfile::tempdir().unwrap();
    let j = Arc::new(Mutex::new(journal(&temp.path().join("journal"))));
    let id = j
        .lock()
        .unwrap()
        .enqueue_mutation(MutationRequest {
            scope: scope(),
            intent: MutationIntent::RemoveFile { before: before() },
        })
        .unwrap()
        .id;
    let worker = MutationWorker::new(
        j.clone(),
        provider("unsent_denied", &j),
        CancellationToken::new(),
    );
    let result = worker
        .run_once()
        .await
        .expect("unsent removal must settle")
        .unwrap();
    assert_eq!(result.state, MutationState::Failed);
    assert_eq!(
        j.lock().unwrap().mutation(id).unwrap().state,
        MutationState::Failed
    );
}
