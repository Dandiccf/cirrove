//! Exercise the official executable and manifest through the host's normal HTTPS path.
//! Only the test process and its sandboxed children trust the ephemeral loopback certificate.
#![allow(clippy::unwrap_used)]
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::*;
use cirrove_plugin_host::{protocol::SealedPluginSecrets, *};
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    filesystem::CloudFs,
    journal::{MutationState, UploadJournal, UploadRecord, UploadState},
    writable::WritableSession,
};
use cirrove_webdav::{MANIFEST, PLUGIN_PROVIDER_ID};
use secrecy::SecretString;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::{FileExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use tokio_rustls::rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};

const BIN: &str = "cirrove-provider-webdav";
const POLICY: SandboxPolicy = SandboxPolicy::AutoPreferBubblewrap;
const ACCOUNT: &str = "00000000-0000-4000-8000-000000000005";
const ROOT: &str = "/dav/My%20Docs/";
const BLOCK: usize = 4 << 20;
const NESTED: &str = "dir/nested/data.bin";

// Cargo only sets CARGO_BIN_EXE for binaries of the package under test. Ask
// Cargo for this checkout's current sibling artifact, even for service-only runs.
fn executable() -> Result<PathBuf> {
    let output = Command::new(env!("CARGO"))
        .args([
            "build",
            "--locked",
            "-p",
            "cirrove-webdav",
            "--bin",
            BIN,
            "--message-format=json",
        ])
        .stderr(std::process::Stdio::inherit())
        .output()?;
    ensure!(output.status.success(), "WebDAV build failed");
    for line in output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
    {
        let msg: serde_json::Value = serde_json::from_slice(line)?;
        if msg["target"]["name"] == BIN
            && let Some(path) = msg["executable"].as_str()
        {
            return Ok(path.into());
        }
    }
    anyhow::bail!("missing WebDAV executable")
}

// Re-exec just this case to avoid changing process-global TLS settings in a
// multi-threaded harness. Bubblewrap sees /plugin, the fallback sees the host path.
fn in_fixture(case: &str) -> Result<Option<tempfile::TempDir>> {
    const CHILD: &str = "CIRROVE_WEBDAV_TEST_BINARY";
    if let Some(binary) = std::env::var_os(CHILD) {
        let bundle = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(std::env::current_dir()?)?;
        let dir = bundle.path();
        fs::write(dir.join("manifest.json"), MANIFEST)?;
        fs::set_permissions(dir.join("manifest.json"), fs::Permissions::from_mode(0o600))?;
        fs::copy(binary, dir.join(BIN))?;
        fs::set_permissions(dir.join(BIN), fs::Permissions::from_mode(0o755))?;
        fs::create_dir(dir.join("ca"))?;
        fs::copy(
            std::env::var_os("SSL_CERT_FILE").unwrap(),
            dir.join("ca/root.pem"),
        )?;
        return Ok(Some(bundle));
    }
    let tls = tempfile::tempdir()?;
    let cert = tls.path().join("cert.pem");
    let status = Command::new("openssl")
        .current_dir(tls.path())
        .args([
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-nodes",
            "-subj",
            "/CN=loopback",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-keyout",
            "key.pem",
            "-out",
            "cert.pem",
        ])
        .output()?;
    ensure!(
        status.status.success(),
        "loopback certificate generation failed"
    );
    let result = Command::new(std::env::current_exe()?)
        .args(["--exact", case, "--include-ignored", "--nocapture"])
        .env(CHILD, executable()?)
        .env("SSL_CERT_FILE", cert)
        .env("SSL_CERT_DIR", "/plugin/ca")
        .env("HOME", tls.path())
        .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
        .status()?;
    ensure!(result.success(), "isolated {case} failed");
    Ok(None)
}

