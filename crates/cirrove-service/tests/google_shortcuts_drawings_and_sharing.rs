//! Synthetic Drive v3/v2 protocol checks, including a private writable kernel mount.
#![allow(clippy::unwrap_used)]
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::{
    CancellationToken, Change, Checkpoint, CollectionInfo, MetadataProvider, NodeKind,
    ReadProvider, Scope,
    mutation::{
        MutationError, MutationIntent, MutationProvider, MutationReceipt, MutationReconciliation,
        MutationRequest,
    },
    sharing::{ShareAccess, ShareAudience, ShareError, ShareLinkParams, ShareTargetKind},
    upload::{
        CreateDispatch, UploadError, UploadIntent, UploadProvider, UploadRequest, UploadStep,
    },
};
use cirrove_googledrive::GoogleDrive;
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    journal::{MutationState, UploadJournal},
    writable::WritableSession,
};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const FOLDER: &str = "application/vnd.google-apps.folder";
const DRAWING: &str = "application/vnd.google-apps.drawing";
const SHORTCUT: &str = "application/vnd.google-apps.shortcut";
const DOMAIN: &str = "company.example";

struct NoCredentials;
#[async_trait::async_trait]
impl CredentialVault for NoCredentials {
    async fn load(&self, _: &str) -> anyhow::Result<Option<SecretString>> {
        Ok(None)
    }
    async fn save(&self, _: &str, _: SecretString) -> anyhow::Result<()> {
        panic!("no upload sessions expected")
    }
    async fn remove(&self, _: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

fn account(mount_path: PathBuf) -> Account {
    Account {
        id: ACCOUNT.into(),
        label: "google-fixture".into(),
        registration: AppRegistration::Google {
            client_id: "123-example.apps.googleusercontent.com".into(),
        },
        identity: Identity {
            tenant_id: String::new(),
            subject: "synthetic-user".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "synthetic-user".into(),
            display_name: "Fixture".into(),
        },
        credential_id: "00000000-0000-4000-8000-000000000002".into(),
        access: AccessMode::ReadWrite,
        drive: CollectionInfo {
            id: "root-id".into(),
            name: "My Drive".into(),
            drive_type: "my_drive".into(),
            web_url: String::new(),
        },
        root_id: "root-id".into(),
        mount_path,
        enabled: false,
        poll_seconds: 300,
        cache_bytes: 16 * 1024 * 1024,
    }
}

async fn read_http_request(socket: &mut tokio::net::TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    loop {
        let mut chunk = [0; 2048];
        let n = socket.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..n]);
        assert!(request.len() < 65536);
        if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&request[..end])
                .unwrap()
                .to_ascii_lowercase();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap_or("0")
                .parse::<usize>()
                .unwrap();
            if request.len() >= end + 4 + length {
                break;
            }
        }
    }
    request
}

fn scope() -> Scope {
    Scope {
        account: ACCOUNT.into(),
        provider: "googledrive".into(),
        collection: "root-id".into(),
    }
}

fn file(id: &str, mime: &str) -> Value {
    json!({"id":id, "name":id, "mimeType":mime, "parents":["root-id"], "version":"1",
        "capabilities":{"canShare":true,"canDownload":true}})
}

fn shortcuts() -> Vec<Value> {
    let mut files = vec![file("missing", SHORTCUT)];
    for (id, details) in [
        (
            "binary",
            json!({"targetId":"note","targetMimeType":"text/plain"}),
        ),
        (
            "folder",
            json!({"targetId":"empty","targetMimeType":FOLDER}),
        ),
        ("native", json!({"targetId":"art","targetMimeType":DRAWING})),
        ("broken", json!({"targetMimeType":FOLDER})),
        ("bad", json!({"targetId":"../","targetMimeType":FOLDER})),
        ("invalid", json!({"targetId":42,"targetMimeType":FOLDER})),
        (
            "third",
            json!({"targetId":"other","targetMimeType":"application/vnd.google-apps.drive-sdk"}),
        ),
    ] {
        let mut item = file(id, SHORTCUT);
        item["shortcutDetails"] = details;
        files.push(item);
    }
    files
}

