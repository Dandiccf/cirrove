#![allow(clippy::unwrap_used)]

use super::*;
use cirrove_core::{Change, Checkpoint, FeedMode, MetadataProvider, StaticToken};
use secrecy::SecretString;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

pub(super) struct Step {
    namespace: &'static str,
    method: &'static str,
    endpoint: &'static str,
    args: Value,
    request_body: Option<Vec<u8>>,
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Step {
    fn for_namespace(mut self, namespace: &'static str) -> Self {
        self.namespace = namespace;
        self
    }
}

pub(super) fn rpc(endpoint: &'static str, args: Value, result: Value) -> Step {
    rpc_status(endpoint, args, 200, result)
}

pub(super) fn rpc_status(endpoint: &'static str, args: Value, status: u16, result: Value) -> Step {
    Step {
        namespace: "31",
        method: "POST",
        endpoint,
        args,
        request_body: None,
        status,
        headers: String::new(),
        body: serde_json::to_vec(&result).unwrap(),
    }
}

pub(super) fn content(
    endpoint: &'static str,
    args: Value,
    expected_body: &[u8],
    status: u16,
    result: Value,
) -> Step {
    Step {
        namespace: "31",
        method: "POST",
        endpoint,
        args,
        request_body: Some(expected_body.to_vec()),
        status,
        headers: String::new(),
        body: serde_json::to_vec(&result).unwrap(),
    }
}

fn range(status: u16, revision: &str, content_range: &str, bytes: &[u8]) -> Step {
    let result = json!({"id":"id:file", "rev": revision, "size": 4});
    range_result(status, result, content_range, bytes)
}

fn range_result(status: u16, result: Value, content_range: &str, bytes: &[u8]) -> Step {
    Step {
        namespace: "31",
        method: "GET",
        endpoint: "download",
        args: json!({"path":"rev:0102030405060708"}),
        request_body: None,
        status,
        headers: format!("Dropbox-API-Result: {result}\r\nContent-Range: {content_range}\r\n"),
        body: bytes.into(),
    }
}

async fn request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut buffer = Vec::new();
    let header_end = loop {
        let mut bytes = [0; 1024];
        let count = stream.read(&mut bytes).await.unwrap();
        assert!(count > 0);
        buffer.extend_from_slice(&bytes[..count]);
        assert!(buffer.len() <= 65536);
        if let Some(position) = buffer.windows(4).position(|line| line == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let headers = String::from_utf8(buffer[..header_end].to_vec()).unwrap();
    let length: usize = header(&headers, "content-length")
        .unwrap_or("0")
        .parse()
        .unwrap();
    let mut body = buffer.split_off(header_end);
    let received = body.len();
    assert!(length <= 4 * 1024 * 1024 && received <= length);
    body.resize(length, 0);
    stream.read_exact(&mut body[received..]).await.unwrap();
    (headers, body)
}

fn header<'a>(headers: &'a str, key: &str) -> Option<&'a str> {
    headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(name, value)| name.eq_ignore_ascii_case(key).then_some(value.trim()))
}

pub(super) async fn fixture(steps: Vec<Step>) -> (DropboxProvider, Scope, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/2/files/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        for step in steps {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let (headers, body) = request(&mut stream).await;
            assert_eq!(
                headers.lines().next().unwrap(),
                format!("{} /2/files/{} HTTP/1.1", step.method, step.endpoint)
            );
            if step.endpoint == "list_folder/longpoll" {
                assert!(header(&headers, "authorization").is_none());
                assert!(header(&headers, "dropbox-api-path-root").is_none());
            } else {
                assert_eq!(
                    header(&headers, "authorization"),
                    Some("Bearer fixture-token")
                );
                let root: Value =
                    serde_json::from_str(header(&headers, "dropbox-api-path-root").unwrap())
                        .unwrap();
                assert_eq!(
                    root,
                    json!({".tag":"namespace_id", "namespace_id": step.namespace})
                );
            }
            if step.method == "GET" {
                let args: Value =
                    serde_json::from_str(header(&headers, "dropbox-api-arg").unwrap()).unwrap();
                assert_eq!(args, step.args);
                assert_eq!(header(&headers, "range"), Some("bytes=1-3"));
            } else if let Some(expected) = step.request_body.as_ref() {
                let encoded = header(&headers, "dropbox-api-arg").unwrap();
                assert!(encoded.is_ascii());
                assert_eq!(serde_json::from_str::<Value>(encoded).unwrap(), step.args);
                assert_eq!(
                    header(&headers, "content-type"),
                    Some("application/octet-stream")
                );
                assert_eq!(&body, expected);
            } else {
                let args: Value = serde_json::from_slice(&body).unwrap();
                for (key, value) in step.args.as_object().unwrap() {
                    assert_eq!(&args[key], value);
                }
            }
            if step.status == 0 {
                // Drop the connection after checking the complete request.
                continue;
            }
            let reply = format!(
                "HTTP/1.1 {} Synthetic\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
                step.status,
                step.body.len(),
                step.headers
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
            stream.write_all(&step.body).await.unwrap();
        }
    });
    let provider = DropboxProvider::build(
        "account".into(),
        "31".into(),
        Arc::new(StaticToken(SecretString::from("fixture-token"))),
        &endpoint,
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let scope = provider.scope.clone();
    (provider, scope, task)
}

