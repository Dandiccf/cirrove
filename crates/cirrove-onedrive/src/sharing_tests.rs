#![allow(clippy::unwrap_used)]
use super::*;
use cirrove_core::sharing::{
    ShareAccess, ShareAudience, ShareConfirmation, ShareError, ShareLinkParams, ShareTargetKind,
    utc_date_after_days,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const WORK_TENANT: &str = "11111111-1111-4111-8111-111111111111";
const PERSONAL_MSA: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

fn scope() -> Scope {
    Scope {
        account: "fixture".into(),
        provider: "onedrive".into(),
        collection: "drive-1".into(),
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

async fn graph_fixture(
    steps: Vec<(&'static str, &'static str, u16, Value, Option<Value>)>,
) -> (OneDrive, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = OneDrive::build(
        "fixture".into(),
        Arc::new(StaticToken(SecretString::from("token-1"))),
        Url::parse(&base).unwrap(),
    )
    .unwrap();
    let server = tokio::spawn(async move {
        for (method, path_prefix, status, response_body, expected_json) in steps {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let (headers, body) = read_http(&mut socket).await;
            let request_line = headers.lines().next().unwrap();
            assert!(
                request_line.starts_with(&format!("{method} {path_prefix}")),
                "unexpected request line: {request_line}, expected {method} {path_prefix}"
            );
            if let Some(expected) = expected_json {
                let actual: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(actual, expected);
            }
            let payload = response_body.to_string();
            let wire = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(wire.as_bytes()).await.unwrap();
        }
    });
    (graph, server)
}

#[test]
fn is_sharing_url_accepts_1drv_ms_and_rejects_download_or_untrusted_hosts() {
    for valid in [
        "https://1drv.ms/b/s!AbCdEf123",
        "https://contoso.sharepoint.com/:w:/s/team/EaBcDe",
        "https://onedrive.live.com/redir?resid=123",
    ] {
        assert!(is_sharing_url(&Url::parse(valid).unwrap()), "{valid}");
    }
    for invalid in [
        "http://1drv.ms/b/s!AbCd",
        "https://1drv.ms:8443/b/s!AbCd",
        "https://user@1drv.ms/b/s!AbCd",
        "https://evil-1drv.ms/b/s!AbCd",
        "https://contoso.sharepoint.com/_layouts/15/download.aspx?UniqueId=1",
        "https://contoso.sharepoint.com/:w:/s/team/EaBc?tempauth=secret",
    ] {
        assert!(!is_sharing_url(&Url::parse(invalid).unwrap()), "{invalid}");
    }
}

#[tokio::test]
async fn item_sharing_distinguishes_personal_and_work_tenants_and_packages() {
    let cancel = CancellationToken::new();
    let item = json!({
        "id": "item-1",
        "name": "Quarterly.docx",
        "webUrl": "https://contoso.sharepoint.com/sites/team/Quarterly.docx",
        "eTag": "\"etag-v1\"",
        "sharepointIds": {"tenantId": WORK_TENANT},
        "file": {}
    });
    let notebook = json!({
        "id": "nb-1",
        "name": "Team Notes",
        "webUrl": "https://contoso.sharepoint.com/sites/team/Notes",
        "eTag": "\"etag-nb\"",
        "folder": {},
        "package": {"type": "oneNote"}
    });
    let (graph, server) = graph_fixture(vec![
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item.clone(),
            None,
        ),
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item.clone(),
            None,
        ),
        ("GET", "/v1.0/drives/drive-1/items/item-1?", 200, item, None),
        (
            "GET",
            "/v1.0/drives/drive-1/items/nb-1?",
            200,
            notebook,
            None,
        ),
    ])
    .await;

    let work = graph
        .item_sharing(&scope(), "item-1", WORK_TENANT, &cancel)
        .await
        .unwrap();
    let work_native = work.native.unwrap();
    assert_eq!(
        work_native.audiences,
        vec![ShareAudience::Organization, ShareAudience::Anyone]
    );
    assert_eq!(
        work_native.access_levels,
        vec![ShareAccess::View, ShareAccess::Edit]
    );
    assert!(work_native.supports_expiration && !work_native.expiration_required);
    assert_eq!(
        work_native.confirmation,
        ShareConfirmation {
            collection: "drive-1".into(),
            item_id: "item-1".into(),
            revision: Some("\"etag-v1\"".into()),
            kind: ShareTargetKind::File,
        }
    );

    for personal in ["consumers", PERSONAL_MSA] {
        let personal_reply = graph
            .item_sharing(&scope(), "item-1", personal, &cancel)
            .await
            .unwrap();
        assert_eq!(
            personal_reply.native.unwrap().audiences,
            vec![ShareAudience::Anyone]
        );
    }

    let pkg = graph
        .item_sharing(&scope(), "nb-1", WORK_TENANT, &cancel)
        .await
        .unwrap();
    assert!(pkg.native.is_none());
    assert!(pkg.restriction.is_some());
    server.await.unwrap();
}

#[tokio::test]
async fn create_share_link_rechecks_revision_and_maps_policy_refusals() {
    let cancel = CancellationToken::new();
    let expires = utc_date_after_days(SystemTime::now(), 10).unwrap();
    let item_v1 = json!({
        "id": "item-1",
        "name": "Quarterly.docx",
        "webUrl": "https://contoso.sharepoint.com/sites/team/Quarterly.docx",
        "eTag": "\"etag-v1\"",
        "sharepointIds": {"tenantId": WORK_TENANT},
        "file": {}
    });
    let item_v2 = json!({
        "id": "item-1",
        "name": "Quarterly.docx",
        "webUrl": "https://contoso.sharepoint.com/sites/team/Quarterly.docx",
        "eTag": "\"etag-v2\"",
        "sharepointIds": {"tenantId": WORK_TENANT},
        "file": {}
    });
    let confirmation = ShareConfirmation {
        collection: "drive-1".into(),
        item_id: "item-1".into(),
        revision: Some("\"etag-v1\"".into()),
        kind: ShareTargetKind::File,
    };

    let (graph, server) = graph_fixture(vec![
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item_v1.clone(),
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            201,
            json!({
                "expirationDateTime": format!("{expires}T23:59:59Z"),
                "hasPassword": false,
                "link": {
                    "webUrl": "https://1drv.ms/w/s!CreatedShare1",
                    "type": "edit",
                    "scope": "organization"
                }
            }),
            Some(json!({
                "type": "edit",
                "scope": "organization",
                "expirationDateTime": format!("{expires}T23:59:59Z")
            })),
        ),
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item_v2,
            None,
        ),
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item_v1,
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            403,
            json!({"error": {"code": "notAllowed", "message": "raw body never forwarded"}}),
            Some(json!({"type": "view", "scope": "anonymous"})),
        ),
    ])
    .await;

    // Personal consumers tenant rejects Organization before network I/O.
    let org_on_personal = graph
        .create_share_link(
            &scope(),
            "consumers",
            &ShareLinkParams {
                confirmation: confirmation.clone(),
                audience: ShareAudience::Organization,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(matches!(org_on_personal, Err(ShareError::InvalidRequest)));

    let created = graph
        .create_share_link(
            &scope(),
            WORK_TENANT,
            &ShareLinkParams {
                confirmation: confirmation.clone(),
                audience: ShareAudience::Organization,
                access: ShareAccess::Edit,
                expires_on: Some(expires),
            },
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(created.url, "https://1drv.ms/w/s!CreatedShare1");

    let diverged = graph
        .create_share_link(
            &scope(),
            WORK_TENANT,
            &ShareLinkParams {
                confirmation: confirmation.clone(),
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(matches!(diverged, Err(ShareError::ItemChanged)));

    let restricted = graph
        .create_share_link(
            &scope(),
            WORK_TENANT,
            &ShareLinkParams {
                confirmation,
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(matches!(restricted, Err(ShareError::PolicyRestricted)));
    server.await.unwrap();
}

#[tokio::test]
async fn organization_audience_requires_matching_sharepoint_ids_tenant() {
    let cancel = CancellationToken::new();
    let foreign_tenant = "22222222-2222-4222-8222-222222222222";
    let missing_tenant_item = json!({
        "id": "item-no-sp",
        "name": "Linked.docx",
        "webUrl": "https://contoso.sharepoint.com/sites/ext/Linked.docx",
        "eTag": "\"etag-1\"",
        "file": {}
    });
    let cross_tenant_item = json!({
        "id": "item-cross",
        "name": "Partner.docx",
        "webUrl": "https://fabrikam.sharepoint.com/sites/ext/Partner.docx",
        "eTag": "\"etag-2\"",
        "sharepointIds": {"tenantId": foreign_tenant},
        "file": {}
    });
    let (graph, server) = graph_fixture(vec![
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-no-sp?",
            200,
            missing_tenant_item.clone(),
            None,
        ),
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-cross?",
            200,
            cross_tenant_item.clone(),
            None,
        ),
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-cross?",
            200,
            cross_tenant_item,
            None,
        ),
    ])
    .await;

    let no_sp = graph
        .item_sharing(&scope(), "item-no-sp", WORK_TENANT, &cancel)
        .await
        .unwrap();
    assert_eq!(
        no_sp.native.unwrap().audiences,
        vec![ShareAudience::Anyone],
        "missing sharepointIds.tenantId must withhold Organization audience"
    );

    let cross = graph
        .item_sharing(&scope(), "item-cross", WORK_TENANT, &cancel)
        .await
        .unwrap();
    let cross_native = cross.native.unwrap();
    assert_eq!(
        cross_native.audiences,
        vec![ShareAudience::Anyone],
        "cross-tenant linked library must withhold Organization audience"
    );

    let cross_create = graph
        .create_share_link(
            &scope(),
            WORK_TENANT,
            &ShareLinkParams {
                confirmation: cross_native.confirmation,
                audience: ShareAudience::Organization,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(matches!(cross_create, Err(ShareError::PolicyRestricted)));
    server.await.unwrap();
}

#[tokio::test]
async fn create_share_link_verifies_receipt_fields_and_marks_post_failures_uncertain() {
    let cancel = CancellationToken::new();
    let expires = utc_date_after_days(SystemTime::now(), 10).unwrap();
    let wrong_day = utc_date_after_days(SystemTime::now(), 11).unwrap();
    let item = json!({
        "id": "item-1",
        "name": "Quarterly.docx",
        "webUrl": "https://contoso.sharepoint.com/sites/team/Quarterly.docx",
        "eTag": "\"etag-v1\"",
        "sharepointIds": {"tenantId": WORK_TENANT},
        "file": {}
    });
    let confirmation = ShareConfirmation {
        collection: "drive-1".into(),
        item_id: "item-1".into(),
        revision: Some("\"etag-v1\"".into()),
        kind: ShareTargetKind::File,
    };

    let (graph, server) = graph_fixture(vec![
        // 1. Mismatched scope (asked organization, got anonymous) -> Uncertain
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item.clone(),
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            201,
            json!({"link": {"webUrl": "https://1drv.ms/u/s!Broader", "type": "view", "scope": "anonymous"}}),
            None,
        ),
        // 2. Mismatched type (asked view, got edit) -> Uncertain
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item.clone(),
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            201,
            json!({"link": {"webUrl": "https://1drv.ms/w/s!BroaderType", "type": "edit", "scope": "anonymous"}}),
            None,
        ),
        // 3. hasPassword: true -> Uncertain
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item.clone(),
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            201,
            json!({"hasPassword": true, "link": {"webUrl": "https://1drv.ms/u/s!Pwd", "type": "view", "scope": "anonymous"}}),
            None,
        ),
        // 4. Requested expiration omitted or wrong UTC date -> Uncertain
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item.clone(),
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            201,
            json!({
                "expirationDateTime": format!("{wrong_day}T23:59:59Z"),
                "link": {"webUrl": "https://1drv.ms/u/s!WrongExp", "type": "view", "scope": "anonymous"}
            }),
            None,
        ),
        // 5. Unrequested expiration returned when expires_on == None -> Uncertain
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item.clone(),
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            201,
            json!({
                "expirationDateTime": format!("{expires}T23:59:59Z"),
                "link": {"webUrl": "https://1drv.ms/u/s!UnexpectedExp", "type": "view", "scope": "anonymous"}
            }),
            None,
        ),
        // 6. HTTP 500 during POST -> Uncertain
        (
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            item,
            None,
        ),
        (
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            500,
            json!({"error": {"code": "generalException"}}),
            None,
        ),
    ])
    .await;

    let wrong_scope = graph
        .create_share_link(
            &scope(),
            WORK_TENANT,
            &ShareLinkParams {
                confirmation: confirmation.clone(),
                audience: ShareAudience::Organization,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(
        matches!(wrong_scope, Err(ShareError::Uncertain)),
        "got {wrong_scope:?}"
    );

    for expires_on in [None, None, Some(expires), None, None] {
        let res = graph
            .create_share_link(
                &scope(),
                WORK_TENANT,
                &ShareLinkParams {
                    confirmation: confirmation.clone(),
                    audience: ShareAudience::Anyone,
                    access: ShareAccess::View,
                    expires_on,
                },
                &cancel,
            )
            .await;
        assert!(matches!(res, Err(ShareError::Uncertain)), "got {res:?}");
    }
    server.await.unwrap();
}

#[tokio::test]
async fn single_post_401_does_not_retry_internally_and_untrusted_2xx_receipt_is_uncertain() {
    let cancel = CancellationToken::new();
    let item = json!({
        "id": "item-1",
        "name": "Report.docx",
        "webUrl": "https://contoso.sharepoint.com/sites/team/Report.docx",
        "parentReference": {"driveId": "drive-1", "id": "root"},
        "sharepointIds": {"tenantId": WORK_TENANT},
        "eTag": "\"etag-1\"",
        "file": {}
    });
    let confirmation = ShareConfirmation {
        collection: "drive-1".into(),
        item_id: "item-1".into(),
        revision: Some("\"etag-1\"".into()),
        kind: ShareTargetKind::File,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let posts_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let invalidations = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    struct CountingTokens {
        invalidations: Arc<std::sync::atomic::AtomicUsize>,
    }
    #[async_trait]
    impl TokenSource for CountingTokens {
        async fn access_token(&self) -> Result<SecretString, ProviderError> {
            Ok(SecretString::from("token-1"))
        }
        async fn invalidate(&self, _failed: &SecretString) {
            self.invalidations
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    let graph = OneDrive::build(
        "fixture".into(),
        Arc::new(CountingTokens {
            invalidations: invalidations.clone(),
        }),
        Url::parse(&base).unwrap(),
    )
    .unwrap();

    let posts_server = posts_seen.clone();
    let server = tokio::spawn(async move {
        let oversized_url = format!("https://1drv.ms/u/s!{}", "a".repeat(2100));
        let steps: Vec<(&str, u16, Value)> = vec![
            ("GET", 200, item.clone()),
            (
                "POST",
                401,
                json!({"error": {"code": "InvalidAuthenticationToken"}}),
            ),
            ("GET", 200, item.clone()),
            (
                "POST",
                201,
                json!({"link": {"webUrl": "https://evil.example.test/link", "type": "view", "scope": "anonymous"}}),
            ),
            ("GET", 200, item),
            (
                "POST",
                201,
                json!({"link": {"webUrl": oversized_url, "type": "view", "scope": "anonymous"}}),
            ),
        ];
        for (expected_method, status, body) in steps {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let (headers, _) = read_http(&mut socket).await;
            let line = headers.lines().next().unwrap();
            if line.starts_with("POST ") {
                posts_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            assert!(
                line.starts_with(expected_method),
                "unexpected {line}, expected {expected_method}"
            );
            let payload = body.to_string();
            let wire = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(wire.as_bytes()).await.unwrap();
        }
    });

    // 1. 401 on Phase 2 POST must invalidate token and return Authentication after ONE POST!
    let prepared = graph
        .prepare_share_link(
            &scope(),
            WORK_TENANT,
            &ShareLinkParams {
                confirmation: confirmation.clone(),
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
        "PreparedShareLink::dispatch must never send an unfenced second POST on 401"
    );
    assert_eq!(invalidations.load(std::sync::atomic::Ordering::SeqCst), 1);

    // 2. Untrusted or oversized 2xx receipt webUrl must return ShareError::Uncertain!
    for label in ["untrusted-host", "oversized-url"] {
        let res = graph
            .create_share_link(
                &scope(),
                WORK_TENANT,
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
            matches!(res, Err(ShareError::Uncertain)),
            "{label}: 2xx receipt with invalid URL must be Uncertain, got {res:?}"
        );
    }
    server.await.unwrap();
}

#[tokio::test]
async fn raw_url_restrictions_reject_whitespace_controls_backslashes_and_encoded_expansion() {
    let cancel = CancellationToken::new();
    let encoded_oversized_sharepoint = format!(
        "https://contoso.sharepoint.com/sites/team/{}",
        "ä".repeat(700)
    );
    let encoded_oversized_short = format!("https://1drv.ms/u/s!{}", "ä".repeat(700));
    assert!(
        encoded_oversized_sharepoint.len() <= 2048 && encoded_oversized_short.len() <= 2048,
        "raw UTF-8 strings fit <= 2048 before percent-encoding expansion"
    );

    let bad_inquiry_urls = [
        (
            "surrounding-whitespace",
            " https://contoso.sharepoint.com/sites/team/Report.docx ".to_owned(),
        ),
        (
            "embedded-tab-newline",
            "https://contoso.sharepoint.com/sites/team/Re\tport\n.docx".to_owned(),
        ),
        (
            "backslash-separator",
            "https://contoso.sharepoint.com\\sites\\team\\Report.docx".to_owned(),
        ),
        ("percent-encoded-over-2048", encoded_oversized_sharepoint),
    ];
    let bad_receipt_urls = [
        (
            "surrounding-whitespace",
            " https://1drv.ms/u/s!Space ".to_owned(),
        ),
        (
            "embedded-tab-newline",
            "https://1drv.ms/u/s!Tab\tLine\n".to_owned(),
        ),
        (
            "backslash-separator",
            "https://1drv.ms\\u\\s!Backslash".to_owned(),
        ),
        ("percent-encoded-over-2048", encoded_oversized_short),
    ];

    let valid_item = json!({
        "id": "item-1",
        "name": "Report.docx",
        "webUrl": "https://contoso.sharepoint.com/sites/team/Report.docx",
        "parentReference": {"driveId": "drive-1", "id": "root"},
        "sharepointIds": {"tenantId": WORK_TENANT},
        "eTag": "\"etag-1\"",
        "file": {}
    });
    let confirmation = ShareConfirmation {
        collection: "drive-1".into(),
        item_id: "item-1".into(),
        revision: Some("\"etag-1\"".into()),
        kind: ShareTargetKind::File,
    };

    let mut steps = Vec::new();
    for (_, bad_url) in &bad_inquiry_urls {
        steps.push((
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            json!({
                "id": "item-1",
                "name": "Report.docx",
                "webUrl": bad_url,
                "parentReference": {"driveId": "drive-1", "id": "root"},
                "sharepointIds": {"tenantId": WORK_TENANT},
                "eTag": "\"etag-1\"",
                "file": {}
            }),
            None,
        ));
    }
    for (_, bad_url) in &bad_receipt_urls {
        steps.push((
            "GET",
            "/v1.0/drives/drive-1/items/item-1?",
            200,
            valid_item.clone(),
            None,
        ));
        steps.push((
            "POST",
            "/v1.0/drives/drive-1/items/item-1/createLink",
            201,
            json!({"link": {"webUrl": bad_url, "type": "view", "scope": "anonymous"}}),
            None,
        ));
    }

    let (graph, server) = graph_fixture(steps).await;

    for (label, _) in &bad_inquiry_urls {
        let res = graph
            .item_sharing(&scope(), "item-1", WORK_TENANT, &cancel)
            .await;
        assert!(
            matches!(res, Err(ShareError::UntrustedUrl)),
            "inquiry {label} must fail raw URL precheck with UntrustedUrl, got {res:?}"
        );
    }

    for (label, _) in &bad_receipt_urls {
        let res = graph
            .create_share_link(
                &scope(),
                WORK_TENANT,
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
            matches!(res, Err(ShareError::Uncertain)),
            "2xx receipt {label} must fail raw URL precheck with Uncertain, got {res:?}"
        );
    }

    server.await.unwrap();
}
