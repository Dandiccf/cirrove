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
struct Vault {
    entries: Mutex<HashMap<String, SecretString>>,
    on_first_commit_sent: Mutex<Option<(Arc<NextcloudProvider>, String)>>,
    fail_commit_sent_readback_once: std::sync::atomic::AtomicBool,
}
#[async_trait]
impl CredentialVault for Vault {
    async fn load(&self, k: &str) -> anyhow::Result<Option<SecretString>> {
        Ok(self.entries.lock().unwrap().get(k).cloned())
    }
    async fn save(&self, k: &str, v: SecretString) -> anyhow::Result<()> {
        use secrecy::ExposeSecret;
        let trigger = if v.expose_secret().contains("CommitSent") {
            self.on_first_commit_sent.lock().unwrap().take()
        } else {
            None
        };
        self.entries.lock().unwrap().insert(k.into(), v);
        if trigger.is_none()
            && self
                .entries
                .lock()
                .unwrap()
                .get(k)
                .is_some_and(|saved| saved.expose_secret().contains("CommitSent"))
            && self
                .fail_commit_sent_readback_once
                .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            anyhow::bail!("simulated desktop vault readback failure after writing CommitSent");
        }
        if let Some((provider, account)) = trigger {
            use cirrove_core::MetadataProvider;
            let scope = Scope {
                account,
                provider: "nextcloud".into(),
                collection: "a b".into(),
            };
            let _ = provider
                .changes(&scope, None, &CancellationToken::new())
                .await;
        }
        Ok(())
    }
    async fn remove(&self, k: &str) -> anyhow::Result<()> {
        self.entries.lock().unwrap().remove(k);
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
    transfers: Vec<String>,
    target: String,
    chunks: BTreeMap<String, String>,
    puts: Vec<usize>,
    direct_puts: usize,
    inspections: usize,
    moves: usize,
    aborts: usize,
    deletes: usize,
    reads: usize,
    hold_first: bool,
    stale: bool,
    lose_move: bool,
    unpadded_and_target: bool,
    fail_staging_propfind: Option<u16>,
    fail_dest_propfind_after_chunks: Option<u16>,
    throttle_next_root_propfind: bool,
    fail_move_status: Option<u16>,
    fail_target_propfind_after_move: Option<u16>,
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
                assert!(chunk.is_empty());
                self.transfer = Some(id.into());
                self.transfers.push(id.into());
                self.chunks.clear();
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
                    if let Some(code) = self.fail_staging_propfind.take() {
                        return status(code);
                    }
                    let root = format!("{UPLOADS}{id}/");
                    let mut rows = row(&root, true, "") + &row(&format!("{root}.file"), false, "");
                    if self.unpadded_and_target {
                        rows += &row(&format!("{root}.target"), false, "");
                    }
                    for (n, data) in self.chunks.iter().rev() {
                        let presented = if self.unpadded_and_target {
                            n.trim_start_matches('0').to_owned()
                        } else {
                            n.clone()
                        };
                        rows += &row(
                            &format!("{root}{presented}"),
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
            // SabreDAV evaluates If-Match and If-None-Match against the request
            // source (.file), whose node already exists and has no file ETag.
            if !header("if-none-match").is_empty() || !header("if-match").is_empty() {
                return status(412);
            }
            assert_eq!(header("overwrite"), "F");
            if let Some(code) = self.fail_move_status.take() {
                return status(code);
            }
            self.moves += 1;
            let data = self.chunks.values().cloned().collect::<String>();
            assert_eq!(data.len(), 10);
            if self.stale || self.items.contains_key(&self.target) {
                return status(412);
            }
            self.items.insert(
                self.target.clone(),
                Item {
                    id: 20,
                    rev: 1,
                    data: Some(data),
                },
            );
            self.transfer = None;
            self.chunks.clear();
            if self.lose_move {
                return status(0);
            }
            let item = &self.items[&self.target];
            return (
                201,
                format!("OC-FileId: {}nc\r\nETag: {}\r\n", item.id, item.etag()),
                String::new(),
            );
        }
        let path = url.strip_prefix(HOME).unwrap().trim_end_matches('/');
        if method == "MKCOL" {
            if !header("if-none-match").is_empty() && self.items.contains_key(path) {
                return status(412);
            }
            let id = self.items.values().map(|i| i.id).max().unwrap_or(1) + 1;
            self.items.insert(
                path.into(),
                Item {
                    id,
                    rev: 1,
                    data: None,
                },
            );
            return (201, format!("OC-FileId: {id}nc\r\n"), String::new());
        }
        let Some(item) = self.items.get(path) else {
            return status(404);
        };
        match method {
            "PROPFIND" => {
                if path == self.target
                    && self.moves > 0
                    && let Some(code) = self.fail_target_propfind_after_move.take()
                {
                    return status(code);
                }
                if path.is_empty() && self.throttle_next_root_propfind {
                    self.throttle_next_root_propfind = false;
                    return (503, "Retry-After: 1\r\n".into(), String::new());
                }
                if self.chunks.len() == 3
                    && let Some(code) = self.fail_dest_propfind_after_chunks.take()
                {
                    return status(code);
                }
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
            "PUT" => {
                if item.data.is_none() || header("if-match") != item.etag() || self.stale {
                    return status(412);
                }
                self.direct_puts += 1;
                let item = self.items.get_mut(path).unwrap();
                item.rev += 1;
                item.data = Some(body);
                (
                    204,
                    format!("OC-FileId: {}nc\r\nETag: {}\r\n", item.id, item.etag()),
                    String::new(),
                )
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
                // SabreDAV rejects If-Match on collections (ICollection).
                if item.data.is_none() {
                    if !header("if-match").is_empty() {
                        return status(412);
                    }
                } else {
                    assert_eq!(header("if-match"), item.etag());
                }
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
                    if moved.data.is_none() && p == path {
                        moved.rev += 1;
                    }
                    self.items
                        .insert(format!("{dest}{}", &p[path.len()..]), moved);
                }
                (201, format!("OC-FileId: {id}nc\r\n"), String::new())
            }
            "DELETE" => {
                if item.data.is_none() && !header("if-match").is_empty() {
                    return status(412);
                }
                self.deletes += 1;
                assert_eq!(header("if-match"), item.etag());
                assert_eq!(header("x-nc-skip-trashbin"), "false");
                let leaf = path.rsplit('/').next().unwrap();
                self.trash = row(
                    &format!("{TRASH}{leaf}.d123"),
                    false,
                    &format!(
                        "<oc:fileid>{}</oc:fileid><oc:size>{}</oc:size><nc:trashbin-original-location>{path}</nc:trashbin-original-location>",
                        item.id,
                        item.data.as_ref().map_or(0, String::len)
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
    let f = Fixture::new().await;
    let req = f.request(false);
    let cp = f.staged(&req).await;
    f.dav.lock().unwrap().items.get_mut("Dest").unwrap().id = 100;
    assert!(matches!(
        f.provider()
            .commit_upload(&req, &cp, &CancellationToken::new())
            .await,
        Err(UploadError::Conflict)
    ));
    assert_eq!(f.dav.lock().unwrap().moves, 0);

    let f = Fixture::new().await;
    let req = f.request(false);
    let cp = f.staged(&req).await;
    f.dav.lock().unwrap().stale = true;
    let UploadStep::Commit(commit_sent) = f
        .provider()
        .commit_upload(&req, &cp, &CancellationToken::new())
        .await
        .unwrap()
    else {
        panic!("expected CheckParent -> CommitSent transition");
    };
    assert!(matches!(
        f.provider()
            .commit_upload(&req, &commit_sent, &CancellationToken::new())
            .await,
        Err(UploadError::Conflict)
    ));
    assert_eq!(f.dav.lock().unwrap().aborts, 1);
}

#[tokio::test]
async fn large_replace_uses_conditional_put_and_reconciles_exact_bytes() {
    let f = Fixture::new().await;
    let req = f.request(true);
    let cancel = CancellationToken::new();
    let UploadStep::Stream(cp) = f.provider().begin_upload(&req, &cancel).await.unwrap() else {
        panic!("expected conditional PUT stream for large replacement");
    };
    let tmp = f.dir.join("payload");
    std::fs::write(&tmp, DATA).unwrap();
    let completed = f
        .provider()
        .upload_stream(&req, &cp, std::fs::File::open(&tmp).unwrap(), &cancel)
        .await
        .unwrap();
    assert!(matches!(completed, UploadStep::Complete(ref node) if node.id == "7"));
    f.dav.lock().unwrap().items.get_mut("old").unwrap().data = Some("abcdefghij".into());
    assert!(matches!(
        f.provider()
            .reconcile_upload(&req, Some(&cp), &cancel)
            .await,
        Ok(Reconciliation::Conflict)
    ));
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.direct_puts, 1);
    assert_eq!(dav.moves, 0);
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
async fn real_chunked_create_resumes_after_remount_and_replace_uses_conditional_put() {
    use UploadState::{Conflict, Uploaded};
    let f = Fixture::new().await;
    f.dav.lock().unwrap().hold_first = true;
    f.dav.lock().unwrap().unpadded_and_target = true;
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
        assert_eq!(dav.moves, 1);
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
    assert_eq!(dav.puts, [1, 2, 3]);
    assert_eq!(dav.direct_puts, 1);
    assert_eq!(dav.moves, 1);
    assert!(dav.transfer.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_folder_create_file_move_and_gated_collection_relocate_and_rmdir() {
    use MutationState::Applied;
    let f = Fixture::new().await;
    let session = f.mount().await;
    let root = &f.account.mount_path;
    assert_eq!(
        tokio::fs::rename(root.join("Dir"), root.join("Renamed"))
            .await
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EOPNOTSUPP)
    );
    assert_eq!(
        tokio::fs::remove_dir(root.join("Empty"))
            .await
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EOPNOTSUPP)
    );
    tokio::fs::create_dir(root.join("Dest/Created"))
        .await
        .unwrap();
    mutations(&session, &[Applied]).await;
    tokio::fs::rename(root.join("Dir/child"), root.join("Dest/Created/moved"))
        .await
        .unwrap();
    mutations(&session, &[Applied, Applied]).await;
    assert_eq!(
        tokio::fs::read(root.join("Dest/Created/moved"))
            .await
            .unwrap(),
        b"test"
    );
    tokio::fs::remove_file(root.join("Dest/Created/moved"))
        .await
        .unwrap();
    mutations(&session, &[Applied, Applied, Applied]).await;
    session.shutdown().await.unwrap();
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.deletes, 1);
    assert!(dav.items.contains_key("Dir"));
    assert!(dav.items.contains_key("Empty"));
    assert!(dav.items.contains_key("Dest/Created"));
}

#[tokio::test]
async fn sabredav_chunked_create_omits_source_if_none_match_and_accepts_target_and_unpadded_parts()
{
    use cirrove_core::{
        Node, NodeKind, ReadProvider,
        mutation::{MutationError, MutationIntent, MutationProvider, MutationRequest},
    };
    let f = Fixture::new().await;
    f.dav.lock().unwrap().unpadded_and_target = true;
    let create_req = f.request(false);
    let cancel = CancellationToken::new();
    let UploadStep::Continue(first) = f.start(&create_req).await else {
        panic!("expected first chunk")
    };
    let UploadStep::Continue(second) = f
        .provider()
        .upload_part(
            &create_req,
            &first.checkpoint,
            0,
            DATA.as_bytes()[0..4].to_vec(),
            &cancel,
        )
        .await
        .unwrap()
    else {
        panic!("expected second chunk")
    };
    // Simulate resume inspection when Nextcloud lists `.target` and unpadded `"1"`.
    let resumed = f
        .provider()
        .inspect_upload(&create_req, &second.checkpoint, &cancel)
        .await
        .expect("unpadded chunk and .target listing must resume cleanly");
    let mut step = resumed;
    while let UploadStep::Continue(p) = step {
        let range = p.offset as usize..(p.offset + p.length as u64) as usize;
        step = f
            .provider()
            .upload_part(
                &create_req,
                &p.checkpoint,
                p.offset,
                DATA.as_bytes()[range].to_vec(),
                &cancel,
            )
            .await
            .unwrap();
    }
    while let UploadStep::Commit(cp) = step {
        step = f
            .provider()
            .commit_upload(&create_req, &cp, &cancel)
            .await
            .expect("SabreDAV chunked create MOVE must omit If-None-Match");
    }
    assert!(matches!(step, UploadStep::Complete(node) if node.id == "20"));

    // Large Replace must stay on conditional single-request PUT (UploadStep::Stream),
    // and unconditioned collection MOVE / rmdir must remain gated.
    let replace_req = f.request(true);
    let replace_step = f
        .provider()
        .begin_upload(&replace_req, &cancel)
        .await
        .unwrap();
    assert!(
        matches!(replace_step, UploadStep::Stream(_)),
        "large Nextcloud Replace must use conditional PUT Stream, got {replace_step:?}"
    );
    let provider = f.provider();
    assert!(!provider.supports_same_parent_folder_rename());
    assert!(!provider.supports_cross_parent_folder_move());
    assert!(!provider.supports_empty_folder_removal());
    let folder_move = MutationRequest {
        scope: create_req.scope.clone(),
        intent: MutationIntent::Relocate {
            before: Node {
                id: "2".into(),
                parent_id: Some(ROOT_ID.into()),
                name: "Dir".into(),
                size: 0,
                kind: NodeKind::Folder,
                modified_unix: 0,
                etag: Some("\"r1\"".into()),
                content_version: None,
                target: None,
                package: false,
            },
            parent: ROOT_ID.into(),
            name: "Renamed".into(),
        },
    };
    assert!(matches!(
        provider.prepare_mutation(&folder_move, &cancel).await,
        Err(MutationError::Unsupported(_))
    ));
}

#[tokio::test]
async fn lost_create_move_never_replays_or_adopts_a_name_only_match() {
    let f = Fixture::new().await;
    let req = f.request(false);
    let cp = f.staged(&req).await;
    let cancel = CancellationToken::new();
    let UploadStep::Commit(commit_sent) = f
        .provider()
        .commit_upload(&req, &cp, &cancel)
        .await
        .unwrap()
    else {
        panic!("expected CheckParent -> CommitSent transition");
    };
    f.dav.lock().unwrap().lose_move = true;
    assert!(matches!(
        f.provider()
            .commit_upload(&req, &commit_sent, &cancel)
            .await,
        Err(UploadError::Uncertain)
    ));
    assert!(matches!(
        f.provider()
            .inspect_upload(&req, &commit_sent, &cancel)
            .await,
        Err(UploadError::Conflict)
    ));
    assert_eq!(f.dav.lock().unwrap().moves, 1);
}

#[tokio::test]
async fn worker_recovers_chunked_create_after_transient_final_parent_lookup_failure() {
    use cirrove_service::transfers::TransferWorker;
    let f = Fixture::new().await;
    f.dav.lock().unwrap().fail_dest_propfind_after_chunks = Some(503);
    let journal = Arc::new(Mutex::new(
        UploadJournal::open(&f.dir.join("journal"), &f.account.id, 1024 * 1024).unwrap(),
    ));
    let req = f.request(false);
    let id = journal
        .lock()
        .unwrap()
        .enqueue(req.scope.clone(), req.intent.clone(), DATA.as_bytes())
        .unwrap()
        .id;
    let worker = TransferWorker::new(
        journal.clone(),
        f.provider(),
        f.vault.clone(),
        CancellationToken::new(),
    );

    let first = worker.run_once().await.unwrap().unwrap();
    assert_ne!(
        first.state,
        UploadState::Conflict,
        "transient 503 during final parent lookup caused an immediate conflict"
    );
    assert_eq!(f.dav.lock().unwrap().moves, 0);
    let original_transfer = f.dav.lock().unwrap().transfers.clone();
    assert_eq!(original_transfer.len(), 1);

    let _ = journal.lock().unwrap().request_retry(id);
    let second = worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        second.state,
        UploadState::Uploaded,
        "recovery after transient final parent lookup produced {:?} instead of Uploaded",
        second.state
    );
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.transfers, original_transfer);
    assert_eq!(dav.puts, [1, 2, 3]);
    assert_eq!(dav.moves, 1);
    assert_eq!(dav.items["Dest/file%20name"].data.as_deref(), Some(DATA));
}

#[tokio::test]
async fn worker_preserves_staged_chunks_across_transient_staging_propfind_gateway_failure() {
    use cirrove_service::transfers::TransferWorker;
    let f = Fixture::new().await;
    f.dav.lock().unwrap().hold_first = true;
    let journal = Arc::new(Mutex::new(
        UploadJournal::open(&f.dir.join("journal"), &f.account.id, 1024 * 1024).unwrap(),
    ));
    let req = f.request(false);
    let id = journal
        .lock()
        .unwrap()
        .enqueue(req.scope.clone(), req.intent.clone(), DATA.as_bytes())
        .unwrap()
        .id;
    let cancel = CancellationToken::new();
    let first_worker = TransferWorker::new(
        journal.clone(),
        f.provider(),
        f.vault.clone(),
        cancel.clone(),
    );
    let running = tokio::spawn(async move { first_worker.run_once().await });
    timeout(WAIT, async {
        while f.dav.lock().unwrap().puts.is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    cancel.cancel();
    let interrupted = running.await.unwrap().unwrap().unwrap();
    assert_eq!(interrupted.state, UploadState::VerifyRequired);
    let original_transfer = f.dav.lock().unwrap().transfers.clone();
    assert_eq!(original_transfer.len(), 1);
    journal.lock().unwrap().request_retry(id).unwrap();

    // Next staging PROPFIND hits a temporary 502 Bad Gateway before returning 207.
    f.dav.lock().unwrap().fail_staging_propfind = Some(502);
    let worker = TransferWorker::new(
        journal.clone(),
        f.provider(),
        f.vault.clone(),
        CancellationToken::new(),
    );
    let transient = worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        transient.state,
        UploadState::VerifyRequired,
        "transient 502 staging PROPFIND disposed the resumable session instead of preserving verification"
    );
    assert!(
        journal
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .session_key
            .is_some(),
        "transient 502 cleared the recorded chunk session key"
    );
    journal.lock().unwrap().request_retry(id).unwrap();
    let resumed = worker.run_once().await.unwrap().unwrap();
    assert_eq!(resumed.state, UploadState::Uploaded);
    let dav = f.dav.lock().unwrap();
    assert_eq!(
        dav.transfers, original_transfer,
        "transient 502 discarded the original staging transfer session"
    );
    assert_eq!(
        dav.puts,
        [1, 2, 3],
        "transient 502 forced retransmission of already-verified chunk 1"
    );
    assert_eq!(dav.moves, 1);
}

#[tokio::test]
async fn worker_recovers_chunked_create_when_shared_cooldown_throttles_final_move_before_dispatch()
{
    use cirrove_service::transfers::TransferWorker;
    let f = Fixture::new().await;
    let provider = f.provider();
    f.dav.lock().unwrap().throttle_next_root_propfind = true;
    *f.vault.on_first_commit_sent.lock().unwrap() = Some((provider.clone(), f.account.id.clone()));
    let journal = Arc::new(Mutex::new(
        UploadJournal::open(&f.dir.join("journal"), &f.account.id, 1024 * 1024).unwrap(),
    ));
    let req = f.request(false);
    let id = journal
        .lock()
        .unwrap()
        .enqueue(req.scope.clone(), req.intent.clone(), DATA.as_bytes())
        .unwrap()
        .id;
    let worker = TransferWorker::new(
        journal.clone(),
        provider,
        f.vault.clone(),
        CancellationToken::new(),
    );

    let first = worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        first.state,
        UploadState::VerifyRequired,
        "locally throttled final MOVE produced {:?} instead of VerifyRequired",
        first.state
    );
    assert_eq!(
        f.dav.lock().unwrap().moves,
        0,
        "locally throttled final MOVE unexpectedly reached the server"
    );
    let original_transfer = f.dav.lock().unwrap().transfers.clone();
    assert_eq!(original_transfer.len(), 1);

    sleep(Duration::from_millis(1050)).await;
    journal.lock().unwrap().request_retry(id).unwrap();
    let second = worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        second.state,
        UploadState::Uploaded,
        "locally throttled final MOVE turned into {:?} instead of Uploaded",
        second.state
    );
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.transfers, original_transfer);
    assert_eq!(dav.puts, [1, 2, 3]);
    assert_eq!(dav.moves, 1);
    assert_eq!(dav.items["Dest/file%20name"].data.as_deref(), Some(DATA));
}

