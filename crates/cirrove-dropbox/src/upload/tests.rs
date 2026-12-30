#![allow(clippy::unwrap_used)]

use super::*;
use crate::ROOT_ID;
use crate::tests::{Step, content, file, fixture, folder, rpc};
use cirrove_core::{Scope, upload::UploadRepresentation};

const SESSION: &str = "session:upload-test";

fn start() -> Step {
    content(
        "upload_session/start",
        json!({"close": false}),
        &[],
        200,
        json!({"session_id": SESSION}),
    )
}

fn append(bytes: &[u8], offset: u64, status: u16, result: Value) -> Step {
    let mut args = json!({"cursor": {"session_id": SESSION, "offset": offset}});
    if !bytes.is_empty() {
        args["content_hash"] = json!(hex::encode(Sha256::digest(Sha256::digest(bytes))));
    }
    content("upload_session/append_v2", args, bytes, status, result)
}

fn request(scope: Scope, intent: UploadIntent, bytes: &[u8]) -> UploadRequest {
    UploadRequest {
        scope,
        intent,
        representation: UploadRepresentation::FileBytes,
        size: bytes.len() as u64,
        sha256: hex::encode(Sha256::digest(bytes)),
    }
}

fn progress(step: UploadStep) -> UploadProgress {
    let UploadStep::Continue(progress) = step else {
        panic!("expected upload progress");
    };
    progress
}

async fn begin(provider: &DropboxProvider, request: &UploadRequest) -> UploadProgress {
    let cancel = CancellationToken::new();
    let UploadStep::Prepared(prepared) = provider.begin_upload(request, &cancel).await.unwrap()
    else {
        panic!("expected a prepared checkpoint");
    };
    progress(
        provider
            .inspect_upload(request, &prepared, &cancel)
            .await
            .unwrap(),
    )
}

#[tokio::test]
async fn create_resumes_an_exact_lost_part_and_verifies_the_direct_receipt() {
    let bytes = b"data";
    let content_hash = hex::encode(Sha256::digest(Sha256::digest(bytes)));
    let intent = UploadIntent::Create {
        parent: "id:folder".into(),
        name: "Müsli.txt".into(),
    };
    let mut receipt = file("Müsli.txt", "/renamed/müsli.txt");
    receipt["content_hash"] = json!(content_hash);
    let offset_error = json!({
        "error": {".tag":"incorrect_offset", "correct_offset":4},
    });
    let parent = || {
        rpc(
            "get_metadata",
            json!({"path":"id:folder"}),
            folder("Renamed", "/renamed"),
        )
    };
    let (provider, scope, task) = fixture(vec![
        parent(),
        start(),
        append(bytes, 0, 503, Value::Null),
        append(&[], 0, 409, offset_error.clone()),
        append(bytes, 0, 409, offset_error),
        parent(),
        content(
            "upload_session/finish",
            json!({
                "cursor":{"session_id": SESSION, "offset":4},
                "commit":{
                    "path":"id:folder/Müsli.txt", "mode":"add",
                    "autorename":false, "strict_conflict":true,
                },
            }),
            &[],
            200,
            receipt.clone(),
        ),
        rpc("get_metadata", json!({"path":"id:file"}), receipt.clone()),
        rpc(
            "get_metadata",
            json!({"path":"/renamed"}),
            folder("Renamed", "/renamed"),
        ),
        rpc(
            "get_metadata",
            json!({"path":"id:folder/Müsli.txt"}),
            receipt,
        ),
    ])
    .await;
    let cancel = CancellationToken::new();
    let request = request(scope, intent, bytes);
    let initial = begin(&provider, &request).await;
    assert!(matches!(
        provider
            .upload_part(&request, &initial.checkpoint, 0, bytes.to_vec(), &cancel)
            .await,
        Err(UploadError::UnexpectedStatus(503)),
    ));
    let resumed = progress(
        provider
            .inspect_upload(&request, &initial.checkpoint, &cancel)
            .await
            .unwrap(),
    );
    assert_eq!(resumed.offset, 0);
    let UploadStep::Commit(commit) = provider
        .upload_part(&request, &resumed.checkpoint, 0, bytes.to_vec(), &cancel)
        .await
        .unwrap()
    else {
        panic!("expected a commit checkpoint");
    };
    let UploadStep::Complete(receipt) = provider
        .commit_upload(&request, &commit, &cancel)
        .await
        .unwrap()
    else {
        panic!("expected a verified remote receipt");
    };
    assert_eq!(receipt.parent_id.as_deref(), Some("id:folder"));
    assert_eq!(receipt.name, "Müsli.txt");
    assert_eq!(receipt.etag.as_deref(), Some("0102030405060708"));
    task.await.unwrap();
}

