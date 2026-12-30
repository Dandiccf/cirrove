#![allow(clippy::unwrap_used)]
use super::*;
use crate::StaticToken;
use cirrove_core::{MetadataProvider, Scope};
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Request {
    head: String,
    body: Vec<u8>,
}
struct Reply {
    status: u16,
    body: String,
    headers: String,
    start_cooldown: bool,
}
fn reply(status: u16, body: impl Into<String>) -> Reply {
    Reply {
        status,
        body: body.into(),
        headers: String::new(),
        start_cooldown: false,
    }
}
async fn fixture(replies: Vec<Reply>) -> (OneDrive, tokio::task::JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let provider = OneDrive::build(
        "fixture".into(),
        Arc::new(StaticToken(SecretString::from("fake-graph-bearer"))),
        Url::parse(&format!("{host}/v1.0/")).unwrap(),
    )
    .unwrap();
    let cooldown = provider.cooldown.clone();
    let task = tokio::spawn(async move {
        let mut requests = vec![];
        for reply in replies {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut bytes = vec![];
            let split = loop {
                if let Some(i) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                    break i + 4;
                }
                let mut buffer = [0; 8192];
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buffer[..n]);
                assert!(bytes.len() < 65536);
            };
            let head = String::from_utf8(bytes[..split].to_vec()).unwrap();
            let length = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .map(|v| v.parse::<usize>().unwrap())
                .unwrap_or(0);
            let mut body = bytes[split..].to_vec();
            assert!(length <= PART_SIZE as usize + 65536);
            while body.len() < length {
                let mut buffer = [0; 65536];
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                body.extend_from_slice(&buffer[..n]);
            }
            assert_eq!(body.len(), length);
            requests.push(Request { head, body });
            if reply.start_cooldown {
                *cooldown.lock().await = Some(Instant::now() + Duration::from_secs(60));
            }
            if reply.status == 0 {
                continue; // Intentionally lose the response after receiving the request.
            }
            let body = reply.body.replace("HOST", &host);
            let response = format!(
                "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                reply.status,
                body.len(),
                reply.headers,
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
        requests
    });
    (provider, task)
}

fn mutation_node() -> Node {
    Node {
        package: false,
        id: "file".into(),
        parent_id: Some("source".into()),
        name: "old.txt".into(),
        kind: NodeKind::File,
        size: 5,
        modified_unix: 0,
        etag: Some("\"original\"".into()),
        content_version: Some("content".into()),
        target: None,
    }
}
fn mutation_request(remove: bool) -> cirrove_core::mutation::MutationRequest {
    use cirrove_core::mutation::*;
    MutationRequest {
        scope: Scope {
            account: "fixture".into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        },
        intent: if remove {
            MutationIntent::RemoveFile {
                before: mutation_node(),
            }
        } else {
            MutationIntent::Relocate {
                before: mutation_node(),
                parent: "destination".into(),
                name: "Grüße & #1.txt".into(),
            }
        },
    }
}
fn mutation_wire(parent: &str, name: &str, etag: &str) -> String {
    json!({"id":"file","name":name,"size":5,"eTag":etag,"cTag":"content","file":{},"parentReference":{"driveId":"drive","id":parent}}).to_string()
}
#[tokio::test]
async fn namespace_reconciliation_rejects_foreign_item_or_drive_evidence() {
    use cirrove_core::mutation::*;
    for foreign_drive in [false, true] {
        let mut body: serde_json::Value =
            serde_json::from_str(&mutation_wire("source", "old.txt", "\"original\"")).unwrap();
        if foreign_drive {
            body["parentReference"]["driveId"] = "different-drive".into();
        } else {
            body["id"] = "different-item".into();
        }
        let (graph, task) = fixture(vec![reply(200, body.to_string())]).await;
        assert!(matches!(
            graph
                .reconcile_mutation(&mutation_request(false), &CancellationToken::new())
                .await,
            Err(MutationError::Provider(ProviderError::Protocol(_)))
        ));
        task.await.unwrap();
    }
}
fn source_metadata() -> Reply {
    reply(200, mutation_wire("source", "old.txt", "\"original\""))
}

fn destination_metadata() -> Reply {
    reply(
        200,
        r#"{"id":"destination","folder":{},"parentReference":{"driveId":"drive"}}"#,
    )
}

const ACCOUNT_TENANT: &str = "00000000-0000-4000-8000-000000000018";
const OTHER_TENANT: &str = "00000000-0000-4000-8000-000000000019";

#[tokio::test]
async fn foreign_checkout_stops_queued_rename_move_and_recycle_before_dispatch() {
    use cirrove_core::mutation::*;
    for action in ["rename", "move", "recycle"] {
        for level in ["checkout", "published"] {
            let mut request = mutation_request(action == "recycle");
            if action == "rename"
                && let MutationIntent::Relocate { parent, .. } = &mut request.intent
            {
                *parent = "source".into();
            }
            let mut source: serde_json::Value =
                serde_json::from_str(&source_metadata().body).unwrap();
            source["publication"] = json!({"level":level,"checkedOutBy":{"user":{"id":"fed17812-9ac7-4879-ab22-0bdf0b732331"}}});
            with_edit_rights(&mut source, "0x0f");
            let (graph, task) = fixture(vec![reply(200, source.to_string())]).await;
            let result = graph
                .with_checkout_identity("me", ACCOUNT_TENANT)
                .mutate(&request, &CancellationToken::new())
                .await;
            let calls = task.await.unwrap();
            assert!(
                matches!(
                    result,
                    Err(MutationError::Provider(ProviderError::Permission))
                ),
                "{action} {level}"
            );
            assert_eq!(calls.len(), 1);
            assert!(calls[0].head.starts_with("GET ") && calls[0].head.contains("publication"));
        }
    }
}

#[tokio::test]
async fn onedrive_mount_offers_folder_relocation() {
    use cirrove_core::ReadProvider;
    let (graph, task) = fixture(vec![]).await;
    assert!(graph.supports_same_parent_folder_rename());
    assert!(graph.supports_cross_parent_folder_move());
    assert!(task.await.unwrap().is_empty());
}

fn folder_move() -> cirrove_core::mutation::MutationRequest {
    let mut request = mutation_request(false);
    if let cirrove_core::mutation::MutationIntent::Relocate { before, .. } = &mut request.intent {
        before.kind = NodeKind::Folder;
        before.size = 0;
        before.content_version = None;
    }
    request
}

fn folder_source() -> serde_json::Value {
    json!({"id":"file","name":"old.txt","folder":{},"eTag":"\"original\"",
        "parentReference":{"driveId":"drive","id":"source"}})
}

#[tokio::test]
async fn folder_move_distinguishes_unsent_checks_from_patch_outcomes() {
    use cirrove_core::mutation::*;
    for status in [None, Some(0), Some(403), Some(409), Some(412), Some(423)] {
        let replies = match status {
            None => vec![reply(403, "")],
            Some(code) => vec![
                reply(200, folder_source().to_string()),
                destination_metadata(),
                reply(code, ""),
            ],
        };
        let (graph, task) = fixture(replies).await;
        let mut dispatch = CreateDispatch::Unknown;
        let result = graph
            .mutate_tracking_create(
                "test",
                &folder_move(),
                None,
                &CancellationToken::new(),
                &mut dispatch,
            )
            .await;
        let calls = task.await.unwrap();
        if status.is_none() {
            assert!(
                dispatch == CreateDispatch::Checking,
                "lost pre-dispatch signal"
            );
            assert!(matches!(
                result,
                Err(MutationError::CreateNotSent(ProviderError::Permission))
            ));
            assert_eq!(calls.len(), 1);
            continue;
        }
        assert!(dispatch == CreateDispatch::Unknown);
        assert!(calls[2].head.starts_with("PATCH "));
        assert!(
            calls[2]
                .head
                .to_lowercase()
                .contains("if-match: \"original\"")
        );
        let body: serde_json::Value = serde_json::from_slice(&calls[2].body).unwrap();
        assert_eq!(body["@microsoft.graph.conflictBehavior"], "fail");
        assert!(matches!(
            (status, result),
            (Some(0), Err(MutationError::Uncertain))
                | (
                    Some(403),
                    Err(MutationError::Provider(ProviderError::Permission))
                )
                | (Some(409 | 412), Err(MutationError::Conflict))
                | (Some(423), Err(MutationError::Locked))
        ));
    }
}

#[tokio::test]
async fn folder_move_rejects_foreign_tenant_and_root_evidence() {
    use cirrove_core::mutation::*;
    let cancel = CancellationToken::new();
    for facet in ["sharepointIds", "root"] {
        let mut changed = json!({"id":"file","name":"Grüße & #1.txt","folder":{},"eTag":"new",
            "parentReference":{"driveId":"drive","id":"destination"}});
        changed[facet] = json!({"tenantId":OTHER_TENANT});
        let (graph, task) = fixture(vec![
            reply(200, folder_source().to_string()),
            destination_metadata(),
            reply(404, ""),
            reply(200, changed.to_string()),
            reply(200, changed.to_string()),
        ])
        .await;
        let graph = graph.with_checkout_identity("me", ACCOUNT_TENANT);
        let request = folder_move();
        let response = graph.mutate(&request, &cancel).await;
        let observed = graph.reconcile_mutation(&request, &cancel).await;
        assert!(
            matches!(response, Err(MutationError::Uncertain)),
            "accepted contradictory PATCH receipt"
        );
        assert!(
            matches!(observed, Ok(MutationReconciliation::Conflict)),
            "accepted contradictory reconciliation"
        );
        let calls = task.await.unwrap();
        assert_eq!(calls.len(), 5);
        assert!(
            calls[4].head.contains("sharepointIds"),
            "recovery omitted the tenant probe"
        );
    }
}

