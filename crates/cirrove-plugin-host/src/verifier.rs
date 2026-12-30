//! Read-only certification against a synthetic account. A plugin that cannot
//! expose a fixture account must supply a read-only test configuration.
use crate::{
    protocol::{RpcRequest as Q, RpcResponse as R, *},
    provider::{trusted_url, valid_account, valid_id, valid_node},
    sandbox::{Process, contains_canary},
    *,
};
use anyhow::{Result, bail, ensure};
use cirrove_core::{Change, NodeKind, Scope};
use secrecy::zeroize::Zeroizing;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

pub struct VerifyOptions {
    pub policy: SandboxPolicy,
    pub config: BTreeMap<String, String>,
    pub secrets: SealedPluginSecrets,
    /// Maximum number of pages, including the final page, in the changes probe.
    pub max_change_pages: usize,
}
impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            policy: Default::default(),
            config: Default::default(),
            secrets: Default::default(),
            max_change_pages: 1024,
        }
    }
}
#[derive(Debug)]
pub struct VerificationReport {
    pub provider_id: String,
    pub isolation: Isolation,
    pub checks: Vec<&'static str>,
}

struct Probe {
    input: tokio::process::ChildStdin,
    process: Process,
    canary: String,
    next: u64,
}
impl Probe {
    async fn send(&mut self, request: Q, payload: &[u8]) -> Result<u64> {
        self.next += 1;
        write_frame(
            &mut self.input,
            &RequestEnvelope {
                id: self.next,
                request,
            },
            payload,
        )
        .await?;
        Ok(self.next)
    }
    async fn receive(&mut self) -> Result<ResponseEnvelope> {
        let (reply, payload) = read_frame::<ResponseEnvelope>(&mut self.process.output).await?;
        let payload = Zeroizing::new(payload);
        if let R::Error { error } = &reply.response {
            ensure!(
                !contains_canary(error.message.as_bytes(), self.canary.as_bytes()),
                "plugin error failed canary check"
            );
        }
        if matches!(
            reply.response,
            R::VerifiedAccount {
                has_updated_secret_payload: true,
                ..
            }
        ) {
            SealedPluginSecrets::decode(&payload)?;
        } else if !matches!(reply.response, R::ReadRangeOk) {
            ensure!(payload.is_empty(), "unexpected payload")
        }
        Ok(reply)
    }
    async fn call(&mut self, q: Q, payload: &[u8]) -> Result<R> {
        let id = self.send(q, payload).await?;
        let reply = self.receive().await?;
        ensure!(reply.id == id, "request id mismatch");
        Ok(reply.response)
    }
}

pub async fn verify_plugin(
    plugin_dir: &Path,
    options: VerifyOptions,
) -> Result<VerificationReport> {
    let dir = plugin_dir.to_owned();
    let plugin =
        tokio::task::spawn_blocking(move || TrustedPlugin::for_verification(&dir)).await??;
    plugin.verify_conformance(options).await
}

impl TrustedPlugin {
    /// Exercise the same pinned bundle whose manifest was used to prepare the credentials.
    pub async fn verify_conformance(self, options: VerifyOptions) -> Result<VerificationReport> {
        timeout(Duration::from_secs(90), exercise(self, options)).await?
    }
}

