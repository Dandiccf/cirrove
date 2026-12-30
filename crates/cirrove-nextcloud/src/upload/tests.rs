#![allow(clippy::unwrap_used)]

use super::*;
use crate::tests::{HOME, NEW, OLD, dav, exchange, fixture, multistatus, root, row};
use cirrove_core::{Scope, upload::UploadRepresentation};
use std::io::{Seek, Write};
use std::sync::atomic::{AtomicU64, Ordering};

const SEARCH: &str = "/cloud/remote.php/dav/";
const FOLDER: &str = "/cloud/remote.php/dav/files/canonical/Folder/";

fn parent(id: &str) -> String {
    multistatus(&[row(FOLDER, id, "<d:collection/>", "folder", 0)])
}

async fn nested_stream(
    provider: &NextcloudProvider,
    scope: Scope,
) -> (UploadRequest, SecretString) {
    let request = request(
        scope,
        UploadIntent::Create {
            parent: "75".into(),
            name: "File".into(),
        },
        b"data",
    );
    let cancel = CancellationToken::new();
    let UploadStep::Prepared(unarmed) = provider.begin_upload(&request, &cancel).await.unwrap()
    else {
        panic!("unresolved parent at checkpoint");
    };
    let UploadStep::Stream(checkpoint) = provider
        .inspect_upload(&request, &unarmed, &cancel)
        .await
        .unwrap()
    else {
        panic!("resolved parent must arm PUT");
    };
    (request, checkpoint)
}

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
        dav("PROPFIND", HOME, Some("0"),multistatus(&[root()])),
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

#[tokio::test]
async fn a_failed_parent_lookup_never_arms_a_put_checkpoint() {
    for status in [503, 429] {
        let (provider, scope, task) =
            fixture(vec![exchange("SEARCH", SEARCH, status, "", "")]).await;
        let request = request(
            scope,
            UploadIntent::Create {
                parent: "75".into(),
                name: "File".into(),
            },
            b"data",
        );
        let cancel = CancellationToken::new();
        let UploadStep::Prepared(unarmed) = provider.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("lookup failure armed a PUT checkpoint");
        };
        let outcome = provider.inspect_upload(&request, &unarmed, &cancel).await;
        assert!(matches!(
            (status, outcome),
            (503, Err(UploadError::Provider(ProviderError::Unavailable)))
                | (429, Err(UploadError::Provider(ProviderError::Throttled(_))))
        ));
        assert!(matches!(
            provider
                .reconcile_upload(&request, Some(&unarmed), &cancel)
                .await,
            Ok(Reconciliation::Uncommitted)
        ));
        assert!(matches!(
            provider
                .upload_stream(&request, &unarmed, payload(b"data"), &cancel)
                .await,
            Err(UploadError::CheckpointInvalid)
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn nested_create_revalidates_evicted_parent_before_and_after_put() {
    const FILE: &str = "/cloud/remote.php/dav/files/canonical/Folder/File";
    let created = row(FILE, "76", "", "created", 4)
        .replace("<d:prop>", "<d:prop><oc:id>00000076test</oc:id>");
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", SEARCH, None, parent("75")),
        dav("PROPFIND", FOLDER, Some("0"), parent("75")),
        dav("PROPFIND", FOLDER, Some("0"), parent("75")),
        exchange("PUT", FILE, 201, concat!(
            "ETag: \"created\"\r\nOC-FileId: 00000076test\r\n",
            "X-Hash-SHA256: 3a6eb0790f39ac87c94f3856b2dd2c5d110e6811602261a9a923d3bb23adc8b7\r\n"
        ), "").expect_request(&[("if-none-match", "*")], Some("data")),
        dav("PROPFIND", FILE, Some("0"), multistatus(&[created])),
        dav("PROPFIND", FOLDER, Some("0"), parent("75")),
    ])
    .await;
    let (request, checkpoint) = nested_stream(&provider, scope).await;
    let cancel = CancellationToken::new();
    assert!(matches!(
        provider
            .inspect_upload(&request, &checkpoint, &cancel)
            .await,
        Err(UploadError::Conflict)
    ));
    // A v1 nested create without a stored parent path may already have sent PUT.
    let old = SecretString::from(serde_json::json!({"version":1,"request":request}).to_string());
    assert!(matches!(
        provider.inspect_upload(&request, &old, &cancel).await,
        Err(UploadError::Conflict)
    ));
    provider.paths.lock().await.clear();
    let receipt = provider
        .upload_stream(
            &request,
            &checkpoint,
            payload(b"data"),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        matches!(receipt, UploadStep::Complete(node) if node.parent_id.as_deref() == Some("75"))
    );
    assert!(provider.paths.lock().await.contains_key("75"));
    task.await.unwrap();
}

#[tokio::test]
async fn nested_create_refuses_a_recycled_parent_without_put() {
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", SEARCH, None, parent("75")),
        dav("PROPFIND", FOLDER, Some("0"), parent("75")),
        dav("PROPFIND", FOLDER, Some("0"), parent("99")),
    ])
    .await;
    let (request, checkpoint) = nested_stream(&provider, scope).await;
    let error = provider
        .upload_stream(
            &request,
            &checkpoint,
            payload(b"data"),
            &CancellationToken::new(),
        )
        .await
        .err()
        .unwrap();
    assert!(
        matches!(error, UploadError::Conflict),
        "recycled parent returned {error:?}"
    );
    task.await.unwrap();
}

