//! Real writable mounts against synthetic Graph, without a daemon or keyring.
#![allow(clippy::unwrap_used)]
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_onedrive::{DriveInfo, OneDrive};
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    journal::{MutationState, UploadJournal, UploadState},
    writable::WritableSession,
};
use cirrove_store::Store;
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const TENANT: &str = "00000000-0000-4000-8000-000000000003";
const ROOT: &str = "drive-root-id";
const OLD: &[u8] = b"indexed contents";
const NEW: &[u8] = b"fresh upload";
const WAIT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Vault(Mutex<HashMap<String, SecretString>>);
#[async_trait]
impl CredentialVault for Vault {
    async fn load(&self, key: &str) -> anyhow::Result<Option<SecretString>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn save(&self, key: &str, value: SecretString) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(key.into(), value);
        Ok(())
    }
    async fn remove(&self, key: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Personal,
    Stale,
    Lost,
    Restricted,
}

struct Graph {
    origin: String,
    scenario: Scenario,
    items: HashMap<&'static str, Value>,
    patches: usize,
    reads_after_patch: usize,
    uploads: usize,
}
impl Graph {
    fn new(origin: String, scenario: Scenario) -> Self {
        let mut graph = Self {
            origin,
            scenario,
            items: HashMap::new(),
            patches: 0,
            reads_after_patch: 0,
            uploads: 0,
        };
        for (id, name, facet) in [
            (ROOT, "Root", "folder"),
            ("src", "Reports", "folder"),
            ("dest", "Archive", "folder"),
            ("other", "Other", "folder"),
            ("book", "Notebook", "package"),
            ("link", "Shortcut", "remoteItem"),
        ] {
            let mut item = json!({"id":id,"name":name,"eTag":"\"v0\"","folder":{}});
            if id == ROOT {
                item["root"] = json!({});
            } else {
                item["parentReference"] = graph.parent(ROOT);
            }
            if facet == "package" {
                item["package"] = json!({"type":"oneNote"});
            } else if facet == "remoteItem" {
                item["remoteItem"] =
                    json!({"id":"dest","folder":{},"parentReference":graph.parent(ROOT)});
            }
            graph.items.insert(id, item);
        }
        graph.add_file("old", "old.txt", OLD);
        graph
    }

    fn parent(&self, id: &str) -> Value {
        json!({"id":id,"driveId":"drive","driveType":self.scenario.drive_type()})
    }

    fn add_file(&mut self, id: &'static str, name: &str, data: &[u8]) {
        self.items.insert(
            id,
            json!({"id":id,"name":name,"file":{},"size":data.len(),
            "eTag":format!("\"{id}\""),"cTag":id,"parentReference":self.parent("src"),
            "@microsoft.graph.downloadUrl":format!("{}/bytes/{id}", self.origin)}),
        );
    }

