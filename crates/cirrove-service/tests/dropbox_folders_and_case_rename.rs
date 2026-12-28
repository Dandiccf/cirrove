//! Writable Dropbox home against a loopback Files API. No installed account or vault.
#![allow(clippy::unwrap_used)]
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::{CancellationToken, Scope};
use cirrove_dropbox::{DropboxProvider, ROOT_ID};
use cirrove_onedrive::DriveInfo;
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    journal::{MutationState, UploadJournal, UploadState},
    mutations::MutationWorker,
    writable::WritableSession,
};
use secrecy::SecretString;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000005";
const DATA: &[u8] = b"nested report";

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

#[derive(Default)]
struct Home {
    // Dropbox names have case, but sibling lookups ignore it. The root prefix is "".
    items: HashMap<String, (String, String)>,
    bytes: Vec<u8>,
    moves: Vec<(String, String)>,
}
impl Home {
    fn path(&self, id: &str) -> String {
        if id.is_empty() {
            return String::new();
        }
        let (parent, name) = &self.items[id];
        format!("{}/{}", self.path(parent), name.to_lowercase())
    }
    fn metadata(&self, id: &str) -> Value {
        let name = &self.items[id].1;
        if id == "id:file" {
            json!({".tag":"file","id":id,"name":name,"path_lower":self.path(id),"rev":"0102030405060708",
                "size":self.bytes.len(),"content_hash":hex::encode(Sha256::digest(Sha256::digest(&self.bytes)))})
        } else {
            json!({".tag":"folder","id":id,"name":name,"path_lower":self.path(id)})
        }
    }
    fn lookup(&self, path: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|(id, (parent, name))| {
                path == **id
                    || path.eq_ignore_ascii_case(&format!("{parent}/{name}"))
                    || path.eq_ignore_ascii_case(&self.path(id))
            })
            .map(|(id, _)| id.as_str())
    }
    fn rpc(&mut self, endpoint: &str, args: Value, body: &[u8]) -> Option<Value> {
        let path = args["path"].as_str().unwrap_or_default();
        Some(match endpoint {
            "list_folder/get_latest_cursor" => json!({"cursor":"start"}),
            "list_folder/longpoll" => json!({"changes":false,"backoff":60}),
            "list_folder" => {
                let entries: Vec<_> = self
                    .items
                    .iter()
                    .filter(|(_, (parent, _))| parent == path)
                    .map(|(id, _)| self.metadata(id))
                    .collect();
                json!({"entries":entries,"cursor":"end","has_more":false})
            }
            "get_metadata" => self.metadata(self.lookup(path)?),
            "create_folder_v2" => {
                let name = path.strip_prefix('/').unwrap();
                assert!(!name.contains('/') && self.lookup(path).is_none());
                assert_eq!(args["autorename"], false);
                let id = format!("id:{}", self.items.len() + 1);
                self.items.insert(id.clone(), (String::new(), name.into()));
                json!({"metadata":self.metadata(&id)})
            }
            "move_v2" => {
                let id = args["from_path"].as_str().unwrap();
                let dest = args["to_path"].as_str().unwrap();
                let (parent, name) = dest.split_once('/').unwrap();
                assert_eq!(args["autorename"], false);
                assert_eq!(args["allow_ownership_transfer"], false);
                assert!(self.lookup(dest).is_none());
                assert!(parent.is_empty() || self.items.contains_key(parent));
                *self.items.get_mut(id).unwrap() = (parent.into(), name.into());
                self.moves.push((id.into(), dest.into()));
                json!({"metadata":self.metadata(id)})
            }
            "upload_session/start" => json!({"session_id":"fixture"}),
            "upload_session/append_v2" => {
                self.bytes.extend_from_slice(body);
                Value::Null
            }
            "upload_session/finish" => {
                assert_eq!(args["commit"]["path"], "id:3/report.txt");
                assert_eq!(self.bytes, DATA);
                self.items
                    .insert("id:file".into(), ("id:3".into(), "report.txt".into()));
                self.metadata("id:file")
            }
            _ => panic!("unexpected fixture endpoint {endpoint}"),
        })
    }
}

async fn serve(stream: TcpStream, home: &Mutex<Home>) {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    let endpoint = line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .strip_prefix("/2/files/")
        .unwrap()
        .to_owned();
    let mut length = 0;
    let mut args = None;
    loop {
        line.clear();
        assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        if key.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap();
        }
        if key.eq_ignore_ascii_case("dropbox-api-arg") {
            args = Some(serde_json::from_str(value).unwrap());
        }
    }
    assert!(length < 65536);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
    let args = args.unwrap_or_else(|| serde_json::from_slice(&body).unwrap());
    let reply = home.lock().unwrap().rpc(&endpoint, args, &body);
    let status = if reply.is_some() { 200 } else { 404 };
    let json = reply.unwrap_or_default().to_string();
    let response = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
}

