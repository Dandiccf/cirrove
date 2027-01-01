#![allow(clippy::unwrap_used)]
use super::*;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[tokio::test]
async fn folder_trash_adapter_preserves_storage_refusal_during_preflight_send_and_reconciliation() {
    for stage in ["parent", "children", "trash", "send", "confirmation"] {
        for status in [507, 503] {
            let before = Node {
                id: "FOLDER::com.apple.CloudDocs::fixture".into(),
                parent_id: Some(ROOT_ID.into()),
                name: "Empty".into(),
                kind: NodeKind::Folder,
                size: 0,
                modified_unix: 0,
                etag: Some("v1".into()),
                content_version: None,
                target: None,
                package: false,
            };
            let entry = json!({"drivewsid":before.id,"parentId":ROOT_ID,"name":before.name,"type":"FOLDER","etag":"v1"});
            let parent =
                json!([{"drivewsid":ROOT_ID,"type":"FOLDER","numberOfItems":1,"items":[entry]}])
                    .to_string();
            let empty_parent =
                json!([{"drivewsid":ROOT_ID,"type":"FOLDER","numberOfItems":0,"items":[]}])
                    .to_string();
            let empty_folder =
                json!([{"drivewsid":before.id,"type":"FOLDER","numberOfItems":0,"items":[]}])
                    .to_string();
            let listing = "/retrieveitemdetailsinfolders";
            let mut replies = vec![];
            if stage != "parent" {
                replies.push((
                    listing,
                    200,
                    if stage == "trash" {
                        empty_parent.clone()
                    } else {
                        parent
                    },
                ));
            }
            if matches!(stage, "send" | "confirmation") {
                replies.push((listing, 200, empty_folder));
            }
            if stage == "confirmation" {
                replies.push((
                    "/moveitemstotrash",
                    200,
                    json!({"items":[{"status":"OK"}]}).to_string(),
                ));
                replies.push((listing, 200, empty_parent));
            }
            replies.push((
                if stage == "send" {
                    "/moveitemstotrash"
                } else {
                    listing
                },
                status,
                "PRIVATE RESPONSE".into(),
            ));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                tokio::time::timeout(std::time::Duration::from_secs(3),async {
                    for (path,status,body) in replies {
                        let (mut peer,_)=listener.accept().await.unwrap();
                        let mut request=Vec::new();
                        loop {
                            let mut bytes=[0;4096];
                            let n=peer.read(&mut bytes).await.unwrap();
                            assert!(n>0 && request.len()+n<=16384);
                            request.extend_from_slice(&bytes[..n]);
                            let Some(end)=request.windows(4).position(|p|p==b"\r\n\r\n") else {continue};
                            let end=end+4;
                            let headers=std::str::from_utf8(&request[..end]).unwrap().to_lowercase();
                            assert!(headers.starts_with(&format!("post {path} ")));
                            let size:usize=headers.lines().find_map(|l|l.strip_prefix("content-length: ")).unwrap().parse().unwrap();
                            if request.len()<end+size {continue;}
                            break;
                        }
                        peer.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                    }
                    assert!(tokio::time::timeout(std::time::Duration::from_millis(100),listener.accept()).await.is_err(),"no further request after refused storage");
                }).await.expect("bounded folder Trash adapter fixture");
            });
            let mut session = ICloudReadSession::new().unwrap();
            session.drive_endpoint = Some(endpoint.parse().unwrap());
            let p = ICloudFolderTrash {
                scope: Scope {
                    account: Uuid::new_v4().to_string(),
                    provider: "icloud".into(),
                    collection: "drive".into(),
                },
                before: before.clone(),
                session: Mutex::new(SessionState::Ready(Box::new(session))),
                #[cfg(feature = "write-probe")]
                discard_response: AtomicBool::new(false),
            };
            let request = MutationRequest {
                scope: p.scope.clone(),
                intent: MutationIntent::RemoveFolder {
                    before: before.clone(),
                },
            };
            let error = if matches!(stage, "send" | "confirmation") {
                p.mutate_prepared(&request, Some(&before.id), &CancellationToken::new())
                    .await
                    .err()
                    .unwrap()
            } else {
                p.prepare_mutation(&request, &CancellationToken::new())
                    .await
                    .err()
                    .unwrap()
            };
            if status == 507 {
                assert!(
                    matches!(error, MutationError::InsufficientStorage),
                    "{stage}: {error}"
                );
            } else {
                assert!(
                    matches!(error, MutationError::Uncertain),
                    "{stage}: {error}"
                );
            }
            assert!(!error.to_string().contains("PRIVATE"));
            server.await.unwrap();
        }
    }
}

