//! A saved session can be rejected after the mount's initial validation.
#![allow(clippy::unwrap_used)]
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

async fn fixture(
    statuses: Vec<u16>,
) -> (
    ICloudDrive,
    Scope,
    Arc<AtomicUsize>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = requests.clone();
    let server = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), async move {
            for status in statuses {
                let (mut peer, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let n = peer.read(&mut chunk).await.unwrap();
                    assert!(n > 0 && request.len() + n <= 16384);
                    request.extend_from_slice(&chunk[..n]);
                    let Some(end) = request.windows(4).position(|p| p == b"\r\n\r\n") else {
                        continue;
                    };
                    let end = end + 4;
                    let header = std::str::from_utf8(&request[..end]).unwrap().to_lowercase();
                    assert!(header.starts_with("post /retrieveitemdetailsinfolders "));
                    let size: usize = header
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if request.len() < end + size {
                        continue;
                    }
                    let body: serde_json::Value =
                        serde_json::from_slice(&request[end..end + size]).unwrap();
                    assert_eq!(body[0]["drivewsid"], ROOT_ID);
                    assert_eq!(body[0]["partialData"], false);
                    break;
                }
                counted.fetch_add(1, Ordering::SeqCst);
                let body = if status == 200 {
                    serde_json::json!([{"drivewsid":ROOT_ID,"type":"FOLDER",
                        "numberOfItems":0,"items":[]}])
                    .to_string()
                } else {
                    "PRIVATE synthetic response".into()
                };
                peer.write_all(
                    format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
                )
                .await
                .unwrap();
            }
        })
        .await
        .expect("bounded loopback session-health fixture");
    });
    let mut session = ICloudReadSession::new().unwrap();
    session.drive_endpoint = Some(endpoint.parse().unwrap());
    let scope = Scope {
        account: "session-health-fixture".into(),
        provider: PROVIDER_ID.into(),
        collection: COLLECTION.into(),
    };
    let mut drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
    // The normal sealed provider has this flag and reaches Ready after loading
    // its vault. Supply only synthetic in-memory material for that same state.
    drive.keyring_backed = true;
    (drive, scope, requests, server)
}

#[tokio::test]
async fn saved_session_rejection_after_initial_success_reaches_later_feed_poll() {
    for status in [401, 403, 421] {
        let (drive, scope, requests, server) = fixture(vec![200, status, status]).await;
        let cancel = CancellationToken::new();
        let first = drive.changes(&scope, None, &cancel).await.unwrap();
        let cursor = first.checkpoint.cursor().clone();
        assert!(
            matches!(
                drive.children(&scope, ROOT_ID, None, &cancel).await,
                Err(ProviderError::Authentication)
            ),
            "folder metadata session refusal must reach authentication health"
        );
        let result = drive.changes(&scope, Some(&cursor), &cancel).await;
        assert!(
            matches!(result, Err(ProviderError::Authentication)),
            "a previously valid saved session must not keep publishing local feed success"
        );
        server.await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 3);
    }
}

