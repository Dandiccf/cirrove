//! Official Rust SDK for authoring out-of-process Cirrove provider plugins.
use async_trait::async_trait;
use cirrove_core::{CancellationToken, mutation::DeletionSupport};
pub use cirrove_plugin_protocol as protocol;
use protocol::{RpcRequest as Q, RpcResponse as R, WireErrorCode as Code, *};
use secrecy::zeroize::Zeroizing;
use std::{
    collections::{BTreeMap, HashMap},
    os::fd::AsFd,
    sync::Arc,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinSet,
};

mod adapter;
pub use adapter::CoreProviderPlugin;

pub type Config = BTreeMap<String, String>;
pub type Reply = Result<(RpcResponse, Vec<u8>), WireError>;
pub type Verification = Result<(VerifiedPluginAccount, Option<SealedPluginSecrets>), WireError>;

/// One instance per connection. Only UploadChunk supplies nonempty data to handle.
/// Authorization material is decoded separately and erased when dropped.
#[async_trait]
pub trait ExternalPlugin: Send + Sync + 'static {
    fn provider_id(&self) -> &str;
    async fn handshake(
        &self,
        _account: &str,
        _config: Config,
        _write: bool,
        _secrets: SealedPluginSecrets,
    ) -> Result<DeletionSupport, WireError> {
        Ok(DeletionSupport::default())
    }
    async fn verify_account(
        &self,
        _config: Config,
        _write: bool,
        _secrets: SealedPluginSecrets,
        _cancel: &CancellationToken,
    ) -> Verification {
        Err(Code::Unsupported.into())
    }
    async fn handle(
        &self,
        request: RpcRequest,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Reply;
}

pub async fn serve_stdio<P: ExternalPlugin>(plugin: P) -> anyhow::Result<()> {
    // The dedicated plugin process must never print panic payloads.
    std::panic::set_hook(Box::new(|_| {}));
    let input = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    let output = std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned()?);
    serve_io(
        plugin,
        tokio::fs::File::from_std(input),
        tokio::fs::File::from_std(output),
    )
    .await
}

fn rejected(code: Code) -> RpcResponse {
    R::Error { error: code.into() }
}
fn mutating(q: &Q) -> bool {
    matches!(
        q,
        Q::BeginUpload { .. }
            | Q::UploadChunk { .. }
            | Q::CommitUpload { .. }
            | Q::AbortUpload { .. }
            | Q::ApplyMutation { .. }
            | Q::DeletePermanently { .. }
            | Q::PrepareShareLink { .. }
            | Q::DispatchShareLink { .. }
    )
}
async fn dispatch<P: ExternalPlugin>(
    plugin: &P,
    q: Q,
    mut payload: Zeroizing<Vec<u8>>,
    cancel: &CancellationToken,
) -> Reply {
    match q {
        Q::Handshake {
            protocol_version,
            provider_id,
            account_id,
            config,
            write_enabled,
        } => {
            if protocol_version != PROTOCOL_VERSION
                || !is_valid_plugin_id(&provider_id)
                || provider_id != plugin.provider_id()
                || account_id.is_empty()
            {
                return Err(Code::Protocol.into());
            }
            let secrets = SealedPluginSecrets::decode(&payload).map_err(|_| Code::Invalid)?;
            let deletion = plugin
                .handshake(&account_id, config, write_enabled, secrets)
                .await?;
            Ok((
                R::HandshakeOk {
                    protocol_version,
                    provider_id,
                    deletion,
                },
                vec![],
            ))
        }
        Q::VerifyAccount {
            config,
            write_enabled,
        } => {
            let secrets = SealedPluginSecrets::decode(&payload).map_err(|_| Code::Invalid)?;
            let (account, updated) = plugin
                .verify_account(config, write_enabled, secrets, cancel)
                .await?;
            let mut bytes = updated
                .as_ref()
                .map(SealedPluginSecrets::encode)
                .transpose()
                .map_err(|_| Code::Protocol)?
                .unwrap_or_default();
            Ok((
                R::VerifiedAccount {
                    account,
                    has_updated_secret_payload: updated.is_some(),
                },
                std::mem::take(&mut *bytes),
            ))
        }
        _ => {
            if !payload.is_empty() && !matches!(q, Q::UploadChunk { .. }) {
                return Err(Code::Protocol.into());
            }
            let range = if let Q::ReadRange { length, .. } = &q {
                Some(*length as usize)
            } else {
                None
            };
            let (r, data) = plugin
                .handle(q, std::mem::take(&mut *payload), cancel)
                .await?;
            if matches!(r, R::HandshakeOk { .. } | R::VerifiedAccount { .. })
                || (matches!(r, R::ReadRangeOk) && range.is_none_or(|n| data.len() > n))
                || (!matches!(r, R::ReadRangeOk) && !data.is_empty())
            {
                return Err(Code::Protocol.into());
            }
            Ok((r, data))
        }
    }
}

