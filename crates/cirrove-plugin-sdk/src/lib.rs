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
use tokio::io::{AsyncRead, AsyncWrite};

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
            let range = if let Q::ReadRange {
                node,
                offset,
                length,
                ..
            } = &q
            {
                Some((*length as u64).min(node.size.saturating_sub(*offset)) as usize)
            } else {
                None
            };
            let (r, data) = plugin
                .handle(q, std::mem::take(&mut *payload), cancel)
                .await?;
            if matches!(r, R::HandshakeOk { .. } | R::VerifiedAccount { .. })
                || (matches!(r, R::ReadRangeOk) && range != Some(data.len()))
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
    reader: impl AsyncRead + Unpin,
    writer: impl AsyncWrite + Unpin,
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
    serve_requests(reader, writer, move |request, payload, cancel| {
        let plugin = plugin.clone();
        PLUGIN_REQUEST.scope((), async move {
            dispatch(&*plugin, request, payload, &cancel).await
        })
    })
    .await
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
            Ok(vec![42])
        }
    }

    #[tokio::test]
    async fn rejects_short_ranges_but_permits_eof() -> anyhow::Result<()> {
        let plugin = CoreProviderPlugin::new(Pending);
        let scope = Scope {
            account: "account".into(),
            provider: Pending.provider_id().into(),
            collection: "root".into(),
        };
        let node = Node {
            id: "file".into(),
            parent_id: Some("root".into()),
            name: "file".into(),
            kind: cirrove_core::NodeKind::File,
            size: 3,
            etag: Some("a".into()),
            content_version: None,
            modified_unix: 0,
            target: None,
            package: false,
        };
        let cancel = CancellationToken::new();
        let read = |offset| {
            dispatch(
                &plugin,
                Q::ReadRange {
                    scope: scope.clone(),
                    node: node.clone(),
                    offset,
                    length: 3,
                },
                Default::default(),
                &cancel,
            )
        };
        assert!(matches!(
            read(1).await,
            Err(WireError {
                code: Code::Protocol,
                ..
            })
        ));
        assert!(matches!(read(2).await, Ok((R::ReadRangeOk, _))));
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_drains_pending_requests_before_ack() -> anyhow::Result<()> {
        let (mut client, server) = tokio::io::duplex(8192);
        let (r, w) = tokio::io::split(server);
        let server = tokio::spawn(serve_io(CoreProviderPlugin::new(Pending), r, w));
        let scope = Scope {
            account: "account".into(),
            provider: Pending.provider_id().into(),
            collection: "root".into(),
        };
        let request = Q::Handshake {
            provider_id: scope.provider.clone(),
            account_id: scope.account.clone(),
            protocol_version: 1,
            config: Config::new(),
            write_enabled: false,
        };
        write_frame(&mut client, &RequestEnvelope { id: 1, request }, b"{}").await?;
        assert!(matches!(
            read_frame::<ResponseEnvelope>(&mut client)
                .await?
                .0
                .response,
            R::HandshakeOk { .. }
        ));
        for id in 2..=3 {
            let request = Q::Changes {
                scope: scope.clone(),
                cursor: None,
            };
            write_frame(&mut client, &RequestEnvelope { id, request }, &[]).await?;
        }
        write_frame(
            &mut client,
            &RequestEnvelope {
                id: 4,
                request: Q::Shutdown,
            },
            &[],
        )
        .await?;
        tokio::time::timeout(std::time::Duration::from_secs(5), server).await???;
        let mut pending = vec![2, 3];
        for _ in 0..2 {
            let (reply, bytes) = read_frame::<ResponseEnvelope>(&mut client).await?;
            assert!(
                bytes.is_empty()
                    && matches!(
                        reply.response,
                        R::Error {
                            error: WireError {
                                code: Code::Cancelled,
                                ..
                            }
                        }
                    )
            );
            pending.retain(|&id| id != reply.id);
        }
        assert!(pending.is_empty());
        assert!(matches!(
            read_frame::<ResponseEnvelope>(&mut client).await?.0,
            ResponseEnvelope {
                id: 4,
                response: R::Ack
            }
        ));
        Ok(())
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