#[tokio::test]
async fn nested_create_reports_transient_parent_revalidation_as_unsent() {
    let mut unavailable = dav("PROPFIND", FOLDER, Some("0"), String::new());
    unavailable.status = 503;
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", SEARCH, None, parent("75")),
        dav("PROPFIND", FOLDER, Some("0"), parent("75")),
        unavailable,
    ])
    .await;
    let (request, checkpoint) = nested_stream(&provider, scope).await;
    let error = provider
        .upload_stream(
            &request,
            &checkpoint,
            payload(b"data"),
            &CancellationToken::new(),
        )
        .await
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            UploadError::CreateNotSent(ProviderError::Unavailable)
        ),
        "parent revalidation returned {error:?}"
    );
    task.await.unwrap();
}

#[tokio::test]
async fn create_stream_distinguishes_unsent_failures_from_a_lost_put() {
    struct Unavailable;
    #[async_trait]
    impl cirrove_core::TokenSource for Unavailable {
        async fn access_token(&self) -> std::result::Result<SecretString, ProviderError> {
            Err(ProviderError::Unavailable)
        }
    }

    let (mut provider, scope, task) = fixture(vec![
        dav("PROPFIND", HOME, Some("0"), multistatus(&[root()])),
        exchange("PUT", NEW, 503, "", ""),
    ])
    .await;
    let request = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "New Report.txt".into(),
        },
        b"data",
    );
    let checkpoint = prepared(&provider, &request).await;
    let cancel = CancellationToken::new();
    let stopped = CancellationToken::new();
    let permits = [
        provider
            .budget
            .acquire(Priority::Upload, &cancel)
            .await
            .unwrap(),
        provider
            .budget
            .acquire(Priority::Upload, &cancel)
            .await
            .unwrap(),
    ];
    let (cancelled, ()) = tokio::join!(
        biased;
        provider.upload_stream(&request, &checkpoint, payload(b"data"), &stopped),
        async { stopped.cancel() },
    );
    drop(permits);
    *provider.cooldown.lock().await = Some(tokio::time::Instant::now() + Duration::from_secs(30));
    let cooldown = provider
        .upload_stream(&request, &checkpoint, payload(b"data"), &cancel)
        .await
        .err();
    *provider.cooldown.lock().await = None;
    let tokens = std::mem::replace(&mut provider.tokens, std::sync::Arc::new(Unavailable));
    let token = provider
        .upload_stream(&request, &checkpoint, payload(b"data"), &cancel)
        .await
        .err();
    provider.tokens = tokens;
    let sent = provider
        .upload_stream(&request, &checkpoint, payload(b"data"), &cancel)
        .await
        .err();
    task.await.unwrap();
    assert!(
        matches!(
            cancelled,
            Err(UploadError::CreateNotSent(ProviderError::Cancelled))
        ) && matches!(
            cooldown,
            Some(UploadError::CreateNotSent(ProviderError::Throttled(_)))
        ) && matches!(
            token,
            Some(UploadError::CreateNotSent(ProviderError::Unavailable))
        ) && matches!(sent, Some(UploadError::Uncertain)),
        "expected unsent cancellation, cooldown and token failure, then uncertain PUT"
    );
}

