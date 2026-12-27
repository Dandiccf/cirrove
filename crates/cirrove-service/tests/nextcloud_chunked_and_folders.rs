//! Real Nextcloud adapter and worker against a private, synthetic DAV home.
#![allow(clippy::unwrap_used)]
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::{
    CancellationToken, CollectionInfo, Scope, StaticToken,
    upload::{
        Reconciliation, UploadError, UploadIntent, UploadProvider, UploadRepresentation,
        UploadRequest, UploadStep,
    },
};
use cirrove_nextcloud::{Instance, NextcloudProvider, ROOT_ID};
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    journal::{MutationState, UploadJournal, UploadState},
    writable::WritableSession,
};
use secrecy::SecretString;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

const HOME: &str = "/nc/remote.php/dav/files/a%20b/";
const UPLOADS: &str = "/nc/remote.php/dav/uploads/a%20b/";
const TRASH: &str = "/nc/remote.php/dav/trashbin/a%20b/trash/";
const DATA: &str = "0123456789";
const WAIT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Vault(Mutex<HashMap<String, SecretString>>);
#[async_trait]
impl CredentialVault for Vault {
    async fn load(&self, k: &str) -> anyhow::Result<Option<SecretString>> {
        Ok(self.0.lock().unwrap().get(k).cloned())
    }
    async fn save(&self, k: &str, v: SecretString) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(k.into(), v);
        Ok(())
    }
    async fn remove(&self, k: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(k);
        Ok(())
    }
}

struct Item {
    id: u32,
    rev: u32,
    data: Option<String>,
}
impl Item {
    fn etag(&self) -> String {
        format!("\"r{}\"", self.rev)
    }
    fn row(&self, path: &str) -> String {
        let mount = if path == "Shared" { "shared" } else { "" };
        let props = format!(
            "<oc:fileid>{0}</oc:fileid><oc:id>{0}nc</oc:id><d:getetag>{1}</d:getetag><d:getcontentlength>{2}</d:getcontentlength><nc:mount-type>{mount}</nc:mount-type><nc:is-mount-root>false</nc:is-mount-root>",
            self.id,
            self.etag(),
            self.data.as_ref().map_or(0, String::len)
        );
        row(&format!("{HOME}{path}"), self.data.is_none(), &props)
    }
}
fn row(href: &str, folder: bool, props: &str) -> String {
    let kind = if folder { "<d:collection/>" } else { "" };
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype>{kind}</d:resourcetype>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}
type Reply = (u16, String, String);
fn status(code: u16) -> Reply {
    (code, String::new(), String::new())
}
fn xml(rows: String) -> Reply {
    (
        207,
        String::new(),
        format!(
            r#"<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns">{rows}</d:multistatus>"#
        ),
    )
}

