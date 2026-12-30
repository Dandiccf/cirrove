//! Shared v1 request scheduling for subprocess providers.
use super::{RpcRequest as Q, RpcResponse as R, WireErrorCode as Code, *};
use cirrove_core::CancellationToken;
use secrecy::zeroize::Zeroizing;
use std::{collections::HashMap, io::ErrorKind, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::{Id, JoinError, JoinSet},
};

type Reply = Result<(RpcResponse, Vec<u8>), WireError>;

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

#[derive(Default)]
struct Pending {
    tasks: JoinSet<Reply>,
    tokens: HashMap<u64, CancellationToken>,
    ids: HashMap<Id, (u64, Option<bool>)>,
    write: Option<bool>,
}

impl Pending {
    async fn respond(
        &mut self,
        result: Result<(Id, Reply), JoinError>,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> anyhow::Result<()> {
        let (task, reply) = match result {
            Ok(pair) => pair,
            Err(e) => (e.id(), Err(Code::Protocol.into())),
        };
        let (id, handshake) = self
            .ids
            .remove(&task)
            .ok_or_else(|| anyhow::anyhow!("unknown request"))?;
        self.tokens.remove(&id);
        let (mut response, bytes) = reply.unwrap_or_else(|error| (R::Error { error }, vec![]));
        let bytes = Zeroizing::new(bytes);
        if let R::Error { error } = &mut response {
            error.message = "plugin request failed".into();
        }
        if matches!(response, R::HandshakeOk { .. }) {
            self.write = handshake;
        }
        write_frame(writer, &ResponseEnvelope { id, response }, &bytes).await?;
        Ok(())
    }
}

/// Keep reading control frames while bounded ordinary requests run. A single
/// writer serializes all replies. Never restart a partially consumed frame.
pub async fn serve_requests<F>(
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    dispatch: impl Fn(Q, Zeroizing<Vec<u8>>, CancellationToken) -> F,
) -> anyhow::Result<()>
where
    F: Future<Output = Reply> + Send + 'static,
{
    let mut pending = Pending::default();
    let shutdown = 'serve: loop {
        let read = read_frame::<RequestEnvelope>(&mut reader);
        tokio::pin!(read);
        let (RequestEnvelope { id, request }, payload) = loop {
            tokio::select! {
                biased;
                Some(result) = pending.tasks.join_next_with_id(), if !pending.tasks.is_empty() => {
                    pending.respond(result, &mut writer).await?;
                }
                frame = &mut read => match frame {
                    Ok(value) => break value,
                    Err(e) if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::UnexpectedEof) => return Ok(()),
                    Err(e) => return Err(e.into()),
                },
            }
        };
        let payload = Zeroizing::new(payload);
        anyhow::ensure!(!pending.tokens.contains_key(&id), "duplicate in-flight id");
        let response = match request {
            Q::Shutdown if payload.is_empty() => break 'serve id,
            Q::Cancel { target_request_id } if payload.is_empty() => {
                if let Some(token) = pending.tokens.get(&target_request_id) {
                    token.cancel()
                }
                R::Ack
            }
            Q::Shutdown | Q::Cancel { .. } => rejected(Code::Invalid),
            Q::Handshake { .. } if pending.write.is_some() || !pending.tasks.is_empty() => {
                rejected(Code::Protocol)
            }
            _ if !payload.is_empty()
                && !matches!(
                    request,
                    Q::Handshake { .. } | Q::VerifyAccount { .. } | Q::UploadChunk { .. }
                ) =>
            {
                rejected(Code::Invalid)
            }
            _ if pending.write.is_none() && !matches!(request, Q::Handshake { .. }) => {
                rejected(Code::Authentication)
            }
            _ if pending.write == Some(false) && mutating(&request) => rejected(Code::Permission),
            _ if pending.tasks.len() >= 32 => rejected(Code::Unavailable),
            _ => {
                let handshake = if let Q::Handshake { write_enabled, .. } = &request {
                    Some(*write_enabled)
                } else {
                    None
                };
                let cancel = CancellationToken::new();
                pending.tokens.insert(id, cancel.clone());
                let call = dispatch(request, payload, cancel.clone());
                let task = pending.tasks.spawn(async move {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(Code::Cancelled.into()),
                        result = call => result,
                    }
                });
                pending.ids.insert(task.id(), (id, handshake));
                continue;
            }
        };
        write_frame(&mut writer, &ResponseEnvelope { id, response }, &[]).await?;
    };
    for token in pending.tokens.values() {
        token.cancel();
    }
    // A timeout poisons the stream. Never acknowledge an incomplete drain.
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(result) = pending.tasks.join_next_with_id().await {
            pending.respond(result, &mut writer).await?;
        }
        write_frame(
            &mut writer,
            &ResponseEnvelope {
                id: shutdown,
                response: R::Ack,
            },
            &[],
        )
        .await?;
        Ok::<_, anyhow::Error>(())
    })
    .await?
}