#[tokio::test]
async fn folder_move_requires_scoped_destination_and_single_version() {
    use cirrove_core::mutation::*;
    let cancel = CancellationToken::new();
    for parent in [json!({"id":"root"}), json!({"id":"root","driveId":"other"})] {
        let destination = json!({"id":"destination","folder":{},"parentReference":parent});
        let (graph, task) = fixture(vec![
            reply(200, folder_source().to_string()),
            reply(200, destination.to_string()),
        ])
        .await;
        assert!(
            matches!(
                graph.mutate(&folder_move(), &cancel).await,
                Err(MutationError::Conflict)
            ),
            "nested destination did not prove its drive"
        );
        assert!(
            task.await
                .unwrap()
                .iter()
                .all(|call| call.head.starts_with("GET "))
        );
    }
    let (graph, task) = fixture(vec![]).await;
    let mut request = folder_move();
    if let MutationIntent::Relocate { before, .. } = &mut request.intent {
        before.etag = Some(r#""original", "other""#.into());
    }
    assert!(matches!(
        graph.prepare_mutation(&request, &cancel).await,
        Err(MutationError::Invalid)
    ));
    assert!(task.await.unwrap().is_empty());
}

#[tokio::test]
async fn folder_move_refuses_root_source_even_with_a_parent_reference() {
    use cirrove_core::mutation::*;
    let mut root = folder_source();
    root["root"] = json!({});
    let (graph, task) = fixture(vec![reply(200, root.to_string())]).await;
    assert!(
        matches!(
            graph
                .mutate(&folder_move(), &CancellationToken::new())
                .await,
            Err(MutationError::Conflict)
        ),
        "root source passed the identity check"
    );
    assert_eq!(task.await.unwrap().len(), 1);
}

#[tokio::test]
async fn personal_replacement_without_directory_requires_confirmed_personal_drive() {
    for drive in ["business", "documentLibrary", "personal"] {
        let request = spec(b"", true);
        let mut current = node(&request, "\"original\"");
        current["parentReference"]["driveType"] = json!(drive);
        let mut replies = vec![reply(200, current.to_string())];
        if drive == "personal" {
            replies.push(reply(412, ""));
        }
        let (graph, task) = fixture(replies).await;
        let result = graph
            .with_checkout_identity("me", "")
            .begin_upload(&request, &CancellationToken::new())
            .await;
        if drive == "personal" {
            assert!(
                matches!(result, Err(UploadError::Conflict)),
                "personal replacement did not reach conditional PUT"
            );
            let calls = task.await.unwrap();
            assert!(!calls[0].head.contains("PermMask"));
            assert!(calls[1].head.starts_with("PUT "));
        } else {
            assert!(matches!(result, Err(UploadError::RetentionUnavailable)));
            assert_eq!(task.await.unwrap().len(), 1);
        }
    }
}

#[tokio::test]
async fn relocation_checks_edit_delete_and_parent_add_for_files_and_folders() {
    use cirrove_core::mutation::*;
    for (folder_source, target) in [
        (false, "source"),
        (true, "source"),
        (false, "destination"),
        (true, "destination"),
    ] {
        for (source_mask, parent_mask, send) in [
            ("absent", Some("0x0d"), false),
            ("absent", Some("0x03"), true),
            ("0x07", None, false),
            ("0x09", None, false),
            ("0x0b", None, false),
            ("0x0f", Some("0x01"), false),
            ("0x0f", Some("0x0d"), false),
            ("0x0f", Some("0x03"), true),
            ("0x0d", Some("0x0f"), true),
        ] {
            let mut request = mutation_request(false);
            if let MutationIntent::Relocate { before, parent, .. } = &mut request.intent {
                if folder_source {
                    before.kind = NodeKind::Folder;
                    before.size = 0;
                }
                *parent = target.into();
            }
            let mut source: serde_json::Value =
                serde_json::from_str(&source_metadata().body).unwrap();
            if folder_source {
                source.as_object_mut().unwrap().remove("file");
                source["folder"] = json!({"childCount":1});
            }
            if source_mask != "absent" {
                with_edit_rights(&mut source, source_mask);
            }
            let mut replies = vec![reply(200, source.to_string())];
            if let Some(mask) = parent_mask {
                let mut folder = json!({"id":target,"name":"Folder","folder":{},"parentReference":{"driveId":"drive"}});
                with_edit_rights(&mut folder, mask);
                replies.push(reply(200, folder.to_string()));
            }
            if send {
                replies.push(reply(404, "private"));
                let mut after: serde_json::Value =
                    serde_json::from_str(&mutation_wire(target, "Grüße & #1.txt", "new")).unwrap();
                if folder_source {
                    after.as_object_mut().unwrap().remove("file");
                    after["folder"] = json!({"childCount":1});
                    after["size"] = json!(0);
                }
                replies.push(reply(200, after.to_string()));
            }
            let (graph, task) = fixture(replies).await;
            let result = graph
                .with_checkout_identity("me", ACCOUNT_TENANT)
                .mutate(&request, &CancellationToken::new())
                .await;
            let calls = task.await.unwrap();
            if parent_mask.is_some() {
                assert!(
                    calls[1]
                        .head
                        .starts_with(&format!("GET /v1.0/drives/drive/items/{target}?"))
                        && calls[1].head.contains("PermMask")
                );
            }
            if send {
                assert!(request.accepts(&result.unwrap()));
                assert!(calls[2].head.contains("/retentionLabel "));
                assert!(calls[3].head.starts_with("PATCH "));
            } else {
                assert!(matches!(
                    (folder_source, result),
                    (
                        true,
                        Err(MutationError::CreateNotSent(ProviderError::Permission))
                    ) | (
                        false,
                        Err(MutationError::Provider(ProviderError::Permission))
                    )
                ));
                assert!(calls.iter().all(|c| c.head.starts_with("GET ")));
            }
        }
    }
}

#[tokio::test]
async fn changed_rights_stop_rename_move_and_recycle_before_dispatch() {
    use cirrove_core::mutation::*;
    for action in ["rename", "move", "move-no-edit", "destination", "recycle"] {
        let mut request = mutation_request(action == "recycle");
        if action == "rename"
            && let MutationIntent::Relocate { parent, .. } = &mut request.intent
        {
            *parent = "source".into();
        }
        let mut source: serde_json::Value = serde_json::from_str(&source_metadata().body).unwrap();
        let mask = match action {
            "rename" => "0x0b",
            "move-no-edit" => "0x09",
            "destination" => "0x0d",
            _ => "0x07",
        };
        with_edit_rights(&mut source, mask);
        let mut replies = vec![reply(200, source.to_string())];
        if action == "destination" {
            let mut dest = json!({"id":"destination","name":"Folder","folder":{},"parentReference":{"driveId":"drive"}});
            with_edit_rights(&mut dest, "0x0d");
            replies.push(reply(200, dest.to_string()));
        }
        let (graph, task) = fixture(replies).await;
        let result = graph
            .with_checkout_identity("me", ACCOUNT_TENANT)
            .mutate(&request, &CancellationToken::new())
            .await;
        let calls = task.await.unwrap();
        assert!(
            matches!(
                result,
                Err(MutationError::Provider(ProviderError::Permission))
            ),
            "{action}"
        );
        assert!(
            calls
                .iter()
                .all(|r| r.head.starts_with("GET ") && r.head.contains("PermMask"))
        );
    }
}

#[tokio::test]
async fn malformed_rights_containers_stop_creation_before_dispatch() {
    for list in [
        json!([]),
        json!({"id":"17","fields":[{"PermMask":"0x01"}]}),
        json!({"id":"17","fields":false}),
    ] {
        let request = spec(b"new", false);
        let mut parent =
            json!({"id":"root","name":"Folder","folder":{},"parentReference":{"driveId":"drive"}});
        with_edit_rights(&mut parent, "0x01");
        parent["listItem"] = list;
        let (graph, task) = fixture(vec![reply(200, parent.to_string())]).await;
        let result = graph
            .with_checkout_identity("me", ACCOUNT_TENANT)
            .begin_upload(&request, &CancellationToken::new())
            .await;
        let calls = task.await.unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].head.starts_with("GET ") && calls[0].head.contains("PermMask"));
        assert!(matches!(
            result,
            Err(UploadError::CreateNotSent(ProviderError::Protocol(_)))
        ));
    }
}

#[tokio::test]
async fn changed_rights_stop_creation_before_dispatch() {
    let request = spec(b"new", false);
    let mut parent =
        json!({"id":"root","name":"Folder","folder":{},"parentReference":{"driveId":"drive"}});
    with_edit_rights(&mut parent, "0x0d");
    let (graph, task) = fixture(vec![reply(200, parent.to_string())]).await;
    let result = graph
        .with_checkout_identity("me", ACCOUNT_TENANT)
        .begin_upload(&request, &CancellationToken::new())
        .await;
    let calls = task.await.unwrap();
    assert!(matches!(result, Err(UploadError::MissingAddRight)));
    assert!(calls[0].head.contains("PermMask"));
}

#[tokio::test]
async fn tenant_change_stops_move_and_recycle_before_dispatch() {
    use cirrove_core::mutation::*;
    for (remove, destination) in [(true, false), (false, false), (false, true)] {
        let mut replies = Vec::new();
        let mut last = if destination {
            replies.push(source_metadata());
            destination_metadata()
        } else {
            source_metadata()
        };
        let mut item: serde_json::Value = serde_json::from_str(&last.body).unwrap();
        item["sharepointIds"] = json!({"tenantId": OTHER_TENANT});
        last.body = item.to_string();
        replies.push(last);
        let (graph, task) = fixture(replies).await;
        let result = graph
            .with_checkout_identity("me", ACCOUNT_TENANT)
            .mutate(&mutation_request(remove), &CancellationToken::new())
            .await;
        let calls = task.await.unwrap();
        assert!(matches!(
            result,
            Err(MutationError::Provider(ProviderError::Permission))
        ));
        assert!(
            calls
                .iter()
                .all(|r| r.head.starts_with("GET ") && r.head.contains("sharepointIds"))
        );
    }
}

#[tokio::test]
async fn tenant_change_stops_creation_and_published_replacements() {
    for data in [b"edit".as_slice(), b""] {
        for replace in [true, false] {
            for tenant in [json!(OTHER_TENANT), json!(false), json!(null)] {
                let request = spec(data, replace);
                let mut item = if replace {
                    node(&request, "\"original\"")
                } else {
                    json!({"id":"root","folder":{},"parentReference":{"driveId":"drive"}})
                };
                item["sharepointIds"] = json!({"tenantId": tenant});
                let (graph, task) = fixture(vec![reply(200, item.to_string())]).await;
                let result = graph
                    .with_checkout_identity("me", ACCOUNT_TENANT)
                    .begin_upload(&request, &CancellationToken::new())
                    .await;
                let calls = task.await.unwrap();
                assert!(matches!(
                    (replace, result),
                    (true, Err(UploadError::Provider(ProviderError::Permission)))
                        | (
                            false,
                            Err(UploadError::CreateNotSent(ProviderError::Permission))
                        )
                ));
                assert!(calls[0].head.contains("sharepointIds"));
            }
        }
    }
}

#[tokio::test]
async fn namespace_denied_read_stops_before_any_move_request() {
    use cirrove_core::mutation::*;
    for destination in [false, true] {
        let mut replies = Vec::new();
        if destination {
            replies.push(source_metadata());
        }
        replies.push(reply(403, "private"));
        let (graph, task) = fixture(replies).await;
        let result = graph
            .mutate(&mutation_request(false), &CancellationToken::new())
            .await;
        assert!(matches!(
            result,
            Err(MutationError::Provider(ProviderError::Permission))
        ));
        let calls = task.await.unwrap();
        assert!(
            calls.iter().all(|r| r.head.starts_with("GET ")),
            "sent a mutation before checking access"
        );
    }
}

#[tokio::test]
async fn namespace_stale_source_stops_moves_and_recycling_even_with_matching_version() {
    use cirrove_core::mutation::*;
    for remove in [true, false] {
        for change in [
            json!({"name":"renamed.txt"}),
            json!({"parentReference":{"driveId":"drive","id":"other"}}),
            json!({"folder":{}}),
            json!({"package":{}}),
            json!({"deleted":{}}),
            json!({"remoteItem":{"id":"other"}}),
            json!({"eTag":"later"}),
        ] {
            let mut item: serde_json::Value =
                serde_json::from_str(&source_metadata().body).unwrap();
            item.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            let (graph, task) = fixture(vec![reply(200, item.to_string())]).await;
            assert!(matches!(
                graph
                    .mutate(&mutation_request(remove), &CancellationToken::new())
                    .await,
                Err(MutationError::Conflict)
            ));
            assert!(task.await.unwrap()[0].head.starts_with("GET "));
        }
    }
}

#[tokio::test]
async fn namespace_move_refuses_replaced_or_ineligible_destination() {
    use cirrove_core::mutation::*;
    for item in [
        json!({"id":"destination","folder":false}),
        json!({"id":"destination","folder":{},"package":{}}),
        json!({"id":"destination","folder":{},"parentReference":{"driveId":"other"}}),
        json!({"id":"other","folder":{}}),
        json!({"id":"destination","file":{}}),
        json!({"id":"destination","folder":{},"remoteItem":{"id":"elsewhere"}}),
    ] {
        let (graph, task) = fixture(vec![source_metadata(), reply(200, item.to_string())]).await;
        assert!(matches!(
            graph
                .mutate(&mutation_request(false), &CancellationToken::new())
                .await,
            Err(MutationError::Conflict)
        ));
        assert!(
            task.await
                .unwrap()
                .iter()
                .all(|r| r.head.starts_with("GET "))
        );
    }
}

#[tokio::test]
async fn rename_without_sharepoint_identity_skips_parent_and_move_still_needs_consent() {
    use cirrove_core::mutation::*;
    let mut request = mutation_request(false);
    let cancel = CancellationToken::new();
    let (graph, task) = fixture(vec![
        source_metadata(),
        destination_metadata(),
        reply(403, "private"),
    ])
    .await;
    assert!(matches!(
        graph.mutate(&request, &cancel).await,
        Err(MutationError::Provider(ProviderError::Permission))
    ));
    assert!(task.await.unwrap()[2].head.starts_with("PATCH "));

    if let MutationIntent::Relocate { parent, .. } = &mut request.intent {
        *parent = "source".into();
    }
    let (graph, task) = fixture(vec![
        source_metadata(),
        reply(200, mutation_wire("source", "Grüße & #1.txt", "new")),
    ])
    .await;
    assert!(request.accepts(&graph.mutate(&request, &cancel).await.unwrap()));
    let calls = task.await.unwrap();
    assert!(
        calls[0]
            .head
            .starts_with("GET /v1.0/drives/drive/items/file?%24select=")
    );
    assert!(calls[1].head.starts_with("PATCH "));
}

