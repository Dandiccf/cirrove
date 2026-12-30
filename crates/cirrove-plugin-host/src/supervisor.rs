//! One task owns each child's pipes. Losing the stream fails every outstanding
//! operation. The next call opens a fresh session, never replaying a lost write.
use crate::{
    Isolation, PluginAccount, SandboxPolicy, TrustedPlugin, protocol::*, sandbox::Process,
};
use anyhow::{Result, ensure};
use cirrove_core::{CancellationToken, mutation::DeletionSupport};
use secrecy::zeroize::Zeroizing;
use std::{collections::HashMap, time::Duration};
use tokio::{
    process::ChildStdin,
    sync::{Mutex, mpsc, oneshot},
    time::{Instant, timeout},
};

type Reply = Result<(RpcResponse, Zeroizing<Vec<u8>>), WireError>;
struct Job {
    request: RpcRequest,
    payload: Zeroizing<Vec<u8>>,
    reply: oneshot::Sender<Reply>,
}
#[derive(Clone)]
pub(crate) struct Connection {
    queue: mpsc::Sender<Job>,
    shutdown: mpsc::Sender<oneshot::Sender<Reply>>,
    isolation: Isolation,
    deletion: DeletionSupport,
}
pub(crate) struct Supervisor {
    pub plugin: TrustedPlugin,
    pub account: PluginAccount,
    pub policy: SandboxPolicy,
    session: Mutex<Option<Connection>>,
}

pub(crate) fn handshake(plugin: &TrustedPlugin, account: &PluginAccount) -> RpcRequest {
    RpcRequest::Handshake {
        protocol_version: PROTOCOL_VERSION,
        provider_id: plugin.manifest.provider_id.clone(),
        account_id: account.scope.account.clone(),
        config: account.config.clone(),
        write_enabled: account.write_enabled,
    }
}

impl Supervisor {
    pub fn new(plugin: TrustedPlugin, account: PluginAccount, policy: SandboxPolicy) -> Self {
        Self {
            plugin,
            account,
            policy,
            session: Mutex::new(None),
        }
    }
    async fn start(&self) -> Result<Connection> {
        let mut child = Process::spawn(&self.plugin, self.policy, None).await?;
        let mut input = child.take_input()?;
        write_frame(
            &mut input,
            &RequestEnvelope {
                id: 1,
                request: handshake(&self.plugin, &self.account),
            },
            &self.account.secrets.encode()?,
        )
        .await?;
        let (frame, bytes) = read_frame::<ResponseEnvelope>(&mut child.output).await?;
        let RpcResponse::HandshakeOk {
            protocol_version: PROTOCOL_VERSION,
            provider_id,
            deletion,
        } = frame.response
        else {
            anyhow::bail!("plugin refused handshake")
        };
        ensure!(
            frame.id == 1 && bytes.is_empty() && provider_id == self.plugin.manifest.provider_id,
            "bad handshake"
        );
        let isolation = child.isolation;
        let (queue, rx) = mpsc::channel(16);
        let (shutdown, control) = mpsc::channel(1);
        tokio::spawn(async move {
            let _ = run(child, input, rx, control).await;
        });
        Ok(Connection {
            queue,
            shutdown,
            isolation,
            deletion,
        })
    }
    pub async fn session(&self) -> Result<Connection> {
        let mut guard = self.session.lock().await;
        if guard.as_ref().is_none_or(|s| s.queue.is_closed()) {
            *guard = Some(timeout(Duration::from_secs(30), self.start()).await??);
        }
        Ok(guard.as_ref().expect("connected").clone())
    }
    pub async fn connect(&self) -> Result<(Isolation, DeletionSupport)> {
        let s = self.session().await?;
        Ok((s.isolation, s.deletion))
    }
    pub async fn shutdown(&self) {
        if let Some(session) = self.session.lock().await.take() {
            let (reply, rx) = oneshot::channel();
            if session.shutdown.send(reply).await.is_ok() {
                let _ = timeout(Duration::from_secs(3), rx).await;
            }
        }
    }
    pub async fn call(
        &self,
        request: RpcRequest,
        payload: Zeroizing<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Reply {
        let connection = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(WireErrorCode::Cancelled.into()),
            result = self.session() => result.map_err(|_| WireErrorCode::Unavailable)?,
        };
        connection.call(request, payload, cancel).await
    }
}

