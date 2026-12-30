use crate::{
    S3, model,
    transport::{Request, header},
};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Node, NodeKind, ProviderError,
    mutation::{
        MutationError as Error, MutationIntent as Intent, MutationProvider,
        MutationReceipt as Receipt, MutationReconciliation as Outcome, MutationRequest, Result,
    },
};
use reqwest::Method;

const RELOCATE: &str = "object relocation changes key-derived identity";

fn dispatched(e: ProviderError) -> Error {
    match e {
        ProviderError::VersionChanged | ProviderError::NotFound => Error::Conflict,
        ProviderError::Authentication | ProviderError::Permission | ProviderError::Throttled(_) => {
            e.into()
        }
        _ => Error::Uncertain,
    }
}
fn source(before: &Node) -> Result<(&str, &str)> {
    let key = model::object(&before.id).map_err(|_| Error::Invalid)?;
    let tag =
        model::etag(before.etag.as_deref().ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)?;
    Ok((key, tag))
}
impl S3 {
    fn validate_mutation(&self, r: &MutationRequest) -> Result<()> {
        self.check(&r.scope, true)?;
        r.validate()?;
        if matches!(r.intent, Intent::Relocate { .. }) {
            return Err(Error::Unsupported(RELOCATE));
        }
        if matches!(r.intent, Intent::TrashNativeDocument { .. }) {
            return Err(Error::Unsupported("package"));
        }
        if let Some(before) = r.intent.before() {
            let key = model::destination(
                before.parent_id.as_deref().ok_or(Error::Invalid)?,
                &before.name,
            )
            .map_err(|_| Error::Invalid)?;
            let expected = if before.kind == NodeKind::Folder {
                format!("dir:{key}")
            } else {
                format!("obj:{key}")
            };
            if before.package
                || before.id != expected
                || before
                    .content_version
                    .as_ref()
                    .is_some_and(|v| Some(v) != before.etag.as_ref())
            {
                return Err(Error::Invalid);
            }
            model::etag(before.etag.as_deref().ok_or(Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
        }
        Ok(())
    }
    async fn observed(&self, key: &str, cancel: &CancellationToken) -> Result<Option<Node>> {
        match self.head(key, cancel).await {
            Ok((node, _)) => Ok(Some(node)),
            Err(ProviderError::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    async fn vacant(&self, parent: &str, name: &str, cancel: &CancellationToken) -> Result<String> {
        let key = model::destination(parent, name).map_err(|_| Error::Invalid)?;
        if self.observed(&key, cancel).await?.is_some() || self.has_folder(&key, cancel).await? {
            return Err(Error::Conflict);
        }
        Ok(key)
    }
    async fn delete(&self, key: &str, tag: &str, cancel: &CancellationToken) -> Result<()> {
        let mut req = Request::new(Method::DELETE, Some(key));
        req.headers.insert("if-match", tag.into());
        req.send(self, cancel).await.map_err(dispatched)?;
        Ok(())
    }
    async fn check_source(&self, before: &Node, cancel: &CancellationToken) -> Result<()> {
        let (key, _) = source(before)?;
        let current = self.observed(key, cancel).await?.ok_or(Error::Conflict)?;
        if before.etag != current.etag || before.size != current.size {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
#[async_trait]
impl MutationProvider for S3 {
    async fn mutate(&self, r: &MutationRequest, cancel: &CancellationToken) -> Result<Receipt> {
        self.validate_mutation(r)?;
        match &r.intent {
            Intent::CreateFolder { parent, name } => {
                let marker = format!("{}/", self.vacant(parent, name, cancel).await?);
                let mut req = Request::new(Method::PUT, Some(&marker));
                req.headers.insert("if-none-match", "*".into());
                let res = req.send(self, cancel).await.map_err(dispatched)?;
                let tag = header(&res, "etag").ok_or(Error::Uncertain)?;
                Ok(Receipt::Upsert(
                    model::node(&marker, 0, Some(tag), 0).map_err(|_| Error::Uncertain)?,
                ))
            }
            Intent::RemoveFolder { before } => {
                let dir = model::folder(&before.id)?;
                let page = self.list(&dir, None, true, 2, cancel).await?;
                if page.next.is_some()
                    || !page.nodes.is_empty()
                    || page.marker.as_ref().and_then(|n| n.etag.as_ref()) != before.etag.as_ref()
                {
                    return Err(Error::Conflict);
                }
                self.delete(&dir, before.etag.as_deref().ok_or(Error::Invalid)?, cancel)
                    .await?;
                Ok(Receipt::Removed {
                    item: before.id.clone(),
                })
            }
            Intent::RemoveFile { before } => {
                let (key, tag) = source(before)?;
                self.check_source(before, cancel).await?;
                self.delete(key, tag, cancel).await?;
                Ok(Receipt::Removed {
                    item: before.id.clone(),
                })
            }
            Intent::Relocate { .. } => Err(Error::Unsupported(RELOCATE)),
            Intent::TrashNativeDocument { .. } => Err(Error::Unsupported("package")),
        }
    }
    async fn reconcile_mutation(
        &self,
        r: &MutationRequest,
        cancel: &CancellationToken,
    ) -> Result<Outcome> {
        self.validate_mutation(r)?;
        match &r.intent {
            Intent::CreateFolder { parent, name } => {
                let key = model::destination(parent, name)?;
                if self.observed(&key, cancel).await?.is_some() {
                    return Ok(Outcome::Conflict);
                }
                if self.has_folder(&key, cancel).await? {
                    return Ok(Outcome::Indeterminate);
                }
                Ok(Outcome::Uncommitted)
            }
            Intent::Relocate { .. } => Err(Error::Unsupported(RELOCATE)),
            Intent::RemoveFolder { before } | Intent::RemoveFile { before } => {
                let key = if before.kind == NodeKind::Folder {
                    model::folder(&before.id)?
                } else {
                    source(before)?.0.into()
                };
                match self.observed(&key, cancel).await? {
                    Some(n) if n.etag == before.etag && n.size == before.size => {
                        Ok(Outcome::Uncommitted)
                    }
                    Some(_) => Ok(Outcome::Conflict),
                    None => Ok(Outcome::Indeterminate),
                }
            }
            Intent::TrashNativeDocument { .. } => Err(Error::Unsupported("package")),
        }
    }
}
