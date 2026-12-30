//! Exercise the official executable and manifest through the host's normal HTTPS path.
//! Only the test process and its sandboxed children trust the ephemeral loopback certificate.
#![allow(clippy::unwrap_used)]
#[path = "../../cirrove-s3/tests/common/http.rs"]
mod http;

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::*;
use cirrove_plugin_host::{protocol::SealedPluginSecrets, *};
use cirrove_s3::{MANIFEST, PLUGIN_PROVIDER_ID};
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    filesystem::CloudFs,
    journal::{MutationState, UploadJournal, UploadState},
    writable::WritableSession,
};
use http::{Reply, Request, entry};
use secrecy::SecretString;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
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
    crypto::{aws_lc_rs, tls13::OkmBlock},
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};

const BIN: &str = "cirrove-provider-s3";
const CANARY: &str = "synthetic-only";
const POLICY: SandboxPolicy = SandboxPolicy::AutoPreferBubblewrap;

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256
        .tls13()
        .unwrap()
        .hkdf_provider
        .hmac_sign(&OkmBlock::new(key), data)
        .as_ref()
        .to_vec()
}

// Cargo only sets CARGO_BIN_EXE for binaries of the package under test. Ask
// Cargo for this checkout's current sibling artifact, even for service-only runs.
fn executable() -> Result<PathBuf> {
    let output = Command::new(env!("CARGO"))
        .args([
            "build",
            "--locked",
            "-p",
            "cirrove-s3",
            "--bin",
            BIN,
            "--message-format=json",
        ])
        .stderr(std::process::Stdio::inherit())
        .output()?;
    ensure!(output.status.success(), "S3 build failed");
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
    anyhow::bail!("missing S3 executable")
}

