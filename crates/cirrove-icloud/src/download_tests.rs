use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn lookup(reply: serde_json::Value) -> Result<ICloudReadSession> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.expect("request");
        let mut request = Vec::new();
        loop {
            let mut block = [0u8; 1024];
            let count = peer.read(&mut block).await.expect("read");
            assert!(count > 0 && request.len() < 8192);
            request.extend_from_slice(&block[..count]);
            if request.windows(4).any(|v| v == b"\r\n\r\n") {
                break;
            }
        }
        assert!(
            std::str::from_utf8(&request)
                .expect("header")
                .starts_with("GET /ws/com.apple.CloudDocs/download/by_id?document_id=fixture ")
        );
        let data = serde_json::to_vec(&reply).expect("json");
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            data.len()
        );
        peer.write_all(headers.as_bytes()).await.expect("headers");
        peer.write_all(&data).await.expect("body");
    });
    let mut session = ICloudReadSession::new()?;
    session.docs_endpoint = Some(format!("http://{address}/").parse()?);
    Ok(session)
}

#[tokio::test]
async fn ordinary_content_lookup_refuses_package_and_ambiguous_representations() -> Result<()> {
    let token = json!({"url":"https://fixture.icloud-content.com/content?secret=PRIVATE"});
    let id = "FILE::com.apple.CloudDocs::fixture";
    let mut ordinary = lookup(json!({"data_token":token.clone()})).await?;
    assert!(ordinary.ordinary_download_url(id).await.is_ok());
    for reply in [
        json!({"package_token":token.clone()}),
        json!({"data_token":token.clone(),"package_token":token}),
        json!({}),
    ] {
        let mut session = lookup(reply).await?;
        let result = session.ordinary_download_url(id).await;
        assert!(
            result.is_err(),
            "ordinary content must not accept a package URL"
        );
        assert!(
            !format!(
                "{:#}",
                result.expect_err("package or ambiguous response must fail")
            )
            .contains("PRIVATE")
        );
    }
    Ok(())
}

#[tokio::test]
async fn read_lookup_retains_the_representation_and_checks_both_url_kinds() -> Result<()> {
    let id = "FILE::com.apple.CloudDocs::fixture";
    for (field, package) in [("data_token", false), ("package_token", true)] {
        let mut session =
            lookup(json!({field:{"url":"https://fixture.icloud-content.com/content"}})).await?;
        let representation = session.download_representation(id).await?;
        assert_eq!(
            matches!(representation, ContentRepresentation::Package(_)),
            package
        );
        assert_eq!(
            representation.for_exact_read().host_str(),
            Some("fixture.icloud-content.com")
        );
        let mut session = lookup(json!({field:{"url":"https://outside.invalid/private"}})).await?;
        assert!(session.download_representation(id).await.is_err());
    }
    Ok(())
}

async fn empty_file_fixture(
    location: serde_json::Value,
) -> Result<(
    ICloudReadSession,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    tokio::task::JoinHandle<()>,
)> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let lookups = Arc::new(AtomicUsize::new(0));
    let count = lookups.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut peer, _) = listener.accept().await.expect("request");
            let mut request = Vec::new();
            loop {
                let mut bytes = [0; 4096];
                let n = peer.read(&mut bytes).await.expect("request bytes");
                assert!(n > 0 && request.len() < 16384);
                request.extend_from_slice(&bytes[..n]);
                if request.windows(4).any(|v| v == b"\r\n\r\n") {
                    break;
                }
            }
            let header = std::str::from_utf8(&request).expect("header");
            let body = if header
                .starts_with("GET /ws/com.apple.CloudDocs/download/by_id?document_id=fixture ")
            {
                count.fetch_add(1, Ordering::SeqCst);
                location.clone()
            } else {
                assert!(header.starts_with("POST /retrieveItemDetailsInFolders"));
                json!([{"drivewsid":ROOT_ID,"type":"FOLDER","numberOfItems":1,"items":[{
                    "drivewsid":"FILE::com.apple.CloudDocs::fixture","type":"FILE","name":"Empty","etag":"v1","size":0
                }]}])
            };
            let body = serde_json::to_vec(&body).expect("response");
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            peer.write_all(header.as_bytes()).await.expect("header");
            peer.write_all(&body).await.expect("body");
        }
    });
    let mut session = ICloudReadSession::new()?;
    session.docs_endpoint = Some(format!("http://{address}/").parse()?);
    session.drive_endpoint = session.docs_endpoint.clone();
    Ok((session, lookups, server))
}

