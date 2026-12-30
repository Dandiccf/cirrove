//! Shared synthetic subprocess for the black-box and mounted tests.
use async_trait::async_trait;
use cirrove_core::{
    mutation::{DeletionSupport, MutationReceipt},
    *,
};
use cirrove_plugin_host::{
    protocol::{
        RpcRequest as Q, RpcResponse as R, WireErrorCode as Code, WireUploadStep as Step, *,
    },
    *,
};
use cirrove_plugin_sdk::{Config, ExternalPlugin, Reply, Verification};
use secrecy::ExposeSecret;
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path, sync::Mutex};

pub const ID: &str = "ext.test.memory";
pub fn account(account: &str, write_enabled: bool) -> PluginAccount {
    PluginAccount {
        scope: Scope {
            provider: ID.into(),
            account: account.into(),
            collection: "drive".into(),
        },
        write_enabled,
        config: Config::new(),
        secrets: SealedPluginSecrets(BTreeMap::from([("key".into(), "synthetic".into())])),
    }
}
pub fn install(dir: &Path, replace: bool) -> anyhow::Result<TrustedPlugin> {
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&serde_json::json!({
        "protocol_version":1,"provider_id":ID,"display_name":"Memory","vendor":"Fixture","plugin_version":"1","executable":"run",
        "auth":{"kind":"fields","fields":[]},"allowed_url_origins":["https://example.invalid"],
        "capabilities":{"feed_mode":"full_snapshot","write_create":true,"write_replace_if_match":replace,"browser_url":true,"native_sharing":true,"folder_create":true}
        }))?,
    )?;
    let path = dir.join("run");
    // The harness owns stdout. Reserve fd 3 for protocol replies only.
    fs::write(
        &path,
        format!(
            r#"#!/bin/sh
set -eu
binary=/plugin/fixture
if [ ! -x "$binary" ]; then binary='{}'; fi
exec "$binary" --exact support::reference_process --ignored --nocapture 3>&1 >/dev/null
"#,
            dir.join("fixture").to_string_lossy().replace('\'', "'\\''")
        ),
    )?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    let exe = std::env::current_exe()?;
    let dst = dir.join("fixture");
    if fs::hard_link(&exe, &dst).is_err() {
        fs::copy(exe, dst)?;
    }
    TrustedPlugin::from_entry(RegistryEntry::enroll(dir)?)
}

#[test]
#[ignore = "runs only inside the sandbox"]
fn reference_process() {
    if std::env::current_exe()
        .expect("exe")
        .file_name()
        .expect("name")
        != "fixture"
    {
        return;
    }
    let output = fs::OpenOptions::new()
        .write(true)
        .open("/proc/self/fd/3")
        .expect("reply pipe");
    let input = fs::File::open("/proc/self/fd/0").expect("request pipe");
    if std::env::current_exe()
        .expect("exe")
        .with_file_name("raw")
        .exists()
    {
        return raw_process(input, output).expect("raw fixture");
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime
        .block_on(cirrove_plugin_sdk::serve_io(
            Memory::default(),
            tokio::fs::File::from_std(input),
            tokio::fs::File::from_std(output),
        ))
        .expect("serve");
}
// Deliberately bypass SDK validation so the host sees the actual short reply.
// The synthetic node size also records the number of frames after handshake.
fn raw_process(mut input: fs::File, mut output: fs::File) -> anyhow::Result<()> {
    for count in 0.. {
        let (RequestEnvelope { id, request }, _) = read_frame_sync(&mut input)?;
        let shutdown = matches!(request, Q::Shutdown);
        let mut bytes = vec![];
        let response = match request {
            Q::Handshake {
                provider_id,
                protocol_version,
                ..
            } => R::HandshakeOk {
                protocol_version,
                provider_id,
                deletion: Default::default(),
            },
            Q::Node { id, .. } => R::NodeOk {
                node: Node {
                    size: count,
                    ..file(&id, "file", &[])
                },
            },
            Q::ReadRange { .. } => {
                bytes.push(42);
                R::ReadRangeOk
            }
            _ => R::Ack,
        };
        write_frame_sync(&mut output, &ResponseEnvelope { id, response }, &bytes)?;
        if shutdown {
            break;
        }
    }
    Ok(())
}

fn file(id: &str, name: &str, data: &[u8]) -> Node {
    Node {
        id: id.into(),
        name: name.into(),
        parent_id: Some("root".into()),
        kind: NodeKind::File,
        size: data.len() as u64,
        etag: Some(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(data))),
        content_version: None,
        modified_unix: 1,
        target: None,
        package: false,
    }
}
fn root() -> Node {
    Node {
        parent_id: None,
        kind: NodeKind::Folder,
        ..file("root", "root", &[])
    }
}
struct State {
    files: BTreeMap<String, (Node, Vec<u8>)>,
    offline: bool,
    long_feed: bool,
    staged: BTreeMap<String, Vec<u8>>,
}
impl Default for State {
    fn default() -> Self {
        let data = b"0123456789".to_vec();
        Self {
            files: BTreeMap::from([("initial".into(), (file("initial", "file.txt", &data), data))]),
            offline: false,
            long_feed: false,
            staged: Default::default(),
        }
    }
}
#[derive(Default)]
struct Memory(Mutex<State>);

