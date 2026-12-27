use super::*;

fn observation(version: &str) -> Exchange {
    Exchange::json(
        "GET",
        "/drive/v3/files/generated-id",
        200,
        named_file("generated-id", "report.txt", version, 6),
    )
}

fn readback(bytes: &[u8]) -> Vec<Exchange> {
    let mut content = Exchange::json("GET", "/drive/v3/files/generated-id", 206, json!({}));
    content.query = vec![("alt", "media")];
    content.headers = vec!["range: bytes=0-5".into()];
    content.response_headers = "Content-Range: bytes 0-5/6\r\n".into();
    content.response_body = bytes.to_vec();
    vec![observation("7"), content, observation("7")]
}

#[tokio::test]
async fn settlement_cannot_adopt_foreign_same_size_content() {
    let (mut provider, server) = fixture(|_| {
        let mut steps = vec![completed_session(), observation("7")];
        steps.extend(readback(b"edited"));
        steps
    })
    .await;
    provider.settle_write_receipts = true;
    let request = request(b"abcdef");
    let session = session_for(&provider, &request);
    let result = provider
        .inspect_upload(&request, &session, &CancellationToken::new())
        .await;
    assert!(
        matches!(result, Err(UploadError::Conflict)),
        "foreign revision was accepted as the upload receipt"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn settlement_reproves_each_new_revision_after_readback() {
    let request = request(b"abcdef");
    for changed_again in [true, false] {
        let (mut provider, server) = fixture(|_| {
            let mut steps = vec![completed_session(), observation("7")];
            steps.extend(readback(b"abcdef"));
            if changed_again {
                let mut other = named_file("generated-id", "report.txt", "8", 6);
                other["sha256Checksum"] = json!(hex::encode(Sha256::digest(b"edited")));
                steps.push(Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    other,
                ));
            } else {
                steps.push(observation("7"));
            }
            steps
        })
        .await;
        provider.settle_write_receipts = true;
        let result = provider
            .inspect_upload(
                &request,
                &session_for(&provider, &request),
                &CancellationToken::new(),
            )
            .await;
        if changed_again {
            assert!(
                matches!(result, Err(UploadError::Conflict)),
                "proof for revision 7 was reused for revision 8"
            );
        } else {
            assert!(
                matches!(result, Ok(UploadStep::Complete(node)) if node.etag.as_deref() == Some("google-version:7"))
            );
        }
        server.await.unwrap();
    }
}

fn session_reply(status: u16, body: Value) -> Exchange {
    let mut reply = Exchange::json("PUT", "/upload/drive/v3/files", status, body);
    reply.authorized = false;
    reply
}

#[tokio::test]
async fn expired_create_session_verifies_existing_bytes_by_generated_id() {
    let request = request(b"abcdef");
    for bytes in [b"edited", b"abcdef"] {
        let (provider, server) = fixture(|_| {
            let mut steps = vec![session_reply(410, json!({})), observation("7")];
            steps.extend(readback(bytes));
            steps
        })
        .await;
        let cancel = CancellationToken::new();
        let session = session_for(&provider, &request);
        let UploadStep::Prepared(saved) = provider
            .inspect_upload(&request, &session, &cancel)
            .await
            .unwrap()
        else {
            panic!("lost prepared identity")
        };
        assert_eq!(
            provider.load_upload(&request, &saved).unwrap().id(),
            "generated-id"
        );
        let result = provider.inspect_upload(&request, &saved, &cancel).await;
        if bytes == b"edited" {
            assert!(
                matches!(result, Err(UploadError::Conflict)),
                "prepared create acknowledged unrelated bytes"
            );
        } else {
            assert!(matches!(result, Ok(UploadStep::Complete(node)) if node.id == "generated-id"));
        }
        server.await.unwrap();
    }
}

#[tokio::test]
async fn missing_create_checkpoint_does_not_authorize_another_generated_id() {
    let (provider, server) = fixture(|_| vec![]).await;
    assert!(matches!(
        provider
            .reconcile_upload(&request(b"abcdef"), None, &CancellationToken::new())
            .await,
        Err(UploadError::Uncertain)
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn expired_range_requires_verification_before_reusing_the_generated_id() {
    let mut request = request(b"abcdef");
    request.size = u64::from(PART_SIZE) + 1;
    for status in [404, 410] {
        let (provider, server) = fixture(|_| {
            let mut put = session_reply(status, json!({}));
            put.body = Some(ExpectedBody::Bytes(vec![0; PART_SIZE as usize]));
            vec![put, session_reply(status, json!({}))]
        })
        .await;
        let cancel = CancellationToken::new();
        let session = session_for(&provider, &request);
        let result = provider
            .upload_part(&request, &session, 0, vec![0; PART_SIZE as usize], &cancel)
            .await;
        assert!(
            matches!(result, Err(UploadError::Uncertain)),
            "range expiration bypassed verification"
        );
        let UploadStep::Prepared(saved) = provider
            .inspect_upload(&request, &session, &cancel)
            .await
            .unwrap()
        else {
            panic!("lost generated ID")
        };
        assert_eq!(
            provider.load_upload(&request, &saved).unwrap().id(),
            "generated-id"
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn session_forbidden_distinguishes_rate_limits_and_storage_quota() {
    let request = request(b"abcdef");
    for reason in [
        "rateLimitExceeded",
        "userRateLimitExceeded",
        "storageQuotaExceeded",
    ] {
        let (provider, server) = fixture(|_| {
            vec![session_reply(
                403,
                json!({"error":{"errors":[{"reason":reason}]}}),
            )]
        })
        .await;
        let result = provider
            .inspect_upload(
                &request,
                &session_for(&provider, &request),
                &CancellationToken::new(),
            )
            .await;
        if reason == "storageQuotaExceeded" {
            assert!(matches!(result, Err(UploadError::Quota)));
        } else {
            assert!(
                matches!(
                    result,
                    Err(UploadError::Provider(ProviderError::Throttled(_)))
                ),
                "session rate limit was treated as expiration"
            );
            assert!(provider.cooldown.lock().await.is_some());
        }
        server.await.unwrap();
    }
}

fn moved_parent() -> Exchange {
    let mut folder = named_folder_at("destination-id", "foreign", "Folder", "3");
    folder["driveId"] = json!("foreign");
    Exchange::json("GET", "/drive/v3/files/destination-id", 200, folder)
}

#[tokio::test]
async fn prepared_create_refuses_a_moved_or_invalid_parent_before_dispatch() {
    for bytes in [b"".as_slice(), b"abcdef"] {
        for invalid in ["moved", "trashed", "file", "missing"] {
            let (mut provider, server) = fixture(|_| {
                let mut folder = named_folder_at("destination-id", "root-id", "Folder", "3");
                folder["driveId"] = json!("root-id");
                match invalid {
                    "moved" => folder["driveId"] = json!("other"),
                    "trashed" => folder["trashed"] = json!(true),
                    "file" => folder["mimeType"] = json!("text/plain"),
                    _ => {}
                }
                let mut parent = Exchange::json(
                    "GET",
                    "/drive/v3/files/destination-id",
                    if invalid == "missing" { 404 } else { 200 },
                    folder,
                );
                parent.query = vec![("supportsAllDrives", "true")];
                vec![
                    Exchange::json("GET", "/drive/v3/files/generated-id", 404, json!({})),
                    parent,
                ]
            })
            .await;
            provider.shared_drive = true;
            let mut request = request(bytes);
            request.intent = UploadIntent::Create {
                parent: "destination-id".into(),
                name: "report.txt".into(),
            };
            let saved = provider
                .prepared_checkpoint(&request, "generated-id".into())
                .unwrap();
            let result = provider
                .inspect_upload(&request, &saved, &CancellationToken::new())
                .await;
            assert!(
                matches!(
                    result,
                    Err(UploadError::Conflict
                        | UploadError::Provider(
                            ProviderError::Permission | ProviderError::NotFound
                        ))
                ),
                "invalid parent did not stop prepared create"
            );
            server.await.unwrap();
        }
    }
}

#[tokio::test]
async fn final_create_range_rechecks_the_parent_after_session_start() {
    let (provider, server) = fixture(|_| vec![moved_parent()]).await;
    let mut request = request(b"abcdef");
    request.intent = UploadIntent::Create {
        parent: "destination-id".into(),
        name: "report.txt".into(),
    };
    let result = provider
        .upload_part(
            &request,
            &session_for(&provider, &request),
            0,
            b"abcdef".to_vec(),
            &CancellationToken::new(),
        )
        .await;
    assert!(matches!(
        result,
        Err(UploadError::Provider(ProviderError::Permission))
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn empty_sibling_scan_cannot_authorize_mkdir_or_relocation_in_another_drive() {
    for mkdir in [true, false] {
        let (provider, server) = fixture(|_| {
            let mut steps = Vec::new();
            if !mkdir {
                steps.push(Exchange::json(
                    "GET",
                    "/drive/v2/files/generated-id",
                    200,
                    v2_content_file("report.txt", "9", "\"v2-9\"", 6),
                ));
                steps.push(observation("9"));
            }
            steps.push(Exchange::json(
                "GET",
                "/drive/v3/files",
                200,
                json!({"files":[]}),
            ));
            steps.push(moved_parent());
            steps
        })
        .await;
        let cancel = CancellationToken::new();
        let result = if mkdir {
            let request = MutationRequest {
                scope: scope(),
                intent: MutationIntent::CreateFolder {
                    parent: "destination-id".into(),
                    name: "Folder".into(),
                },
            };
            provider
                .mutate_prepared(&request, Some("generated-id"), &cancel)
                .await
        } else {
            provider
                .mutate(
                    &mutation_request("destination-id", "moved.txt", "google-version:9"),
                    &cancel,
                )
                .await
        };
        assert!(matches!(
            result,
            Err(MutationError::Provider(ProviderError::Permission))
        ));
        server.await.unwrap();
    }
}

#[tokio::test]
async fn failed_id_generation_is_known_to_precede_create_dispatch() {
    use cirrove_core::upload::CreateDispatch;
    let (provider, server) = fixture(|_| {
        vec![Exchange::json(
            "GET",
            "/drive/v3/files/generateIds",
            503,
            json!({}),
        )]
    })
    .await;
    let mut dispatch = CreateDispatch::Unknown;
    let result = provider
        .begin_upload_tracking_create(
            "operation",
            &request(b"abcdef"),
            &CancellationToken::new(),
            &mut dispatch,
        )
        .await;
    assert!(
        matches!(
            result,
            Err(UploadError::CreateNotSent(ProviderError::Throttled(_)))
        ),
        "an unsent create would be stuck verifying a nonexistent checkpoint"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn a_success_reply_with_foreign_checksum_is_a_conflict() {
    let (provider, server) = fixture(|_| {
        let mut reply = completed_session();
        let mut receipt = named_file("generated-id", "report.txt", "6", 6);
        receipt["sha256Checksum"] = json!(hex::encode(Sha256::digest(b"edited")));
        reply.response_body = serde_json::to_vec(&receipt).unwrap();
        vec![reply]
    })
    .await;
    let request = request(b"abcdef");
    let result = provider
        .inspect_upload(
            &request,
            &session_for(&provider, &request),
            &CancellationToken::new(),
        )
        .await;
    assert!(
        matches!(result, Err(UploadError::Conflict)),
        "mismatched checksum on the original receipt was ignored"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn an_ambiguous_create_followed_by_404_keeps_its_prepared_id() {
    let (provider, server) = fixture(|_| {
        vec![Exchange::json(
            "GET",
            "/drive/v3/files/generated-id",
            404,
            json!({}),
        )]
    })
    .await;
    let request = request(b"abcdef");
    let checkpoint = provider
        .prepared_checkpoint(&request, "generated-id".into())
        .unwrap();
    let result = provider
        .reconcile_upload(&request, Some(&checkpoint), &CancellationToken::new())
        .await;
    assert!(
        matches!(result, Err(UploadError::Uncertain)),
        "a transient missing file allowed a second generated ID"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn a_missing_replacement_checkpoint_still_has_an_exact_target() {
    let (provider, server) = fixture(|_| {
        let mut current = observation("7");
        current.response_headers = "ETag: \"metadata-7\"\r\n".into();
        let mut steps = vec![current];
        steps.extend(readback(b"abcdef"));
        steps
    })
    .await;
    let mut request = request(b"abcdef");
    request.intent = UploadIntent::Replace {
        item: "generated-id".into(),
        expected_etag: "\"metadata-6\"".into(),
    };
    let result = provider
        .reconcile_upload(&request, None, &CancellationToken::new())
        .await;
    assert!(
        matches!(result, Ok(Reconciliation::Committed(node)) if node.id == "generated-id"),
        "replacement was assumed uncommitted without reading its target"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn settlement_rejects_a_foreign_length_and_accepts_a_verified_new_head() {
    let request = request(b"abcdef");
    for size in [9, 6] {
        let (mut provider, server) = fixture(|_| {
            let mut observed = named_file("generated-id", "report.txt", "8", size);
            let mut steps = vec![completed_session()];
            if size == 6 {
                observed["sha256Checksum"] = json!(request.sha256);
                steps.push(Exchange::json(
                    "GET",
                    "/drive/v3/files/generated-id",
                    200,
                    observed.clone(),
                ));
            }
            steps.push(Exchange::json(
                "GET",
                "/drive/v3/files/generated-id",
                200,
                observed,
            ));
            steps
        })
        .await;
        provider.settle_write_receipts = true;
        let result = provider
            .inspect_upload(
                &request,
                &session_for(&provider, &request),
                &CancellationToken::new(),
            )
            .await;
        if size == 9 {
            assert!(
                matches!(result, Err(UploadError::Conflict)),
                "a changed byte count did not signal a content conflict"
            );
        } else {
            assert!(
                matches!(result, Ok(UploadStep::Complete(node)) if node.etag.as_deref() == Some("google-version:8"))
            );
        }
        server.await.unwrap();
    }
}

#[tokio::test]
async fn replacement_settlement_checks_the_raw_name_and_proven_revision() {
    let (mut provider, server) = fixture(|_| {
        let mut reply = completed_session();
        reply.response_headers = "ETag: \"metadata-6\"\r\n".into();
        let mut steps = vec![reply, observation("7")];
        steps.extend(readback(b"edited"));
        steps
    })
    .await;
    provider.settle_write_receipts = true;
    let mut request = request(b"abcdef");
    request.intent = UploadIntent::Replace {
        item: "generated-id".into(),
        expected_etag: "\"metadata-5\"".into(),
    };
    let result = provider
        .inspect_upload(
            &request,
            &session_for(&provider, &request),
            &CancellationToken::new(),
        )
        .await;
    assert!(
        matches!(result, Err(UploadError::Conflict)),
        "the projected name prevented a conclusive replacement conflict"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn replacement_checkpoint_cannot_substitute_another_item() {
    let (provider, server) = fixture(|_| vec![]).await;
    let mut request = request(b"abcdef");
    request.intent = UploadIntent::Replace {
        item: "original-id".into(),
        expected_etag: "google-version:6".into(),
    };
    let saved = session_for(&provider, &request);
    assert!(
        matches!(
            provider.load_upload(&request, &saved),
            Err(UploadError::CheckpointInvalid)
        ),
        "replacement checkpoint lost its target binding"
    );
    server.await.unwrap();
}
