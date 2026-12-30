use super::*;
use cirrove_core::{
    mutation::{
        self, MutationError as M, MutationIntent, MutationProvider, MutationReceipt,
        MutationReconciliation, MutationRequest,
    },
    upload::{
        self, Reconciliation, UploadError as U, UploadIntent, UploadProgress, UploadProvider,
        UploadRequest, UploadStep,
    },
};

fn checkpoint(raw: String) -> upload::Result<SecretString> {
    if raw.is_empty() || raw.len() > MAX_HEADER_BYTES / 2 {
        return Err(U::CheckpointInvalid);
    }
    Ok(raw.into())
}
fn complete(r: &UploadRequest, n: Node) -> upload::Result<Node> {
    let owner = match &r.intent {
        UploadIntent::Create { parent, name } => {
            n.parent_id.as_ref() == Some(parent) && n.name == *name
        }
        UploadIntent::Replace { item, .. } => n.id == *item,
    };
    if !owner
        || !valid_node(&n, &r.scope)
        || n.kind != NodeKind::File
        || n.size != r.size
        || n.package
        || n.etag.as_deref().is_none_or(|tag| !valid_id(tag))
    {
        return Err(U::Uncertain);
    }
    Ok(n)
}
fn step(r: &UploadRequest, response: R) -> upload::Result<UploadStep> {
    let R::UploadStepOk { step } = response else {
        return Err(U::Uncertain);
    };
    Ok(match step {
        WireUploadStep::Prepared { checkpoint: s, .. } => UploadStep::Prepared(checkpoint(s)?),
        WireUploadStep::Continue {
            checkpoint: s,
            next_offset,
            chunk_length,
        } => {
            if chunk_length == 0
                || chunk_length as usize > MAX_PAYLOAD_BYTES
                || next_offset
                    .checked_add(chunk_length as u64)
                    .is_none_or(|end| end > r.size)
            {
                return Err(U::CheckpointInvalid);
            }
            UploadStep::Continue(UploadProgress {
                checkpoint: checkpoint(s)?,
                offset: next_offset,
                length: chunk_length,
            })
        }
        WireUploadStep::ReadyToCommit { checkpoint: s } => UploadStep::Commit(checkpoint(s)?),
        WireUploadStep::Complete { node } => UploadStep::Complete(complete(r, node)?),
    })
}
fn receipt(r: &MutationRequest, value: MutationReceipt) -> mutation::Result<MutationReceipt> {
    if !r.accepts(&value) || matches!(&value,MutationReceipt::Upsert(n) if !valid_node(n,&r.scope))
    {
        return Err(M::Uncertain);
    }
    Ok(value)
}
impl RemotePluginProvider {
    fn upload(&self, r: &UploadRequest) -> upload::Result<()> {
        r.require_file_bytes()?;
        self.check(&r.scope, &r.scope.collection)?;
        match r.intent {
            UploadIntent::Replace { .. } if !self.caps().write_replace_if_match => {
                Err(U::Unsupported("plugin lacks conditional replace"))
            }
            UploadIntent::Create { .. } if !self.caps().write_create => {
                Err(U::Unsupported("plugin lacks create"))
            }
            _ if !self.writable() => Err(ProviderError::Permission.into()),
            _ => Ok(()),
        }
    }
    fn mutation(&self, r: &MutationRequest) -> mutation::Result<()> {
        r.validate()?;
        self.check(&r.scope, &r.scope.collection)?;
        let caps = self.caps();
        let supported = match &r.intent {
            MutationIntent::CreateFolder { .. } => caps.folder_create,
            MutationIntent::Relocate { before, parent, .. } if before.kind == NodeKind::Folder => {
                if before.parent_id.as_ref() == Some(parent) {
                    self.supports_same_parent_folder_rename()
                } else {
                    self.supports_cross_parent_folder_move()
                }
            }
            MutationIntent::Relocate { .. } => self.supports_file_relocate(),
            MutationIntent::RemoveFile { .. } => caps.file_remove,
            MutationIntent::RemoveFolder { .. } => caps.empty_folder_remove,
            MutationIntent::TrashNativeDocument { .. } => false,
        };
        if !self.writable() || !supported {
            return Err(M::Unsupported("plugin mutation"));
        }
        Ok(())
    }
}
#[async_trait]
impl UploadProvider for RemotePluginProvider {
    async fn begin_upload(
        &self,
        r: &UploadRequest,
        c: &CancellationToken,
    ) -> upload::Result<UploadStep> {
        self.upload(r)?;
        step(r, self.rpc(Q::BeginUpload { request: r.clone() }, c).await?)
    }
    async fn inspect_upload(
        &self,
        r: &UploadRequest,
        s: &SecretString,
        c: &CancellationToken,
    ) -> upload::Result<UploadStep> {
        self.upload(r)?;
        step(
            r,
            self.rpc(
                Q::InspectUpload {
                    request: r.clone(),
                    checkpoint: s.expose_secret().into(),
                },
                c,
            )
            .await?,
        )
    }
    async fn upload_part(
        &self,
        r: &UploadRequest,
        s: &SecretString,
        offset: u64,
        bytes: Vec<u8>,
        c: &CancellationToken,
    ) -> upload::Result<UploadStep> {
        self.upload(r)?;
        if bytes.len() > MAX_PAYLOAD_BYTES
            || offset
                .checked_add(bytes.len() as u64)
                .is_none_or(|end| end > r.size)
        {
            return Err(U::Invalid);
        }
        let (reply, payload) = self
            .supervisor
            .call(
                Q::UploadChunk {
                    request: r.clone(),
                    checkpoint: s.expose_secret().into(),
                    offset,
                },
                bytes.into(),
                c,
            )
            .await?;
        if !payload.is_empty() {
            return Err(U::Uncertain);
        }
        step(r, reply)
    }
    async fn commit_upload(
        &self,
        r: &UploadRequest,
        s: &SecretString,
        c: &CancellationToken,
    ) -> upload::Result<UploadStep> {
        self.upload(r)?;
        step(
            r,
            self.rpc(
                Q::CommitUpload {
                    request: r.clone(),
                    checkpoint: s.expose_secret().into(),
                },
                c,
            )
            .await?,
        )
    }
    async fn reconcile_upload(
        &self,
        r: &UploadRequest,
        s: Option<&SecretString>,
        c: &CancellationToken,
    ) -> upload::Result<Reconciliation> {
        self.upload(r)?;
        let R::UploadReconciled { reconciliation } = self
            .rpc(
                Q::ReconcileUpload {
                    request: r.clone(),
                    checkpoint: s.map(|v| v.expose_secret().into()),
                },
                c,
            )
            .await?
        else {
            return Err(U::Uncertain);
        };
        Ok(match reconciliation {
            WireUploadReconciliation::Committed { node } => {
                Reconciliation::Committed(complete(r, node)?)
            }
            WireUploadReconciliation::Uncommitted => Reconciliation::Uncommitted,
            WireUploadReconciliation::Conflict => Reconciliation::Conflict,
        })
    }
}
#[async_trait]
impl MutationProvider for RemotePluginProvider {
    fn deletion(&self) -> DeletionSupport {
        self.deletion
    }
    fn supports_empty_folder_removal(&self) -> bool {
        self.writable() && self.caps().empty_folder_remove
    }
    async fn mutate(
        &self,
        r: &MutationRequest,
        c: &CancellationToken,
    ) -> mutation::Result<MutationReceipt> {
        self.mutation(r)?;
        let R::MutationApplied { receipt: value } =
            self.rpc(Q::ApplyMutation { request: r.clone() }, c).await?
        else {
            return Err(M::Uncertain);
        };
        receipt(r, value)
    }
    async fn reconcile_mutation(
        &self,
        r: &MutationRequest,
        c: &CancellationToken,
    ) -> mutation::Result<MutationReconciliation> {
        self.mutation(r)?;
        let R::MutationReconciled { reconciliation } = self
            .rpc(Q::ReconcileMutation { request: r.clone() }, c)
            .await?
        else {
            return Err(M::Uncertain);
        };
        Ok(match reconciliation {
            WireMutationReconciliation::Applied { receipt: value } => {
                MutationReconciliation::Applied(receipt(r, value)?)
            }
            WireMutationReconciliation::NotApplied => MutationReconciliation::Uncommitted,
            WireMutationReconciliation::Conflict => MutationReconciliation::Conflict,
        })
    }
    async fn delete_permanently(
        &self,
        s: &Scope,
        item: &str,
        etag: Option<&str>,
        deadline: Option<tokio::time::Instant>,
        c: &CancellationToken,
    ) -> mutation::Result<()> {
        self.check(s, item)?;
        if !self.deletion.permanent {
            return Err(M::Unsupported("permanent deletion"));
        }
        let call = self.rpc(
            Q::DeletePermanently {
                scope: s.clone(),
                item: item.into(),
                etag: mutation::permanent_delete_version(etag)?.into(),
            },
            c,
        );
        let result = if let Some(limit) = deadline {
            if limit <= tokio::time::Instant::now() {
                return Err(M::Invalid);
            }
            tokio::time::timeout_at(limit, call)
                .await
                .map_err(|_| M::Uncertain)?
        } else {
            call.await
        }?;
        if !matches!(result, R::DeletedPermanentlyOk) {
            return Err(M::Uncertain);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_checkpoints_are_secret_and_ranges_are_bounded() {
        let r = UploadRequest {
            scope: Scope {
                provider: "ext.acme.test".into(),
                account: "a".into(),
                collection: "c".into(),
            },
            representation: Default::default(),
            intent: UploadIntent::Create {
                parent: "root".into(),
                name: "file".into(),
            },
            size: 12,
            sha256: "0".repeat(64),
        };
        let next = |next_offset| {
            step(
                &r,
                R::UploadStepOk {
                    step: WireUploadStep::Continue {
                        checkpoint: "sentinel".into(),
                        next_offset,
                        chunk_length: 4,
                    },
                },
            )
        };
        assert!(matches!(next(9), Err(U::CheckpointInvalid)));
        assert!(matches!(next(u64::MAX), Err(U::CheckpointInvalid)));
        let good = next(8).expect("progress");
        assert!(!format!("{good:?}").contains("sentinel"));
        let UploadStep::Continue(p) = good else {
            panic!("missing progress")
        };
        assert_eq!(p.checkpoint.expose_secret(), "sentinel");
        for wire in [
            WireUploadStep::Prepared {
                checkpoint: "sentinel".into(),
                next_offset: 0,
                chunk_length: 4,
            },
            WireUploadStep::ReadyToCommit {
                checkpoint: "sentinel".into(),
            },
        ] {
            let result = step(&r, R::UploadStepOk { step: wire }).expect("checkpoint");
            assert!(!format!("{result:?}").contains("sentinel"));
            let (UploadStep::Prepared(s) | UploadStep::Commit(s)) = result else {
                panic!("missing checkpoint")
            };
            assert_eq!(s.expose_secret(), "sentinel");
        }
    }
}