pub(super) fn file(name: &str, path: &str) -> Value {
    json!({".tag":"file", "id":"id:file", "name": name, "path_lower": path,
        "rev":"0102030405060708", "size":4, "server_modified":"2026-01-02T03:04:05Z"})
}

pub(super) fn folder(name: &str, path: &str) -> Value {
    json!({".tag":"folder", "id":"id:folder", "name": name, "path_lower": path})
}

fn listing(cursor: &str, has_more: bool, entries: Vec<Value>) -> Value {
    json!({"cursor":cursor, "has_more":has_more, "entries":entries})
}

fn upsert(change: &Change) -> &Node {
    let Change::Upsert(node) = change else {
        panic!("expected a snapshot upsert")
    };
    node
}

#[tokio::test]
async fn snapshot_resumes_stable_folder_traversal_across_pages_and_moves() {
    let root_args = json!({"path":"", "recursive":false, "include_deleted":false,
        "include_mounted_folders":false, "include_non_downloadable_files":false});
    let (provider, scope, task) = fixture(vec![
        rpc(
            "list_folder",
            root_args.clone(),
            listing("root-resume", true, vec![folder("Original", "/original")]),
        ),
        rpc(
            "get_metadata",
            json!({"path":"id:folder"}),
            folder("Original", "/original"),
        ),
        rpc(
            "list_folder",
            json!({"path":"id:folder"}),
            listing(
                "folder-resume",
                true,
                vec![file("Report", "/original/report")],
            ),
        ),
        rpc(
            "list_folder/continue",
            json!({"cursor":"folder-resume"}),
            listing("folder-done", false, vec![]),
        ),
        rpc(
            "list_folder/continue",
            json!({"cursor":"root-resume"}),
            listing("root-done", false, vec![]),
        ),
        rpc(
            "list_folder",
            root_args,
            listing(
                "root-done",
                false,
                vec![folder("Renamed", "/renamed"), file("Report", "/report")],
            ),
        ),
        rpc(
            "get_metadata",
            json!({"path":"id:folder"}),
            folder("Renamed", "/renamed"),
        ),
        rpc(
            "list_folder",
            json!({"path":"id:folder"}),
            listing("empty-folder", false, vec![]),
        ),
    ])
    .await;
    let cancel = CancellationToken::new();
    assert_eq!(provider.feed_mode(), FeedMode::FullSnapshot);
    let root = provider.changes(&scope, None, &cancel).await.unwrap();
    assert_eq!(upsert(&root.changes[0]).id, ROOT_ID);
    assert_eq!(upsert(&root.changes[1]).id, "id:folder");
    assert_eq!(upsert(&root.changes[1]).parent_id.as_deref(), Some(ROOT_ID));
    let nested = provider
        .changes(&scope, Some(root.checkpoint.cursor()), &cancel)
        .await
        .unwrap();
    assert_eq!(
        upsert(&nested.changes[0]).parent_id.as_deref(),
        Some("id:folder")
    );
    let nested_done = provider
        .changes(&scope, Some(nested.checkpoint.cursor()), &cancel)
        .await
        .unwrap();
    assert!(!nested_done.checkpoint.complete());
    let root_done = provider
        .changes(&scope, Some(nested_done.checkpoint.cursor()), &cancel)
        .await
        .unwrap();
    assert!(root_done.checkpoint.complete());
    let next = provider.changes(&scope, None, &cancel).await.unwrap();
    let parent = upsert(&next.changes[1]);
    assert_eq!(parent.id, "id:folder");
    assert_eq!(parent.name, "Renamed");
    let item = upsert(&next.changes[2]);
    assert_eq!(item.id, "id:file");
    assert_eq!(item.parent_id.as_deref(), Some(ROOT_ID));
    assert_eq!(item.content_version.as_deref(), Some("0102030405060708"));
    let next_done = provider
        .changes(&scope, Some(next.checkpoint.cursor()), &cancel)
        .await
        .unwrap();
    assert!(next_done.changes.is_empty() && next_done.checkpoint.complete());
    task.await.unwrap();
}