#[derive(Default)]
struct Dav {
    items: HashMap<String, Item>,
    trash: String,
    transfer: Option<String>,
    target: String,
    chunks: BTreeMap<String, String>,
    puts: Vec<usize>,
    inspections: usize,
    moves: usize,
    aborts: usize,
    deletes: usize,
    reads: usize,
    hold_first: bool,
    stale: bool,
    lose_move: bool,
}
impl Dav {
    fn respond(
        &mut self,
        method: &str,
        url: &str,
        headers: &HashMap<String, String>,
        body: String,
    ) -> Reply {
        let header = |k: &str| headers.get(k).map_or("", String::as_str);
        let depth = header("depth") == "1";
        let base = format!("http://{}{HOME}", header("host"));
        let dest = header("destination").strip_prefix(&base);
        if method == "SEARCH" {
            let id = body
                .split_once("<d:literal>")
                .unwrap()
                .1
                .split('<')
                .next()
                .unwrap();
            return xml(self
                .items
                .iter()
                .filter(|(_, i)| i.id.to_string() == id)
                .map(|(p, i)| i.row(p))
                .collect());
        }
        if url == TRASH && method == "PROPFIND" {
            return xml(row(TRASH, true, "") + if depth { &self.trash } else { "" });
        }
        if let Some(part) = url.strip_prefix(UPLOADS) {
            let (id, chunk) = part.split_once('/').unwrap_or((part, ""));
            assert!(!id.is_empty());
            if method == "MKCOL" {
                assert!(self.transfer.is_none() && chunk.is_empty());
                self.transfer = Some(id.into());
                self.target = dest.unwrap().into();
                return status(201);
            }
            if self.transfer.as_deref() != Some(id) {
                return status(404);
            }
            match method {
                "PROPFIND" => {
                    assert!(depth);
                    self.inspections += 1;
                    let root = format!("{UPLOADS}{id}/");
                    let mut rows = row(&root, true, "") + &row(&format!("{root}.file"), false, "");
                    for (n, data) in self.chunks.iter().rev() {
                        rows += &row(
                            &format!("{root}{n}"),
                            false,
                            &format!("<d:getcontentlength>{}</d:getcontentlength>", data.len()),
                        );
                    }
                    return xml(rows);
                }
                "DELETE" => {
                    assert!(chunk.is_empty());
                    self.transfer = None;
                    self.chunks.clear();
                    self.aborts += 1;
                    return status(204);
                }
                "PUT" | "MOVE" => {
                    assert!(dest == Some(&self.target));
                    assert_eq!(header("oc-total-length"), "10");
                }
                _ => panic!("unexpected staging request"),
            }
            if method == "PUT" {
                let index = chunk.parse::<usize>().unwrap();
                assert_eq!(chunk, format!("{index:016}"));
                assert_eq!(index, self.chunks.len() + 1);
                assert_eq!(body.len(), if index == 3 { 2 } else { 4 });
                self.chunks.insert(chunk.into(), body);
                self.puts.push(index);
                if self.hold_first && index == 1 {
                    self.hold_first = false;
                    return status(0);
                }
                return status(201);
            }
            assert_eq!(chunk, ".file");
            self.moves += 1;
            let data = self.chunks.values().cloned().collect::<String>();
            assert_eq!(data.len(), 10);
            let code = if let Some(item) = self.items.get_mut(&self.target) {
                assert_eq!(header("if-match"), item.etag());
                assert_eq!(header("overwrite"), "T");
                if self.stale {
                    return status(412);
                }
                item.rev += 1;
                item.data = Some(data);
                204
            } else {
                assert_eq!(header("if-none-match"), "*");
                assert_eq!(header("overwrite"), "F");
                if self.stale {
                    return status(409);
                }
                self.items.insert(
                    self.target.clone(),
                    Item {
                        id: 20,
                        rev: 1,
                        data: Some(data),
                    },
                );
                201
            };
            self.transfer = None;
            self.chunks.clear();
            if self.lose_move {
                return status(0);
            }
            let item = &self.items[&self.target];
            return (
                code,
                format!("OC-FileId: {}nc\r\nETag: {}\r\n", item.id, item.etag()),
                String::new(),
            );
        }
        let path = url.strip_prefix(HOME).unwrap().trim_end_matches('/');
        let Some(item) = self.items.get(path) else {
            return status(404);
        };
        match method {
            "PROPFIND" => {
                let mut rows = item.row(path);
                if depth {
                    for (p, i) in &self.items {
                        if !p.is_empty() && p.rsplit_once('/').map_or("", |(dir, _)| dir) == path {
                            rows += &i.row(p);
                        }
                    }
                }
                xml(rows)
            }
            "GET" => {
                self.reads += 1;
                assert_eq!(header("if-match"), item.etag());
                (
                    200,
                    format!("ETag: {}\r\n", item.etag()),
                    item.data.clone().unwrap(),
                )
            }
            "MOVE" => {
                assert_eq!(header("if-match"), item.etag());
                assert_eq!(header("overwrite"), "F");
                let dest = dest.unwrap().trim_end_matches('/');
                assert!(!self.items.contains_key(dest));
                let id = item.id;
                let paths: Vec<_> = self
                    .items
                    .keys()
                    .filter(|p| *p == path || p.starts_with(&format!("{path}/")))
                    .cloned()
                    .collect();
                for p in paths {
                    let mut moved = self.items.remove(&p).unwrap();
                    if p == path {
                        moved.rev += 1;
                    }
                    self.items
                        .insert(format!("{dest}{}", &p[path.len()..]), moved);
                }
                (201, format!("OC-FileId: {id}nc\r\n"), String::new())
            }
            "DELETE" => {
                self.deletes += 1;
                assert_eq!(path, "Empty");
                assert_eq!(header("if-match"), item.etag());
                assert_eq!(header("x-nc-skip-trashbin"), "false");
                self.trash = row(
                    &format!("{TRASH}Empty.d123/"),
                    true,
                    &format!(
                        "<oc:fileid>{}</oc:fileid><nc:trashbin-original-location>Empty</nc:trashbin-original-location>",
                        item.id
                    ),
                );
                self.items.remove(path);
                status(204)
            }
            _ => status(405),
        }
    }
}