async fn exercise(plugin: TrustedPlugin, mut options: VerifyOptions) -> Result<VerificationReport> {
    let m = plugin.manifest();
    let mut checks = vec![
        "manifest schema",
        "protocol version",
        "external provider identity",
        "executable containment",
        "owner and mode",
        "SHA-256 pin",
    ];
    let canary = format!("cirrove-canary-secret-{}", uuid::Uuid::new_v4());
    options
        .secrets
        .0
        .insert("cirrove_canary".into(), canary.clone().into());
    let payload = options.secrets.encode()?;
    let mut process = Process::spawn(&plugin, options.policy, Some(canary.clone())).await?;
    let isolation = process.isolation;
    let mut p = Probe {
        input: process.take_input()?,
        process,
        canary: canary.clone(),
        next: 0,
    };
    checks.push(match isolation {
        Isolation::Bubblewrap => "bubblewrap startup",
        Isolation::EnvironmentOnly => "environment-only startup",
    });
    let account = PluginAccount {
        scope: Scope {
            provider: m.provider_id.clone(),
            account: "conformance".into(),
            collection: "fixture".into(),
        },
        write_enabled: false,
        config: options.config,
        secrets: options.secrets,
    };
    let node = |s: &Scope, id: &str| Q::Node {
        scope: s.clone(),
        id: id.into(),
    };
    ensure!(
        matches!(
            p.call(node(&account.scope, "root"), &[]).await?,
            R::Error { .. }
        ),
        "operation before handshake"
    );
    checks.push("pre-handshake rejection");
    let mut bad = supervisor::handshake(&plugin, &account);
    if let Q::Handshake {
        protocol_version, ..
    } = &mut bad
    {
        *protocol_version += 1
    }
    ensure!(
        matches!(p.call(bad, &payload).await?, R::Error { .. }),
        "accepted version mismatch"
    );
    checks.push("version mismatch rejection");
    let R::HandshakeOk {
        protocol_version: PROTOCOL_VERSION,
        provider_id,
        ..
    } = p
        .call(supervisor::handshake(&plugin, &account), &payload)
        .await?
    else {
        bail!("handshake failed")
    };
    ensure!(provider_id == m.provider_id, "handshake identity changed");
    checks.extend(["handshake identity", "negotiated version"]);
    let verify = || Q::VerifyAccount {
        config: account.config.clone(),
        write_enabled: false,
    };
    ensure!(
        matches!(p.call(verify(), b"[]").await?, R::Error { .. }),
        "invalid secret payload accepted"
    );
    checks.push("malformed credential rejection");
    let R::VerifiedAccount {
        account: verified, ..
    } = p.call(verify(), &payload).await?
    else {
        bail!("verification failed")
    };
    ensure!(valid_account(&verified), "invalid collection identity");
    checks.extend(["verified account", "unique collection identities"]);
    ensure!(
        verified
            .collections
            .iter()
            .all(|c| c.collection.web_url.is_empty()
                || trusted_url(m, &account.config, &c.collection.web_url)),
        "untrusted collection URL"
    );
    checks.push("collection URL origins");
    let choice = &verified.collections[0];
    let root = &choice.root_id;
    let scope = Scope {
        collection: choice.collection.id.clone(),
        ..account.scope.clone()
    };
    let R::NodeOk { node: root_node } = p.call(node(&scope, root), &[]).await? else {
        bail!("root unavailable")
    };
    ensure!(
        root_node.id == *root
            && valid_node(&root_node, &scope)
            && root_node.kind == NodeKind::Folder,
        "invalid root"
    );
    checks.push("root identity");
    ensure!(
        matches!(
            p.call(node(&scope, &uuid::Uuid::new_v4().to_string()), &[])
                .await?,
            R::Error { .. }
        ),
        "missing item returned data"
    );
    checks.push("missing item error");
    let mut cursor = None;
    let mut seen = HashSet::new();
    loop {
        ensure!(
            seen.len() < options.max_change_pages,
            "verification change page budget exhausted ({} pages)",
            options.max_change_pages
        );
        let R::ChangesPage {
            changes,
            cursor: next,
            complete,
        } = p
            .call(
                Q::Changes {
                    scope: scope.clone(),
                    cursor,
                },
                &[],
            )
            .await?
        else {
            bail!("changes unavailable")
        };
        ensure!(
            changes.iter().all(|v| match v {
                Change::Upsert(n) => valid_node(n, &scope),
                Change::Delete { id } => valid_id(id),
            }),
            "bad change identity"
        );
        ensure!(
            !next.is_empty() && seen.insert(next.clone()),
            "invalid changes pagination"
        );
        if complete {
            break;
        }
        cursor = Some(next);
    }
    checks.extend(["change identity", "bounded changes pagination"]);
    seen.clear();
    let mut cursor = None;
    let mut ids = HashSet::new();
    loop {
        let R::ChildrenPage { nodes, next_cursor } = p
            .call(
                Q::Children {
                    scope: scope.clone(),
                    parent: root.clone(),
                    cursor,
                },
                &[],
            )
            .await?
        else {
            bail!("listing unavailable")
        };
        ensure!(
            nodes.iter().all(|n| valid_node(n, &scope)
                && n.parent_id.as_ref() == Some(root)
                && ids.insert(n.id.clone())),
            "bad child identity"
        );
        let Some(next) = next_cursor else { break };
        ensure!(
            !next.is_empty() && seen.len() < 128 && seen.insert(next.clone()),
            "invalid listing pagination"
        );
        cursor = Some(next);
    }
    checks.extend([
        "child identity",
        "parent binding",
        "bounded directory pagination",
    ]);
    if m.capabilities.browser_url {
        let R::WebUrlOk { url } = p
            .call(
                Q::ItemWebUrl {
                    scope: scope.clone(),
                    id: root.clone(),
                },
                &[],
            )
            .await?
        else {
            bail!("browser URL unavailable")
        };
        ensure!(
            url.is_none_or(|u| trusted_url(m, &account.config, &u)),
            "untrusted browser origin"
        );
        checks.push("browser origin");
    }
    ensure!(
        !trusted_url(m, &account.config, "http://example.invalid")
            && !trusted_url(m, &account.config, "https://user@example.invalid")
            && !trusted_url(
                m,
                &account.config,
                &format!("https://{}.invalid", uuid::Uuid::new_v4())
            ),
        "origin check failed"
    );
    checks.push("origin allowlist");
    timeout(Duration::from_secs(2), async {
        let target = p.send(Q::PollChangeHint { scope: scope.clone() }, &[]).await?;
        // A queued ordinary call must not prevent the reader from seeing Cancel.
        let queued = p.send(node(&scope, root), &[]).await?;
        let cancel = p
            .send(
                Q::Cancel {
                    target_request_id: target,
                },
                &[],
            )
            .await?;
        let mut outstanding = HashSet::from([target, queued, cancel]);
        while !outstanding.is_empty() {
            let ResponseEnvelope { id, response } = p.receive().await?;
            ensure!(outstanding.remove(&id), "unexpected cancellation response id");
            let valid = if id == cancel {
                matches!(response, R::Ack)
            } else if id == queued {
                matches!(response, R::NodeOk { node } if node.id == *root && node.kind == NodeKind::Folder && valid_node(&node, &scope))
            } else {
                matches!(response, R::ChangeHint { .. } | R::Error {
                    error: WireError {
                        code: WireErrorCode::Cancelled | WireErrorCode::Unsupported,
                        ..
                    }
                })
            };
            ensure!(valid, "cancellation failed");
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    checks.extend(["response correlation", "bounded cancellation"]);
    ensure!(
        matches!(p.call(Q::Shutdown, &[]).await?, R::Ack),
        "shutdown refused"
    );
    p.process.finish().await?;
    checks.extend(["clean shutdown", "stderr and error canary"]);
    // Poisoned streams are deliberately not reused. Require orderly EOF, never a signal.
    for (name, data, truncated) in [
        ("oversized header", &b"\x00\x10\x00\x01"[..], false),
        (
            "oversized payload",
            &b"\0\0\0\x24{\"id\":1,\"request\":{\"op\":\"shutdown\"}}\x01\0\0\x01"[..],
            false,
        ),
        ("malformed JSON", &b"\0\0\0\x01!\0\0\0\0"[..], false),
        ("truncated header length", &b"\0\0"[..], true),
        ("truncated header", &b"\0\0\0\x20abcde"[..], true),
    ] {
        let mut process = Process::spawn(&plugin, options.policy, Some(canary.clone())).await?;
        let mut input = process.take_input()?;
        input.write_all(data).await?;
        if truncated {
            // Only incomplete frames need EOF. Oversized frames must be
            // rejected immediately, even while the sender keeps stdin open.
            drop(input);
        }
        ensure!(
            timeout(Duration::from_secs(2), process.output.read(&mut [0])).await?? == 0,
            "invalid frame accepted"
        );
        process.finish().await?;
        checks.push(name);
    }
    Ok(VerificationReport {
        provider_id,
        isolation,
        checks,
    })
}