// Re-exec just this case to avoid changing process-global TLS settings in a
// multi-threaded harness. Bubblewrap sees /plugin, the fallback sees the host path.
fn in_fixture(case: &str) -> Result<Option<tempfile::TempDir>> {
    const CHILD: &str = "CIRROVE_S3_TEST_BINARY";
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

#[derive(Default)]
struct Bucket {
    objects: BTreeMap<String, (String, Vec<u8>)>,
    lists: usize,
    ranges: Vec<(String, usize, usize)>,
    reads: usize,
    offline: bool,
    compete: bool,
    conflicts: usize,
    parts: Option<Vec<Vec<u8>>>,
}

impl Bucket {
    fn list(&mut self, req: &Request) -> Reply {
        if self.lists == 0 {
            // Inspect the actual process while its first signed request is blocked.
            plugin_pid().expect("sandboxed plugin with a cleared environment");
        }
        self.lists += 1;
        let url = reqwest::Url::parse(&format!("https://localhost{}", req.target)).unwrap();
        let args: BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(args["list-type"], "2");
        let prefix = args["prefix"].strip_prefix("base/").unwrap();
        let mut entries = BTreeMap::new();
        for (key, (tag, data)) in &self.objects {
            let Some(rest) = key.strip_prefix(prefix) else {
                continue;
            };
            if args.contains_key("delimiter")
                && let Some((folder, _)) = rest.split_once('/')
            {
                let name = format!("{prefix}{folder}/");
                entries.insert(
                    name.clone(),
                    format!("<CommonPrefixes><Prefix>base/{name}</Prefix></CommonPrefixes>"),
                );
            } else {
                entries.insert(key.clone(), entry(key, data.len(), tag));
            }
        }
        let limit = args["max-keys"].parse().unwrap();
        // Force both Changes and Children to round-trip an opaque continuation.
        if prefix.is_empty() && limit == 100 && entries.len() > 1 {
            let (_, first) = entries.pop_first().unwrap();
            if let Some(token) = args.get("continuation-token") {
                assert!(token == "next+/=");
            } else {
                return Reply::ok(format!(
                    "<ListBucketResult>{first}<IsTruncated>true</IsTruncated>\
                     <NextContinuationToken>next+/=</NextContinuationToken></ListBucketResult>"
                ));
            }
        }
        Reply::list(&entries.into_values().take(limit).collect::<String>())
    }
    fn handle(&mut self, req: Request) -> Reply {
        if req.target.starts_with("/bucket/?") {
            assert_eq!(req.method, "GET");
            return self.list(&req);
        }
        let (path, query) = req.target.split_once('?').unwrap_or((&req.target, ""));
        let key = path
            .strip_prefix("/bucket/base/")
            .expect("object under prefix");
        let h = &req.headers;
        match (req.method.as_str(), query) {
            ("HEAD", "") => self.objects.get(key).map_or_else(
                || Reply::status(404),
                |(tag, data)| Reply::head(data.len(), tag),
            ),
            ("GET", "") => {
                self.reads += 1;
                if self.offline {
                    return Reply::status(503);
                }
                let (tag, data) = &self.objects[key];
                assert_eq!(h["if-match"], format!("\"{tag}\""));
                let (start, end) = h["range"]
                    .strip_prefix("bytes=")
                    .unwrap()
                    .split_once('-')
                    .unwrap();
                let start: usize = start.parse().unwrap();
                let end: usize = end.parse().unwrap();
                self.ranges.push((key.into(), start, end));
                Reply {
                    status: 206,
                    headers: format!(
                        "ETag: \"{tag}\"\r\nContent-Range: bytes {start}-{end}/{}\r\n",
                        data.len()
                    ),
                    body: data[start..=end].to_vec(),
                }
            }
            ("PUT", "") => {
                // Commit the competing edit *after* Cirrove has chosen its validator.
                if key == "file.txt" && self.compete {
                    self.compete = false;
                    self.objects
                        .insert(key.into(), ("remote".into(), b"other writer".to_vec()));
                }
                if let Some((tag, _)) = self.objects.get(key) {
                    assert!(!h.contains_key("if-none-match"));
                    if h["if-match"] != format!("\"{tag}\"") {
                        assert_eq!(h["if-match"], "\"updated\"");
                        self.conflicts += 1;
                        return Reply::status(412);
                    }
                } else {
                    assert_eq!(h["if-none-match"], "*");
                    assert!(!h.contains_key("if-match"));
                }
                self.objects
                    .insert(key.into(), ("updated".into(), req.body));
                Reply::tag("updated")
            }
            ("DELETE", "") => {
                let (tag, _) = &self.objects[key];
                assert_eq!(h["if-match"], format!("\"{tag}\""));
                self.objects.remove(key);
                Reply {
                    status: 204,
                    ..Reply::ok("")
                }
            }
            ("POST", "uploads=") => {
                req.expect("POST", "/bucket/base/big.bin?uploads=");
                assert!(self.parts.is_none());
                self.parts = Some(vec![]);
                Reply::ok(
                    "<InitiateMultipartUploadResult><Bucket>bucket</Bucket><Key>base/big.bin</Key><UploadId>fixture</UploadId></InitiateMultipartUploadResult>",
                )
            }
            ("PUT", _) => {
                let parts = self.parts.as_mut().unwrap();
                let part = parts.len() + 1;
                req.expect(
                    "PUT",
                    &format!("/bucket/base/big.bin?partNumber={part}&uploadId=fixture"),
                );
                assert_eq!(req.body.len(), if part == 1 { 8 << 20 } else { 1 << 20 });
                parts.push(req.body);
                Reply::tag(&format!("part{part}"))
            }
            ("POST", "uploadId=fixture") => {
                assert_eq!(key, "big.bin");
                assert_eq!(h["if-none-match"], "*");
                let parts = self.parts.take().unwrap();
                assert_eq!(parts.len(), 2);
                let expected = concat!(
                    "<CompleteMultipartUpload>",
                    r#"<Part><PartNumber>1</PartNumber><ETag>"part1"</ETag></Part>"#,
                    r#"<Part><PartNumber>2</PartNumber><ETag>"part2"</ETag></Part>"#,
                    "</CompleteMultipartUpload>",
                );
                assert!(req.body == expected.as_bytes());
                assert!(
                    self.objects
                        .insert(key.into(), ("multipart".into(), parts.concat()))
                        .is_none()
                );
                Reply::ok(
                    r#"<CompleteMultipartUploadResult><Bucket>bucket</Bucket><Key>base/big.bin</Key><ETag>"multipart"</ETag></CompleteMultipartUploadResult>"#,
                )
            }
            _ => panic!("unexpected object request"),
        }
    }
}

struct Server {
    address: std::net::SocketAddr,
    bucket: Arc<Mutex<Bucket>>,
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
        let mut state = Bucket::default();
        for key in ["file.txt", "dir/nested/data.bin"] {
            state
                .objects
                .insert(key.into(), ("v1".into(), b"original".to_vec()));
        }
        let bucket = Arc::new(Mutex::new(state));
        let stop = CancellationToken::new();
        let worker = thread::spawn({
            let bucket = bucket.clone();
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
                req.verify(&address.to_string());
                let head = req.method == "HEAD";
                let reply = bucket.lock().unwrap().handle(req);
                reply.send(&mut stream, head);
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        });
        Ok(Self {
            address,
            bucket,
            worker: Some(worker),
            stop,
        })
    }
    fn account(&self, write_enabled: bool) -> PluginAccount {
        PluginAccount {
            scope: Scope {
                account: "00000000-0000-4000-8000-000000000005".into(),
                provider: PLUGIN_PROVIDER_ID.into(),
                collection: "bucket".into(),
            },
            config: BTreeMap::from([
                ("bucket".into(), "bucket".into()),
                ("region".into(), "auto".into()),
                ("endpoint".into(), format!("https://{}", self.address)),
                ("prefix".into(), "base".into()),
                ("access_key_id".into(), "test".into()),
            ]),
            secrets: SealedPluginSecrets(BTreeMap::from([
                ("secret_access_key".into(), CANARY.into()),
                ("session_token".into(), CANARY.into()),
            ])),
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
            result.expect("S3 fixture failed");
        }
    }
}