#[derive(Default)]
struct Remote {
    files: Vec<Value>,
    exports: usize,
    grants: Vec<Value>,
    receipt: Option<Value>,
    events: Vec<String>,
    writes: usize,
    incomplete: bool,
    drop_patch: bool,
}

impl Remote {
    fn reply(&mut self, request: &str) -> Option<(u16, String)> {
        let mut words = request.split_ascii_whitespace();
        let method = words.next().unwrap();
        let url = reqwest::Url::parse(&format!("http://fixture{}", words.next().unwrap())).unwrap();
        let query = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        let param = |key: &str| query.get(key).map(|v| v.as_ref());
        let payload =
            || serde_json::from_str::<Value>(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        if method != "GET" {
            self.writes += 1;
        }
        let path = url.path();
        let id = path.rsplit('/').next().unwrap();
        let data = match (method, path) {
            ("GET", "/drive/v3/changes/startPageToken") => json!({"startPageToken":"first"}),
            ("GET", "/drive/v3/changes") => {
                assert!(
                    param("fields")
                        .unwrap()
                        .contains("shortcutDetails(targetId,targetMimeType")
                );
                let changes = self
                    .files
                    .iter()
                    .map(|f| json!({"fileId":f["id"],"file":f}))
                    .collect::<Vec<_>>();
                json!({"newStartPageToken":"next","changes":changes})
            }
            ("GET", "/drive/v3/files") => {
                assert!(
                    param("fields")
                        .unwrap()
                        .contains("shortcutDetails(targetId,targetMimeType")
                );
                let q = param("q").unwrap();
                assert!(q.contains("trashed = false"));
                let parent = q.split('\'').nth(1);
                if let Some(p) = parent.filter(|p| *p != "root-id") {
                    let second = param("pageToken") == Some("second");
                    self.events
                        .push(format!("list-{p}-{}", if second { 2 } else { 1 }));
                    if self.incomplete {
                        return Some((200, json!({"incompleteSearch":true}).to_string()));
                    }
                    if !second {
                        return Some((
                            200,
                            json!({"files":[],"nextPageToken":"second"}).to_string(),
                        ));
                    }
                }
                let files = self
                    .files
                    .iter()
                    .filter(|f| f["trashed"] != true && parent.is_none_or(|p| f["parents"][0] == p))
                    .collect::<Vec<_>>();
                json!({"files":files})
            }
            ("GET", "/drive/v3/files/art/export") => {
                self.exports += 1;
                return Some((
                    200,
                    match param("mimeType") {
                        Some("image/svg+xml") => "<svg/>",
                        Some("image/png") => "png",
                        Some("application/pdf") => "%PDF",
                        _ => panic!("unexpected export format"),
                    }
                    .into(),
                ));
            }
            ("POST", "/drive/v3/files/art/permissions") => {
                assert!(param("supportsAllDrives") == Some("true"));
                assert!(
                    param("fields")
                        .unwrap()
                        .split(',')
                        .any(|f| f == "allowFileDiscovery")
                );
                let grant = payload();
                assert_eq!(grant["allowFileDiscovery"], false);
                if grant["type"] == "domain" {
                    assert!(param("fields").unwrap().split(',').any(|f| f == "domain"));
                }
                self.grants.push(grant.clone());
                let mut receipt = self.receipt.take().unwrap_or(grant);
                receipt["id"] = json!("perm");
                receipt
            }
            ("GET", "/drive/v3/files/root-id") => {
                json!({"id":"root-id","name":"Root","mimeType":FOLDER,"version":"1"})
            }
            ("GET", _) if path.starts_with("/drive/v3/files/") => {
                let Some(f) = self.files.iter().find(|f| f["id"] == id) else {
                    return Some((404, "{}".into()));
                };
                f.clone()
            }
            ("GET" | "PATCH", _) if path.starts_with("/drive/v2/files/") => {
                self.events.push(format!("{method}-{id}"));
                let Some(f) = self.files.iter_mut().find(|f| f["id"] == id) else {
                    return Some((404, "{}".into()));
                };
                if method == "PATCH" {
                    assert!(
                        request
                            .lines()
                            .any(|line| line.eq_ignore_ascii_case("if-match: \"strong-1\""))
                    );
                    assert!(payload() == json!({"labels":{"trashed":true}}));
                    if id == "stale" {
                        return Some((412, "{}".into()));
                    }
                    f["trashed"] = json!(true);
                    f["version"] = json!("2");
                    if self.drop_patch {
                        return None;
                    }
                }
                json!({"id":id,"title":f["name"],"parents":[{"id":"root-id"}],"version":f["version"],
                    "mimeType":f["mimeType"],"etag":"\"strong-1\"","labels":{"trashed":f["trashed"]==true}})
            }
            _ => return Some((400, "{}".into())),
        };
        Some((200, data.to_string()))
    }
}

struct Fixture {
    remote: Arc<Mutex<Remote>>,
    drive: Arc<GoogleDrive>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
async fn fixture(files: Vec<Value>) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/drive/v3/", listener.local_addr().unwrap());
    let drive = Arc::new(
        GoogleDrive::synthetic_loopback(ACCOUNT.into(), "root-id".into(), &endpoint).unwrap(),
    );
    let remote = Arc::new(Mutex::new(Remote {
        files,
        ..Default::default()
    }));
    let state = remote.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let raw = read_http_request(&mut socket).await;
            if raw.is_empty() {
                continue;
            }
            let reply = state
                .lock()
                .unwrap()
                .reply(std::str::from_utf8(&raw).unwrap());
            if let Some((status, body)) = reply {
                let wire = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(wire.as_bytes()).await;
            }
        }
    });
    Fixture {
        drive,
        remote,
        server,
    }
}

