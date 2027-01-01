//! An in-memory CloudDocs service behind loopback TLS. It keeps the observable
//! rules the folder adapters rely on: stable IDs, conditional rename and move,
//! unique names, and a folder ETag that advances when a direct child changes.
//! The last rule was observed live on 2026-10-02 after a child import.
use base64::Engine as _;
use cirrove_icloud::ROOT_ID;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    },
};

const ORIGIN: &str = "https://fixture.icloud-content.com";
const TRASH_ROOT: &str = "FOLDER::com.apple.CloudDocs::TRASH_ROOT";
const CERT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../cirrove-icloud/src/package_create/fixtures/server-cert.b64"
));
const KEY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../cirrove-icloud/src/package_create/fixtures/server-key.b64"
));

#[derive(Clone)]
pub struct Item {
    pub parent: String,
    pub name: String,
    pub kind: &'static str,
    pub package: bool,
    pub body: Vec<u8>,
    revision: u64,
}
#[derive(Default)]
pub struct State {
    pub items: BTreeMap<String, Item>,
    uploads: BTreeMap<String, Vec<u8>>,
    /// Accepted namespace requests, in dispatch order.
    pub renames: Vec<(String, String)>,
    pub moves: Vec<(String, String)>,
    pub creates: usize,
    pub registrations: usize,
    pub reject_auth_status: Option<u16>,
    /// Commit the next request on this route, then drop its response.
    lose: HashSet<&'static str>,
    next: u64,
}
impl State {
    fn fresh(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
    fn touch(&mut self, id: &str) {
        let revision = self.fresh();
        if let Some(item) = self.items.get_mut(id) {
            item.revision = revision;
        }
    }
    pub fn add(&mut self, id: &str, parent: &str, name: &str, kind: &'static str) -> String {
        let revision = self.fresh();
        self.items.insert(
            id.into(),
            Item {
                parent: parent.into(),
                name: name.into(),
                kind,
                package: false,
                body: Vec::new(),
                revision,
            },
        );
        self.touch(parent);
        id.into()
    }
    pub fn folder(&mut self, parent: &str, name: &str) -> String {
        let id = format!("FOLDER::com.apple.CloudDocs::{}", uuid::Uuid::new_v4());
        self.add(&id, parent, name, "FOLDER")
    }
    pub fn etag(&self, id: &str) -> String {
        format!("rev-{}", self.items[id].revision)
    }
    pub fn lose_next(&mut self, route: &'static str) {
        self.lose.insert(route);
    }
    /// Another device renamed or moved the item.
    pub fn relocate_elsewhere(&mut self, id: &str, parent: &str, name: &str) {
        let old = self.items[id].parent.clone();
        let item = self.items.get_mut(id).unwrap();
        item.parent = parent.into();
        item.name = name.into();
        self.touch(id);
        self.touch(&old);
        self.touch(parent);
    }
    /// Another device updated a file's content or representation.
    pub fn edit_elsewhere(&mut self, id: &str, package: bool, body: Vec<u8>) {
        let parent = self.items[id].parent.clone();
        let item = self.items.get_mut(id).unwrap();
        item.package = package;
        item.body = body;
        self.touch(id);
        self.touch(&parent);
    }
    /// `None` when absent, so callers can compare a whole path.
    pub fn at(&self, path: &str) -> Option<String> {
        path.split('/')
            .try_fold(ROOT_ID.to_owned(), |parent, name| {
                self.items
                    .iter()
                    .find(|(_, item)| item.parent == parent && item.name == name)
                    .map(|(id, _)| id.clone())
            })
    }
    pub fn relocations(&self) -> usize {
        self.renames.len() + self.moves.len()
    }
    fn taken(&self, parent: &str, name: &str, except: &str) -> bool {
        self.items
            .iter()
            .any(|(id, item)| id != except && item.parent == parent && item.name == name)
    }
    fn entry(&self, id: &str) -> Value {
        if id == ROOT_ID {
            return json!({"drivewsid":ROOT_ID,"docwsid":"root","zone":"com.apple.CloudDocs",
                "type":"FOLDER","name":"","parentId":"","etag":"root"});
        }
        if id == TRASH_ROOT {
            return json!({"drivewsid":TRASH_ROOT,"docwsid":"TRASH_ROOT","zone":"com.apple.CloudDocs",
                "type":"FOLDER","name":"","parentId":"","etag":"trash"});
        }
        let item = &self.items[id];
        let (name, extension) = match item.name.rsplit_once('.') {
            Some((name, extension)) if item.kind == "FILE" && !name.is_empty() => (name, extension),
            _ => (item.name.as_str(), ""),
        };
        let mut entry = json!({"drivewsid":id,"docwsid":id.rsplit("::").next(),
            "zone":id.split("::").nth(1),"type":item.kind,"name":name,"extension":extension,
            "size":item.body.len(),"parentId":item.parent,"etag":self.etag(id)});
        if item.parent == TRASH_ROOT {
            entry["restorePath"] = json!("/synthetic");
        }
        entry
    }
    fn listing(&self, id: &str) -> Value {
        let mut folder = self.entry(id);
        let items: Vec<_> = self
            .items
            .iter()
            .filter(|(_, item)| item.parent == id)
            .map(|(id, _)| self.entry(id))
            .collect();
        folder["numberOfItems"] = json!(items.len());
        folder["items"] = json!(items);
        folder
    }
    fn reply(&mut self, path: &str, query: &str, body: &[u8]) -> (u16, Vec<u8>) {
        if let Some(status) = self.reject_auth_status {
            return (status, Vec::new());
        }
        let request: Value = serde_json::from_slice(body).unwrap_or_default();
        let ok = |value: Value| (200, value.to_string().into_bytes());
        let absent = (404, Vec::new());
        let document = |value: &str| format!("FILE::com.apple.CloudDocs::{value}");
        match path {
            "/retrieveItemDetailsInFolders" => {
                let id = request[0]["drivewsid"].as_str().unwrap();
                if !matches!(id, ROOT_ID | TRASH_ROOT) && !self.items.contains_key(id) {
                    return absent;
                }
                ok(json!([self.listing(id)]))
            }
            "/moveItemsToTrash" => {
                let id = request["items"][0]["drivewsid"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                if !self.items.contains_key(&id) || self.items[&id].parent == TRASH_ROOT {
                    return absent;
                }
                if request["items"][0]["etag"] != self.etag(&id) {
                    return ok(json!({"items":[{"status":"ETAG_CONFLICT"}]}));
                }
                let current = self.items[&id].clone();
                assert!(
                    matches!(current.kind, "FOLDER" | "FILE") && !current.package,
                    "a protected container or package reached Trash"
                );
                if current.kind == "FOLDER" {
                    assert!(
                        !self.items.values().any(|child| child.parent == id),
                        "a non-empty folder reached Trash"
                    );
                }
                self.relocate_elsewhere(&id, TRASH_ROOT, &current.name);
                ok(json!({"items":[{"status":"OK"}]}))
            }
            "/retrieveItemDetails" => {
                let id = request["items"][0]["drivewsid"].as_str().unwrap();
                if !self.items.contains_key(id) {
                    return absent;
                }
                ok(json!({"items":[self.entry(id)]}))
            }
            "/createFolders" => {
                let parent = request["destinationDrivewsId"].as_str().unwrap().to_owned();
                let name = request["folders"][0]["name"].as_str().unwrap().to_owned();
                assert!(!self.taken(&parent, &name, ""));
                self.creates += 1;
                let id = self.folder(&parent, &name);
                ok(json!({"folders":[{"drivewsid":id,"name":name,"status":"OK"}]}))
            }
            "/renameItems" | "/moveItems" => {
                let id = request["items"][0]["drivewsid"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                if !self.items.contains_key(&id) {
                    return absent;
                }
                if request["items"][0]["etag"] != self.etag(&id) {
                    return ok(json!({"items":[{"status":"ETAG_CONFLICT"}]}));
                }
                let current = self.items[&id].clone();
                assert!(
                    matches!(current.kind, "FOLDER" | "FILE") && !current.package,
                    "a protected container or package reached a mutation route"
                );
                let (parent, name) = if path == "/renameItems" {
                    let name = request["items"][0]["name"].as_str().unwrap().to_owned();
                    self.renames.push((id.clone(), name.clone()));
                    (current.parent.clone(), name)
                } else {
                    let parent = request["destinationDrivewsId"].as_str().unwrap().to_owned();
                    self.moves.push((id.clone(), parent.clone()));
                    (parent, current.name.clone())
                };
                let mut ancestor = parent.clone();
                while ancestor != ROOT_ID {
                    assert_ne!(ancestor, id, "a folder was moved below itself");
                    assert_eq!(self.items[&ancestor].kind, "FOLDER");
                    ancestor = self.items[&ancestor].parent.clone();
                }
                assert!(
                    !self.taken(&parent, &name, &id),
                    "destination name collided"
                );
                self.relocate_elsewhere(&id, &parent, &name);
                ok(json!({"items":[{"status":"OK"}]}))
            }
            "/ws/com.apple.CloudDocs/upload/web" => {
                let id = uuid::Uuid::new_v4().to_string();
                ok(
                    json!([{"url":format!("{ORIGIN}/signed-upload/{id}"),"document_id":id,
                    "owner_id":""}]),
                )
            }
            "/ws/com.apple.CloudDocs/update/documents" => {
                let id = request["document_id"].as_str().unwrap().to_owned();
                let name = request["path"]["path"].as_str().unwrap().to_owned();
                let parent = format!(
                    "FOLDER::com.apple.CloudDocs::{}",
                    request["path"]["starting_document_id"].as_str().unwrap()
                );
                assert!(!self.taken(&parent, &name, ""));
                self.registrations += 1;
                let body = self.uploads.remove(&id).unwrap();
                let item = self.add(&document(&id), &parent, &name, "FILE");
                self.items.get_mut(&item).unwrap().body = body;
                ok(
                    json!({"status":{"status_code":0},"results":[{"status":{"status_code":0},
                    "document":{"document_id":id,"name":name,"deleted":false}}]}),
                )
            }
            "/ws/com.apple.CloudDocs/download/by_id" => {
                let id = query.strip_prefix("document_id=").unwrap();
                let Some(item) = self.items.get(&document(id)) else {
                    return absent;
                };
                let token = if item.package {
                    "package_token"
                } else {
                    "data_token"
                };
                ok(json!({token:{"url":format!("{ORIGIN}/content/{id}")}}))
            }
            _ if path.starts_with("/signed-upload/") => {
                let id = path.trim_start_matches("/signed-upload/");
                self.uploads.insert(id.into(), body.to_vec());
                ok(
                    json!({"singleFile":{"receipt":"synthetic","fileChecksum":"aa",
                    "referenceChecksum":"bb","wrappingKey":"cc","size":body.len()}}),
                )
            }
            _ if path.starts_with("/content/") => {
                let id = path.trim_start_matches("/content/");
                (200, self.items[&document(id)].body.clone())
            }
            _ => panic!("unexpected synthetic CloudDocs route"),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Held {
    Nothing,
    Mutations,
    /// Only registrations wait, until a relocation has committed.
    Registrations,
}
struct Gate {
    held: tokio::sync::watch::Sender<Held>,
    waiting: tokio::sync::watch::Sender<usize>,
}
impl Gate {
    async fn pass(&self, path: &str) {
        let registration = path == "/ws/com.apple.CloudDocs/update/documents";
        if !registration && !matches!(path, "/createFolders" | "/renameItems" | "/moveItems") {
            return;
        }
        self.waiting.send_modify(|count| *count += 1);
        let mut held = self.held.subscribe();
        let _ = held
            .wait_for(|held| match held {
                Held::Nothing => true,
                Held::Mutations => false,
                Held::Registrations => !registration,
            })
            .await;
        self.waiting.send_modify(|count| *count -= 1);
    }
}

pub struct Cloud {
    state: Arc<Mutex<State>>,
    pub client: reqwest::Client,
    gate: Arc<Gate>,
    failed: Arc<Mutex<Option<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Cloud {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Cloud {
    pub async fn start() -> Self {
        let decode = |text: &str| {
            base64::engine::general_purpose::STANDARD
                .decode(text.trim())
                .unwrap()
        };
        let cert = decode(CERT);
        let config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(decode(KEY))),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = reqwest::Client::builder()
            .no_proxy()
            .resolve("fixture.icloud-content.com", listener.local_addr().unwrap())
            .tls_certs_only([reqwest::Certificate::from_der(&cert).unwrap()])
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let failed = Arc::new(Mutex::new(None));
        let gate = Arc::new(Gate {
            held: tokio::sync::watch::channel(Held::Nothing).0,
            waiting: tokio::sync::watch::channel(0).0,
        });
        let task = tokio::spawn({
            let (state, failed, gate) = (state.clone(), failed.clone(), gate.clone());
            async move {
                loop {
                    let Ok((socket, _)) = listener.accept().await else {
                        return;
                    };
                    let served =
                        tokio::spawn(serve(acceptor.clone(), socket, state.clone(), gate.clone()));
                    let failed = failed.clone();
                    tokio::spawn(async move {
                        if let Err(error) = served.await
                            && error.is_panic()
                        {
                            *failed.lock().unwrap() = Some(error.to_string());
                        }
                    });
                }
            }
        });
        Self {
            state,
            client,
            gate,
            failed,
            task,
        }
    }
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
    pub fn hold_mutations(&self) {
        self.gate.held.send_replace(Held::Mutations);
    }
    pub fn release_mutations(&self) {
        self.gate.held.send_replace(Held::Nothing);
    }
    /// Wait until this many mutations were dispatched and are being held.
    pub async fn waiting_for(&self, count: usize) {
        let mut waiting = self.gate.waiting.subscribe();
        let reached = waiting.wait_for(|waiting| *waiting >= count);
        tokio::time::timeout(Duration::from_secs(20), reached)
            .await
            .expect("mutations were not dispatched")
            .unwrap();
    }
    /// Whether this many mutations end up held together within a short window.
    pub async fn also_waiting(&self, count: usize) -> bool {
        let mut waiting = self.gate.waiting.subscribe();
        let reached = waiting.wait_for(|waiting| *waiting >= count);
        tokio::time::timeout(Duration::from_secs(2), reached)
            .await
            .is_ok()
    }
    /// Commit one held relocation, then the registration it overtook.
    pub fn release_relocations_first(&self) {
        self.gate.held.send_replace(Held::Registrations);
        let (gate, state) = (self.gate.clone(), self.state.clone());
        let before = self.state().relocations();
        tokio::spawn(async move {
            while state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .relocations()
                == before
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            gate.held.send_replace(Held::Nothing);
        });
    }
    /// A broken provider rule must fail the test, not look like a lost reply.
    pub fn assert_rules_held(&self) {
        assert_eq!(*self.failed.lock().unwrap(), None);
    }
}

async fn serve(
    acceptor: TlsAcceptor,
    socket: tokio::net::TcpStream,
    state: Arc<Mutex<State>>,
    gate: Arc<Gate>,
) {
    let Ok(mut stream) = acceptor.accept(socket).await else {
        return;
    };
    let mut raw = Vec::new();
    let (target, range, body) = loop {
        let mut buffer = [0; 16 * 1024];
        let Ok(count @ 1..) = stream.read(&mut buffer).await else {
            return;
        };
        raw.extend_from_slice(&buffer[..count]);
        assert!(raw.len() < 1024 * 1024);
        let Some(end) = raw.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let head = std::str::from_utf8(&raw[..end]).unwrap();
        let header = |name: &str| {
            head.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case(name)
                    .then(|| value.trim().to_owned())
            })
        };
        let size = header("content-length").map_or(0, |v| v.parse::<usize>().unwrap());
        if raw.len() >= end + 4 + size {
            let target = head.split_whitespace().nth(1).unwrap().to_owned();
            break (
                target,
                header("range"),
                raw[end + 4..end + 4 + size].to_vec(),
            );
        }
    };
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    gate.pass(path).await;
    let (status, reply) = {
        let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
        let reply = state.reply(path, query, &body);
        if state.lose.remove(path) {
            return;
        }
        reply
    };
    let (status, extra, reply) = match range {
        Some(range) if status == 200 && !reply.is_empty() => {
            let (first, last) = range
                .strip_prefix("bytes=")
                .and_then(|range| range.split_once('-'))
                .unwrap();
            let (first, last): (usize, usize) = (first.parse().unwrap(), last.parse().unwrap());
            let last = last.min(reply.len() - 1);
            let header = format!("Content-Range: bytes {first}-{last}/{}\r\n", reply.len());
            (206, header, reply[first..=last].to_vec())
        }
        _ => (status, String::new(), reply),
    };
    let head = format!(
        "HTTP/1.1 {status} Fixture\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    // The client may already have cancelled a read; that is not a rule failure.
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&reply).await;
    let _ = stream.shutdown().await;
}

/// One stored ZIP member, enough for the mount to present a native document.
pub fn package_archive(name: &str, body: &[u8]) -> Vec<u8> {
    let crc = !body.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    });
    let size = (body.len() as u32).to_le_bytes();
    // Version, flags, method, time, 1980-01-01, CRC, sizes, name and extra lengths.
    let mut common = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
    common.extend(crc.to_le_bytes());
    common.extend(size);
    common.extend(size);
    common.extend((name.len() as u16).to_le_bytes());
    common.extend([0, 0]);
    let mut archive = b"PK\x03\x04".to_vec();
    archive.extend(&common);
    archive.extend(name.as_bytes());
    archive.extend(body);
    let start = archive.len() as u32;
    archive.extend(b"PK\x01\x02\x14\x00");
    archive.extend(&common);
    archive.extend([0; 14]);
    archive.extend(name.as_bytes());
    let length = archive.len() as u32 - start;
    archive.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    archive.extend(length.to_le_bytes());
    archive.extend(start.to_le_bytes());
    archive.extend([0, 0]);
    archive
}