#[tokio::test]
async fn put_create_requires_both_matching_dav_ids_even_with_matching_hash_and_etag() {
    for (has_header, property) in [
        (false, "<oc:id>00000076test</oc:id>"),
        (true, ""),
        (true, "<oc:id>00000077test</oc:id>"),
        (false, ""),
    ] {
        let created =
            row(NEW, "76", "", "created", 4).replace("<d:prop>", &format!("<d:prop>{property}"));
        let headers = if !has_header {
            "ETag: \"created\"\r\nX-Hash-SHA256: 3a6eb0790f39ac87c94f3856b2dd2c5d110e6811602261a9a923d3bb23adc8b7\r\n"
        } else {
            "ETag: \"created\"\r\nOC-FileId: 00000076test\r\nX-Hash-SHA256: 3a6eb0790f39ac87c94f3856b2dd2c5d110e6811602261a9a923d3bb23adc8b7\r\n"
        };
        let (provider, scope, task) = fixture(vec![
            dav("PROPFIND", HOME, Some("0"), multistatus(&[root()])),
            exchange("PUT", NEW, 201, headers, ""),
            dav("PROPFIND", NEW, Some("0"), multistatus(&[created])),
        ])
        .await;
        let request = request(
            scope,
            UploadIntent::Create {
                parent: ROOT_ID.into(),
                name: "New Report.txt".into(),
            },
            b"data",
        );
        let checkpoint = prepared(&provider, &request).await;
        let result = provider
            .upload_stream(
                &request,
                &checkpoint,
                payload(b"data"),
                &CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(result, Err(UploadError::Uncertain)),
            "accepted uncorroborated PUT identity"
        );
        task.await.unwrap();
    }
}

#[tokio::test]
async fn upload_stream_tracking_create_leaves_checking_when_outer_future_dropped_before_put() {
    use cirrove_core::upload::CreateDispatch;
    let (provider, scope, task) = fixture(vec![]).await;
    let request = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "New Report.txt".into(),
        },
        b"data",
    );
    let checkpoint = prepared(&provider, &request).await;
    let cancel = CancellationToken::new();
    let permits = [
        provider
            .budget
            .acquire(Priority::Upload, &cancel)
            .await
            .unwrap(),
        provider
            .budget
            .acquire(Priority::Upload, &cancel)
            .await
            .unwrap(),
    ];
    let outer_cancel = CancellationToken::new();
    let killer = outer_cancel.clone();
    tokio::spawn(async move {
        tokio::task::yield_now().await;
        killer.cancel();
    });
    let mut dispatch = CreateDispatch::Unknown;
    let outcome = tokio::select! {
        biased;
        _ = outer_cancel.cancelled() => Err(UploadError::Uncertain),
        result = provider.upload_stream_tracking_create(
            "op",
            &request,
            &checkpoint,
            payload(b"data"),
            &cancel,
            &mut dispatch,
        ) => result,
    };
    drop(permits);
    task.await.unwrap();
    assert!(matches!(outcome, Err(UploadError::Uncertain)));
    assert!(
        dispatch == CreateDispatch::Checking,
        "dropped pre-PUT stream future lost CreateDispatch::Checking provenance"
    );
}

