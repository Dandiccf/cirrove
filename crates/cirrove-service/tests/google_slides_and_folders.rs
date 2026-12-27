//! Writable kernel mounts backed only by a synthetic Google HTTP server.
#![allow(clippy::unwrap_used)]
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::CollectionInfo;
use cirrove_googledrive::GoogleDrive;
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    journal::{MutationState, UploadJournal},
    refresh,
    writable::WritableSession,
};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const FOLDER: &str = "application/vnd.google-apps.folder";
const SLIDES: &str = "Deck [deck].gslides";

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

struct Remote {
    files: Vec<Value>,
    exports: usize,
    patches: usize,
    publish_changes: bool,
}

impl Remote {
    fn new() -> Self {
        Self {
            files: vec![
                json!({"id":"deck","name":"Deck","mimeType":"application/vnd.google-apps.presentation","parents":["root-id"],"version":"1"}),
                json!({"id":"doc","name":"Doc","mimeType":"application/vnd.google-apps.document","parents":["root-id"],"version":"1"}),
                json!({"id":"src","name":"Source","mimeType":FOLDER,"parents":["root-id"],"version":"1"}),
                json!({"id":"sub","name":"Nested","mimeType":FOLDER,"parents":["src"],"version":"1"}),
                json!({"id":"child","name":"note.txt","mimeType":"text/plain","parents":["sub"],"version":"1","size":"6","headRevisionId":"r1","capabilities":{"canDownload":true}}),
            ],
            exports: 0,
            patches: 0,
            publish_changes: false,
        }
    }

    fn item(&mut self, id: &str) -> &mut Value {
        self.files.iter_mut().find(|f| f["id"] == id).unwrap()
    }

    fn v2_source(&mut self) -> Value {
        let f = self.item("src");
        json!({"id":"src","title":f["name"],"parents":[{"id":f["parents"][0]}],
            "version":f["version"],"mimeType":FOLDER,
            "etag":format!("\"strong-{}\"", f["version"].as_str().unwrap())})
    }

