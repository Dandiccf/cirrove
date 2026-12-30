//! Real Nextcloud adapter and worker against a private, synthetic DAV home.
#![allow(clippy::unwrap_used)]
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::{CollectionInfo, StaticToken, notifications::NotificationState};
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
    collections::HashMap,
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
const WAIT: Duration = Duration::from_secs(10);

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
        let (mount, flags) = match path.split('/').next().unwrap() {
            "Group" => ("group", if self.data.is_some() { "RMWNV" } else { "RMCK" }),
            "Shared" => ("shared", if self.data.is_some() { "RSWNV" } else { "RSCK" }),
            "rename-only" => ("", "RDN"),
            "ReadOnly" => ("shared", "RS"),
            _ => ("", "RGDNVWCK"),
        };
        let props = format!(
            "<oc:permissions>{flags}</oc:permissions><oc:fileid>{0}</oc:fileid><oc:id>{0}nc</oc:id><d:getetag>{1}</d:getetag><d:getcontentlength>{2}</d:getcontentlength><nc:mount-type>{mount}</nc:mount-type><nc:is-mount-root>false</nc:is-mount-root>",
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
    writes: usize,
    polls: usize,
    requested_permissions: bool,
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
        let path = url.strip_prefix(HOME).unwrap().trim_end_matches('/');
        if method == "PROPFIND" {
            self.requested_permissions |= body.contains("<oc:permissions/>");
            if path.is_empty() && !depth {
                assert_eq!(header("depth"), "0");
                self.polls += 1;
            }
            let Some(item) = self.items.get(path) else {
                return status(404);
            };
            let mut rows = item.row(path);
            if depth {
                for (p, i) in &self.items {
                    if !p.is_empty() && p.rsplit_once('/').map_or("", |(dir, _)| dir) == path {
                        rows += &i.row(p);
                    }
                }
            }
            return xml(rows);
        }
        if method == "GET" {
            let item = &self.items[path];
            assert_eq!(header("if-match"), item.etag());
            return (
                200,
                format!("ETag: {}\r\n", item.etag()),
                item.data.clone().unwrap(),
            );
        }
        self.writes += 1;
        if method == "MOVE" {
            let dest = dest.unwrap();
            let item = &self.items[path];
            assert!(item.data.is_some());
            assert_eq!(header("if-match"), item.etag());
            assert_eq!(header("overwrite"), "F");
            let id = item.id;
            let file = self.items.remove(path).unwrap();
            assert!(self.items.insert(dest.into(), file).is_none());
            return (201, format!("OC-FileId: {id}nc\r\n"), String::new());
        }
        if !matches!(method, "PUT" | "MKCOL") {
            return status(405);
        }
        let code = if let Some(item) = self.items.get_mut(path) {
            assert_eq!(method, "PUT");
            assert_eq!(header("if-match"), item.etag());
            item.rev += 1;
            item.data = Some(body.clone());
            204
        } else {
            assert_eq!(header("if-none-match"), "*");
            let id = self.items.len() as u32 + 1;
            self.items.insert(
                path.into(),
                Item {
                    id,
                    rev: 1,
                    data: (method == "PUT").then(|| body.clone()),
                },
            );
            201
        };
        let item = &self.items[path];
        let hash = hex::encode(Sha256::digest(body));
        (
            code,
            format!(
                "OC-FileId: {}nc\r\nETag: {}\r\nX-Hash-SHA256: {hash}\r\n",
                item.id,
                item.etag()
            ),
            String::new(),
        )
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
        for (i, p) in [
            "",
            "Group",
            "Shared",
            "ReadOnly",
            "ReadOnly/locked",
            "draft",
        ]
        .iter()
        .enumerate()
        {
            server.items.insert(
                (*p).into(),
                Item {
                    id: i as u32 + 1,
                    rev: 1,
                    data: matches!(*p, "ReadOnly/locked" | "draft").then(|| "test".into()),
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
            .with_watch_interval(Duration::from_millis(40)),
        )
    }
    async fn mount(&self) -> (WritableSession, Arc<Engine>) {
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
        let session = WritableSession::mount(
            engine.clone(),
            Arc::new(Mutex::new(journal)),
            provider,
            self.vault.clone(),
        )
        .await
        .unwrap();
        (session, engine)
    }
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

#[test]
fn nextcloud_file_routes_require_exact_ascii_ids_in_both_handoffs() {
    let base = "https://nc.example:8443/cloud/";
    let instance = Instance::parse(base).unwrap();
    for route in ["f/", "index.php/f/"] {
        for suffix in [
            "42",
            "",
            "42/",
            "42/extra",
            "42?query",
            "42#fragment",
            "４２",
            "%34",
            "42a",
            "42/../42",
        ] {
            let url = format!("{base}{route}{suffix}");
            let valid = suffix == "42";
            assert_eq!(instance.is_browser_url(&url), valid);
            assert_eq!(instance.is_sharing_url(&url), valid);
            assert_eq!(
                cirrove_service::browser_url::validate_browser_url("nextcloud", Some(base), &url)
                    .is_some(),
                valid,
                "{route}{suffix}"
            );
            assert_eq!(
                cirrove_service::sharing::validate_sharing_url("nextcloud", Some(base), &url)
                    .is_some(),
                valid,
                "{route}{suffix}"
            );
        }
    }
}

#[test]
fn browser_and_sharing_urls_preserve_exact_origin_and_install_prefix() {
    let instance = Instance::parse("https://nc.example:8443/cloud").unwrap();
    for suffix in ["f/42", "index.php/f/42"] {
        let url = format!("https://nc.example:8443/cloud/{suffix}");
        assert!(
            instance.is_browser_url(&url) && instance.is_sharing_url(&url),
            "valid file route refused"
        );
    }
    for raw in [
        "https://nc.example:8443/cloud/index.php/f/",
        "https://nc.example:8443/cloud/index.php/f/42?query",
        "https://nc.example:8443/cloud/index.php/f/42#fragment",
        "https://nc.example:8443/cloud/other/../f/42",
        "https://nc.example:8443/cloud/f/42/more",
        "https://nc.example:8443/cloud/f/%34",
        "https://nc.example:8443/cloud-other/f/42",
        "https://nc.example/cloud/f/42",
        "https://other.example:8443/cloud/f/42",
        "https://user@nc.example:8443/cloud/f/42",
        "http://nc.example:8443/cloud/f/42",
    ] {
        assert!(!instance.is_browser_url(raw) && !instance.is_sharing_url(raw));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_root_watch_wakes_mounted_feed_and_active_listing_refreshes() {
    let f = Fixture::new().await;
    let (session, engine) = f.mount().await;
    let group = f.account.mount_path.join("Group");
    assert!(
        tokio::fs::read_dir(&group)
            .await
            .unwrap()
            .next_entry()
            .await
            .unwrap()
            .is_none()
    );
    // Allow connected() catch-up to settle. Feed timestamps have one-second resolution.
    sleep(Duration::from_millis(500)).await;
    let baseline = engine.health().await.remove(0);
    sleep(Duration::from_millis(1100)).await;
    let steady = engine.health().await.remove(0);
    let watch =
        steady.notifications == NotificationState::Connected && f.dav.lock().unwrap().polls >= 4;
    if !watch {
        session.shutdown().await.unwrap();
        panic!("mounted root watch did not connect");
    }
    assert_eq!(steady.last_success, baseline.last_success);
    {
        let mut dav = f.dav.lock().unwrap();
        dav.items.insert(
            "Group/new".into(),
            Item {
                id: 91,
                rev: 1,
                data: Some("remote".into()),
            },
        );
        dav.items.get_mut("").unwrap().rev += 1;
    }
    let awake = timeout(Duration::from_millis(950), async {
        while engine.health().await[0].last_success == baseline.last_success {
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await;
    let listed = timeout(WAIT, async {
        while tokio::fs::metadata(group.join("new")).await.is_err() {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    session.shutdown().await.unwrap();
    assert!(awake.is_ok(), "feed slept through a changed root ETag");
    assert!(listed.is_ok(), "active directory did not refresh");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_group_and_share_writes_use_conditional_requests() {
    use MutationState::Applied;
    use UploadState::Uploaded;
    let f = Fixture::new().await;
    let (session, _) = f.mount().await;
    let root = &f.account.mount_path;
    tokio::fs::create_dir(root.join("Shared/Sub"))
        .await
        .unwrap();
    mutations(&session, &[Applied]).await;
    let file = root.join("Group/new");
    tokio::fs::write(&file, b"first").await.unwrap();
    uploads(&session, &[Uploaded]).await;
    tokio::fs::write(&file, b"second").await.unwrap();
    uploads(&session, &[Uploaded, Uploaded]).await;
    let renamed = root.join("Group/renamed");
    tokio::fs::rename(file, &renamed).await.unwrap();
    mutations(&session, &[Applied, Applied]).await;
    tokio::fs::rename(renamed, root.join("Shared/Sub/renamed"))
        .await
        .unwrap();
    mutations(&session, &[Applied, Applied, Applied]).await;
    session.shutdown().await.unwrap();
    let dav = f.dav.lock().unwrap();
    assert!(dav.requested_permissions);
    assert_eq!(dav.writes, 5);
    assert!(dav.items["Shared/Sub/renamed"].data.as_deref() == Some("second"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_read_only_share_vetoes_occupied_rename_before_journaling() {
    let f = Fixture::new().await;
    let (session, _) = f.mount().await;
    let root = &f.account.mount_path;
    let result = tokio::fs::rename(root.join("draft"), root.join("ReadOnly/locked")).await;
    let uploads = session.uploads(0, 10).await.unwrap();
    let mutations = session.mutations(0, 10).await.unwrap();
    session.shutdown().await.unwrap();
    assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EACCES));
    assert!(uploads.is_empty() && mutations.is_empty());
    assert_eq!(f.dav.lock().unwrap().writes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_read_only_share_vetoes_writable_open() {
    let f = Fixture::new().await;
    let (session, _) = f.mount().await;
    let result = tokio::fs::OpenOptions::new()
        .write(true)
        .open(f.account.mount_path.join("ReadOnly/locked"))
        .await;
    let error = result.err().and_then(|e| e.raw_os_error());
    session.shutdown().await.unwrap();
    assert_eq!(error, Some(libc::EACCES));
    assert_eq!(f.dav.lock().unwrap().writes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires kernel FUSE"]
async fn real_rename_only_file_refuses_content_before_staging_but_allows_rename() {
    let f = Fixture::new().await;
    f.dav.lock().unwrap().items.insert(
        "rename-only".into(),
        Item {
            id: 7,
            rev: 1,
            data: Some("test".into()),
        },
    );
    let (session, _) = f.mount().await;
    let file = f.account.mount_path.join("rename-only");
    let mut errors = Vec::new();
    for truncate in [false, true] {
        let result = tokio::fs::OpenOptions::new()
            .write(true)
            .truncate(truncate)
            .open(&file)
            .await;
        errors.push(result.err().and_then(|e| e.raw_os_error()));
    }
    let staged = session.uploads(0, 10).await.unwrap();
    if errors == [Some(libc::EACCES); 2] {
        tokio::fs::rename(file, f.account.mount_path.join("renamed"))
            .await
            .unwrap();
        mutations(&session, &[MutationState::Applied]).await;
    }
    session.shutdown().await.unwrap();
    assert_eq!(errors, [Some(libc::EACCES); 2]);
    assert!(staged.is_empty());
    let dav = f.dav.lock().unwrap();
    assert_eq!(dav.writes, 1);
    assert_eq!(dav.items["renamed"].data.as_deref(), Some("test"));
}