#[tokio::test]
async fn saved_session_transient_failure_is_not_authentication_and_retains_cursor() {
    let (drive, scope, requests, server) = fixture(vec![200, 503, 200]).await;
    let cancel = CancellationToken::new();
    let first = drive.changes(&scope, None, &cancel).await.unwrap();
    let cursor = first.checkpoint.cursor().clone();
    assert!(matches!(
        drive.changes(&scope, Some(&cursor), &cancel).await,
        Err(ProviderError::Unavailable)
    ));
    let next = drive.changes(&scope, Some(&cursor), &cancel).await.unwrap();
    assert!(next.changes.is_empty());
    assert_eq!(next.checkpoint.cursor(), &cursor);
    server.await.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn foreground_live_session_feed_keeps_its_local_only_projection() {
    let scope = Scope {
        account: "foreground-fixture".into(),
        provider: PROVIDER_ID.into(),
        collection: COLLECTION.into(),
    };
    let drive =
        ICloudDrive::on_demand_from_live_session(scope.clone(), ICloudReadSession::new().unwrap())
            .unwrap();
    let cancel = CancellationToken::new();
    let first = drive.changes(&scope, None, &cancel).await.unwrap();
    let next = drive
        .changes(&scope, Some(first.checkpoint.cursor()), &cancel)
        .await
        .unwrap();
    assert!(next.changes.is_empty());
    assert_eq!(next.checkpoint.cursor(), first.checkpoint.cursor());
}

#[test]
fn folder_session_refusal_keeps_other_http_boundaries_uncertain() {
    for code in [421, 500, 503] {
        let status = reqwest::StatusCode::from_u16(code).unwrap();
        let error = crate::drive_request_failure(status, "generic Drive boundary");
        assert!(matches!(map_read_error(&error), ProviderError::Unavailable));
        assert!(matches!(
            crate::mutation_error(error),
            cirrove_core::mutation::MutationError::Uncertain
        ));
    }
    for code in [401, 403, 421, 500, 503] {
        let error = crate::content_request_failure(
            reqwest::StatusCode::from_u16(code).unwrap(),
            "signed content boundary",
        );
        assert!(matches!(map_read_error(&error), ProviderError::Unavailable));
        assert!(matches!(
            crate::mutation_error(error),
            cirrove_core::mutation::MutationError::Uncertain
        ));
    }
    assert!(matches!(
        crate::mutation_error(crate::content_request_failure(
            reqwest::StatusCode::INSUFFICIENT_STORAGE,
            "signed content boundary",
        )),
        cirrove_core::mutation::MutationError::InsufficientStorage
    ));
}

#[tokio::test]
async fn clouddocs_http_429_maps_retry_after_and_default_to_throttled_across_reads_and_writes() {
    use base64::Engine as _;
    use cirrove_core::{mutation::MutationError, upload::UploadError};
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{
            ServerConfig,
            pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
        },
    };

    async fn one_429_server(extra_header: &'static str) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(3), async move {
                let (mut peer, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = peer.read(&mut buf).await.unwrap();
                let body = "PRIVATE throttle body";
                let reply = format!(
                    "HTTP/1.1 429 Too Many Requests\r\n{extra_header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                peer.write_all(reply.as_bytes()).await.unwrap();
            })
            .await
            .unwrap();
        });
        (endpoint, task)
    }

    for (header, expected_secs) in [
        ("Retry-After: 17\r\n", 17),
        ("", 30),
        ("Retry-After: 0\r\n", 1),
        ("Retry-After: 99999\r\n", 3600),
    ] {
        let expected = Duration::from_secs(expected_secs);
        let scope = Scope {
            account: "throttle-fixture".into(),
            provider: PROVIDER_ID.into(),
            collection: COLLECTION.into(),
        };
        let cancel = CancellationToken::new();

        // 1. changes()
        let (endpoint, server) = one_429_server(header).await;
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(endpoint.parse().unwrap());
        let mut drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        drive.keyring_backed = true;
        let err = drive.changes(&scope, None, &cancel).await.unwrap_err();
        assert!(
            matches!(err, ProviderError::Throttled(d) if d == expected),
            "changes() expected Throttled({expected:?}), got {err:?}"
        );
        server.await.unwrap();

        // 2. children()
        let (endpoint, server) = one_429_server(header).await;
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(endpoint.parse().unwrap());
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        let err = drive
            .children(&scope, ROOT_ID, None, &cancel)
            .await
            .unwrap_err();
        assert!(
            matches!(err, ProviderError::Throttled(d) if d == expected),
            "children() expected Throttled({expected:?}), got {err:?}"
        );
        server.await.unwrap();

        // 3. read_range() (both download/by_id 429 and content host 429)
        let file_node = Node {
            id: "FILE::com.apple.CloudDocs::doc".into(),
            parent_id: Some(ROOT_ID.into()),
            name: "Doc.txt".into(),
            kind: NodeKind::File,
            size: 4,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: None,
            target: None,
            package: false,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let lookup_429 = tokio::spawn(async move {
            for step in 0..2 {
                let (mut peer, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = peer.read(&mut buf).await.unwrap();
                if step == 0 {
                    let body = serde_json::json!([{
                        "drivewsid": ROOT_ID,
                        "type": "FOLDER",
                        "numberOfItems": 1,
                        "items": [{"drivewsid": "FILE::com.apple.CloudDocs::doc", "type": "FILE", "name": "Doc", "extension": "txt", "etag": "v1", "size": 4}]
                    }])
                    .to_string();
                    peer.write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                } else {
                    let body = "PRIVATE lookup throttle";
                    peer.write_all(
                        format!(
                            "HTTP/1.1 429 Too Many Requests\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                }
            }
        });
        let mut session = ICloudReadSession::new().unwrap();
        session.drive_endpoint = Some(endpoint.parse().unwrap());
        session.docs_endpoint = Some(endpoint.parse().unwrap());
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        let err = drive
            .read_range(&scope, &file_node, 0, 4, &cancel)
            .await
            .unwrap_err();
        assert!(
            matches!(err, ProviderError::Throttled(d) if d == expected),
            "read_range() lookup expected Throttled({expected:?}), got {err:?}"
        );
        lookup_429.await.unwrap();

        // Content host 429 on read_range()
        let decode = base64::engine::general_purpose::STANDARD;
        let cert = decode
            .decode(include_str!("../package_create/fixtures/server-cert.b64").trim())
            .unwrap();
        let key = decode
            .decode(include_str!("../package_create/fixtures/server-key.b64").trim())
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(cert)],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
                )
                .unwrap(),
        ));
        let content_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let content_addr = content_listener.local_addr().unwrap();
        let content_429 = tokio::spawn(async move {
            let (socket, _) = content_listener.accept().await.unwrap();
            let mut tls = acceptor.accept(socket).await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = tls.read(&mut buf).await.unwrap();
            let body = "PRIVATE content throttle";
            tls.write_all(
                format!(
                    "HTTP/1.1 429 Too Many Requests\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
            let _ = tls.shutdown().await;
        });
        let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_endpoint = format!("http://{}/", api_listener.local_addr().unwrap());
        let api_task = tokio::spawn(async move {
            for step in 0..2 {
                let (mut peer, _) = api_listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = peer.read(&mut buf).await.unwrap();
                let body = if step == 0 {
                    serde_json::json!([{
                        "drivewsid": ROOT_ID,
                        "type": "FOLDER",
                        "numberOfItems": 1,
                        "items": [{"drivewsid": "FILE::com.apple.CloudDocs::doc", "type": "FILE", "name": "Doc", "extension": "txt", "etag": "v1", "size": 4}]
                    }])
                } else {
                    serde_json::json!({"data_token": {"url": "https://fixture.icloud-content.com/file"}})
                }
                .to_string();
                peer.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            }
        });
        let mut session = ICloudReadSession::new().unwrap();
        session.http = reqwest::Client::builder()
            .no_proxy()
            .danger_accept_invalid_certs(true)
            .resolve("fixture.icloud-content.com", content_addr)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        session.drive_endpoint = Some(api_endpoint.parse().unwrap());
        session.docs_endpoint = Some(api_endpoint.parse().unwrap());
        let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
        let err = drive
            .read_range(&scope, &file_node, 0, 4, &cancel)
            .await
            .unwrap_err();
        assert!(
            matches!(err, ProviderError::Throttled(d) if d == expected),
            "read_range() content expected Throttled({expected:?}), got {err:?}"
        );
        api_task.await.unwrap();
        content_429.await.unwrap();

        // 4. Mutations & Upload allocation
        for op in ["create_folder", "rename", "move", "trash"] {
            let (endpoint, server) = one_429_server(header).await;
            let mut session = ICloudReadSession::new().unwrap();
            session.drive_endpoint = Some(endpoint.parse().unwrap());
            let raw_err = match op {
                "create_folder" => session
                    .create_folder_request(ROOT_ID, "NewFolder")
                    .await
                    .unwrap_err(),
                "rename" => session
                    .send_rename("FILE::com.apple.CloudDocs::doc", "v1", "Renamed.txt")
                    .await
                    .unwrap_err(),
                "move" => session
                    .send_move("FILE::com.apple.CloudDocs::doc", "v1", ROOT_ID)
                    .await
                    .unwrap_err(),
                _ => session
                    .send_trash("FILE::com.apple.CloudDocs::doc", "v1")
                    .await
                    .unwrap_err(),
            };
            assert!(!raw_err.to_string().contains("PRIVATE"));
            let mapped = crate::mutation_error(raw_err);
            assert!(
                matches!(mapped, MutationError::Provider(ProviderError::Throttled(d)) if d == expected),
                "mutation {op} expected Throttled({expected:?}), got {mapped:?}"
            );
            server.await.unwrap();
        }

        let (endpoint, server) = one_429_server(header).await;
        let mut session = ICloudReadSession::new().unwrap();
        session.docs_endpoint = Some(endpoint.parse().unwrap());
        let raw_err = session
            .allocate_upload_slot("New.txt", 4)
            .await
            .err()
            .unwrap();
        assert!(!raw_err.to_string().contains("PRIVATE"));
        let mapped = crate::file_create::map_session_error(raw_err);
        assert!(
            matches!(mapped, UploadError::Provider(ProviderError::Throttled(d)) if d == expected),
            "upload slot expected Throttled({expected:?}), got {mapped:?}"
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn root_poll_records_positive_changed_root_and_child_folder_etags_only_when_changed() {
    let snapshots = vec![
        serde_json::json!([{
            "drivewsid": ROOT_ID,
            "type": "FOLDER",
            "etag": "r1",
            "numberOfItems": 3,
            "items": [
                {"drivewsid": "FOLDER::com.apple.CloudDocs::projects", "type": "FOLDER", "name": "Projects", "etag": "p1"},
                {"drivewsid": "FOLDER::com.apple.CloudDocs::archive", "type": "FOLDER", "name": "Archive", "etag": "a1"},
                {"drivewsid": "FILE::com.apple.CloudDocs::note", "type": "FILE", "name": "note", "extension": "txt", "etag": "n1", "size": 5}
            ]
        }]),
        serde_json::json!([{
            "drivewsid": ROOT_ID,
            "type": "FOLDER",
            "etag": "r1",
            "numberOfItems": 3,
            "items": [
                {"drivewsid": "FOLDER::com.apple.CloudDocs::projects", "type": "FOLDER", "name": "Projects", "etag": "p1"},
                {"drivewsid": "FOLDER::com.apple.CloudDocs::archive", "type": "FOLDER", "name": "Archive", "etag": "a1"},
                {"drivewsid": "FILE::com.apple.CloudDocs::note", "type": "FILE", "name": "note", "extension": "txt", "etag": "n1", "size": 5}
            ]
        }]),
        serde_json::json!([{
            "drivewsid": ROOT_ID,
            "type": "FOLDER",
            "etag": "r2",
            "numberOfItems": 3,
            "items": [
                {"drivewsid": "FOLDER::com.apple.CloudDocs::projects", "type": "FOLDER", "name": "Projects", "etag": "p2"},
                {"drivewsid": "FOLDER::com.apple.CloudDocs::archive", "type": "FOLDER", "name": "Archive", "etag": "a1"},
                {"drivewsid": "FILE::com.apple.CloudDocs::note", "type": "FILE", "name": "note", "extension": "txt", "etag": "n1", "size": 5}
            ]
        }]),
        serde_json::json!([{
            "drivewsid": ROOT_ID,
            "type": "FOLDER",
            "etag": "r2",
            "numberOfItems": 3,
            "items": [
                {"drivewsid": "FOLDER::com.apple.CloudDocs::projects", "type": "FOLDER", "name": "Projects", "etag": "p2"},
                {"drivewsid": "FOLDER::com.apple.CloudDocs::archive", "type": "FOLDER", "name": "Archive", "etag": "a1"},
                {"drivewsid": "FILE::com.apple.CloudDocs::note", "type": "FILE", "name": "note", "extension": "txt", "etag": "n1", "size": 5}
            ]
        }]),
        serde_json::json!([{
            "drivewsid": ROOT_ID,
            "type": "FOLDER",
            "etag": "r3",
            "numberOfItems": 3,
            "items": [
                {"drivewsid": "FOLDER::com.apple.CloudDocs::projects", "type": "FOLDER", "name": "Projects", "etag": "p2"},
                {"drivewsid": "FOLDER::com.apple.CloudDocs::archive", "type": "FOLDER", "name": "Archive", "etag": "a1"},
                {"drivewsid": "FILE::com.apple.CloudDocs::note", "type": "FILE", "name": "note", "extension": "txt", "etag": "n2", "size": 6}
            ]
        }]),
    ];

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for payload in snapshots {
            let (mut peer, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = peer.read(&mut buf).await.unwrap();
            let body = payload.to_string();
            peer.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        }
    });

    let mut session = ICloudReadSession::new().unwrap();
    session.drive_endpoint = Some(endpoint.parse().unwrap());
    let scope = Scope {
        account: "poll-digest-fixture".into(),
        provider: PROVIDER_ID.into(),
        collection: COLLECTION.into(),
    };
    let mut drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
    drive.keyring_backed = true;
    let cancel = CancellationToken::new();

    // Poll 1: baseline capture queues nothing.
    let first = drive.changes(&scope, None, &cancel).await.unwrap();
    let cursor = first.checkpoint.cursor().clone();
    assert!(drive.drain_polled_changed_directories(&scope).is_empty());

    // Poll 2: unchanged snapshot queues nothing.
    drive.changes(&scope, Some(&cursor), &cancel).await.unwrap();
    assert!(drive.drain_polled_changed_directories(&scope).is_empty());

    // Poll 3: root + child folder `projects` changed; `archive` unchanged.
    drive.changes(&scope, Some(&cursor), &cancel).await.unwrap();
    let mut foreign = scope.clone();
    foreign.account = "foreign".into();
    assert!(drive.drain_polled_changed_directories(&foreign).is_empty());
    assert_eq!(
        drive.drain_polled_changed_directories(&scope),
        vec![
            ROOT_ID.to_string(),
            "FOLDER::com.apple.CloudDocs::projects".to_string(),
        ]
    );
    assert!(drive.drain_polled_changed_directories(&scope).is_empty());

    // Poll 4: unchanged snapshot queues nothing.
    drive.changes(&scope, Some(&cursor), &cancel).await.unwrap();
    assert!(drive.drain_polled_changed_directories(&scope).is_empty());

    // Poll 5: root file changed while child folder ETags stayed equal -> only ROOT_ID queued.
    drive.changes(&scope, Some(&cursor), &cancel).await.unwrap();
    assert_eq!(
        drive.drain_polled_changed_directories(&scope),
        vec![ROOT_ID.to_string()]
    );

    server.await.unwrap();
}