    fn respond(&mut self, request: &str) -> Option<String> {
        let mut words = request.split_ascii_whitespace();
        let method = words.next().unwrap();
        let url = reqwest::Url::parse(&format!("http://fixture{}", words.next().unwrap())).unwrap();
        let query = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        let param = |name: &str| query.get(name).map(|v| v.as_ref());
        let payload =
            || serde_json::from_str::<Value>(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        let mut status = 200;
        let mut headers = "";
        let data = match (method, url.path()) {
            ("GET", "/drive/v3/changes/startPageToken") => {
                json!({"startPageToken":"first"}).to_string()
            }
            ("GET", "/drive/v3/changes") => {
                let changes = if std::mem::take(&mut self.publish_changes) {
                    self.files
                        .iter()
                        .map(|f| json!({"fileId":f["id"],"file":f}))
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                json!({"changes":changes,"newStartPageToken":"next"}).to_string()
            }
            ("GET", "/drive/v3/files") => {
                let parent = param("q").unwrap().split('\'').nth(1);
                let files = self
                    .files
                    .iter()
                    .filter(|f| parent.is_none_or(|id| f["parents"][0] == id))
                    .collect::<Vec<_>>();
                json!({"files":files}).to_string()
            }
            ("GET", "/drive/v3/files/root-id") => {
                json!({"id":"root-id","name":"My Drive","mimeType":FOLDER,"version":"1"})
                    .to_string()
            }
            ("GET", "/drive/v3/files/generateIds") => {
                json!({"kind":"drive#generatedIds","space":"drive","ids":["dest"]}).to_string()
            }
            ("POST", "/drive/v3/files") => {
                let mut file = payload();
                assert_eq!(
                    file,
                    json!({"id":"dest","name":"Destination","parents":["root-id"],"mimeType":FOLDER})
                );
                file["version"] = json!("1");
                self.files.push(file.clone());
                file.to_string()
            }
            ("GET", "/drive/v3/files/deck/export") => {
                self.exports += 1;
                let kind = match param("mimeType").unwrap() {
                    "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                        "pptx"
                    }
                    "application/pdf" => "pdf",
                    "application/vnd.oasis.opendocument.presentation" => "odp",
                    _ => panic!("unexpected format"),
                };
                format!("{kind}-{}", self.item("deck")["version"].as_str().unwrap())
            }
            ("GET", "/drive/v3/files/child") if param("alt") == Some("media") => {
                status = 206;
                headers = "Content-Range: bytes 0-5/6\r\n";
                "nested".into()
            }
            ("GET", path) if path.starts_with("/drive/v3/files/") => {
                self.item(path.rsplit('/').next().unwrap()).to_string()
            }
            ("GET", "/drive/v2/files/src") => self.v2_source().to_string(),
            ("PATCH", "/drive/v2/files/src") => {
                self.patches += 1;
                let etag = self.v2_source()["etag"].as_str().unwrap().to_owned();
                assert!(
                    request
                        .lines()
                        .any(|line| line.eq_ignore_ascii_case(&format!("if-match: {etag}")))
                );
                match self.patches {
                    1 => {
                        assert_eq!(payload(), json!({"title":"Renamed"}));
                        assert!(
                            !query.contains_key("addParents")
                                && !query.contains_key("removeParents")
                        );
                        self.item("src")["name"] = json!("Renamed");
                        self.item("src")["version"] = json!("2");
                        self.v2_source().to_string()
                    }
                    2 => {
                        assert_eq!(payload(), json!({"title":"Moved"}));
                        assert_eq!(param("addParents"), Some("dest"));
                        assert_eq!(param("removeParents"), Some("root-id"));
                        self.item("src")["name"] = json!("Moved");
                        self.item("src")["parents"] = json!(["dest"]);
                        self.item("src")["version"] = json!("3");
                        // The server committed the move, but the client lost its reply.
                        return None;
                    }
                    3 => {
                        assert_eq!(payload(), json!({"title":"Stale"}));
                        // Another writer wins after our exact v2/v3 observation.
                        self.item("src")["version"] = json!("4");
                        status = 412;
                        String::new()
                    }
                    _ => panic!("replayed mutation"),
                }
            }
            _ => panic!("unexpected Drive operation"),
        };
        Some(format!(
            "HTTP/1.1 {status} Synthetic\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{data}",
            data.len()
        ))
    }
}

async fn serve(listener: TcpListener, remote: Arc<Mutex<Remote>>) {
    while let Ok((mut socket, _)) = listener.accept().await {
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
        if request.is_empty() {
            continue;
        }
        let reply = remote
            .lock()
            .unwrap()
            .respond(std::str::from_utf8(&request).unwrap());
        if let Some(reply) = reply {
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    }
}

struct Mount {
    root: PathBuf,
    engine: Arc<Engine>,
    session: Arc<WritableSession>,
    remote: Arc<Mutex<Remote>>,
}

impl Mount {
    async fn observe(&self) {
        self.remote.lock().unwrap().publish_changes = true;
        refresh(
            self.engine.provider.as_ref(),
            &self.engine.scope("root-id"),
            &self.engine.db,
            false,
            &self.engine.cancel,
            None,
        )
        .await
        .unwrap();
    }

    async fn wait_for(&self, count: usize, state: MutationState) {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let changes = self.session.mutations(0, 20).await.unwrap();
                if changes.len() == count && changes.last().unwrap().state == state {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("mutation did not reach expected state");
    }
}

async fn mounted<F: Future<Output = ()> + Send + 'static>(
    base: &Path,
    remote: Arc<Mutex<Remote>>,
    exercise: impl FnOnce(Mount) -> F + Send + 'static,
) {
    let root = base.join("mount");
    fs::create_dir_all(&root).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/drive/v3/", listener.local_addr().unwrap());
    let server = tokio::spawn(serve(listener, remote.clone()));
    let drive = Arc::new(
        GoogleDrive::synthetic_loopback(ACCOUNT.into(), "root-id".into(), &endpoint).unwrap(),
    );
    let engine = Engine::new(account(root.clone()), drive.clone(), base.join("state"))
        .await
        .unwrap();
    let journal = UploadJournal::open(&base.join("journal"), ACCOUNT, 1024 * 1024).unwrap();
    let session = Arc::new(
        WritableSession::mount(
            engine.clone(),
            Arc::new(Mutex::new(journal)),
            drive,
            Arc::new(NoCredentials),
        )
        .await
        .unwrap(),
    );
    let context = Mount {
        root,
        engine,
        session: session.clone(),
        remote,
    };
    let outcome = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !context
                .engine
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
        exercise(context).await;
    })
    .await;
    Arc::into_inner(session).unwrap().shutdown().await.unwrap();
    server.abort();
    if let Err(error) = server.await {
        assert!(error.is_cancelled(), "synthetic Drive server failed");
    }
    outcome.unwrap();
}