// Adapted from cirrove-webdav/tests/common. Its process launcher depends on
// CARGO_BIN_EXE, and these tests need a stateful DAV tree across host RPCs.
struct Request {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}
impl Request {
    fn read(stream: &mut impl Read) -> Self {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap().into();
        let path = parts.next().unwrap().into();
        let mut headers = BTreeMap::new();
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            let (key, value) = line.trim().split_once(':').unwrap();
            assert!(
                headers
                    .insert(key.to_ascii_lowercase(), value.trim().to_owned())
                    .is_none()
            );
        }
        let mut body = vec![
            0;
            headers
                .get("content-length")
                .map_or(0, |v| v.parse().unwrap())
        ];
        reader.read_exact(&mut body).unwrap();
        // Check the exact credentials, including absence of the verifier's extra field.
        assert!(
            headers
                .get("authorization")
                .is_some_and(|v| v == "Basic dXNlcjpmaXh0dXJl")
        );
        Self {
            method,
            path,
            headers,
            body,
        }
    }
}
struct Reply(u16, String, Vec<u8>);
fn status(code: u16) -> Reply {
    Reply(code, String::new(), b"never-forward-this".to_vec())
}
fn entry(path: &str, tag: &str, size: usize) -> String {
    let kind = if path.is_empty() || path.ends_with('/') {
        "<x:collection/>"
    } else {
        ""
    };
    format!(
        r#"<x:response><x:href>{ROOT}{path}</x:href><x:propstat><x:prop>
    <x:resourcetype>{kind}</x:resourcetype><x:getetag>{tag}</x:getetag>
    <x:getcontentlength>{size}</x:getcontentlength><x:getlastmodified>Wed, 21 Oct 2015 07:28:00 GMT</x:getlastmodified>
    </x:prop><x:status>HTTP/1.1 200 OK</x:status></x:propstat></x:response>"#
    )
}
fn multi(entries: String) -> Reply {
    Reply(
        207,
        String::new(),
        format!(r#"<x:multistatus xmlns:x="DAV:">{entries}</x:multistatus>"#).into_bytes(),
    )
}

#[derive(Default)]
struct Dav {
    // Relative hrefs, with a trailing slash for collections.
    objects: BTreeMap<String, (String, Vec<u8>)>,
    ranges: Vec<(String, usize, usize)>,
    writes: Vec<(String, String)>,
    conflicts: usize,
}

impl Dav {
    fn new() -> Self {
        let mut data = vec![0x5a; BLOCK + 8192];
        data[BLOCK..].fill(0xc3);
        let mut dav = Self::default();
        for (path, body) in [
            ("", vec![]),
            ("dir/", vec![]),
            ("dir/nested/", vec![]),
            ("file.txt", b"original".to_vec()),
            (NESTED, data),
        ] {
            dav.objects
                .insert(path.into(), ("\"initial\"".into(), body));
        }
        dav
    }

    fn handle(&mut self, req: Request) -> Reply {
        let path = req.path.strip_prefix(ROOT).expect("outside DAV root");
        let headers = &req.headers;
        if req.method == "PROPFIND" {
            let Some((tag, body)) = self.objects.get(path) else {
                return status(404);
            };
            let mut xml = entry(path, tag, body.len());
            match headers["depth"].as_str() {
                "0" => (),
                "1" => {
                    for (key, (tag, body)) in &self.objects {
                        if let Some(child) = key.strip_prefix(path)
                            && !child.is_empty()
                            && !child.trim_end_matches('/').contains('/')
                        {
                            xml.push_str(&entry(key, tag, body.len()));
                        }
                    }
                }
                _ => panic!("unexpected DAV depth"),
            }
            return multi(xml);
        }
        if req.method == "GET" {
            let (tag, body) = &self.objects[path];
            assert_eq!(&headers["if-match"], tag);
            let (start, end) = headers["range"]
                .strip_prefix("bytes=")
                .unwrap()
                .split_once('-')
                .unwrap();
            let start: usize = start.parse().unwrap();
            let end: usize = end.parse().unwrap();
            self.ranges.push((path.into(), start, end));
            return Reply(
                206,
                format!(
                    "ETag: {tag}\r\nContent-Range: bytes {start}-{end}/{}\r\n",
                    body.len()
                ),
                body[start..=end].to_vec(),
            );
        }

        self.writes.push((req.method.clone(), path.into()));
        match req.method.as_str() {
            "PUT" | "MKCOL" => {
                let exists = self.objects.contains_key(path);
                if exists {
                    assert_eq!(req.method, "PUT");
                    assert!(!headers.contains_key("if-none-match"));
                    assert_eq!(headers["if-match"], self.objects[path].0);
                    // Race the conditional PUT with an independent writer
                    // after any preflight reads, before evaluating If-Match.
                    if path == "file.txt" {
                        self.objects.insert(
                            path.into(),
                            ("\"external\"".into(), b"other writer".to_vec()),
                        );
                    }
                    if headers["if-match"] != self.objects[path].0 {
                        self.conflicts += 1;
                        return status(412);
                    }
                } else {
                    assert_eq!(headers["if-none-match"], "*");
                    assert!(!headers.contains_key("if-match"));
                }
                assert_eq!(path.ends_with('/'), req.method == "MKCOL");
                let tag = format!("\"v{}\"", self.writes.len());
                self.objects.insert(path.into(), (tag.clone(), req.body));
                Reply(
                    if exists { 204 } else { 201 },
                    format!("ETag: {tag}\r\n"),
                    vec![],
                )
            }
            "DELETE" => {
                assert_eq!(headers["if-match"], self.objects[path].0);
                assert!(!path.ends_with('/'), "collection DELETE is recursive");
                self.objects.remove(path);
                Reply(204, String::new(), vec![])
            }
            _ => panic!("unexpected WebDAV method"),
        }
    }
}

struct Server {
    address: std::net::SocketAddr,
    dav: Arc<Mutex<Dav>>,
    worker: Option<thread::JoinHandle<()>>,
    stop: CancellationToken,
}
impl Server {
    fn start() -> Result<Self> {
        let pem = PathBuf::from(std::env::var_os("SSL_CERT_FILE").unwrap());
        let tls = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from_pem_file(&pem)?],
                    PrivateKeyDer::from_pem_file(pem.with_file_name("key.pem"))?,
                )?,
        );
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let dav = Arc::new(Mutex::new(Dav::new()));
        let stop = CancellationToken::new();
        let worker = thread::spawn({
            let dav = dav.clone();
            let stop = stop.clone();
            move || loop {
                let (socket, _) = listener.accept().unwrap();
                if stop.is_cancelled() {
                    break;
                }
                socket
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut stream =
                    StreamOwned::new(ServerConnection::new(tls.clone()).unwrap(), socket);
                let req = Request::read(&mut stream);
                let Reply(code, headers, body) = dav.lock().unwrap().handle(req);
                write!(
                    stream,
                    "HTTP/1.1 {code} Test\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n",
                    body.len()
                ).unwrap();
                stream.write_all(&body).unwrap();
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        });
        Ok(Self {
            address,
            dav,
            worker: Some(worker),
            stop,
        })
    }
    fn account(&self, write_enabled: bool) -> PluginAccount {
        PluginAccount {
            scope: Scope {
                account: ACCOUNT.into(),
                provider: PLUGIN_PROVIDER_ID.into(),
                collection: "webdav".into(),
            },
            config: BTreeMap::from([
                ("endpoint".into(), format!("https://{}/dav/", self.address)),
                ("username".into(), "user".into()),
                ("root_path".into(), "My Docs".into()),
            ]),
            secrets: SealedPluginSecrets(BTreeMap::from([("password".into(), "fixture".into())])),
            write_enabled,
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.cancel();
        drop(TcpStream::connect(self.address));
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.expect("WebDAV fixture failed");
        }
    }
}

