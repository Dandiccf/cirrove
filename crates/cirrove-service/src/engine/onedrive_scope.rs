//! Exercise the real Graph decoder and per-account store without browser or keyring.
#![allow(clippy::unwrap_used)]
use super::*;
use cirrove_onedrive::OneDrive;
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn receive_request(listener: &tokio::net::TcpListener) -> (tokio::net::TcpStream, Vec<u8>) {
    let (mut socket, _) =
        tokio::time::timeout(std::time::Duration::from_secs(8), listener.accept())
            .await
            .unwrap()
            .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        assert!(request.len() < 8192);
        request.push(socket.read_u8().await.unwrap());
    }
    (socket, request)
}

fn access_request(item: &str) -> String {
    let (item, expand) = match item.strip_suffix("?plain") {
        Some(id) => (id, ""),
        None => (
            item,
            "&%24expand=listItem%28%24select%3Did%2CsharepointIds%3B%24expand%3Dfields%28%24select%3DFileLeafRef%2CPermMask%29%29",
        ),
    };
    format!(
        "GET /v1.0/drives/{item}?%24select=id%2Cname%2CparentReference%2CeTag%2Cfile%2Cfolder%2Cpackage%2CremoteItem%2Cdeleted%2Cpublication%2CsharepointIds%2Croot%2Csize%2CpendingOperations{expand} "
    )
}

async fn engine(
    state: &Path,
    label: &str,
    responses: Vec<(&'static str, u16, &'static str)>,
) -> (Arc<Engine>, tokio::task::JoinHandle<()>) {
    engine_with_access(state, label, responses, cirrove_auth::AccessMode::ReadOnly).await
}

pub(crate) async fn engine_with_access(
    state: &Path,
    label: &str,
    responses: Vec<(&'static str, u16, &'static str)>,
    access: cirrove_auth::AccessMode,
) -> (Arc<Engine>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let mut account = discovery::fixture_account(state.join(label));
    account.access = access;
    // Leave room for an offline reservation above the streaming headroom.
    account.cache_bytes = 64 * 1024 * 1024;
    account.id = uuid::Uuid::new_v4().to_string();
    account.label = label.into();
    account.identity.graph_user_id = label.into();
    account.credential_id = uuid::Uuid::new_v4().to_string();
    let graph = OneDrive::synthetic_loopback(account.id.clone(), &endpoint)
        .unwrap()
        .with_checkout_identity(&account.identity.graph_user_id, &account.identity.tenant_id);
    let server = tokio::spawn(async move {
        let mut responses = responses.into_iter();
        while let Some((path, status, body)) = responses.next() {
            let (mut socket, request) = receive_request(&listener).await;
            if let Some(first) = path.strip_suffix("?pair") {
                // Both GETs must arrive before either response. The network
                // can deliver the requests in either order.
                let (second, other_status, other_body) = responses.next().unwrap();
                let (other, other_request) = receive_request(&listener).await;
                let mut pending = [(socket, request), (other, other_request)];
                let matches =
                    |request: &[u8], id: &str| request.starts_with(access_request(id).as_bytes());
                if !matches(&pending[0].1, first) {
                    pending.swap(0, 1);
                }
                // For a denied ancestor, leave the sibling request unanswered.
                // The client must cancel it without waiting for the deadline.
                let mut stalled = None;
                for ((mut client, request), (id, code, body)) in pending
                    .into_iter()
                    .zip([(first, status, body), (second, other_status, other_body)])
                {
                    assert!(matches(&request, id));
                    if id == first && other_status == 403 {
                        stalled = Some(client);
                        continue;
                    }
                    let response = format!(
                        "HTTP/1.1 {code} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    client.write_all(response.as_bytes()).await.unwrap();
                }
                if let Some(mut client) = stalled {
                    let closed = tokio::time::timeout(
                        std::time::Duration::from_secs(8),
                        client.read(&mut [0]),
                    )
                    .await
                    .unwrap();
                    assert!(matches!(closed, Ok(0) | Err(_)));
                }
                continue;
            }
            let suffix = if path.ends_with('?') { "" } else { " " };
            let headers = if let Some(item) = path.strip_suffix("?access") {
                assert!(request.starts_with(access_request(item).as_bytes()));
                ""
            } else if path == "me/checkMemberGroups" {
                assert!(request.starts_with(b"POST /v1.0/me/checkMemberGroups "));
                let len = std::str::from_utf8(&request)
                    .ok()
                    .unwrap()
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .unwrap()
                    .1
                    .trim()
                    .parse::<usize>()
                    .unwrap();
                assert!(len <= 4096);
                let mut payload = vec![0; len];
                socket.read_exact(&mut payload).await.unwrap();
                assert!(
                    serde_json::from_slice::<serde_json::Value>(&payload).unwrap()
                        == serde_json::json!({"groupIds":["88888888-0000-4000-8000-000000000001"]})
                );
                ""
            } else if status == 206 {
                assert!(request.starts_with(format!("GET /v1.0/{path} ").as_bytes()));
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                assert!(!request.contains("authorization:"));
                assert!(request.lines().any(|line| line == "range: bytes=0-4"));
                "Content-Range: bytes 0-4/5\r\n"
            } else {
                assert!(request.starts_with(format!("GET /v1.0/drives/{path}{suffix}").as_bytes()));
                ""
            };
            let body = body.replace("BASE", &endpoint);
            let response = format!(
                "HTTP/1.1 {status} Test\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (
        Engine::new(account, Arc::new(graph), state.to_owned())
            .await
            .unwrap(),
        server,
    )
}

#[tokio::test]
async fn simultaneous_accounts_keep_identical_drive_and_item_ids_separate() {
    let temp = tempfile::tempdir().unwrap();
    let path = "primary/items/same";
    let (a, first) = engine(
        temp.path(),
        "first",
        vec![(
            path,
            200,
            r#"{"id":"same","name":"north","file":{},"size":0}"#,
        )],
    )
    .await;
    let (b, second) = engine(
        temp.path(),
        "second",
        vec![(
            path,
            200,
            r#"{"id":"same","name":"south","file":{},"size":0}"#,
        )],
    )
    .await;
    let left = a.scope("primary");
    let right = b.scope("primary");
    let (north, south) = tokio::join!(a.node(&left, "same"), b.node(&right, "same"));
    first.await.unwrap();
    second.await.unwrap();
    assert_eq!(north.unwrap().name, "north");
    let south = south.unwrap();
    assert_eq!(south.name, "south");
    assert_eq!(a.node(&left, "same").await.unwrap().name, "north");
    assert_eq!(b.node(&right, "same").await.unwrap().name, "south");
    // Even a misplaced row cannot bypass the adapter's account guard on a cache hit.
    let mut store = Store::open(&a.db).unwrap();
    let ticket = store.node_observation(&right, "same").unwrap();
    store.publish_node(&ticket, &south).unwrap();
    assert!(matches!(
        a.node(&right, "same").await,
        Err(ProviderError::Protocol(_))
    ));
    a.stop().await;
    b.stop().await;
}

#[tokio::test]
async fn filtered_linked_feed_does_not_hide_a_shared_folder_on_first_open() {
    let temp = tempfile::tempdir().unwrap();
    let primary = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"link","name":"team","parentReference":{"id":"root"},"remoteItem":{
        "id":"folder","folder":{},"parentReference":{"driveId":"shared"}}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let shared = r#"{"value":[{"id":"shared-root","name":"Root","folder":{}}],
        "@odata.deltaLink":"BASEdrives/shared/root/delta?step=2"}"#;
    let folder = r#"{"id":"folder","name":"team","folder":{},"parentReference":{"driveId":"shared","id":"private"}}"#;
    let children = r#"{"value":[{"id":"report","name":"report.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"}}]}"#;
    let (engine, server) = engine(
        temp.path(),
        "filtered",
        vec![
            ("primary/root/delta", 200, primary),
            ("shared/root/delta", 200, shared),
            ("shared/items/folder", 200, folder),
            ("shared/items/folder/children", 200, children),
        ],
    )
    .await;
    for collection in ["primary", "shared"] {
        crate::refresh(
            engine.provider.as_ref(),
            &engine.scope(collection),
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();
    }
    let request = crate::PinRequest {
        path: Some("team/report.txt".into()),
        ..Default::default()
    };
    let (scope, node) = engine.resolve_request(&request).await.unwrap();
    assert_eq!(scope, engine.scope("shared"));
    assert_eq!(node.id, "report");
    server.await.unwrap();
    assert_eq!(engine.children(&scope, "folder").await.unwrap(), vec![node]);
}

#[tokio::test]
async fn folder_only_share_lists_children_after_a_denied_drive_feed() {
    let temp = tempfile::tempdir().unwrap();
    let primary = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"link","name":"team","parentReference":{"id":"root"},"remoteItem":{
        "id":"folder","folder":{},"parentReference":{"driveId":"shared"}}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let folder = r#"{"id":"folder","name":"team","folder":{},"parentReference":{"driveId":"shared","id":"shared-root"}}"#;
    let children = r#"{"value":[{"id":"report","name":"report.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"}},
        {"id":"restricted","name":"restricted.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"}},
        {"id":"unopened","name":"unopened.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"}},
        {"id":"witness","name":"witness.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"}}]}"#;
    let witness = r#"{"id":"witness","name":"witness.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"},"@microsoft.graph.downloadUrl":"BASEwitness-content"}"#;
    let report = r#"{"id":"report","name":"report.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"},"@microsoft.graph.downloadUrl":"BASEreport-content"}"#;
    let restricted = r#"{"id":"restricted","name":"restricted.txt","file":{},"size":5,"eTag":"original",
        "parentReference":{"driveId":"shared","id":"folder"},"@microsoft.graph.downloadUrl":"BASErestricted-content"}"#;
    let (engine, server) = engine(
        temp.path(),
        "share",
        vec![
            ("primary/root/delta", 200, primary),
            ("shared/root/delta", 403, "{}"),
            ("shared/items/shared-root/children", 403, "{}"),
            ("shared/items/folder", 200, folder),
            ("shared/items/folder/children", 200, children),
            ("shared/items/report", 200, report),
            ("report-content", 206, "saved"),
            ("shared/items/report", 200, report),
            ("shared/items/restricted", 200, restricted),
            ("restricted-content", 206, "never"),
            ("shared/items/restricted", 403, "{}"),
            ("shared/items/report", 403, "{}"),
            ("shared/items/unopened", 403, "{}"),
            ("shared/items/witness", 200, witness),
            ("witness-content", 206, "other"),
            ("shared/items/witness", 200, witness),
        ],
    )
    .await;
    crate::refresh(
        engine.provider.as_ref(),
        &engine.scope("primary"),
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    let scope = engine.scope("shared");
    assert!(matches!(
        engine.provider.changes(&scope, None, &engine.cancel).await,
        Err(ProviderError::Permission)
    ));
    // A denied delta alone would not demonstrate a denied root listing.
    assert!(matches!(
        engine.children(&scope, "shared-root").await,
        Err(ProviderError::Permission)
    ));
    let request = crate::PinRequest {
        path: Some("team/report.txt".into()),
        ..Default::default()
    };
    let (resolved, node) = engine.resolve_request(&request).await.unwrap();
    assert_eq!(resolved, scope);
    assert_eq!(node.id, "report");
    let files = engine.children(&scope, "folder").await.unwrap();
    assert_eq!(files.len(), 4);
    let paths = files
        .iter()
        .map(|file| format!("team/{}", file.name))
        .collect::<Vec<_>>();
    let residency = |states: Vec<crate::PathState>| {
        states
            .into_iter()
            .map(|state| {
                assert!(state.refusal.is_none() && state.pinned.is_none());
                assert_eq!(state.size, 5);
                state.resident
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        residency(engine.cached_path_states(&paths).await.unwrap()),
        [0; 4]
    );
    assert_eq!(files[0], node);
    let read = |file| {
        engine
            .cache
            .read(engine.provider.as_ref(), &scope, file, 0, 5, &engine.cancel)
    };
    assert_eq!(read(&node).await.unwrap(), b"saved");
    // The second file loses access after the content response, before validation.
    assert!(matches!(
        read(&files[1]).await,
        Err(ProviderError::Permission)
    ));
    assert!(matches!(
        engine.refresh_node(&scope, "report").await,
        Err(ProviderError::Permission)
    ));
    assert_eq!(
        residency(engine.cached_path_states(&paths).await.unwrap()),
        [5, 0, 0, 0]
    );
    assert_eq!(read(&node).await.unwrap(), b"saved");
    // No content request for the unopened file. The next permitted file
    // must still fetch its own bytes, even with the same ETag and size.
    assert!(matches!(
        read(&files[2]).await,
        Err(ProviderError::Permission)
    ));
    assert_eq!(read(&files[3]).await.unwrap(), b"other");
    server.await.unwrap();
    assert_eq!(
        residency(engine.cached_path_states(&paths).await.unwrap()),
        [5, 0, 0, 5]
    );
    // A denied refresh does not establish a deletion or a completed drive feed.
    let store = Store::open(&engine.db).unwrap();
    assert!(store.cursor(&scope).unwrap().is_none());
    assert!(store.cursor(&engine.scope("primary")).unwrap().is_some());
    assert_eq!(
        store.node(&scope, "report").unwrap(),
        Some(files[0].clone())
    );
    drop(store);
    // A denied refresh does not erase the previously downloaded version.
    // Reopen without a running HTTP endpoint to rule out an in-memory hit.
    let account = engine.account.clone();
    let graph = engine.provider.clone();
    engine.stop().await;
    drop(engine);
    let reopened = Engine::new(account, graph, temp.path().to_owned())
        .await
        .unwrap();
    let listed = reopened.children(&scope, "folder").await.unwrap();
    assert_eq!(listed, files);
    let read = |node| {
        reopened.cache.read(
            reopened.provider.as_ref(),
            &scope,
            node,
            0,
            5,
            &reopened.cancel,
        )
    };
    let (offline_scope, offline_file) = reopened.resolve_request(&request).await.unwrap();
    assert_eq!(offline_scope, scope);
    assert_eq!(offline_file, node);
    assert_eq!(read(&offline_file).await.unwrap(), b"saved");
    assert_eq!(
        residency(reopened.cached_path_states(&paths).await.unwrap()),
        [5, 0, 0, 5]
    );
    assert!(read(&listed[1]).await.is_err());
    assert!(read(&listed[2]).await.is_err());
    assert_eq!(read(&listed[3]).await.unwrap(), b"other");
    let mut newer = listed[0].clone();
    newer.etag = Some("later".into());
    assert!(read(&newer).await.is_err());
    reopened.stop().await;
}

#[tokio::test]
async fn shortcut_changes_keep_the_surviving_route_and_last_complete_cursor() {
    let temp = tempfile::tempdir().unwrap();
    let baseline = r#"{"value":[
        {"id":"root","name":"Root","folder":{}},
        {"id":"a","name":"First","parentReference":{"id":"root","driveId":"primary"},
         "remoteItem":{"id":"target","folder":{},"parentReference":{"driveId":"shared"}}},
        {"id":"b","name":"Second","parentReference":{"id":"root","driveId":"primary"},
         "remoteItem":{"id":"target","folder":{},"parentReference":{"driveId":"shared"}}}
    ],"@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let update = r#"{"value":[
        {"id":"a","deleted":{},"remoteItem":{}},
        {"id":"b","name":"Renamed","parentReference":{"id":"root","driveId":"primary"},
         "remoteItem":{"id":"target","folder":{},"parentReference":{"driveId":"shared"}}}
    ],"@odata.deltaLink":"BASEdrives/primary/root/delta?step=3"}"#;
    let invalid = r#"{"value":[{"id":"b","deleted":{},"parentReference":{"driveId":"shared"}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=4"}"#;
    let (engine, server) = engine(
        temp.path(),
        "links",
        vec![
            ("primary/root/delta", 200, baseline),
            ("primary/root/delta?step=2", 200, update),
            ("primary/root/delta?step=3", 200, invalid),
        ],
    )
    .await;
    let scope = engine.scope("primary");
    let refresh = || {
        crate::refresh(
            engine.provider.as_ref(),
            &scope,
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
    };
    refresh().await.unwrap();
    let store = Store::open(&engine.db).unwrap();
    let links = store.shortcuts_under(&scope, "root").unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].target, links[1].target);
    refresh().await.unwrap();
    let retained = store.shortcuts_under(&scope, "root").unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].name, "Renamed");
    assert_eq!(retained[0].target, links[0].target);
    let cursor = store.cursor(&scope).unwrap().unwrap();
    assert!(refresh().await.is_err());
    server.await.unwrap();
    assert_eq!(store.shortcuts_under(&scope, "root").unwrap(), retained);
    assert!(store.cursor(&scope).unwrap().as_ref() == Some(&cursor));
    engine.stop().await;
}

