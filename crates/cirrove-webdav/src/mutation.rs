use crate::{WebDav, dav, model};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, NodeKind, ProviderError,
    mutation::{
        MutationError as Error, MutationIntent as Intent, MutationProvider,
        MutationReceipt as Receipt, MutationReconciliation, MutationRequest, Result,
    },
};
use reqwest::Method;

fn dispatched(e: ProviderError) -> Error {
    match e {
        ProviderError::VersionChanged | ProviderError::NotFound => Error::Conflict,
        ProviderError::Authentication | ProviderError::Permission | ProviderError::Throttled(_) => {
            e.into()
        }
        _ => Error::Uncertain,
    }
}
impl WebDav {
    fn validate_mutation(&self, r: &MutationRequest) -> Result<()> {
        self.check(&r.scope, true)?;
        match r.intent {
            Intent::Relocate { .. } => {
                return Err(Error::Unsupported("WebDAV relocation is disabled"));
            }
            Intent::TrashNativeDocument { .. } => {
                return Err(Error::Unsupported("native document"));
            }
            _ => (),
        }
        r.validate()?;
        if let Some(before) = r.intent.before() {
            let path = model::destination(
                before.parent_id.as_deref().ok_or(Error::Invalid)?,
                &before.name,
            )
            .map_err(|_| Error::Invalid)?;
            if before.package
                || !before.etag.as_deref().is_some_and(model::strong)
                || before
                    .content_version
                    .as_ref()
                    .is_some_and(|s| Some(s) != before.etag.as_ref())
                || model::parse_id(&before.id).map_err(|_| Error::Invalid)?
                    != (path.as_str(), before.kind == NodeKind::Folder)
            {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}
#[async_trait]
impl MutationProvider for WebDav {
    async fn mutate(&self, r: &MutationRequest, cancel: &CancellationToken) -> Result<Receipt> {
        self.validate_mutation(r)?;
        match &r.intent {
            Intent::CreateFolder { parent, name } => {
                let path = model::destination(parent, name).map_err(|_| Error::Invalid)?;
                match self.stat(&path, true, cancel).await {
                    Ok(_) | Err(ProviderError::VersionChanged) => return Err(Error::Conflict),
                    Err(ProviderError::NotFound) => (),
                    Err(e) => return Err(e.into()),
                }
                let req = self
                    .request(
                        Method::from_bytes(b"MKCOL").map_err(|_| Error::Invalid)?,
                        &path,
                        true,
                    )?
                    .header("if-none-match", "*");
                let res = dav::send(req, cancel).await.map_err(dispatched)?;
                if res.status() != 201 {
                    return Err(Error::Uncertain);
                }
                let tag = res
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .filter(|s| model::strong(s))
                    .map(str::to_owned);
                Ok(Receipt::Upsert(model::node(&path, true, 0, tag, 0)))
            }
            Intent::RemoveFolder { before } | Intent::RemoveFile { before } => {
                let (path, folder) = model::parse_id(&before.id)?;
                // WebDAV DELETE can be recursive. Recheck type, revision and
                // the entire immediate listing just before the conditional call.
                let (current, children) =
                    self.find(path, folder, folder, cancel)
                        .await
                        .map_err(|e| match e {
                            ProviderError::NotFound | ProviderError::VersionChanged => {
                                Error::Conflict
                            }
                            _ => e.into(),
                        })?;
                if !children.is_empty()
                    || current.etag != before.etag
                    || current.size != before.size
                {
                    return Err(Error::Conflict);
                }
                let req = self
                    .request(Method::DELETE, path, folder)?
                    .header("if-match", before.etag.as_deref().ok_or(Error::Invalid)?);
                let res = dav::send(req, cancel).await.map_err(dispatched)?;
                if !matches!(res.status().as_u16(), 200 | 204) {
                    return Err(Error::Uncertain);
                }
                Ok(Receipt::Removed {
                    item: before.id.clone(),
                })
            }
            _ => Err(Error::Invalid),
        }
    }
    async fn reconcile_mutation(
        &self,
        r: &MutationRequest,
        _: &CancellationToken,
    ) -> Result<MutationReconciliation> {
        self.validate_mutation(r)?;
        // A path may have been deleted and recreated with the same ETag.
        Ok(MutationReconciliation::Indeterminate)
    }
}
