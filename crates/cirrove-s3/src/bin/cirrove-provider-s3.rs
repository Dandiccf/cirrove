use cirrove_core::{
    CancellationToken, Cursor, MetadataProvider, NameProblem, ProviderError, ReadProvider,
    mutation::{MutationError, MutationProvider, MutationReconciliation},
    upload::{Reconciliation, UploadError, UploadProvider, UploadStep},
};
use cirrove_plugin_protocol::{
    PROTOCOL_VERSION, RpcRequest as Req, RpcResponse as Res, WireError, WireErrorCode as Code,
    WireMutationReconciliation as Mutation, WireUploadReconciliation as Upload,
    WireUploadStep as Step, serve_requests,
};
use cirrove_s3::{MANIFEST, PLUGIN_PROVIDER_ID, S3};
use secrecy::{ExposeSecret, zeroize::Zeroizing};
use std::{
    io::{self, Write},
    os::fd::AsFd,
    process::ExitCode,
    sync::{Arc, OnceLock},
};

fn error(code: Code) -> WireError {
    WireError {
        code,
        retry_after_ms: None,
        message: "S3 request failed".into(),
    }
}
fn provider(e: ProviderError) -> WireError {
    use ProviderError::*;
    error(match e {
        VersionChanged => Code::VersionChanged,
        Cancelled => Code::Cancelled,
        Authentication => Code::Authentication,
        Permission => Code::Permission,
        NotFound => Code::NotFound,
        CursorExpired => Code::CursorExpired,
        Unavailable => Code::Unavailable,
        Protocol(_) => Code::Protocol,
        Throttled(d) => {
            return WireError {
                retry_after_ms: Some(d.as_millis().min(u64::MAX as u128) as u64),
                ..error(Code::Throttled)
            };
        }
    })
}
fn upload(e: UploadError) -> WireError {
    use UploadError::*;
    error(match e {
        Provider(e) => return provider(e),
        Conflict => Code::Conflict,
        Quota => Code::Quota,
        InsufficientStorage => Code::InsufficientStorage,
        Locked => Code::Locked,
        SessionGone => Code::SessionGone,
        CheckpointInvalid => Code::CheckpointInvalid,
        Invalid => Code::Invalid,
        Unsupported(_) => Code::Unsupported,
        CreateNotSent(_) => Code::CreateNotSent,
        Uncertain | UnexpectedStatus(_) => Code::Uncertain,
        _ => Code::PolicyRestricted,
    })
}
fn mutation(e: MutationError) -> WireError {
    use MutationError::*;
    error(match e {
        Provider(e) => return provider(e),
        Conflict => Code::Conflict,
        Quota => Code::Quota,
        InsufficientStorage => Code::InsufficientStorage,
        Locked => Code::Locked,
        Invalid => Code::Invalid,
        Unsupported(_) => Code::Unsupported,
        CreateNotSent(_) => Code::CreateNotSent,
        Uncertain => Code::Uncertain,
        _ => Code::PolicyRestricted,
    })
}
fn step(out: Result<UploadStep, UploadError>) -> Result<Res, WireError> {
    Ok(Res::UploadStepOk {
        step: match out.map_err(upload)? {
            UploadStep::Continue(p) => Step::Continue {
                checkpoint: p.checkpoint.expose_secret().into(),
                next_offset: p.offset,
                chunk_length: p.length,
            },
            UploadStep::Commit(c) => Step::ReadyToCommit {
                checkpoint: c.expose_secret().into(),
            },
            UploadStep::Complete(node) => Step::Complete { node },
            _ => return Err(error(Code::Unsupported)),
        },
    })
}