tokio::task_local! {static PLUGIN_REQUEST: ();}
/// Framing errors terminate the stream. Pending reads stay pinned across completions,
/// so a reply can never consume part of the next request.
pub async fn serve_io<P: ExternalPlugin>(
    plugin: P,
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
) -> anyhow::Result<()> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if PLUGIN_REQUEST.try_with(|_| ()).is_err() {
                previous(info)
            }
        }));
    });
    let plugin = Arc::new(plugin);
    let mut tasks = JoinSet::<Reply>::new();
    let mut pending = HashMap::<u64, CancellationToken>::new();
    let mut ids = HashMap::new();
    let mut write = None;
    loop {
        let read = read_frame::<RequestEnvelope>(&mut reader);
        tokio::pin!(read);
        let (RequestEnvelope { id, request }, payload) = loop {
            tokio::select! {
                biased;
                Some(result) = tasks.join_next_with_id(), if !tasks.is_empty() => {
                    let (task, reply) = match result {
                        Ok(pair) => pair,
                        Err(e) => (e.id(), Err(Code::Protocol.into())),
                    };
                    let (id, handshake) = ids.remove(&task)
                        .ok_or_else(|| anyhow::anyhow!("unknown request"))?;
                    pending.remove(&id);
                    let (mut response, bytes) = reply.unwrap_or_else(|error| (R::Error { error }, vec![]));
                    let bytes = Zeroizing::new(bytes);
                    if let R::Error { error } = &mut response {
                        error.message = "plugin request failed".into();
                    }
                    if matches!(response, R::HandshakeOk { .. }) { write = handshake; }
                    write_frame(&mut writer, &ResponseEnvelope { id, response }, &bytes).await?;
                }
                frame = &mut read => match frame {
                    Ok(value) => break value,
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => return Ok(()),
                    Err(e) => return Err(e.into()),
                },
            }
        };
        let payload = Zeroizing::new(payload);
        anyhow::ensure!(!pending.contains_key(&id), "duplicate in-flight id");
        let mut quit = false;
        let response = match request {
            Q::Shutdown if payload.is_empty() => {
                quit = true;
                for token in pending.values() {
                    token.cancel()
                }
                R::Ack
            }
            Q::Cancel { target_request_id } if payload.is_empty() => {
                if let Some(token) = pending.get(&target_request_id) {
                    token.cancel()
                }
                R::Ack
            }
            Q::Handshake { .. } if write.is_some() || !pending.is_empty() => {
                rejected(Code::Protocol)
            }
            _ if write.is_none() && !matches!(request, Q::Handshake { .. }) => {
                rejected(Code::Protocol)
            }
            _ if write == Some(false) && mutating(&request) => rejected(Code::Permission),
            _ if pending.len() >= 32 => rejected(Code::Unavailable),
            _ => {
                let handshake = if let Q::Handshake { write_enabled, .. } = &request {
                    Some(*write_enabled)
                } else {
                    None
                };
                let cancel = CancellationToken::new();
                pending.insert(id, cancel.clone());
                let plugin = plugin.clone();
                let task = tasks.spawn(PLUGIN_REQUEST.scope((), async move {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(Code::Cancelled.into()),
                        result = dispatch(&*plugin, request, payload, &cancel) => result,
                    }
                }));
                ids.insert(task.id(), (id, handshake));
                continue;
            }
        };
        write_frame(&mut writer, &ResponseEnvelope { id, response }, &[]).await?;
        if quit {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cirrove_core::{
        ChangePage, Cursor, DirectoryPage, MetadataProvider, Node, ProviderError, ReadProvider,
        Scope,
    };

    struct Pending;
    #[async_trait]
    impl MetadataProvider for Pending {
        fn provider_id(&self) -> &'static str {
            "ext.acme.pending"
        }
        async fn changes(
            &self,
            _: &Scope,
            _: Option<&Cursor>,
            _: &CancellationToken,
        ) -> Result<ChangePage, ProviderError> {
            std::future::pending().await
        }
    }
    #[async_trait]
    impl ReadProvider for Pending {
        async fn node(
            &self,
            _: &Scope,
            _: &str,
            _: &CancellationToken,
        ) -> Result<Node, ProviderError> {
            Err(ProviderError::NotFound)
        }
        async fn children(
            &self,
            _: &Scope,
            _: &str,
            _: Option<&Cursor>,
            _: &CancellationToken,
        ) -> Result<DirectoryPage, ProviderError> {
            Err(ProviderError::Permission)
        }
        async fn read_range(
            &self,
            _: &Scope,
            _: &Node,
            _: u64,
            _: u32,
            _: &CancellationToken,
        ) -> Result<Vec<u8>, ProviderError> {
            Err(ProviderError::Unavailable)
        }
    }

    #[tokio::test]
    async fn cancel_interrupts_blocked_core_call_and_keeps_stream_usable() -> anyhow::Result<()> {
        let (mut client, server) = tokio::io::duplex(128);
        let (r, w) = tokio::io::split(server);
        let server = tokio::spawn(serve_io(CoreProviderPlugin::new(Pending), r, w));
        let scope = Scope {
            account: "account".into(),
            provider: Pending.provider_id().into(),
            collection: "root".into(),
        };
        let handshake = Q::Handshake {
            provider_id: scope.provider.clone(),
            account_id: scope.account.clone(),
            protocol_version: 1,
            config: Config::new(),
            write_enabled: false,
        };
        write_frame(
            &mut client,
            &RequestEnvelope {
                id: 1,
                request: handshake,
            },
            b"{}",
        )
        .await?;
        assert!(matches!(
            read_frame::<ResponseEnvelope>(&mut client)
                .await?
                .0
                .response,
            R::HandshakeOk { .. }
        ));
        let request = Q::Changes {
            scope: scope.clone(),
            cursor: None,
        };
        write_frame(&mut client, &RequestEnvelope { id: 2, request }, &[]).await?;
        write_frame(
            &mut client,
            &RequestEnvelope {
                id: 3,
                request: Q::Cancel {
                    target_request_id: 2,
                },
            },
            &[],
        )
        .await?;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let first = read_frame::<ResponseEnvelope>(&mut client).await?.0;
            let second = read_frame::<ResponseEnvelope>(&mut client).await?.0;
            assert!(first.id == 3 && matches!(first.response, R::Ack));
            assert!(
                second.id == 2
                    && matches!(
                        second.response,
                        R::Error {
                            error: WireError {
                                code: Code::Cancelled,
                                ..
                            }
                        }
                    )
            );
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        write_frame(
            &mut client,
            &RequestEnvelope {
                id: 4,
                request: Q::Node {
                    scope,
                    id: "absent".into(),
                },
            },
            &[],
        )
        .await?;
        assert!(matches!(
            read_frame::<ResponseEnvelope>(&mut client)
                .await?
                .0
                .response,
            R::Error {
                error: WireError {
                    code: Code::NotFound,
                    ..
                }
            }
        ));
        write_frame(
            &mut client,
            &RequestEnvelope {
                id: 5,
                request: Q::Shutdown,
            },
            &[],
        )
        .await?;
        assert!(matches!(
            read_frame::<ResponseEnvelope>(&mut client)
                .await?
                .0
                .response,
            R::Ack
        ));
        server.await?
    }
}