async fn serve(socket: TcpStream, dav: Arc<Mutex<Dav>>) {
    let mut stream = BufReader::new(socket);
    let mut first = String::new();
    if stream.read_line(&mut first).await.unwrap() == 0 {
        return;
    }
    let mut words = first.split_whitespace();
    let method = words.next().unwrap();
    let path = words.next().unwrap();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let mut body = vec![
        0;
        headers
            .get("content-length")
            .map_or(0, |s| s.parse().unwrap())
    ];
    stream.read_exact(&mut body).await.unwrap();
    let (code, headers, body) =
        dav.lock()
            .unwrap()
            .respond(method, path, &headers, String::from_utf8(body).unwrap());
    if code == 0 {
        // Keep the accepted first chunk unacknowledged until unmount cancels the worker.
        if method == "PUT" {
            let _ = stream.read_u8().await;
        }
        return;
    }
    let reply = format!(
        "HTTP/1.1 {code} DAV\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.get_mut().write_all(reply.as_bytes()).await;
}

struct Fixture {
    dav: Arc<Mutex<Dav>>,
    instance: Instance,
    vault: Arc<Vault>,
    account: Account,
    dir: PathBuf,
}
impl Fixture {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let instance =
            Instance::parse_loopback(&format!("http://{}/nc", listener.local_addr().unwrap()))
                .unwrap();
        let mut server = Dav::default();
        for (i, p) in ["", "Dir", "Dir/child", "Dest", "Empty", "Shared", "old"]
            .iter()
            .enumerate()
        {
            server.items.insert(
                (*p).into(),
                Item {
                    id: i as u32 + 1,
                    rev: 1,
                    data: matches!(*p, "Dir/child" | "old").then(|| "test".into()),
                },
            );
        }
        let dav = Arc::new(Mutex::new(server));
        let state = dav.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(socket, state.clone()));
            }
        });
        // Never allow recursive TempDir cleanup to traverse a failed mount.
        let dir = tempfile::tempdir().unwrap().keep();
        let account = Account {
            id: uuid::Uuid::new_v4().to_string(),
            label: "dav".into(),
            registration: AppRegistration::Nextcloud {
                server: instance.as_str().into(),
            },
            identity: Identity {
                tenant_id: String::new(),
                subject: "a b".into(),
                username: "user".into(),
                graph_user_id: "a b".into(),
                display_name: "user".into(),
            },
            credential_id: uuid::Uuid::new_v4().to_string(),
            access: AccessMode::ReadWrite,
            drive: CollectionInfo {
                id: "a b".into(),
                name: "Home".into(),
                drive_type: "nextcloud".into(),
                web_url: instance.as_str().into(),
            },
            root_id: ROOT_ID.into(),
            mount_path: dir.join("mount"),
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 8 * 1024 * 1024,
        };
        std::fs::create_dir(&account.mount_path).unwrap();
        Self {
            dav,
            instance,
            vault: Arc::default(),
            account,
            dir,
        }
    }
    fn provider(&self) -> Arc<NextcloudProvider> {
        Arc::new(
            NextcloudProvider::new(
                self.account.id.clone(),
                "a b".into(),
                self.instance.clone(),
                "user".into(),
                "a b".into(),
                Arc::new(StaticToken(SecretString::from("fixture"))),
            )
            .unwrap()
            .with_test_chunk_size(4),
        )
    }
    async fn mount(&self) -> WritableSession {
        let provider = self.provider();
        let journal =
            UploadJournal::open(&self.dir.join("journal"), &self.account.id, 1024 * 1024).unwrap();
        let engine = Engine::new(
            self.account.clone(),
            provider.clone(),
            self.dir.join("state"),
        )
        .await
        .unwrap();
        WritableSession::mount(
            engine,
            Arc::new(Mutex::new(journal)),
            provider,
            self.vault.clone(),
        )
        .await
        .unwrap()
    }
    fn request(&self, replace: bool) -> UploadRequest {
        UploadRequest {
            scope: Scope {
                account: self.account.id.clone(),
                provider: "nextcloud".into(),
                collection: "a b".into(),
            },
            intent: if replace {
                UploadIntent::Replace {
                    item: "7".into(),
                    expected_etag: "\"r1\"".into(),
                }
            } else {
                UploadIntent::Create {
                    parent: "4".into(),
                    name: "file name".into(),
                }
            },
            representation: UploadRepresentation::FileBytes,
            size: 10,
            sha256: hex::encode(Sha256::digest(DATA)),
        }
    }
    async fn start(&self, req: &UploadRequest) -> UploadStep {
        let provider = self.provider();
        let cancel = CancellationToken::new();
        let step = provider.begin_upload(req, &cancel).await.unwrap();
        let UploadStep::Allocate(cp) = step else {
            panic!("expected Allocate, got {step:?}")
        };
        provider
            .allocate_upload_for_operation("op", req, &cp, &cancel)
            .await
            .unwrap()
    }
    async fn staged(&self, req: &UploadRequest) -> SecretString {
        let mut step = self.start(req).await;
        while let UploadStep::Continue(p) = step {
            let range = p.offset as usize..(p.offset + p.length as u64) as usize;
            step = self
                .provider()
                .upload_part(
                    req,
                    &p.checkpoint,
                    p.offset,
                    DATA.as_bytes()[range].to_vec(),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
        }
        let UploadStep::Commit(cp) = step else {
            panic!("expected Commit")
        };
        cp
    }
}

