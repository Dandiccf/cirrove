#![allow(clippy::unwrap_used)]
use super::*;
use cirrove_core::{
    CancellationToken, ReadProvider, StaticToken,
    sharing::{
        ShareAccess, ShareAudience, ShareConfirmation, ShareError, ShareLinkParams, ShareTargetKind,
    },
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn scope() -> Scope {
    Scope {
        account: "account".into(),
        provider: PROVIDER_ID.into(),
        collection: "root-id".into(),
    }
}

async fn read_http(stream: &mut TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let header_end = loop {
        let mut chunk = [0u8; 1024];
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8(buf[..header_end].to_vec()).unwrap();
    let length: usize = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(k, v)| k.eq_ignore_ascii_case("content-length").then_some(v.trim()))
        .unwrap_or("0")
        .parse()
        .unwrap();
    let mut body = buf.split_off(header_end);
    while body.len() < length {
        let mut chunk = [0u8; 1024];
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        body.extend_from_slice(&chunk[..n]);
    }
    (headers, String::from_utf8(body).unwrap())
}

async fn drive_fixture(
    steps: Vec<(&'static str, &'static str, u16, Value, Option<Value>)>,
) -> (GoogleDrive, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Url::parse(&format!(
        "http://{}/drive/v3/",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let drive = GoogleDrive::build(
        "account".into(),
        "root-id".into(),
        Arc::new(StaticToken(secrecy::SecretString::from("token-1"))),
        endpoint,
    )
    .unwrap();
    let server = tokio::spawn(async move {
        for (method, expected_target, status, reply_body, expected_json) in steps {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let (headers, body) = read_http(&mut stream).await;
            let first = headers.lines().next().unwrap();
            assert_eq!(first, format!("{method} {expected_target} HTTP/1.1"));
            if let Some(expected) = expected_json {
                let actual: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(actual, expected);
            }
            let payload = reply_body.to_string();
            let wire = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            stream.write_all(wire.as_bytes()).await.unwrap();
        }
    });
    (drive, server)
}

#[tokio::test]
async fn google_sharing_checks_can_share_trashed_and_version_before_granting() {
    let cancel = CancellationToken::new();
    let get_url = "/drive/v3/files/doc-1?supportsAllDrives=true&fields=id%2Cname%2CmimeType%2CdriveId%2Ctrashed%2Cversion%2CwebViewLink%2Ccapabilities%28canShare%29";
    let post_url = "/drive/v3/files/doc-1/permissions?supportsAllDrives=true&fields=id%2Ctype%2Crole%2CallowFileDiscovery";
    let doc_v7 = json!({
        "id": "doc-1",
        "name": "Roadmap",
        "mimeType": "application/vnd.google-apps.document",
        "trashed": false,
        "version": "7",
        "webViewLink": "https://docs.google.com/document/d/doc-1/edit",
        "capabilities": {"canShare": true}
    });
    let no_share = json!({
        "id": "doc-1",
        "name": "Roadmap",
        "mimeType": "application/vnd.google-apps.document",
        "trashed": false,
        "version": "7",
        "webViewLink": "https://docs.google.com/document/d/doc-1/edit",
        "capabilities": {"canShare": false}
    });
    let trashed = json!({
        "id": "doc-1",
        "name": "Roadmap",
        "mimeType": "application/vnd.google-apps.document",
        "trashed": true,
        "version": "7",
        "webViewLink": "https://docs.google.com/document/d/doc-1/edit",
        "capabilities": {"canShare": true}
    });
    let doc_v8 = json!({
        "id": "doc-1",
        "name": "Roadmap",
        "mimeType": "application/vnd.google-apps.document",
        "trashed": false,
        "version": "8",
        "webViewLink": "https://docs.google.com/document/d/doc-1/edit",
        "capabilities": {"canShare": true}
    });

    let (drive, server) = drive_fixture(vec![
        ("GET", get_url, 200, doc_v7.clone(), None),
        ("GET", get_url, 200, no_share, None),
        ("GET", get_url, 200, trashed, None),
        ("GET", get_url, 200, doc_v7, None),
        (
            "POST",
            post_url,
            200,
            json!({"id": "anyoneWithLink", "type": "anyone", "role": "reader", "allowFileDiscovery": false}),
            Some(json!({"type": "anyone", "role": "reader", "allowFileDiscovery": false})),
        ),
        ("GET", get_url, 200, doc_v8, None),
    ])
    .await;

    let inquiry = drive
        .item_sharing(&scope(), "doc-1", "", &cancel)
        .await
        .unwrap();
    assert_eq!(
        inquiry.url.as_deref(),
        Some("https://docs.google.com/document/d/doc-1/edit")
    );
    let native = inquiry.native.unwrap();
    assert_eq!(native.audiences, vec![ShareAudience::Anyone]);
    assert_eq!(
        native.access_levels,
        vec![ShareAccess::View, ShareAccess::Edit]
    );
    assert!(!native.supports_expiration);
    assert_eq!(
        native.confirmation,
        ShareConfirmation {
            collection: "root-id".into(),
            item_id: "doc-1".into(),
            revision: Some("7".into()),
            kind: ShareTargetKind::Package,
        }
    );

    let restricted = drive
        .item_sharing(&scope(), "doc-1", "", &cancel)
        .await
        .unwrap();
    assert!(restricted.native.is_none());
    assert!(restricted.restriction.unwrap().contains("permission"));

    let missing = drive.item_sharing(&scope(), "doc-1", "", &cancel).await;
    assert!(matches!(
        missing,
        Err(ShareError::Provider(ProviderError::NotFound))
    ));

    // Reject Organization and expires_on before network I/O.
    assert!(matches!(
        drive
            .create_share_link(
                &scope(),
                "",
                &ShareLinkParams {
                    confirmation: native.confirmation.clone(),
                    audience: ShareAudience::Organization,
                    access: ShareAccess::View,
                    expires_on: None,
                },
                &cancel,
            )
            .await,
        Err(ShareError::InvalidRequest)
    ));
    assert!(matches!(
        drive
            .create_share_link(
                &scope(),
                "",
                &ShareLinkParams {
                    confirmation: native.confirmation.clone(),
                    audience: ShareAudience::Anyone,
                    access: ShareAccess::View,
                    expires_on: Some("2028-01-10".into()),
                },
                &cancel,
            )
            .await,
        Err(ShareError::InvalidRequest)
    ));

    let created = drive
        .create_share_link(
            &scope(),
            "",
            &ShareLinkParams {
                confirmation: native.confirmation.clone(),
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(created.url, "https://docs.google.com/document/d/doc-1/edit");

    let diverged = drive
        .create_share_link(
            &scope(),
            "",
            &ShareLinkParams {
                confirmation: native.confirmation,
                audience: ShareAudience::Anyone,
                access: ShareAccess::Edit,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(matches!(diverged, Err(ShareError::ItemChanged)));
    server.await.unwrap();
}

#[tokio::test]
async fn google_sharing_enforces_drive_id_collection_and_marks_post_failures_uncertain() {
    let cancel = CancellationToken::new();
    let foreign_in_my_drive = json!({
        "id": "doc-foreign",
        "name": "Foreign",
        "mimeType": "application/pdf",
        "driveId": "shared-drive-99",
        "trashed": false,
        "version": "3",
        "webViewLink": "https://drive.google.com/file/d/doc-foreign/view",
        "capabilities": {"canShare": true}
    });
    let valid_my_drive = json!({
        "id": "doc-own",
        "name": "Own",
        "mimeType": "application/pdf",
        "trashed": false,
        "version": "3",
        "webViewLink": "https://drive.google.com/file/d/doc-own/view",
        "capabilities": {"canShare": true}
    });

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Url::parse(&format!(
        "http://{}/drive/v3/",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let drive = GoogleDrive::build(
        "account".into(),
        "root-id".into(),
        Arc::new(StaticToken(secrecy::SecretString::from("token-1"))),
        endpoint,
    )
    .unwrap();
    let server = tokio::spawn(async move {
        for (status, reply_body) in [
            (200u16, foreign_in_my_drive),
            (200, valid_my_drive.clone()),
            (502, json!({"error": {"message": "bad gateway"}})),
            (200, valid_my_drive),
            (
                200,
                json!({"id": "anyoneWithLink", "type": "anyone", "role": "writer", "allowFileDiscovery": false}),
            ),
        ] {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let _ = read_http(&mut stream).await;
            let payload = reply_body.to_string();
            let wire = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            stream.write_all(wire.as_bytes()).await.unwrap();
        }
    });

    let foreign = drive
        .item_sharing(&scope(), "doc-foreign", "", &cancel)
        .await;
    assert!(
        matches!(
            foreign,
            Err(ShareError::Provider(ProviderError::Permission))
        ),
        "foreign driveId in My Drive must be rejected, got {foreign:?}"
    );

    let confirmation = ShareConfirmation {
        collection: "root-id".into(),
        item_id: "doc-own".into(),
        revision: Some("3".into()),
        kind: ShareTargetKind::File,
    };
    let post_502 = drive
        .create_share_link(
            &scope(),
            "",
            &ShareLinkParams {
                confirmation: confirmation.clone(),
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(
        matches!(post_502, Err(ShareError::Uncertain)),
        "HTTP 502 on permissions POST must be Uncertain, got {post_502:?}"
    );

    let mismatched_role = drive
        .create_share_link(
            &scope(),
            "",
            &ShareLinkParams {
                confirmation,
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(
        matches!(mismatched_role, Err(ShareError::Uncertain)),
        "mismatched 200 permission role must be Uncertain, got {mismatched_role:?}"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn single_post_401_does_not_retry_internally_and_shared_drive_enforces_exact_drive_id() {
    let cancel = CancellationToken::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Url::parse(&format!(
        "http://{}/drive/v3/",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let posts_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let invalidations = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    struct CountingTokens {
        invalidations: Arc<std::sync::atomic::AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl cirrove_core::TokenSource for CountingTokens {
        async fn access_token(&self) -> Result<secrecy::SecretString, ProviderError> {
            Ok(secrecy::SecretString::from("token-1"))
        }
        async fn invalidate(&self, _failed: &secrecy::SecretString) {
            self.invalidations
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    let mut shared_drive = GoogleDrive::build(
        "account".into(),
        "team-drive-1".into(),
        Arc::new(CountingTokens {
            invalidations: invalidations.clone(),
        }),
        endpoint,
    )
    .unwrap();
    shared_drive.shared_drive = true;
    let sd_scope = Scope {
        account: "account".into(),
        provider: PROVIDER_ID.into(),
        collection: "team-drive-1".into(),
    };

    let valid_sd_file = json!({
        "id": "sd-doc-1",
        "name": "TeamDoc",
        "mimeType": "application/pdf",
        "driveId": "team-drive-1",
        "trashed": false,
        "version": "5",
        "webViewLink": "https://drive.google.com/file/d/sd-doc-1/view",
        "capabilities": {"canShare": true}
    });
    let wrong_sd_file = json!({
        "id": "sd-doc-2",
        "name": "OtherTeamDoc",
        "mimeType": "application/pdf",
        "driveId": "team-drive-OTHER",
        "trashed": false,
        "version": "5",
        "webViewLink": "https://drive.google.com/file/d/sd-doc-2/view",
        "capabilities": {"canShare": true}
    });
    let missing_sd_file = json!({
        "id": "sd-doc-3",
        "name": "MyDriveLeak",
        "mimeType": "application/pdf",
        "trashed": false,
        "version": "5",
        "webViewLink": "https://drive.google.com/file/d/sd-doc-3/view",
        "capabilities": {"canShare": true}
    });

    let posts_server = posts_seen.clone();
    let server = tokio::spawn(async move {
        for (expected_method, status, reply_body) in [
            ("GET", 200u16, valid_sd_file.clone()),
            ("GET", 200, wrong_sd_file),
            ("GET", 200, missing_sd_file),
            ("GET", 200, valid_sd_file),
            ("POST", 401, json!({"error": {"message": "unauthorized"}})),
        ] {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let (headers, _) = read_http(&mut stream).await;
            let line = headers.lines().next().unwrap();
            if line.starts_with("POST ") {
                posts_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            assert!(
                line.starts_with(expected_method),
                "unexpected {line}, expected {expected_method}"
            );
            let payload = reply_body.to_string();
            let wire = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            stream.write_all(wire.as_bytes()).await.unwrap();
        }
    });

    let ok_sd = shared_drive
        .item_sharing(&sd_scope, "sd-doc-1", "", &cancel)
        .await
        .unwrap();
    assert_eq!(
        ok_sd.native.as_ref().unwrap().confirmation.collection,
        "team-drive-1"
    );

    for bad_id in ["sd-doc-2", "sd-doc-3"] {
        let rejected = shared_drive
            .item_sharing(&sd_scope, bad_id, "", &cancel)
            .await;
        assert!(
            matches!(
                rejected,
                Err(ShareError::Provider(ProviderError::Permission))
            ),
            "Shared Drive scope must reject mismatched/missing driveId for {bad_id}, got {rejected:?}"
        );
    }

    let prepared = shared_drive
        .prepare_share_link(
            &sd_scope,
            "",
            &ShareLinkParams {
                confirmation: ShareConfirmation {
                    collection: "team-drive-1".into(),
                    item_id: "sd-doc-1".into(),
                    revision: Some("5".into()),
                    kind: ShareTargetKind::File,
                },
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await
        .unwrap();
    let auth_err = prepared.dispatch(&cancel).await;
    assert!(
        matches!(
            auth_err,
            Err(ShareError::Provider(ProviderError::Authentication))
        ),
        "expected Authentication on 401, got {auth_err:?}"
    );
    assert_eq!(
        posts_seen.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "Google PreparedShareLink::dispatch must never send an unfenced second POST on 401"
    );
    assert_eq!(invalidations.load(std::sync::atomic::Ordering::SeqCst), 1);
    server.await.unwrap();
}

#[tokio::test]
async fn google_sharing_rejects_percent_encoded_url_exceeding_2048_bytes() {
    let cancel = CancellationToken::new();
    let encoded_oversized = format!("https://drive.google.com/file/d/doc-1/{}", "ä".repeat(700));
    assert!(encoded_oversized.len() <= 2048);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Url::parse(&format!(
        "http://{}/drive/v3/",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let drive = GoogleDrive::build(
        "account".into(),
        "root-id".into(),
        Arc::new(StaticToken(secrecy::SecretString::from("token-1"))),
        endpoint,
    )
    .unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let _ = read_http(&mut stream).await;
        let payload = json!({
            "id": "doc-1",
            "name": "Report.pdf",
            "mimeType": "application/pdf",
            "trashed": false,
            "version": "4",
            "webViewLink": encoded_oversized,
            "capabilities": {"canShare": true}
        })
        .to_string();
        let wire = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        stream.write_all(wire.as_bytes()).await.unwrap();
    });

    let res = drive.item_sharing(&scope(), "doc-1", "", &cancel).await;
    assert!(
        matches!(res, Err(ShareError::UntrustedUrl)),
        "normalized Google URL > 2048 bytes must be rejected with UntrustedUrl, got {res:?}"
    );
    server.await.unwrap();
}