#[tokio::test]
async fn folder_trash_active_session_maps_rejected_vault_and_elapsed_max_age_cookie_to_authentication()
 {
    use base64::Engine as _;
    use secrecy::ExposeSecret;
    use std::time::Duration;

    struct RejectedVault;
    #[async_trait]
    impl CredentialVault for RejectedVault {
        async fn load(&self, _: &str) -> anyhow::Result<Option<SecretString>> {
            Err(crate::SessionRejected.into())
        }
        async fn save(&self, _: &str, _: SecretString) -> anyhow::Result<()> {
            unreachable!()
        }
        async fn remove(&self, _: &str) -> anyhow::Result<()> {
            unreachable!()
        }
    }

    let before = Node {
        id: "FOLDER::com.apple.CloudDocs::fixture-auth".into(),
        parent_id: Some(ROOT_ID.into()),
        name: "Empty".into(),
        kind: NodeKind::Folder,
        size: 0,
        modified_unix: 0,
        etag: Some("v1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let scope = Scope {
        account: Uuid::new_v4().to_string(),
        provider: "icloud".into(),
        collection: "drive".into(),
    };
    let request = MutationRequest {
        scope: scope.clone(),
        intent: MutationIntent::RemoveFolder {
            before: before.clone(),
        },
    };

    // 1. Vault load returning SessionRejected must map via mutation_error to Authentication.
    let rejected_trash = ICloudFolderTrash {
        scope: scope.clone(),
        before: before.clone(),
        session: Mutex::new(SessionState::Vault {
            apple_id: "synthetic@example.invalid".into(),
            credential_id: Uuid::new_v4().to_string(),
            vault: Arc::new(RejectedVault),
        }),
        #[cfg(feature = "write-probe")]
        discard_response: AtomicBool::new(false),
    };
    let err = rejected_trash
        .prepare_mutation(&request, &CancellationToken::new())
        .await
        .expect_err("rejected session load must fail");
    assert!(
        matches!(
            err,
            MutationError::Provider(cirrove_core::ProviderError::Authentication)
        ),
        "expected Authentication from active_session vault load, got {err:?}"
    );

    // 2. Snapshot with an elapsed Max-Age auth cookie tombstones the cookie on restore
    //    and surfaces Authentication when CloudDocs rejects the unauthenticated request.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let decode = base64::engine::general_purpose::STANDARD;
        let cert = decode
            .decode(include_str!("../package_create/fixtures/server-cert.b64").trim())
            .unwrap();
        let key = decode
            .decode(include_str!("../package_create/fixtures/server-key.b64").trim())
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(
            tokio_rustls::rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(
                    vec![tokio_rustls::rustls::pki_types::CertificateDer::from(cert)],
                    tokio_rustls::rustls::pki_types::PrivateKeyDer::Pkcs8(
                        tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(key),
                    ),
                )
                .unwrap(),
        ));
        let (peer, _) = listener.accept().await.unwrap();
        let mut tls = acceptor.accept(peer).await.unwrap();
        let mut req = Vec::new();
        loop {
            let mut buf = [0u8; 4096];
            let n = tls.read(&mut buf).await.unwrap();
            assert!(n > 0);
            req.extend_from_slice(&buf[..n]);
            if let Some(end) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                let hdr = std::str::from_utf8(&req[..end]).unwrap().to_lowercase();
                assert!(
                    !hdr.contains("x-apple-webauth-token"),
                    "elapsed Max-Age cookie must not be sent after restore: {hdr}"
                );
                break;
            }
        }
        tls.write_all(
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
        let _ = tls.shutdown().await;
    });

    let apple_id = "synthetic@example.invalid";
    let mut seed = ICloudReadSession::new().unwrap();
    seed.account_hash = Some(crate::account_hash(apple_id).unwrap());
    seed.headers.session_token = "synthetic-token".into();
    seed.drive_endpoint = Some("https://p01-drivews.icloud.com/".parse().unwrap());
    seed.docs_endpoint = Some("https://p01-docws.icloud.com/".parse().unwrap());
    let mut snap_val: serde_json::Value =
        serde_json::from_str(seed.session_snapshot().unwrap().expose_secret()).unwrap();
    snap_val["cookies"] = json!([{
        "source": "https://setup.icloud.com/setup/ws/1/accountLogin",
        "set_cookie": "X-APPLE-WEBAUTH-TOKEN=expired; Max-Age=60; Domain=.icloud.com; Path=/; Secure; HttpOnly",
        "lifetime": {
            "received_at_unix": 1_000_000,
            "expires_at_unix": 1_000_060
        }
    }]);
    let snapshot = SecretString::from(serde_json::to_string(&snap_val).unwrap());
    let restored =
        ICloudFolderTrash::from_session_snapshot(scope, apple_id, &snapshot, before).unwrap();
    {
        let mut guard = restored.session.lock().await;
        if let SessionState::Ready(session) = &mut *guard {
            session.http = reqwest::Client::builder()
                .no_proxy()
                .danger_accept_invalid_certs(true)
                .resolve("p01-drivews.icloud.com", addr)
                .cookie_provider(session.cookies.clone())
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap();
        }
    }
    let err = restored
        .prepare_mutation(&request, &CancellationToken::new())
        .await
        .expect_err("elapsed Max-Age cookie snapshot must fail");
    assert!(
        matches!(
            err,
            MutationError::Provider(cirrove_core::ProviderError::Authentication)
        ),
        "expected Authentication for elapsed Max-Age cookie snapshot, got {err:?}"
    );
    server.await.unwrap();
}