fn names(path: &Path) -> Vec<String> {
    let mut names = fs::read_dir(path)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse; synthetic Google HTTP only"]
async fn real_google_slides_are_lazy_read_only_and_refreshed_after_source_changes() {
    let temp = tempfile::tempdir().unwrap();
    let remote = Arc::new(Mutex::new(Remote::new()));
    mounted(temp.path(), remote.clone(), |m| async move {
        assert!(
            names(&m.root).iter().any(|name| name == SLIDES),
            "missing .gslides package"
        );
        let deck = m.root.join(SLIDES);
        assert_eq!(names(&deck), ["ODP", "Open in Google.url", "PDF", "PPTX"]);
        assert_eq!(
            fs::read_to_string(deck.join("Open in Google.url")).unwrap(),
            "[InternetShortcut]\nURL=https://drive.google.com/open?id=deck\n"
        );
        assert_eq!(m.remote.lock().unwrap().exports, 0);
        for (index, format) in ["pptx", "pdf", "odp"].into_iter().enumerate() {
            let folder = deck.join(format.to_uppercase());
            let file = format!("Presentation.{format}");
            assert_eq!(names(&folder), [file.as_str()]);
            assert_eq!(
                fs::read_to_string(folder.join(file)).unwrap(),
                format!("{format}-1")
            );
            assert_eq!(m.remote.lock().unwrap().exports, index + 1);
        }
        for source in [
            deck.clone(),
            m.root.join("Doc [doc].gdoc"),
            deck.join("PPTX"),
        ] {
            assert_eq!(
                fs::rename(source, m.root.join("Forbidden"))
                    .unwrap_err()
                    .raw_os_error(),
                Some(libc::EOPNOTSUPP)
            );
        }
        for error in [
            fs::create_dir(deck.join("Forbidden")).unwrap_err(),
            fs::File::create(deck.join("PDF/new")).unwrap_err(),
            fs::remove_file(deck.join("PDF/Presentation.pdf")).unwrap_err(),
            fs::remove_dir(&deck).unwrap_err(),
        ] {
            assert_eq!(error.raw_os_error(), Some(libc::EOPNOTSUPP));
        }
        assert!(m.session.uploads(0, 10).await.unwrap().is_empty());
        assert!(m.session.mutations(0, 10).await.unwrap().is_empty());
        m.remote.lock().unwrap().item("deck")["version"] = json!("2");
        m.observe().await;
        assert_eq!(
            fs::read(deck.join("PPTX/Presentation.pptx")).unwrap(),
            b"pptx-2"
        );
    })
    .await;
    // No delta on restart. The first open must recheck the persisted snapshot.
    remote.lock().unwrap().item("deck")["version"] = json!("3");
    mounted(temp.path(), remote, |m| async move {
        assert_eq!(
            fs::read(m.root.join(SLIDES).join("PPTX/Presentation.pptx")).unwrap(),
            b"pptx-3"
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse; synthetic Google HTTP only"]
async fn real_google_folder_relocation_keeps_children_and_reconciles_a_lost_move() {
    let temp = tempfile::tempdir().unwrap();
    mounted(
        temp.path(),
        Arc::new(Mutex::new(Remote::new())),
        |m| async move {
            let source = m.root.join("Source [src]");
            let nested = "Nested [sub]/note [child].txt";
            assert_eq!(fs::read(source.join(nested)).unwrap(), b"nested");
            let renamed = m.root.join("Renamed");
            fs::rename(&source, &renamed).expect("same-parent folder rename");
            m.wait_for(1, MutationState::Applied).await;
            m.observe().await;
            assert!(!source.exists());
            assert_eq!(fs::read(renamed.join(nested)).unwrap(), b"nested");
            let dest = m.root.join("Destination");
            fs::create_dir(&dest).unwrap();
            m.wait_for(2, MutationState::Applied).await;
            m.observe().await;
            assert!(dest.is_dir());
            let moved = dest.join("Moved");
            fs::rename(&renamed, &moved).expect("cross-parent folder move");
            m.wait_for(3, MutationState::Applied).await;
            m.observe().await;
            assert!(!renamed.exists());
            assert_eq!(names(&dest), ["Moved"]);
            assert_eq!(fs::read(moved.join(nested)).unwrap(), b"nested");
            assert_eq!(
                fs::rename(&moved, moved.join("Nested [sub]/Cycle"))
                    .unwrap_err()
                    .raw_os_error(),
                Some(libc::EINVAL)
            );
            fs::rename(&moved, dest.join("Stale")).unwrap();
            m.wait_for(4, MutationState::Conflict).await;
            let mut remote = m.remote.lock().unwrap();
            assert_eq!(remote.patches, 3);
            assert_eq!(remote.item("src")["name"], "Moved");
            assert_eq!(remote.item("src")["parents"], json!(["dest"]));
        },
    )
    .await;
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

#[tokio::test]
async fn pure_cross_parent_move_of_projected_folder_preserves_raw_remote_title_and_reconciles() {
    use cirrove_core::{
        CancellationToken, Node, NodeKind, Scope,
        mutation::{MutationIntent, MutationProvider, MutationReconciliation, MutationRequest},
    };
    let remote = Arc::new(Mutex::new(Remote {
        files: vec![
            json!({"id":"src","name":"Reports / Q4","mimeType":FOLDER,"parents":["root-id"],"version":"1"}),
            json!({"id":"dest","name":"Archive","mimeType":FOLDER,"parents":["root-id"],"version":"1"}),
        ],
        exports: 0,
        patches: 0,
        publish_changes: false,
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/drive/v3/", listener.local_addr().unwrap());
    let server = {
        let remote = remote.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let raw = read_http_request(&mut socket).await;
                if raw.is_empty() {
                    continue;
                }
                let req = std::str::from_utf8(&raw).unwrap();
                let mut words = req.split_ascii_whitespace();
                let method = words.next().unwrap();
                let url = reqwest::Url::parse(&format!("http://fixture{}", words.next().unwrap()))
                    .unwrap();
                let reply = {
                    let mut r = remote.lock().unwrap();
                    match (method, url.path()) {
                        ("GET", "/drive/v2/files/src") => Some(r.v2_source().to_string()),
                        ("GET", "/drive/v3/files/src") => Some(r.item("src").to_string()),
                        ("GET", "/drive/v3/files/dest") => Some(r.item("dest").to_string()),
                        ("GET", "/drive/v3/files") => Some(json!({"files":[]}).to_string()),
                        ("PATCH", "/drive/v2/files/src") => {
                            r.patches += 1;
                            let body: Value =
                                serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1)
                                    .unwrap();
                            assert_eq!(
                                body,
                                json!({"title": "Reports / Q4"}),
                                "pure move overwrote remote title with projected ID suffix"
                            );
                            r.item("src")["parents"] = json!(["dest"]);
                            r.item("src")["version"] = json!("2");
                            if r.patches == 1 {
                                None
                            } else {
                                Some(r.v2_source().to_string())
                            }
                        }
                        other => panic!("unexpected request {other:?}"),
                    }
                };
                if let Some(data) = reply {
                    let msg = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                        data.len()
                    );
                    let _ = socket.write_all(msg.as_bytes()).await;
                }
            }
        })
    };
    let drive =
        GoogleDrive::synthetic_loopback(ACCOUNT.into(), "root-id".into(), &endpoint).unwrap();
    let scope = Scope {
        account: ACCOUNT.into(),
        provider: "googledrive".into(),
        collection: "root-id".into(),
    };
    let before = Node {
        id: "src".into(),
        parent_id: Some("root-id".into()),
        name: "Reports %2F Q4 [src]".into(),
        size: 0,
        kind: NodeKind::Folder,
        modified_unix: 0,
        etag: Some("google-version:1".into()),
        content_version: None,
        target: None,
        package: false,
    };
    let request = MutationRequest {
        scope,
        intent: MutationIntent::Relocate {
            before,
            parent: "dest".into(),
            name: "Reports %2F Q4 [src]".into(),
        },
    };
    let cancel = CancellationToken::new();
    // Patch 1 commits on the server and drops the reply, then reconciliation inspects it.
    assert!(drive.mutate(&request, &cancel).await.is_err());
    let reconciled = drive.reconcile_mutation(&request, &cancel).await.unwrap();
    assert!(
        matches!(
            reconciled,
            MutationReconciliation::Applied(cirrove_core::mutation::MutationReceipt::Upsert(ref node))
                if node.name == "Reports %2F Q4 [src]" && node.parent_id.as_deref() == Some("dest")
        ),
        "lost-response pure move did not reconcile to Applied"
    );
    assert_eq!(remote.lock().unwrap().item("src")["name"], "Reports / Q4");
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse; synthetic Google HTTP only"]
async fn real_cli_open_in_browser_print_only_avoids_materializing_cold_google_exports() {
    use cirrove_service::{filesystem::CloudFs, manager::AccountStatus};
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::UnixListener,
    };
    for writable in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("mount");
        fs::create_dir_all(&root).unwrap();
        let remote = Arc::new(Mutex::new(Remote::new()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/drive/v3/", listener.local_addr().unwrap());
        let server = tokio::spawn(serve(listener, remote.clone()));
        let drive = Arc::new(
            GoogleDrive::synthetic_loopback(ACCOUNT.into(), "root-id".into(), &endpoint).unwrap(),
        );
        let state_dir = temp.path().join("state");
        let engine = Engine::new(account(root.clone()), drive.clone(), state_dir)
            .await
            .unwrap();
        refresh(
            engine.provider.as_ref(),
            &engine.scope("root-id"),
            &engine.db,
            false,
            &engine.cancel,
            None,
        )
        .await
        .unwrap();

        let (ro_mount, rw_session) = if writable {
            let journal =
                UploadJournal::open(&temp.path().join("journal"), ACCOUNT, 1024 * 1024).unwrap();
            let session = WritableSession::mount(
                engine.clone(),
                Arc::new(Mutex::new(journal)),
                drive,
                Arc::new(NoCredentials),
            )
            .await
            .unwrap();
            (None, Some(session))
        } else {
            let handle = CloudFs::new(engine.clone()).unwrap().mount(&root).unwrap();
            (Some(handle), None)
        };

        let socket = temp.path().join("control.sock");
        let unix = UnixListener::bind(&socket).unwrap();
        let status_account = json!(AccountStatus {
            account_id: ACCOUNT.into(),
            label: "google-fixture".into(),
            provider: "googledrive".into(),
            drive_id: "root-id".into(),
            root_id: "root-id".into(),
            mount_path: root.clone(),
            mounted: true,
            ..Default::default()
        });
        let daemon = tokio::spawn(async move {
            while let Ok((mut stream, _)) = unix.accept().await {
                let mut line = String::new();
                if BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap_or(0)
                    == 0
                {
                    continue;
                }
                let (verb, body) = line.trim().split_once(' ').unwrap_or((line.trim(), "{}"));
                let reply = match verb {
                    "status" => json!({
                        "version": "test",
                        "milestone": "",
                        "indexed_feeds": 1,
                        "indexed_items": 5,
                        "active_mounts": 1,
                        "accounts": [status_account]
                    }),
                    "capabilities" => json!({"capabilities": {"item-web-url": 1}}),
                    "item-web-url" => {
                        let req: Value = serde_json::from_str(body).unwrap();
                        if req["path"].as_str().unwrap().ends_with("Presentation.pptx") {
                            json!({"code": "not_found", "refusal": "the item was not found in the cloud"})
                        } else {
                            json!({"url": "https://drive.google.com/open?id=deck"})
                        }
                    }
                    other => panic!("unexpected control verb {other}"),
                };
                let _ = stream.write_all(reply.to_string().as_bytes()).await;
            }
        });

        let cold_export = root.join(SLIDES).join("PPTX/Presentation.pptx");
        let cold_out = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["open-in-browser", "--print-only", "--socket"])
            .arg(&socket)
            .arg(&cold_export)
            .output()
            .await
            .unwrap();
        assert!(!cold_out.status.success(), "cold export path should refuse");
        assert_eq!(
            remote.lock().unwrap().exports,
            0,
            "CLI canonicalize materialized cold Google export through FUSE (writable={writable})"
        );

        let format_dir = root.join(SLIDES).join("PPTX");
        let format_out = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["open-in-browser", "--print-only", "--socket"])
            .arg(&socket)
            .arg(&format_dir)
            .output()
            .await
            .unwrap();
        assert!(
            format_out.status.success(),
            "format folder failed (writable={writable}): {}",
            String::from_utf8_lossy(&format_out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&format_out.stdout).trim(),
            "https://drive.google.com/open?id=deck"
        );
        assert_eq!(
            remote.lock().unwrap().exports,
            0,
            "CLI format-folder open materialized Google export (writable={writable})"
        );

        daemon.abort();
        if let Some(session) = rw_session {
            session.shutdown().await.unwrap();
        }
        if let Some(handle) = ro_mount {
            tokio::task::spawn_blocking(move || handle.umount_and_join())
                .await
                .unwrap()
                .unwrap();
        }
        server.abort();
    }
}