#[async_trait]
impl ExternalPlugin for Memory {
    fn provider_id(&self) -> &str {
        ID
    }
    async fn handshake(
        &self,
        _: &str,
        config: Config,
        _: bool,
        secrets: SealedPluginSecrets,
    ) -> Result<DeletionSupport, WireError> {
        for name in [
            "HOME",
            "DBUS_SESSION_BUS_ADDRESS",
            "SSH_AUTH_SOCK",
            "WAYLAND_DISPLAY",
            "DISPLAY",
            "XDG_RUNTIME_DIR",
        ] {
            if std::env::var_os(name).is_some() {
                return Err(Code::Permission.into());
            }
        }
        self.0.lock().expect("memory").long_feed = config.contains_key("long_feed");
        if config.contains_key("leak") {
            // Deliberately faulty fixture. Only the verifier's synthetic canary can reach the private pipe.
            let canary = secrets
                .0
                .get("cirrove_canary")
                .ok_or(Code::Invalid)?
                .expose_secret();
            if canary.starts_with("cirrove-canary-secret-") {
                eprint!("{}", &canary[..16]);
            }
        }
        Ok(Default::default())
    }
    async fn verify_account(
        &self,
        _: Config,
        _: bool,
        _: SealedPluginSecrets,
        _: &CancellationToken,
    ) -> Verification {
        Ok((
            VerifiedPluginAccount {
                account_subject: "fixture".into(),
                display_account: "Fixture".into(),
                tenant_id: String::new(),
                collections: vec![PluginCollectionChoice {
                    collection: CollectionInfo {
                        id: "drive".into(),
                        name: "Drive".into(),
                        drive_type: "test".into(),
                        web_url: String::new(),
                    },
                    root_id: "root".into(),
                }],
            },
            Some(Default::default()),
        ))
    }
    async fn handle(&self, q: Q, bytes: Vec<u8>, _: &CancellationToken) -> Reply {
        if let Q::ReadRange { node, .. } = &q
            && let Some(port) = node.id.strip_prefix("stall:")
        {
            // Signal dispatch to the parent before stalling until SDK cancellation.
            tokio::net::TcpStream::connect((
                std::net::Ipv4Addr::LOCALHOST,
                port.parse::<u16>().expect("port"),
            ))
            .await
            .expect("notify test");
            return std::future::pending().await;
        }
        if matches!(q, Q::PollChangeHint { .. }) {
            return std::future::pending().await;
        }
        if let Q::Node { id, .. } = &q {
            match id.as_str() {
                "crash" => std::process::exit(42),
                "panic" => panic!("synthetic panic"),
                "hang" => return std::future::pending().await,
                _ => {}
            }
        }
        let mut db = self.0.lock().expect("memory");
        let r = match q {
            Q::Node { id, .. } => {
                let node = match id.as_str() {
                    "root" => root(),
                    "offline" => {
                        db.offline = true;
                        file(&id, &id, &[])
                    }
                    "wrong" => root(),
                    "compete" => {
                        let data = b"remote".to_vec();
                        db.files
                            .insert("initial".into(), (file("initial", "file.txt", &data), data));
                        file(&id, &id, &[])
                    }
                    _ => db.files.get(&id).ok_or(Code::NotFound)?.0.clone(),
                };
                R::NodeOk { node }
            }
            Q::ValidateName { name } => R::NameValidation {
                too_long: Some(name.len() > 255),
                invalid_reason: (name == "reserved").then(|| "untrusted provider text".into()),
            },
            Q::Changes { cursor, .. } if db.long_feed => {
                let page = cursor.map_or(0, |s| s.parse::<usize>().expect("page")) + 1;
                R::ChangesPage {
                    changes: vec![],
                    cursor: page.to_string(),
                    complete: page == 129,
                }
            }
            Q::Changes { cursor, .. } => {
                if cursor.is_none() {
                    R::ChangesPage {
                        changes: vec![Change::Upsert(root())],
                        cursor: "next".into(),
                        complete: false,
                    }
                } else {
                    R::ChangesPage {
                        changes: db
                            .files
                            .values()
                            .map(|(n, _)| Change::Upsert(n.clone()))
                            .collect(),
                        cursor: "done".into(),
                        complete: true,
                    }
                }
            }
            Q::Children { cursor, .. } => {
                if cursor.is_none() {
                    R::ChildrenPage {
                        nodes: vec![],
                        next_cursor: Some("more".into()),
                    }
                } else {
                    R::ChildrenPage {
                        nodes: db.files.values().map(|(n, _)| n.clone()).collect(),
                        next_cursor: None,
                    }
                }
            }
            Q::ReadRange {
                node,
                offset,
                length,
                ..
            } => {
                if db.offline {
                    return Err(Code::Unavailable.into());
                }
                let (n, data) = db.files.get(&node.id).ok_or(Code::NotFound)?;
                if node.etag != n.etag {
                    return Err(Code::VersionChanged.into());
                }
                return Ok((
                    R::ReadRangeOk,
                    data.iter()
                        .copied()
                        .skip(offset as usize)
                        .take(length as usize)
                        .collect(),
                ));
            }
            Q::ItemWebUrl { id, .. } => R::WebUrlOk {
                url: Some(
                    if id == "root" {
                        "https://example.invalid/root"
                    } else {
                        "http://example.invalid"
                    }
                    .into(),
                ),
            },
            Q::ItemSharing { .. } => R::ShareInquiryOk {
                inquiry: WireShareInquiry {
                    item_name: "x".into(),
                    url: Some("https://example.invalid@other.invalid/".into()),
                    native: None,
                    restriction: None,
                },
            },
            Q::ApplyMutation { .. } => R::MutationApplied {
                receipt: MutationReceipt::Removed {
                    item: "wrong".into(),
                },
            },
            Q::BeginUpload { request } => {
                let checkpoint = request.sha256;
                db.staged.insert(checkpoint.clone(), vec![]);
                R::UploadStepOk {
                    step: if request.size == 0 {
                        Step::ReadyToCommit { checkpoint }
                    } else {
                        Step::Continue {
                            checkpoint,
                            next_offset: 0,
                            chunk_length: request.size as u32,
                        }
                    },
                }
            }
            Q::UploadChunk {
                checkpoint, offset, ..
            } => {
                if offset != 0 {
                    return Err(Code::Invalid.into());
                }
                db.staged.insert(checkpoint.clone(), bytes);
                R::UploadStepOk {
                    step: Step::ReadyToCommit { checkpoint },
                }
            }
            Q::CommitUpload {
                request,
                checkpoint,
            } => {
                use upload::UploadIntent::*;
                let data = db.staged.remove(&checkpoint).ok_or(Code::SessionGone)?;
                let (id, name) = match request.intent {
                    Create { name, .. } => {
                        if db.files.values().any(|(n, _)| n.name == name) {
                            return Err(Code::Conflict.into());
                        }
                        (uuid::Uuid::new_v4().to_string(), name)
                    }
                    Replace {
                        item,
                        expected_etag,
                    } => {
                        let (old, _) = db.files.get(&item).ok_or(Code::Conflict)?;
                        // Synthetic equivalent of HTTP 412 on a stale If-Match.
                        if old.etag.as_ref() != Some(&expected_etag) {
                            return Err(Code::Conflict.into());
                        }
                        (item, old.name.clone())
                    }
                };
                let node = file(&id, &name, &data);
                if node.etag.as_ref() != Some(&request.sha256) {
                    return Err(Code::Invalid.into());
                }
                db.files.insert(id, (node.clone(), data));
                R::UploadStepOk {
                    step: Step::Complete { node },
                }
            }
            Q::ReconcileUpload { .. } => R::UploadReconciled {
                reconciliation: WireUploadReconciliation::Conflict,
            },
            _ => return Err(Code::Unsupported.into()),
        };
        Ok((r, vec![]))
    }
}