fn assert_pin_rejects_tampering(entry: RegistryEntry) -> Result<()> {
    // Append only to the fixture copy. The ELF image is still executable,
    // so refusal must come from the enrolled digest, before any spawn.
    fs::OpenOptions::new()
        .append(true)
        .open(&entry.executable_path)?
        .write_all(&[0])?;
    let err = TrustedPlugin::from_entry(entry)
        .err()
        .context("accepted tampered executable")?;
    assert_eq!(err.to_string(), "plugin integrity check failed");
    Ok(())
}

#[tokio::test]
async fn certify_webdav_plugin() -> Result<()> {
    let Some(bundle) = in_fixture("certify_webdav_plugin")? else {
        return Ok(());
    };
    let server = Server::start()?;
    let account = server.account(false);
    let plugin = TrustedPlugin::for_verification(bundle.path())?;
    let entry = plugin.entry().clone();
    let report = plugin
        .verify_conformance(VerifyOptions {
            policy: POLICY,
            config: account.config,
            secrets: account.secrets,
            ..Default::default()
        })
        .await?;
    assert_eq!(report.provider_id, "ext.cirrove.webdav");
    assert_eq!(
        report.checks,
        [
            "manifest schema",
            "protocol version",
            "external provider identity",
            "executable containment",
            "owner and mode",
            "SHA-256 pin",
            match report.isolation {
                Isolation::Bubblewrap => "bubblewrap startup",
                Isolation::EnvironmentOnly => "environment-only startup",
            },
            "pre-handshake rejection",
            "version mismatch rejection",
            "handshake identity",
            "negotiated version",
            "malformed credential rejection",
            "verified account",
            "unique collection identities",
            "collection URL origins",
            "root identity",
            "missing item error",
            "change identity",
            "bounded changes pagination",
            "child identity",
            "parent binding",
            "bounded directory pagination",
            "browser origin",
            "origin allowlist",
            "response correlation",
            "bounded cancellation",
            "clean shutdown",
            "stderr and error canary",
            "oversized header",
            "oversized payload",
            "malformed JSON",
            "truncated header length",
            "truncated header",
        ]
    );
    assert!(server.dav.lock().unwrap().writes.is_empty());
    eprintln!(
        "{} WebDAV checks passed with {:?}",
        report.checks.len(),
        report.isolation
    );
    assert_pin_rejects_tampering(entry)
}