#[tokio::test]
async fn shortcut_targets_and_malformed_siblings_survive_listing_and_changes() {
    let f = fixture(shortcuts()).await;
    let cancel = CancellationToken::new();
    let nodes = f
        .drive
        .children(&scope(), "root-id", None, &cancel)
        .await
        .expect("malformed shortcut aborted listing")
        .nodes;
    let baseline = f.drive.changes(&scope(), None, &cancel).await.unwrap();
    let Checkpoint::Continue(cursor) = &baseline.checkpoint else {
        panic!("missing catch-up")
    };
    let delta = f
        .drive
        .changes(&scope(), Some(cursor), &cancel)
        .await
        .unwrap();
    assert!(matches!(delta.checkpoint, Checkpoint::Complete(_)));
    for (alias, target, kind) in [
        ("binary", "note", NodeKind::File),
        ("folder", "empty", NodeKind::Folder),
        ("native", "art", NodeKind::Folder),
    ] {
        let node = nodes.iter().find(|node| node.id == alias).unwrap();
        assert!(node.kind == NodeKind::Shortcut && node.etag.is_none());
        let reference = node.target.as_ref().unwrap();
        assert!(
            reference.collection == "root-id"
                && reference.item == target
                && reference.kind == Some(kind)
        );
        for page in [&baseline, &delta] {
            assert!(
                page.changes
                    .iter()
                    .any(|change| matches!(change, Change::Upsert(n) if n == node))
            );
        }
    }
    assert_eq!(nodes.len(), 3);
    for id in ["missing", "broken", "bad", "invalid", "third"] {
        assert!(
            delta
                .changes
                .iter()
                .any(|change| matches!(change, Change::Delete { id: deleted } if deleted == id))
        );
    }
    assert_eq!(f.remote.lock().unwrap().writes, 0);
}