#[tokio::test]
async fn resolve_parent_inspection_marks_checking_while_nested_stream_inspection_stays_unknown() {
    use cirrove_core::upload::CreateDispatch;
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", SEARCH, None, parent("75")),
        dav("PROPFIND", FOLDER, Some("0"), parent("75")),
    ])
    .await;
    let request = request(
        scope,
        UploadIntent::Create {
            parent: "75".into(),
            name: "File".into(),
        },
        b"data",
    );
    let cancel = CancellationToken::new();
    let UploadStep::Prepared(resolve_parent) =
        provider.begin_upload(&request, &cancel).await.unwrap()
    else {
        panic!("expected ResolveParent Prepared checkpoint");
    };
    let mut dispatch = CreateDispatch::Unknown;
    let UploadStep::Stream(nested_stream) = provider
        .inspect_upload_tracking_create("op", &request, &resolve_parent, &cancel, &mut dispatch)
        .await
        .unwrap()
    else {
        panic!("expected NestedStream checkpoint");
    };
    assert!(
        dispatch == CreateDispatch::Checking,
        "non-mutating ResolveParent -> NestedStream transition did not set CreateDispatch::Checking"
    );

    let mut second_dispatch = CreateDispatch::Checking;
    let second = provider
        .inspect_upload_tracking_create(
            "op",
            &request,
            &nested_stream,
            &cancel,
            &mut second_dispatch,
        )
        .await;
    assert!(matches!(second, Err(UploadError::Conflict)));
    assert!(
        second_dispatch == CreateDispatch::Unknown,
        "already-armed NestedStream inspection must clear CreateDispatch::Unknown"
    );
    task.await.unwrap();
}