#[tokio::test]
async fn relocation_checks_metadata_policy_for_files_and_folders() {
    use cirrove_core::mutation::*;
    for (folder, moving) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut request = mutation_request(false);
        let MutationIntent::Relocate { before, parent, .. } = &mut request.intent else {
            unreachable!()
        };
        if !moving {
            *parent = "source".into();
        }
        let mut source: serde_json::Value = serde_json::from_str(&source_metadata().body).unwrap();
        if folder {
            before.kind = NodeKind::Folder;
            before.size = 0;
            source.as_object_mut().unwrap().remove("file");
            source["folder"] = json!({});
        }
        for (status, policy, send) in [
            (
                200,
                r#"{"retentionSettings":{"isMetadataUpdateAllowed":false,"isDeleteAllowed":true}}"#,
                false,
            ),
            (200, FOREIGN_RETENTION, false),
            (403, "private", false),
            (
                200,
                r#"{"retentionSettings":{"isMetadataUpdateAllowed":"false"}}"#,
                false,
            ),
            (
                200,
                r#"{"retentionSettings":{"isMetadataUpdateAllowed":true,"isDeleteAllowed":false,"isContentUpdateAllowed":false}}"#,
                true,
            ),
            (404, "private", true),
        ] {
            let mut replies = vec![reply(200, source.to_string())];
            replies.push(if moving {
                destination_metadata()
            } else {
                reply(
                    200,
                    r#"{"id":"source","folder":{},"parentReference":{"driveId":"drive"}}"#,
                )
            });
            replies.push(reply(status, policy));
            if send {
                replies.push(reply(403, "private"));
            }
            let (graph, task) = fixture(replies).await;
            let result = graph
                .with_checkout_identity("me", ACCOUNT_TENANT)
                .mutate(&request, &CancellationToken::new())
                .await;
            let calls = task.await.unwrap();
            assert!(
                calls[2]
                    .head
                    .starts_with("GET /v1.0/drives/drive/items/file/retentionLabel ")
            );
            if send {
                let patch = &calls.last().unwrap().head;
                assert!(patch.starts_with("PATCH /v1.0/drives/drive/items/file "));
                assert!(patch.to_lowercase().contains("if-match: \"original\""));
                assert!(matches!(
                    result,
                    Err(MutationError::Provider(ProviderError::Permission))
                ));
            } else {
                if policy == FOREIGN_RETENTION {
                    assert!(matches!(result, Err(MutationError::RetentionUnavailable)));
                }
                assert!(result.is_err());
                assert!(calls.iter().all(|call| call.head.starts_with("GET ")));
            }
        }
    }
}