#[tokio::test]
async fn replacement_cannot_upload_through_a_shortcut_identity() {
    let f = fixture(shortcuts()).await;
    let cancel = CancellationToken::new();
    for size in [0, 32] {
        let request = UploadRequest {
            representation: Default::default(),
            scope: scope(),
            intent: UploadIntent::Replace {
                item: "binary".into(),
                expected_etag: "google-version:1".into(),
            },
            size,
            sha256: "0".repeat(64),
        };
        let UploadStep::Prepared(checkpoint) =
            f.drive.begin_upload(&request, &cancel).await.unwrap()
        else {
            panic!("missing checkpoint")
        };
        let result = f.drive.inspect_upload(&request, &checkpoint, &cancel).await;
        assert_eq!(
            f.remote.lock().unwrap().writes,
            0,
            "shortcut reached a mutating upload request"
        );
        assert!(matches!(result, Err(UploadError::Conflict)));
    }
}

#[tokio::test]
async fn drawings_resolve_without_exports_and_only_convert_the_selected_format() {
    let f = fixture(vec![file("art", DRAWING)]).await;
    let cancel = CancellationToken::new();
    let package = f.drive.node(&scope(), "art", &cancel).await.unwrap();
    assert!(
        package.package && package.name == "art [art].gdraw",
        "missing read-only Drawing package"
    );
    let children = f
        .drive
        .children_for_node(&scope(), &package, None, &cancel)
        .await
        .unwrap()
        .nodes;
    assert_eq!(children.len(), 4);
    let link = children
        .iter()
        .find(|node| node.name == "Open in Google.url")
        .unwrap();
    assert!(
        f.drive
            .read_range(&scope(), link, 0, 512, &cancel)
            .await
            .unwrap()
            .starts_with(b"[InternetShortcut]")
    );
    for node in std::iter::once(&package).chain(&children) {
        assert!(cirrove_googledrive::matches_cached_sharing_version(
            node, "art", "1"
        ));
        assert_eq!(
            cirrove_googledrive::is_generated_representation_id(&node.id),
            node != &package
        );
        let id = if node == link {
            node.parent_id.as_deref().unwrap()
        } else {
            &node.id
        };
        let url = f
            .drive
            .item_web_url(&scope(), id, &cancel)
            .await
            .unwrap()
            .unwrap();
        assert!(url == "https://docs.google.com/drawings/d/art/edit");
        let parsed = reqwest::Url::parse(&url).unwrap();
        assert!(cirrove_googledrive::is_browser_url(&parsed));
        assert!(cirrove_googledrive::is_sharing_url(&parsed));
        let inquiry = f
            .drive
            .item_sharing(&scope(), id, "", &cancel)
            .await
            .unwrap();
        assert!(inquiry.url.as_deref() == Some(url.as_str()));
        let confirmation = inquiry.native.unwrap().confirmation;
        assert!(confirmation.item_id == "art" && confirmation.kind == ShareTargetKind::Package);
        let params = ShareLinkParams {
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        f.drive
            .prepare_share_link(&scope(), "", &params, &cancel)
            .await
            .unwrap();
    }
    assert_eq!(f.remote.lock().unwrap().exports, 0);
    for (i, (ext, bytes)) in [("svg", "<svg/>"), ("png", "png"), ("pdf", "%PDF")]
        .into_iter()
        .enumerate()
    {
        let folder = children
            .iter()
            .find(|node| node.name == ext.to_uppercase())
            .unwrap();
        assert!(folder.package && cirrove_googledrive::format_source_id(&folder.id) == Some("art"));
        let exports = f
            .drive
            .children_for_node(&scope(), folder, None, &cancel)
            .await
            .unwrap()
            .nodes;
        assert_eq!(exports.len(), 1);
        let export = &exports[0];
        assert!(export.name == format!("Drawing.{ext}") && export.etag.is_none());
        assert!(cirrove_googledrive::matches_cached_sharing_version(
            export, "art", "1"
        ));
        assert!(
            f.drive
                .read_range(&scope(), export, 0, 512, &cancel)
                .await
                .unwrap()
                == bytes.as_bytes()
        );
        assert!(cirrove_googledrive::is_generated_representation_id(
            &export.id
        ));
        // A digest-based export resolves through its cached format parent.
        let parent = export.parent_id.as_deref().unwrap();
        let source = cirrove_googledrive::format_source_id(parent).unwrap();
        assert!(source == "art");
        let inquiry = f
            .drive
            .item_sharing(&scope(), source, DOMAIN, &cancel)
            .await
            .unwrap();
        assert!(inquiry.native.unwrap().confirmation.item_id == source);
        assert!(
            f.drive
                .item_web_url(&scope(), source, &cancel)
                .await
                .unwrap()
                == inquiry.url
        );
        assert_eq!(f.remote.lock().unwrap().exports, i + 1);
    }
    assert_eq!(f.remote.lock().unwrap().writes, 0);
}

#[tokio::test]
async fn workspace_and_consumer_grants_are_verified_once_after_the_revision_check() {
    let f = fixture(vec![file("art", DRAWING)]).await;
    let cancel = CancellationToken::new();
    let options = f
        .drive
        .item_sharing(&scope(), "art", DOMAIN, &cancel)
        .await
        .unwrap()
        .native
        .unwrap();
    assert_eq!(
        options.audiences,
        [ShareAudience::Organization, ShareAudience::Anyone],
        "missing Workspace audience"
    );
    let mut params = ShareLinkParams {
        confirmation: options.confirmation,
        audience: ShareAudience::Organization,
        access: ShareAccess::View,
        expires_on: None,
    };
    for tenant in [
        "",
        "gmail.com",
        "googlemail.com",
        "GMAIL.COM",
        "foo",
        "a..example",
        "-org.example",
        "org-.example",
        "org_ex.example",
        "127.0.0.1",
        "org.example.",
        "a@org.example",
        "org.example:80",
        "org.example ",
        "a.123",
        &format!("{}.example", "a".repeat(64)),
    ] {
        let options = f
            .drive
            .item_sharing(&scope(), "art", tenant, &cancel)
            .await
            .unwrap()
            .native
            .unwrap();
        assert_eq!(options.audiences, [ShareAudience::Anyone]);
        assert!(matches!(
            f.drive
                .prepare_share_link(&scope(), tenant, &params, &cancel)
                .await,
            Err(ShareError::InvalidRequest)
        ));
    }
    f.remote.lock().unwrap().files[0]["version"] = json!("2");
    assert!(matches!(
        f.drive
            .prepare_share_link(&scope(), DOMAIN, &params, &cancel)
            .await,
        Err(ShareError::ItemChanged)
    ));
    f.remote.lock().unwrap().files[0]["version"] = json!("1");
    for (tenant, audience, access, payload) in [
        (
            DOMAIN,
            ShareAudience::Organization,
            ShareAccess::View,
            json!({"type":"domain","domain":DOMAIN,"role":"reader","allowFileDiscovery":false}),
        ),
        (
            DOMAIN,
            ShareAudience::Organization,
            ShareAccess::Edit,
            json!({"type":"domain","domain":DOMAIN,"role":"writer","allowFileDiscovery":false}),
        ),
        (
            "gmail.com",
            ShareAudience::Anyone,
            ShareAccess::View,
            json!({"type":"anyone","role":"reader","allowFileDiscovery":false}),
        ),
    ] {
        params.audience = audience;
        params.access = access;
        let prepared = f
            .drive
            .prepare_share_link(&scope(), tenant, &params, &cancel)
            .await
            .unwrap();
        assert!(f.remote.lock().unwrap().grants.is_empty());
        if audience == ShareAudience::Organization {
            let mut receipt = payload.clone();
            receipt["domain"] = json!("COMPANY.Example");
            f.remote.lock().unwrap().receipt = Some(receipt);
        }
        prepared.dispatch(&cancel).await.unwrap();
        assert!(std::mem::take(&mut f.remote.lock().unwrap().grants) == [payload]);
    }
    params.audience = ShareAudience::Organization;
    for receipt in [
        json!({"type":"domain","domain":"other.example","role":"reader","allowFileDiscovery":false}),
        json!({"type":"domain","role":"reader","allowFileDiscovery":false}),
        json!({"type":"anyone","domain":DOMAIN,"role":"reader","allowFileDiscovery":false}),
        json!({"type":"domain","domain":DOMAIN,"role":"writer","allowFileDiscovery":false}),
    ] {
        f.remote.lock().unwrap().receipt = Some(receipt);
        let prepared = f
            .drive
            .prepare_share_link(&scope(), DOMAIN, &params, &cancel)
            .await
            .unwrap();
        assert!(matches!(
            prepared.dispatch(&cancel).await,
            Err(ShareError::Uncertain)
        ));
        assert_eq!(
            std::mem::take(&mut f.remote.lock().unwrap().grants).len(),
            1
        );
    }
    let remote = f.remote.lock().unwrap();
    assert_eq!(remote.writes, 7);
    assert_eq!(remote.exports, 0);
}

#[tokio::test]
async fn discoverable_or_unverified_grants_are_uncertain_without_replay() {
    let f = fixture(vec![file("art", DRAWING)]).await;
    let cancel = CancellationToken::new();
    let options = f
        .drive
        .item_sharing(&scope(), "art", DOMAIN, &cancel)
        .await
        .unwrap()
        .native
        .unwrap();
    let mut outcomes = Vec::new();
    for (audience, receipt) in [
        (
            ShareAudience::Organization,
            json!({"type":"domain","domain":DOMAIN,"role":"reader"}),
        ),
        (
            ShareAudience::Anyone,
            json!({"type":"anyone","role":"reader"}),
        ),
    ] {
        let params = ShareLinkParams {
            confirmation: options.confirmation.clone(),
            audience,
            access: ShareAccess::View,
            expires_on: None,
        };
        let mut discoverable = receipt.clone();
        discoverable["allowFileDiscovery"] = json!(true);
        for reply in [receipt, discoverable] {
            f.remote.lock().unwrap().receipt = Some(reply);
            let result = f
                .drive
                .create_share_link(&scope(), DOMAIN, &params, &cancel)
                .await;
            outcomes.push(matches!(result, Err(ShareError::Uncertain)));
            assert_eq!(f.remote.lock().unwrap().grants.len(), outcomes.len());
        }
    }
    assert_eq!(outcomes, [true; 4]);
}

async fn removal(f: &Fixture, id: &str) -> MutationRequest {
    let before = f
        .drive
        .node(&scope(), id, &CancellationToken::new())
        .await
        .unwrap();
    MutationRequest {
        scope: scope(),
        intent: MutationIntent::RemoveFolder { before },
    }
}

#[tokio::test]
async fn folder_trash_refuses_packages_and_roots_before_preparation() {
    let f = fixture(vec![
        file("doc", "application/vnd.google-apps.document"),
        file("empty", FOLDER),
    ])
    .await;
    let cancel = CancellationToken::new();
    let request = removal(&f, "doc").await;
    assert!(
        matches!(
            f.drive.prepare_mutation(&request, &cancel).await,
            Err(MutationError::Invalid)
        ),
        "package admitted for folder trash"
    );
    let mut request = removal(&f, "empty").await;
    for id in ["root", "root-id", "cirrove_format_svg_art"] {
        let MutationIntent::RemoveFolder { before } = &mut request.intent else {
            unreachable!()
        };
        before.id = id.into();
        assert!(matches!(
            f.drive.mutate(&request, &cancel).await,
            Err(MutationError::Invalid)
        ));
    }
    let remote = f.remote.lock().unwrap();
    assert!(remote.events.is_empty() && remote.writes == 0);
}

#[tokio::test]
async fn folder_trash_tracks_unsent_preflight_and_reconciles_lost_patch_by_id() {
    let f = fixture(vec![file("empty", FOLDER)]).await;
    let request = removal(&f, "empty").await;
    let cancel = CancellationToken::new();
    let mut dispatch = CreateDispatch::Unknown;
    f.remote.lock().unwrap().incomplete = true;
    let result = f
        .drive
        .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
        .await;
    assert!(
        matches!(result, Err(MutationError::CreateNotSent(_)))
            && dispatch == CreateDispatch::Checking,
        "incomplete search lost the unsent marker"
    );
    {
        let mut r = f.remote.lock().unwrap();
        assert_eq!(r.writes, 0);
        r.incomplete = false;
        let mut child = file("hidden", SHORTCUT);
        child["parents"] = json!(["empty"]);
        r.files.push(child);
    }
    let result = f
        .drive
        .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
        .await;
    assert!(matches!(result, Err(MutationError::Conflict)) && dispatch == CreateDispatch::Checking);
    {
        let mut r = f.remote.lock().unwrap();
        assert_eq!(r.writes, 0);
        r.files.pop();
        r.drop_patch = true;
    }
    let result = f
        .drive
        .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
        .await;
    assert!(matches!(result, Err(MutationError::Uncertain)) && dispatch == CreateDispatch::Unknown);
    assert!(
        matches!(f.drive.reconcile_mutation(&request,&cancel).await.unwrap(),MutationReconciliation::Applied(MutationReceipt::Removed{item}) if item=="empty")
    );
    f.remote.lock().unwrap().files[0]["trashed"] = json!(false);
    assert!(matches!(
        f.drive.reconcile_mutation(&request, &cancel).await.unwrap(),
        MutationReconciliation::Conflict
    ));
    f.remote.lock().unwrap().files[0]["version"] = json!("1");
    assert!(matches!(
        f.drive.reconcile_mutation(&request, &cancel).await.unwrap(),
        MutationReconciliation::Uncommitted
    ));
    f.remote.lock().unwrap().files.clear();
    assert!(matches!(
        f.drive.reconcile_mutation(&request, &cancel).await.unwrap(),
        MutationReconciliation::Indeterminate
    ));
    assert_eq!(f.remote.lock().unwrap().writes, 1);
}

async fn wait_for(session: &WritableSession, count: usize, state: MutationState) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let changes = session.mutations(0, 20).await.unwrap();
            if changes.len() == count && changes.last().unwrap().state == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("mutation did not reach expected state");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse; synthetic Google HTTP only"]
async fn real_rmdir_checks_all_pages_before_resolving_the_conditional_folder_etag() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("mount");
    fs::create_dir(&root).unwrap();
    let mut child = file("child", FOLDER);
    child["parents"] = json!(["full"]);
    let f = fixture(vec![
        file("empty", FOLDER),
        file("full", FOLDER),
        child,
        file("stale", FOLDER),
        file("art", DRAWING),
    ])
    .await;
    let session = mount_fixture(&f, &root, temp.path()).await;
    let mounted = session.clone();
    let outcome = tokio::spawn(async move {
        assert_eq!(
            fs::remove_dir(root.join("full [full]"))
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ENOTEMPTY)
        );
        fs::remove_dir(root.join("empty [empty]")).unwrap();
        wait_for(&mounted, 1, MutationState::Applied).await;
        fs::remove_dir(root.join("stale [stale]")).unwrap();
        wait_for(&mounted, 2, MutationState::Conflict).await;
        let remote = f.remote.lock().unwrap();
        assert_eq!(remote.writes, 2);
        for id in ["empty", "stale"] {
            let expected = [
                format!("list-{id}-1"),
                format!("list-{id}-2"),
                format!("GET-{id}"),
                format!("PATCH-{id}"),
            ];
            assert!(
                remote.events.windows(4).any(|events| events == expected),
                "folder ETag was resolved before completing the child scan"
            );
        }
        assert!(
            remote.files[0]["trashed"] == true
                && remote.files[1]["trashed"] != true
                && remote.files[3]["trashed"] != true
        );
        drop(remote);
        let package = root.join("art [art].gdraw");
        assert_eq!(
            fs::remove_dir(&package).unwrap_err().raw_os_error(),
            Some(libc::EOPNOTSUPP)
        );
        assert!(fs::read(package.join("SVG/Drawing.svg")).unwrap() == b"<svg/>");
    })
    .await;
    Arc::into_inner(session).unwrap().shutdown().await.unwrap();
    outcome.unwrap();
}