#[tokio::test]
async fn certify_s3_plugin() -> Result<()> {
    let Some(bundle) = in_fixture("certify_s3_plugin")? else {
        return Ok(());
    };
    let entry = RegistryEntry::enroll(bundle.path())?;
    let plugin = TrustedPlugin::from_entry(entry.clone())?;
    assert_eq!(plugin.manifest().provider_id, "ext.cirrove.s3");
    let server = Server::start()?;
    let account = server.account(false);
    let report = verify_plugin(
        bundle.path(),
        VerifyOptions {
            policy: POLICY,
            config: account.config,
            secrets: account.secrets,
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(report.provider_id, PLUGIN_PROVIDER_ID);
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
    // VerifyAccount plus two pages each of Changes and Children.
    assert_eq!(server.bucket.lock().unwrap().lists, 5);
    eprintln!(
        "{} S3 checks passed with {:?}",
        report.checks.len(),
        report.isolation
    );
    // Exercise admission through the actual writable subprocess even on
    // service builds that have not yet wired these hooks into FUSE.
    let provider = RemotePluginProvider::connect(plugin, server.account(true), POLICY).await?;
    let cancel = CancellationToken::new();
    assert!(!provider.supports_file_relocate());
    assert_eq!(provider.validate_name_async("object", &cancel).await?, None);
    assert_eq!(
        provider
            .validate_name_async(&"x".repeat(256), &cancel)
            .await?,
        Some(NameProblem::TooLong)
    );
    assert!(matches!(
        provider.validate_name_async("..", &cancel).await?,
        Some(NameProblem::Invalid(_))
    ));
    provider.shutdown().await;
    let binary = fs::File::options()
        .read(true)
        .write(true)
        .open(&entry.executable_path)?;
    let mut byte = [0];
    binary.read_exact_at(&mut byte, 0)?;
    byte[0] ^= 1;
    binary.write_all_at(&byte, 0)?;
    drop(binary);
    let err = TrustedPlugin::from_entry(entry)
        .err()
        .context("accepted tampered executable")?;
    assert_eq!(err.to_string(), "plugin integrity check failed");
    Ok(())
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
fn account(mount: &Path, choice: &protocol::PluginCollectionChoice, access: AccessMode) -> Account {
    Account {
        id: "00000000-0000-4000-8000-000000000005".into(),
        label: "S3 fixture".into(),
        // Settings have no external variant yet. Engine derives the scope from the provider.
        registration: AppRegistration::Microsoft {
            client_id: "00000000-0000-4000-8000-000000000002".into(),
            authority: "common".into(),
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
    }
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

async fn wait_for(
    session: &WritableSession,
    count: usize,
    state: UploadState,
) -> anyhow::Result<uuid::Uuid> {
    Ok(tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let rows = session.uploads(0, 100).await.unwrap();
            assert!(!rows.iter().any(|r| r.state == UploadState::Failed));
            if let Some(row) = rows.iter().filter(|r| r.state == state).nth(count - 1) {
                return row.id;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?)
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

const BLOCK: usize = 4 << 20;
const NESTED: &str = "dir/nested/data.bin";

async fn read_only(
    server: &Server,
    plugin: TrustedPlugin,
    path: &Path,
    state: &Path,
) -> Result<()> {
    let mut data = vec![0x5a; BLOCK + 8192];
    data[BLOCK..].fill(0xc3);
    server
        .bucket
        .lock()
        .unwrap()
        .objects
        .insert(NESTED.into(), ("data".into(), data.clone()));
    let provider =
        Arc::new(RemotePluginProvider::connect(plugin, server.account(false), POLICY).await?);
    let cancel = CancellationToken::new();
    let (verified, _) = provider.verify_account(&cancel).await?;
    let choice = &verified.collections[0];
    assert_eq!(choice.collection.id, "bucket");
    assert_eq!(choice.root_id, cirrove_s3::ROOT_ID);
    let config = account(path, choice, AccessMode::ReadOnly);
    let engine = Engine::new(config, provider.clone(), state.join("read")).await?;
    engine.start().await?;
    ready(&engine).await?;
    let scope = engine.scope("bucket");
    let mount = CloudFs::new(engine.clone())?.mount(path)?;
    let file = provider
        .node(&scope, &format!("obj:{NESTED}"), &cancel)
        .await?;
    let url = provider.item_web_url(&scope, &file.id, &cancel).await?;
    assert_eq!(
        url,
        Some(format!("https://{}/bucket/base/{NESTED}", server.address))
    );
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
    let mut ranges = server.bucket.lock().unwrap().ranges.clone();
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
    assert_eq!(server.bucket.lock().unwrap().reads, 2);
    server.bucket.lock().unwrap().offline = true;
    assert!(matches!(
        provider.read_range(&scope, &file, 0, 1, &cancel).await,
        Err(ProviderError::Throttled(_))
    ));
    // Unmount first to discard any cached kernel pages. The new mount must
    // be able to read every byte from the pinned blocks alone.
    tokio::task::spawn_blocking(move || mount.umount_and_join()).await??;
    let mount = CloudFs::new(engine.clone())?.mount(path)?;
    assert!(tokio::fs::read(path.join(NESTED)).await? == data);
    assert_eq!(server.bucket.lock().unwrap().reads, 3);
    server.bucket.lock().unwrap().offline = false;
    tokio::task::spawn_blocking(move || mount.umount_and_join()).await??;
    engine.stop().await;
    provider.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_s3_plugin_mount() -> Result<()> {
    let Some(bundle) = in_fixture("real_s3_plugin_mount")? else {
        return Ok(());
    };
    let plugin = TrustedPlugin::from_entry(RegistryEntry::enroll(bundle.path())?)?;
    let server = Server::start()?;
    let state = tempfile::tempdir()?;
    // Never let TempDir recursively clean a mount, even on failure.
    let path = tempfile::tempdir()?.keep();
    read_only(&server, plugin.clone(), &path, state.path()).await?;
    let cancel = CancellationToken::new();
    let provider =
        Arc::new(RemotePluginProvider::connect(plugin, server.account(true), POLICY).await?);
    let (verified, _) = provider.verify_account(&cancel).await?;
    let config = account(&path, &verified.collections[0], AccessMode::ReadWrite);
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
    let bucket = &server.bucket;

    for name in [" ", "\t", "\u{2003}"] {
        let file = tokio::fs::write(path.join(name), b"rejected").await;
        let folder = tokio::fs::create_dir(path.join(format!("{name}{name}"))).await;
        assert_eq!(
            [file, folder].map(|result| result.err().and_then(|e| e.raw_os_error())),
            [Some(libc::EINVAL); 2]
        );
    }
    assert!(session.uploads(0, 100).await?.is_empty());
    assert!(session.mutations(0, 100).await?.is_empty());

    tokio::fs::write(path.join("new.txt"), b"created").await?;
    wait_for(&session, 1, UploadState::Uploaded).await?;
    assert!(bucket.lock().unwrap().objects["new.txt"].1 == b"created");

    let mut large = vec![0x80; 9 << 20];
    large[8 << 20..].fill(0xff);
    large[1] = 0;
    tokio::fs::write(path.join("big.bin"), &large).await?;
    wait_for(&session, 2, UploadState::Uploaded).await?;
    {
        let b = bucket.lock().unwrap();
        assert_eq!(b.objects["big.bin"].0, "multipart");
        assert!(b.objects["big.bin"].1 == large);
    }
    tokio::fs::write(path.join("file.txt"), b"edited").await?;
    wait_for(&session, 3, UploadState::Uploaded).await?;
    assert!(bucket.lock().unwrap().objects["file.txt"].1 == b"edited");
    bucket.lock().unwrap().compete = true;
    tokio::fs::write(path.join("file.txt"), b"recover me").await?;
    let conflict = wait_for(&session, 1, UploadState::Conflict).await?;
    assert_eq!(bucket.lock().unwrap().conflicts, 1);
    assert!(bucket.lock().unwrap().objects["file.txt"].1 == b"other writer");
    let export = state.path().join("export-save");
    let source = journal.lock().unwrap().local_export_source(conflict)?;
    source.copy_to(&export, &cancel, |_| {})?;
    assert_eq!(fs::read(export)?, b"recover me");

    tokio::fs::create_dir(path.join("empty")).await?;
    wait_mutations(&session, 1).await?;
    assert!(bucket.lock().unwrap().objects["empty/"].1.is_empty());
    // The local projection may still be settling the acknowledged mkdir.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match tokio::fs::remove_dir(path.join("empty")).await {
                Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                result => return result,
            }
        }
    })
    .await??;
    wait_mutations(&session, 2).await?;
    assert!(!bucket.lock().unwrap().objects.contains_key("empty/"));
    tokio::fs::remove_file(path.join("new.txt")).await?;
    wait_mutations(&session, 3).await?;
    assert!(!bucket.lock().unwrap().objects.contains_key("new.txt"));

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
    let reads = bucket.lock().unwrap().reads;
    let data = tokio::fs::read(path.join(NESTED)).await?;
    assert!(data == bucket.lock().unwrap().objects[NESTED].1);
    assert_eq!(bucket.lock().unwrap().reads, reads + 2);
    assert_ne!(plugin_pid()?, pid);
    session.shutdown().await?;
    provider.shutdown().await;
    fs::remove_dir(path)?;
    Ok(())
}