    fn handle(&mut self, method: &str, target: &str, etag: &str, body: &[u8]) -> (u16, Value) {
        let path = target.split('?').next().unwrap();
        if path == "/session" && method == "PUT" {
            assert_eq!(body, NEW);
            self.uploads += 1;
            self.add_file("new", "new.txt", body);
            return (201, self.items["new"].clone());
        }
        let Some(route) = path.strip_prefix("/v1.0/drives/drive/") else {
            return (404, Value::Null);
        };
        if route == "root/delta" {
            return (
                200,
                json!({"value":self.items.values().collect::<Vec<_>>(),
                "@odata.deltaLink":format!("{}/v1.0/drives/drive/root/delta?next", self.origin)}),
            );
        }
        let Some(id) = route.strip_prefix("items/") else {
            return (404, Value::Null);
        };
        if let Some(parent) = id.strip_suffix("/children") {
            let children: Vec<_> = self
                .items
                .values()
                .filter(|v| v["parentReference"]["id"] == parent)
                .collect();
            return (200, json!({"value":children}));
        }
        if method == "POST" && id == "src:/new.txt:/createUploadSession" {
            return (
                200,
                json!({"uploadUrl":format!("{}/session", self.origin),
                "expirationDateTime":"2099-01-01T00:00:00Z","nextExpectedRanges":["0-"]}),
            );
        }
        let Some(mut item) = self.items.get(id).cloned() else {
            return (404, Value::Null);
        };
        if method == "GET" {
            if id == "src" && self.patches > 0 {
                self.reads_after_patch += 1;
            }
            if target.contains("PermMask") {
                assert!(self.scenario != Scenario::Personal);
                let mask = item["mask"].as_str().unwrap_or("0x0f");
                let rights =
                    json!({"id":"17","fields":{"FileLeafRef":item["name"],"PermMask":mask}});
                item["sharepointIds"] = json!({"tenantId":TENANT,"listItemId":"17"});
                item["listItem"] = rights;
            }
            return (200, item);
        }
        assert_eq!(method, "PATCH");
        assert_eq!(id, "src");
        self.patches += 1;
        let change: Value = serde_json::from_slice(body).unwrap();
        assert_eq!(change["@microsoft.graph.conflictBehavior"], "fail");
        assert_eq!(etag, item["eTag"].as_str().unwrap());
        if self.scenario == Scenario::Stale {
            // Another writer wins after the GET but before If-Match is evaluated.
            self.items.get_mut("src").unwrap()["eTag"] = json!("\"raced\"");
            return (412, Value::Null);
        }
        let parent = change["parentReference"]["id"].as_str().unwrap();
        assert!(self.items[parent]["folder"].is_object());
        item["name"] = change["name"].clone();
        item["parentReference"] = self.parent(parent);
        item["eTag"] = json!(format!("\"v{}\"", self.patches));
        self.items.insert("src", item.clone());
        (200, item)
    }
}

async fn serve(stream: TcpStream, remote: &Mutex<Graph>) {
    let mut stream = BufReader::new(stream);
    let mut request = String::new();
    if stream.read_line(&mut request).await.unwrap() == 0 {
        return;
    }
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap();
    let target = parts.next().unwrap();
    let mut length = 0;
    let mut etag = String::new();
    loop {
        let mut line = String::new();
        assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        if key.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap();
        }
        if key.eq_ignore_ascii_case("if-match") {
            etag = value.trim().into();
        }
    }
    assert!(length < 65536);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
    let response = if let Some(id) = target.strip_prefix("/bytes/") {
        let bytes = match id {
            "old" => OLD,
            "new" => NEW,
            _ => panic!("unexpected download"),
        };
        let size = bytes.len();
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{size}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{}",
            size - 1,
            std::str::from_utf8(bytes).unwrap()
        )
    } else {
        let mut graph = remote.lock().unwrap();
        let (status, data) = graph.handle(method, target, &etag, &body);
        if method == "PATCH" && graph.scenario == Scenario::Lost {
            // The change committed. Close without delivering the 200 response.
            return;
        }
        let data = data.to_string();
        format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            data.len()
        )
    };
    let _ = stream.write_all(response.as_bytes()).await;
}

