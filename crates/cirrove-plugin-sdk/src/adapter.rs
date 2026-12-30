use super::*;
use cirrove_core::{
    Cursor, NameProblem, ReadProvider,
    mutation::{MutationProvider, MutationReconciliation},
    notifications::{ChangeHintSender, WatchEnd},
    sharing::{PreparedShareLink, ShareLinkParams},
    upload::{Reconciliation, UploadProvider, UploadStep},
};
use secrecy::ExposeSecret;

/// Wrap an already configured provider. Enable each optional write interface explicitly.
pub struct CoreProviderPlugin<P> {
    provider: Arc<P>,
    uploads: Option<Arc<dyn UploadProvider>>,
    mutations: Option<Arc<dyn MutationProvider>>,
    account: Option<VerifiedPluginAccount>,
    shares: tokio::sync::Mutex<HashMap<String, Box<dyn PreparedShareLink>>>,
    sequence: std::sync::atomic::AtomicU64,
}
impl<P: ReadProvider + 'static> CoreProviderPlugin<P> {
    pub fn new(provider: P) -> Self {
        Self::from_arc(Arc::new(provider))
    }
    pub fn from_arc(provider: Arc<P>) -> Self {
        Self {
            provider,
            uploads: None,
            mutations: None,
            account: None,
            shares: Default::default(),
            sequence: Default::default(),
        }
    }
    pub fn with_uploads(mut self) -> Self
    where
        P: UploadProvider,
    {
        self.uploads = Some(self.provider.clone());
        self
    }
    pub fn with_mutations(mut self) -> Self
    where
        P: MutationProvider,
    {
        self.mutations = Some(self.provider.clone());
        self
    }
    pub fn with_verified_account(mut self, account: VerifiedPluginAccount) -> Self {
        self.account = Some(account);
        self
    }
}

fn step(step: UploadStep) -> Result<R, WireError> {
    Ok(R::UploadStepOk {
        step: match step {
            UploadStep::Prepared(s) => WireUploadStep::Prepared {
                checkpoint: s.expose_secret().into(),
                next_offset: 0,
                chunk_length: 0,
            },
            UploadStep::Continue(p) => WireUploadStep::Continue {
                checkpoint: p.checkpoint.expose_secret().into(),
                next_offset: p.offset,
                chunk_length: p.length,
            },
            UploadStep::Commit(s) => WireUploadStep::ReadyToCommit {
                checkpoint: s.expose_secret().into(),
            },
            UploadStep::Complete(node) => WireUploadStep::Complete { node },
            _ => return Err(Code::Unsupported.into()),
        },
    })
}