#[tokio::test]
async fn zero_length_write_preflight_still_requires_an_ordinary_representation() -> Result<()> {
    use std::sync::atomic::Ordering;
    let token = json!({"url":"https://fixture.icloud-content.com/content?secret=PRIVATE"});
    for location in [
        json!({"package_token":token.clone()}),
        json!({"data_token":token.clone(),"package_token":token.clone()}),
        json!({}),
    ] {
        let (mut session, lookups, server) = empty_file_fixture(location).await?;
        let result = session
            .hash_file_in_folder_for_revision(
                ROOT_ID,
                "FILE::com.apple.CloudDocs::fixture",
                "v1",
                0,
            )
            .await;
        server.abort();
        assert!(
            result.is_err(),
            "a zero-length package or ambiguous representation must not qualify for ordinary replacement"
        );
        assert_eq!(lookups.load(Ordering::SeqCst), 1);
    }
    let (mut session, lookups, server) = empty_file_fixture(json!({"data_token":token})).await?;
    let result = session
        .hash_file_in_folder_for_revision(ROOT_ID, "FILE::com.apple.CloudDocs::fixture", "v1", 0)
        .await;
    server.abort();
    assert_eq!(result?, hex::encode(Sha256::digest([])));
    assert_eq!(lookups.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
#[allow(clippy::unwrap_used)]
async fn non_iwork_package_token_and_zero_byte_package_are_refused_with_zero_content_gets() {
    use cirrove_core::{CancellationToken, Node, NodeKind, ProviderError, ReadProvider, Scope};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{
            ServerConfig,
            pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
        },
    };

    const CONTENT_HOST: &str = "fixture.icloud-content.com";
    let decode = base64::engine::general_purpose::STANDARD;
    let cert = decode
        .decode(include_str!("package_create/fixtures/server-cert.b64").trim())
        .unwrap();
    let key = decode
        .decode(include_str!("package_create/fixtures/server-key.b64").trim())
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
    let content_gets = Arc::new(AtomicUsize::new(0));
    let content_counter = content_gets.clone();
    let content_server = tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = content_listener.accept().await else {
                break;
            };
            content_counter.fetch_add(1, Ordering::SeqCst);
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(socket).await {
                    let mut buf = [0u8; 2048];
                    let _ = tls.read(&mut buf).await;
                    let payload = [b'p'; 64];
                    let reply = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/64\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = tls.write_all(reply.as_bytes()).await;
                    let _ = tls.write_all(&payload).await;
                    let _ = tls.shutdown().await;
                }
            });
        }
    });

    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = api_listener.local_addr().unwrap();
    let api_requests = Arc::new(AtomicUsize::new(0));
    let api_counter = api_requests.clone();
    let api_server = tokio::spawn(async move {
        loop {
            let Ok((mut peer, _)) = api_listener.accept().await else {
                break;
            };
            let mut request = Vec::new();
            loop {
                let mut bytes = [0u8; 4096];
                let n = peer.read(&mut bytes).await.unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&bytes[..n]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            api_counter.fetch_add(1, Ordering::SeqCst);
            let header = std::str::from_utf8(&request).unwrap();
            let body = if header.starts_with("GET /ws/com.apple.CloudDocs/download/by_id?") {
                let token_kind = if header.contains("document_id=empty-data ") {
                    "data_token"
                } else {
                    "package_token"
                };
                json!({token_kind: {"url": "https://fixture.icloud-content.com/package-bytes"}})
            } else {
                assert!(header.starts_with("POST /retrieveItemDetailsInFolders"));
                json!([{
                    "drivewsid": ROOT_ID,
                    "type": "FOLDER",
                    "numberOfItems": 4,
                    "items": [
                        {"drivewsid": "FILE::com.apple.CloudDocs::rtfd", "type": "FILE", "name": "Notes", "extension": "rtfd", "etag": "v1", "size": 64},
                        {"drivewsid": "FILE::com.apple.CloudDocs::rawbundle", "type": "FILE", "name": "RawBundle", "extension": "", "etag": "v1", "size": 64},
                        {"drivewsid": "FILE::com.apple.CloudDocs::empty-pkg", "type": "FILE", "name": "EmptyPkg", "extension": "rtfd", "etag": "v1", "size": 0},
                        {"drivewsid": "FILE::com.apple.CloudDocs::empty-data", "type": "FILE", "name": "EmptyData", "extension": "txt", "etag": "v1", "size": 0}
                    ]
                }])
            };
            let encoded = serde_json::to_vec(&body).unwrap();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                encoded.len()
            );
            peer.write_all(reply.as_bytes()).await.unwrap();
            peer.write_all(&encoded).await.unwrap();
        }
    });

    let mut session = ICloudReadSession::new().unwrap();
    session.http = reqwest::Client::builder()
        .no_proxy()
        .danger_accept_invalid_certs(true)
        .resolve(CONTENT_HOST, content_addr)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    session.drive_endpoint = Some(format!("http://{api_addr}/").parse().unwrap());
    session.docs_endpoint = session.drive_endpoint.clone();

    let scope = Scope {
        account: Uuid::new_v4().to_string(),
        provider: "icloud".into(),
        collection: "drive".into(),
    };
    let drive = ICloudDrive::on_demand_from_live_session(scope.clone(), session).unwrap();
    let cancel = CancellationToken::new();

    for (id, name) in [
        ("FILE::com.apple.CloudDocs::rtfd", "Notes.rtfd"),
        ("FILE::com.apple.CloudDocs::rawbundle", "RawBundle"),
    ] {
        let node = Node {
            id: id.into(),
            parent_id: Some(ROOT_ID.into()),
            name: name.into(),
            kind: NodeKind::File,
            size: 64,
            modified_unix: 0,
            etag: Some("v1".into()),
            content_version: None,
            target: None,
            package: false,
        };
        let result = drive.read_range(&scope, &node, 0, 64, &cancel).await;
        assert!(
            matches!(result, Err(ProviderError::Permission)),
            "ICloudDrive::read_range must refuse package_token FILE {name} with Permission, got {result:?}"
        );
        assert_eq!(
            content_gets.load(Ordering::SeqCst),
            0,
            "package_token FILE {name} must make 0 HTTP GETs to content host"
        );
    }

    let empty_pkg = Node {
        id: "FILE::com.apple.CloudDocs::empty-pkg".into(),
        parent_id: Some(ROOT_ID.into()),
        name: "EmptyPkg.rtfd".into(),
        kind: NodeKind::File,
        size: 0,
        modified_unix: 0,
        etag: Some("v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    assert!(
        matches!(
            drive.validate_empty_read(&scope, &empty_pkg, &cancel).await,
            Err(ProviderError::Permission)
        ),
        "validate_empty_read must refuse 0-byte package_token FILE with Permission"
    );
    assert_eq!(content_gets.load(Ordering::SeqCst), 0);

    let empty_data = Node {
        id: "FILE::com.apple.CloudDocs::empty-data".into(),
        parent_id: Some(ROOT_ID.into()),
        name: "EmptyData.txt".into(),
        kind: NodeKind::File,
        size: 0,
        modified_unix: 0,
        etag: Some("v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    drive
        .validate_empty_read(&scope, &empty_data, &cancel)
        .await
        .unwrap();
    let before_cached = api_requests.load(Ordering::SeqCst);
    drive
        .validate_empty_read(&scope, &empty_data, &cancel)
        .await
        .unwrap();
    assert_eq!(
        api_requests.load(Ordering::SeqCst),
        before_cached,
        "cached (id, etag, size=0) Data validation must make 0 extra HTTP requests"
    );
    assert_eq!(content_gets.load(Ordering::SeqCst), 0);

    api_server.abort();
    content_server.abort();
}

#[tokio::test]
#[allow(clippy::unwrap_used)]
async fn empty_read_refuses_zero_byte_package_and_caches_zero_byte_data() {
    use cirrove_core::{CancellationToken, Node, NodeKind, ProviderError, ReadProvider, Scope};
    use std::sync::atomic::Ordering;

    let token = json!({"url": "https://fixture.icloud-content.com/content?secret=PRIVATE"});
    let scope = Scope {
        account: Uuid::new_v4().to_string(),
        provider: "icloud".into(),
        collection: "drive".into(),
    };
    let empty_node = Node {
        id: "FILE::com.apple.CloudDocs::fixture".into(),
        parent_id: Some(ROOT_ID.into()),
        name: "Empty".into(),
        kind: NodeKind::File,
        size: 0,
        modified_unix: 0,
        etag: Some("v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let cancel = CancellationToken::new();

    let (pkg_session, pkg_lookups, pkg_server) =
        empty_file_fixture(json!({"package_token": token.clone()}))
            .await
            .unwrap();
    let pkg_drive = ICloudDrive::on_demand_from_live_session(scope.clone(), pkg_session).unwrap();
    assert!(
        matches!(
            pkg_drive
                .validate_empty_read(&scope, &empty_node, &cancel)
                .await,
            Err(ProviderError::Permission)
        ),
        "0-byte package_token FILE must be refused by validate_empty_read with Permission"
    );
    assert_eq!(pkg_lookups.load(Ordering::SeqCst), 1);
    pkg_server.abort();

    let (data_session, data_lookups, data_server) =
        empty_file_fixture(json!({"data_token": token}))
            .await
            .unwrap();
    let data_drive = ICloudDrive::on_demand_from_live_session(scope.clone(), data_session).unwrap();
    data_drive
        .validate_empty_read(&scope, &empty_node, &cancel)
        .await
        .unwrap();
    assert_eq!(data_lookups.load(Ordering::SeqCst), 1);
    data_drive
        .validate_empty_read(&scope, &empty_node, &cancel)
        .await
        .unwrap();
    assert_eq!(
        data_lookups.load(Ordering::SeqCst),
        1,
        "cached 0-byte Data FILE must make 0 extra download/by_id lookups"
    );
    data_server.abort();
}