#[tokio::test]
async fn inspection_rejects_wrong_ranges_gaps_and_bad_sizes_and_recovers_expiry() {
    let f = Fixture::new().await;
    let req = f.request(false);
    let cancel = CancellationToken::new();
    let UploadStep::Continue(p) = f.start(&req).await else {
        panic!("expected first range")
    };
    let provider = f.provider();
    for (offset, len) in [(1, 4), (0, 5), (0, 3)] {
        assert!(matches!(
            provider
                .upload_part(&req, &p.checkpoint, offset, vec![0; len], &cancel)
                .await,
            Err(UploadError::Invalid)
        ));
    }
    for (index, data) in [(2, "0123"), (1, "012")] {
        f.dav.lock().unwrap().chunks = BTreeMap::from([(format!("{index:016}"), data.into())]);
        assert!(matches!(
            provider.inspect_upload(&req, &p.checkpoint, &cancel).await,
            Err(UploadError::Uncertain)
        ));
    }
    f.dav.lock().unwrap().transfer = None;
    assert!(matches!(
        provider.inspect_upload(&req, &p.checkpoint, &cancel).await,
        Err(UploadError::SessionGone)
    ));
    assert!(matches!(
        provider
            .reconcile_upload(&req, Some(&p.checkpoint), &cancel)
            .await,
        Ok(Reconciliation::Uncommitted)
    ));
    assert!(f.dav.lock().unwrap().puts.is_empty());
}

#[tokio::test]
async fn commit_refuses_recycled_paths_and_cleans_up_occupied_create() {
    for replace in [false, true] {
        let f = Fixture::new().await;
        let req = f.request(replace);
        let cp = f.staged(&req).await;
        f.dav
            .lock()
            .unwrap()
            .items
            .get_mut(if replace { "old" } else { "Dest" })
            .unwrap()
            .id = 100;
        assert!(matches!(
            f.provider()
                .commit_upload(&req, &cp, &CancellationToken::new())
                .await,
            Err(UploadError::Conflict)
        ));
        assert_eq!(f.dav.lock().unwrap().moves, 0);
    }
    let f = Fixture::new().await;
    let req = f.request(false);
    let cp = f.staged(&req).await;
    f.dav.lock().unwrap().stale = true;
    assert!(matches!(
        f.provider()
            .commit_upload(&req, &cp, &CancellationToken::new())
            .await,
        Err(UploadError::Conflict)
    ));
    assert_eq!(f.dav.lock().unwrap().aborts, 1);
}

#[tokio::test]
async fn lost_move_reconciles_exact_replacement_bytes_without_replay() {
    let f = Fixture::new().await;
    let req = f.request(true);
    let cp = f.staged(&req).await;
    f.dav.lock().unwrap().lose_move = true;
    let cancel = CancellationToken::new();
    assert!(matches!(
        f.provider().commit_upload(&req, &cp, &cancel).await,
        Err(UploadError::Uncertain)
    ));
    assert!(
        matches!(f.provider().inspect_upload(&req,&cp,&cancel).await,Ok(UploadStep::Complete(node)) if node.id=="7")
    );
    f.dav.lock().unwrap().items.get_mut("old").unwrap().data = Some("abcdefghij".into());
    assert!(matches!(
        f.provider()
            .reconcile_upload(&req, Some(&cp), &cancel)
            .await,
        Ok(Reconciliation::Conflict)
    ));
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.moves, 1);
    assert_eq!(dav.reads, 2);
}