#[tokio::test]
async fn chunk_threshold_and_legacy_stream_recovery_are_distinct() {
    let (provider, scope, task) = fixture(vec![]).await;
    let mut req = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "large".into(),
        },
        b"",
    );
    let cancel = CancellationToken::new();
    for size in [0, 10 * 1024 * 1024] {
        req.size = size;
        prepared(&provider, &req).await;
    }
    req.size += 1;
    let step = provider.begin_upload(&req, &cancel).await.unwrap();
    assert!(
        matches!(step, UploadStep::Allocate(_)),
        "large upload returned {step:?}"
    );
    for version in [1, 2] {
        let old = SecretString::from(
            serde_json::json!({"version":version,"request":req,"phase":"Stream"}).to_string(),
        );
        assert!(matches!(
            provider.inspect_upload(&req, &old, &cancel).await,
            Err(UploadError::Conflict)
        ));
    }
    req.size = 10 * 1024 * 1024 * 10000u64 + 1;
    assert!(matches!(
        provider.begin_upload(&req, &cancel).await,
        Err(UploadError::Unsupported(_))
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn chunk_preflight_tracks_unsent_create_and_refuses_stale_replace() {
    let (provider, scope, task) = fixture(vec![
        exchange("SEARCH", SEARCH, 503, "", ""),
        dav(
            "SEARCH",
            SEARCH,
            None,
            multistatus(&[row(OLD, "75", "", "changed", 4)]),
        ),
        dav(
            "PROPFIND",
            OLD,
            Some("0"),
            multistatus(&[row(OLD, "75", "", "changed", 4)]),
        ),
    ])
    .await;
    let provider = provider.with_test_chunk_size(3);
    let cancel = CancellationToken::new();
    let mut req = request(
        scope,
        UploadIntent::Create {
            parent: "75".into(),
            name: "new".into(),
        },
        b"data",
    );
    let mut dispatch = CreateDispatch::Unknown;
    let result = provider
        .begin_upload_tracking_create("op", &req, &cancel, &mut dispatch)
        .await;
    assert!(
        matches!(
            result,
            Err(UploadError::CreateNotSent(ProviderError::Unavailable))
        ),
        "preflight returned {result:?}"
    );
    assert!(dispatch == CreateDispatch::Checking);
    req.intent = UploadIntent::Replace {
        item: "75".into(),
        expected_etag: "\"rev1\"".into(),
    };
    let UploadStep::Stream(cp) = provider.begin_upload(&req, &cancel).await.unwrap() else {
        panic!("large Nextcloud replacement must select conditional PUT stream");
    };
    assert!(matches!(
        provider
            .upload_stream(&req, &cp, payload(b"data"), &cancel)
            .await,
        Err(UploadError::Conflict)
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn v3_rejects_altered_chunk_geometry_and_stream_downgrade() {
    let (provider, scope, task) = fixture(vec![]).await;
    let provider = provider.with_test_chunk_size(4);
    let req = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "big".into(),
        },
        b"123456789",
    );
    let cancel = CancellationToken::new();
    let UploadStep::Allocate(cp) = provider.begin_upload(&req, &cancel).await.unwrap() else {
        panic!("expected allocation")
    };
    let mut value: serde_json::Value = serde_json::from_str(cp.expose_secret()).unwrap();
    value["phase"]["Allocate"]["chunk_size"] = 3.into();
    let changed = SecretString::from(value.to_string());
    assert!(
        matches!(
            provider.inspect_upload(&req, &changed, &cancel).await,
            Err(UploadError::CheckpointInvalid)
        ),
        "changed chunk size was accepted"
    );
    value["phase"] = "Stream".into();
    let changed = SecretString::from(value.to_string());
    assert!(
        matches!(
            provider.inspect_upload(&req, &changed, &cancel).await,
            Err(UploadError::CheckpointInvalid)
        ),
        "large v3 stream was accepted"
    );
    task.await.unwrap();
}

#[tokio::test]
async fn create_and_replace_require_distinct_dav_permissions() {
    use crate::tests::file;
    let mask =
        |row: String| row.replace("<d:prop>", "<d:prop><oc:permissions>RSNK</oc:permissions>");
    for create in [false, true] {
        let (steps, intent) = if create {
            (
                vec![dav(
                    "PROPFIND",
                    HOME,
                    Some("0"),
                    multistatus(&[mask(root())]),
                )],
                UploadIntent::Create {
                    parent: ROOT_ID.into(),
                    name: "New Report.txt".into(),
                },
            )
        } else {
            (
                vec![
                    dav("SEARCH", SEARCH, None, multistatus(&[file(OLD, "75")])),
                    dav(
                        "PROPFIND",
                        OLD,
                        Some("0"),
                        multistatus(&[mask(file(OLD, "75"))]),
                    ),
                ],
                UploadIntent::Replace {
                    item: "75".into(),
                    expected_etag: "\"rev1\"".into(),
                },
            )
        };
        let (provider, scope, server) = fixture(steps).await;
        let req = request(scope, intent, b"data");
        let checkpoint = prepared(&provider, &req).await;
        let result = provider
            .upload_stream(
                &req,
                &checkpoint,
                payload(b"data"),
                &CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(
                result,
                Err(UploadError::Provider(ProviderError::Permission)
                    | UploadError::CreateNotSent(ProviderError::Permission))
            ),
            "upload did not fail with Permission"
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn chunk_allocation_rechecks_parent_permission_after_checkpoint() {
    let denied = root().replace("<d:prop>", "<d:prop><oc:permissions>RKM</oc:permissions>");
    let (provider, scope, server) = fixture(vec![dav(
        "PROPFIND",
        HOME,
        Some("0"),
        multistatus(&[denied]),
    )])
    .await;
    let provider = provider.with_test_chunk_size(3);
    let cancel = CancellationToken::new();
    let req = request(
        scope,
        UploadIntent::Create {
            parent: ROOT_ID.into(),
            name: "big".into(),
        },
        b"data",
    );
    let UploadStep::Allocate(cp) = provider.begin_upload(&req, &cancel).await.unwrap() else {
        panic!("expected allocation");
    };
    let result = provider
        .allocate_upload_for_operation("op", &req, &cp, &cancel)
        .await;
    assert!(
        matches!(
            result,
            Err(UploadError::Provider(ProviderError::Permission))
        ),
        "chunk allocation missed parent denial"
    );
    server.await.unwrap();
}