#[tokio::test]
async fn recycle_checks_deletion_policy_before_file_or_empty_folder_removal() {
    use cirrove_core::mutation::*;
    for folder in [false, true] {
        let mut request = mutation_request(true);
        let mut source: serde_json::Value = serde_json::from_str(&source_metadata().body).unwrap();
        if folder {
            let mut before = mutation_node();
            before.kind = NodeKind::Folder;
            before.size = 0;
            request.intent = MutationIntent::RemoveFolder { before };
            source.as_object_mut().unwrap().remove("file");
            source["folder"] = json!({});
        }
        for (tenant, policy, send) in [
            (
                ACCOUNT_TENANT,
                Some((
                    200,
                    r#"{"retentionSettings":{"isDeleteAllowed":false,"isContentUpdateAllowed":true}}"#,
                )),
                false,
            ),
            (ACCOUNT_TENANT, Some((200, FOREIGN_RETENTION)), false),
            (ACCOUNT_TENANT, Some((403, "private")), false),
            (
                ACCOUNT_TENANT,
                Some((200, r#"{"retentionSettings":{"isDeleteAllowed":"false"}}"#)),
                false,
            ),
            (ACCOUNT_TENANT, Some((200, CONTENT_BLOCK)), true),
            (ACCOUNT_TENANT, Some((404, "private")), true),
            ("9188040d-6c67-4c5b-b112-36a304b66dad", None, true),
            ("invalid", None, false),
        ] {
            let mut replies = vec![reply(200, source.to_string())];
            if let Some((status, body)) = policy {
                replies.push(reply(status, body));
            }
            if send {
                if folder {
                    replies.push(reply(200, r#"{"value":[]}"#));
                }
                replies.push(reply(204, ""));
            }
            let (graph, task) = fixture(replies).await;
            let result = graph
                .with_checkout_identity("me", tenant)
                .mutate(&request, &CancellationToken::new())
                .await;
            let calls = task.await.unwrap();
            if policy.is_some() {
                assert!(
                    calls[1]
                        .head
                        .starts_with("GET /v1.0/drives/drive/items/file/retentionLabel ")
                );
            }
            if send {
                assert!(request.accepts(&result.unwrap()));
                let delete = &calls.last().unwrap().head;
                assert!(delete.starts_with("DELETE /v1.0/drives/drive/items/file "));
                assert!(delete.to_lowercase().contains("if-match: \"original\""));
                if folder {
                    assert!(
                        calls[calls.len() - 2]
                            .head
                            .starts_with("GET /v1.0/drives/drive/items/file/children?")
                    );
                }
            } else {
                if policy == Some((200, FOREIGN_RETENTION)) {
                    assert!(matches!(result, Err(MutationError::RetentionUnavailable)));
                }
                assert!(result.is_err());
                assert!(calls.iter().all(|call| call.head.starts_with("GET ")));
            }
        }
    }
}

#[tokio::test]
async fn namespace_folder_recycling_requires_a_complete_empty_listing() {
    use cirrove_core::mutation::*;
    let mut request = mutation_request(true);
    let mut before = mutation_node();
    before.kind = NodeKind::Folder;
    before.size = 0;
    request.intent = MutationIntent::RemoveFolder { before };
    for (children, empty) in [
        (r#"{"value":[],"@odata.nextLink":"more"}"#, false),
        (r#"{"value":[{"id":"child"}]}"#, false),
        (r#"{"value":[]}"#, true),
    ] {
        let mut item: serde_json::Value = serde_json::from_str(&source_metadata().body).unwrap();
        item.as_object_mut().unwrap().remove("file");
        item["folder"] = json!({});
        let mut replies = vec![reply(200, item.to_string()), reply(200, children)];
        if empty {
            replies.push(reply(204, ""));
        }
        let (graph, task) = fixture(replies).await;
        let result = graph.mutate(&request, &CancellationToken::new()).await;
        let calls = task.await.unwrap();
        assert!(
            calls[1]
                .head
                .starts_with("GET /v1.0/drives/drive/items/file/children?")
        );
        if empty {
            assert!(request.accepts(&result.unwrap()));
            assert!(calls[2].head.starts_with("DELETE "));
        } else {
            assert!(matches!(result, Err(MutationError::Conflict)));
        }
    }
}

#[tokio::test]
async fn namespace_move_cannot_accept_a_package_as_an_ordinary_folder() {
    use cirrove_core::mutation::*;
    let cancel = CancellationToken::new();
    let mut request = mutation_request(false);
    let MutationIntent::Relocate { before, .. } = &mut request.intent else {
        unreachable!()
    };
    before.kind = NodeKind::Folder;
    let original = json!({"id":"file","name":"old.txt","folder":{},"eTag":"\"original\"",
                          "parentReference":{"driveId":"drive","id":"source"}});
    for facet in ["package", "file"] {
        let mut changed = json!({"id":"file","name":"Grüße & #1.txt","folder":{},"eTag":"new",
                                  "parentReference":{"driveId":"drive","id":"destination"}});
        changed[facet] = json!({});
        let (graph, task) = fixture(vec![
            reply(200, original.to_string()),
            destination_metadata(),
            reply(200, changed.to_string()),
            reply(200, changed.to_string()),
        ])
        .await;
        assert!(matches!(
            graph.mutate(&request, &cancel).await,
            Err(MutationError::Uncertain)
        ));
        assert!(matches!(
            graph.reconcile_mutation(&request, &cancel).await,
            Ok(MutationReconciliation::Conflict)
        ));
        assert_eq!(task.await.unwrap().len(), 4);
    }
}

#[tokio::test]
async fn namespace_retry_needs_explicit_drive_evidence_at_both_locations() {
    use cirrove_core::mutation::*;
    for (parent, name) in [("destination", "Grüße & #1.txt"), ("source", "old.txt")] {
        let mut changed: serde_json::Value =
            serde_json::from_str(&mutation_wire(parent, name, "\"original\"")).unwrap();
        changed["parentReference"]["driveId"] = json!(null);
        let (graph, task) = fixture(vec![reply(200, changed.to_string())]).await;
        assert!(matches!(
            graph
                .reconcile_mutation(&mutation_request(false), &CancellationToken::new())
                .await,
            Ok(MutationReconciliation::Indeterminate)
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn folder_creation_never_adopts_a_notebook_or_mixed_type() {
    let scope = spec(b"", false).scope;
    for facet in ["package", "file"] {
        let mut item = json!({"id":"new-folder", "name":"Team", "folder":{},
                              "parentReference":{"id":"root", "driveId":"drive"}});
        item[facet] = json!({});
        let (graph, server) = fixture(vec![root_metadata(), reply(201, item.to_string())]).await;
        assert!(matches!(
            graph
                .create_folder(&scope, "root", "Team", &CancellationToken::new())
                .await,
            Err(UploadError::Uncertain)
        ));
        server.await.unwrap();
    }
}

#[tokio::test]
async fn namespace_patch_is_conditional_and_fails_on_collision() {
    use cirrove_core::mutation::*;
    let request = mutation_request(false);
    let (graph, task) = fixture(vec![
        source_metadata(),
        destination_metadata(),
        reply(200, mutation_wire("destination", "Grüße & #1.txt", "new")),
    ])
    .await;
    let receipt = graph
        .mutate(&request, &CancellationToken::new())
        .await
        .unwrap();
    assert!(request.accepts(&receipt));
    let requests = task.await.unwrap();
    assert!(
        requests[0]
            .head
            .starts_with("GET /v1.0/drives/drive/items/file?%24select=")
    );
    assert!(
        requests[1]
            .head
            .starts_with("GET /v1.0/drives/drive/items/destination?%24select=")
    );
    assert!(
        requests[2]
            .head
            .starts_with("PATCH /v1.0/drives/drive/items/file ")
    );
    assert!(
        requests[2]
            .head
            .to_lowercase()
            .contains("if-match: \"original\"")
    );
    let body: serde_json::Value = serde_json::from_slice(&requests[2].body).unwrap();
    assert_eq!(body["name"], "Grüße & #1.txt");
    assert_eq!(body["parentReference"]["id"], "destination");
    assert_eq!(body["@microsoft.graph.conflictBehavior"], "fail");
    for status in [409, 412] {
        let (graph, task) = fixture(vec![
            source_metadata(),
            destination_metadata(),
            reply(status, "PRIVATE-PROVIDER-BODY"),
        ])
        .await;
        assert!(matches!(
            graph.mutate(&request, &CancellationToken::new()).await,
            Err(MutationError::Conflict)
        ));
        assert_eq!(task.await.unwrap().len(), 3);
    }
}
#[tokio::test]
async fn namespace_lost_reply_is_reconciled_by_identity_and_location() {
    use cirrove_core::mutation::*;
    let request = mutation_request(false);
    let (graph, task) = fixture(vec![
        source_metadata(),
        destination_metadata(),
        reply(0, ""),
        reply(200, mutation_wire("destination", "Grüße & #1.txt", "new")),
    ])
    .await;
    assert!(matches!(
        graph.mutate(&request, &CancellationToken::new()).await,
        Err(MutationError::Uncertain)
    ));
    assert!(matches!(
        graph
            .reconcile_mutation(&request, &CancellationToken::new())
            .await
            .unwrap(),
        MutationReconciliation::Applied(_)
    ));
    let requests = task.await.unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests[2].head.starts_with("PATCH "));
    assert!(requests[3].head.starts_with("GET "));
    for (etag, expected) in [("\"original\"", true), ("changed", false)] {
        let (graph, task) =
            fixture(vec![reply(200, mutation_wire("source", "old.txt", etag))]).await;
        let state = graph
            .reconcile_mutation(&request, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(
            matches!(state, MutationReconciliation::Uncommitted),
            expected
        );
        if !expected {
            assert!(matches!(state, MutationReconciliation::Conflict));
        }
        task.await.unwrap();
    }
}
#[tokio::test]
async fn file_delete_checks_remote_type_and_requires_original_etag() {
    use cirrove_core::mutation::*;
    let request = mutation_request(true);
    let (graph, task) = fixture(vec![
        reply(200, mutation_wire("source", "old.txt", "\"original\"")),
        reply(204, ""),
    ])
    .await;
    assert!(
        request.accepts(
            &graph
                .mutate(&request, &CancellationToken::new())
                .await
                .unwrap()
        )
    );
    let requests = task.await.unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]
            .head
            .starts_with("DELETE /v1.0/drives/drive/items/file ")
    );
    assert!(
        requests[1]
            .head
            .to_lowercase()
            .contains("if-match: \"original\"")
    );
    assert!(!requests[1].head.to_lowercase().contains("bypass"));
    let mut folder: serde_json::Value =
        serde_json::from_str(&mutation_wire("source", "old.txt", "\"original\"")).unwrap();
    folder.as_object_mut().unwrap().remove("file");
    folder["folder"] = json!({});
    let (graph, task) = fixture(vec![reply(200, folder.to_string())]).await;
    assert!(matches!(
        graph.mutate(&request, &CancellationToken::new()).await,
        Err(MutationError::Conflict)
    ));
    assert_eq!(task.await.unwrap().len(), 1);
    let (graph, task) = fixture(vec![
        reply(200, mutation_wire("source", "old.txt", "\"original\"")),
        reply(412, ""),
    ])
    .await;
    assert!(matches!(
        graph.mutate(&request, &CancellationToken::new()).await,
        Err(MutationError::Conflict)
    ));
    task.await.unwrap();
}
#[tokio::test]
async fn missing_item_and_unidentified_folder_creation_do_not_confirm_success() {
    use cirrove_core::mutation::*;
    let request = mutation_request(true);
    let (graph, task) = fixture(vec![reply(404, "")]).await;
    assert!(matches!(
        graph
            .reconcile_mutation(&request, &CancellationToken::new())
            .await
            .unwrap(),
        MutationReconciliation::Indeterminate
    ));
    task.await.unwrap();
    let mut create = request.clone();
    create.intent = MutationIntent::CreateFolder {
        parent: "source".into(),
        name: "folder".into(),
    };
    assert!(matches!(
        graph
            .reconcile_mutation(&create, &CancellationToken::new())
            .await
            .unwrap(),
        MutationReconciliation::Indeterminate
    ));
    let mut wrong = request;
    wrong.scope.account = "other".into();
    assert!(matches!(
        graph.mutate(&wrong, &CancellationToken::new()).await,
        Err(MutationError::Invalid)
    ));
}
fn spec(data: &[u8], replace: bool) -> UploadRequest {
    UploadRequest {
        representation: Default::default(),
        scope: Scope {
            account: "fixture".into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        },
        intent: if replace {
            UploadIntent::Replace {
                item: "existing".into(),
                expected_etag: "\"original\"".into(),
            }
        } else {
            UploadIntent::Create {
                parent: "root".into(),
                name: "Grüße &#x3e;.txt".into(),
            }
        },
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(data)),
    }
}

fn root_metadata() -> Reply {
    reply(200, r#"{"id":"root","folder":{}}"#)
}

#[tokio::test]
async fn create_checks_the_selected_folder_before_sending_a_name_or_bytes() {
    for action in ["folder", "empty", "upload"] {
        for (status, body) in [
            (403, "private"),
            (404, "private"),
            (200, r#"{"id":"other","folder":{}}"#),
            (200, r#"{"id":"root","folder":{},"package":{}}"#),
            (200, r#"{"id":"root","folder":{},"deleted":{}}"#),
            (200, r#"{"id":"root","folder":[]}"#),
            (200, r#"{"id":"root","file":{}}"#),
            (
                200,
                r#"{"id":"root","folder":{},"remoteItem":{"id":"other"}}"#,
            ),
            (
                200,
                r#"{"id":"root","folder":{},"parentReference":{"driveId":"other"}}"#,
            ),
        ] {
            let (graph, server) = fixture(vec![reply(status, body)]).await;
            let request = spec(if action == "empty" { b"" } else { b"abc" }, false);
            let cancel = CancellationToken::new();
            let result = if action == "folder" {
                graph
                    .create_folder(&request.scope, "root", "Team", &cancel)
                    .await
                    .map(|_| ())
            } else {
                graph.begin_upload(&request, &cancel).await.map(|_| ())
            };
            let calls = server.await.unwrap();
            assert!(
                calls[0]
                    .head
                    .starts_with("GET /v1.0/drives/drive/items/root?%24select="),
                "{action} skipped its parent check"
            );
            assert!(calls[0].body.is_empty());
            match status {
                403 | 404 => {
                    let reason = match (action, result) {
                        ("folder", Err(UploadError::Provider(reason))) => reason,
                        ("empty" | "upload", Err(UploadError::CreateNotSent(reason))) => reason,
                        _ => panic!("missing evidence for refused {action}"),
                    };
                    assert!(matches!(
                        (status, reason),
                        (403, ProviderError::Permission) | (404, ProviderError::NotFound)
                    ));
                }
                _ => assert!(matches!(result, Err(UploadError::Conflict))),
            }
        }
    }
}

#[tokio::test]
async fn resumed_create_checks_only_the_linked_parent_before_the_next_range() {
    let mut request = spec(b"abc", false);
    request.scope.collection = "linked".into();
    request.intent = UploadIntent::Create {
        parent: "shared".into(),
        name: "new.txt".into(),
    };
    for status in [403, 200] {
        let (graph, server) = fixture(vec![reply(
            status,
            r#"{"id":"shared","folder":{},"package":{}}"#,
        )])
        .await;
        let checkpoint = SecretString::from(
            serde_json::to_string(&Session {
                version: 1,
                request: request.clone(),
                url: graph
                    .endpoint
                    .join("/session/PRIVATE-CHECKPOINT")
                    .unwrap()
                    .to_string(),
                expires_at: now() + 3600,
                offset: 0,
                length: 3,
                commit_target: None,
            })
            .unwrap(),
        );
        let result = graph
            .upload_part(
                &request,
                &checkpoint,
                0,
                b"abc".to_vec(),
                &CancellationToken::new(),
            )
            .await;
        let calls = server.await.unwrap();
        assert!(
            calls[0]
                .head
                .starts_with("GET /v1.0/drives/linked/items/shared?%24select=")
        );
        assert!(calls[0].body.is_empty());
        if status == 403 {
            assert!(matches!(
                result,
                Err(UploadError::Provider(ProviderError::Permission))
            ));
        } else {
            assert!(matches!(result, Err(UploadError::Conflict)));
        }
    }
}

#[tokio::test]
async fn folder_creation_fails_on_collision_and_checks_scope_and_receipt() {
    let body = json!({"id":"new-folder", "name":"Kärnten #1", "folder":{}, "size":0,
        "parentReference":{"id":"root", "driveId":"drive"}})
    .to_string();
    let (graph, server) = fixture(vec![
        root_metadata(),
        reply(201, body),
        root_metadata(),
        reply(409, "private provider details"),
    ])
    .await;
    let scope = spec(b"", false).scope;
    let cancel = CancellationToken::new();
    let node = graph
        .create_folder(&scope, "root", "Kärnten #1", &cancel)
        .await
        .unwrap();
    assert_eq!(node.id, "new-folder");
    assert!(matches!(
        graph
            .create_folder(&scope, "root", "Kärnten #1", &cancel)
            .await,
        Err(UploadError::Conflict)
    ));
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 4);
    for request in requests.iter().skip(1).step_by(2) {
        assert!(
            request
                .head
                .starts_with("POST /v1.0/drives/drive/items/root/children ")
        );
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["@microsoft.graph.conflictBehavior"], "fail");
        assert_eq!(body["name"], "Kärnten #1");
    }
    let (graph, server) = fixture(vec![
        root_metadata(),
        reply(
            201,
            json!({"id":"foreign", "name":"Fixture", "folder":{},
        "parentReference":{"id":"root", "driveId":"wrong-drive"}})
            .to_string(),
        ),
    ])
    .await;
    assert!(matches!(
        graph
            .create_folder(&scope, "root", "Fixture", &cancel)
            .await,
        Err(UploadError::Uncertain)
    ));
    server.await.unwrap();
    let mut foreign = scope;
    foreign.account = "another-account".into();
    assert!(matches!(
        graph
            .create_folder(&foreign, "root", "Fixture", &cancel)
            .await,
        Err(UploadError::Invalid)
    ));
}
fn session(ranges: Option<Vec<String>>, include_url: bool) -> String {
    let mut value =
        json!({"expirationDateTime":(chrono::Utc::now()+chrono::Duration::hours(1)).to_rfc3339()});
    if include_url {
        value["uploadUrl"] = json!("HOST/session/PRIVATE-CHECKPOINT");
    }
    if let Some(ranges) = ranges {
        value["nextExpectedRanges"] = json!(ranges);
    }
    value.to_string()
}
fn node(request: &UploadRequest, etag: &str) -> serde_json::Value {
    let (id, name) = match &request.intent {
        UploadIntent::Create { name, .. } => ("new-id", name.as_str()),
        UploadIntent::Replace { item, .. } => (item.as_str(), "Saved.txt"),
    };
    json!({"id":id,"name":name,"size":request.size,"file":{},"eTag":etag,"cTag":"content-v2","parentReference":{"id":"root","driveId":"drive"},"@microsoft.graph.downloadUrl":"HOST/download"})
}
fn more(step: UploadStep) -> UploadProgress {
    match step {
        UploadStep::Continue(p) => p,
        _ => panic!("expected transfer range"),
    }
}

#[tokio::test]
async fn create_upload_sends_exact_ranges_without_bearer_on_session_requests() {
    let data = vec![42; PART_SIZE as usize + 13];
    let request = spec(&data, false);
    let (p, server) = fixture(vec![
        root_metadata(),
        reply(200, session(None, true)),
        root_metadata(),
        reply(202, session(Some(vec![format!("{PART_SIZE}-")]), false)),
        root_metadata(),
        reply(201, node(&request, "new-tag").to_string()),
    ])
    .await;
    let cancel = CancellationToken::new();
    let first = p.begin_upload(&request, &cancel).await.unwrap();
    assert!(!format!("{first:?}").contains("PRIVATE-CHECKPOINT"));
    let first = more(first);
    assert_eq!((first.offset, first.length), (0, PART_SIZE));
    let next = more(
        p.upload_part(
            &request,
            &first.checkpoint,
            0,
            data[..PART_SIZE as usize].to_vec(),
            &cancel,
        )
        .await
        .unwrap(),
    );
    assert_eq!((next.offset, next.length), (u64::from(PART_SIZE), 13));
    assert!(matches!(
        p.upload_part(
            &request,
            &next.checkpoint,
            next.offset,
            data[PART_SIZE as usize..].to_vec(),
            &cancel
        )
        .await
        .unwrap(),
        UploadStep::Complete(_)
    ));
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 6);
    for check in requests.iter().step_by(2) {
        assert!(
            check
                .head
                .starts_with("GET /v1.0/drives/drive/items/root?%24select=")
        );
    }
    let requests: Vec<_> = requests.iter().skip(1).step_by(2).collect();
    assert!(requests[0].head.starts_with(
        "POST /v1.0/drives/drive/items/root:/Gr%C3%BC%C3%9Fe%20&%23x3e;.txt:/createUploadSession "
    ));
    assert!(
        requests[0]
            .head
            .to_lowercase()
            .contains("authorization: bearer fake-graph-bearer")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&requests[0].body).unwrap()["item"]["@microsoft.graph.conflictBehavior"],
        "fail"
    );
    for req in &requests[1..] {
        assert!(!req.head.to_lowercase().contains("authorization:"));
    }
    assert!(requests[1].body == data[..PART_SIZE as usize]);
    assert!(requests[2].body == data[PART_SIZE as usize..]);
    assert!(requests[2].head.to_lowercase().contains(&format!(
        "content-range: bytes {PART_SIZE}-{}/{}",
        data.len() - 1,
        data.len()
    )));
}

const FOREIGN_RETENTION: &str = r#"{"@odata.context":"https://graph.microsoft.com/v1.0/$metadata#drives('drive')/items('other')/retentionLabel/$entity","retentionSettings":{"isMetadataUpdateAllowed":true,"isDeleteAllowed":true,"isContentUpdateAllowed":true}}"#;

const CONTENT_BLOCK: &str =
    r#"{"retentionSettings":{"isContentUpdateAllowed":false,"isDeleteAllowed":true}}"#;

#[tokio::test]
async fn replacement_checks_retention_before_empty_put_or_session_creation() {
    for data in [b"local edit".as_slice(), b""] {
        let request = spec(data, true);
        for (status, body) in [
            (200, CONTENT_BLOCK),
            (200, FOREIGN_RETENTION),
            (403, "private"),
            (200, r#"{"retentionSettings":null}"#),
        ] {
            let (graph, server) = fixture(vec![
                reply(200, node(&request, "\"original\"").to_string()),
                reply(status, body),
            ])
            .await;
            let result = graph
                .with_checkout_identity("me", ACCOUNT_TENANT)
                .begin_upload(&request, &CancellationToken::new())
                .await;
            let calls = server.await.unwrap();
            assert!(
                calls[1]
                    .head
                    .starts_with("GET /v1.0/drives/drive/items/existing/retentionLabel ")
            );
            assert!(calls.iter().all(|r| r.body.is_empty()));
            if body == CONTENT_BLOCK {
                assert!(matches!(result, Err(UploadError::ContentRestricted)));
            } else {
                assert!(matches!(result, Err(UploadError::RetentionUnavailable)));
            }
        }
    }
}

#[tokio::test]
async fn replacement_distinguishes_personal_policy_absence_and_failed_lookup() {
    let request = spec(b"", true);
    for (tenant, policy, writable) in [
        ("9188040d-6c67-4c5b-b112-36a304b66dad", None, true),
        ("invalid", None, false),
        (ACCOUNT_TENANT, Some((404, "")), true),
        (
            ACCOUNT_TENANT,
            Some((
                200,
                r#"{"@odata.context":"https://graph.microsoft.com/v1.0/$metadata#drives('drive')/items('existing')/retentionLabel/$entity"}"#,
            )),
            true,
        ),
        (
            ACCOUNT_TENANT,
            Some((
                200,
                r#"{"retentionSettings":{"isMetadataUpdateAllowed":false,"isDeleteAllowed":false}}"#,
            )),
            true,
        ),
        (ACCOUNT_TENANT, Some((429, "private")), false),
    ] {
        let mut replies = vec![reply(200, node(&request, "\"original\"").to_string())];
        if let Some((status, body)) = policy {
            replies.push(reply(status, body));
        }
        if writable {
            replies.push(reply(412, "private"));
        }
        let (graph, server) = fixture(replies).await;
        let result = graph
            .with_checkout_identity("me", tenant)
            .begin_upload(&request, &CancellationToken::new())
            .await;
        let calls = server.await.unwrap();
        if policy.is_some() {
            assert!(
                calls[1]
                    .head
                    .starts_with("GET /v1.0/drives/drive/items/existing/retentionLabel ")
            );
        }
        if writable {
            assert!(calls.last().unwrap().head.starts_with("PUT "));
            assert!(matches!(result, Err(UploadError::Conflict)));
        } else if policy.is_some() {
            assert!(matches!(
                result,
                Err(UploadError::Provider(ProviderError::Throttled(_)))
            ));
        } else {
            assert!(matches!(result, Err(UploadError::RetentionUnavailable)));
        }
    }
}

#[tokio::test]
async fn replacement_requires_a_matching_checkout_holder_before_writing() {
    let tenant = "00000000-0000-4000-8000-000000000018";
    let other = "00000000-0000-4000-8000-000000000019";
    for data in [b"local edit".as_slice(), b""] {
        let request = spec(data, true);
        for (level, holder, directory, allowed) in [
            ("checkout", json!({"user":{"id":"other"}}), tenant, false),
            ("checkout", json!(null), tenant, false),
            (
                "checkout",
                json!({"user":{"id":"me","tenantId":other}}),
                tenant,
                false,
            ),
            ("checkout", json!({"user":{"id":"me"}}), other, false),
            (
                "checkout",
                json!({"user":{"id":"me"},"group":{}}),
                tenant,
                false,
            ),
            ("published", json!({"user":{"id":"me"}}), tenant, false),
            (
                "published",
                json!({"user":{"id":"fed17812-9ac7-4879-ab22-0bdf0b732331"}}),
                tenant,
                false,
            ),
            (
                "checkout",
                json!({"user":{"id":"me","tenantId":tenant}}),
                tenant,
                true,
            ),
            ("published", json!(null), tenant, true),
        ] {
            let mut metadata = node(&request, "\"original\"");
            metadata["publication"] = json!({"level":level,"checkedOutBy":holder});
            metadata["sharepointIds"] = json!({"tenantId":directory});
            let mut replies = vec![reply(200, metadata.to_string())];
            if allowed {
                replies.push(reply(404, "private"));
                replies.push(reply(412, "private"));
            }
            let (graph, server) = fixture(replies).await;
            let graph = graph.with_checkout_identity("me", tenant);
            let result = graph
                .begin_upload(&request, &CancellationToken::new())
                .await;
            let requests = server.await.unwrap();
            assert!(requests[0].head.contains("%2Cpublication%2CsharepointIds"));
            if allowed {
                assert_eq!(requests.len(), 3);
                assert!(matches!(result, Err(UploadError::Conflict)));
            } else {
                assert_eq!(requests.len(), 1);
                assert!(matches!(result, Err(UploadError::Checkout)));
            }
        }
    }
}

fn with_edit_rights(item: &mut serde_json::Value, mask: &str) {
    item["sharepointIds"] = json!({"tenantId":ACCOUNT_TENANT,"listItemId":"17"});
    item["listItem"] = json!({"id":"17","fields":{"FileLeafRef":item["name"],"PermMask":mask}});
}

#[tokio::test]
async fn replacement_checks_edit_rights_before_direct_put_empty_put_or_session() {
    for (data, direct) in [(b"edit".as_slice(), true), (b"", false), (b"edit", false)] {
        let request = spec(data, true);
        let mut current = node(&request, "\"original\"");
        current["parentReference"]["driveType"] = json!("business");
        with_edit_rights(&mut current, "0x0b");
        let (graph, server) = fixture(vec![reply(200, current.to_string())]).await;
        let result = graph
            .with_checkout_identity("me", ACCOUNT_TENANT)
            .with_mounted_drive("home")
            .begin_tracked(
                &request,
                &CancellationToken::new(),
                &mut CreateDispatch::Unknown,
                None,
                direct.then(|| data.to_vec()),
            )
            .await;
        let calls = server.await.unwrap();
        assert!(matches!(result, Err(UploadError::MissingEditRight)));
        assert!(calls[0].head.starts_with("GET ") && calls[0].head.contains("PermMask"));
    }
}

#[tokio::test]
async fn replacement_rechecks_access_before_resumed_bytes_and_final_commit() {
    // A previous worker has already staged the first range.
    let mut data = vec![42; PART_SIZE as usize];
    data.extend_from_slice(b"tail");
    let request = spec(&data, true);
    let offset = u64::from(PART_SIZE);
    let cancel = CancellationToken::new();
    for phase in ["personal", "business", "documentLibrary", "range"] {
        let commit = phase != "range";
        for change in [
            "bad-fields",
            "edit-revoked",
            "retention",
            "tenant",
            "cooldown",
            "denied",
            "gone",
            "version",
            "name",
            "parent",
            "drive",
            "missing-drive",
            "checkout",
            "invalid-file",
            "package",
        ] {
            let mut replies = Vec::new();
            if commit {
                replies.push(reply(
                    200,
                    json!({"id":"drive","name":"Fixture","driveType":phase}).to_string(),
                ));
            }
            let mut item = node(&request, "\"original\"");
            match change {
                "bad-fields" => {
                    with_edit_rights(&mut item, "0x01");
                    item["listItem"]["fields"] = json!([{"PermMask":"0x01"}]);
                }
                "edit-revoked" => with_edit_rights(&mut item, "0x01"),
                "checkout" => {
                    item["publication"] =
                        json!({"level":"checkout","checkedOutBy":{"user":{"id":"other"}}})
                }
                "tenant" => item["sharepointIds"] = json!({"tenantId":OTHER_TENANT}),
                "version" => item["eTag"] = json!("changed"),
                "name" => item["name"] = json!("other"),
                "parent" => item["parentReference"]["id"] = json!("other"),
                "drive" => item["parentReference"]["driveId"] = json!("other"),
                "missing-drive" => item["parentReference"]["driveId"] = json!(null),
                "invalid-file" => item["file"] = json!(false),
                "package" => item["package"] = json!({}),
                _ => {}
            }
            replies.push(match change {
                "denied" => reply(403, "private"),
                "gone" => reply(404, "private"),
                _ => reply(200, item.to_string()),
            });
            replies.last_mut().unwrap().start_cooldown = change == "cooldown";
            if change == "retention" {
                replies.push(reply(200, CONTENT_BLOCK));
            }
            let (graph, server) = fixture(replies).await;
            let graph = graph.with_checkout_identity("me", ACCOUNT_TENANT);
            let session = Session {
                version: 1,
                request: request.clone(),
                url: graph
                    .endpoint
                    .join("/session/PRIVATE-CHECKPOINT")
                    .unwrap()
                    .to_string(),
                expires_at: now() + 3600,
                offset: if commit { request.size } else { offset },
                length: if commit { 0 } else { 4 },
                commit_target: Some(("root".into(), "Saved.txt".into())),
            };
            let checkpoint = SecretString::from(serde_json::to_string(&session).unwrap());
            let result = if commit {
                graph.commit_upload(&request, &checkpoint, &cancel).await
            } else {
                graph
                    .upload_part(&request, &checkpoint, offset, b"tail".to_vec(), &cancel)
                    .await
            };
            let calls = server.await.unwrap();
            assert!(
                calls
                    .iter()
                    .all(|r| r.head.starts_with("GET ") && r.body.is_empty()),
                "sent bytes or commit before rechecking {phase} for {change}"
            );
            assert!(
                calls
                    .last()
                    .unwrap()
                    .head
                    .starts_with("GET /v1.0/drives/drive/items/existing")
            );
            match change {
                "retention" => {
                    assert!(calls.last().unwrap().head.contains("/retentionLabel "));
                    assert!(matches!(result, Err(UploadError::ContentRestricted)));
                }
                "checkout" => assert!(matches!(result, Err(UploadError::Checkout))),
                "cooldown" => assert!(matches!(
                    result,
                    Err(UploadError::Provider(ProviderError::Throttled(_)))
                )),
                "bad-fields" => assert!(matches!(
                    result,
                    Err(UploadError::Provider(ProviderError::Protocol(_)))
                )),
                "edit-revoked" => assert!(matches!(result, Err(UploadError::MissingEditRight))),
                "denied" | "tenant" => assert!(matches!(
                    result,
                    Err(UploadError::Provider(ProviderError::Permission))
                )),
                "gone" => assert!(matches!(
                    result,
                    Err(UploadError::Provider(ProviderError::NotFound))
                )),
                _ => assert!(matches!(result, Err(UploadError::Conflict))),
            }
        }
    }
}

#[tokio::test]
async fn replacements_stage_bytes_then_condition_the_final_commit_and_preserve_conflicts() {
    for conflict in [false, true] {
        let request = spec(b"replacement", true);
        let (p, server) = fixture(vec![
            reply(200, node(&request, "\"original\"").to_string()),
            reply(200, session(None, true)),
            reply(200, node(&request, "\"original\"").to_string()),
            reply(202, session(Some(vec![]), false)),
            reply(
                200,
                r#"{"id":"drive","name":"Fixture","driveType":"personal"}"#,
            ),
            reply(200, node(&request, "\"original\"").to_string()),
            reply(
                if conflict { 412 } else { 200 },
                node(&request, "new-tag").to_string(),
            ),
        ])
        .await;
        let cancel = CancellationToken::new();
        let first = more(p.begin_upload(&request, &cancel).await.unwrap());
        let step = p
            .upload_part(
                &request,
                &first.checkpoint,
                0,
                b"replacement".to_vec(),
                &cancel,
            )
            .await
            .unwrap();
        let UploadStep::Commit(checkpoint) = step else {
            panic!("replacement must require a separate commit")
        };
        let result = p.commit_upload(&request, &checkpoint, &cancel).await;
        if conflict {
            assert!(matches!(result, Err(UploadError::Conflict)));
        } else {
            assert!(matches!(result, Ok(UploadStep::Complete(_))));
        }
        let requests = server.await.unwrap();
        assert!(
            requests[1]
                .head
                .to_lowercase()
                .contains("if-match: \"original\"")
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&requests[1].body).unwrap()["deferCommit"],
            true
        );
        assert!(!requests[3].head.to_lowercase().contains("authorization:"));
        assert!(
            requests[6]
                .head
                .starts_with("PUT /v1.0/drives/drive/items/root:/Saved.txt ")
        );
        assert!(
            requests[6]
                .head
                .to_lowercase()
                .contains("if-match: \"original\"")
        );
        assert!(serde_json::from_slice::<serde_json::Value>(&requests[6].body).unwrap()["@microsoft.graph.sourceUrl"].as_str().unwrap().ends_with("/PRIVATE-CHECKPOINT"));
    }
}

#[tokio::test]
async fn business_commit_uses_zero_length_session_post_with_precondition_and_no_bearer() {
    for kind in ["business", "documentLibrary"] {
        for conflict in [false, true] {
            let request = spec(b"replacement", true);
            let (p, server) = fixture(vec![
                reply(200, node(&request, "\"original\"").to_string()),
                reply(200, session(None, true)),
                reply(200, node(&request, "\"original\"").to_string()),
                reply(202, session(Some(vec![]), false)),
                reply(
                    200,
                    json!({"id":"drive", "name":"Fixture", "driveType":kind}).to_string(),
                ),
                reply(200, node(&request, "\"original\"").to_string()),
                reply(
                    if conflict { 412 } else { 200 },
                    node(&request, "new-tag").to_string(),
                ),
            ])
            .await;
            let cancel = CancellationToken::new();
            let first = more(p.begin_upload(&request, &cancel).await.unwrap());
            let UploadStep::Commit(checkpoint) = p
                .upload_part(
                    &request,
                    &first.checkpoint,
                    0,
                    b"replacement".to_vec(),
                    &cancel,
                )
                .await
                .unwrap()
            else {
                panic!("expected staged commit");
            };
            let result = p.commit_upload(&request, &checkpoint, &cancel).await;
            if conflict {
                assert!(matches!(result, Err(UploadError::Conflict)));
            } else {
                assert!(matches!(result, Ok(UploadStep::Complete(_))));
            }
            let requests = server.await.unwrap();
            let commit = &requests[6];
            assert!(commit.head.starts_with("POST /session/PRIVATE-CHECKPOINT "));
            assert!(commit.head.to_lowercase().contains("content-length: 0\r\n"));
            assert!(
                commit
                    .head
                    .to_lowercase()
                    .contains("if-match: \"original\"\r\n")
            );
            assert!(!commit.head.to_lowercase().contains("authorization:"));
            assert!(commit.body.is_empty());
        }
    }
}

#[tokio::test]
async fn zero_byte_upload_checks_replacements_before_a_conditional_put() {
    for replace in [false, true] {
        let request = spec(b"", replace);
        let mut responses = Vec::new();
        if replace {
            responses.push(reply(200, node(&request, "\"original\"").to_string()));
        } else {
            responses.push(root_metadata());
        }
        responses.push(reply(
            if replace { 412 } else { 201 },
            node(&request, "new-tag").to_string(),
        ));
        let (p, server) = fixture(responses).await;
        let result = p.begin_upload(&request, &CancellationToken::new()).await;
        if replace {
            assert!(matches!(result, Err(UploadError::Conflict)));
        } else {
            assert!(matches!(result, Ok(UploadStep::Complete(_))));
        }
        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        if replace {
            assert!(
                requests[0]
                    .head
                    .starts_with("GET /v1.0/drives/drive/items/existing?%24select=")
            );
        }
        let put = requests.last().unwrap();
        assert!(put.head.starts_with("PUT "));
        assert!(put.body.is_empty());
        assert!(put.head.to_lowercase().contains("content-length: 0\r\n"));
        assert!(!put.head.to_lowercase().contains("content-range:"));
        if replace {
            assert!(put.head.to_lowercase().contains("if-match: \"original\""));
        } else {
            assert!(
                put.head
                    .contains("%40microsoft.graph.conflictBehavior=fail")
            );
        }
    }
}

#[tokio::test]
async fn shared_cooldown_before_create_differs_from_throttled_write_response() {
    use cirrove_core::mutation::{MutationError, MutationIntent, MutationProvider};

    let cancel = CancellationToken::new();
    for before in [false, true] {
        for action in ["folder", "empty", "upload"] {
            let mut replies = vec![root_metadata()];
            if !before {
                let mut throttled = reply(429, "private");
                throttled.headers = "Retry-After: 60\r\n".into();
                replies.push(throttled);
            }
            replies[0].start_cooldown = before;
            let (graph, server) = fixture(replies).await;
            let unsent = if action == "folder" {
                let mut request = mutation_request(false);
                request.intent = MutationIntent::CreateFolder {
                    parent: "root".into(),
                    name: "Team".into(),
                };
                match graph.mutate(&request, &cancel).await {
                    Err(MutationError::CreateNotSent(ProviderError::Throttled(_))) => true,
                    Err(MutationError::Provider(ProviderError::Throttled(_))) => false,
                    _ => panic!("missing folder throttle"),
                }
            } else {
                let request = spec(if action == "empty" { b"" } else { b"abc" }, false);
                match graph.begin_upload(&request, &cancel).await {
                    Err(UploadError::CreateNotSent(ProviderError::Throttled(_))) => true,
                    Err(UploadError::Provider(ProviderError::Throttled(_))) => false,
                    _ => panic!("missing {action} throttle"),
                }
            };
            assert_eq!(unsent, before, "{action}");
            assert_eq!(server.await.unwrap().len(), if before { 1 } else { 2 });
        }
    }
}

#[tokio::test]
async fn upload_throttling_applies_to_metadata_and_never_exposes_response_details() {
    let request = spec(b"abc", false);
    let mut throttled = reply(429, "PRIVATE-PROVIDER-BODY");
    throttled.headers = "Retry-After: 60\r\n".into();
    let (p, server) = fixture(vec![
        root_metadata(),
        reply(200, session(None, true)),
        root_metadata(),
        throttled,
    ])
    .await;
    let cancel = CancellationToken::new();
    let first = more(p.begin_upload(&request, &cancel).await.unwrap());
    let error = p
        .upload_part(&request, &first.checkpoint, 0, b"abc".to_vec(), &cancel)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        UploadError::Provider(ProviderError::Throttled(_))
    ));
    assert!(!format!("{error:?}").contains("PRIVATE"));
    assert!(matches!(
        p.changes(&request.scope, None, &cancel).await,
        Err(ProviderError::Throttled(_))
    ));
    for data in [b"".as_slice(), b"abc"] {
        assert!(matches!(
            p.begin_upload(&spec(data, false), &cancel).await,
            Err(UploadError::CreateNotSent(ProviderError::Throttled(_)))
        ));
    }
    assert!(matches!(
        p.begin_upload(&spec(b"abc", true), &cancel).await,
        Err(UploadError::Provider(ProviderError::Throttled(_)))
    ));
    assert_eq!(server.await.unwrap().len(), 4);
}

#[tokio::test]
async fn session_inspection_distinguishes_forbidden_from_missing() {
    let request = spec(b"abc", false);
    let cancel = CancellationToken::new();
    for status in [401, 403, 404, 410] {
        let (graph, server) = fixture(vec![
            root_metadata(),
            reply(200, session(None, true)),
            reply(status, "private"),
        ])
        .await;
        let first = more(graph.begin_upload(&request, &cancel).await.unwrap());
        let error = graph
            .inspect_upload(&request, &first.checkpoint, &cancel)
            .await
            .unwrap_err();
        if status == 403 {
            assert!(matches!(
                error,
                UploadError::Provider(ProviderError::Permission)
            ));
        } else {
            assert!(matches!(error, UploadError::SessionGone));
        }
        let calls = server.await.unwrap();
        assert_eq!(calls.len(), 3);
        assert!(calls[2].head.starts_with("GET "));
        assert!(!calls[2].head.to_lowercase().contains("authorization:"));
    }
}

#[tokio::test]
async fn upload_redirects_are_not_followed_and_missing_sessions_are_uncertain() {
    let trap = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let request = spec(b"abc", false);
    let mut redirect = reply(307, "");
    redirect.headers = format!("Location: http://{}/leak\r\n", trap.local_addr().unwrap());
    let (p, server) = fixture(vec![
        root_metadata(),
        reply(200, session(None, true)),
        root_metadata(),
        redirect,
        reply(404, "PRIVATE-PROVIDER-BODY"),
    ])
    .await;
    let cancel = CancellationToken::new();
    let first = more(p.begin_upload(&request, &cancel).await.unwrap());
    assert!(matches!(
        p.upload_part(&request, &first.checkpoint, 0, b"abc".to_vec(), &cancel)
            .await,
        Err(UploadError::UnexpectedStatus(307))
    ));
    assert!(matches!(
        p.inspect_upload(&request, &first.checkpoint, &cancel).await,
        Err(UploadError::SessionGone)
    ));
    assert_eq!(server.await.unwrap().len(), 5);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), trap.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn checkpoints_bind_account_target_and_bytes_and_validate_expiry_before_network() {
    let request = spec(b"abc", false);
    let (p, server) = fixture(vec![root_metadata(), reply(200, session(None, true))]).await;
    let cancel = CancellationToken::new();
    let first = more(p.begin_upload(&request, &cancel).await.unwrap());
    let mut different = request.clone();
    different.scope.collection = "other-drive".into();
    assert!(matches!(
        p.inspect_upload(&different, &first.checkpoint, &cancel)
            .await,
        Err(UploadError::CheckpointInvalid)
    ));
    for invalid in ["", "{", "{}"] {
        assert!(matches!(
            p.inspect_upload(&request, &SecretString::from(invalid), &cancel)
                .await,
            Err(UploadError::CheckpointInvalid)
        ));
    }
    assert!(matches!(
        p.upload_part(&request, &first.checkpoint, 1, b"bc".to_vec(), &cancel)
            .await,
        Err(UploadError::Invalid)
    ));
    let mut saved: serde_json::Value =
        serde_json::from_str(first.checkpoint.expose_secret()).unwrap();
    saved["expires_at"] = json!(1);
    assert!(matches!(
        p.inspect_upload(&request, &SecretString::from(saved.to_string()), &cancel)
            .await,
        Err(UploadError::SessionGone)
    ));
    assert_eq!(server.await.unwrap().len(), 2);
}

#[test]
fn missing_ranges_are_bounded_sorted_nonoverlapping_and_aligned() {
    let size = 4 * ALIGNMENT;
    assert_eq!(
        next_range(
            &[
                format!("{}-", 2 * ALIGNMENT),
                format!("0-{}", ALIGNMENT - 1)
            ],
            size
        )
        .unwrap(),
        (0, ALIGNMENT as u32)
    );
    for ranges in [
        vec![],
        vec!["0-".into(), "1-".into()],
        vec!["-1".into()],
        vec![format!("{size}-")],
        vec!["1-".into()],
        vec!["0-2".into()],
    ] {
        assert!(next_range(&ranges, size).is_err());
    }
    assert_eq!(next_range(&["0-".into()], 3).unwrap(), (0, 3));
}

#[tokio::test]
async fn reconciliation_verifies_content_only_for_a_known_replacement() {
    for (replace, matches) in [(true, false), (true, true), (false, true)] {
        let request = spec(b"abc", replace);
        assert_eq!(
            request.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let metadata = node(&request, "new-tag").to_string();
        let mut download = reply(206, if matches { "abc" } else { "xyz" });
        download.headers = "Content-Range: bytes 0-2/3\r\n".into();
        let (p, server) = fixture(vec![
            reply(200, metadata.clone()),
            reply(200, metadata.clone()),
            download,
            reply(200, metadata.clone()),
            reply(200, metadata),
        ])
        .await;
        let result = p
            .reconcile_upload(&request, None, &CancellationToken::new())
            .await
            .unwrap();
        if !replace {
            // Even a successful read-back could only establish byte equality.
            server.abort();
            assert!(
                matches!(result, Reconciliation::Conflict),
                "adopted a matching file by name"
            );
            assert_eq!(p.read_counters().content_get_attempts, 0);
            continue;
        }
        assert_eq!(matches, matches!(result, Reconciliation::Committed(_)));
        let requests = server.await.unwrap();
        assert!(requests.iter().all(|r| r.head.starts_with("GET ")));
        assert!(!requests[2].head.to_lowercase().contains("authorization:"));
    }
}

#[tokio::test]
async fn uncertain_create_distinguishes_absence_from_an_identical_sibling() {
    let cancel = CancellationToken::new();
    for bytes in [b"".as_slice(), b"abc"] {
        let request = spec(bytes, false);
        let mut sibling = node(&request, "other-v1");
        sibling["id"] = json!("other");
        for status in [404, 403, 200] {
            let (graph, server) = fixture(vec![reply(status, sibling.to_string())]).await;
            let result = graph.reconcile_upload(&request, None, &cancel).await;
            let calls = server.await.unwrap();
            assert!(
                calls[0]
                    .head
                    .starts_with("GET /v1.0/drives/drive/items/root:/")
            );
            match status {
                404 => assert!(matches!(result, Ok(Reconciliation::Uncommitted))),
                403 => assert!(matches!(
                    result,
                    Err(UploadError::Provider(ProviderError::Permission))
                )),
                _ => assert!(
                    matches!(result, Ok(Reconciliation::Conflict)),
                    "occupied create must conflict after the path lookup"
                ),
            }
            assert_eq!(graph.read_counters().graph_get_attempts, 1);
        }
    }
}

#[tokio::test]
#[allow(clippy::result_large_err)] // tungstenite fixes this callback's error type.
async fn graph_notification_endpoint_uses_scoped_auth_and_releases_background_capacity() {
    use cirrove_core::notifications::{ChangeHintSender, NotificationState};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{accept_hdr_async, tungstenite::Message};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let notification_url = format!(
        "http://{}/callback?signed=fixture-only",
        listener.local_addr().unwrap()
    );
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(
            stream,
            |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                assert!(!request.headers().contains_key("authorization"));
                assert_eq!(request.uri().path(), "/socket.io/");
                assert_eq!(
                    request.uri().query(),
                    Some("signed=fixture-only&EIO=4&transport=websocket")
                );
                Ok(response)
            },
        )
        .await
        .unwrap();
        socket
            .send(Message::Text(
                "0{\"sid\":\"fixture\",\"pingInterval\":25000,\"pingTimeout\":20000}".into(),
            ))
            .await
            .unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_text().unwrap(),
            "40/callback,"
        );
        socket
            .send(Message::Text("40/callback,{\"sid\":\"ready\"}".into()))
            .await
            .unwrap();
        stop.cancelled().await;
    });
    let (provider, requests) = fixture(vec![
        reply(200, json!({"notificationUrl":notification_url}).to_string()),
        reply(
            200,
            r#"{"value":[],"@odata.deltaLink":"HOST/v1.0/drives/drive/root/delta?token=next"}"#,
        ),
    ])
    .await;
    let provider = Arc::new(provider);
    let (hints, mut receiver) = ChangeHintSender::channel();
    let graph = provider.clone();
    let token = cancel.clone();
    let scope = mutation_request(false).scope;
    let watched = scope.clone();
    let task = tokio::spawn(async move { graph.watch_changes(&watched, hints, &token).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if receiver.borrow_and_update().state == NotificationState::Connected {
                break;
            }
            receiver.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    provider.changes(&scope, None, &cancel).await.unwrap();
    cancel.cancel();
    assert!(matches!(task.await.unwrap(), Err(ProviderError::Cancelled)));
    server.await.unwrap();
    let requests = requests.await.unwrap();
    assert!(
        requests[0]
            .head
            .starts_with("GET /v1.0/drives/drive/root/subscriptions/socketIo ")
    );
    assert!(
        requests[0]
            .head
            .to_lowercase()
            .contains("authorization: bearer fake-graph-bearer")
    );
}

#[tokio::test]
async fn package_archive_is_refused_before_any_ordinary_upload_request() {
    let (provider, server) = fixture(vec![]).await;
    let mut request = spec(b"x", false);
    request.representation = cirrove_core::upload::UploadRepresentation::PackageArchive {
        expected_root: "Source.pages".into(),
        semantic: cirrove_core::upload::PackageSemanticIdentity {
            version: 1,
            sha256: "a".repeat(64),
            entries: 1,
            files: 1,
            expanded_bytes: 1,
        },
    };
    let cancel = CancellationToken::new();
    let checkpoint = SecretString::from("not-a-provider-session");
    assert!(matches!(
        provider.begin_upload(&request, &cancel).await,
        Err(UploadError::Unsupported(_))
    ));
    assert!(matches!(
        provider
            .inspect_upload(&request, &checkpoint, &cancel)
            .await,
        Err(UploadError::Unsupported(_))
    ));
    assert!(matches!(
        provider
            .upload_part(&request, &checkpoint, 0, b"x".to_vec(), &cancel)
            .await,
        Err(UploadError::Unsupported(_))
    ));
    assert!(matches!(
        provider.commit_upload(&request, &checkpoint, &cancel).await,
        Err(UploadError::Unsupported(_))
    ));
    assert!(matches!(
        provider.reconcile_upload(&request, None, &cancel).await,
        Err(UploadError::Unsupported(_))
    ));
    assert!(server.await.unwrap().is_empty());
}

#[tokio::test]
async fn native_trash_refused_before_any_onedrive_request() {
    use cirrove_core::mutation::*;
    let (provider, server) = fixture(vec![]).await;
    server.await.unwrap(); // No listener remains: accidental HTTP cannot produce Unsupported.
    let mut request = mutation_request(true);
    let mut before = mutation_node();
    before.kind = cirrove_core::NodeKind::Folder;
    before.package = true;
    request.intent = MutationIntent::TrashNativeDocument { before };
    let cancel = CancellationToken::new();
    assert!(request.validate().is_ok());
    assert!(matches!(
        provider.prepare_mutation(&request, &cancel).await,
        Err(MutationError::Unsupported(_))
    ));
    assert!(matches!(
        provider.mutate(&request, &cancel).await,
        Err(MutationError::Unsupported(_))
    ));
    assert!(matches!(
        provider.reconcile_mutation(&request, &cancel).await,
        Err(MutationError::Unsupported(_))
    ));
}

#[tokio::test]
async fn permanent_delete_requires_own_scope_and_concrete_version_before_http() {
    use cirrove_core::mutation::{MutationError, MutationProvider};
    let (graph, server) = fixture(vec![]).await;
    server.await.unwrap();
    let scope = spec(b"", false).scope;
    let cancel = CancellationToken::new();
    assert!(matches!(
        graph
            .delete_permanently(&scope, "item", Some("v1"), None, &cancel)
            .await,
        Err(MutationError::Invalid)
    ));
    for tag in [
        None,
        Some(""),
        Some(" "),
        Some("*"),
        Some("bad\nvalue"),
        Some("\"v1\", \"v2\""),
        Some("v1,v2"),
    ] {
        assert!(matches!(
            graph
                .delete_permanently(
                    &scope,
                    "item",
                    tag,
                    Some(Instant::now() + Duration::from_secs(5)),
                    &cancel
                )
                .await,
            Err(MutationError::Invalid)
        ));
    }
    for foreign in [
        Scope {
            account: "other".into(),
            ..scope.clone()
        },
        Scope {
            provider: "other".into(),
            ..scope.clone()
        },
        Scope {
            collection: String::new(),
            ..scope.clone()
        },
    ] {
        assert!(matches!(
            graph
                .delete_permanently(
                    &foreign,
                    "item",
                    Some("v1"),
                    Some(Instant::now() + Duration::from_secs(5)),
                    &cancel
                )
                .await,
            Err(MutationError::Invalid)
        ));
    }
}

#[tokio::test]
async fn permanent_delete_preserves_linked_scope_version_and_refusal() {
    use cirrove_core::mutation::{MutationError, MutationProvider};
    let (graph, server) = fixture(vec![reply(403, "")]).await;
    let scope = Scope {
        collection: "linked".into(),
        ..spec(b"", false).scope
    };
    let result = graph
        .delete_permanently(
            &scope,
            "item",
            Some("\"v1\""),
            Some(Instant::now() + Duration::from_secs(5)),
            &CancellationToken::new(),
        )
        .await;
    assert!(matches!(
        result,
        Err(MutationError::Provider(ProviderError::Permission))
    ));
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .head
            .starts_with("POST /v1.0/drives/linked/items/item/permanentDelete ")
    );
    assert!(
        requests[0]
            .head
            .lines()
            .any(|h| h.eq_ignore_ascii_case("if-match: \"v1\""))
    );
}

#[tokio::test]
async fn replacement_preflight_refuses_a_foreign_drive_or_shortcut_before_session_creation() {
    for data in [b"local edit".as_slice(), b""] {
        let request = spec(data, true);
        for (drive, shortcut) in [("other", false), ("drive", true)] {
            let mut metadata = json!({"id":"existing","name":"report","file":{},"eTag":"\"original\"",
            "parentReference":{"driveId":drive,"id":"parent"}});
            if shortcut {
                metadata["remoteItem"] =
                    json!({"id":"target","parentReference":{"driveId":"elsewhere"}});
            }
            let (graph, server) = fixture(vec![reply(200, metadata.to_string())]).await;
            assert!(matches!(
                graph
                    .begin_upload(&request, &CancellationToken::new())
                    .await,
                Err(UploadError::Conflict)
            ));
            let requests = server.await.unwrap();
            assert_eq!(requests.len(), 1);
            assert!(requests[0].head.starts_with("GET "));
        }
    }
}

#[tokio::test]
async fn permanent_delete_only_confirms_the_documented_response() {
    use cirrove_core::mutation::{MutationError, MutationProvider};
    for status in [404, 200, 202, 204, 412] {
        let (graph, server) = fixture(vec![reply(status, "")]).await;
        let result = graph
            .delete_permanently(
                &spec(b"", false).scope,
                "item",
                Some("v1"),
                Some(Instant::now() + Duration::from_secs(5)),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(server.await.unwrap().len(), 1);
        match status {
            204 => assert!(result.is_ok()),
            412 => assert!(matches!(result, Err(MutationError::Conflict))),
            _ => assert!(
                matches!(result, Err(MutationError::Uncertain)),
                "unexpected confirmation for HTTP {status}"
            ),
        }
    }
}

#[tokio::test]
async fn empty_upload_recovery_requires_consistent_file_and_destination_evidence() {
    for replace in [false, true] {
        let request = spec(b"", replace);
        let valid = node(&request, "new-tag");
        for (field, value) in [
            ("file", json!("false")),
            ("size", json!(null)),
            ("parentReference", json!({"id":"root"})),
            ("parentReference", json!({"id":"root","driveId":"other"})),
            (
                "parentReference",
                json!({"id":"different","driveId":"drive"}),
            ),
            ("name", json!("moved.txt")),
            (
                "remoteItem",
                json!({"id":"target","parentReference":{"driveId":"shared"}}),
            ),
            ("folder", json!({})),
        ] {
            // Replacements bind the existing item ID, not its path.
            if replace && (field == "name" || value["id"] == "different") {
                continue;
            }
            for first in [true, false] {
                if !replace && !first {
                    // A name lookup cannot authorize a second read by ID.
                    continue;
                }
                let mut responses = [valid.clone(), valid.clone()];
                responses[usize::from(!first)][field] = value.clone();
                let (graph, server) = fixture(
                    responses
                        .into_iter()
                        .take(if first { 1 } else { 2 })
                        .map(|v| reply(200, v.to_string()))
                        .collect(),
                )
                .await;
                let result = graph
                    .reconcile_upload(&request, None, &CancellationToken::new())
                    .await;
                assert!(
                    matches!(
                        result,
                        Err(UploadError::Uncertain) | Ok(Reconciliation::Conflict)
                    ),
                    "replace={replace} first={first} field={field}"
                );
                assert_eq!(server.await.unwrap().len(), if first { 1 } else { 2 });
            }
        }
        let (graph, server) = fixture(vec![
            reply(200, valid.to_string()),
            reply(200, valid.to_string()),
        ])
        .await;
        assert!(
            graph
                .receipt(&request, valid.to_string().as_bytes())
                .is_ok()
        );
        let result = graph
            .reconcile_upload(&request, None, &CancellationToken::new())
            .await;
        if replace {
            assert!(matches!(result, Ok(Reconciliation::Committed(_))));
            assert_eq!(server.await.unwrap().len(), 2);
        } else {
            server.abort();
            assert!(
                matches!(result, Ok(Reconciliation::Conflict)),
                "adopted an empty file by name"
            );
            assert_eq!(graph.read_counters().graph_get_attempts, 1);
        }
    }
}

#[tokio::test]
async fn create_rechecks_cooldown_after_authentication_refresh() {
    struct DuringRefresh(Arc<tokio::sync::Mutex<Option<Instant>>>);
    #[async_trait]
    impl crate::TokenSource for DuringRefresh {
        async fn access_token(&self) -> std::result::Result<SecretString, ProviderError> {
            Ok(SecretString::from("fixture"))
        }
        async fn invalidate(&self, _: &SecretString) {
            *self.0.lock().await = Some(Instant::now() + Duration::from_secs(60));
        }
    }
    let (mut graph, server) = fixture(vec![root_metadata(), reply(401, "private")]).await;
    graph.tokens = Arc::new(DuringRefresh(graph.cooldown.clone()));
    let result = graph
        .begin_upload(&spec(b"", false), &CancellationToken::new())
        .await;
    let trace = server.await.unwrap();
    assert!(trace[1].head.starts_with("PUT "));
    // One PUT already went on the wire. The cooldown blocks the
    // authentication retry but cannot establish an unsent operation.
    assert!(matches!(
        result,
        Err(UploadError::Provider(ProviderError::Throttled(_)))
    ));
}

#[tokio::test]
async fn permanent_delete_deadline_covers_token_wait_and_retry_but_not_the_reply() {
    use cirrove_core::mutation::{MutationError, MutationProvider};
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Delay {
        deadline: Instant,
        calls: AtomicUsize,
        delay_at: usize,
    }
    #[async_trait]
    impl crate::TokenSource for Delay {
        async fn access_token(&self) -> std::result::Result<SecretString, ProviderError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == self.delay_at {
                tokio::time::sleep_until(self.deadline).await;
            }
            Ok(SecretString::from("fixture"))
        }
    }

    for (delay_at, expected_posts) in [(0, 0), (1, 1), (2, 1)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/v1.0/", listener.local_addr().unwrap())).unwrap();
        let deadline = Instant::now() + Duration::from_millis(400);
        let tokens = Arc::new(Delay {
            deadline,
            calls: AtomicUsize::new(0),
            delay_at,
        });
        let graph = OneDrive::build("fixture".into(), tokens.clone(), base).unwrap();
        let scope = spec(b"", false).scope;
        let cancel = CancellationToken::new();
        let mut posts = 0;
        let server = async {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    assert!(head.len() < 8192);
                    head.push(socket.read_u8().await.unwrap());
                }
                assert!(head.starts_with(b"POST /v1.0/drives/drive/items/item/permanentDelete "));
                posts += 1;
                let status = if delay_at == 1 && posts == 1 {
                    "401 Unauthorized"
                } else {
                    tokio::time::sleep_until(deadline + Duration::from_millis(20)).await;
                    "204 No Content"
                };
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
        };
        let outcome = tokio::select! {
            result = graph.delete_permanently(&scope,"item", Some("v1"),Some(deadline), &cancel) => result,
            _ = server => unreachable!(),
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("delete stalled"),
        };
        assert_eq!(posts, expected_posts, "request sent after deadline");
        assert_eq!(
            tokens.calls.load(Ordering::SeqCst),
            if delay_at == 1 { 2 } else { 1 }
        );
        if delay_at == 2 {
            assert!(outcome.is_ok());
        } else {
            assert!(matches!(
                outcome,
                Err(MutationError::Provider(ProviderError::Cancelled))
            ));
        }
    }
}

#[tokio::test]
async fn account_cooldown_during_authorization_stops_move_and_replacement() {
    use cirrove_core::mutation::{MutationError, MutationProvider};
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Cooldown(Arc<tokio::sync::Mutex<Option<Instant>>>, AtomicUsize);
    #[async_trait]
    impl crate::TokenSource for Cooldown {
        async fn access_token(&self) -> std::result::Result<SecretString, ProviderError> {
            if self.1.fetch_sub(1, Ordering::SeqCst) == 1 {
                *self.0.lock().await = Some(Instant::now() + Duration::from_secs(60));
            }
            Ok(SecretString::from("fixture"))
        }
    }
    let cancel = CancellationToken::new();
    for action in ["metadata", "move", "recycle", "empty", "upload"] {
        let request = spec(if action == "empty" { b"" } else { b"abc" }, true);
        let replies = match action {
            "metadata" => vec![],
            "move" => vec![source_metadata(), destination_metadata()],
            "recycle" => vec![source_metadata()],
            _ => vec![reply(200, node(&request, "\"original\"").to_string())],
        };
        let count = replies.len();
        let (mut graph, server) = fixture(replies).await;
        graph.tokens = Arc::new(Cooldown(
            graph.cooldown.clone(),
            AtomicUsize::new(count + 1),
        ));
        let stopped = match action {
            "metadata" => matches!(
                graph.changes(&request.scope, None, &cancel).await,
                Err(ProviderError::Throttled(_))
            ),
            "move" | "recycle" => matches!(
                graph
                    .mutate(&mutation_request(action == "recycle"), &cancel)
                    .await,
                Err(MutationError::Provider(ProviderError::Throttled(_)))
            ),
            _ => matches!(
                graph.begin_upload(&request, &cancel).await,
                Err(UploadError::Provider(ProviderError::Throttled(_)))
            ),
        };
        assert!(stopped, "{action} ignored the cooldown");
        assert_eq!(server.await.unwrap().len(), count);
    }
}

#[tokio::test]
async fn permanent_delete_throttle_also_pauses_later_metadata() {
    use cirrove_core::mutation::{MutationError, MutationProvider};
    for status in [429, 503] {
        let mut response = reply(status, "private");
        response.headers = "Retry-After: 60\r\n".into();
        let (graph, server) = fixture(vec![response]).await;
        let scope = spec(b"", false).scope;
        let cancel = CancellationToken::new();
        let result = graph
            .delete_permanently(
                &scope,
                "item",
                Some("v1"),
                Some(Instant::now() + Duration::from_secs(5)),
                &cancel,
            )
            .await;
        assert!(matches!(result, Err(MutationError::Uncertain)));
        assert_eq!(server.await.unwrap().len(), 1);
        assert!(matches!(
            graph.changes(&scope, None, &cancel).await,
            Err(ProviderError::Throttled(_))
        ));
    }
}

#[tokio::test]
async fn expired_replacement_retains_location_but_never_reuses_transport() {
    let request = spec(b"abc", true);
    let cancel = CancellationToken::new();
    let original = node(&request, "\"original\"");
    let mut renamed = original.clone();
    renamed["name"] = json!("renamed.txt");
    let (graph, server) = fixture(vec![
        reply(200, original.to_string()),
        reply(200, session(None, true)),
        reply(200, original.to_string()),
        reply(200, renamed.to_string()),
        reply(200, original.to_string()),
        reply(200, original.to_string()),
    ])
    .await;
    let first = more(graph.begin_upload(&request, &cancel).await.unwrap());
    let mut saved: Session = serde_json::from_str(first.checkpoint.expose_secret()).unwrap();
    saved.expires_at = 1;
    let expired = SecretString::from(serde_json::to_string(&saved).unwrap());
    assert!(matches!(
        graph.inspect_upload(&request, &expired, &cancel).await,
        Err(UploadError::SessionGone)
    ));
    assert!(matches!(
        graph
            .restart_verified_upload(&request, None, true, &cancel)
            .await,
        Err(UploadError::Conflict)
    ));
    assert!(matches!(
        graph
            .restart_verified_upload(&request, Some(&first.checkpoint), false, &cancel)
            .await,
        Err(UploadError::Uncertain)
    ));
    assert!(matches!(
        graph
            .reconcile_upload(&request, Some(&expired), &cancel)
            .await,
        Ok(Reconciliation::Uncommitted)
    ));
    saved.commit_target = None;
    for checkpoint in [
        expired,
        SecretString::from(serde_json::to_string(&saved).unwrap()),
        SecretString::from("{}"),
    ] {
        assert!(matches!(
            graph
                .reconcile_upload(&request, Some(&checkpoint), &cancel)
                .await,
            Ok(Reconciliation::Conflict)
        ));
    }
    assert_eq!(server.await.unwrap().len(), 6);
}

#[tokio::test]
async fn direct_linked_put_requires_a_changed_version_at_the_original_location() {
    for case in ["unchanged", "missing", "moved", "renamed", "valid"] {
        let request = spec(b"edit", true);
        let mut current = node(&request, "\"original\"");
        current["parentReference"]["driveType"] = json!("business");
        with_edit_rights(&mut current, "0x04");
        let mut receipt = node(&request, "\"new\"");
        match case {
            "unchanged" => receipt["eTag"] = current["eTag"].clone(),
            "missing" => receipt["eTag"] = json!(null),
            "moved" => receipt["parentReference"]["id"] = json!("another"),
            "renamed" => receipt["name"] = json!("other.txt"),
            _ => {}
        }
        let (graph, server) = fixture(vec![
            reply(200, current.to_string()),
            reply(404, ""),
            reply(200, receipt.to_string()),
        ])
        .await;
        let result = graph
            .with_checkout_identity("me", ACCOUNT_TENANT)
            .with_mounted_drive("home")
            .begin_tracked(
                &request,
                &CancellationToken::new(),
                &mut CreateDispatch::Unknown,
                None,
                Some(b"edit".to_vec()),
            )
            .await;
        let calls = server.await.unwrap();
        assert!(
            calls[2]
                .head
                .starts_with("PUT /v1.0/drives/drive/items/existing/content ")
        );
        if case == "valid" {
            assert!(matches!(result, Ok(UploadStep::Complete(_))));
        } else {
            assert!(matches!(result, Err(UploadError::Uncertain)), "{case}");
        }
    }
}

#[tokio::test]
async fn linked_payload_selection_is_bounded_and_excludes_creates_and_primary_items() {
    let (graph, server) = fixture(vec![]).await;
    let graph = graph.with_checkout_identity("me", ACCOUNT_TENANT);
    let mut request = spec(b"edit", true);
    assert!(!graph.requires_begin_payload(&request));
    assert!(
        !graph
            .clone()
            .with_mounted_drive("drive")
            .requires_begin_payload(&request)
    );
    let graph = graph.with_mounted_drive("home");
    assert!(!graph.requires_begin_payload(&spec(b"edit", false)));
    for (size, expected) in [
        (0, false),
        (1, true),
        (ALIGNMENT, true),
        (ALIGNMENT + 1, false),
    ] {
        request.size = size;
        assert_eq!(graph.requires_begin_payload(&request), expected);
    }
    let payload = std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    request.size = payload.metadata().unwrap().len();
    assert!(matches!(
        graph
            .begin_upload_from_payload_for_operation(
                "fixture",
                &request,
                payload,
                &CancellationToken::new()
            )
            .await,
        Err(UploadError::Invalid)
    ));
    assert!(server.await.unwrap().is_empty());
}

#[tokio::test]
async fn linked_replacement_keeps_sessions_without_business_evidence_and_respects_policy() {
    let request = spec(b"edit", true);
    for case in [
        "missing tenant",
        "missing type",
        "library",
        "personal",
        "blocked",
        "foreign",
        "stale",
    ] {
        let mut current = node(&request, "\"original\"");
        if case != "missing type" {
            current["parentReference"]["driveType"] = json!(match case {
                "library" => "documentLibrary",
                "personal" => "personal",
                _ => "business",
            });
        }
        if case != "missing tenant" {
            current["sharepointIds"] = json!({"tenantId":if case=="foreign"{"00000000-0000-4000-8000-000000000019"}else{ACCOUNT_TENANT}});
        }
        if case == "stale" {
            current["eTag"] = json!("changed");
        }
        let mut replies = vec![reply(200, current.to_string())];
        match case {
            "blocked" => replies.push(reply(200, CONTENT_BLOCK)),
            "foreign" | "stale" => {}
            _ => replies.extend([reply(404, ""), reply(200, session(None, true))]),
        }
        let (graph, server) = fixture(replies).await;
        let result = graph
            .with_checkout_identity("me", ACCOUNT_TENANT)
            .with_mounted_drive("home")
            .begin_tracked(
                &request,
                &CancellationToken::new(),
                &mut CreateDispatch::Unknown,
                None,
                Some(b"edit".to_vec()),
            )
            .await;
        let calls = server.await.unwrap();
        assert!(calls.iter().all(|r| !r.head.starts_with("PUT ")));
        match case {
            "blocked" => assert!(matches!(result, Err(UploadError::ContentRestricted))),
            "foreign" => assert!(matches!(
                result,
                Err(UploadError::Provider(ProviderError::Permission))
            )),
            "stale" => assert!(matches!(result, Err(UploadError::Conflict))),
            _ => {
                assert!(matches!(result, Ok(UploadStep::Continue(_))));
                assert!(
                    calls[2]
                        .head
                        .starts_with("POST /v1.0/drives/drive/items/existing/createUploadSession ")
                );
            }
        }
    }
}

#[tokio::test]
async fn lost_linked_put_response_reconciles_contents_without_another_write() {
    for matches in [true, false] {
        let request = spec(b"abc", true);
        let mut current = node(&request, "\"original\"");
        current["parentReference"]["driveType"] = json!("business");
        current["sharepointIds"] = json!({"tenantId":ACCOUNT_TENANT});
        let metadata = node(&request, "\"new\"").to_string();
        let mut download = reply(206, if matches { "abc" } else { "xyz" });
        download.headers = "Content-Range: bytes 0-2/3\r\n".into();
        let (graph, server) = fixture(vec![
            reply(200, current.to_string()),
            reply(404, ""),
            reply(0, ""),
            reply(200, metadata.clone()),
            reply(200, metadata.clone()),
            download,
            reply(200, metadata.clone()),
            reply(200, metadata),
        ])
        .await;
        let graph = graph
            .with_checkout_identity("me", ACCOUNT_TENANT)
            .with_mounted_drive("home");
        let cancel = CancellationToken::new();
        assert!(matches!(
            graph
                .begin_tracked(
                    &request,
                    &cancel,
                    &mut CreateDispatch::Unknown,
                    None,
                    Some(b"abc".to_vec())
                )
                .await,
            Err(UploadError::Uncertain)
        ));
        let result = graph
            .reconcile_upload(&request, None, &cancel)
            .await
            .unwrap();
        if matches {
            assert!(matches!(result, Reconciliation::Committed(_)));
        } else {
            assert!(matches!(result, Reconciliation::Conflict));
        }
        let calls = server.await.unwrap();
        assert!(
            calls[2]
                .head
                .starts_with("PUT /v1.0/drives/drive/items/existing/content ")
        );
        assert_eq!(calls[2].body, b"abc");
        assert!(calls[3..].iter().all(|c| c.head.starts_with("GET ")));
    }
}