#[derive(Default)]
struct Vault(Mutex<BTreeMap<String, SecretString>>);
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
async fn connect(
    server: &Server,
    plugin: TrustedPlugin,
    mount: &Path,
    access: AccessMode,
) -> Result<(Arc<RemotePluginProvider>, Account)> {
    let account = server.account(access == AccessMode::ReadWrite);
    let config = account.config.clone();
    let provider = Arc::new(RemotePluginProvider::connect(plugin, account, POLICY).await?);
    let (verified, _) = provider.verify_account(&CancellationToken::new()).await?;
    let choice = &verified.collections[0];
    assert_eq!(choice.collection.id, "webdav");
    assert_eq!(choice.root_id, "root");
    let settings = Account {
        id: ACCOUNT.into(),
        label: "WebDAV fixture".into(),
        registration: AppRegistration::Plugin {
            provider_id: PLUGIN_PROVIDER_ID.into(),
            display_name: "WebDAV storage".into(),
            config,
        },
        identity: Identity {
            tenant_id: "00000000-0000-4000-8000-000000000003".into(),
            subject: "fixture".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "fixture".into(),
            display_name: "fixture".into(),
        },
        credential_id: "00000000-0000-4000-8000-000000000004".into(),
        access,
        drive: choice.collection.clone(),
        root_id: choice.root_id.clone(),
        mount_path: mount.into(),
        enabled: false,
        poll_seconds: 3600,
        cache_bytes: 64 * 1024 * 1024,
    };
    Ok((provider, settings))
}

async fn ready(engine: &Engine) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if engine.health().await.iter().any(|f| f.state == "ready") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    Ok(())
}