#[tokio::test]
async fn foreground_pages_are_bound_to_the_folder_and_scope() {
    let (provider, scope, task) = fixture(vec![
        rpc(
            "get_metadata",
            json!({"path":"id:folder"}),
            folder("Map", "/map"),
        ),
        rpc(
            "list_folder",
            json!({"path":"id:folder"}),
            listing("more", true, vec![file("Überblick", "/map/überblick")]),
        ),
        rpc(
            "list_folder/continue",
            json!({"cursor":"more"}),
            listing("done", false, vec![]),
        ),
        rpc(
            "get_metadata",
            json!({"path":"id:file"}),
            file("Überblick", "/map/überblick"),
        ),
        rpc(
            "get_metadata",
            json!({"path":"/map"}),
            folder("Map", "/map"),
        ),
        rpc(
            "get_metadata",
            json!({"path":"id:folder/Überblick"}),
            file("Überblick", "/map/überblick"),
        ),
    ])
    .await;
    let cancel = CancellationToken::new();
    let page = provider
        .children(&scope, "id:folder", None, &cancel)
        .await
        .unwrap();
    assert_eq!(page.nodes[0].parent_id.as_deref(), Some("id:folder"));
    assert!(matches!(
        provider
            .children(&scope, ROOT_ID, page.next.as_ref(), &cancel)
            .await,
        Err(ProviderError::Permission)
    ));
    let mut foreign_scope = scope.clone();
    foreign_scope.account = "foreign".into();
    assert!(matches!(
        provider
            .children(&foreign_scope, "id:folder", page.next.as_ref(), &cancel)
            .await,
        Err(ProviderError::Permission)
    ));
    assert!(
        provider
            .children(&scope, "id:folder", page.next.as_ref(), &cancel)
            .await
            .unwrap()
            .next
            .is_none()
    );
    let node = provider.node(&scope, "id:file", &cancel).await.unwrap();
    assert_eq!(node.name, "Überblick");
    assert_eq!(node.parent_id.as_deref(), Some("id:folder"));
    assert_eq!(
        provider
            .node(&scope, ROOT_ID, &cancel)
            .await
            .unwrap()
            .parent_id,
        None
    );
    task.await.unwrap();
}

#[tokio::test]
async fn content_requires_exact_revision_identity_size_and_range() {
    let (provider, scope, task) = fixture(vec![
        range(206, "0102030405060708", "bytes 1-3/4", b"bcd"),
        range(206, "0203040506070809", "bytes 1-3/4", b"bcd"),
        range_result(
            206,
            json!({"id":"id:other", "rev":"0102030405060708", "size":4}),
            "bytes 1-3/4",
            b"bcd",
        ),
        range_result(
            206,
            json!({"id":"id:file", "rev":"0102030405060708", "size":5}),
            "bytes 1-3/4",
            b"bcd",
        ),
        range_result(
            206,
            json!({"id":"id:file", "rev":"0102030405060708", "size":4,
                "sharing_info":{"read_only":false, "parent_shared_folder_id":"63"}}),
            "bytes 1-3/4",
            b"bcd",
        ),
        range(206, "0102030405060708", "bytes 0-2/4", b"abc"),
        range(200, "0102030405060708", "bytes 1-3/4", b"abcd"),
        range(206, "0102030405060708", "bytes 1-3/4", b"bc"),
    ])
    .await;
    let cancel = CancellationToken::new();
    let item: Entry = serde_json::from_value(file("Report", "/report")).unwrap();
    let node = item.node(ROOT_ID).unwrap().unwrap();
    assert_eq!(
        provider
            .read_range(&scope, &node, 1, 50, &cancel)
            .await
            .unwrap(),
        b"bcd"
    );
    for _ in 0..4 {
        assert!(matches!(
            provider.read_range(&scope, &node, 1, 3, &cancel).await,
            Err(ProviderError::VersionChanged)
        ));
    }
    for _ in 0..3 {
        assert!(matches!(
            provider.read_range(&scope, &node, 1, 3, &cancel).await,
            Err(ProviderError::Protocol(_))
        ));
    }
    assert!(
        provider
            .read_range(&scope, &node, 4, 3, &cancel)
            .await
            .unwrap()
            .is_empty()
    );
    task.await.unwrap();
}