#[tokio::test]
async fn worker_recovers_chunked_create_when_commit_sent_readback_fails_after_vault_write() {
    use cirrove_service::transfers::TransferWorker;
    let f = Fixture::new().await;
    f.vault
        .fail_commit_sent_readback_once
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let journal = Arc::new(Mutex::new(
        UploadJournal::open(&f.dir.join("journal"), &f.account.id, 1024 * 1024).unwrap(),
    ));
    let req = f.request(false);
    let id = journal
        .lock()
        .unwrap()
        .enqueue(req.scope.clone(), req.intent.clone(), DATA.as_bytes())
        .unwrap()
        .id;
    let worker = TransferWorker::new(
        journal.clone(),
        f.provider(),
        f.vault.clone(),
        CancellationToken::new(),
    );

    let first = worker.run_once().await.unwrap().unwrap();
    assert_eq!(first.state, UploadState::VerifyRequired);
    assert_eq!(f.dav.lock().unwrap().moves, 0);
    let original_transfer = f.dav.lock().unwrap().transfers.clone();
    assert_eq!(original_transfer.len(), 1);

    journal.lock().unwrap().request_retry(id).unwrap();
    let second = worker.run_once().await.unwrap().unwrap();
    assert_eq!(
        second.state,
        UploadState::Uploaded,
        "interrupted CommitSent readback turned into {:?} instead of Uploaded",
        second.state
    );
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.transfers, original_transfer);
    assert_eq!(dav.puts, [1, 2, 3]);
    assert_eq!(dav.moves, 1);
    assert_eq!(dav.items["Dest/file%20name"].data.as_deref(), Some(DATA));
}