#[async_trait]
impl<P: ReadProvider + 'static> ExternalPlugin for CoreProviderPlugin<P> {
    fn provider_id(&self) -> &str {
        self.provider.provider_id()
    }
    async fn handshake(
        &self,
        _: &str,
        _: Config,
        write: bool,
        _: SealedPluginSecrets,
    ) -> Result<DeletionSupport, WireError> {
        Ok(self
            .mutations
            .as_ref()
            .filter(|_| write)
            .map(|p| p.deletion())
            .unwrap_or_default())
    }
    async fn verify_account(
        &self,
        _: Config,
        _: bool,
        _: SealedPluginSecrets,
        _: &CancellationToken,
    ) -> Verification {
        Ok((self.account.clone().ok_or(Code::Unsupported)?, None))
    }
    async fn handle(&self, q: Q, bytes: Vec<u8>, cancel: &CancellationToken) -> Reply {
        let p = &self.provider;
        let upload = || self.uploads.as_ref().ok_or(Code::Unsupported);
        let mutation = || self.mutations.as_ref().ok_or(Code::Unsupported);
        let r = match q {
            Q::Changes { scope, cursor } => {
                let page = p
                    .changes(&scope, cursor.map(Cursor).as_ref(), cancel)
                    .await?;
                R::ChangesPage {
                    changes: page.changes,
                    cursor: page.checkpoint.cursor().0.clone(),
                    complete: page.checkpoint.complete(),
                }
            }
            Q::PollChangeHint { scope } => {
                let (sender, mut hints) = ChangeHintSender::channel();
                let changed = tokio::select! {
                    result = p.watch_changes(&scope, sender, cancel) => match result? {
                        WatchEnd::Unsupported => return Err(Code::Unsupported.into()),
                        WatchEnd::Renew => true,
                    },
                    result = hints.wait_for(|h| h.generation != 0) => result.is_ok(),
                    _ = tokio::time::sleep(std::time::Duration::from_secs(20)) => false,
                };
                R::ChangeHint { changed }
            }
            Q::Node { scope, id } => R::NodeOk {
                node: p.node(&scope, &id, cancel).await?,
            },
            Q::Children {
                scope,
                parent,
                cursor,
            } => {
                let page = p
                    .children(&scope, &parent, cursor.map(Cursor).as_ref(), cancel)
                    .await?;
                R::ChildrenPage {
                    nodes: page.nodes,
                    next_cursor: page.next.map(|c| c.0),
                }
            }
            Q::ReadRange {
                scope,
                node,
                offset,
                length,
            } => {
                if length as usize > MAX_PAYLOAD_BYTES {
                    return Err(Code::Invalid.into());
                }
                return Ok((
                    R::ReadRangeOk,
                    p.read_range(&scope, &node, offset, length, cancel).await?,
                ));
            }
            Q::ValidateName { name } => {
                let problem = p.name_problem(&name);
                R::NameValidation {
                    too_long: matches!(problem, Some(NameProblem::TooLong)).then_some(true),
                    invalid_reason: matches!(problem, Some(NameProblem::Invalid(_)))
                        .then(|| "invalid name".into()),
                }
            }
            Q::BeginUpload { request } => step(upload()?.begin_upload(&request, cancel).await?)?,
            Q::UploadChunk {
                request,
                checkpoint,
                offset,
            } => step(
                upload()?
                    .upload_part(&request, &checkpoint.into(), offset, bytes, cancel)
                    .await?,
            )?,
            Q::InspectUpload {
                request,
                checkpoint,
            } => step(
                upload()?
                    .inspect_upload(&request, &checkpoint.into(), cancel)
                    .await?,
            )?,
            Q::CommitUpload {
                request,
                checkpoint,
            } => step(
                upload()?
                    .commit_upload(&request, &checkpoint.into(), cancel)
                    .await?,
            )?,
            Q::ReconcileUpload {
                request,
                checkpoint,
            } => R::UploadReconciled {
                reconciliation: match upload()?
                    .reconcile_upload(&request, checkpoint.map(Into::into).as_ref(), cancel)
                    .await?
                {
                    Reconciliation::Committed(node) => WireUploadReconciliation::Committed { node },
                    Reconciliation::Uncommitted => WireUploadReconciliation::Uncommitted,
                    Reconciliation::Conflict => WireUploadReconciliation::Conflict,
                    _ => return Err(Code::Uncertain.into()),
                },
            },
            Q::ApplyMutation { request } => R::MutationApplied {
                receipt: mutation()?.mutate(&request, cancel).await?,
            },
            Q::ReconcileMutation { request } => R::MutationReconciled {
                reconciliation: match mutation()?.reconcile_mutation(&request, cancel).await? {
                    MutationReconciliation::Applied(receipt)
                    | MutationReconciliation::AppliedWithVerifiedContent { receipt, .. } => {
                        WireMutationReconciliation::Applied { receipt }
                    }
                    MutationReconciliation::Uncommitted => WireMutationReconciliation::NotApplied,
                    MutationReconciliation::Conflict => WireMutationReconciliation::Conflict,
                    MutationReconciliation::Indeterminate => return Err(Code::Uncertain.into()),
                },
            },
            Q::DeletePermanently { scope, item, etag } => {
                mutation()?
                    .delete_permanently(&scope, &item, Some(&etag), None, cancel)
                    .await?;
                R::DeletedPermanentlyOk
            }
            Q::ItemWebUrl { scope, id } => R::WebUrlOk {
                url: p.item_web_url(&scope, &id, cancel).await?,
            },
            Q::ItemSharing { scope, id, tenant } => {
                let inquiry = p.item_sharing(&scope, &id, &tenant, cancel).await?;
                R::ShareInquiryOk {
                    inquiry: WireShareInquiry {
                        item_name: inquiry.item_name,
                        url: inquiry.url,
                        native: inquiry.native,
                        restriction: inquiry.restriction,
                    },
                }
            }
            Q::PrepareShareLink { request } => {
                let params = ShareLinkParams {
                    confirmation: request.confirmation,
                    audience: request.audience,
                    access: request.access,
                    expires_on: request.expires_on,
                };
                let share = p
                    .prepare_share_link(&request.scope, &request.tenant, &params, cancel)
                    .await?;
                let mut shares = self.shares.lock().await;
                if shares.len() >= 64 {
                    return Err(Code::Unavailable.into());
                }
                let prepared_token = self
                    .sequence
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    .to_string();
                shares.insert(prepared_token.clone(), share);
                R::SharePreparedOk { prepared_token }
            }
            Q::DispatchShareLink { prepared_token } => {
                let share = self
                    .shares
                    .lock()
                    .await
                    .remove(&prepared_token)
                    .ok_or(Code::Invalid)?;
                R::ShareCreatedOk {
                    url: share.dispatch(cancel).await?.url,
                }
            }
            _ => return Err(Code::Unsupported.into()),
        };
        Ok((r, vec![]))
    }
}