#[tokio::test]
async fn disappearing_folder_requests_new_baseline_and_leaves_cursors_opaque() {
    let mut missing = rpc(
        "get_metadata",
        json!({"path":"id:folder"}),
        json!({"error":{".tag":"path","path":{".tag":"not_found"}}}),
    );
    missing.status = 409;
    let (provider, scope, task) = fixture(vec![
        rpc(
            "list_folder",
            json!({"path":""}),
            listing("root-done", false, vec![folder("Gone", "/gone")]),
        ),
        missing,
    ])
    .await;
    let cancel = CancellationToken::new();
    let old = Cursor(
        json!({"scope":scope, "frames":[
            {"folder":"id:folder", "page":"Start", "pending":[]}
        ]})
        .to_string(),
    );
    assert!(matches!(
        provider.changes(&scope, Some(&old), &cancel).await,
        Err(ProviderError::CursorExpired)
    ));
    let page = provider.changes(&scope, None, &cancel).await.unwrap();
    let Checkpoint::Continue(cursor) = page.checkpoint else {
        panic!("expected directory continuation")
    };
    assert_eq!(format!("{cursor:?}"), "Cursor([redacted])");
    assert!(matches!(
        provider.changes(&scope, Some(&cursor), &cancel).await,
        Err(ProviderError::CursorExpired)
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn mounted_share_entries_stay_out_of_home_snapshots_and_direct_reads() {
    let mut mount = folder("Shared", "/shared");
    mount["sharing_info"] = json!({"shared_folder_id":"63", "read_only":false});
    let mut legacy_mount = folder("Legacy", "/legacy");
    legacy_mount["id"] = json!("id:legacy");
    legacy_mount["shared_folder_id"] = json!("64");
    let mut restricted = folder("Restricted", "/restricted");
    restricted["id"] = json!("id:restricted");
    restricted["sharing_info"] = json!({"read_only":true, "traverse_only":true, "no_access":true});
    let mut descendant = file("Share document", "/shared/file");
    descendant["id"] = json!("id:shared-file");
    descendant["sharing_info"] = json!({"parent_shared_folder_id":"63", "read_only":false});
    let mut ordinary = file("Home document", "/home-document");
    ordinary["has_explicit_shared_members"] = json!(true);
    let mut unmounted = file("Unmounted", "/file");
    unmounted["id"] = json!("id:unmounted");
    unmounted["path_lower"] = Value::Null;
    let (provider, scope, task) = fixture(vec![
        rpc(
            "list_folder",
            json!({"path":"", "include_mounted_folders":false}),
            listing(
                "done",
                false,
                vec![
                    mount.clone(),
                    legacy_mount,
                    restricted,
                    descendant.clone(),
                    ordinary,
                    unmounted.clone(),
                ],
            ),
        ),
        rpc("get_metadata", json!({"path":"id:folder"}), mount),
        rpc("get_metadata", json!({"path":"id:shared-file"}), descendant),
        rpc("get_metadata", json!({"path":"id:unmounted"}), unmounted),
    ])
    .await;
    let cancel = CancellationToken::new();
    let snapshot = provider.changes(&scope, None, &cancel).await.unwrap();
    assert!(
        snapshot.checkpoint.complete(),
        "share mountpoints cannot enqueue walks"
    );
    assert_eq!(
        snapshot
            .changes
            .iter()
            .map(|change| upsert(change).id.as_str())
            .collect::<Vec<_>>(),
        [ROOT_ID, "id:file"]
    );
    assert!(matches!(
        provider.children(&scope, "id:folder", None, &cancel).await,
        Err(ProviderError::NotFound)
    ));
    assert!(matches!(
        provider.node(&scope, "id:shared-file", &cancel).await,
        Err(ProviderError::NotFound)
    ));
    assert!(matches!(
        provider.node(&scope, "id:unmounted", &cancel).await,
        Err(ProviderError::NotFound)
    ));
    task.await.unwrap();
}

fn mounted_folder() -> Value {
    let mut entry = folder("Design Team", "/projects/design team");
    entry["id"] = json!("id:design-team");
    entry["path_display"] = json!("/Projects/Design Team");
    entry["sharing_info"] = json!({"shared_folder_id":"63", "read_only":true});
    entry
}

#[tokio::test]
async fn discovery_enumerates_only_accessible_home_carriers_without_sharing_scope() {
    let mount = mounted_folder();
    let mut unmounted = mount.clone();
    unmounted["path_lower"] = Value::Null;
    let mut nested = mount.clone();
    nested["sharing_info"]["parent_shared_folder_id"] = json!("59");
    let mut inaccessible = mount.clone();
    inaccessible["sharing_info"]["no_access"] = json!(true);
    let mut traverse_only = mount.clone();
    traverse_only["sharing_info"]["traverse_only"] = json!(true);
    let mut legacy = folder("Legacy", "/legacy");
    legacy["shared_folder_id"] = json!("ns:64-a");
    let (provider, _, server) = fixture(vec![
        rpc(
            "list_folder",
            json!({"path":"", "recursive":true, "include_mounted_folders":false}),
            listing(
                "next",
                true,
                vec![mount.clone(), nested, inaccessible, unmounted],
            ),
        ),
        rpc(
            "list_folder/continue",
            json!({"cursor":"next"}),
            listing(
                "done",
                false,
                vec![legacy, mount, traverse_only, folder("Home", "/home")],
            ),
        ),
    ])
    .await;
    let shares = provider
        .mounted_shares(&CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        shares,
        [
            MountedShare {
                namespace: "63".into(),
                mount_id: "id:design-team".into(),
                name: "Design Team".into(),
                path: "/Projects/Design Team".into()
            },
            MountedShare {
                namespace: "ns:64-a".into(),
                mount_id: "id:folder".into(),
                name: "Legacy".into(),
                path: "/legacy".into()
            },
        ]
    );
    server.await.unwrap();
}

#[tokio::test]
async fn mounted_share_binds_home_carrier_and_namespace_for_read_only_access() {
    use cirrove_core::mutation::{
        MutationError, MutationIntent, MutationProvider, MutationRequest,
    };
    use cirrove_core::upload::{
        UploadError, UploadIntent, UploadProvider, UploadRepresentation, UploadRequest,
    };

    let carrier = || {
        rpc(
            "get_metadata",
            json!({"path":"id:design-team"}),
            mounted_folder(),
        )
    };
    let mut member = file("File", "/file");
    member["sharing_info"] = json!({"parent_shared_folder_id":"63", "read_only":true});
    let mut nested = folder("Nested Share", "/nested");
    nested["sharing_info"] = json!({"shared_folder_id":"65", "parent_shared_folder_id":"63"});
    let mut other_member = member.clone();
    other_member["id"] = json!("id:outside");
    other_member["sharing_info"]["parent_shared_folder_id"] = json!("65");
    let mut conflicting = member.clone();
    conflicting["parent_shared_folder_id"] = json!("65");
    let root_page = |entries| {
        rpc(
            "list_folder",
            json!({"path":"", "recursive":false}),
            listing("done", false, entries),
        )
        .for_namespace("63")
    };
    let valid_download = json!({"id":"id:file", "rev":"0102030405060708", "size":4, "sharing_info":{"parent_shared_folder_id":"63", "read_only":true}});
    let stale_download = json!({"id":"id:file", "rev":"0102030405060708", "size":4, "sharing_info":{"parent_shared_folder_id":"65"}});
    let (home, home_scope, server) = fixture(vec![
        carrier(),
        root_page(vec![]),
        carrier(),
        root_page(vec![
            member.clone(),
            nested,
            other_member,
            conflicting,
            folder("Home", "/home"),
        ]),
        carrier(),
        rpc("get_metadata", json!({"path":"id:file"}), member.clone()).for_namespace("63"),
        range_result(206, valid_download, "bytes 1-3/4", b"bcd").for_namespace("63"),
        carrier(),
        rpc("get_metadata", json!({"path":"id:file"}), member.clone()).for_namespace("63"),
        range_result(206, stale_download, "bytes 1-3/4", b"bcd").for_namespace("63"),
    ])
    .await;
    let provider = home
        .bind_share("63".into(), "id:design-team".into())
        .unwrap();
    let scope = provider.scope.clone();
    let cancel = CancellationToken::new();
    provider.verify_mounted_share(&cancel).await.unwrap();
    assert!(matches!(
        provider.children(&home_scope, ROOT_ID, None, &cancel).await,
        Err(ProviderError::Permission)
    ));
    let page = provider.changes(&scope, None, &cancel).await.unwrap();
    assert!(page.checkpoint.complete());
    assert_eq!(page.changes.len(), 2);
    assert_eq!(upsert(&page.changes[0]).id, "id:design-team");
    let node = upsert(&page.changes[1]);
    assert_eq!(node.id, "id:file");
    assert_eq!(node.parent_id.as_deref(), Some("id:design-team"));
    assert_eq!(
        provider
            .read_range(&scope, node, 1, 3, &cancel)
            .await
            .unwrap(),
        b"bcd"
    );
    assert!(matches!(
        provider.read_range(&scope, node, 1, 3, &cancel).await,
        Err(ProviderError::VersionChanged)
    ));

    assert!(!provider.deletion().recycle_bin);
    let mutation = MutationRequest {
        scope: scope.clone(),
        intent: MutationIntent::CreateFolder {
            parent: provider.root_id().to_owned(),
            name: "folder".into(),
        },
    };
    assert!(matches!(
        provider.mutate(&mutation, &cancel).await,
        Err(MutationError::Provider(ProviderError::Permission))
    ));
    assert!(matches!(
        provider.reconcile_mutation(&mutation, &cancel).await,
        Err(MutationError::Provider(ProviderError::Permission))
    ));
    let upload = UploadRequest {
        scope,
        representation: UploadRepresentation::FileBytes,
        intent: UploadIntent::Create {
            parent: provider.root_id().to_owned(),
            name: "file".into(),
        },
        size: 0,
        sha256: "0".repeat(64),
    };
    assert!(matches!(
        provider.begin_upload(&upload, &cancel).await,
        Err(UploadError::Provider(ProviderError::Permission))
    ));
    assert!(matches!(
        provider.reconcile_upload(&upload, None, &cancel).await,
        Err(UploadError::Provider(ProviderError::Permission))
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn unavailable_or_replaced_share_cannot_use_an_old_carrier_binding() {
    let mount = mounted_folder();
    let mut replaced = mount.clone();
    replaced["sharing_info"]["shared_folder_id"] = json!("65");
    let mut unmounted = mount.clone();
    unmounted["path_lower"] = Value::Null;
    let (home, _, server) = fixture(vec![
        rpc("get_metadata", json!({"path":"id:design-team"}), replaced),
        rpc("get_metadata", json!({"path":"id:design-team"}), unmounted),
        rpc("get_metadata", json!({"path":"id:design-team"}), mount),
        rpc_status("list_folder", json!({"path":""}), 422, json!({})).for_namespace("63"),
    ])
    .await;
    let provider = home
        .bind_share("63".into(), "id:design-team".into())
        .unwrap();
    for _ in 0..3 {
        assert!(matches!(
            provider
                .verify_mounted_share(&CancellationToken::new())
                .await,
            Err(ProviderError::Permission)
        ));
    }
    server.await.unwrap();
}

#[tokio::test]
async fn a_recycled_parent_path_is_not_evidence_of_membership() {
    let mut other = file("Report", "/map/report");
    other["id"] = json!("id:other");
    let (provider, scope, task) = fixture(vec![
        rpc(
            "get_metadata",
            json!({"path":"id:file"}),
            file("Report", "/map/report"),
        ),
        rpc(
            "get_metadata",
            json!({"path":"/map"}),
            folder("Map", "/map"),
        ),
        rpc("get_metadata", json!({"path":"id:folder/Report"}), other),
    ])
    .await;
    assert!(
        matches!(
            provider
                .node(&scope, "id:file", &CancellationToken::new())
                .await,
            Err(ProviderError::VersionChanged)
        ),
        "recycled path bound a file to the wrong parent"
    );
    task.await.unwrap();
}

#[tokio::test]
async fn empty_terminal_cursors_cannot_publish_a_snapshot() {
    for token in ["", "  "] {
        let (provider, scope, task) = fixture(vec![rpc(
            "list_folder",
            json!({"path":""}),
            listing(token, false, vec![]),
        )])
        .await;
        assert!(
            matches!(
                provider
                    .changes(&scope, None, &CancellationToken::new())
                    .await,
                Err(ProviderError::Protocol(_))
            ),
            "invalid final cursor completed a snapshot"
        );
        task.await.unwrap();
    }
}

#[tokio::test]
async fn continuation_cycles_are_bounded_in_walks_and_foreground_pages() {
    for snapshot in [true, false] {
        let (provider, scope, task) = fixture(vec![
            rpc(
                "list_folder",
                json!({"path":""}),
                listing("a", true, vec![]),
            ),
            rpc(
                "list_folder/continue",
                json!({"cursor":"a"}),
                listing("b", true, vec![]),
            ),
            rpc(
                "list_folder/continue",
                json!({"cursor":"b"}),
                listing("a", true, vec![]),
            ),
        ])
        .await;
        let cancel = CancellationToken::new();
        let mut cursor = None;
        for page in 0..3 {
            let result = if snapshot {
                provider
                    .changes(&scope, cursor.as_ref(), &cancel)
                    .await
                    .map(|p| p.checkpoint.cursor().clone())
            } else {
                provider
                    .children(&scope, ROOT_ID, cursor.as_ref(), &cancel)
                    .await
                    .map(|p| p.next.unwrap())
            };
            if page == 2 {
                assert!(
                    matches!(
                        result,
                        Err(ProviderError::Protocol(_) | ProviderError::CursorExpired)
                    ),
                    "accepted cyclic continuation"
                );
            } else {
                cursor = Some(result.unwrap());
            }
        }
        task.await.unwrap();
    }
}

#[tokio::test]
async fn item_web_url_encodes_home_and_mounted_share_paths_without_creating_links() {
    let carrier = json!({
        ".tag": "folder",
        "id": "id:mount",
        "name": "Team Share",
        "path_lower": "/team share",
        "path_display": "/Team Share",
        "shared_folder_id": "99",
        "sharing_info": {"shared_folder_id": "99", "read_only": true}
    });
    let (provider, scope, task) = fixture(vec![
        rpc(
            "get_metadata",
            json!({"path": "id:folder"}),
            json!({
                ".tag": "folder",
                "id": "id:folder",
                "name": "2026 #1",
                "path_lower": "/projects/2026 #1",
                "path_display": "/Projects/2026 #1"
            }),
        ),
        rpc(
            "get_metadata",
            json!({"path": "id:file"}),
            json!({
                ".tag": "file",
                "id": "id:file",
                "name": "Q&A?.pdf",
                "path_lower": "/projects/2026 #1/q&a?.pdf",
                "path_display": "/Projects/2026 #1/Q&A?.pdf",
                "rev": "0102030405060708",
                "size": 4,
                "server_modified": "2026-01-02T03:04:05Z"
            }),
        ),
        rpc("get_metadata", json!({"path": "id:mount"}), carrier.clone()),
        rpc(
            "list_folder",
            json!({"path": ""}),
            listing("c1", false, vec![]),
        )
        .for_namespace("99"),
        rpc("get_metadata", json!({"path": "id:mount"}), carrier),
        rpc(
            "get_metadata",
            json!({"path": "id:shared-file"}),
            json!({
                ".tag": "file",
                "id": "id:shared-file",
                "name": "Plan.md",
                "path_lower": "/notes/plan.md",
                "path_display": "/Notes/Plan.md",
                "rev": "0102030405060709",
                "size": 12,
                "server_modified": "2026-01-02T03:04:05Z",
                "parent_shared_folder_id": "99",
                "sharing_info": {"parent_shared_folder_id": "99", "read_only": true}
            }),
        )
        .for_namespace("99"),
    ])
    .await;
    let cancel = CancellationToken::new();
    assert_eq!(
        provider
            .item_web_url(&scope, ROOT_ID, &cancel)
            .await
            .unwrap()
            .as_deref(),
        Some("https://www.dropbox.com/home")
    );
    assert_eq!(
        provider
            .item_web_url(&scope, "id:folder", &cancel)
            .await
            .unwrap()
            .as_deref(),
        Some("https://www.dropbox.com/home/Projects/2026%20%231")
    );
    assert_eq!(
        provider
            .item_web_url(&scope, "id:file", &cancel)
            .await
            .unwrap()
            .as_deref(),
        Some("https://www.dropbox.com/home/Projects/2026%20%231?preview=Q%26A%3F.pdf")
    );

    let shared = provider.bind_share("99".into(), "id:mount".into()).unwrap();
    let shared_scope = Scope {
        collection: "99".into(),
        ..scope
    };
    assert_eq!(
        shared
            .item_web_url(&shared_scope, "id:mount", &cancel)
            .await
            .unwrap()
            .as_deref(),
        Some("https://www.dropbox.com/home/Team%20Share")
    );
    assert_eq!(
        shared
            .item_web_url(&shared_scope, "id:shared-file", &cancel)
            .await
            .unwrap()
            .as_deref(),
        Some("https://www.dropbox.com/home/Team%20Share/Notes?preview=Plan.md")
    );
    task.await.unwrap();
}

#[tokio::test]
async fn dropbox_sharing_reports_sharing_write_scope_restriction_and_refuses_link_creation() {
    use cirrove_core::sharing::{
        ShareAccess, ShareAudience, ShareConfirmation, ShareError, ShareLinkParams, ShareTargetKind,
    };
    let (provider, scope, task) = fixture(vec![rpc(
        "get_metadata",
        json!({"path": "id:file"}),
        json!({
            ".tag": "file",
            "id": "id:file",
            "name": "Notes.txt",
            "path_lower": "/docs/notes.txt",
            "path_display": "/Docs/Notes.txt",
            "rev": "0102030405060708",
            "size": 4,
            "server_modified": "2026-01-02T03:04:05Z"
        }),
    )])
    .await;
    let cancel = CancellationToken::new();
    let inquiry = provider
        .item_sharing(&scope, "id:file", "", &cancel)
        .await
        .unwrap();
    assert_eq!(inquiry.item_name, "Notes.txt");
    assert_eq!(
        inquiry.url.as_deref(),
        Some("https://www.dropbox.com/home/Docs?preview=Notes.txt")
    );
    assert!(inquiry.native.is_none());
    assert!(inquiry.restriction.unwrap().contains("sharing.write"));

    let refused = provider
        .create_share_link(
            &scope,
            "",
            &ShareLinkParams {
                confirmation: ShareConfirmation {
                    collection: scope.collection.clone(),
                    item_id: "id:file".into(),
                    revision: Some("0102030405060708".into()),
                    kind: ShareTargetKind::File,
                },
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(matches!(refused, Err(ShareError::PolicyRestricted)));
    task.await.unwrap();
}

#[tokio::test]
async fn dropbox_mounted_share_root_oversized_url_returns_untrusted_url_in_item_sharing() {
    use cirrove_core::sharing::ShareError;
    let long_lower = format!("/{}", "a".repeat(2040));
    let long_display = format!("/{}", "A".repeat(2040));
    let carrier = json!({
        ".tag": "folder",
        "id": "id:mount",
        "name": "Huge Share",
        "path_lower": long_lower,
        "path_display": long_display,
        "shared_folder_id": "99",
        "sharing_info": {"shared_folder_id": "99", "read_only": true}
    });
    let (provider, scope, task) = fixture(vec![
        rpc("get_metadata", json!({"path": "id:mount"}), carrier),
        rpc(
            "list_folder",
            json!({"path": ""}),
            listing("c1", false, vec![]),
        )
        .for_namespace("99"),
    ])
    .await;
    let shared = provider.bind_share("99".into(), "id:mount".into()).unwrap();
    let shared_scope = Scope {
        collection: "99".into(),
        ..scope
    };
    let cancel = CancellationToken::new();
    let res = shared
        .item_sharing(&shared_scope, "id:mount", "", &cancel)
        .await;
    assert!(
        matches!(res, Err(ShareError::UntrustedUrl)),
        "oversized mounted Dropbox share root URL must return ShareError::UntrustedUrl, got {res:?}"
    );
    task.await.unwrap();
}