async fn wait_upload(
    session: &WritableSession,
    after: u64,
    expected: UploadState,
) -> Result<UploadRecord> {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(row) = session.uploads(after, 1).await?.pop()
                && matches!(
                    row.state,
                    UploadState::Uploaded | UploadState::Conflict | UploadState::Failed
                )
            {
                assert_eq!(row.state, expected);
                return Ok(row);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

// Restrict process inspection to descendants of this single-case harness. The
// verified image is a direct child or sits below bubblewrap's PID namespace init.
fn plugin_pid() -> Result<u32> {
    let mut pending = vec![std::process::id()];
    let mut matches = Vec::new();
    while let Some(parent) = pending.pop() {
        for task in fs::read_dir(format!("/proc/{parent}/task"))? {
            let Ok(children) = fs::read_to_string(task?.path().join("children")) else {
                continue;
            };
            for id in children.split_ascii_whitespace() {
                let pid: u32 = id.parse()?;
                let Ok(exe) = fs::read_link(format!("/proc/{pid}/exe")) else {
                    continue;
                };
                match exe.file_name().and_then(|s| s.to_str()) {
                    Some("bwrap") => pending.push(pid),
                    Some("verified" | BIN) => {
                        let env = fs::read(format!("/proc/{pid}/environ"))?;
                        assert!(!env.split(|b| *b == 0).any(|s| s.starts_with(b"HOME=")
                            || s.starts_with(b"DBUS_SESSION_BUS_ADDRESS=")));
                        matches.push(pid);
                    }
                    _ => {}
                }
            }
        }
    }
    ensure!(matches.len() == 1, "expected one supervised plugin");
    Ok(matches[0])
}

async fn wait_mutations(session: &WritableSession, count: usize) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let rows = session.mutations(0, 100).await?;
            for row in &rows {
                ensure!(
                    matches!(
                        row.state,
                        MutationState::Pending | MutationState::Applying | MutationState::Applied
                    ),
                    "mutation ended in {:?}",
                    row.state
                );
            }
            if rows.len() == count && rows.iter().all(|r| r.state == MutationState::Applied) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

async fn read_only(plugin: TrustedPlugin, path: &Path, state: &Path) -> Result<()> {
    let server = Server::start()?;
    let (provider, config) = connect(&server, plugin, path, AccessMode::ReadOnly).await?;
    let engine = Engine::new(config, provider.clone(), state.join("read")).await?;
    engine.start().await?;
    ready(&engine).await?;
    let scope = engine.scope("webdav");
    let mount = CloudFs::new(engine.clone())?.mount(path)?;
    let cancel = CancellationToken::new();
    let file = provider
        .node(&scope, &format!("file:{NESTED}"), &cancel)
        .await?;
    let data = server.dav.lock().unwrap().objects[NESTED].1.clone();
    let p = path.to_owned();
    tokio::task::spawn_blocking(move || -> Result<()> {
        for (dir, name) in [("", "dir"), ("dir", "nested"), ("dir/nested", "data.bin")] {
            assert!(fs::read_dir(p.join(dir))?.any(|e| e.unwrap().file_name() == name));
        }
        let mut bytes = [0; 16];
        fs::File::open(p.join(NESTED))?.read_exact_at(&mut bytes, BLOCK as u64 - 8)?;
        assert_eq!(&bytes[..8], &[0x5a; 8]);
        assert_eq!(&bytes[8..], &[0xc3; 8]);
        assert_eq!(
            fs::write(p.join("denied"), "no")
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EROFS)
        );
        Ok(())
    })
    .await??;
    // Materialisation reads through the service cache independently of Linux's page cache.
    let mut ranges = server.dav.lock().unwrap().ranges.clone();
    ranges.sort();
    assert_eq!(
        ranges,
        [
            (NESTED.into(), 0, BLOCK - 1),
            (NESTED.into(), BLOCK, data.len() - 1)
        ]
    );
    assert!(
        engine
            .pin(scope.clone(), file.id.clone(), false, file.size)
            .await?
            .is_ok()
    );
    assert_eq!(engine.materialise_pin(&scope, &file).await?, 2);
    let pins = engine.pin_status().await?;
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].item, file.id);
    assert_eq!(pins[0].blocks, 2);
    assert_eq!(server.dav.lock().unwrap().ranges.len(), 2);
    tokio::task::spawn_blocking(move || mount.umount_and_join()).await??;
    // Join the listener and discard kernel pages before testing offline access.
    drop(server);
    assert!(matches!(
        provider.read_range(&scope, &file, 0, 1, &cancel).await,
        Err(ProviderError::Unavailable)
    ));
    let mount = CloudFs::new(engine.clone())?.mount(path)?;
    assert!(tokio::fs::read(path.join(NESTED)).await? == data);
    tokio::task::spawn_blocking(move || mount.umount_and_join()).await??;
    engine.stop().await;
    provider.shutdown().await;
    Ok(())
}

