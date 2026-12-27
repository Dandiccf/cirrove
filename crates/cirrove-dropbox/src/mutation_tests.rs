#![allow(clippy::unwrap_used)]

use super::*;
use crate::tests::{file, fixture, folder, rpc, rpc_status};
use cirrove_core::{NameProblem, ReadProvider, upload::CreateDispatch};
use serde_json::{Value, from_value};

const INITIAL_REV: &str = "0102030405060708";
const MOVED_REV: &str = "0202030405060708";
const ORIGINAL_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_HASH: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn revision_file(name: &str, path: &str, revision: &str, hash: &str) -> Value {
    let mut entry = file(name, path);
    entry["rev"] = json!(revision);
    entry["content_hash"] = json!(hash);
    entry
}

fn node(value: Value, parent: &str) -> Node {
    from_value::<Entry>(value)
        .unwrap()
        .node(parent)
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn root_mkdir_checks_the_returned_location() {
    let (provider, scope, task) = fixture(vec![rpc(
        "create_folder_v2",
        json!({"path":"/New","autorename":false}),
        json!({"metadata":{"id":"id:new","name":"New","path_lower":"/new"}}),
    )])
    .await;
    let cancel = CancellationToken::new();
    let mkdir = |parent: &str| MutationRequest {
        scope: scope.clone(),
        intent: MutationIntent::CreateFolder {
            parent: parent.into(),
            name: "New".into(),
        },
    };
    assert!(matches!(provider.mutate(&mkdir(ROOT_ID), &cancel).await,
        Ok(MutationReceipt::Upsert(created)) if created.id == "id:new" && created.parent_id.as_deref() == Some(ROOT_ID)));
    assert!(matches!(
        provider.reconcile_mutation(&mkdir(ROOT_ID), &cancel).await,
        Ok(MutationReconciliation::Indeterminate)
    ));
    task.await.unwrap();
}

fn rename(scope: cirrove_core::Scope, name: &str) -> MutationRequest {
    MutationRequest {
        scope,
        intent: MutationIntent::Relocate {
            before: node(file("Old.txt", "/old.txt"), ROOT_ID),
            parent: ROOT_ID.into(),
            name: name.into(),
        },
    }
}

#[tokio::test]
async fn invalid_names_are_rejected_before_dispatch() {
    let (provider, scope, task) = fixture(vec![]).await;
    for invalid in ["", ".", "..", "a/b", "bad\nname", "tail ", "a\u{7f}"] {
        assert!(
            matches!(
                provider.name_problem(invalid),
                Some(NameProblem::Invalid(_))
            ),
            "invalid name passed admission"
        );
    }
    assert!(provider.name_problem("Müsli.txt").is_none());
    let request = rename(scope, "tail ");
    let cancel = CancellationToken::new();
    assert!(matches!(
        provider.prepare_mutation(&request, &cancel).await,
        Err(MutationError::Invalid)
    ));
    assert!(matches!(
        provider.mutate(&request, &cancel).await,
        Err(MutationError::Invalid)
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn transient_source_checks_defer_in_preparation_before_move_or_delete() {
    for status in [503, 429] {
        let (provider, scope, task) = fixture(vec![rpc_status(
            "get_metadata",
            json!({"path":"id:file"}),
            status,
            Value::Null,
        )])
        .await;
        let mut request = rename(scope, "New.txt");
        if status == 429 {
            request.intent = MutationIntent::RemoveFile {
                before: request.intent.before().unwrap().clone(),
            };
        }
        let result = provider
            .prepare_mutation_for_operation("op", &request, &CancellationToken::new())
            .await;
        assert!(
            matches!(
                (status, result),
                (
                    503,
                    Err(MutationError::Provider(ProviderError::Unavailable))
                ) | (
                    429,
                    Err(MutationError::Provider(ProviderError::Throttled(_)))
                )
            ),
            "read-only lookup must defer before dispatch"
        );
        task.await.unwrap();
    }
}

#[tokio::test]
async fn expired_move_and_delete_preflights_report_transient_failures_as_unsent() {
    for (endpoint, status) in [("delete_v2", 429), ("move_v2", 503)] {
        let (provider, scope, task) = fixture(vec![
            rpc(
                "get_metadata",
                json!({"path":"id:file"}),
                file("Old.txt", "/old.txt"),
            ),
            rpc_status(
                "get_metadata",
                json!({"path":"id:file"}),
                status,
                Value::Null,
            ),
        ])
        .await;
        let request = file_mutation(scope, endpoint);
        let cancel = CancellationToken::new();
        provider
            .prepare_mutation_for_operation("op", &request, &cancel)
            .await
            .unwrap();
        provider.prepared.lock().await.as_mut().unwrap().checked -= Duration::from_secs(6);
        let mut dispatch = CreateDispatch::Unknown;
        let error = provider
            .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
            .await
            .err()
            .unwrap();
        task.await.unwrap();
        assert!(
            matches!(
                (status, &error),
                (
                    503,
                    MutationError::CreateNotSent(ProviderError::Unavailable)
                ) | (
                    429,
                    MutationError::CreateNotSent(ProviderError::Throttled(_))
                )
            ),
            "{endpoint} preflight returned {error:?}"
        );
        assert!(dispatch == CreateDispatch::Checking);
    }
}

fn file_mutation(scope: cirrove_core::Scope, endpoint: &str) -> MutationRequest {
    let mut request = rename(scope, "New.txt");
    if endpoint == "delete_v2" {
        request.intent = MutationIntent::RemoveFile {
            before: request.intent.before().unwrap().clone(),
        };
    }
    request
}

#[tokio::test]
async fn move_and_delete_distinguish_cooldown_from_a_lost_response() {
    for (endpoint, args) in [
        (
            "delete_v2",
            json!({"path":"id:file", "parent_rev":INITIAL_REV}),
        ),
        (
            "move_v2",
            json!({"from_path":"id:file","to_path":"/New.txt"}),
        ),
    ] {
        let source = || {
            rpc(
                "get_metadata",
                json!({"path":"id:file"}),
                file("Old.txt", "/old.txt"),
            )
        };
        let (provider, scope, task) = fixture(vec![
            source(),
            source(),
            rpc_status(endpoint, args, 0, Value::Null),
        ])
        .await;
        let request = file_mutation(scope, endpoint);
        let cancel = CancellationToken::new();
        let mut dispatch = CreateDispatch::Unknown;
        provider
            .prepare_mutation_for_operation("op", &request, &cancel)
            .await
            .unwrap();
        *provider.cooldown.lock().await =
            Some(tokio::time::Instant::now() + Duration::from_secs(30));
        let blocked = provider
            .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
            .await
            .err()
            .unwrap();
        let checking = dispatch == CreateDispatch::Checking;
        *provider.cooldown.lock().await = None;
        provider
            .prepare_mutation_for_operation("op", &request, &cancel)
            .await
            .unwrap();
        let lost = provider
            .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
            .await
            .err()
            .unwrap();
        task.await.unwrap();
        assert!(matches!(lost, MutationError::Uncertain));
        assert!(dispatch == CreateDispatch::Unknown);
        assert!(
            matches!(
                blocked,
                MutationError::CreateNotSent(ProviderError::Throttled(_))
            ),
            "{endpoint} cooldown returned {blocked:?}"
        );
        assert!(checking);
    }
}

#[tokio::test]
async fn move_preserves_token_failure_and_cancellation_reasons_before_dispatch() {
    struct Denied(ProviderError);
    #[async_trait]
    impl cirrove_core::TokenSource for Denied {
        async fn access_token(&self) -> std::result::Result<secrecy::SecretString, ProviderError> {
            Err(self.0.clone())
        }
    }

    for reason in [ProviderError::Permission, ProviderError::Unavailable] {
        let (mut provider, scope, task) = fixture(vec![rpc(
            "get_metadata",
            json!({"path":"id:file"}),
            file("Old.txt", "/old.txt"),
        )])
        .await;
        let request = rename(scope, "New.txt");
        let cancel = CancellationToken::new();
        provider
            .prepare_mutation_for_operation("op", &request, &cancel)
            .await
            .unwrap();
        task.await.unwrap();
        provider.tokens = std::sync::Arc::new(Denied(reason.clone()));
        let mut dispatch = CreateDispatch::Unknown;
        let error = provider
            .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
            .await
            .err()
            .unwrap();
        assert!(
            matches!(
                (reason, &error),
                (
                    ProviderError::Permission,
                    MutationError::Provider(ProviderError::Permission)
                ) | (
                    ProviderError::Unavailable,
                    MutationError::CreateNotSent(ProviderError::Unavailable)
                )
            ),
            "move token failure returned {error:?}"
        );
    }
    let (provider, scope, task) = fixture(vec![]).await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        provider.mutate(&rename(scope, "New.txt"), &cancel).await,
        Err(MutationError::CreateNotSent(ProviderError::Cancelled))
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn relocation_internal_error_and_lost_post_require_verification() {
    for status in [409, 503] {
        let (provider, scope, task) = fixture(vec![
            rpc(
                "get_metadata",
                json!({"path":"id:file"}),
                file("Old.txt", "/old.txt"),
            ),
            rpc_status(
                "move_v2",
                json!({"from_path":"id:file","to_path":"/New.txt"}),
                status,
                json!({"error":{".tag":"internal_error"}}),
            ),
            rpc(
                "get_metadata",
                json!({"path":"id:file"}),
                file("New.txt", "/new.txt"),
            ),
        ])
        .await;
        let request = rename(scope, "New.txt");
        let cancel = CancellationToken::new();
        let mut dispatch = CreateDispatch::Unknown;
        provider
            .prepare_mutation_for_operation("op", &request, &cancel)
            .await
            .unwrap();
        let result = provider
            .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
            .await;
        assert!(
            matches!(result, Err(MutationError::Uncertain)),
            "a move may already have completed"
        );
        assert!(dispatch == CreateDispatch::Unknown);
        assert!(matches!(
            provider.reconcile_mutation(&request, &cancel).await,
            Ok(MutationReconciliation::Applied(_))
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn mkdir_distinguishes_cooldown_from_a_lost_post() {
    let (provider, scope, task) = fixture(vec![rpc_status(
        "create_folder_v2",
        json!({"path":"/New"}),
        503,
        Value::Null,
    )])
    .await;
    let request = MutationRequest {
        scope,
        intent: MutationIntent::CreateFolder {
            parent: ROOT_ID.into(),
            name: "New".into(),
        },
    };
    let cancel = CancellationToken::new();
    let mut dispatch = CreateDispatch::Unknown;
    *provider.cooldown.lock().await = Some(tokio::time::Instant::now() + Duration::from_secs(30));
    let result = provider
        .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
        .await;
    assert!(
        matches!(
            result,
            Err(MutationError::CreateNotSent(ProviderError::Throttled(_)))
        ),
        "cooldown must leave mkdir unsent"
    );
    assert!(dispatch == CreateDispatch::Checking);
    *provider.cooldown.lock().await = None;
    let result = provider
        .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
        .await;
    assert!(matches!(result, Err(MutationError::Uncertain)));
    assert!(dispatch == CreateDispatch::Unknown);
    task.await.unwrap();
}

#[tokio::test]
async fn move_uses_stable_ids_and_validates_actual_revision_content() {
    let original = revision_file("old.txt", "/old.txt", INITIAL_REV, ORIGINAL_HASH);
    for (result_hash, matching) in [(ORIGINAL_HASH, true), (OTHER_HASH, false)] {
        let moved = revision_file("New.txt", "/projects/new.txt", MOVED_REV, result_hash);
        let (provider, scope, task) = fixture(vec![
            rpc("get_metadata", json!({"path":"id:file"}), original.clone()),
            rpc(
                "get_metadata",
                json!({"path":"id:folder"}),
                folder("Projects", "/projects"),
            ),
            rpc(
                "move_v2",
                json!({
                    "from_path":"id:file", "to_path":"id:folder/New.txt",
                    "autorename":false, "allow_ownership_transfer":false
                }),
                json!({"metadata":moved}),
            ),
            rpc(
                "get_metadata",
                json!({"path":"/projects"}),
                folder("Projects", "/projects"),
            ),
            rpc("get_metadata", json!({"path":"id:folder/New.txt"}), moved),
        ])
        .await;
        let request = MutationRequest {
            scope,
            intent: MutationIntent::Relocate {
                before: node(original.clone(), ROOT_ID),
                parent: "id:folder".into(),
                name: "New.txt".into(),
            },
        };
        let result = provider.mutate(&request, &CancellationToken::new()).await;
        if matching {
            let MutationReceipt::Upsert(moved) = result.unwrap() else {
                panic!("expected a moved file");
            };
            assert_eq!(moved.id, "id:file");
            assert_eq!(moved.etag.as_deref(), Some(MOVED_REV));
            assert_eq!(moved.parent_id.as_deref(), Some("id:folder"));
        } else {
            assert!(matches!(result, Err(MutationError::Conflict)));
        }
        task.await.unwrap();
    }
}

#[tokio::test]
async fn delete_is_bound_to_the_exact_item_and_original_revision() {
    let original = revision_file("old.txt", "/old.txt", INITIAL_REV, ORIGINAL_HASH);
    let (provider, scope, task) = fixture(vec![
        rpc("get_metadata", json!({"path":"id:file"}), original.clone()),
        rpc(
            "delete_v2",
            json!({"path":"id:file", "parent_rev":INITIAL_REV}),
            json!({"metadata":original.clone()}),
        ),
    ])
    .await;
    let request = MutationRequest {
        scope,
        intent: MutationIntent::RemoveFile {
            before: node(original, ROOT_ID),
        },
    };
    let result = provider.mutate(&request, &CancellationToken::new()).await;
    assert!(matches!(result, Ok(MutationReceipt::Removed { item }) if item == "id:file"));
    task.await.unwrap();
}

#[tokio::test]
async fn stale_shared_ids_cannot_be_used_as_write_sources_or_parents() {
    let mut shared_parent = folder("Projects", "/projects");
    shared_parent["sharing_info"] = json!({"shared_folder_id":"63", "read_only":false});
    let original = revision_file("old.txt", "/old.txt", INITIAL_REV, ORIGINAL_HASH);
    let mut shared_file = revision_file("old.txt", "/projects/old.txt", INITIAL_REV, ORIGINAL_HASH);
    shared_file["sharing_info"] = json!({"parent_shared_folder_id":"63", "read_only":false});
    let (provider, scope, task) = fixture(vec![
        metadata("id:folder", shared_parent.clone()),
        rpc("get_metadata", json!({"path":"id:file"}), original.clone()),
        rpc("get_metadata", json!({"path":"id:folder"}), shared_parent),
        rpc("get_metadata", json!({"path":"id:file"}), shared_file),
    ])
    .await;
    let nested = MutationRequest {
        scope: scope.clone(),
        intent: MutationIntent::CreateFolder {
            parent: "id:folder".into(),
            name: "New".into(),
        },
    };
    assert!(
        matches!(
            provider.mutate(&nested, &CancellationToken::new()).await,
            Err(MutationError::Conflict)
        ),
        "nested creation must reject a stale shared ID"
    );
    let stale = node(original, ROOT_ID);
    for intent in [
        MutationIntent::Relocate {
            before: stale.clone(),
            parent: "id:folder".into(),
            name: "New.txt".into(),
        },
        MutationIntent::RemoveFile { before: stale },
    ] {
        let request = MutationRequest {
            scope: scope.clone(),
            intent,
        };
        assert!(matches!(
            provider.mutate(&request, &CancellationToken::new()).await,
            Err(MutationError::Conflict)
        ));
    }
    task.await.unwrap();
}

#[tokio::test]
async fn stale_revision_and_recursive_delete_are_refused() {
    let original = revision_file("old.txt", "/old.txt", INITIAL_REV, ORIGINAL_HASH);
    let newer = revision_file("old.txt", "/old.txt", MOVED_REV, OTHER_HASH);
    let (provider, scope, task) =
        fixture(vec![rpc("get_metadata", json!({"path":"id:file"}), newer)]).await;
    let request = MutationRequest {
        scope: scope.clone(),
        intent: MutationIntent::RemoveFile {
            before: node(original, ROOT_ID),
        },
    };
    assert!(matches!(
        provider.mutate(&request, &CancellationToken::new()).await,
        Err(MutationError::Conflict)
    ));
    let folder = node(folder("Projects", "/projects"), ROOT_ID);
    let request = MutationRequest {
        scope,
        intent: MutationIntent::RemoveFolder { before: folder },
    };
    assert!(!provider.supports_empty_folder_removal());
    assert!(matches!(
        provider.mutate(&request, &CancellationToken::new()).await,
        Err(MutationError::Unsupported(_))
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn identical_file_at_old_location_does_not_authorize_replay() {
    let original = revision_file("old.txt", "/old.txt", INITIAL_REV, ORIGINAL_HASH);
    let (provider, scope, task) = fixture(vec![
        rpc("get_metadata", json!({"path":"id:file"}), original.clone()),
        rpc("get_metadata", json!({"path":"id:file"}), original.clone()),
    ])
    .await;
    let before = node(original, ROOT_ID);
    for intent in [
        MutationIntent::RemoveFile {
            before: before.clone(),
        },
        MutationIntent::Relocate {
            before,
            parent: ROOT_ID.into(),
            name: "new.txt".into(),
        },
    ] {
        let request = MutationRequest {
            scope: scope.clone(),
            intent,
        };
        assert!(matches!(
            provider
                .reconcile_mutation(&request, &CancellationToken::new())
                .await,
            Ok(MutationReconciliation::Indeterminate)
        ));
    }
    task.await.unwrap();
}

const STAGE: &str = ".cirrove-mkdir-a045ac9534ef794a25149f8b03ab0d71";
const TEMP: &str = ".cirrove-case-d9ffc2b89bfc4832a62628fc4e21c89c";

fn nested(scope: cirrove_core::Scope) -> MutationRequest {
    MutationRequest {
        scope,
        intent: MutationIntent::CreateFolder {
            parent: "id:folder".into(),
            name: "New".into(),
        },
    }
}

fn metadata(path: &str, item: Value) -> crate::tests::Step {
    rpc("get_metadata", json!({"path":path}), item)
}

fn move_args(id: &str, destination: &str) -> Value {
    json!({"from_path":id,"to_path":destination,"autorename":false,"allow_ownership_transfer":false})
}

fn conflict(args: Value) -> crate::tests::Step {
    rpc_status(
        "move_v2",
        args,
        409,
        json!({"error":{".tag":"to","to":{".tag":"conflict"}}}),
    )
}

fn staged() -> Value {
    json!({".tag":"folder","id":"id:stage","name":STAGE,"path_lower":format!("/{STAGE}")})
}

fn stage_steps() -> Vec<crate::tests::Step> {
    vec![
        metadata("id:folder", folder("Projects", "/projects")),
        rpc_status(
            "get_metadata",
            json!({"path":"id:folder/New"}),
            404,
            Value::Null,
        ),
        rpc(
            "create_folder_v2",
            json!({"path":format!("/{STAGE}"),"autorename":false}),
            json!({"metadata":staged()}),
        ),
    ]
}

async fn tracked(provider: &DropboxProvider, request: &MutationRequest) -> Result<MutationReceipt> {
    provider
        .mutate_tracking_create(
            "op",
            request,
            None,
            &CancellationToken::new(),
            &mut CreateDispatch::Unknown,
        )
        .await
}

#[tokio::test]
async fn nested_mkdir_follows_renamed_parent_and_checks_staging_identity() {
    for id in ["id:stage", "id:other"] {
        let moved = json!({".tag":"folder","id":id,"name":"New","path_lower":"/renamed/new"});
        let mut steps = stage_steps();
        steps.extend([
            rpc(
                "move_v2",
                move_args("id:stage", "id:folder/New"),
                json!({"metadata":moved}),
            ),
            metadata("/renamed", folder("Renamed", "/renamed")),
            metadata("id:folder/New", moved),
        ]);
        let (provider, scope, task) = fixture(steps).await;
        let request = nested(scope);
        provider
            .prepare_mutation_for_operation("op", &request, &CancellationToken::new())
            .await
            .unwrap();
        let result = tracked(&provider, &request).await;
        if id == "id:stage" {
            let receipt = result.unwrap();
            assert!(request.accepts(&receipt));
            assert!(matches!(receipt,MutationReceipt::Upsert(n) if n.id==id));
        } else {
            assert!(matches!(result, Err(MutationError::Uncertain)));
        }
        task.await.unwrap();
    }
}

#[tokio::test]
async fn nested_mkdir_occupied_destination_never_stages() {
    let (provider, scope, task) = fixture(vec![
        metadata("id:folder", folder("Projects", "/projects")),
        metadata("id:folder/New", file("New", "/projects/new")),
    ])
    .await;
    let mut dispatch = CreateDispatch::Unknown;
    let error = provider
        .mutate_tracking_create(
            "op",
            &nested(scope),
            None,
            &CancellationToken::new(),
            &mut dispatch,
        )
        .await
        .err()
        .unwrap();
    assert!(
        matches!(error, MutationError::Conflict),
        "occupied destination: {error:?}"
    );
    assert!(dispatch == CreateDispatch::Checking);
    task.await.unwrap();
}

#[tokio::test]
async fn nested_mkdir_preflight_failures_stay_unsent() {
    for status in [429, 503, 401, 0] {
        let steps = if status == 0 {
            vec![]
        } else {
            let mut steps = vec![metadata("id:folder", folder("Projects", "/projects"))];
            for _ in 0..if status == 401 { 2 } else { 1 } {
                steps.push(rpc_status(
                    "get_metadata",
                    json!({"path":"id:folder/New"}),
                    status,
                    Value::Null,
                ));
            }
            steps
        };
        let (provider, scope, task) = fixture(steps).await;
        let cancel = CancellationToken::new();
        if status == 0 {
            cancel.cancel();
        }
        let mut dispatch = CreateDispatch::Unknown;
        let error = provider
            .mutate_tracking_create("op", &nested(scope), None, &cancel, &mut dispatch)
            .await
            .err()
            .unwrap();
        assert!(
            matches!(
                (status, &error),
                (
                    429,
                    MutationError::CreateNotSent(ProviderError::Throttled(_))
                ) | (
                    503,
                    MutationError::CreateNotSent(ProviderError::Unavailable)
                ) | (
                    401,
                    MutationError::CreateNotSent(ProviderError::Authentication)
                ) | (0, MutationError::CreateNotSent(ProviderError::Cancelled))
            ),
            "preflight {status}: {error:?}"
        );
        assert!(dispatch == CreateDispatch::Checking);
        task.await.unwrap();
    }
}

#[tokio::test]
async fn nested_mkdir_race_cleans_only_confirmed_empty_stage() {
    for (entries, more) in [
        (vec![], false),
        (vec![file("Child", "/stage/child")], false),
        (vec![], true),
    ] {
        let mut steps = stage_steps();
        steps.extend([
            conflict(move_args("id:stage", "id:folder/New")),
            metadata("id:stage", staged()),
            rpc(
                "list_folder",
                json!({"path":"id:stage","recursive":false,"include_non_downloadable_files":true}),
                json!({"cursor":"end","has_more":more,"entries":entries}),
            ),
        ]);
        if entries.is_empty() && !more {
            steps.push(rpc(
                "delete_v2",
                json!({"path":"id:stage"}),
                json!({"metadata":staged()}),
            ));
        }
        steps.push(metadata("id:folder", folder("Projects", "/projects")));
        let (provider, scope, task) = fixture(steps).await;
        let error = tracked(&provider, &nested(scope)).await.err().unwrap();
        assert!(
            matches!(error, MutationError::Conflict),
            "move race: {error:?}"
        );
        provider.home_folder("id:folder").await.unwrap();
        task.await.unwrap();
    }
}

#[tokio::test]
async fn case_rename_verifies_file_bytes_and_reconciles_exact_id() {
    for hash in [ORIGINAL_HASH, OTHER_HASH] {
        let original = revision_file("Old.txt", "/old.txt", INITIAL_REV, ORIGINAL_HASH);
        let temp = revision_file(TEMP, &format!("/{TEMP}"), INITIAL_REV, ORIGINAL_HASH);
        let moved = revision_file("OLD.txt", "/old.txt", MOVED_REV, hash);
        let mut steps = vec![
            metadata("id:file", original),
            rpc(
                "move_v2",
                move_args("id:file", &format!("/{TEMP}")),
                json!({"metadata":temp}),
            ),
            rpc(
                "move_v2",
                move_args("id:file", "/OLD.txt"),
                json!({"metadata":moved}),
            ),
        ];
        if hash == ORIGINAL_HASH {
            steps.push(metadata("id:file", moved));
        }
        let (provider, scope, task) = fixture(steps).await;
        let request = rename(scope, "OLD.txt");
        let result = tracked(&provider, &request).await;
        if hash == ORIGINAL_HASH {
            assert!(request.accepts(&result.unwrap()));
            assert!(
                matches!(provider.reconcile_mutation(&request,&CancellationToken::new()).await.unwrap(),
                MutationReconciliation::Applied(receipt) if request.accepts(&receipt))
            );
        } else {
            assert!(matches!(result, Err(MutationError::Conflict)));
        }
        task.await.unwrap();
    }
}

#[tokio::test]
async fn case_rename_rolls_back_rejection_but_never_a_lost_reply() {
    for lost in [false, true] {
        let original = file("Old.txt", "/old.txt");
        let temp = file(TEMP, &format!("/{TEMP}"));
        let args = move_args("id:file", "/OLD.txt");
        let mut steps = vec![
            metadata("id:file", original.clone()),
            rpc(
                "move_v2",
                move_args("id:file", &format!("/{TEMP}")),
                json!({"metadata":temp}),
            ),
        ];
        if lost {
            steps.push(rpc_status("move_v2", args, 0, Value::Null));
            steps.push(metadata("id:file", file("OLD.txt", "/old.txt")));
        } else {
            steps.push(conflict(args));
            steps.push(rpc(
                "move_v2",
                move_args("id:file", "/Old.txt"),
                json!({"metadata":original}),
            ));
        }
        let (provider, scope, task) = fixture(steps).await;
        let request = rename(scope, "OLD.txt");
        let error = tracked(&provider, &request).await.err().unwrap();
        assert!(
            matches!(
                (lost, &error),
                (true, MutationError::Uncertain) | (false, MutationError::Conflict)
            ),
            "second hop: {error:?}"
        );
        if lost {
            assert!(matches!(
                provider
                    .reconcile_mutation(&request, &CancellationToken::new())
                    .await
                    .unwrap(),
                MutationReconciliation::Applied(_)
            ));
        }
        task.await.unwrap();
    }
}

#[tokio::test]
async fn home_folder_case_rename_uses_location_tag_and_reconciles() {
    let original = folder("Projects", "/projects");
    let temp = folder(TEMP, &format!("/{TEMP}"));
    let moved = folder("PROJECTS", "/projects");
    let (provider, scope, task) = fixture(vec![
        metadata("id:folder", original.clone()),
        rpc(
            "move_v2",
            move_args("id:folder", &format!("/{TEMP}")),
            json!({"metadata":temp}),
        ),
        rpc(
            "move_v2",
            move_args("id:folder", "/PROJECTS"),
            json!({"metadata":moved}),
        ),
        metadata("id:folder", moved),
    ])
    .await;
    let before = node(original, ROOT_ID);
    let request = MutationRequest {
        scope,
        intent: MutationIntent::Relocate {
            before: before.clone(),
            parent: ROOT_ID.into(),
            name: "PROJECTS".into(),
        },
    };
    request.validate().unwrap();
    assert!(provider.supports_same_parent_folder_rename());
    assert!(provider.supports_cross_parent_folder_move());
    let receipt = tracked(&provider, &request).await.unwrap();
    assert!(request.accepts(&receipt));
    assert!(matches!(receipt,MutationReceipt::Upsert(n) if n.etag!=before.etag));
    assert!(matches!(
        provider
            .reconcile_mutation(&request, &CancellationToken::new())
            .await
            .unwrap(),
        MutationReconciliation::Applied(_)
    ));
    let share = provider.bind_share("63".into(), "id:share".into()).unwrap();
    assert!(!share.supports_same_parent_folder_rename());
    assert!(!share.supports_cross_parent_folder_move());
    task.await.unwrap();
}

#[tokio::test]
async fn nested_mkdir_lost_move_never_deletes_or_adopts_by_path() {
    let mut steps = stage_steps();
    steps.push(rpc_status(
        "move_v2",
        move_args("id:stage", "id:folder/New"),
        0,
        Value::Null,
    ));
    steps.push(metadata("id:folder", folder("Projects", "/projects")));
    let (provider, scope, task) = fixture(steps).await;
    let request = nested(scope);
    let error = tracked(&provider, &request).await.err().unwrap();
    assert!(
        matches!(error, MutationError::Uncertain),
        "lost move: {error:?}"
    );
    assert!(matches!(
        provider
            .reconcile_mutation(&request, &CancellationToken::new())
            .await
            .unwrap(),
        MutationReconciliation::Indeterminate
    ));
    provider.home_folder("id:folder").await.unwrap();
    task.await.unwrap();
}
