#![allow(clippy::unwrap_used)]

use super::*;
use crate::tests::{file, fixture, folder, rpc};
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
async fn mkdir_verifies_the_parent_of_the_returned_identity() {
    let parent = folder("Projects", "/projects");
    let returned = json!({
        ".tag":"folder", "id":"id:new", "name":"New", "path_lower":"/projects/new"
    });
    let created_metadata = json!({
        "id":"id:new", "name":"New", "path_lower":"/projects/new"
    });
    for (visible_child, valid) in [
        (returned.clone(), true),
        (
            json!({
                ".tag":"folder", "id":"id:other", "name":"New", "path_lower":"/renamed/new"
            }),
            false,
        ),
    ] {
        let (provider, scope, task) = fixture(vec![
            rpc("get_metadata", json!({"path":"id:folder"}), parent.clone()),
            rpc(
                "create_folder_v2",
                json!({"path":"/projects/New", "autorename":false}),
                json!({"metadata": created_metadata}),
            ),
            rpc(
                "get_metadata",
                json!({"path":"id:folder/New"}),
                visible_child,
            ),
        ])
        .await;
        let request = MutationRequest {
            scope,
            intent: MutationIntent::CreateFolder {
                parent: "id:folder".into(),
                name: "New".into(),
            },
        };
        let result = provider.mutate(&request, &CancellationToken::new()).await;
        if valid {
            let MutationReceipt::Upsert(created) = result.unwrap() else {
                panic!("expected a created folder");
            };
            assert_eq!(created.id, "id:new");
            assert_eq!(created.parent_id.as_deref(), Some("id:folder"));
        } else {
            assert!(matches!(result, Err(MutationError::Uncertain)));
        }
        assert!(matches!(
            provider
                .reconcile_mutation(&request, &CancellationToken::new())
                .await,
            Ok(MutationReconciliation::Indeterminate)
        ));
        task.await.unwrap();
    }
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
        rpc(
            "get_metadata",
            json!({"path":"id:folder"}),
            shared_parent.clone(),
        ),
        rpc("get_metadata", json!({"path":"id:file"}), original.clone()),
        rpc("get_metadata", json!({"path":"id:folder"}), shared_parent),
        rpc("get_metadata", json!({"path":"id:file"}), shared_file),
    ])
    .await;
    let stale = node(original, ROOT_ID);
    for intent in [
        MutationIntent::CreateFolder {
            parent: "id:folder".into(),
            name: "New".into(),
        },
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