impl Connection {
    pub async fn call(
        &self,
        request: RpcRequest,
        payload: Zeroizing<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Reply {
        use RpcRequest::*;
        let seconds = match request {
            ReadRange { .. }
            | BeginUpload { .. }
            | UploadChunk { .. }
            | InspectUpload { .. }
            | CommitUpload { .. }
            | AbortUpload { .. }
            | ReconcileUpload { .. } => 300,
            _ => 30,
        };
        let uncertain = matches!(
            request,
            BeginUpload { .. }
                | UploadChunk { .. }
                | CommitUpload { .. }
                | ApplyMutation { .. }
                | DeletePermanently { .. }
                | DispatchShareLink { .. }
        );
        let failure = if uncertain {
            WireErrorCode::Uncertain
        } else {
            WireErrorCode::Unavailable
        };
        let rpc = async {
            let queue = &self.queue;
            let (reply, rx) = oneshot::channel();
            queue
                .send(Job {
                    request,
                    payload,
                    reply,
                })
                .await
                .map_err(|_| failure)?;
            match rx.await {
                Ok(reply) => reply,
                Err(_) => {
                    // The worker drops outstanding replies while unwinding,
                    // just before it drops the receiver. Publish the closed
                    // session before waking callers that can immediately retry.
                    queue.closed().await;
                    Err(failure.into())
                }
            }
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(if uncertain { failure } else { WireErrorCode::Cancelled }.into()),
            result = timeout(Duration::from_secs(seconds), rpc) => result.unwrap_or_else(|_| Err(failure.into())),
        }
    }
}

async fn send(input: &mut ChildStdin, id: u64, request: RpcRequest, bytes: &[u8]) -> Result<()> {
    timeout(
        Duration::from_secs(5),
        write_frame(input, &RequestEnvelope { id, request }, bytes),
    )
    .await??;
    Ok(())
}

async fn run(
    mut process: Process,
    mut input: ChildStdin,
    mut jobs: mpsc::Receiver<Job>,
    mut control: mpsc::Receiver<oneshot::Sender<Reply>>,
) -> Result<()> {
    // Keep draining stdout even while a large upload fills stdin. A bounded
    // response channel prevents either pipe from starving the other.
    let (tx, mut rx) = mpsc::channel(2);
    let response = {
        let reader = async {
            while let Ok((envelope, bytes)) =
                read_frame::<ResponseEnvelope>(&mut process.output).await
            {
                if tx.send((envelope, Zeroizing::new(bytes))).await.is_err() {
                    break;
                }
            }
            drop(tx);
            std::future::pending::<()>().await
        };
        tokio::select! {
            _ = reader => unreachable!(),
            response = multiplex(&mut input, &mut jobs, &mut control, &mut rx) => response?,
        }
    };
    if let Some(reply) = response {
        process.finish().await?;
        let _ = reply.send(Ok((RpcResponse::Ack, Zeroizing::default())));
    }
    Ok(())
}

async fn multiplex(
    input: &mut ChildStdin,
    jobs: &mut mpsc::Receiver<Job>,
    control: &mut mpsc::Receiver<oneshot::Sender<Reply>>,
    frames: &mut mpsc::Receiver<(ResponseEnvelope, Zeroizing<Vec<u8>>)>,
) -> Result<Option<oneshot::Sender<Reply>>> {
    let mut next = 2u64;
    let mut pending = HashMap::<u64, oneshot::Sender<Reply>>::new();
    let mut cancelled = HashMap::<u64, Instant>::new();
    let mut check = tokio::time::interval(Duration::from_millis(50));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut shutdown = None;
    loop {
        let (envelope, bytes) = tokio::select! {
            frame = frames.recv() => frame.ok_or_else(|| anyhow::anyhow!("plugin stream closed"))?,
            // Shutdown must reach the plugin even when every ordinary slot
            // is waiting for a read that only shutdown will cancel.
            reply = control.recv(), if shutdown.is_none() => {
                let Some(reply) = reply else { return Ok(None) };
                send(input, next, RpcRequest::Shutdown, &[]).await?;
                shutdown = Some(next);
                pending.insert(next, reply);
                next += 1;
                continue;
            }
            job = jobs.recv(), if pending.len() < 16 && shutdown.is_none() => {
                let Some(job) = job else { return Ok(None) };
                if job.reply.is_closed() { continue; }
                send(input, next, job.request, &job.payload).await?;
                pending.insert(next, job.reply);
                next += 1;
                continue;
            }
            _ = check.tick(), if !pending.is_empty() || !cancelled.is_empty() => {
                ensure!(
                    cancelled.values().all(|t| t.elapsed() < Duration::from_secs(2)),
                    "plugin ignored cancellation"
                );
                for (&id, reply) in &pending {
                    if reply.is_closed() && !cancelled.contains_key(&id) {
                        send(input, next, RpcRequest::Cancel { target_request_id: id }, &[]).await?;
                        cancelled.insert(id, Instant::now());
                        cancelled.insert(next, Instant::now());
                        next += 1;
                    }
                }
                continue;
            }
        };
        let id = envelope.id;
        let was_cancelled = cancelled.remove(&id).is_some();
        let Some(reply) = pending.remove(&id) else {
            ensure!(
                was_cancelled && matches!(envelope.response, RpcResponse::Ack) && bytes.is_empty(),
                "unexpected response id"
            );
            continue;
        };
        let response = envelope.response;
        let valid = match response {
            RpcResponse::ReadRangeOk => true,
            RpcResponse::VerifiedAccount {
                has_updated_secret_payload: true,
                ..
            } => SealedPluginSecrets::decode(&bytes).is_ok(),
            _ => bytes.is_empty(),
        };
        if !valid {
            let _ = reply.send(Err(WireErrorCode::Protocol.into()));
            return Ok(None);
        }
        if shutdown == Some(id) {
            ensure!(matches!(response, RpcResponse::Ack), "invalid shutdown");
            return Ok(Some(reply));
        }
        let _ = reply.send(match response {
            RpcResponse::Error { mut error } => {
                error.message.clear();
                Err(error)
            }
            _ => Ok((response, bytes)),
        });
    }
}