async fn uploads(session: &WritableSession, expected: &[UploadState]) {
    timeout(WAIT, async {
        loop {
            let states: Vec<_> = session
                .uploads(0, 20)
                .await
                .unwrap()
                .iter()
                .map(|r| r.state)
                .collect();
            if states == expected {
                return;
            }
            assert!(!states.contains(&UploadState::Failed), "upload failed");
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}
async fn mutations(session: &WritableSession, expected: &[MutationState]) {
    timeout(WAIT, async {
        loop {
            let states: Vec<_> = session
                .mutations(0, 20)
                .await
                .unwrap()
                .iter()
                .map(|r| r.state)
                .collect();
            if states == expected {
                return;
            }
            assert!(
                !states.iter().any(|s| matches!(
                    s,
                    MutationState::Failed | MutationState::Conflict | MutationState::NeedsReview
                )),
                "mutation states {states:?}"
            );
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_chunked_create_resumes_after_remount_and_replace_cleans_stale_session() {
    use UploadState::{Conflict, Uploaded};
    let f = Fixture::new().await;
    f.dav.lock().unwrap().hold_first = true;
    let session = f.mount().await;
    let file = f.account.mount_path.join("Dest/file name");
    tokio::fs::write(&file, DATA).await.unwrap();
    let interrupted = timeout(WAIT, async {
        while f.dav.lock().unwrap().puts.is_empty() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    session.shutdown().await.unwrap();
    assert!(interrupted.is_ok(), "no first chunk reached staging");
    let session = f.mount().await;
    uploads(&session, &[Uploaded]).await;
    {
        let dav = f.dav.lock().unwrap();
        assert_eq!(dav.inspections, 1);
        assert_eq!(dav.puts, [1, 2, 3]);
        assert_eq!(dav.items["Dest/file%20name"].data.as_deref(), Some(DATA));
    }
    tokio::fs::write(&file, "abcdefghij").await.unwrap();
    uploads(&session, &[Uploaded, Uploaded]).await;
    f.dav.lock().unwrap().stale = true;
    tokio::fs::write(&file, "ABCDEFGHIJ").await.unwrap();
    uploads(&session, &[Uploaded, Uploaded, Conflict]).await;
    session.shutdown().await.unwrap();
    let dav = f.dav.lock().unwrap();
    assert_eq!(
        dav.items["Dest/file%20name"].data.as_deref(),
        Some("abcdefghij")
    );
    assert_eq!(dav.puts, [1, 2, 3, 1, 2, 3, 1, 2, 3]);
    assert_eq!(dav.aborts, 1);
    assert!(dav.transfer.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_folder_rename_cross_parent_move_and_empty_only_personal_trash() {
    use MutationState::{Applied, Failed};
    let f = Fixture::new().await;
    let session = f.mount().await;
    let root = &f.account.mount_path;
    let result = tokio::fs::rename(root.join("Dir"), root.join("Renamed")).await;
    if let Err(e) = result {
        session.shutdown().await.unwrap();
        panic!("folder rename refused: {e}");
    }
    mutations(&session, &[Applied]).await;
    tokio::fs::rename(root.join("Renamed"), root.join("Dest/Moved"))
        .await
        .unwrap();
    mutations(&session, &[Applied, Applied]).await;
    assert_eq!(
        tokio::fs::read(root.join("Dest/Moved/child"))
            .await
            .unwrap(),
        b"test"
    );
    assert_eq!(
        tokio::fs::remove_dir(root.join("Dest/Moved"))
            .await
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ENOTEMPTY)
    );
    tokio::fs::remove_dir(root.join("Empty")).await.unwrap();
    mutations(&session, &[Applied, Applied, Applied]).await;
    // The local journal can admit rmdir before the worker checks the storage class.
    if tokio::fs::remove_dir(root.join("Shared")).await.is_ok() {
        mutations(&session, &[Applied, Applied, Applied, Failed]).await;
    }
    session.shutdown().await.unwrap();
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.deletes, 1);
    assert!(!dav.items.contains_key("Empty"));
    assert!(dav.items.contains_key("Shared"));
    assert_eq!(dav.items["Dest/Moved/child"].id, 3);
}

#[tokio::test]
async fn lost_create_move_never_replays_or_adopts_a_name_only_match() {
    let f = Fixture::new().await;
    let req = f.request(false);
    let cp = f.staged(&req).await;
    f.dav.lock().unwrap().lose_move = true;
    let cancel = CancellationToken::new();
    assert!(matches!(
        f.provider().commit_upload(&req, &cp, &cancel).await,
        Err(UploadError::Uncertain)
    ));
    assert!(matches!(
        f.provider().inspect_upload(&req, &cp, &cancel).await,
        Err(UploadError::Conflict)
    ));
    assert_eq!(f.dav.lock().unwrap().moves, 1);
}