#[tokio::test]
async fn worker_recovers_chunked_create_after_temporary_lock_and_storage_refusal_on_move() {
    use cirrove_service::transfers::TransferWorker;
    for move_refusal in [401u16, 403u16, 423u16, 507u16] {
        let f = Fixture::new().await;
        f.dav.lock().unwrap().fail_move_status = Some(move_refusal);
        let journal = Arc::new(Mutex::new(
            UploadJournal::open(&f.dir.join("journal"), &f.account.id, 1024 * 1024).unwrap(),
        ));
        let req = f.request(false);
        let id = journal
            .lock()
            .unwrap()
            .enqueue(req.scope.clone(), req.intent.clone(), DATA.as_bytes())
            .unwrap()
            .id;
        let worker = TransferWorker::new(
            journal.clone(),
            f.provider(),
            f.vault.clone(),
            CancellationToken::new(),
        );

        let first = worker.run_once().await.unwrap().unwrap();
        assert_ne!(
            first.state,
            UploadState::Conflict,
            "HTTP {move_refusal} on final MOVE caused immediate conflict"
        );
        assert_eq!(f.dav.lock().unwrap().moves, 0);
        let original_transfer = f.dav.lock().unwrap().transfers.clone();
        assert_eq!(original_transfer.len(), 1);

        journal.lock().unwrap().request_retry(id).unwrap();
        let second = worker.run_once().await.unwrap().unwrap();
        assert_eq!(
            second.state,
            UploadState::Uploaded,
            "HTTP {move_refusal} on final MOVE recovered to {:?} instead of Uploaded",
            second.state
        );
        let dav = f.dav.lock().unwrap();
        assert_eq!(dav.transfers, original_transfer, "HTTP {move_refusal}");
        assert_eq!(dav.puts, [1, 2, 3], "HTTP {move_refusal}");
        assert_eq!(dav.moves, 1, "HTTP {move_refusal}");
        assert_eq!(dav.items["Dest/file%20name"].data.as_deref(), Some(DATA));
    }
}

