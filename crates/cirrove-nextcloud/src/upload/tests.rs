#![allow(clippy::unwrap_used)]

use super::*;
use crate::tests::{NEW, OLD, dav, exchange, fixture, multistatus, row};
use cirrove_core::{Scope, upload::UploadRepresentation};
use std::io::{Seek, Write};
use std::sync::atomic::{AtomicU64, Ordering};

const SEARCH: &str = "/cloud/remote.php/dav/";

fn payload(bytes: &[u8]) -> File {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "cirrove-nextcloud-upload-{}-{}",
        std::process::id(),
        NONCE.fetch_add(1, Ordering::Relaxed),
    ));
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    // Rights to the open file are sufficient. No fixture path outlives a test.
    std::fs::remove_file(path).unwrap();
    file.write_all(bytes).unwrap();
    file.rewind().unwrap();
    file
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

async fn prepared(provider: &NextcloudProvider, request: &UploadRequest) -> SecretString {
    let UploadStep::Stream(checkpoint) = provider
        .begin_upload(request, &CancellationToken::new())
        .await
        .unwrap()
    else {
        panic!("expected a streamed upload checkpoint");
    };
    checkpoint
}

#[tokio::test]
async fn create_checks_absence_at_put_and_verifies_the_receipt() {
    let body = b"data";
    let created = row(NEW, "76", "", "created", 4).replace(
        "<oc:fileid>76</oc:fileid>",
        "<oc:fileid>76</oc:fileid><oc:id>00000076test</oc:id>",
    );
    let (provider, scope, task) = fixture(vec![
        exchange("PUT", NEW, 201, concat!(
            "ETag: \"created\"\r\nOC-FileId: 00000076test\r\n",
            "X-Hash-SHA256: 3a6eb0790f39ac87c94f3856b2dd2c5d110e6811602261a9a923d3bb23adc8b7\r\n",
        ), "").expect_request(&[("if-none-match", "*"), ("x-hash","sha256"), ("content-length", "4")], Some("data")),
        dav("PROPFIND", NEW, Some("0"), multistatus(&[created])),
    ]).await;
    let request = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "New Report.txt".into(),
        },
        body,
    );
    let checkpoint = prepared(&provider, &request).await;
    let UploadStep::Complete(receipt) = provider
        .upload_stream(
            &request,
            &checkpoint,
            payload(body),
            &CancellationToken::new(),
        )
        .await
        .unwrap()
    else {
        panic!("expected a verified remote receipt");
    };
    assert_eq!(receipt.name, "New Report.txt");
    assert_eq!(receipt.parent_id.as_deref(), Some(ROOT_ID));
    assert_eq!(receipt.id, "76");
    assert_eq!(receipt.etag.as_deref(), Some("\"created\""));
    task.await.unwrap();
}

#[tokio::test]
async fn replacement_must_keep_the_exact_observed_http_precondition() {
    let original = || row(OLD, "75", "", "rev1", 4);
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", SEARCH, None, multistatus(&[original()])),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[original()])),
        exchange("PUT", OLD, 412, "", "").expect_request(
            &[("if-match", "\"rev1\""), ("x-hash", "sha256")],
            Some("edit"),
        ),
    ])
    .await;
    let request = request(
        scope,
        UploadIntent::Replace {
            item: "75".into(),
            expected_etag: "\"rev1\"".into(),
        },
        b"edit",
    );
    let checkpoint = prepared(&provider, &request).await;
    assert!(matches!(
        provider
            .upload_stream(
                &request,
                &checkpoint,
                payload(b"edit"),
                &CancellationToken::new()
            )
            .await,
        Err(UploadError::Conflict),
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn lost_replacement_response_requires_the_exact_id_revision_and_payload() {
    let original = || row(OLD, "75", "", "rev1", 4);
    let uploaded = || row(OLD, "75", "", "rev2", 4);
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", SEARCH, None, multistatus(&[original()])),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[original()])),
        exchange("PUT", OLD, 500, "", "").expect_request(&[("if-match", "\"rev1\"")], Some("edit")),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[uploaded()])),
        exchange("GET", OLD, 200, "ETag: \"rev2\"\r\n", "edit")
            .expect_request(&[("if-match", "\"rev2\"")], None),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[uploaded()])),
    ])
    .await;
    let request = request(
        scope,
        UploadIntent::Replace {
            item: "75".into(),
            expected_etag: "\"rev1\"".into(),
        },
        b"edit",
    );
    let checkpoint = prepared(&provider, &request).await;
    let cancel = CancellationToken::new();
    assert!(matches!(
        provider
            .upload_stream(&request, &checkpoint, payload(b"edit"), &cancel)
            .await,
        Err(UploadError::UnexpectedStatus(500)),
    ));
    let UploadStep::Complete(receipt) = provider
        .inspect_upload(&request, &checkpoint, &cancel)
        .await
        .unwrap()
    else {
        panic!("expected a verified replacement");
    };
    assert_eq!(receipt.id, "75");
    assert_eq!(receipt.etag.as_deref(), Some("\"rev2\""));
    task.await.unwrap();
}

#[tokio::test]
async fn uncertain_create_never_retries_or_adopts_a_file_by_name() {
    let (provider, scope, task) = fixture(vec![]).await;
    let request = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "New Report.txt".into(),
        },
        b"edit",
    );
    let checkpoint = prepared(&provider, &request).await;
    assert!(matches!(
        provider
            .inspect_upload(&request, &checkpoint, &CancellationToken::new())
            .await,
        Err(UploadError::Conflict),
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn unsafe_condition_list_etag_is_refused_before_sending_a_request() {
    let (provider, scope, task) = fixture(vec![]).await;
    let request = request(
        scope,
        UploadIntent::Replace {
            item: "75".into(),
            expected_etag: "\"prefix,suffix\"".into(),
        },
        b"edit",
    );
    assert!(matches!(
        provider
            .begin_upload(&request, &CancellationToken::new())
            .await,
        Err(UploadError::Invalid),
    ));
    task.await.unwrap();
}