async fn refused_operations(
    path: PathBuf,
    session: &WritableSession,
    server: &Server,
) -> Result<()> {
    tokio::task::spawn_blocking(move || -> Result<()> {
        for (from, to) in [
            ("file.txt", "renamed.txt"),
            ("file.txt", "dir/file.txt"),
            ("dir", "renamed"),
            ("dir/nested", "nested"),
        ] {
            assert_eq!(
                fs::rename(path.join(from), path.join(to))
                    .unwrap_err()
                    .raw_os_error(),
                Some(libc::EOPNOTSUPP)
            );
            assert!(path.join(from).try_exists()?);
            assert!(!path.join(to).try_exists()?);
        }
        assert_eq!(
            fs::remove_dir(path.join("dir/nested"))
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ENOTEMPTY)
        );
        Ok(())
    })
    .await??;
    assert!(session.uploads(0, 100).await?.is_empty());
    assert!(session.mutations(0, 100).await?.is_empty());
    assert!(server.dav.lock().unwrap().writes.is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_webdav_plugin_mount() -> Result<()> {
    let Some(bundle) = in_fixture("real_webdav_plugin_mount")? else {
        return Ok(());
    };
    let entry = RegistryEntry::enroll(bundle.path())?;
    let plugin = TrustedPlugin::from_entry(entry.clone())?;
    let state = tempfile::tempdir()?;
    // Never let TempDir recursively clean a mount, even on failure.
    let path = tempfile::Builder::new()
        .prefix("cirrove-webdav-mount-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?
        .keep();
    read_only(plugin.clone(), &path, state.path()).await?;

    let server = Server::start()?;
    let (provider, config) = connect(&server, plugin, &path, AccessMode::ReadWrite).await?;
    let journal = Arc::new(Mutex::new(UploadJournal::open(
        &state.path().join("journal"),
        &config.id,
        config.cache_bytes,
    )?));
    let engine = Engine::new(config, provider.clone(), state.path().join("write")).await?;
    let session = WritableSession::mount(
        engine.clone(),
        journal.clone(),
        provider.clone(),
        Arc::new(Vault::default()),
    )
    .await?;
    ready(&engine).await?;
    refused_operations(path.clone(), &session, &server).await?;
    let dav = &server.dav;
    let new = path.join("new.txt");
    tokio::fs::write(&new, b"created").await?;
    let created = wait_upload(&session, 0, UploadState::Uploaded).await?;
    let remote = created.remote.context("missing create receipt")?;
    assert_eq!(remote.id, "file:new.txt");
    assert_eq!(remote.etag.as_deref(), Some("\"v1\""));
    let cancel = CancellationToken::new();
    assert!(
        provider
            .read_range(&created.scope, &remote, 0, 7, &cancel)
            .await?
            == b"created"
    );
    assert!(tokio::fs::read(&new).await? == b"created");

    tokio::fs::write(&new, b"edited").await?;
    let edited = wait_upload(&session, created.sequence, UploadState::Uploaded).await?;
    let replaced = edited.remote.context("missing replacement receipt")?;
    assert_eq!(replaced.id, remote.id);
    assert_eq!(replaced.etag.as_deref(), Some("\"v2\""));
    assert!(dav.lock().unwrap().objects["new.txt"].1 == b"edited");

    tokio::fs::write(path.join("file.txt"), b"recover me").await?;
    let conflict = wait_upload(&session, edited.sequence, UploadState::Conflict).await?;
    assert_eq!(dav.lock().unwrap().conflicts, 1);
    assert!(dav.lock().unwrap().objects["file.txt"].1 == b"other writer");
    let export = state.path().join("export-save");
    let source = journal.lock().unwrap().local_export_source(conflict.id)?;
    source.copy_to(&export, &cancel, |_| {})?;
    assert!(fs::read(export)? == b"recover me");

    tokio::fs::create_dir(path.join("empty")).await?;
    wait_mutations(&session, 1).await?;
    assert!(dav.lock().unwrap().objects["empty/"].1.is_empty());
    // The local projection may still be settling the acknowledged mkdir.
    let removal = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match tokio::fs::remove_dir(path.join("empty")).await {
                Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                result => return result,
            }
        }
    })
    .await?;
    assert_eq!(removal.unwrap_err().raw_os_error(), Some(libc::EOPNOTSUPP));
    assert!(dav.lock().unwrap().objects.contains_key("empty/"));
    tokio::fs::remove_file(path.join("new.txt")).await?;
    wait_mutations(&session, 2).await?;
    assert!(!dav.lock().unwrap().objects.contains_key("new.txt"));

    let pid = plugin_pid()?;
    ensure!(
        Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()?
            .success()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while Path::new(&format!("/proc/{pid}")).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    // The writable engine uses a different, cold cache from the read-only one.
    let reads = dav.lock().unwrap().ranges.len();
    let data = tokio::fs::read(path.join(NESTED)).await?;
    assert!(data == dav.lock().unwrap().objects[NESTED].1);
    assert_eq!(dav.lock().unwrap().ranges.len(), reads + 2);
    assert_ne!(plugin_pid()?, pid);
    tokio::fs::write(path.join("after.txt"), b"respawned").await?;
    wait_upload(&session, conflict.sequence, UploadState::Uploaded).await?;
    assert!(dav.lock().unwrap().objects["after.txt"].1 == b"respawned");
    session.shutdown().await?;
    provider.shutdown().await;
    fs::remove_dir(path)?;
    assert_eq!(
        dav.lock().unwrap().writes,
        [
            ("PUT", "new.txt"),
            ("PUT", "new.txt"),
            ("PUT", "file.txt"),
            ("MKCOL", "empty/"),
            ("DELETE", "new.txt"),
            ("PUT", "after.txt")
        ]
        .map(|(method, path)| (method.to_owned(), path.to_owned()))
    );
    assert_pin_rejects_tampering(entry)
}