struct Plugin {
    client: OnceLock<S3>,
    loopback: bool,
}
impl Plugin {
    async fn dispatch(
        &self,
        req: Req,
        mut payload: Zeroizing<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Result<(Res, Vec<u8>), WireError> {
        let connect = if self.loopback {
            S3::test_loopback
        } else {
            S3::new
        };
        let response = match req {
            Req::Handshake {
                protocol_version,
                provider_id,
                account_id,
                config,
                write_enabled,
            } => {
                if protocol_version != PROTOCOL_VERSION || provider_id != PLUGIN_PROVIDER_ID {
                    return Err(error(Code::Protocol));
                }
                let s = connect(&account_id, &config, &payload, write_enabled).map_err(provider)?;
                let deletion = s.deletion();
                self.client.set(s).map_err(|_| error(Code::Protocol))?;
                Res::HandshakeOk {
                    protocol_version,
                    provider_id,
                    deletion,
                }
            }
            req => {
                let s = self
                    .client
                    .get()
                    .ok_or_else(|| error(Code::Authentication))?;
                match req {
                    Req::VerifyAccount {
                        config,
                        write_enabled,
                    } => {
                        let s = connect("verification", &config, &payload, write_enabled)
                            .map_err(provider)?;
                        Res::VerifiedAccount {
                            account: s.verify(cancel).await.map_err(provider)?,
                            has_updated_secret_payload: false,
                        }
                    }
                    Req::ValidateName { name } => {
                        let problem = cirrove_s3::name_problem(&name);
                        Res::NameValidation {
                            too_long: matches!(problem, Some(NameProblem::TooLong)).then_some(true),
                            invalid_reason: if let Some(NameProblem::Invalid(s)) = problem {
                                Some(s.into())
                            } else {
                                None
                            },
                        }
                    }
                    Req::Node { scope, id } => Res::NodeOk {
                        node: s.node(&scope, &id, cancel).await.map_err(provider)?,
                    },
                    Req::Children {
                        scope,
                        parent,
                        cursor,
                    } => {
                        let page = s
                            .children(&scope, &parent, cursor.map(Cursor).as_ref(), cancel)
                            .await
                            .map_err(provider)?;
                        Res::ChildrenPage {
                            nodes: page.nodes,
                            next_cursor: page.next.map(|c| c.0),
                        }
                    }
                    Req::Changes { scope, cursor } => {
                        let page = s
                            .changes(&scope, cursor.map(Cursor).as_ref(), cancel)
                            .await
                            .map_err(provider)?;
                        Res::ChangesPage {
                            changes: page.changes,
                            cursor: page.checkpoint.cursor().0.clone(),
                            complete: page.checkpoint.complete(),
                        }
                    }
                    Req::ReadRange {
                        scope,
                        node,
                        offset,
                        length,
                    } => {
                        return Ok((
                            Res::ReadRangeOk,
                            s.read_range(&scope, &node, offset, length, cancel)
                                .await
                                .map_err(provider)?,
                        ));
                    }
                    Req::ItemWebUrl { scope, id } => Res::WebUrlOk {
                        url: s
                            .item_web_url(&scope, &id, cancel)
                            .await
                            .map_err(provider)?,
                    },
                    Req::BeginUpload { request } => step(s.begin_upload(&request, cancel).await)?,
                    Req::UploadChunk {
                        request,
                        checkpoint,
                        offset,
                    } => step(
                        s.upload_part(
                            &request,
                            &checkpoint.into(),
                            offset,
                            std::mem::take(&mut *payload),
                            cancel,
                        )
                        .await,
                    )?,
                    Req::InspectUpload {
                        request,
                        checkpoint,
                    } => step(s.inspect_upload(&request, &checkpoint.into(), cancel).await)?,
                    Req::CommitUpload {
                        request,
                        checkpoint,
                    } => step(s.commit_upload(&request, &checkpoint.into(), cancel).await)?,
                    Req::AbortUpload {
                        request,
                        checkpoint,
                    } => {
                        s.abort_upload(&request, &checkpoint.into(), cancel)
                            .await
                            .map_err(upload)?;
                        Res::AbortedOk
                    }
                    Req::ReconcileUpload {
                        request,
                        checkpoint,
                    } => Res::UploadReconciled {
                        reconciliation: match s
                            .reconcile_upload(&request, checkpoint.map(Into::into).as_ref(), cancel)
                            .await
                            .map_err(upload)?
                        {
                            Reconciliation::Committed(node) => Upload::Committed { node },
                            Reconciliation::Uncommitted => Upload::Uncommitted,
                            Reconciliation::Conflict => Upload::Conflict,
                            _ => return Err(error(Code::Unsupported)),
                        },
                    },
                    Req::ApplyMutation { request } => Res::MutationApplied {
                        receipt: s.mutate(&request, cancel).await.map_err(mutation)?,
                    },
                    Req::ReconcileMutation { request } => Res::MutationReconciled {
                        reconciliation: match s
                            .reconcile_mutation(&request, cancel)
                            .await
                            .map_err(mutation)?
                        {
                            MutationReconciliation::Applied(receipt) => {
                                Mutation::Applied { receipt }
                            }
                            MutationReconciliation::Conflict => Mutation::Conflict,
                            MutationReconciliation::Uncommitted => Mutation::NotApplied,
                            _ => return Err(error(Code::Uncertain)),
                        },
                    },
                    _ => return Err(error(Code::Unsupported)),
                }
            }
        };
        Ok((response, vec![]))
    }
}

async fn serve(loopback: bool) -> anyhow::Result<()> {
    std::panic::set_hook(Box::new(|_| {}));
    let plugin = Arc::new(Plugin {
        client: OnceLock::new(),
        loopback,
    });
    let input = std::fs::File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let output = std::fs::File::from(io::stdout().as_fd().try_clone_to_owned()?);
    serve_requests(
        tokio::fs::File::from_std(input),
        tokio::fs::File::from_std(output),
        move |request, payload, cancel| {
            let plugin = plugin.clone();
            async move { plugin.dispatch(request, payload, &cancel).await }
        },
    )
    .await
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let result = match &args[..] {
        [] => serve(false).await,
        [flag] if flag == "--test-loopback" => serve(true).await,
        [flag] if flag == "--manifest" => io::stdout()
            .write_all(MANIFEST.as_bytes())
            .map_err(Into::into),
        _ => return ExitCode::FAILURE,
    };
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