async fn mount_fixture(
    f: &Fixture,
    root: &std::path::Path,
    state: &std::path::Path,
) -> Arc<WritableSession> {
    let engine = Engine::new(
        account(root.to_owned()),
        f.drive.clone(),
        state.join("state"),
    )
    .await
    .unwrap();
    let journal = UploadJournal::open(&state.join("journal"), ACCOUNT, 1024 * 1024).unwrap();
    let session = Arc::new(
        WritableSession::mount(
            engine.clone(),
            Arc::new(Mutex::new(journal)),
            f.drive.clone(),
            Arc::new(NoCredentials),
        )
        .await
        .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while !engine
            .health()
            .await
            .iter()
            .any(|feed| feed.last_success.is_some())
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("initial feed");
    session
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse; synthetic Google HTTP only"]
async fn real_google_shortcuts_refuse_file_edits_and_namespace_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("mount");
    fs::create_dir(&root).unwrap();
    let binary = |id, parent| {
        let mut item = file(id, "text/plain");
        item["parents"] = json!([parent]);
        item["size"] = json!("0");
        item["headRevisionId"] = json!("rev1");
        item
    };
    let mut files = shortcuts();
    let mut sub = file("sub", FOLDER);
    sub["parents"] = json!(["empty"]);
    files.extend([
        file("empty", FOLDER),
        binary("note", "root-id"),
        binary("draft", "root-id"),
        binary("child", "empty"),
        binary("other", "empty"),
        sub,
    ]);
    let f = fixture(files).await;
    let session = mount_fixture(&f, &root, temp.path()).await;
    let alias = root.join("binary [binary]");
    let folder = root.join("folder [folder]");
    let child = folder.join("child [child]");
    let draft = root.join("draft [draft]");
    let result = tokio::task::spawn_blocking(move || {
        assert!(alias.is_file() && child.is_file() && draft.is_file());
        assert!(fs::File::open(&alias).is_ok());
        [
            fs::OpenOptions::new().write(true).open(&alias).map(drop),
            fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&alias)
                .map(drop),
            fs::rename(&draft, &alias),
            fs::File::create_new(folder.join("new")).map(drop),
            fs::create_dir(folder.join("dir")),
            fs::OpenOptions::new().write(true).open(&child).map(drop),
            fs::rename(&draft, &child),
            fs::rename(&child, folder.join("other [other]")),
            fs::rename(&child, folder.join("renamed")),
            fs::remove_file(&child),
            fs::remove_dir(folder.join("sub [sub]")),
        ]
        .map(|result| result.err().and_then(|e| e.raw_os_error()))
    })
    .await;
    let uploads = session.uploads(0, 10).await.unwrap();
    let mutations = session.mutations(0, 10).await.unwrap();
    Arc::into_inner(session).unwrap().shutdown().await.unwrap();
    let errors = result.unwrap();
    assert!(
        errors
            .iter()
            .all(|e| matches!(e, Some(libc::EACCES | libc::EOPNOTSUPP))),
        "{errors:?}"
    );
    assert!(uploads.is_empty() && mutations.is_empty());
    assert_eq!(f.remote.lock().unwrap().writes, 0);
}