async fn fixture() -> (Arc<DropboxProvider>, Arc<Mutex<Home>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider =
        DropboxProvider::loopback_fixture(ACCOUNT.into(), listener.local_addr().unwrap().port())
            .unwrap();
    let home = Arc::new(Mutex::new(Home::default()));
    let server = home.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            serve(stream, &server).await;
        }
    });
    (Arc::new(provider), home)
}

#[tokio::test]
async fn queued_nested_folders_resolve_to_confirmed_parent_ids() {
    let temp = tempfile::tempdir().unwrap();
    let (provider, home) = fixture().await;
    let scope = Scope {
        account: ACCOUNT.into(),
        provider: "dropbox".into(),
        collection: "31".into(),
    };
    let mut journal =
        UploadJournal::open(&temp.path().join("journal"), ACCOUNT, 1024 * 1024).unwrap();
    let mut parent = ROOT_ID.to_owned();
    for name in ["a", "b", "c"] {
        parent = journal
            .create_namespace_directory(scope.clone(), parent, name.into())
            .unwrap()
            .node
            .id;
    }
    let worker = MutationWorker::new(
        Arc::new(Mutex::new(journal)),
        provider,
        CancellationToken::new(),
    );
    for name in ["a", "b", "c"] {
        let record = worker.run_once().await.unwrap().unwrap();
        assert_eq!(record.state, MutationState::Applied, "mkdir {name}");
    }
    let home = home.lock().unwrap();
    assert_eq!(home.path("id:3"), "/a/b/c");
    assert_eq!(
        home.moves,
        [
            ("id:2".into(), "id:1/b".into()),
            ("id:3".into(), "id:2/c".into())
        ]
    );
}

async fn applied(session: &WritableSession, count: usize) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let rows = session.mutations(0, 20).await.unwrap();
            let uploads = session.uploads(0, 20).await.unwrap();
            assert!(
                !rows.iter().any(|r| matches!(
                    r.state,
                    MutationState::Conflict | MutationState::Failed | MutationState::NeedsReview
                )),
                "mutation failed at {count}"
            );
            assert!(
                !uploads
                    .iter()
                    .any(|r| matches!(r.state, UploadState::Conflict | UploadState::Failed))
            );
            if rows.len() == count
                && rows.iter().all(|r| r.state == MutationState::Applied)
                && uploads.len() == 1
                && uploads[0].state == UploadState::Uploaded
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_nested_upload_case_rename_and_folder_relocation() {
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().join("mount");
    fs::create_dir(&mount).unwrap();
    let (provider, home) = fixture().await;
    let account = Account {
        id: ACCOUNT.into(),
        label: "Dropbox fixture".into(),
        registration: AppRegistration::Dropbox {
            client_id: "fixture".into(),
        },
        identity: Identity {
            tenant_id: "31".into(),
            subject: "dbid:fixture".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "dbid:fixture".into(),
            display_name: "Fixture".into(),
        },
        credential_id: "00000000-0000-4000-8000-000000000004".into(),
        access: AccessMode::ReadWrite,
        drive: DriveInfo {
            id: "31".into(),
            name: "Home".into(),
            drive_type: "dropbox_home".into(),
            web_url: "https://example.invalid".into(),
        },
        root_id: ROOT_ID.into(),
        mount_path: mount.clone(),
        enabled: false,
        poll_seconds: 3600,
        cache_bytes: 8 * 1024 * 1024,
    };
    let journal = UploadJournal::open(&temp.path().join("journal"), ACCOUNT, 1024 * 1024).unwrap();
    let engine = Engine::new(account, provider.clone(), temp.path().join("state"))
        .await
        .unwrap();
    let session = WritableSession::mount(
        engine,
        Arc::new(Mutex::new(journal)),
        provider,
        Arc::new(Vault::default()),
    )
    .await
    .unwrap();
    let nested = mount.join("a/b/c");
    fs::create_dir_all(&nested).expect("nested mkdir");
    fs::write(nested.join("report.txt"), DATA).unwrap();
    applied(&session, 3).await;
    fs::rename(nested.join("report.txt"), nested.join("Report.txt")).expect("file case rename");
    applied(&session, 4).await;
    fs::rename(&nested, mount.join("a/b/C")).expect("folder case rename");
    applied(&session, 5).await;
    fs::rename(mount.join("a/b/C"), mount.join("a/C")).expect("cross-parent folder move");
    applied(&session, 6).await;
    assert!(mount.join("a/C/Report.txt").is_file());
    session.shutdown().await.unwrap();
    let home = home.lock().unwrap();
    assert_eq!(home.items["id:file"], ("id:3".into(), "Report.txt".into()));
    assert_eq!(home.items["id:3"], ("id:1".into(), "C".into()));
    assert_eq!(home.bytes, DATA);
    assert_eq!(home.moves.len(), 7);
    assert!(home.moves[2].1.starts_with("id:3/.cirrove-case-"));
    assert!(home.moves[4].1.starts_with("id:2/.cirrove-case-"));
}