impl Scenario {
    fn drive_type(self) -> &'static str {
        if self == Self::Personal {
            "personal"
        } else {
            "documentLibrary"
        }
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    remote: Arc<Mutex<Graph>>,
    provider: Arc<OneDrive>,
    account: Account,
    server: tokio::task::JoinHandle<()>,
}
impl Fixture {
    async fn new(scenario: Scenario) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let tenant = if scenario == Scenario::Personal {
            ""
        } else {
            TENANT
        };
        let provider = Arc::new(
            OneDrive::synthetic_loopback(ACCOUNT.into(), &format!("{origin}/v1.0/"))
                .unwrap()
                .with_mounted_drive("drive")
                .with_checkout_identity("user", tenant),
        );
        let remote = Arc::new(Mutex::new(Graph::new(origin, scenario)));
        let graph = remote.clone();
        let server = tokio::spawn(async move {
            loop {
                serve(listener.accept().await.unwrap().0, &graph).await;
            }
        });
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mount");
        fs::create_dir(&root).unwrap();
        let account = Account {
            id: ACCOUNT.into(),
            label: "Graph fixture".into(),
            registration: AppRegistration::Microsoft {
                client_id: "00000000-0000-4000-8000-000000000002".into(),
                authority: if tenant.is_empty() {
                    "consumers"
                } else {
                    "common"
                }
                .into(),
            },
            identity: Identity {
                tenant_id: tenant.into(),
                subject: "fixture".into(),
                username: "fixture@example.invalid".into(),
                graph_user_id: "user".into(),
                display_name: "Fixture".into(),
            },
            credential_id: "00000000-0000-4000-8000-000000000004".into(),
            access: AccessMode::ReadWrite,
            drive: DriveInfo {
                id: "drive".into(),
                name: "Fixture".into(),
                drive_type: scenario.drive_type().into(),
                web_url: String::new(),
            },
            root_id: ROOT.into(),
            mount_path: root.clone(),
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 16 * 1024 * 1024,
        };
        Self {
            temp,
            root,
            remote,
            provider,
            account,
            server,
        }
    }

    async fn mount(&self) -> WritableSession {
        let engine = Engine::new(
            self.account.clone(),
            self.provider.clone(),
            self.temp.path().join("state"),
        )
        .await
        .unwrap();
        let journal =
            UploadJournal::open(&self.temp.path().join("journal"), ACCOUNT, 1024 * 1024).unwrap();
        let session = WritableSession::mount(
            engine.clone(),
            Arc::new(Mutex::new(journal)),
            self.provider.clone(),
            Arc::new(Vault::default()),
        )
        .await
        .unwrap();
        // last_success survives restart even while the new delta is indexing.
        // Wait for this engine to publish the current drive before inspecting it.
        timeout(WAIT, async {
            while !engine
                .health()
                .await
                .iter()
                .any(|feed| feed.collection == "drive" && feed.state == "ready")
            {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("Graph delta did not settle");
        session
    }

    async fn finish(self, patches: usize) {
        self.server.abort();
        assert!(
            self.server.await.unwrap_err().is_cancelled(),
            "Graph fixture failed"
        );
        assert_eq!(self.remote.lock().unwrap().patches, patches);
    }
}

async fn settled(session: &WritableSession, count: usize, expected: MutationState) {
    timeout(WAIT, async {
        loop {
            let rows = session.mutations(0, 10).await.unwrap();
            if rows.len() == count
                && rows.iter().all(|r| {
                    matches!(
                        r.state,
                        MutationState::Applied
                            | MutationState::Failed
                            | MutationState::Conflict
                            | MutationState::NeedsReview
                    )
                })
            {
                for row in rows {
                    assert_eq!(row.state, expected);
                    if expected == MutationState::Applied {
                        assert!(row.request.accepts(&row.receipt.unwrap()));
                    }
                }
                return;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("folder journal did not settle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_personal_folder_and_children_survive_moves_and_restart() {
    let fixture = Fixture::new(Scenario::Personal).await;
    let root = &fixture.root;
    let session = fixture.mount().await;
    assert_eq!(fs::read(root.join("Reports/old.txt")).unwrap(), OLD);
    fs::write(root.join("Reports/new.txt"), NEW).unwrap();
    timeout(WAIT, async {
        loop {
            let uploads = session.uploads(0, 10).await.unwrap();
            if uploads.len() == 1 && uploads[0].state == UploadState::Uploaded {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("child upload did not finish");
    for (i, (from, to, parent, name)) in [
        ("Reports", "Work", ROOT, "Work"),
        ("Work", "Archive/Work", "dest", "Work"),
        ("Archive/Work", "Other/Done", "other", "Done"),
        ("Other/Done", "Done", ROOT, "Done"),
    ]
    .into_iter()
    .enumerate()
    {
        fs::rename(root.join(from), root.join(to)).expect("ordinary folder relocation");
        settled(&session, i + 1, MutationState::Applied).await;
        assert!(!root.join(from).exists());
        assert_eq!(fs::read(root.join(to).join("old.txt")).unwrap(), OLD);
        assert_eq!(fs::read(root.join(to).join("new.txt")).unwrap(), NEW);
        let remote = fixture.remote.lock().unwrap();
        assert_eq!(remote.items["src"]["name"], name);
        assert_eq!(remote.items["src"]["parentReference"]["id"], parent);
        assert_eq!(remote.uploads, 1);
        for id in ["old", "new"] {
            assert_eq!(remote.items[id]["parentReference"]["id"], "src");
        }
    }
    session.shutdown().await.unwrap();
    let session = fixture.mount().await;
    settled(&session, 4, MutationState::Applied).await;
    {
        let store = Store::open(
            fixture
                .temp
                .path()
                .join("state/accounts")
                .join(ACCOUNT)
                .join("metadata.db"),
        )
        .unwrap();
        let scope = cirrove_core::Scope {
            account: ACCOUNT.into(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        };
        for (id, parent, name) in [
            ("src", ROOT, "Done"),
            ("old", "src", "old.txt"),
            ("new", "src", "new.txt"),
        ] {
            let node = store.node(&scope, id).unwrap().unwrap();
            assert_eq!(node.parent_id.as_deref(), Some(parent));
            assert_eq!(node.name, name);
        }
    }
    assert_eq!(fs::read(root.join("Done/old.txt")).unwrap(), OLD);
    assert_eq!(fs::read(root.join("Done/new.txt")).unwrap(), NEW);
    assert!(!root.join("Reports").exists());
    session.shutdown().await.unwrap();
    fixture.finish(4).await;
}

async fn interrupted_move(scenario: Scenario, expected: MutationState) {
    let fixture = Fixture::new(scenario).await;
    let session = fixture.mount().await;
    fs::rename(
        fixture.root.join("Reports"),
        fixture.root.join("Archive/Done"),
    )
    .expect("queue a conditional move");
    settled(&session, 1, expected).await;
    {
        let graph = fixture.remote.lock().unwrap();
        let item = &graph.items["src"];
        if scenario == Scenario::Lost {
            assert!(graph.reads_after_patch > 0);
            assert_eq!(item["name"], "Done");
            assert_eq!(item["parentReference"]["id"], "dest");
        } else {
            assert_eq!(item["name"], "Reports");
            assert_eq!(item["parentReference"]["id"], ROOT);
        }
    }
    session.shutdown().await.unwrap();
    let session = fixture.mount().await;
    settled(&session, 1, expected).await;
    if scenario == Scenario::Lost {
        assert_eq!(
            fs::read(fixture.root.join("Archive/Done/old.txt")).unwrap(),
            OLD
        );
    }
    session.shutdown().await.unwrap();
    fixture.finish(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_stale_folder_etag_conflicts_without_replay() {
    interrupted_move(Scenario::Stale, MutationState::Conflict).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_lost_patch_reconciles_by_folder_id_without_replay() {
    interrupted_move(Scenario::Lost, MutationState::Applied).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_sharepoint_rights_and_special_folders_refuse_before_queueing() {
    let fixture = Fixture::new(Scenario::Restricted).await;
    let session = fixture.mount().await;
    let root = &fixture.root;
    for (id, mask) in [("src", "0x0b"), ("src", "0x07"), ("dest", "0x0d")] {
        fixture.remote.lock().unwrap().items.get_mut(id).unwrap()["mask"] = json!(mask);
        let error = fs::rename(root.join("Reports"), root.join("Archive/Done")).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EACCES));
        fixture.remote.lock().unwrap().items.get_mut(id).unwrap()["mask"] = json!("0x0f");
    }
    for source in ["Notebook", "Shortcut"] {
        let error = fs::rename(root.join(source), root.join("Changed")).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EOPNOTSUPP));
    }
    assert!(session.mutations(0, 10).await.unwrap().is_empty());
    assert!(session.uploads(0, 10).await.unwrap().is_empty());
    session.shutdown().await.unwrap();
    fixture.finish(0).await;
}