#[tokio::test]
async fn worker_never_replays_chunked_create_when_post_move_receipt_readback_returns_401_or_403() {
    use cirrove_service::transfers::TransferWorker;
    for readback_status in [401u16, 403u16] {
        let f = Fixture::new().await;
        f.dav.lock().unwrap().fail_target_propfind_after_move = Some(readback_status);
        let journal = Arc::new(Mutex::new(
            UploadJournal::open(&f.dir.join("journal"), &f.account.id, 1024 * 1024).unwrap(),
        ));
        let req = f.request(false);
        let id = journal
            .lock()
            .unwrap()
            .enqueue(req.scope.clone(), req.intent.clone(), DATA.as_bytes())
            .unwrap()
            .id;
        let worker = TransferWorker::new(
            journal.clone(),
            f.provider(),
            f.vault.clone(),
            CancellationToken::new(),
        );

        let first = worker.run_once().await.unwrap().unwrap();
        assert_ne!(first.state, UploadState::Uploaded);
        assert_eq!(f.dav.lock().unwrap().moves, 1, "HTTP {readback_status}");
        assert_eq!(f.dav.lock().unwrap().transfers.len(), 1);
        // Simulate external relocation of the created file before retry so a
        // replay would create a duplicate instead of hitting Overwrite: F.
        let created = f
            .dav
            .lock()
            .unwrap()
            .items
            .remove("Dest/file%20name")
            .unwrap();
        f.dav
            .lock()
            .unwrap()
            .items
            .insert("Dir/moved".into(), created);

        journal.lock().unwrap().request_retry(id).unwrap();
        let second = worker.run_once().await.unwrap().unwrap();
        assert_eq!(
            second.state,
            UploadState::Conflict,
            "post-MOVE {readback_status} readback failure replayed create instead of reconciling to Conflict"
        );
        let dav = f.dav.lock().unwrap();
        assert_eq!(
            dav.transfers.len(),
            1,
            "post-MOVE {readback_status} started a second upload session"
        );
        assert_eq!(dav.puts, [1, 2, 3], "HTTP {readback_status}");
        assert_eq!(dav.moves, 1, "HTTP {readback_status}");
        assert!(!dav.items.contains_key("Dest/file%20name"));
    }
}