#[tokio::test]
async fn role_inquiry_follows_the_link_and_keeps_local_policy_separate() {
    let temp = tempfile::tempdir().unwrap();
    // Index via delta so foreground discovery does not start a parallel watcher.
    let baseline = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"link","name":"report","parentReference":{"id":"root"},"remoteItem":{
        "id":"target","file":{},"parentReference":{"driveId":"shared"}}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let target = r#"{"id":"target","name":"actual","file":{},"size":0,"eTag":"v1","parentReference":{"driveId":"shared"}}"#;
    let grants = r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"other"}}},
        {"roles":["write"],"grantedToV2":{"user":{"id":"reader"}},"inheritedFrom":{"id":"target","driveId":"primary"}}]}"#;
    let (engine, server) = engine(
        temp.path(),
        "reader",
        vec![
            ("primary/root/delta", 200, baseline),
            ("shared/items/target", 200, target),
            ("shared/items/target/permissions?", 200, grants),
            ("shared/items/target/retentionLabel", 404, "{}"),
            ("shared/items/target?access",200,target),
            ("primary/items/link?access",200,r#"{"id":"link","name":"report","parentReference":{"id":"root"},"remoteItem":{"id":"target","file":{},"parentReference":{"driveId":"shared"}}}"#),
            ("shared/items/target/permissions?", 403, "private detail"),
        ],
    )
    .await;
    crate::refresh(
        engine.provider.as_ref(),
        &engine.scope("primary"),
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    assert!(
        engine
            .inspect_item("../report", None, Default::default(), None)
            .await
            .is_err()
    );
    let reply = engine
        .inspect_item("report", None, Default::default(), None)
        .await
        .unwrap();
    assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
    assert!(reply.inheritance_reported);
    assert!(!reply.can_ask_to_destroy());
    assert!(!reply.writable_mount);
    assert!(reply.versioned_file);
    let error = engine
        .inspect_item("report", None, Default::default(), None)
        .await
        .err()
        .unwrap();
    assert!(!error.to_string().contains("private detail"));
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn permanent_delete_checks_the_current_role_even_after_a_write_grant() {
    let temp = tempfile::tempdir().unwrap();
    let root = r#"{"id":"root","name":"Root","folder":{}}"#;
    let children = r#"{"value":[{"id":"report","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"v1"}]}"#;
    let write = r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    let read = r#"{"value":[{"roles":["read"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    let policy = "primary/items/report/retentionLabel";
    let query = "primary/items/report/permissions?";
    let (engine, server) = engine(
        temp.path(),
        "user",
        vec![
            ("primary/items/root", 200, root),
            ("primary/items/root/children", 200, children),
            (query, 200, write),
            (policy, 404, "{}"),
            (
                "primary/items/report?access",
                200,
                r#"{"id":"report","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"v1"}"#,
            ),
            (query, 200, read),
            (query, 200, r#"{"value":[]}"#),
            (query, 403, "{}"),
            (query, 200, write),
            (
                policy,
                200,
                r#"{"retentionSettings":{"isDeleteAllowed":false}}"#,
            ),
            (query, 200, write),
            (policy, 403, "private response"),
            (query, 200, write),
            (policy, 404, "{}"),
            (
                "primary/items/report?access",
                200,
                r#"{"id":"report","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"v2"}"#,
            ),
            (query, 200, r#"{"value":[{"id":"grant","roles":["write"],"grantedToV2":{"user":{"id":"user"}}}],
                "@odata.nextLink":"BASEdrives/primary/items/report/permissions?page=2"}"#),
            ("primary/items/report/permissions?page=2", 200, r#"{"value":[{"id":"grant","roles":["read"],"grantedToV2":{"user":{"id":"user"}}}]}"#),
            // The grant vanishes after page one without any duplicate ID.
            (query, 200, r#"{"value":[{"id":"grant","roles":["write"],"grantedToV2":{"user":{"id":"user"}}}],
                "@odata.nextLink":"BASEdrives/primary/items/report/permissions?page=2"}"#),
            ("primary/items/report/permissions?page=2", 200, r#"{"value":[]}"#),
            (query, 200, r#"{"value":[]}"#),
            // Same permission, principal and role but a different inheriting
            // drive for the same parent ID. Stop before retention and dispatch.
            (query, 200, r#"{"value":[{"id":"grant","roles":["write"],"grantedToV2":{"user":{"id":"user"}},"inheritedFrom":{"id":"folder"}}],
                "@odata.nextLink":"BASEdrives/primary/items/report/permissions?page=2"}"#),
            ("primary/items/report/permissions?page=2", 200, r#"{"value":[]}"#),
            (query, 200, r#"{"value":[{"id":"grant","roles":["write"],"grantedToV2":{"user":{"id":"user"}},"inheritedFrom":{"id":"folder","driveId":"other"}}]}"#),
            (query, 200, write),
            (policy, 404, "{}"),
            (
                "primary/items/report?access",
                200,
                r#"{"id":"report","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"v1"}"#,
            ),
        ],
    )
    .await;
    let provider = super::deletion::Destroyer::able();
    let inquiry = engine
        .inspect_item("report", None, Default::default(), None)
        .await
        .unwrap();
    assert_eq!(inquiry.direct_role, cirrove_core::DirectRole::Write);
    let target = inquiry.target.as_ref().unwrap();
    let paths = ["report".into()];
    for i in 0..9 {
        let reply = engine
            .delete_with_target(
                &paths,
                &provider,
                Some((target, crate::item_access::check_deadline())),
            )
            .await;
        if i >= 6 {
            assert!(
                reply[0]
                    .refusal
                    .as_deref()
                    .unwrap()
                    .contains("no current direct OneDrive write role")
            );
        }
        if i == 3 || i == 4 {
            assert!(
                reply[0]
                    .refusal
                    .as_deref()
                    .unwrap()
                    .contains("retention policy")
            );
        }
        assert!(provider.asked().is_empty());
        assert!(!reply[0].removed && reply[0].refusal.is_some());
    }
    let expired = engine
        .delete_with_target(
            &paths,
            &provider,
            Some((target, tokio::time::Instant::now())),
        )
        .await;
    assert!(!expired[0].removed && provider.asked().is_empty());
    let deadline = crate::item_access::check_deadline();
    let reply = engine
        .delete_with_target(&paths, &provider, Some((target, deadline)))
        .await;
    assert_eq!(*provider.deadline.lock().unwrap(), Some(deadline));
    assert!(reply[0].removed);
    assert_eq!(provider.asked(), vec![("report".into(), Some("v1".into()))]);
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn writable_mount_keeps_shared_folder_role_separate_from_source_file() {
    let temp = tempfile::tempdir().unwrap();
    let baseline = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"source","name":"report","file":{},"size":0,"eTag":"v1","parentReference":{"id":"root"}},
        {"id":"restricted","name":"notice","file":{},"size":0,"eTag":"v2","parentReference":{"id":"root"}},
        {"id":"link","name":"team","parentReference":{"id":"root"},"remoteItem":{
        "id":"folder","folder":{},"parentReference":{"driveId":"shared"}}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let (engine, server) = engine_with_access(temp.path(), "user", vec![
        ("primary/root/delta", 200, baseline),
        ("primary/items/source/permissions?", 200, r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#),
        ("primary/items/source/retentionLabel", 404, "{}"),
        ("primary/items/source?access", 200, r#"{"id":"source","name":"report","file":{},"size":0,"eTag":"v1","parentReference":{"id":"root"}}"#),
        ("primary/items/restricted/permissions?", 200, r#"{"value":[{"id":"a","roles":["owner"],"grantedToV2":{"user":{"id":"other"}}}],"@odata.nextLink":"BASEdrives/primary/items/restricted/permissions?page=2"}"#),
        ("primary/items/restricted/permissions?page=2", 200, r#"{"value":[{"id":"b","roles":["read"],"grantedToV2":{"user":{"id":"user"}}}]}"#),
        ("primary/items/restricted/permissions?", 200, r#"{"value":[{"id":"b","roles":["read"],"grantedToV2":{"user":{"id":"user"}}},{"id":"a","roles":["owner"],"grantedToV2":{"user":{"id":"other"}}}]}"#),
        ("primary/items/restricted/retentionLabel", 404, "{}"),
        ("primary/items/restricted?access",200,r#"{"id":"restricted","name":"notice","file":{},"size":0,"eTag":"v2","parentReference":{"id":"root"}}"#),
        ("shared/items/folder", 200, r#"{"id":"folder","name":"team","folder":{},"parentReference":{"driveId":"shared"}}"#),
        ("shared/items/folder/permissions?", 200, r#"{"value":[{"roles":["read"],"grantedToV2":{"user":{"id":"user"}}}]}"#),
        ("shared/items/folder?access", 200, r#"{"id":"folder","name":"team","folder":{},"parentReference":{"driveId":"shared"}}"#),
        ("primary/items/link?access",200,r#"{"id":"link","name":"team","parentReference":{"id":"root"},"remoteItem":{"id":"folder","folder":{},"parentReference":{"driveId":"shared"}}}"#),
        ("shared/items/folder/children",200,r#"{"value":[{"id":"inner","name":"inner","file":{},"size":0,"eTag":"v3","parentReference":{"driveId":"shared","id":"folder"}}]}"#),
        ("shared/items/inner/permissions?",200,r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#),
        ("shared/items/inner/retentionLabel",404,"{}"),
        ("shared/items/inner?access",200,r#"{"id":"inner","name":"inner","file":{},"size":0,"eTag":"v3","parentReference":{"driveId":"shared","id":"folder"}}"#),
        ("shared/items/folder?access", 200, r#"{"id":"folder","name":"team","folder":{},"parentReference":{"driveId":"shared"}}"#),
        ("primary/items/link?access",403,"private detail"),
    ],cirrove_auth::AccessMode::ReadWrite).await;
    crate::refresh(
        engine.provider.as_ref(),
        &engine.scope("primary"),
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    let journal =
        crate::journal::UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)
            .unwrap();
    let fs = crate::filesystem::CloudFs::new_experimental_writable(
        engine.clone(),
        Arc::new(std::sync::Mutex::new(journal)),
    )
    .await
    .unwrap();
    let control = fs.write_control().unwrap();
    let mut parent = None;
    for path in ["report", "notice", "team", "team/inner"] {
        let mut links = Default::default();
        let visible = control
            .resolve_access_path(&engine, path, &mut links)
            .await
            .unwrap();
        assert_eq!(links.hops.len(), usize::from(path.starts_with("team")));
        let result = engine.inspect_item(path, Some(visible), links, None).await;
        if path == "team/inner" {
            assert_eq!(
                result.err().unwrap().to_string(),
                "could not verify the selected OneDrive shortcut"
            );
            continue;
        }
        let reply = result.unwrap();
        assert!(reply.writable_mount);
        let wire = serde_json::to_value(&reply).unwrap();
        let folder = wire["folder_identity"].as_str().unwrap();
        assert_eq!(folder.len(), 64);
        match path {
            "report" => parent = Some(folder.to_owned()),
            "notice" => assert_eq!(Some(folder), parent.as_deref()),
            "team" => assert_ne!(Some(folder), parent.as_deref()),
            _ => unreachable!(),
        }
        if path == "report" {
            assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
            assert_eq!(reply.direct_role_expires_ms, None);
            let mut observed = serde_json::to_value(&reply).unwrap();
            assert_eq!(
                observed.as_object_mut().unwrap().remove("permission_pages"),
                Some(serde_json::json!({"initial":1}))
            );
            assert!(observed.get("direct_role_expires_ms").is_none());
            for (deadline, allowed) in [
                (0_i64, false),
                (-1, false),
                (1, false),
                (4102444800000, true),
            ] {
                observed["direct_role_expires_ms"] = serde_json::json!(deadline);
                let check: crate::item_access::ItemAccessReply =
                    serde_json::from_value(observed.clone()).unwrap();
                assert_eq!(check.can_ask_to_destroy(), allowed);
            }
            assert!(reply.can_ask_to_destroy());
            assert!(reply.folder_scope.is_none());
            assert_eq!(reply.target.unwrap().scope, engine.scope("primary"));
        } else if path == "notice" {
            let wire = serde_json::to_value(&reply).unwrap();
            assert_eq!(
                wire["permission_pages"],
                serde_json::json!({"initial":2,"repeat":1})
            );
            assert!(reply.versioned_file);
            assert_eq!(reply.direct_role, cirrove_core::DirectRole::Read);
            assert!(!reply.can_ask_to_destroy());
        } else {
            assert_eq!(reply.direct_role, cirrove_core::DirectRole::Read);
            assert_eq!(reply.folder_scope, Some(engine.scope("shared")));
            assert!(!reply.can_ask_to_destroy());
        }
    }
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn folder_recycle_policy_does_not_change_creation_role_or_enable_permanent_deletion() {
    let folder =
        r#"{"id":"folder","name":"team","folder":{},"eTag":"v1","parentReference":{"id":"root"}}"#;
    for (status, policy, expected) in [
        (
            200,
            r#"{"retentionSettings":{"isDeleteAllowed":false}}"#,
            Some(false),
        ),
        (403, "private", None),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = engine_with_access(
            temp.path(),
            "user",
            vec![
                ("primary/items/folder", 200, folder),
                ("primary/items/folder/permissions?", 200, SOURCE_WRITE),
                ("primary/items/folder/retentionLabel", status, policy),
                ("primary/items/folder?access", 200, folder),
            ],
            cirrove_auth::AccessMode::ReadWrite,
        )
        .await;
        let scope = engine.scope("primary");
        let visible = engine.node(&scope, "folder").await.unwrap();
        let reply = engine
            .inspect_item(
                "team",
                Some((scope.clone(), visible)),
                Default::default(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
        assert_eq!(reply.folder_scope, Some(scope));
        assert_eq!(reply.retention.delete_allowed, expected);
        assert_eq!(reply.retention_check_failed, status == 403);
        assert!(!reply.can_ask_to_destroy());
        assert!(reply.target.is_none() && reply.move_source.is_none());
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn destination_role_requires_the_same_current_folder_location() {
    let original =
        r#"{"id":"folder","name":"team","folder":{},"eTag":"v1","parentReference":{"id":"root"}}"#;
    let path = "primary/items/folder";
    let grants = r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    for (status, current, expected) in [
        (
            200,
            r#"{"id":"folder","name":"team","folder":{},"parentReference":{"id":"elsewhere"}}"#,
            false,
        ),
        (
            200,
            r#"{"id":"folder","name":"team","folder":{},"eTag":"v2","parentReference":{"id":"root"}}"#,
            true,
        ),
        (
            200,
            r#"{"id":"folder","name":"renamed","folder":{},"parentReference":{"id":"root"}}"#,
            false,
        ),
        (
            200,
            r#"{"id":"folder","name":"team","package":{},"parentReference":{"id":"root"}}"#,
            false,
        ),
        (
            200,
            r#"{"id":"folder","name":"team","file":{},"size":0,"parentReference":{"id":"root"}}"#,
            false,
        ),
        (
            200,
            r#"{"id":"folder","name":"team","folder":{},"parentReference":{"id":"root"},"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000019"}}"#,
            false,
        ),
        (
            200,
            r#"{"id":"folder","name":"team","folder":{},"parentReference":{"id":"root"},"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018"}}"#,
            true,
        ),
        (403, "permission withdrawn", false),
        (404, "gone", false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = engine(
            temp.path(),
            "user",
            vec![
                (path, 200, original),
                ("primary/items/folder/permissions?", 200, grants),
                ("primary/items/folder/retentionLabel", 404, "{}"),
                ("primary/items/folder?access", status, current),
            ],
        )
        .await;
        let scope = engine.scope("primary");
        let visible = engine.node(&scope, "folder").await.unwrap();
        let reply = engine
            .inspect_item(
                "team",
                Some((scope.clone(), visible)),
                Default::default(),
                None,
            )
            .await;
        assert_eq!(reply.is_ok(), expected, "folder response status {status}");
        if let Ok(reply) = reply {
            assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
            assert_eq!(reply.folder_scope, Some(scope));
            assert!(!reply.can_ask_to_destroy());
        }
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn stale_writable_file_cannot_reach_the_permanent_delete_prompt() {
    let temp = tempfile::tempdir().unwrap();
    let file = "primary/items/report";
    let (engine, server) = engine(
        temp.path(),
        "user",
        vec![
            (
                file,
                200,
                r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#,
            ),
            (
                "primary/items/report/permissions?",
                200,
                r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#,
            ),
            ("primary/items/report/retentionLabel", 404, "{}"),
            (
                "primary/items/report?access",
                200,
                r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v2"}"#,
            ),
        ],
    )
    .await;
    let scope = engine.scope("primary");
    let visible = engine.node(&scope, "report").await.unwrap();
    let reply = engine
        .inspect_item("report", Some((scope, visible)), Default::default(), None)
        .await;
    assert!(!reply.is_ok_and(|reply| reply.can_ask_to_destroy()));
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn group_write_is_a_separate_diagnostic_and_cannot_offer_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let permissions = "shared/items/report/permissions?";
    let grants = r#"{"value":[
        {"roles":["read"],"expirationDateTime":"2099-01-01T00:00:00Z","grantedToV2":{"user":{"id":"user"}}},
        {"roles":["write"],"inheritedFrom":{"id":"private-parent"},"expirationDateTime":"2100-01-01T00:00:00Z","grantedToV2":{"group":{"id":"88888888-0000-4000-8000-000000000001"}}}
    ]}"#;
    let (engine, server) = engine(temp.path(), "user", vec![
        ("shared/items/report", 200, r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#),
        (permissions, 200, grants),
        ("shared/items/report/retentionLabel", 404, "{}"),
        ("shared/items/report?access",200,r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#),
        (permissions, 200, grants),
        ("shared/items/report/retentionLabel", 404, "{}"),
        ("shared/items/report?", 200, r#"{"id":"report","parentReference":{"driveId":"shared"},"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018"}}"#),
        ("me/checkMemberGroups", 200, r#"{"value":["88888888-0000-4000-8000-000000000001"]}"#),
        ("shared/items/report?access",200,r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#),
    ]).await;
    let scope = engine.scope("shared");
    let file = engine.node(&scope, "report").await.unwrap();
    let mut observed: Option<String> = None;
    for groups in [false, true] {
        let reply = engine
            .inspect_item(
                "team/report",
                Some((scope.clone(), file.clone())),
                Default::default(),
                groups.then(|| crate::item_access::GroupInquiry {
                    deadline: crate::item_access::check_deadline(),
                    expected_item: observed.as_deref(),
                }),
            )
            .await
            .unwrap();
        assert_eq!(reply.direct_role, cirrove_core::DirectRole::Read);
        assert_eq!(
            reply.group_role,
            groups.then_some(cirrove_core::DirectRole::Write)
        );
        assert!(reply.writable_mount && reply.versioned_file);
        assert!(!reply.can_ask_to_destroy());
        let serialized = serde_json::to_string(&reply).unwrap();
        let wire: serde_json::Value = serde_json::from_str(&serialized).unwrap();
        let identity = wire["item_identity"]
            .as_str()
            .expect("group selection identity");
        if !groups {
            for change in ["item", "version", "drive", "route"] {
                let mut selected = file.clone();
                let mut drive = scope.clone();
                let mut route = crate::item_access::ShortcutRoute::default();
                match change {
                    "item" => selected.id = "replacement".into(),
                    "version" => selected.etag = Some("v2".into()),
                    "drive" => drive.collection = "other".into(),
                    _ => route.hops.push((scope.clone(), file.clone())),
                }
                let refused = engine
                    .inspect_item(
                        "team/report",
                        Some((drive, selected)),
                        route,
                        Some(crate::item_access::GroupInquiry {
                            deadline: crate::item_access::check_deadline(),
                            expected_item: Some(identity),
                        }),
                    )
                    .await;
                assert_eq!(
                    refused.err().unwrap().to_string(),
                    "OneDrive selection changed before group inquiry",
                    "{change}"
                );
            }
        }
        assert_eq!(identity.len(), 64);
        assert_eq!(
            observed.get_or_insert_with(|| identity.to_owned()),
            identity
        );
        assert_eq!(
            wire["group_inheritance_reported"].as_bool(),
            groups.then_some(true)
        );
        assert!(!reply.inheritance_reported);
        assert!(!serialized.contains("private-parent"));
        assert_eq!(wire["direct_role_expires_ms"].as_i64(), Some(4070908800000));
        assert_eq!(
            wire["group_role_expires_ms"].as_i64(),
            groups.then_some(4102444800000)
        );
        assert!(
            !serialized.contains("88888888-")
                && !serialized.contains("00000000-0000-4000-8000-000000000018")
        );
    }
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn exhausted_group_budget_preserves_the_direct_result_without_more_requests() {
    let temp = tempfile::tempdir().unwrap();
    let (engine, server) = engine(
        temp.path(),
        "user",
        vec![
            (
                "primary/items/report",
                200,
                r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#,
            ),
            (
                "primary/items/report/permissions?",
                200,
                r#"{"value":[{"roles":["read"],"grantedToV2":{"user":{"id":"user"}}}]}"#,
            ),
            ("primary/items/report/retentionLabel", 404, "{}"),
            (
                "primary/items/report?access",
                200,
                r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#,
            ),
        ],
    )
    .await;
    let scope = engine.scope("primary");
    let file = engine.node(&scope, "report").await.unwrap();
    let reply = engine
        .inspect_item(
            "report",
            Some((scope, file)),
            Default::default(),
            Some(crate::item_access::GroupInquiry {
                deadline: tokio::time::Instant::now(),
                expected_item: None,
            }),
        )
        .await
        .unwrap();
    assert_eq!(reply.direct_role, cirrove_core::DirectRole::Read);
    assert_eq!(reply.group_role, Some(cirrove_core::DirectRole::Unknown));
    assert!(!reply.can_ask_to_destroy());
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn retention_blocks_a_direct_owner_before_confirmation() {
    let report = r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#;
    let owner = r#"{"value":[{"roles":["owner"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    for (status, policy, allowed, locked, metadata, failed, prompt) in [
        (
            200,
            r#"{"retentionSettings":{"isDeleteAllowed":false,"isContentUpdateAllowed":true,"isRecordLocked":true,"isMetadataUpdateAllowed":false}}"#,
            Some(false),
            Some(true),
            Some(false),
            false,
            false,
        ),
        (
            200,
            r#"{"retentionSettings":{"isDeleteAllowed":true,"isContentUpdateAllowed":false,"isRecordLocked":false,"isMetadataUpdateAllowed":true}}"#,
            Some(true),
            Some(false),
            Some(true),
            false,
            true,
        ),
        (
            200,
            r#"{"retentionSettings":{"isMetadataUpdateAllowed":false,"isRecordLocked":false}}"#,
            None,
            Some(false),
            Some(false),
            false,
            true,
        ),
        (
            200,
            r#"{"@odata.context":"https://graph.microsoft.com/v1.0/$metadata#drives('other')/items('report')/retentionLabel/$entity","retentionSettings":{"isDeleteAllowed":true}}"#,
            None,
            None,
            None,
            true,
            false,
        ),
        (403, "private response", None, None, None, true, false),
        (200, "invalid response", None, None, None, true, false),
        (404, "absent", None, None, None, false, true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = engine(
            temp.path(),
            "user",
            vec![
                ("shared/items/report", 200, report),
                ("shared/items/report/permissions?", 200, owner),
                ("shared/items/report/retentionLabel", status, policy),
                ("shared/items/report?access", 200, report),
            ],
        )
        .await;
        let scope = engine.scope("shared");
        let node = engine.node(&scope, "report").await.unwrap();
        let reply = engine
            .inspect_item(
                "shared/report",
                Some((scope, node)),
                Default::default(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(reply.retention.delete_allowed, allowed);
        assert_eq!(reply.retention_check_failed, failed);
        let wire = serde_json::to_value(&reply).unwrap();
        assert_eq!(
            wire["retention"]["record_locked"],
            serde_json::json!(locked)
        );
        assert_eq!(
            wire["retention"]["metadata_update_allowed"],
            serde_json::json!(metadata)
        );
        assert!(
            wire["source_revision"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        );
        assert_eq!(wire["target"].is_null(), !prompt);
        if !prompt {
            assert_eq!(
                wire["move_source"],
                serde_json::json!({
                    "path": "shared/report", "scope": engine.scope("shared")
                })
            );
        } else {
            assert!(wire.get("move_source").is_none());
        }
        assert_eq!(reply.can_ask_to_destroy(), prompt);
        assert!(
            !serde_json::to_string(&reply)
                .unwrap()
                .contains("private response")
        );
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn retargeted_shortcut_invalidates_item_inquiry_and_confirmed_delete() {
    let baseline = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"link","name":"team","parentReference":{"id":"root"},"remoteItem":{
        "id":"folder","folder":{},"parentReference":{"driveId":"shared"}}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let file = r#"{"id":"target","name":"report","file":{},"size":0,"eTag":"v1","parentReference":{"driveId":"shared","id":"folder"}}"#;
    let write = r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    let changed = r#"{"id":"link","name":"team","parentReference":{"id":"root"},"remoteItem":{
        "id":"folder","folder":{},"parentReference":{"driveId":"elsewhere"}}}"#;
    let unchanged = r#"{"id":"link","name":"team","parentReference":{"id":"root"},"remoteItem":{
        "id":"folder","folder":{},"parentReference":{"driveId":"shared"}}}"#;
    let ordinary =
        r#"{"id":"folder","name":"team","folder":{},"parentReference":{"driveId":"shared"}}"#;
    let package =
        r#"{"id":"folder","name":"team","package":{},"parentReference":{"driveId":"shared"}}"#;
    let foreign_alias = r#"{"id":"link","name":"team","parentReference":{"id":"root"},
        "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000019"},
        "remoteItem":{"id":"folder","folder":{},"parentReference":{"driveId":"shared"}}}"#;
    let foreign_folder = r#"{"id":"folder","name":"team","folder":{},"parentReference":{"driveId":"shared"},
        "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000019"}}"#;
    for dispatch in [true, false] {
        for (alias, cached, current) in [
            (foreign_alias, ordinary, ordinary),
            (unchanged, ordinary, foreign_folder),
            (unchanged, package, package),
            (unchanged, ordinary, package),
            (changed, ordinary, ordinary),
            (unchanged, ordinary, ordinary),
        ] {
            let stable = alias == unchanged && current == ordinary;
            let temp = tempfile::tempdir().unwrap();
            let mut responses = vec![
                ("primary/root/delta", 200, baseline),
                ("shared/items/folder", 200, cached),
                (
                    "shared/items/folder/children",
                    200,
                    r#"{"value":[{"id":"target","name":"report","file":{},"size":0,"eTag":"v1","parentReference":{"driveId":"shared","id":"folder"}}]}"#,
                ),
                ("shared/items/target/permissions?", 200, write),
                ("shared/items/target/retentionLabel", 404, "{}"),
            ];
            responses.push(("shared/items/target?access", 200, file));
            responses.push(("shared/items/folder?access", 200, current));
            if current == ordinary {
                responses.push(("primary/items/link?access", 200, alias));
            }
            let (engine, server) = engine(temp.path(), "user", responses).await;
            crate::refresh(
                engine.provider.as_ref(),
                &engine.scope("primary"),
                &engine.db,
                false,
                &engine.cancel,
                None,
            )
            .await
            .unwrap();
            if dispatch {
                let provider = super::deletion::Destroyer::able();
                let target = crate::item_access::CheckedFile {
                    require_delete_right: false,
                    engine_instance: engine.instance,
                    path: "team/report".into(),
                    scope: engine.scope("shared"),
                    item: "target".into(),
                    version: "v1".into(),
                };
                let reply = engine
                    .delete_with_target(
                        &["team/report".into()],
                        &provider,
                        Some((&target, crate::item_access::check_deadline())),
                    )
                    .await;
                assert_eq!(reply[0].removed, stable);
                if stable {
                    assert_eq!(provider.asked(), vec![("target".into(), Some("v1".into()))]);
                } else {
                    assert!(
                        provider.asked().is_empty(),
                        "old target reached the synthetic mutation provider"
                    );
                }
            } else {
                let result = engine
                    .inspect_item("team/report", None, Default::default(), None)
                    .await;
                if current == package {
                    assert_eq!(
                        result.as_ref().err().unwrap().to_string(),
                        "could not verify a folder in the selected OneDrive path"
                    );
                }
                assert_eq!(result.is_ok(), stable);
                if let Ok(reply) = result {
                    assert!(!reply.selected_shortcut);
                    assert_eq!(
                        reply.shortcut_path,
                        Some(vec![("primary".into(), "link".into())])
                    );
                    assert_eq!(reply.target.unwrap().item, "target");
                }
            }
            server.await.unwrap();
            engine.stop().await;
        }
    }
}

#[tokio::test]
async fn selecting_a_file_shortcut_does_not_authorize_destroying_its_target() {
    let baseline = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"link","name":"report","parentReference":{"id":"root"},"remoteItem":{
        "id":"target","file":{},"parentReference":{"driveId":"shared"}}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let file = r#"{"id":"target","name":"actual","file":{},"size":0,"eTag":"v1","parentReference":{"driveId":"shared"}}"#;
    let write = r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    let link = r#"{"id":"link","name":"report","parentReference":{"id":"root"},"remoteItem":{
        "id":"target","file":{},"parentReference":{"driveId":"shared"}}}"#;
    let temp = tempfile::tempdir().unwrap();
    let (engine, server) = engine_with_access(
        temp.path(),
        "user",
        vec![
            ("primary/root/delta", 200, baseline),
            ("shared/items/target", 200, file),
            ("shared/items/target/permissions?", 200, write),
            ("shared/items/target/retentionLabel", 404, "{}"),
            ("shared/items/target?access", 200, file),
            ("primary/items/link?access", 200, link),
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    crate::refresh(
        engine.provider.as_ref(),
        &engine.scope("primary"),
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    let journal =
        crate::journal::UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)
            .unwrap();
    let fs = crate::filesystem::CloudFs::new_experimental_writable(
        engine.clone(),
        Arc::new(std::sync::Mutex::new(journal)),
    )
    .await
    .unwrap();
    let control = fs.write_control().unwrap();
    let mut links = Default::default();
    let visible = control
        .resolve_access_path(&engine, "report", &mut links)
        .await
        .unwrap();
    let reply = engine
        .inspect_item("report", Some(visible), links, None)
        .await
        .unwrap();
    assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
    assert!(!reply.can_ask_to_destroy());
    assert!(reply.selected_shortcut && reply.versioned_file);
    assert_eq!(
        reply.shortcut_path,
        Some(vec![("primary".into(), "link".into())])
    );
    // An older client can still send the resolved ID directly.
    let provider = super::deletion::Destroyer::able();
    let target = crate::item_access::CheckedFile {
        require_delete_right: false,
        engine_instance: engine.instance,
        path: "report".into(),
        scope: engine.scope("shared"),
        item: "target".into(),
        version: "v1".into(),
    };
    let result = engine
        .delete_with_target(
            &["report".into()],
            &provider,
            Some((&target, crate::item_access::check_deadline())),
        )
        .await;
    assert!(result[0].refusal.as_deref().unwrap().contains("shortcut"));
    assert!(provider.asked().is_empty());
    assert!(reply.target.is_none());
    server.await.unwrap();
    engine.stop().await;
}

const MISSING_SOURCE_PARENT: &str =
    r#"{"id":"source","name":"report","file":{},"size":0,"eTag":"same"}"#;
const SOURCE_BASELINE: &str = r#"{"value":[{"id":"root","name":"Root","folder":{}},
    {"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}],
    "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
const MOVED_SOURCE: &str = r#"{"id":"source","name":"report","parentReference":{"id":"elsewhere"},"file":{},"size":0,"eTag":"same"}"#;
const RENAMED_SOURCE: &str = r#"{"id":"source","name":"renamed","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#;
const INVALID_FILE_FACET: &str =
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":false,"eTag":"same"}"#;
const SOURCE_WRITE: &str =
    r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
const SOURCE_READ: &str = r#"{"value":[{"roles":["read"],"grantedToV2":{"user":{"id":"user"}}}]}"#;

async fn changed_source(
    state: &Path,
    grant: &'static str,
    current: &'static str,
) -> (Arc<Engine>, tokio::task::JoinHandle<()>) {
    let (engine, server) = engine(
        state,
        "user",
        vec![
            ("primary/root/delta", 200, SOURCE_BASELINE),
            ("primary/items/source/permissions?", 200, grant),
            ("primary/items/source/retentionLabel", 404, "{}"),
            ("primary/items/source?access", 200, current),
        ],
    )
    .await;
    crate::refresh(
        engine.provider.as_ref(),
        &engine.scope("primary"),
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    (engine, server)
}

#[tokio::test]
async fn changed_source_location_invalidates_role_even_with_the_same_version() {
    for current in [
        MOVED_SOURCE,
        RENAMED_SOURCE,
        MISSING_SOURCE_PARENT,
        INVALID_FILE_FACET,
    ] {
        for grant in [SOURCE_WRITE, SOURCE_READ] {
            for writable in [true, false] {
                let temp = tempfile::tempdir().unwrap();
                let (engine, server) = changed_source(temp.path(), grant, current).await;
                let scope = engine.scope("primary");
                let node = engine.node(&scope, "source").await.unwrap();
                let reply = engine
                    .inspect_item(
                        "report",
                        writable.then_some((scope, node.clone())),
                        Default::default(),
                        None,
                    )
                    .await;
                assert!(
                    reply.is_err(),
                    "returned a role without valid file metadata"
                );
                server.await.unwrap();
                assert_eq!(
                    Store::open(&engine.db)
                        .unwrap()
                        .node(&engine.scope("primary"), "source")
                        .unwrap(),
                    Some(node)
                );
                engine.stop().await;
            }
        }
    }
}

#[tokio::test]
async fn changed_source_location_stops_dispatch_even_with_the_same_version() {
    for current in [
        MOVED_SOURCE,
        RENAMED_SOURCE,
        MISSING_SOURCE_PARENT,
        INVALID_FILE_FACET,
    ]
    .into_iter()
    .chain(INCONSISTENT_CHECKOUT)
    .chain(INVALID_FILE_TENANT)
    {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = changed_source(temp.path(), SOURCE_WRITE, current).await;
        let target = crate::item_access::CheckedFile {
            require_delete_right: false,
            engine_instance: engine.instance,
            path: "report".into(),
            scope: engine.scope("primary"),
            item: "source".into(),
            version: "same".into(),
        };
        let provider = super::deletion::Destroyer::able();
        let reply = engine
            .delete_with_target(
                &["report".into()],
                &provider,
                Some((&target, crate::item_access::check_deadline())),
            )
            .await;
        assert!(
            provider.asked().is_empty(),
            "changed source reached the synthetic mutation provider"
        );
        assert!(!reply[0].removed);
        server.await.unwrap();
        engine.stop().await;
    }
}

const INVALID_FILE_TENANT: [&str; 4] = [
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000019"}}"#,
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","sharepointIds":{"tenantId":null}}"#,
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","sharepointIds":{"tenantId":"private-invalid"}}"#,
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","sharepointIds":{"tenantId":"00000000-0000-0000-0000-000000000000"}}"#,
];

#[tokio::test]
async fn versioned_file_role_checks_the_reported_sharepoint_tenant() {
    let matched = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018"}}"#;
    for current in INVALID_FILE_TENANT.into_iter().chain([matched]) {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = changed_source(temp.path(), SOURCE_WRITE, current).await;
        let scope = engine.scope("primary");
        let node = engine.node(&scope, "source").await.unwrap();
        let reply = engine
            .inspect_item("report", Some((scope, node)), Default::default(), None)
            .await;
        if current == matched {
            let reply = reply.unwrap();
            assert!(reply.can_ask_to_destroy());
            assert!(
                !serde_json::to_string(&reply)
                    .unwrap()
                    .contains("000000000018")
            );
        } else {
            let Err(error) = reply else {
                panic!("unexpected tenant passed the file check")
            };
            assert!(!error.to_string().contains("private-"));
        }
        server.await.unwrap();
        engine.stop().await;
    }
}

const PUBLISHED_WITH_HOLDER: &str = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"published","checkedOutBy":{"user":{"id":"fed17812-9ac7-4879-ab22-0bdf0b732331","displayName":"private-name"}}}}"#;

const INCONSISTENT_CHECKOUT: [&str; 3] = [
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"checkedOutBy":{"user":{"id":"private-id"}}}}"#,
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"published","checkedOutBy":{"user":{"id":"private-id"}}}}"#,
    r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"future","checkedOutBy":{}}}"#,
];

#[tokio::test]
async fn inconsistent_checkout_stops_confirmation() {
    for current in INCONSISTENT_CHECKOUT {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = changed_source(temp.path(), SOURCE_WRITE, current).await;
        let scope = engine.scope("primary");
        let node = engine.node(&scope, "source").await.unwrap();
        let reply = engine
            .inspect_item(
                "report",
                Some((scope.clone(), node.clone())),
                Default::default(),
                None,
            )
            .await;
        let Err(error) = reply else {
            panic!("inconsistent checkout passed the file check");
        };
        assert!(!error.to_string().contains("private-"));
        assert_eq!(
            Store::open(&engine.db)
                .unwrap()
                .node(&scope, "source")
                .unwrap(),
            Some(node)
        );
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn checked_out_document_stops_confirmation_and_dispatch() {
    let checked = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"checkout","checkedOutBy":{"user":{"id":"private-id","displayName":"private-name"}}}}"#;
    verify_held_deletion(checked, "checked_out").await;
    verify_held_deletion(PUBLISHED_WITH_HOLDER, "checked_out").await;
}

#[tokio::test]
async fn pending_content_update_stops_confirmation_and_dispatch() {
    let pending = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"published"},"pendingOperations":{"pendingContentUpdate":{"queuedDateTime":"private-time"}}}"#;
    verify_held_deletion(pending, "pending_content_update").await;
}

async fn verify_held_deletion(checked: &'static str, field: &str) {
    for dispatch in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = changed_source(temp.path(), SOURCE_WRITE, checked).await;
        let scope = engine.scope("primary");
        if dispatch {
            let target = crate::item_access::CheckedFile {
                require_delete_right: false,
                engine_instance: engine.instance,
                path: "report".into(),
                scope,
                item: "source".into(),
                version: "same".into(),
            };
            let provider = super::deletion::Destroyer::able();
            let reply = engine
                .delete_with_target(
                    &["report".into()],
                    &provider,
                    Some((&target, crate::item_access::check_deadline())),
                )
                .await;
            assert!(provider.asked().is_empty());
            assert!(!reply[0].removed);
        } else {
            let node = engine.node(&scope, "source").await.unwrap();
            let reply = engine
                .inspect_item("report", Some((scope, node)), Default::default(), None)
                .await
                .unwrap();
            assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
            assert!(!reply.can_ask_to_destroy());
            assert!(reply.target.is_none());
            let wire = serde_json::to_string(&reply).unwrap();
            assert!(!wire.contains("private-"));
            let result = serde_json::to_value(reply).unwrap();
            assert_eq!(result[field], true);
            assert_eq!(
                result["move_source"],
                serde_json::json!({"path":"report","scope":engine.scope("primary")})
            );
            assert!(result["target"].is_null());
        }
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn checkout_inquiry_explains_the_replacement_hold_without_exposing_the_holder() {
    for (metadata, held) in [
        (PUBLISHED_WITH_HOLDER, true),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"checkout","checkedOutBy":{"user":{"id":"user","displayName":"private-name"}}}}"#,
            false,
        ),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"checkout","checkedOutBy":{"user":{"id":"private-other"}}}}"#,
            true,
        ),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"checkout"}}"#,
            true,
        ),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"checkout","checkedOutBy":{"user":{"id":"user","tenantId":"private-invalid"}}}}"#,
            true,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = changed_source(temp.path(), SOURCE_WRITE, metadata).await;
        let scope = engine.scope("primary");
        let node = engine.node(&scope, "source").await.unwrap();
        let reply = engine
            .inspect_item("report", Some((scope, node)), Default::default(), None)
            .await
            .unwrap();
        assert_eq!(reply.checked_out, Some(true));
        assert!(reply.target.is_none() && !reply.can_ask_to_destroy());
        let wire = serde_json::to_value(reply).unwrap();
        assert_eq!(wire["checkout_blocks_replacement"], held);
        assert!(!wire.to_string().contains("private-"));
        assert!(!wire.to_string().contains("fed17812"));
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn publication_does_not_confer_access_or_expose_the_checkout_principal() {
    for (metadata, status) in [
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"published","checkedOutBy":null}}"#,
            Some(false),
        ),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"published"}}"#,
            Some(false),
        ),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"future"}}"#,
            None,
        ),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#,
            None,
        ),
        (
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same","publication":{"level":"checkout"}}"#,
            Some(true),
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (engine, server) = changed_source(temp.path(), SOURCE_READ, metadata).await;
        let scope = engine.scope("primary");
        let node = engine.node(&scope, "source").await.unwrap();
        let reply = engine
            .inspect_item("report", Some((scope, node)), Default::default(), None)
            .await
            .unwrap();
        assert_eq!(reply.checked_out, status);
        if status != Some(true) {
            assert!(
                serde_json::to_value(&reply)
                    .unwrap()
                    .get("checkout_blocks_replacement")
                    .is_none()
            );
        }
        assert_eq!(reply.direct_role, cirrove_core::DirectRole::Read);
        assert!(!reply.can_ask_to_destroy());
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn mount_root_role_is_bound_to_the_selected_drive_and_never_a_file_target() {
    let root =
        r#"{"id":"root","name":"Documents","folder":{},"parentReference":{"driveId":"primary"}}"#;
    let grants = r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    let temp = tempfile::tempdir().unwrap();
    let (engine, server) = engine_with_access(temp.path(), "user", vec![
        ("primary/items/root", 200, root),
        ("primary/items/root/permissions?", 200, grants),
        ("primary/items/root?access", 200, r#"{"id":"root","name":"Documents","folder":{},"parentReference":{"driveId":"primary"},"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listId":"aaaaaaaa-0000-4000-8000-000000000001"}}"#),
        ("primary/items/root/permissions?", 200, grants),
        ("primary/items/root?access", 200, root),
        ("primary/items/root/permissions?", 200, grants),
        ("primary/items/root?access", 200, root),
        ("primary/items/root/permissions?", 200, grants),
        ("primary/items/root?access", 200, r#"{"id":"root","name":"Documents","folder":{},"parentReference":{"driveId":"other"}}"#),
    ], cirrove_auth::AccessMode::ReadWrite).await;
    for invalid in ["", "/", "./", "./child", "team/.", "..", "team/../other"] {
        assert!(
            engine
                .inspect_item(invalid, None, Default::default(), None)
                .await
                .is_err()
        );
    }
    let scope = engine.scope("primary");
    let request = r#"{"label":"user","path":"."}"#;
    let manager = crate::manager::Manager::with_test_mount(engine.clone(), None).await;
    let bound = serde_json::json!({"label":"user","path":".","selection":{
        "account":engine.account.id,"drive":engine.account.drive.id,
        "root":engine.account.root_id,"mount":engine.account.mount_path
    }});
    for field in ["account", "drive", "root", "mount"] {
        let mut stale = bound.clone();
        stale["selection"][field] = "other".into();
        let reply = crate::item_access::handle(&stale.to_string(), Some(&manager)).await;
        assert!(reply.refusal.is_some());
        assert!(
            serde_json::to_value(reply)
                .unwrap()
                .get("inquiry")
                .is_none()
        );
    }
    let initial = crate::item_access::handle(request, Some(&manager)).await;
    let wire = serde_json::to_value(&initial).unwrap();
    assert_eq!(wire["root_without_list_item"], true);
    assert!(!wire.to_string().contains("aaaaaaaa-"));
    assert_eq!(
        serde_json::to_value(&initial).unwrap()["inquiry"],
        serde_json::from_str::<serde_json::Value>(request).unwrap()
    );
    assert_eq!(initial.engine_instance, Some(engine.instance));
    let read = crate::item_access::handle(&bound.to_string(), Some(&manager)).await;
    assert_eq!(serde_json::to_value(&read).unwrap()["inquiry"], bound);
    assert!(read.refusal.is_none());
    assert!(!read.writable_mount);
    let instance = serde_json::to_value(&read).unwrap()["engine_instance"].clone();
    assert!(
        instance
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|id| !id.is_nil()))
    );
    assert_eq!(read.folder_scope.as_ref(), Some(&scope));
    assert_eq!(read.direct_role, cirrove_core::DirectRole::Write);
    let node = engine.node(&scope, "root").await.unwrap();
    drop(manager);
    let journal =
        crate::journal::UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)
            .unwrap();
    let fs = crate::filesystem::CloudFs::new_experimental_writable(
        engine.clone(),
        Arc::new(std::sync::Mutex::new(journal)),
    )
    .await
    .unwrap();
    let manager =
        crate::manager::Manager::with_test_mount(engine.clone(), Some(fs.write_control().unwrap()))
            .await;
    let mut follow_up: serde_json::Value = serde_json::from_str(request).unwrap();
    for stale in [uuid::Uuid::new_v4(), uuid::Uuid::nil()] {
        follow_up["expected_engine"] = serde_json::json!(stale);
        let rejected = crate::item_access::handle(&follow_up.to_string(), Some(&manager)).await;
        assert!(rejected.refusal.is_some());
        assert!(rejected.inquiry.is_none());
    }
    follow_up["expected_engine"] = instance.clone();
    let write = crate::item_access::handle(&follow_up.to_string(), Some(&manager)).await;
    assert_eq!(serde_json::to_value(&write).unwrap()["inquiry"], follow_up);
    assert!(write.refusal.is_none());
    assert!(
        serde_json::to_value(&write)
            .unwrap()
            .get("root_without_list_item")
            .is_none()
    );
    assert!(write.writable_mount);
    assert_eq!(
        serde_json::to_value(&write).unwrap()["engine_instance"],
        instance
    );
    assert_eq!(write.folder_scope.as_ref(), Some(&scope));
    assert!(write.target.is_none() && !write.versioned_file && !write.can_ask_to_destroy());
    assert_eq!(write.shortcut_path, Some(vec![]));
    let mut file = node.clone();
    file.kind = cirrove_core::NodeKind::File;
    file.etag = Some("v1".into());
    for pair in [(scope.clone(), file), (engine.scope("other"), node.clone())] {
        assert!(
            engine
                .inspect_item(".", Some(pair), Default::default(), None)
                .await
                .is_err()
        );
    }
    let changed = crate::item_access::handle(request, Some(&manager)).await;
    assert!(changed.refusal.is_some());
    assert!(changed.folder_scope.is_none() && changed.target.is_none());
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn shortcut_paths_refuse_ancestor_cycles_without_confusing_equal_ids_across_drives() {
    let temp = tempfile::tempdir().unwrap();
    let primary = r#"{"value":[
        {"id":"root","name":"Root","folder":{}},
        {"id":"first","name":"First","parentReference":{"id":"root"},
         "remoteItem":{"id":"root","folder":{},"parentReference":{"driveId":"shared"}}},
        {"id":"second","name":"Second","parentReference":{"id":"root"},
         "remoteItem":{"id":"root","folder":{},"parentReference":{"driveId":"shared"}}},
        {"id":"other","name":"Other","folder":{},"parentReference":{"id":"root"}},
        {"id":"note","name":"note","file":{},"size":0,"eTag":"v3","parentReference":{"id":"other"}},
        {"id":"chain","name":"Chain","parentReference":{"id":"root"},
         "remoteItem":{"id":"deeper","folder":{},"parentReference":{"driveId":"shared"}}},
        {"id":"cycle","name":"Cycle","parentReference":{"id":"root"},
         "remoteItem":{"id":"loop","folder":{},"parentReference":{"driveId":"shared"}}},
        {"id":"local","name":"local","file":{},"size":0,"eTag":"v1","parentReference":{"id":"root"}}
    ],"@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let shared = r#"{"value":[
        {"id":"root","name":"Shared","folder":{}},
        {"id":"deeper","name":"deeper","parentReference":{"id":"root"},
         "remoteItem":{"id":"other","folder":{},"parentReference":{"driveId":"primary"}}},
        {"id":"loop","name":"loop","parentReference":{"id":"root"},
         "remoteItem":{"id":"cycle","folder":{},"parentReference":{"driveId":"primary"}}},
        {"id":"back","name":"back","parentReference":{"id":"root"},
         "remoteItem":{"id":"root","folder":{},"parentReference":{"driveId":"primary"}}},
        {"id":"file","name":"report","file":{},"size":0,"eTag":"v2","parentReference":{"id":"root"}}
    ],"@odata.deltaLink":"BASEdrives/shared/root/delta?step=2"}"#;
    let (engine, server) = engine_with_access(
        temp.path(),
        "user",
        vec![
            ("primary/root/delta", 200, primary),
            ("shared/root/delta", 200, shared),
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    for drive in ["primary", "shared"] {
        crate::refresh(
            engine.provider.as_ref(),
            &engine.scope(drive),
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();
    }
    server.await.unwrap();
    let journal =
        crate::journal::UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)
            .unwrap();
    let fs = crate::filesystem::CloudFs::new_experimental_writable(
        engine.clone(),
        Arc::new(std::sync::Mutex::new(journal)),
    )
    .await
    .unwrap();
    let writer = fs.write_control().unwrap();
    let paths = [
        "First/report",
        "Second/report",
        "First/deeper/note",
        "Chain",
        "Cycle",
        "First/back",
        "Second/back/local",
    ]
    .map(String::from);
    let cached = engine.cached_path_states(&paths).await.unwrap();
    let mut results = Vec::new();
    for (path, status) in paths.iter().zip(cached) {
        let request = crate::PinRequest {
            path: Some(path.clone()),
            ..Default::default()
        };
        let mut links = crate::item_access::ShortcutRoute::default();
        let resolved = engine
            .resolve_tracking_links(&request, Some(&mut links))
            .await;
        let visible = writer
            .resolve_access_path(&engine, path, &mut Default::default())
            .await;
        let badge = writer.resolve_visible_path_mode(&engine, path, true).await;
        results.push([
            resolved.is_ok(),
            visible.is_ok(),
            badge.is_ok(),
            status.refusal.is_none(),
        ]);
        if path.ends_with("note") {
            let (scope, node) = resolved.unwrap();
            assert_eq!(scope, engine.scope("primary"));
            assert_eq!(node.id, "note");
            assert_eq!(links.hops.len(), 2);
            assert!(!links.selected);
        } else if path.ends_with("report") {
            let (scope, node) = resolved.unwrap();
            assert_eq!(scope, engine.scope("shared"));
            assert_eq!(node.id, "file");
            assert_eq!(links.hops.len(), 1);
            assert!(!links.selected);
        }
    }
    let mut visibility = Vec::new();
    for name in ["First", "Chain", "Cycle"] {
        visibility.push(fs.root_entry_visibility(name).await.unwrap());
    }
    assert_eq!(
        (results, visibility),
        (
            vec![
                [true; 4], [true; 4], [true; 4], [false; 4], [false; 4], [false; 4], [false; 4]
            ],
            vec![[true; 2], [false; 2], [false; 2]]
        )
    );
    engine.stop().await;
}

#[tokio::test]
async fn direct_grants_respect_user_tenant_at_inquiry_and_dispatch() {
    let report = r#"{"id":"report","name":"report","file":{},"size":0,"eTag":"v1"}"#;
    let mixed = r#"{"value":[
        {"roles":["read"],"grantedToV2":{"user":{"id":"user","tenantId":"00000000-0000-4000-8000-000000000018"}}},
        {"roles":["owner"],"grantedToV2":{"user":{"id":"user"}},"grantedToIdentitiesV2":[{"user":{"id":"user"}}]},
        {"roles":["write"],"grantedTo":{"user":{"id":"user"}},"grantedToIdentities":[{"user":{"id":"other"}}]},
        {"roles":["owner"],"grantedToV2":{"user":{"id":"user","tenantId":"00000000-0000-4000-8000-000000000019"}}},
        {"roles":["write"],"grantedToV2":{"user":{"id":"user"}},"grantedTo":{"user":{"id":"user","tenantId":"00000000-0000-4000-8000-000000000019"}}}
    ]}"#;
    let query = "shared/items/report/permissions?";
    let temp = tempfile::tempdir().unwrap();
    let (engine, server) = engine_with_access(
        temp.path(),
        "user",
        vec![
            ("shared/items/report", 200, report),
            (query, 200, mixed),
            ("shared/items/report/retentionLabel", 404, "{}"),
            ("shared/items/report?access", 200, report),
            (query, 200, mixed),
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let scope = engine.scope("shared");
    let node = engine.node(&scope, "report").await.unwrap();
    let reply = engine
        .inspect_item(
            "shared/report",
            Some((scope, node.clone())),
            Default::default(),
            None,
        )
        .await
        .unwrap();
    let dispatch = engine
        .verify_for_delete(
            reply.target.as_ref().unwrap(),
            &node,
            crate::item_access::check_deadline(),
            &Default::default(),
        )
        .await;
    server.await.unwrap();
    assert_eq!(
        (reply.direct_role, reply.can_ask_to_destroy(), dispatch),
        (
            cirrove_core::DirectRole::Read,
            false,
            Err("no current direct OneDrive write role could be verified")
        )
    );
    engine.stop().await;
}

#[tokio::test]
async fn ordinary_ancestor_changes_stop_inquiry_and_dispatch_even_if_the_file_is_unchanged() {
    let baseline = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"outer","name":"Work","folder":{},"parentReference":{"id":"root"}},
        {"id":"dept","name":"Dept","folder":{},"parentReference":{"id":"outer"}},
        {"id":"box","name":"Inbox","folder":{},"parentReference":{"id":"dept"}},
        {"id":"source","name":"report","parentReference":{"id":"box"},"file":{},"size":0,"eTag":"same"}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let file = r#"{"id":"source","name":"report","parentReference":{"id":"box"},"file":{},"size":0,"eTag":"same"}"#;
    let outer = r#"{"id":"outer","name":"Work","folder":{},"parentReference":{"id":"root"}}"#;
    let inbox = r#"{"id":"box","name":"Inbox","folder":{},"parentReference":{"id":"dept"}}"#;
    let moved = r#"{"id":"dept","name":"Dept","folder":{},"parentReference":{"id":"another"}}"#;
    let renamed = r#"{"id":"dept","name":"Other","folder":{},"parentReference":{"id":"outer"}}"#;
    let stable =
        r#"{"id":"dept","name":"Dept","folder":{},"eTag":"new","parentReference":{"id":"outer"}}"#;
    let path = "Work/Dept/Inbox/report";
    for (status, current, valid) in [
        (200, stable, true),
        (
            200,
            r#"{"id":"dept","name":"Dept","folder":{},"parentReference":{"id":"outer"},"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018"}}"#,
            true,
        ),
        (
            200,
            r#"{"id":"dept","name":"Dept","folder":{},"parentReference":{"id":"outer"},"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000019"}}"#,
            false,
        ),
        (200, moved, false),
        (200, renamed, false),
        (403, "{}", false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let file_checks = [
            ("primary/items/source/permissions?", 200, SOURCE_WRITE),
            ("primary/items/source/retentionLabel", 404, "{}"),
            ("primary/items/source?access", 200, file),
            ("primary/items/box?pair", 200, inbox),
            ("primary/items/dept", status, current),
        ];
        let mut responses = vec![("primary/root/delta", 200, baseline)];
        responses.extend(file_checks);
        // Only a successful first pair can proceed to the odd folder.
        if valid {
            responses.push(("primary/items/outer?access", 200, outer));
        }
        responses.extend([
            ("primary/items/box/permissions?", 200, SOURCE_WRITE),
            ("primary/items/box/retentionLabel", 404, "{}"),
            ("primary/items/box?access", 200, inbox),
            ("primary/items/outer?pair", 200, outer),
            ("primary/items/dept", status, current),
        ]);
        if !valid {
            responses.extend(file_checks);
        }
        let (engine, server) = engine_with_access(
            temp.path(),
            "user",
            responses,
            cirrove_auth::AccessMode::ReadWrite,
        )
        .await;
        crate::refresh(
            engine.provider.as_ref(),
            &engine.scope("primary"),
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();
        let journal = crate::journal::UploadJournal::open(
            &temp.path().join("journal"),
            &engine.account.id,
            4096,
        )
        .unwrap();
        let fs = crate::filesystem::CloudFs::new_experimental_writable(
            engine.clone(),
            Arc::new(std::sync::Mutex::new(journal)),
        )
        .await
        .unwrap();
        let mut links = Default::default();
        let visible = fs
            .write_control()
            .unwrap()
            .resolve_access_path(&engine, path, &mut links)
            .await
            .unwrap();
        let source = tokio::time::timeout_at(
            crate::item_access::check_deadline(),
            engine.inspect_item(path, Some(visible), links, None),
        )
        .await
        .expect("both ancestor reads must start before either completes");
        assert_eq!(source.is_ok(), valid, "source inquiry");
        let destination = tokio::time::timeout_at(
            crate::item_access::check_deadline(),
            engine.inspect_item("Work/Dept/Inbox", None, Default::default(), None),
        )
        .await
        .expect("a refused folder must cancel its pending sibling");
        assert_eq!(destination.is_ok(), valid, "destination inquiry");
        if valid {
            let reply = source.unwrap();
            assert!(reply.can_ask_to_destroy());
            assert_eq!(reply.shortcut_path, Some(vec![]));
            assert_eq!(
                destination.unwrap().folder_scope,
                Some(engine.scope("primary"))
            );
        } else {
            let target = crate::item_access::CheckedFile {
                require_delete_right: false,
                engine_instance: engine.instance,
                path: path.into(),
                scope: engine.scope("primary"),
                item: "source".into(),
                version: "same".into(),
            };
            let provider = super::deletion::Destroyer::able();
            let reply = engine
                .delete_with_target(
                    &[path.into()],
                    &provider,
                    Some((&target, crate::item_access::check_deadline())),
                )
                .await;
            assert!(provider.asked().is_empty());
            assert!(!reply[0].removed);
            assert_eq!(
                reply[0].refusal.as_deref(),
                Some("could not verify a folder in the selected OneDrive path")
            );
        }
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checked_delete_refuses_replaced_or_revised_files_before_dispatch() {
    let temp = tempfile::tempdir().unwrap();
    let baseline = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"note","name":"Note.txt","file":{},"size":0,"eTag":"v1","parentReference":{"id":"root"}}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    // Only the unchanged selection may reach the remote role and policy checks.
    let (engine, server) = engine_with_access(temp.path(), "user", vec![
        ("primary/root/delta", 200, baseline),
        ("primary/items/note/permissions?", 200, r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#),
        ("primary/items/note/retentionLabel", 404, "{}"),
        ("primary/items/note?access", 200, r#"{"id":"note","name":"Note.txt","file":{},"size":0,"eTag":"v1","parentReference":{"id":"root"}}"#),
    ], cirrove_auth::AccessMode::ReadWrite).await;
    crate::refresh(
        engine.provider.as_ref(),
        &engine.scope("primary"),
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    let provider = super::deletion::Destroyer::able();
    let paths = vec!["Note.txt".to_owned()];
    let scope = engine.scope("primary");
    let original = engine.node(&scope, "note").await.unwrap();
    let target = crate::item_access::CheckedFile {
        require_delete_right: false,
        engine_instance: engine.instance,
        path: paths[0].clone(),
        scope: scope.clone(),
        item: original.id.clone(),
        version: original.etag.clone().unwrap(),
    };
    let deadline = crate::item_access::check_deadline;
    for field in 0..5 {
        let mut mismatch = target.clone();
        match field {
            0 => mismatch.scope.account.push('x'),
            1 => mismatch.scope.collection.push('x'),
            2 => mismatch.item.push('x'),
            3 => mismatch.scope.provider = "fixture".into(),
            _ => mismatch.path.push('x'),
        }
        let reply = engine
            .delete_with_target(&paths, &provider, Some((&mismatch, deadline())))
            .await;
        assert!(!reply[0].removed);
    }
    let mut changed = original.clone();
    changed.etag = Some("different-version".into());
    Store::open(&engine.db)
        .unwrap()
        .observe_node(&scope, &changed)
        .unwrap();
    let reply = engine
        .delete_with_target(&paths, &provider, Some((&target, deadline())))
        .await;
    assert!(provider.asked().is_empty());
    assert!(!reply[0].removed);
    Store::open(&engine.db)
        .unwrap()
        .observe_node(&scope, &original)
        .unwrap();
    assert!(
        engine
            .delete_with_target(&paths, &provider, Some((&target, deadline())))
            .await[0]
            .removed
    );
    assert_eq!(provider.asked(), vec![("note".into(), Some("v1".into()))]);
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn only_a_known_personal_tenant_may_skip_the_retention_check() {
    let current = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#;
    let role = ("primary/items/source/permissions?", 200, SOURCE_WRITE);
    let metadata = ("primary/items/source?plain?access", 200, current);
    for (tenant, personal) in [
        ("9188040D-6C67-4C5B-B112-36A304B66DAD", true),
        ("", false),
        ("invalid", false),
        ("00000000-0000-0000-0000-000000000000", false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let mut responses = vec![
            ("primary/root/delta", 200, SOURCE_BASELINE),
            role,
            metadata,
            role,
        ];
        if personal {
            responses.push(metadata);
        }
        let (mut engine, server) = engine_with_access(
            temp.path(),
            "user",
            responses,
            cirrove_auth::AccessMode::ReadWrite,
        )
        .await;
        Arc::get_mut(&mut engine)
            .unwrap()
            .account
            .identity
            .tenant_id = tenant.into();
        let scope = engine.scope("primary");
        crate::refresh(
            engine.provider.as_ref(),
            &scope,
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();
        let node = engine.node(&scope, "source").await.unwrap();
        let reply = engine
            .inspect_item(
                "report",
                Some((scope.clone(), node)),
                Default::default(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
        assert_eq!(reply.can_ask_to_destroy(), personal);
        assert_eq!(reply.retention_check_failed, !personal);
        assert_eq!(reply.target.is_some(), personal);
        // Replay an already confirmed selection, even if a fresh inquiry refused it.
        let target = crate::item_access::CheckedFile {
            require_delete_right: false,
            engine_instance: engine.instance,
            path: "report".into(),
            scope,
            item: "source".into(),
            version: "same".into(),
        };
        let provider = super::deletion::Destroyer::able();
        let result = engine
            .delete_with_target(
                &["report".into()],
                &provider,
                Some((&target, crate::item_access::check_deadline())),
            )
            .await;
        assert_eq!(result[0].removed, personal);
        assert_eq!(provider.asked().len(), usize::from(personal));
        if !personal {
            assert!(
                result[0]
                    .refusal
                    .as_deref()
                    .unwrap()
                    .contains("retention policy")
            );
        }
        server.await.unwrap();
        engine.stop().await;
    }
}

#[tokio::test]
async fn role_only_items_require_current_location_without_becoming_deletion_targets() {
    let file =
        r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0}"#;
    let package = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"package":{}}"#;
    let folder = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"folder":{}}"#;
    let other_drive = r#"{"id":"source","name":"report","parentReference":{"id":"root","driveId":"other"},"file":{},"size":0}"#;
    let moved_package =
        r#"{"id":"source","name":"report","parentReference":{"id":"elsewhere"},"package":{}}"#;
    for (original, status, current, expected) in [
        (file, 200, RENAMED_SOURCE, false),
        (file, 200, MOVED_SOURCE, false),
        (file, 200, other_drive, false),
        (file, 200, folder, false),
        (file, 403, "private denial", false),
        (file, 404, "private deletion", false),
        (
            file,
            200,
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000019"}}"#,
            false,
        ),
        (
            package,
            200,
            r#"{"id":"source","name":"report","parentReference":{"id":"root"},"package":{},"sharepointIds":{"tenantId":null}}"#,
            false,
        ),
        (file, 200, file, true),
        (package, 200, folder, false),
        (package, 200, moved_package, false),
        (package, 200, package, true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let path = "primary/items/source";
        let (engine, server) = engine(
            temp.path(),
            "user",
            vec![
                (path, 200, original),
                ("primary/items/source/permissions?", 200, SOURCE_WRITE),
                ("primary/items/source?access", status, current),
            ],
        )
        .await;
        let scope = engine.scope("primary");
        let selected = engine.node(&scope, "source").await.unwrap();
        let result = engine
            .inspect_item(
                "report",
                Some((scope.clone(), selected.clone())),
                Default::default(),
                None,
            )
            .await;
        assert_eq!(
            result.is_ok(),
            expected,
            "stale role or missing control, status {status}"
        );
        if let Ok(reply) = result {
            assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
            assert!(!reply.can_ask_to_destroy());
            assert!(!reply.versioned_file);
            assert!(
                reply.folder_scope.is_none()
                    && reply.target.is_none()
                    && reply.move_source.is_none()
            );
        }
        server.await.unwrap();
        assert_eq!(
            Store::open(&engine.db)
                .unwrap()
                .node(&scope, "source")
                .unwrap(),
            Some(selected)
        );
        engine.stop().await;
    }
}

#[tokio::test]
async fn read_only_role_check_does_not_promote_a_new_version_ahead_of_delta() {
    let baseline = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let versioned = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"new"}"#;
    let role = ("primary/items/source/permissions?", 200, SOURCE_READ);
    let temp = tempfile::tempdir().unwrap();
    let (engine, server) = engine(
        temp.path(),
        "user",
        vec![
            ("primary/root/delta", 200, baseline),
            role,
            ("primary/items/source?access", 200, versioned),
            role,
            ("primary/items/source?access", 403, "private denial"),
        ],
    )
    .await;
    let scope = engine.scope("primary");
    crate::refresh(
        engine.provider.as_ref(),
        &scope,
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    let before = engine.node(&scope, "source").await.unwrap();
    assert!(before.etag.is_none());
    let cursor = Store::open(&engine.db)
        .unwrap()
        .cursor(&scope)
        .unwrap()
        .unwrap();
    let reply = engine
        .inspect_item("report", None, Default::default(), None)
        .await
        .unwrap();
    assert_eq!(reply.direct_role, cirrove_core::DirectRole::Read);
    assert!(!reply.writable_mount && !reply.versioned_file);
    assert!(reply.target.is_none() && !reply.can_ask_to_destroy());
    assert!(
        engine
            .inspect_item("report", None, Default::default(), None)
            .await
            .is_err()
    );
    server.await.unwrap();
    let store = Store::open(&engine.db).unwrap();
    assert_eq!(store.node(&scope, "source").unwrap(), Some(before));
    assert!(store.cursor(&scope).unwrap().as_ref() == Some(&cursor));
    engine.stop().await;
}

#[tokio::test]
async fn optional_group_lookup_cannot_leave_a_role_at_a_renamed_path() {
    for stall in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let mut account = discovery::fixture_account(temp.path().join("mount"));
        account.identity.graph_user_id = "user".into();
        let graph = OneDrive::synthetic_loopback(account.id.clone(), &endpoint).unwrap();
        let engine = Engine::new(account, Arc::new(graph), temp.path().join("state"))
            .await
            .unwrap();
        let server = tokio::spawn(async move {
            let original = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#;
            let mut renamed = false;
            let mut stalled = None;
            // The group binding request races an external rename. Return the
            // location as it is when queried, independent of the request order.
            for _ in 0..5 {
                let (mut socket, request) = receive_request(&listener).await;
                let (code, body) = if request
                    .starts_with(b"GET /v1.0/drives/primary/items/source/permissions?")
                {
                    (
                        200,
                        r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}},{"roles":["read"],"grantedToV2":{"group":{"id":"88888888-0000-4000-8000-000000000001"}}}]}"#,
                    )
                } else if request
                    .starts_with(b"GET /v1.0/drives/primary/items/source/retentionLabel ")
                {
                    (404, "{}")
                } else if request.starts_with(
                    b"GET /v1.0/drives/primary/items/source?%24select=id%2CparentReference",
                ) {
                    if stall {
                        // Withhold the directory response until the client
                        // cancels it and completes the mandatory metadata check.
                        stalled = Some(socket);
                        continue;
                    }
                    renamed = true;
                    (403, "{}")
                } else if request
                    .starts_with(b"GET /v1.0/drives/primary/items/source?%24select=id%2Cname")
                {
                    (200, if renamed { RENAMED_SOURCE } else { original })
                } else {
                    assert!(request.starts_with(b"GET /v1.0/drives/primary/items/source "));
                    (200, original)
                };
                let response = format!(
                    "HTTP/1.1 {code} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            assert_eq!(renamed, !stall);
            assert_eq!(stalled.is_some(), stall);
        });
        let scope = engine.scope("primary");
        let file = engine.node(&scope, "source").await.unwrap();
        let deadline = crate::item_access::check_deadline();
        let reply = tokio::time::timeout_at(
            deadline,
            engine.inspect_item(
                "report",
                Some((scope, file)),
                Default::default(),
                Some(crate::item_access::GroupInquiry {
                    deadline,
                    expected_item: None,
                }),
            ),
        )
        .await
        .expect("group lookup consumed the item check deadline");
        server.await.unwrap();
        if stall {
            let reply = reply.unwrap();
            assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
            assert_eq!(reply.group_role, Some(cirrove_core::DirectRole::Unknown));
        } else {
            assert!(
                reply.is_err(),
                "returned a role after the selected file moved"
            );
        }
        engine.stop().await;
    }
}

#[tokio::test]
async fn withdrawn_mount_stops_a_checked_delete_after_the_final_metadata_read() {
    for change in ["none", "withdraw"] {
        check_local_change_during_inquiry(change, true).await;
    }
}

#[tokio::test]
async fn local_rename_during_role_check_withholds_the_old_paths_role() {
    for change in ["none", "unrelated", "rename", "replace"] {
        check_local_change_during_inquiry(change, false).await;
    }
}

#[tokio::test]
async fn local_rename_during_delete_preflight_withholds_dispatch() {
    for change in ["unrelated", "rename", "replace"] {
        check_local_change_during_inquiry(change, true).await;
    }
}

#[test]
fn pending_local_saves_follow_the_exact_drive_until_a_receipt_after_restart() {
    use crate::journal::{UploadJournal, UploadState};
    use cirrove_core::upload::UploadIntent;
    let temp = tempfile::tempdir().unwrap();
    let scope = Scope {
        account: "fixture".into(),
        provider: "onedrive".into(),
        collection: "shared".into(),
    };
    let primary = Scope {
        collection: "primary".into(),
        ..scope.clone()
    };
    let open = || UploadJournal::open(&temp.path().join("journal"), &scope.account, 4096).unwrap();
    let mut journal = open();
    let id = journal
        .enqueue(
            scope.clone(),
            UploadIntent::Replace {
                item: "report".into(),
                expected_etag: "old".into(),
            },
            &b"draft"[..],
        )
        .unwrap()
        .id;
    let claim = journal.claim_next().unwrap().unwrap();
    journal
        .stop_attempt(id, claim.attempt.unwrap(), UploadState::Failed)
        .unwrap();
    drop(journal);

    let mut journal = open();
    assert!(journal.pending_item_changes(&scope, "report").unwrap());
    assert!(!journal.pending_item_changes(&primary, "report").unwrap());
    assert!(!journal.pending_item_changes(&scope, "other").unwrap());
    journal.request_retry(id).unwrap();
    let verification = journal.claim_verification(id).unwrap();
    assert!(journal.pending_item_changes(&scope, "report").unwrap());
    journal
        .acknowledge(
            id,
            verification.attempt.unwrap(),
            Node {
                id: "report".into(),
                name: "file.txt".into(),
                parent_id: Some("folder".into()),
                kind: cirrove_core::NodeKind::File,
                etag: Some("new".into()),
                content_version: Some("v2".into()),
                size: 5,
                modified_unix: 0,
                package: false,
                target: None,
            },
        )
        .unwrap();
    assert!(!journal.pending_item_changes(&scope, "report").unwrap());
}

#[tokio::test]
async fn pending_local_saves_withhold_deletion_but_preserve_the_role() {
    for change in ["sealed", "clean", "sibling-edit", "dirty"] {
        check_local_change_during_inquiry(change, false).await;
    }
}

#[tokio::test]
async fn pending_local_saves_stop_checked_dispatch() {
    for change in ["sealed", "clean", "sibling-edit", "dirty"] {
        check_local_change_during_inquiry(change, true).await;
    }
}

async fn check_local_change_during_inquiry(change: &str, delete: bool) {
    let temp = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let mut account = discovery::fixture_account(temp.path().join("mount"));
    account.identity.graph_user_id = "user".into();
    account.label = "work".into();
    account.access = cirrove_auth::AccessMode::ReadWrite;
    let graph = OneDrive::synthetic_loopback(account.id.clone(), &endpoint).unwrap();
    let engine = Engine::new(account, Arc::new(graph), temp.path().join("state"))
        .await
        .unwrap();
    let recorder = Arc::new(super::deletion::Destroyer::able());
    let journal =
        crate::journal::UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)
            .unwrap();
    let journal = Arc::new(std::sync::Mutex::new(journal));
    let fs = crate::filesystem::CloudFs::new_experimental_writable(engine.clone(), journal.clone())
        .await
        .unwrap();
    let writer = fs.write_control().unwrap().with_provider(recorder.clone());
    let manager =
        crate::manager::Manager::with_test_mount(engine.clone(), Some(writer.clone())).await;
    let server = async {
        for (path, body) in [
            (
                "root/delta",
                r#"{"value":[{"id":"root","name":"Root","folder":{}},
                {"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"},
                {"id":"other","name":"sibling","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}],
                "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#,
            ),
            ("items/source/permissions?", SOURCE_WRITE),
            (
                "items/source/retentionLabel",
                r#"{"retentionSettings":{"isDeleteAllowed":true}}"#,
            ),
            (
                "items/source?%24select=",
                r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#,
            ),
        ] {
            let (mut client, request) = receive_request(&listener).await;
            assert!(
                request.starts_with(format!("GET /v1.0/drives/primary/{path}").as_bytes()),
                "expected {path}"
            );
            if path == "items/source?%24select=" {
                match change {
                    "dirty" | "sealed" | "clean" | "sibling-edit" => {
                        let scope = engine.scope("primary");
                        let item = if change == "sibling-edit" {
                            "other"
                        } else {
                            "source"
                        };
                        let node = engine.node(&scope, item).await.unwrap();
                        let id = {
                            let mut journal = journal.lock().unwrap();
                            let file = journal
                                .create_working(scope, node, false, &b""[..])
                                .unwrap();
                            if change != "clean" {
                                journal.write_working(file.id, 0, b"local edit").unwrap();
                            }
                            if change == "sealed" {
                                journal.seal_working(file.id).unwrap().unwrap();
                                assert!(!journal.working_file(file.id).unwrap().dirty);
                            }
                            file.id
                        };
                        writer.refresh_operation(id).await.unwrap();
                    }
                    "withdraw" => manager.status.write().await[0].mounted = false,
                    "rename" | "unrelated" | "replace" => {
                        let scope = engine.scope("primary");
                        let rename = async |item: &str, name: &str| {
                            let node = engine.node(&scope, item).await.unwrap();
                            let operation = {
                                let mut journal = journal.lock().unwrap();
                                let object =
                                    journal.observe_namespace_file(scope.clone(), node).unwrap();
                                journal
                                    .relocate_namespace_item(
                                        object.id,
                                        object.revision,
                                        "root".into(),
                                        name.into(),
                                    )
                                    .unwrap()
                            };
                            writer.refresh_operation(operation.id).await.unwrap();
                        };
                        rename(
                            if change == "unrelated" {
                                "other"
                            } else {
                                "source"
                            },
                            "renamed",
                        )
                        .await;
                        if change == "replace" {
                            rename("other", "report").await;
                        }
                        let visible = writer
                            .resolve_visible_path_mode(&engine, "report", true)
                            .await;
                        if change == "rename" {
                            assert!(visible.is_err());
                        } else {
                            let (_, node) = visible.unwrap();
                            assert_eq!(
                                node.id,
                                if change == "replace" {
                                    "other"
                                } else {
                                    "source"
                                }
                            );
                            assert_eq!(node.etag.as_deref(), Some("same"));
                        }
                    }
                    _ => {}
                }
            }
            let body = body.replace("BASE", &endpoint);
            let response = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            client.write_all(response.as_bytes()).await.unwrap();
        }
    };
    let request = async {
        let scope = engine.scope("primary");
        crate::refresh(
            engine.provider.as_ref(),
            &scope,
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();
        let target = crate::item_access::CheckedFile {
            require_delete_right: false,
            engine_instance: engine.instance,
            path: "report".into(),
            scope,
            item: "source".into(),
            version: "same".into(),
        };
        if delete {
            let reply = manager
                .remove_confirmed(
                    "work",
                    std::slice::from_ref(&target.path),
                    true,
                    Some(&target),
                )
                .await
                .unwrap();
            assert_eq!(reply[0].removed, !recorder.asked().is_empty());
            reply[0].removed
        } else {
            let request = crate::item_access::ItemAccessRequest {
                label: "work".into(),
                path: target.path,
                selection: None,
                expected_item: None,
                expected_engine: None,
                groups: false,
            };
            match manager
                .item_access(&request, crate::item_access::check_deadline())
                .await
            {
                Ok(reply) => {
                    if matches!(change, "dirty" | "sealed") {
                        assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
                        assert!(!reply.can_ask_to_destroy(), "{change} allowed confirmation");
                        assert!(reply.target.is_none() && reply.move_source.is_some());
                        assert_eq!(
                            serde_json::to_value(&reply).unwrap()["pending_local_changes"],
                            true
                        );
                        false
                    } else {
                        assert!(reply.can_ask_to_destroy());
                        true
                    }
                }
                Err(_) if matches!(change, "dirty" | "sealed") => panic!("lost role for {change}"),
                Err(_) => false,
            }
        }
    };
    let (accepted, ()) = tokio::join!(request, server);
    let valid = matches!(change, "none" | "unrelated" | "sibling-edit" | "clean");
    if matches!(change, "dirty" | "sealed") {
        let journal = journal.lock().unwrap();
        let file = journal.working_files().unwrap().pop().unwrap();
        assert_eq!(journal.read_working(file.id, 0, 20).unwrap(), b"local edit");
    }
    assert_eq!(accepted, valid, "change={change}, delete={delete}");
    assert_eq!(recorder.asked().len(), usize::from(delete && valid));
    engine.stop().await;
}

#[tokio::test]
async fn path_badge_rejects_reassigned_drive_while_metadata_is_pending() {
    let temp = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let account = discovery::fixture_account(temp.path().join("mount"));
    let selection = crate::SelectedMountRequest {
        account: account.id.clone(),
        label: account.label.clone(),
        provider: "onedrive".into(),
        drive: account.drive.id.clone(),
        root: account.root_id.clone(),
        mount: account.mount_path.clone(),
    };
    let graph = OneDrive::synthetic_loopback(account.id.clone(), &endpoint).unwrap();
    let engine = Engine::new(account, Arc::new(graph), temp.path().join("state"))
        .await
        .unwrap();
    let manager = crate::manager::Manager::with_test_mount(engine.clone(), None).await;
    let server = async {
        let (mut client, request) = receive_request(&listener).await;
        assert!(request.starts_with(b"GET /v1.0/drives/primary/items/root "));
        manager.status.write().await[0].drive_id = "another".into();
        let body = r#"{"id":"root","name":"Root","folder":{}}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(response.as_bytes()).await.unwrap();
    };
    let paths = [String::new()];
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(
            manager.selected_path_states(&selection, &paths, false),
            server
        )
    })
    .await
    .unwrap();
    assert!(result.is_err(), "returned a badge after a drive change");
    engine.stop().await;
}

#[tokio::test]
async fn child_mount_hides_the_original_folder_during_a_role_inquiry() {
    let temp = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let mut account = discovery::fixture_account(temp.path().join("mount"));
    account.identity.graph_user_id = "user".into();
    account.label = "work".into();
    let graph = OneDrive::synthetic_loopback(account.id.clone(), &endpoint).unwrap();
    let engine = Engine::new(account, Arc::new(graph), temp.path().join("state"))
        .await
        .unwrap();
    let manager = crate::manager::Manager::with_test_mount(engine.clone(), None).await;
    let folder = r#"{"id":"folder","name":"team","folder":{},"parentReference":{"id":"root"}}"#;
    let server = async {
        for (path, body) in [
            ("root ", r#"{"id":"root","name":"Root","folder":{}}"#),
            (
                "root/children ",
                r#"{"value":[{"id":"folder","name":"team","folder":{},"parentReference":{"id":"root"}}]}"#,
            ),
            ("folder/permissions?", SOURCE_WRITE),
            ("folder/retentionLabel ", r#"{"retentionSettings":{}}"#),
            ("folder?%24select=", folder),
        ] {
            let (mut client, request) = receive_request(&listener).await;
            assert!(
                request.starts_with(format!("GET /v1.0/drives/primary/items/{path}").as_bytes())
            );
            if path == "folder/permissions?" {
                let mut status = manager.status.write().await;
                let mut child = status[0].clone();
                child.label = "personal".into();
                child.account_id = uuid::Uuid::new_v4().to_string();
                child.mount_path.push("team");
                status.push(child);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            client.write_all(response.as_bytes()).await.unwrap();
        }
    };
    let inquiry = crate::item_access::handle(r#"{"label":"work","path":"team"}"#, Some(&manager));
    let (reply, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(inquiry, server)
    })
    .await
    .unwrap();
    assert!(
        reply.refusal.is_some(),
        "returned a role for a hidden folder"
    );
    assert_eq!(reply.direct_role, cirrove_core::DirectRole::Unknown);
    assert!(reply.folder_scope.is_none());
    engine.stop().await;
}

#[tokio::test]
async fn withdrawn_connection_cannot_publish_an_in_flight_role() {
    let temp = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let mut account = discovery::fixture_account(temp.path().join("mount"));
    account.identity.graph_user_id = "user".into();
    account.label = "work".into();
    let graph = OneDrive::synthetic_loopback(account.id.clone(), &endpoint).unwrap();
    let engine = Engine::new(account, Arc::new(graph), temp.path().join("state"))
        .await
        .unwrap();
    let manager = crate::manager::Manager::with_test_mount(engine.clone(), None).await;
    let root = r#"{"id":"root","name":"Root","folder":{}}"#;
    let server = async {
        for (index, body) in [root, SOURCE_WRITE, root].into_iter().enumerate() {
            let (mut socket, request) = receive_request(&listener).await;
            if index == 1 {
                assert!(request.starts_with(b"GET /v1.0/drives/primary/items/root/permissions?"));
                manager.status.write().await.clear();
            } else if index == 2 {
                assert!(
                    request.starts_with(b"GET /v1.0/drives/primary/items/root?%24select=id%2Cname")
                );
            } else {
                assert!(request.starts_with(b"GET /v1.0/drives/primary/items/root "));
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    };
    let inquiry = crate::item_access::handle(r#"{"label":"work","path":"."}"#, Some(&manager));
    let (reply, ()) = tokio::join!(inquiry, server);
    assert!(
        reply.refusal.is_some(),
        "returned a role after the connection was withdrawn"
    );
    assert_eq!(reply.direct_role, cirrove_core::DirectRole::Unknown);
    assert!(reply.folder_scope.is_none());
    engine.stop().await;
}

#[tokio::test]
async fn restarted_account_does_not_reuse_the_previous_access_instance() {
    let temp = tempfile::tempdir().unwrap();
    let root = (
        "primary/items/root",
        200,
        r#"{"id":"root","name":"Root","folder":{}}"#,
    );
    let role = ("primary/items/root/permissions?", 200, SOURCE_READ);
    let checked = ("primary/items/root?access", 200, root.2);
    // The second engine finds the same root in the persisted index.
    let (first, server) = engine(
        temp.path(),
        "user",
        vec![root, role, checked, role, checked],
    )
    .await;
    let before = first
        .inspect_item(".", None, Default::default(), None)
        .await
        .unwrap();
    let account = first.account.clone();
    let provider = first.provider.clone();
    first.stop().await;
    drop(first);
    let second = Engine::new(account, provider, temp.path().to_owned())
        .await
        .unwrap();
    let after = second
        .inspect_item(".", None, Default::default(), None)
        .await
        .unwrap();
    assert_eq!(before.folder_scope, after.folder_scope);
    assert_eq!(before.direct_role, after.direct_role);
    assert_ne!(
        before.engine_instance.unwrap(),
        after.engine_instance.unwrap()
    );
    server.await.unwrap();
    second.stop().await;
}

#[tokio::test]
async fn restarted_engine_rejects_an_earlier_confirmation_for_the_same_file() {
    let temp = tempfile::tempdir().unwrap();
    let role = ("primary/items/source/permissions?", 200, SOURCE_WRITE);
    let policy = ("primary/items/source/retentionLabel", 404, "{}");
    let metadata = (
        "primary/items/source?access",
        200,
        r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#,
    );
    let (first, server) = engine_with_access(
        temp.path(),
        "user",
        vec![
            ("primary/root/delta", 200, SOURCE_BASELINE),
            role,
            policy,
            metadata,
            role,
            policy,
            metadata,
            role,
            policy,
            metadata,
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let scope = first.scope("primary");
    crate::refresh(
        first.provider.as_ref(),
        &scope,
        &first.db,
        false,
        &first.cancel,
        None,
    )
    .await
    .unwrap();
    let node = first.node(&scope, "source").await.unwrap();
    let before = first
        .inspect_item(
            "report",
            Some((scope.clone(), node.clone())),
            Default::default(),
            None,
        )
        .await
        .unwrap();
    assert!(before.can_ask_to_destroy());
    let saved = serde_json::to_vec(&before.target.unwrap()).unwrap();
    let account = first.account.clone();
    let provider = first.provider.clone();
    first.stop().await;
    drop(first);
    let second = Engine::new(account, provider, temp.path().to_owned())
        .await
        .unwrap();
    let old = serde_json::from_slice(&saved).unwrap();
    let recorder = super::deletion::Destroyer::able();
    let paths = ["report".into()];
    let stale = second
        .delete_with_target(
            &paths,
            &recorder,
            Some((&old, crate::item_access::check_deadline())),
        )
        .await;
    assert!(
        !stale[0].removed && recorder.asked().is_empty(),
        "old confirmation reached the mutation provider"
    );
    let fresh = second
        .inspect_item("report", Some((scope, node)), Default::default(), None)
        .await
        .unwrap();
    assert!(fresh.can_ask_to_destroy());
    let reply = second
        .delete_with_target(
            &paths,
            &recorder,
            Some((
                fresh.target.as_ref().unwrap(),
                crate::item_access::check_deadline(),
            )),
        )
        .await;
    assert!(reply[0].removed);
    assert_eq!(
        recorder.asked(),
        vec![("source".into(), Some("same".into()))]
    );
    server.await.unwrap();
    second.stop().await;
}

#[tokio::test]
async fn role_comparison_never_combines_two_permission_listings() {
    let temp = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let mut account = discovery::fixture_account(temp.path().join("mount"));
    account.identity.graph_user_id = "user".into();
    let graph = OneDrive::synthetic_loopback(account.id.clone(), &endpoint).unwrap();
    let engine = Engine::new(account, Arc::new(graph), temp.path().join("state"))
        .await
        .unwrap();
    let server = tokio::spawn(async move {
        let folder = r#"{"id":"folder","name":"Team","parentReference":{"driveId":"primary","id":"root"},"folder":{},"sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018"}}"#;
        let mut listings = 0;
        let mut reads = 0;
        let mut memberships = 0;
        while reads < 2 {
            let (mut client, request) = receive_request(&listener).await;
            let body = if request.starts_with(b"GET /v1.0/drives/primary/items/folder/permissions?")
            {
                listings += 1;
                // The user loses direct Write at the same time that the group
                // gains Write. No single listing grants Write to both.
                if listings == 1 {
                    r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}},{"roles":["read"],"grantedToV2":{"group":{"id":"88888888-0000-4000-8000-000000000001"}}}]}"#
                } else {
                    r#"{"value":[{"roles":["write"],"grantedToV2":{"group":{"id":"88888888-0000-4000-8000-000000000001"}}}]}"#
                }
            } else if request.starts_with(b"GET /v1.0/drives/primary/items/folder/retentionLabel ")
            {
                r#"{"retentionSettings":{}}"#
            } else if request.starts_with(b"POST /v1.0/me/checkMemberGroups ") {
                memberships += 1;
                let expected = br#"{"groupIds":["88888888-0000-4000-8000-000000000001"]}"#;
                let mut payload = vec![0; expected.len()];
                client.read_exact(&mut payload).await.unwrap();
                assert_eq!(payload, expected);
                r#"{"value":["88888888-0000-4000-8000-000000000001"]}"#
            } else {
                if request.starts_with(b"GET /v1.0/drives/primary/items/folder ")
                    || request
                        .starts_with(b"GET /v1.0/drives/primary/items/folder?%24select=id%2Cname")
                {
                    reads += 1;
                } else {
                    assert!(request.starts_with(b"GET /v1.0/drives/primary/items/folder?"));
                }
                folder
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            client.write_all(response.as_bytes()).await.unwrap();
        }
        (listings, memberships)
    });
    let scope = engine.scope("primary");
    let node = engine.node(&scope, "folder").await.unwrap();
    let reply = engine
        .inspect_item(
            "Team",
            Some((scope, node)),
            Default::default(),
            Some(crate::item_access::GroupInquiry {
                deadline: crate::item_access::check_deadline(),
                expected_item: None,
            }),
        )
        .await
        .unwrap();
    let counts = server.await.unwrap();
    assert_eq!(reply.direct_role, cirrove_core::DirectRole::Write);
    assert_eq!(reply.group_role, Some(cirrove_core::DirectRole::Read));
    assert_eq!(counts, (1, 1));
    engine.stop().await;
}

#[tokio::test]
async fn deferred_group_lookup_has_its_own_timeout_without_a_service_budget() {
    use cirrove_core::{CancellationToken, ProviderError, ReadProvider};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
    let graph = OneDrive::synthetic_loopback("fixture".into(), &endpoint).unwrap();
    let scope = cirrove_core::Scope {
        provider: "onedrive".into(),
        account: "fixture".into(),
        collection: "drive".into(),
    };
    let cancel = CancellationToken::new();
    let query = graph.item_roles_with_groups(
        &scope,
        "file",
        "user",
        "00000000-0000-4000-8000-000000000018",
        std::time::SystemTime::now(),
        &cancel,
    );
    let listing = async {
        let (mut client, request) = receive_request(&listener).await;
        assert!(request.starts_with(b"GET /v1.0/drives/drive/items/file/permissions?"));
        let body = r#"{"value":[{"roles":["read"],"grantedToV2":{"group":{"id":"88888888-0000-4000-8000-000000000001"}}}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(response.as_bytes()).await.unwrap();
    };
    let (_, response) = tokio::join!(listing, query);
    let mut lookup = response.unwrap().1.unwrap();
    let (client, request) = tokio::select! {
        pair = receive_request(&listener) => pair,
        _ = &mut lookup => panic!("missing tenant lookup"),
    };
    assert!(request.starts_with(b"GET /v1.0/drives/drive/items/file?"));
    // Leave the connection open. No service deadline and no cancellation.
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(9)).await;
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), lookup).await;
    drop(client);
    assert!(matches!(result, Ok(Err(ProviderError::Unavailable))));
}

#[tokio::test]
async fn cached_views_refuse_misplaced_account_and_provider_rows() {
    let temp = tempfile::tempdir().unwrap();
    let current = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#;
    let (engine, server) = changed_source(temp.path(), SOURCE_READ, current).await;
    let own = engine.scope("primary");
    let file = engine.node(&own, "source").await.unwrap();
    let root = engine.node(&own, "root").await.unwrap();
    for scope in [
        Scope {
            account: uuid::Uuid::new_v4().to_string(),
            ..own.clone()
        },
        Scope {
            provider: "other".into(),
            ..own.clone()
        },
    ] {
        {
            let mut store = Store::open(&engine.db).unwrap();
            store.observe_node(&scope, &root).unwrap();
            store
                .observe_directory(&scope, "root", std::slice::from_ref(&file))
                .unwrap();
        }
        assert!(
            engine
                .inspect_item(
                    "report",
                    Some((scope.clone(), file.clone())),
                    Default::default(),
                    None
                )
                .await
                .is_err()
        );
        assert!(engine.materialise_pin(&scope, &file).await.is_err());
        assert!(engine.status_node(&scope, "source", true).await.is_err());
        assert!(engine.status_children(&scope, "root", true).await.is_err());
        assert!(engine.subtree_files(&scope, "root").await.is_err());
        assert!(engine.relative_path_of(&scope, "source").await.is_none());
        assert!(engine.cached_recovery_name(&scope, "source").is_err());
        let states = engine
            .path_states_resolved_mode(
                vec![
                    ("foreign".into(), Ok((scope.clone(), file.clone()))),
                    ("report".into(), Ok((own.clone(), file.clone()))),
                ],
                true,
            )
            .await
            .unwrap();
        assert!(states[0].refusal.is_some() && states[0].item.is_empty() && !states[0].can_pin);
        assert!(states[1].refusal.is_none() && states[1].item == "source");
    }
    let allowed = engine
        .inspect_item("report", Some((own, file)), Default::default(), None)
        .await
        .unwrap();
    assert_eq!(allowed.direct_role, cirrove_core::DirectRole::Read);
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn offline_registry_rejects_foreign_reservations_and_releases() {
    let temp = tempfile::tempdir().unwrap();
    let (engine, server) = engine(temp.path(), "first", vec![]).await;
    server.await.unwrap();
    let own = engine.scope("primary");
    for scope in [
        Scope {
            account: uuid::Uuid::new_v4().to_string(),
            ..own.clone()
        },
        Scope {
            provider: "other".into(),
            ..own.clone()
        },
    ] {
        let before = engine.kept_generation();
        assert!(
            engine
                .pin(scope.clone(), "foreign".into(), false, 0)
                .await
                .is_err()
        );
        assert!(engine.pin_status().await.unwrap().is_empty());
        let key = serde_json::to_string(&scope).unwrap();
        // Simulate an existing misplaced row without relying on the public setter.
        Store::open(&engine.db)
            .unwrap()
            .pin(&key, "foreign", false, 0, 100)
            .unwrap()
            .unwrap();
        assert!(engine.pin_status().await.unwrap().is_empty());
        assert!(engine.unpin(scope, "foreign".into()).await.is_err());
        assert!(
            Store::open(&engine.db)
                .unwrap()
                .pins()
                .unwrap()
                .iter()
                .any(|p| p.scope == key)
        );
        assert_eq!(before, engine.kept_generation());
    }
    engine.stop().await;
}

#[tokio::test]
async fn simultaneous_accounts_keep_same_path_bytes_pins_and_roles_separate_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let listing = r#"{"value":[{"id":"root","name":"Root","folder":{}},
        {"id":"same","name":"report","parentReference":{"id":"root"},"file":{},"size":5,"eTag":"v1"}],
        "@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let file = r#"{"id":"same","name":"report","parentReference":{"id":"root","driveId":"primary"},"file":{},"size":5,"eTag":"v1","@microsoft.graph.downloadUrl":"BASEcontent"}"#;
    let roles = r#"{"value":[{"roles":["read"],"grantedToV2":{"user":{"id":"first"}}},
        {"roles":["write"],"grantedToV2":{"user":{"id":"second"}}}]}"#;
    let replies = |bytes| {
        vec![
            ("primary/root/delta", 200, listing),
            ("primary/items/same", 200, file),
            ("content", 206, bytes),
            ("primary/items/same", 200, file),
            ("primary/items/same/permissions?", 200, roles),
            ("primary/items/same/retentionLabel", 404, "{}"),
            ("primary/items/same?access", 200, file),
        ]
    };
    let ((a, first), (b, second)) = tokio::join!(
        engine(state, "first", replies("north")),
        engine(state, "second", replies("south"))
    );
    let exercise = async |owner: &Arc<Engine>, pinned: bool, bytes: &[u8]| {
        let scope = owner.scope("primary");
        crate::refresh(
            owner.provider.as_ref(),
            &scope,
            &owner.db,
            false,
            &owner.cancel,
            None,
        )
        .await
        .unwrap();
        let file = owner.node(&scope, "same").await.unwrap();
        if pinned {
            owner
                .pin(
                    scope.clone(),
                    file.id.clone(),
                    false,
                    crate::content::stored_bytes(file.size),
                )
                .await
                .unwrap()
                .unwrap();
            assert_eq!(owner.materialise_pin(&scope, &file).await.unwrap(), 1);
        }
        assert_eq!(
            owner
                .cache
                .read(owner.provider.as_ref(), &scope, &file, 0, 5, &owner.cancel)
                .await
                .unwrap(),
            bytes
        );
        let reply = owner
            .inspect_item("report", None, Default::default(), None)
            .await
            .unwrap();
        assert!(!reply.can_ask_to_destroy());
        reply.direct_role
    };
    let roles = tokio::join!(exercise(&a, true, b"north"), exercise(&b, false, b"south"));
    assert_eq!(
        roles,
        (
            cirrove_core::DirectRole::Read,
            cirrove_core::DirectRole::Write
        )
    );
    first.await.unwrap();
    second.await.unwrap();
    let verify = async |owner: &Arc<Engine>, pinned: bool, bytes: &[u8]| {
        let states = owner.cached_path_states(&["report".into()]).await.unwrap();
        assert_eq!(states[0].pinned.as_deref(), pinned.then_some("direct"));
        assert_eq!(states[0].resident, 5);
        assert_eq!(owner.pin_status().await.unwrap().len(), usize::from(pinned));
        let scope = owner.scope("primary");
        let file = owner.status_node(&scope, "same", true).await.unwrap();
        assert_eq!(
            owner
                .cache
                .read(owner.provider.as_ref(), &scope, &file, 0, 5, &owner.cancel)
                .await
                .unwrap(),
            bytes
        );
    };
    let reopen = async |owner: Arc<Engine>| {
        let account = owner.account.clone();
        let graph = owner.provider.clone();
        owner.stop().await;
        drop(owner);
        Engine::new(account, graph, state.to_owned()).await.unwrap()
    };
    // Both endpoints are gone. Restart one engine while the other stays open.
    let (a, ()) = tokio::join!(reopen(a), verify(&b, false, b"south"));
    let (b, ()) = tokio::join!(reopen(b), verify(&a, true, b"north"));
    assert!(a.unpin(a.scope("primary"), "same".into()).await.unwrap());
    tokio::join!(verify(&a, false, b"north"), verify(&b, false, b"south"));
    a.stop().await;
    b.stop().await;
}

#[tokio::test]
async fn unchanged_aliases_follow_a_moved_folder_and_stop_at_its_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let primary = r#"{"value":[
        {"id":"root","name":"Root","folder":{}},
        {"id":"first","name":"First","parentReference":{"id":"root"},
         "remoteItem":{"id":"target","folder":{},"parentReference":{"driveId":"shared"}}},
        {"id":"second","name":"Second","parentReference":{"id":"root"},
         "remoteItem":{"id":"target","folder":{},"parentReference":{"driveId":"shared"}}},
        {"id":"target","name":"Local","folder":{},"parentReference":{"id":"root"}},
        {"id":"file","name":"report","file":{},"size":0,"eTag":"local","parentReference":{"id":"target"}}
    ],"@odata.deltaLink":"BASEdrives/primary/root/delta?step=2"}"#;
    let shared = r#"{"value":[
        {"id":"root","name":"Shared","folder":{}},
        {"id":"other","name":"Other","folder":{},"parentReference":{"id":"root"}},
        {"id":"target","name":"Old","folder":{},"parentReference":{"id":"root"}},
        {"id":"file","name":"report","file":{},"size":0,"eTag":"remote","parentReference":{"id":"target"}}
    ],"@odata.deltaLink":"BASEdrives/shared/root/delta?step=2"}"#;
    let moved = r#"{"value":[
        {"id":"target","name":"New","folder":{},"parentReference":{"id":"other"}}
    ],"@odata.deltaLink":"BASEdrives/shared/root/delta?step=3"}"#;
    let deleted = r#"{"value":[{"id":"target","deleted":{}}],
        "@odata.deltaLink":"BASEdrives/shared/root/delta?step=4"}"#;
    let (engine, server) = engine_with_access(
        temp.path(),
        "user",
        vec![
            ("primary/root/delta", 200, primary),
            ("shared/root/delta", 200, shared),
            ("shared/root/delta?step=2", 200, moved),
            ("shared/root/delta?step=3", 200, deleted),
            ("shared/items/target", 404, "{}"),
            ("shared/items/target", 404, "{}"),
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let paths = ["First/report", "Second/report", "Local/report"].map(String::from);
    let linked = engine.scope("shared");
    let journal = Arc::new(std::sync::Mutex::new(
        crate::journal::UploadJournal::open(&temp.path().join("journal"), &engine.account.id, 4096)
            .unwrap(),
    ));
    let edit = cirrove_core::upload::UploadIntent::Replace {
        item: "file".into(),
        expected_etag: "remote".into(),
    };
    let mut mounted = None;
    for (step, drive) in ["primary", "shared", "shared", "shared"]
        .into_iter()
        .enumerate()
    {
        crate::refresh(
            engine.provider.as_ref(),
            &engine.scope(drive),
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();
        if step == 0 {
            continue;
        }
        {
            let store = Store::open(&engine.db).unwrap();
            for (parent, name, present) in [("root", "Old", step == 1), ("other", "New", step == 2)]
            {
                let child = store.child(&linked, parent, name).unwrap().unwrap();
                assert_eq!(
                    child.as_ref().map(|n| n.id.as_str()),
                    present.then_some("target")
                );
            }
            for alias in ["First", "Second"] {
                assert!(
                    store
                        .child(&engine.scope("primary"), "root", alias)
                        .unwrap()
                        .flatten()
                        .is_some()
                );
            }
        }
        if step == 1 {
            journal
                .lock()
                .unwrap()
                .enqueue(linked.clone(), edit.clone(), &b"edited"[..])
                .unwrap();
            mounted = Some(
                crate::filesystem::CloudFs::new_experimental_writable(
                    engine.clone(),
                    journal.clone(),
                )
                .await
                .unwrap(),
            );
        }
        let writer = mounted.as_ref().unwrap().write_control().unwrap();
        let cached = engine.cached_path_states(&paths).await.unwrap();
        assert_eq!(cached.len(), paths.len());
        for (path, status) in paths.iter().zip(cached) {
            let local = path.starts_with("Local/");
            let reachable = local || step != 3;
            assert_eq!(status.refusal.is_none(), reachable, "{step} {path}");
            let visible = writer.resolve_visible_path_mode(&engine, path, true).await;
            assert_eq!(visible.is_ok(), reachable, "writable {step} {path}");
            if let Ok((scope, _)) = visible {
                assert_eq!(
                    scope,
                    engine.scope(if local { "primary" } else { "shared" })
                );
            }
            let request = crate::PinRequest {
                path: Some(path.clone()),
                ..Default::default()
            };
            let resolved = engine.resolve_tracking_links(&request, None).await;
            if !reachable {
                assert!(resolved.is_err());
                continue;
            }
            let (scope, node) = resolved.unwrap();
            assert_eq!(
                scope,
                engine.scope(if local { "primary" } else { "shared" })
            );
            assert_eq!(node.id, "file");
            assert_eq!(
                node.etag.as_deref(),
                Some(if local { "local" } else { "remote" })
            );
        }
        let queue = journal.lock().unwrap();
        let rows = queue.list(0, 2).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].scope, linked);
        assert_eq!(rows[0].intent, edit);
        assert_eq!(
            std::io::read_to_string(queue.payload(rows[0].id).unwrap()).unwrap(),
            "edited"
        );
    }
    server.await.unwrap();
}

#[tokio::test]
async fn sharepoint_item_rights_veto_confirmation_and_rechecked_delete() {
    let temp = tempfile::tempdir().unwrap();
    let root = r#"{"id":"root","name":"Root","folder":{}}"#;
    let children = r#"{"value":[{"id":"report","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"v1"}]}"#;
    let write = r#"{"value":[{"roles":["write"],"grantedToV2":{"user":{"id":"user"}}}]}"#;
    let policy = "primary/items/report/retentionLabel";
    let query = "primary/items/report/permissions?";
    let access = "primary/items/report?access";
    let permitted = r#"{"id":"report","name":"report","parentReference":{"id":"root","driveId":"primary"},"file":{},"size":0,"eTag":"v1",
        "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17"},
        "listItem":{"id":"17","fields":{"FileLeafRef":"report","PermMask":"0x000000000000000f"}}}"#;
    let unreported = r#"{"id":"report","name":"report","parentReference":{"id":"root","driveId":"primary"},"file":{},"size":0,"eTag":"v1",
        "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17"},
        "listItem":{"id":"17","fields":{"FileLeafRef":"report"}}}"#;
    let other_list = r#"{"id":"report","name":"report","parentReference":{"id":"root","driveId":"primary"},"file":{},"size":0,"eTag":"v1",
        "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17","listId":"aaaaaaaa-0000-4000-8000-000000000001"},
        "listItem":{"id":"17","sharepointIds":{"listId":"bbbbbbbb-0000-4000-8000-000000000002"},"fields":{"FileLeafRef":"report","PermMask":"0xf"}}}"#;
    let other_list_without_mask = r#"{"id":"report","name":"report","parentReference":{"id":"root","driveId":"primary"},"file":{},"size":0,"eTag":"v1",
        "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17","listId":"aaaaaaaa-0000-4000-8000-000000000001"},
        "listItem":{"id":"17","sharepointIds":{"listId":"bbbbbbbb-0000-4000-8000-000000000002"},"fields":{"FileLeafRef":"report"}}}"#;
    let denied = r#"{"id":"report","name":"report","parentReference":{"id":"root","driveId":"primary"},"file":{},"size":0,"eTag":"v1",
        "sharepointIds":{"tenantId":"00000000-0000-4000-8000-000000000018","listItemId":"17"},
        "listItem":{"id":"17","fields":{"FileLeafRef":"report","PermMask":"0x5"}}}"#;
    let (engine, server) = engine_with_access(
        temp.path(),
        "user",
        vec![
            ("primary/items/root", 200, root),
            ("primary/items/root/children", 200, children),
            (query, 200, write),
            (policy, 404, "{}"),
            (access, 200, permitted),
            (query, 200, write),
            (policy, 404, "{}"),
            (access, 200, unreported),
            (query, 200, write),
            (policy, 404, "{}"),
            (access, 200, other_list),
            (query, 200, write),
            (policy, 404, "{}"),
            (access, 200, other_list_without_mask),
            (query, 200, write),
            (policy, 404, "{}"),
            (access, 200, denied),
            (query, 200, write),
            (policy, 404, "{}"),
            (access, 200, denied),
            (query, 200, write),
            (policy, 404, "{}"),
            (access, 200, permitted),
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let first = engine
        .inspect_item("report", None, Default::default(), None)
        .await
        .unwrap();
    let target = first.target.as_ref().unwrap();
    let provider = super::deletion::Destroyer::able();
    // Missing mask, another list with and without a mask, then a matching
    // entry without Delete. None may dispatch even with prior confirmation.
    for _ in 0..4 {
        let reply = engine
            .delete_with_target(
                &["report".into()],
                &provider,
                Some((target, crate::item_access::check_deadline())),
            )
            .await;
        assert!(!reply[0].removed && provider.asked().is_empty());
    }
    let latest = engine
        .inspect_item("report", None, Default::default(), None)
        .await
        .unwrap();
    assert!(latest.target.is_none() && !latest.can_ask_to_destroy());
    let wire = serde_json::to_value(&latest).unwrap();
    assert_eq!(
        wire["item_rights"],
        serde_json::json!({"add":false,"edit":true,"delete":false})
    );
    assert!(!wire.to_string().contains("PermMask"));
    let reply = engine
        .delete_with_target(
            &["report".into()],
            &provider,
            Some((target, crate::item_access::check_deadline())),
        )
        .await;
    assert!(reply[0].removed);
    assert_eq!(provider.asked(), vec![("report".into(), Some("v1".into()))]);
    server.await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn retention_resource_change_after_confirmation_stops_permanent_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let role = ("primary/items/source/permissions?", 200, SOURCE_WRITE);
    let policy = "primary/items/source/retentionLabel";
    let current = r#"{"id":"source","name":"report","parentReference":{"id":"root"},"file":{},"size":0,"eTag":"same"}"#;
    let (engine, server) = engine_with_access(
        temp.path(),
        "user",
        vec![
            ("primary/root/delta", 200, SOURCE_BASELINE),
            role,
            (policy, 200, r#"{"@odata.context":"https://graph.microsoft.com/v1.0/$metadata#drives('primary')/items('source')/retentionLabel/$entity","retentionSettings":{"isDeleteAllowed":true}}"#),
            ("primary/items/source?access", 200, current),
            role,
            (policy, 200, r#"{"@odata.context":"https://graph.microsoft.com/v1.0/$metadata#drives('primary')/items('other')/retentionLabel/$entity","retentionSettings":{"isDeleteAllowed":true}}"#),
        ],
        cirrove_auth::AccessMode::ReadWrite,
    )
    .await;
    let scope = engine.scope("primary");
    crate::refresh(
        engine.provider.as_ref(),
        &scope,
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await
    .unwrap();
    let node = engine.node(&scope, "source").await.unwrap();
    let first = engine
        .inspect_item("report", Some((scope, node)), Default::default(), None)
        .await
        .unwrap();
    assert!(first.can_ask_to_destroy());
    let provider = super::deletion::Destroyer::able();
    let reply = engine
        .delete_with_target(
            &["report".into()],
            &provider,
            Some((
                first.target.as_ref().unwrap(),
                crate::item_access::check_deadline(),
            )),
        )
        .await;
    assert!(!reply[0].removed && provider.asked().is_empty());
    assert!(
        reply[0]
            .refusal
            .as_deref()
            .unwrap()
            .contains("retention policy")
    );
    server.await.unwrap();
    engine.stop().await;
}
