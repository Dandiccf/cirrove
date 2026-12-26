//! Loopback only. Unexpected requests fail even if the client ignores their result.
#![allow(clippy::unwrap_used)]

use super::*;
use cirrove_core::DirectRole;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const TENANT: &str = "11111111-1111-4111-8111-111111111111";
const PERSONAL: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
const A: &str = "22222222-2222-4222-8222-222222222222";
const B: &str = "33333333-3333-4333-8333-333333333333";
const OTHER: &str = "44444444-4444-4444-8444-444444444444";

fn item() -> Value {
    json!({"id":"file","parentReference":{"driveId":"drive"},"sharepointIds":{"tenantId":TENANT}})
}

fn grant(id: &str, role: &str) -> Value {
    json!({"roles":[role],"grantedToV2":{"group":{"id":id,"tenantId":TENANT}}})
}

async fn diagnose(tenant: &str, replies: Vec<Value>, submitted: &[&str]) -> DirectRole {
    diagnose_grant(tenant, replies, submitted).await.role
}

async fn diagnose_grant(
    tenant: &str,
    replies: Vec<Value>,
    submitted: &[&str],
) -> cirrove_core::GroupGrant {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let scope = Scope {
        account: "fixture".into(),
        provider: "onedrive".into(),
        collection: "drive".into(),
    };
    let graph = OneDrive::build(
        scope.account.clone(),
        Arc::new(StaticToken(SecretString::from("fixture"))),
        Url::parse(&base).unwrap(),
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let valid_through = std::time::SystemTime::now() + Duration::from_secs(60);
    let query = graph.diagnose_group_role(&scope, "file", tenant, valid_through, &cancel);
    let mut replies = replies
        .into_iter()
        .enumerate()
        .map(|(step, body)| (step, 200, body));
    let result = tokio::select! {
        result = query => result,
        _ = serve(listener, &graph.endpoint, &mut replies, submitted) => unreachable!(),
        _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("inquiry stalled"),
    };
    assert_eq!(replies.len(), 0, "missing expected Graph request");
    result.unwrap_or_default()
}

async fn serve(
    listener: TcpListener,
    endpoint: &Url,
    replies: &mut impl Iterator<Item = (usize, u16, Value)>,
    submitted: &[&str],
) {
    loop {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (step, status, reply) = replies.next().expect("unexpected Graph request");
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            assert!(bytes.len() < 8192);
            bytes.push(socket.read_u8().await.unwrap());
        }
        let headers = std::str::from_utf8(&bytes).unwrap();
        let request = headers.lines().next().unwrap();
        match step {
            0 => {
                assert!(request.starts_with("GET /v1.0/drives/drive/items/file?"));
                let path = request.split_whitespace().nth(1).unwrap();
                let url = endpoint.join(path).unwrap();
                assert!(url.query_pairs().any(|(key, value)| {
                    key == "$select" && value == "id,parentReference,sharepointIds"
                }));
            }
            1 => assert!(request.starts_with("GET /v1.0/drives/drive/items/file/permissions?")),
            2..=6 => {
                assert!(request.starts_with("POST /v1.0/me/checkMemberGroups "));
                let size = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .unwrap()
                    .1
                    .trim()
                    .parse::<usize>()
                    .unwrap();
                assert!(size <= 4096);
                let mut body = vec![0; size];
                socket.read_exact(&mut body).await.unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body.as_object().unwrap().len(), 1);
                let mut ids: Vec<_> = body["groupIds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect();
                ids.sort_unstable();
                assert!(Some(ids.as_slice()) == submitted.chunks(20).nth(step - 2));
            }
            _ => panic!("too many requests"),
        }
        let body = reply.to_string();
        let response = format!(
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    }
}

#[tokio::test]
async fn group_role_uses_only_confirmed_memberships_and_deduplicates_ids() {
    let mut write = grant(A, "write");
    write["grantedTo"] = json!({"group":{"id":A,"tenantId":TENANT}});
    let mut conflicting = grant(A, "owner");
    conflicting["grantedTo"] = json!({"group":{"id":A,"tenantId":OTHER}});
    let grants = json!({"value":[grant(B,"owner"),grant(A,"read"),write,conflicting]});
    let replies = vec![item(), grants, json!({"value":[A]})];
    assert_eq!(diagnose(TENANT, replies, &[A, B]).await, DirectRole::Write);
}

#[tokio::test]
async fn group_role_stops_before_permissions_for_personal_or_unbound_targets() {
    assert_eq!(diagnose(PERSONAL, vec![], &[]).await, DirectRole::Unknown);
    for (field, value) in [
        ("id", json!("other")),
        ("parentReference", json!({"driveId":"different"})),
        ("sharepointIds", json!({"tenantId":OTHER})),
        ("sharepointIds", json!({})),
    ] {
        let mut target = item();
        target[field] = value;
        assert_eq!(
            diagnose(TENANT, vec![target], &[]).await,
            DirectRole::Unknown
        );
    }
}

#[tokio::test]
async fn group_role_rejects_missing_or_unsolicited_membership_ids() {
    for response in [
        json!({}),
        json!({"value":[]}),
        json!({"value":[OTHER]}),
        json!({"value":[A,OTHER]}),
    ] {
        let grants = json!({"value":[grant(A,"write")]});
        let replies = vec![item(), grants, response];
        assert_eq!(diagnose(TENANT, replies, &[A]).await, DirectRole::Unknown);
    }
}

#[tokio::test]
async fn group_role_skips_unrelated_or_inapplicable_grants_without_posting() {
    let mut foreign = grant(B, "owner");
    foreign["grantedToV2"]["group"]["tenantId"] = json!(OTHER);
    let mut grants = vec![foreign, grant("not-an-object-id", "write")];
    for field in ["grantedToV2", "grantedTo"] {
        for kind in [
            "user",
            "siteUser",
            "application",
            "device",
            "siteGroup",
            "sharePointGroup",
        ] {
            let mut mixed = grant(A, "owner");
            mixed[field] = json!({"group":{"id":A}, (kind):{"id":B}});
            grants.push(mixed);
        }
    }
    for kind in ["siteGroup", "sharePointGroup", "user"] {
        grants.push(json!({"roles":["write"],"grantedToV2":{(kind):{"id":A}}}));
    }
    for (field, value) in [
        ("grantedToIdentitiesV2", json!([{"user":{"id":A}}])),
        ("grantedToIdentities", json!([{"user":{"id":B}}])),
        ("link", json!({})),
        ("invitation", json!({})),
        ("expirationDateTime", json!("2000-01-01T00:00:00Z")),
    ] {
        let mut excluded = grant(A, "write");
        excluded[field] = value;
        grants.push(excluded);
    }
    let replies = vec![item(), json!({"value":grants})];
    assert_eq!(diagnose(TENANT, replies, &[]).await, DirectRole::Unknown);
}

#[tokio::test]
async fn group_role_requires_every_batch_and_validates_membership_per_request() {
    let ids: Vec<_> = (1..=101)
        .map(|i| format!("55555555-5555-4555-8555-{i:012}"))
        .collect();
    let mut grants: Vec<_> = ids.iter().map(|id| grant(id, "read")).collect();
    grants[20] = grant(&ids[20], "write");
    grants[99] = grant(&ids[99], "owner");
    let expected: Vec<_> = ids.iter().map(String::as_str).collect();
    for (count, role) in [
        (20, DirectRole::Read),
        (21, DirectRole::Write),
        (100, DirectRole::Owner),
    ] {
        let mut replies = vec![item(), json!({"value":&grants[..count]})];
        for chunk in ids[..count].chunks(20) {
            replies.push(json!({"value":[chunk.last().unwrap()]}));
        }
        assert_eq!(diagnose(TENANT, replies, &expected[..count]).await, role);
    }
    // Never use a confirmed first batch if the last response is incomplete,
    // duplicated, or contains an ID belonging to a different batch.
    for last in [
        json!({}),
        json!({"value":[ids[0]]}),
        json!({"value":[ids[20],ids[20]]}),
        json!({"value":[ids[20]],"@odata.nextLink":"more"}),
    ] {
        let replies = vec![
            item(),
            json!({"value":&grants[..21]}),
            json!({"value":[ids[1]]}),
            last,
        ];
        assert_eq!(
            diagnose(TENANT, replies, &expected[..21]).await,
            DirectRole::Unknown
        );
    }
    let replies = vec![item(), json!({"value":grants})];
    assert_eq!(diagnose(TENANT, replies, &[]).await, DirectRole::Unknown);
}

#[tokio::test]
async fn incomplete_membership_result_cannot_establish_a_group_role() {
    let replies = vec![
        item(),
        json!({"value":[grant(A,"owner")]}),
        json!({"value":[A],"@odata.nextLink":"more"}),
    ];
    assert_eq!(diagnose(TENANT, replies, &[A]).await, DirectRole::Unknown);
}

#[tokio::test]
async fn group_role_excludes_grants_that_expire_during_the_inquiry_window() {
    // Use a minute-long test window to avoid a timing-sensitive sleep.
    let mut temporary = grant(A, "owner");
    temporary["expirationDateTime"] =
        json!((chrono::Utc::now() + chrono::Duration::seconds(30)).to_rfc3339());
    let only_temporary = vec![item(), json!({"value":[temporary]})];
    assert_eq!(
        diagnose(TENANT, only_temporary, &[]).await,
        DirectRole::Unknown
    );
    let replies = vec![
        item(),
        json!({"value":[temporary,grant(A,"read")]}),
        json!({"value":[A]}),
    ];
    assert_eq!(diagnose(TENANT, replies, &[A]).await, DirectRole::Read);
}

#[tokio::test]
async fn group_deadline_uses_only_the_longest_confirmed_winning_role() {
    let mut first = grant(A, "write");
    first["expirationDateTime"] = json!("2099-01-01T00:00:00Z");
    let mut second = grant(B, "write");
    second["expirationDateTime"] = json!("2100-01-01T00:00:00.1234567Z");
    let grants = json!({"value":[first, second, grant(A, "read"), grant(OTHER, "write")]});
    for members in [vec![A, B], vec![B, A]] {
        let replies = vec![item(), grants.clone(), json!({"value":members})];
        let result = diagnose_grant(TENANT, replies, &[A, B, OTHER]).await;
        assert_eq!(result.role, DirectRole::Write);
        assert_eq!(result.expires_ms, Some(4102444800123));
    }
}

#[tokio::test]
async fn membership_respects_cooldown_started_during_token_refresh() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Refresh(Arc<tokio::sync::Mutex<Option<Instant>>>, AtomicUsize);
    #[async_trait]
    impl TokenSource for Refresh {
        async fn access_token(&self) -> Result<SecretString, ProviderError> {
            if self.1.fetch_add(1, Ordering::Relaxed) == 2 {
                *self.0.lock().await = Some(Instant::now() + Duration::from_secs(60));
            }
            Ok(SecretString::from("fixture"))
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let scope = Scope {
        account: "fixture".into(),
        provider: "onedrive".into(),
        collection: "drive".into(),
    };
    let mut graph = OneDrive::build(
        scope.account.clone(),
        Arc::new(StaticToken(SecretString::from("fixture"))),
        Url::parse(&format!("http://{}/v1.0/", listener.local_addr().unwrap())).unwrap(),
    )
    .unwrap();
    graph.tokens = Arc::new(Refresh(graph.cooldown.clone(), AtomicUsize::new(0)));
    let mut replies = [item(), json!({"value":[grant(A,"read")]})]
        .into_iter()
        .enumerate()
        .map(|(step, body)| (step, 200, body));
    let cancel = CancellationToken::new();
    tokio::select! {
        result = graph.diagnose_group_role(&scope,"file",TENANT,std::time::SystemTime::now(),&cancel) => assert!(matches!(result, Err(ProviderError::Throttled(_)))),
        _ = serve(listener,&graph.endpoint,&mut replies,&[]) => unreachable!(),
    }
    assert!(replies.next().is_none());
}

#[tokio::test]
async fn membership_refreshes_once_only_after_unauthorized() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[derive(Default)]
    struct Tokens {
        invalidations: AtomicUsize,
        renewed_reads: AtomicUsize,
    }
    #[async_trait]
    impl TokenSource for Tokens {
        async fn access_token(&self) -> Result<SecretString, ProviderError> {
            if self.invalidations.load(Ordering::Relaxed) == 0 {
                return Ok(SecretString::from("first"));
            }
            self.renewed_reads.fetch_add(1, Ordering::Relaxed);
            Ok(SecretString::from("renewed"))
        }

        async fn invalidate(&self, rejected: &SecretString) {
            assert!(rejected.expose_secret() == "first");
            self.invalidations.fetch_add(1, Ordering::Relaxed);
        }
    }
    for (first, retry) in [
        (401, Some(200)),
        (401, Some(401)),
        (403, None),
        (429, None),
        (503, None),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let scope = Scope {
            account: "fixture".into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        };
        let tokens = Arc::new(Tokens::default());
        let graph = OneDrive::build(
            scope.account.clone(),
            tokens.clone(),
            Url::parse(&format!("http://{}/v1.0/", listener.local_addr().unwrap())).unwrap(),
        )
        .unwrap();
        let mut replies = vec![
            (0, 200, item()),
            (1, 200, json!({"value":[grant(A,"read"),grant(B,"write")]})),
            (2, first, json!({})),
        ];
        if let Some(status) = retry {
            replies.push((2, status, json!({"value":[A]})));
        }
        let mut replies = replies.into_iter();
        let cancel = CancellationToken::new();
        let result = tokio::select! {
            result = graph.diagnose_group_role(&scope, "file", TENANT, SystemTime::now(), &cancel) => result,
            _ = serve(listener, &graph.endpoint, &mut replies, &[A, B]) => unreachable!(),
        };
        assert_eq!(replies.len(), 0, "missing expected membership request");
        let refreshes = usize::from(retry.is_some());
        assert_eq!(tokens.invalidations.load(Ordering::Relaxed), refreshes);
        assert_eq!(tokens.renewed_reads.load(Ordering::Relaxed), refreshes);
        match retry.unwrap_or(first) {
            200 => assert_eq!(result.unwrap().role, DirectRole::Read),
            401 => assert!(matches!(result, Err(ProviderError::Authentication))),
            403 => assert!(matches!(result, Err(ProviderError::Permission))),
            429 | 503 => assert!(matches!(result, Err(ProviderError::Throttled(_)))),
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn listing_distinguishes_empty_and_site_group_entries() {
    for (entries, empty, site_groups) in [
        (json!([]), true, false),
        (
            json!([{"roles":["owner"],"grantedToV2":{"siteGroup":{"id":"1"}},"grantedTo":{"user":{"id":"me"}}}]),
            false,
            true,
        ),
        (
            json!([{"roles":["write"],"grantedTo":{"sharePointGroup":{"id":"1"}}}]),
            false,
            true,
        ),
        (
            json!([{"roles":["read"],"link":{"type":"view"}}]),
            false,
            false,
        ),
        (
            json!([{"roles":["read"],"expirationDateTime":"2000-01-01T00:00:00Z"}]),
            false,
            false,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let scope = Scope {
            account: "fixture".into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        };
        let graph = OneDrive::build(
            scope.account.clone(),
            Arc::new(StaticToken(SecretString::from("fixture"))),
            Url::parse(&format!("http://{}/v1.0/", listener.local_addr().unwrap())).unwrap(),
        )
        .unwrap();
        let mut replies = [(1, 200, json!({"value":entries}))].into_iter();
        let cancel = CancellationToken::new();
        let (direct, membership) = tokio::select! {
            result=graph.item_roles_with_groups(&scope,"file","me",TENANT,SystemTime::now(),&cancel)=>result.unwrap(),
            _=serve(listener,&graph.endpoint,&mut replies,&[])=>unreachable!(),
            _=tokio::time::sleep(Duration::from_secs(5))=>panic!("inquiry stalled"),
        };
        assert_eq!(direct.role, DirectRole::Unknown);
        assert!(membership.is_none());
        let pages = serde_json::to_value(direct.permission_pages).unwrap();
        assert_eq!(
            pages.get("site_groups"),
            site_groups.then_some(&Value::Bool(true))
        );
        assert_eq!(pages.get("empty"), empty.then_some(&Value::Bool(true)));
    }
}

#[tokio::test]
async fn combined_lookup_keeps_direct_read_and_discards_partial_group_results() {
    let ids: Vec<_> = (1..=21)
        .map(|id| format!("55555555-5555-4555-8555-{id:012}"))
        .collect();
    let expected: Vec<_> = ids.iter().map(String::as_str).collect();
    let mut grants: Vec<_> = ids.iter().map(|id| grant(id, "write")).collect();
    grants.push(json!({"roles":["read"],"grantedToV2":{"user":{"id":"me"}}}));
    for status in [200, 401, 403, 429, 503] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let scope = Scope {
            account: "fixture".into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        };
        let graph = OneDrive::build(
            scope.account.clone(),
            Arc::new(StaticToken(SecretString::from("fixture"))),
            Url::parse(&format!("http://{}/v1.0/", listener.local_addr().unwrap())).unwrap(),
        )
        .unwrap();
        let mut replies = [
            (1, 200, json!({"value":grants})),
            (0, 200, item()),
            (2, 401, json!({})),
            (2, 200, json!({"value":[ids[0]]})),
            (3, status, json!({"value":[]})),
        ]
        .into_iter();
        let cancel = CancellationToken::new();
        let query = async {
            let (direct, membership) = graph
                .item_roles_with_groups(&scope, "file", "me", TENANT, SystemTime::now(), &cancel)
                .await
                .unwrap();
            let result = membership.unwrap().await;
            assert_eq!(direct.role, DirectRole::Read);
            match status {
                200 => assert_eq!(result.unwrap().role, DirectRole::Write),
                401 => assert!(matches!(result, Err(ProviderError::Authentication))),
                403 => assert!(matches!(result, Err(ProviderError::Permission))),
                429 | 503 => assert!(matches!(result, Err(ProviderError::Throttled(_)))),
                _ => unreachable!(),
            }
        };
        tokio::select! {
            _ = query => (),
            _ = serve(listener,&graph.endpoint,&mut replies,&expected) => unreachable!(),
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("inquiry stalled"),
        }
        assert_eq!(replies.len(), 0);
    }
}

#[tokio::test]
async fn repeated_permission_id_stops_group_lookup_before_membership_submission() {
    let mut first = grant(A, "write");
    let mut second = grant(B, "read");
    first["id"] = json!("permission");
    second["id"] = json!("permission");
    let replies = vec![item(), json!({"value":[first, second]})];
    assert_eq!(diagnose(TENANT, replies, &[]).await, DirectRole::Unknown);
}

#[tokio::test]
async fn sharepoint_security_group_requires_matching_claim_legacy_id_and_membership() {
    let grant = json!({
        "roles":["write"],
        "grantedToV2":{"group":{"id":A},"siteUser":{"id":"27","loginName":format!("c:0t.c|tenant|{A}")}},
        "grantedTo":{"user":{"id":A}}
    });
    for (members, expected) in [(vec![A], DirectRole::Write), (vec![], DirectRole::Unknown)] {
        let replies = vec![item(), json!({"value":[grant]}), json!({"value":members})];
        assert_eq!(diagnose(TENANT, replies, &[A]).await, expected);
    }
    for (pointer, value) in [
        ("/grantedTo/user/id", json!(B)),
        (
            "/grantedToV2/siteUser/loginName",
            json!(format!("c:0t.c|tenant|{B}")),
        ),
        ("/grantedToV2/siteUser/id", json!(A)),
        ("/grantedTo", json!({"user":{"id":A,"tenantId":OTHER}})),
        ("/grantedTo", json!({"user":{"id":A},"group":{"id":A}})),
        ("/grantedToV2/group", json!({"id":A,"tenantId":OTHER})),
    ] {
        let mut bad = grant.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        let replies = vec![item(), json!({"value":[bad]})];
        assert_eq!(diagnose(TENANT, replies, &[]).await, DirectRole::Unknown);
    }
}

#[tokio::test]
async fn inheritance_follows_only_the_confirmed_group_role_and_its_expiry() {
    for (role, end, member, expected) in [
        ("read", None, true, false),
        ("write", Some("2099-01-01T00:00:00Z"), true, false),
        ("write", None, false, false),
        ("write", None, true, true),
    ] {
        let mut inherited = grant(B, role);
        inherited["inheritedFrom"] = json!({"id":"parent","driveId":"drive"});
        if let Some(end) = end {
            inherited["expirationDateTime"] = json!(end);
        }
        let members = if member { vec![A, B] } else { vec![A] };
        let replies = vec![
            item(),
            json!({"value":[grant(A,"write"), inherited]}),
            json!({"value":members}),
        ];
        let result = diagnose_grant(TENANT, replies, &[A, B]).await;
        assert_eq!(result.role, DirectRole::Write);
        assert_eq!(result.expires_ms, None);
        assert_eq!(result.inheritance_reported, expected);
    }
}