#[tokio::test]
async fn replacement_carries_revision_and_never_uses_an_overwrite_fallback() {
    let bytes = b"edit";
    let intent = UploadIntent::Replace {
        item: "id:file".into(),
        expected_etag: "0102030405060708".into(),
    };
    // Assert the concrete wire precondition independently of the shared test
    // helper so using unconditional overwrite could not pass this fixture.
    let finish = content(
        "upload_session/finish",
        json!({
            "cursor":{"session_id": SESSION, "offset":4},
            "commit":{
                "path":"id:file",
                "mode":{".tag":"update", "update":"0102030405060708"},
                "autorename":false,
                "strict_conflict":true,
            },
        }),
        &[],
        409,
        json!({
            "error":{".tag":"path", "path":{".tag":"conflict", "conflict":"file"}},
        }),
    );
    let source = || {
        rpc(
            "get_metadata",
            json!({"path":"id:file"}),
            file("Existing", "/existing"),
        )
    };
    let (provider, scope, task) = fixture(vec![
        source(),
        start(),
        append(bytes, 0, 200, Value::Null),
        source(),
        finish,
    ])
    .await;
    let cancel = CancellationToken::new();
    let request = request(scope, intent, bytes);
    let initial = begin(&provider, &request).await;
    let UploadStep::Commit(commit) = provider
        .upload_part(&request, &initial.checkpoint, 0, bytes.to_vec(), &cancel)
        .await
        .unwrap()
    else {
        panic!("expected a commit checkpoint");
    };
    assert!(matches!(
        provider.commit_upload(&request, &commit, &cancel).await,
        Err(UploadError::Conflict),
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn staged_upload_refuses_a_destination_that_became_a_share() {
    let bytes = b"data";
    let mut shared_parent = folder("Projects", "/projects");
    shared_parent["sharing_info"] = json!({"shared_folder_id":"63", "read_only":false});
    let (provider, scope, task) = fixture(vec![
        rpc(
            "get_metadata",
            json!({"path":"id:folder"}),
            folder("Projects", "/projects"),
        ),
        start(),
        append(bytes, 0, 200, Value::Null),
        rpc("get_metadata", json!({"path":"id:folder"}), shared_parent),
    ])
    .await;
    let cancel = CancellationToken::new();
    let request = request(
        scope,
        UploadIntent::Create {
            parent: "id:folder".into(),
            name: "file.txt".into(),
        },
        bytes,
    );
    let initial = begin(&provider, &request).await;
    let UploadStep::Commit(commit) = provider
        .upload_part(&request, &initial.checkpoint, 0, bytes.to_vec(), &cancel)
        .await
        .unwrap()
    else {
        panic!("expected a commit checkpoint");
    };
    assert!(matches!(
        provider.commit_upload(&request, &commit, &cancel).await,
        Err(UploadError::Conflict)
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn lost_create_receipt_never_adopts_an_identical_file_by_name() {
    let bytes = b"zero";
    let intent = UploadIntent::Create {
        parent: crate::ROOT_ID.into(),
        name: "file.txt".into(),
    };
    let mut unrelated = file("file.txt", "/file.txt");
    unrelated["content_hash"] = json!(hex::encode(Sha256::digest(Sha256::digest(bytes))));
    let (provider, scope, task) = fixture(vec![
        start(),
        append(bytes, 0, 200, Value::Null),
        rpc("get_metadata", json!({"path":"/file.txt"}), unrelated),
    ])
    .await;
    let cancel = CancellationToken::new();
    let request = request(scope, intent, bytes);
    let initial = begin(&provider, &request).await;
    let UploadStep::Commit(commit) = provider
        .upload_part(&request, &initial.checkpoint, 0, bytes.to_vec(), &cancel)
        .await
        .unwrap()
    else {
        panic!("expected a commit checkpoint");
    };
    assert!(matches!(
        provider
            .reconcile_upload(&request, Some(&commit), &cancel)
            .await
            .unwrap(),
        Reconciliation::Conflict,
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn expired_commit_session_cannot_recreate_a_possibly_deleted_file() {
    let bytes = b"data";
    let intent = UploadIntent::Create {
        parent: crate::ROOT_ID.into(),
        name: "file.txt".into(),
    };
    let missing = || {
        crate::tests::rpc_status(
            "get_metadata",
            json!({"path":"/file.txt"}),
            409,
            json!({"error":{".tag":"path", "path":{".tag":"not_found"}}}),
        )
    };
    let (provider, scope, task) = fixture(vec![
        start(),
        append(bytes, 0, 200, Value::Null),
        missing(),
        append(&[], 4, 409, json!({"error":{".tag":"not_found"}})),
        missing(),
    ])
    .await;
    let cancel = CancellationToken::new();
    let request = request(scope, intent, bytes);
    let initial = begin(&provider, &request).await;
    let UploadStep::Commit(commit) = provider
        .upload_part(&request, &initial.checkpoint, 0, bytes.to_vec(), &cancel)
        .await
        .unwrap()
    else {
        panic!("expected a commit checkpoint");
    };
    assert!(matches!(
        provider.inspect_upload(&request, &commit, &cancel).await,
        Err(UploadError::SessionGone),
    ));
    assert!(matches!(
        provider
            .reconcile_upload(&request, Some(&commit), &cancel)
            .await
            .unwrap(),
        Reconciliation::Conflict,
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn lost_second_append_resumes_only_at_the_exact_next_offset() {
    let first = vec![1; PART as usize];
    let last = b"tail";
    let offset = u64::from(PART);
    let next = offset + last.len() as u64;
    let mismatch = |n| json!({"error":{".tag":"incorrect_offset","correct_offset":n}});
    let (provider, scope, task) = fixture(vec![
        start(),
        append(&first, 0, 200, Value::Null),
        append(last, offset, 503, Value::Null),
        append(&[], offset, 409, mismatch(next - 1)),
        append(&[], offset, 409, mismatch(next)),
        append(last, offset, 409, mismatch(next + 1)),
        append(last, offset, 409, mismatch(next)),
    ])
    .await;
    let request = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "file".into(),
        },
        &[first.as_slice(), last].concat(),
    );
    let cancel = CancellationToken::new();
    let initial = begin(&provider, &request).await;
    let mut expected = Sha256::new();
    expected.update(Sha256::digest(&first));
    expected.update(Sha256::digest(last));
    let second = progress(
        provider
            .upload_part(&request, &initial.checkpoint, 0, first, &cancel)
            .await
            .unwrap(),
    );
    assert_eq!(second.offset, offset);
    assert!(matches!(
        provider
            .upload_part(&request, &second.checkpoint, offset, last.to_vec(), &cancel)
            .await,
        Err(UploadError::UnexpectedStatus(503))
    ));
    assert!(matches!(
        provider
            .inspect_upload(&request, &second.checkpoint, &cancel)
            .await,
        Err(UploadError::Uncertain)
    ));
    let resumed = progress(
        provider
            .inspect_upload(&request, &second.checkpoint, &cancel)
            .await
            .unwrap(),
    );
    assert_eq!(resumed.offset, offset);
    assert!(matches!(
        provider
            .upload_part(
                &request,
                &resumed.checkpoint,
                offset,
                last.to_vec(),
                &cancel
            )
            .await,
        Err(UploadError::Uncertain)
    ));
    let UploadStep::Commit(saved) = provider
        .upload_part(
            &request,
            &resumed.checkpoint,
            offset,
            last.to_vec(),
            &cancel,
        )
        .await
        .unwrap()
    else {
        panic!("lost append must reach commit");
    };
    let saved = Checkpoint::load(&request, &saved).unwrap();
    assert_eq!(saved.offset, next);
    assert_eq!(saved.hasher().unwrap().finalize(), expected.finalize());
    task.await.unwrap();
}
