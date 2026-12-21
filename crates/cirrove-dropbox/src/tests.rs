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
    method: &'static str,
    endpoint: &'static str,
    args: Value,
    request_body: Option<Vec<u8>>,
    status: u16,
    headers: String,
    body: Vec<u8>,
}

pub(super) fn rpc(endpoint: &'static str, args: Value, result: Value) -> Step {
    rpc_status(endpoint, args, 200, result)
}

pub(super) fn rpc_status(endpoint: &'static str, args: Value, status: u16, result: Value) -> Step {
    Step {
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
            assert_eq!(
                header(&headers, "authorization"),
                Some("Bearer fixture-token")
            );
            let root: Value =
                serde_json::from_str(header(&headers, "dropbox-api-path-root").unwrap()).unwrap();
            assert_eq!(root, json!({".tag":"namespace_id", "namespace_id":"31"}));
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
    for _ in 0..3 {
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
        "list_folder",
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
