use crate::{
    BAD_RESPONSE, INVALID, PLUGIN_PROVIDER_ID, ROOT_ID, Result, S3, model, sigv4,
    transport::{Request, bounded, field, header, parse, xml},
};
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, Change, ChangePage, Checkpoint, Cursor, DirectoryPage, FeedMode,
    MetadataProvider, NameProblem, Node, NodeKind, ProviderError, ReadProvider, Scope,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) struct Listing {
    pub nodes: Vec<Node>,
    pub next: Option<Cursor>,
    pub marker: Option<Node>,
}
#[derive(Serialize, Deserialize)]
struct Continuation {
    token: Option<String>,
    previous: String,
}

impl S3 {
    pub(crate) async fn list(
        &self,
        dir: &str,
        cursor: Option<&Cursor>,
        children: bool,
        limit: u32,
        cancel: &CancellationToken,
    ) -> Result<Listing> {
        let prefix = format!("{}{dir}", self.prefix);
        if prefix.len() > 1024 {
            return Err(INVALID);
        }
        let mut req = Request::new(Method::GET, None);
        let max = limit.to_string();
        req.query = vec![("list-type", "2"), ("prefix", &prefix), ("max-keys", &max)];
        if children {
            req.query.push(("delimiter", "/"))
        }
        let continuation = cursor
            .map(|c| {
                serde_json::from_str::<Continuation>(&c.0).map_err(|_| ProviderError::CursorExpired)
            })
            .transpose()?;
        let mut previous = String::new();
        let start_after;
        if let Some(c) = &continuation {
            if let Some(token) = &c.token {
                req.query.push(("continuation-token", token));
            } else {
                if children || c.previous.is_empty() {
                    return Err(ProviderError::CursorExpired);
                }
                start_after = format!("{}{}", self.prefix, c.previous);
                req.query.push(("start-after", &start_after));
            }
            previous.clone_from(&c.previous);
        }
        let body = xml(req.send(self, cancel).await?, cancel).await?;
        let doc = parse(&body, "ListBucketResult")?;
        let root = doc.root_element();
        let mut nodes = BTreeMap::new();
        let mut marker = None;
        let mut count = 0;
        // Reserve space for the envelope, root and escaped continuation.
        let mut remaining = cirrove_plugin_protocol::MAX_HEADER_BYTES - 64 * 1024;
        for entry in root.children().filter(|n| n.is_element()) {
            let common = entry.has_tag_name("CommonPrefixes");
            if !common && !entry.has_tag_name("Contents") {
                continue;
            }
            count += 1;
            if count > limit {
                return Err(BAD_RESPONSE);
            }
            let full = field(entry, if common { "Prefix" } else { "Key" })?;
            let relative = full.strip_prefix(&prefix).ok_or(BAD_RESPONSE)?;
            let key = full.strip_prefix(&self.prefix).ok_or(BAD_RESPONSE)?;
            if common && (!children || !relative.ends_with('/') || relative == "/") {
                return Err(BAD_RESPONSE);
            }
            if children && relative.strip_suffix('/').unwrap_or(relative).contains('/') {
                return Err(BAD_RESPONSE);
            }
            let node = if common {
                model::node(key, 0, None, 0)?
            } else {
                let size = field(entry, "Size")?.parse().map_err(|_| BAD_RESPONSE)?;
                let modified = chrono::DateTime::parse_from_rfc3339(field(entry, "LastModified")?)
                    .map_err(|_| BAD_RESPONSE)?
                    .timestamp()
                    .max(0) as u64;
                model::node(key, size, Some(field(entry, "ETag")?), modified)?
            };
            if relative.is_empty() {
                if common || node.size != 0 || marker.replace(node).is_some() {
                    return Err(BAD_RESPONSE);
                }
                continue;
            }
            let mut batch = Vec::new();
            if !children {
                // In a lexically ordered S3 listing, a folder's keys are
                // contiguous. Do not overwrite a marker on the previous page.
                for (i, _) in key.match_indices('/') {
                    let ancestor = &key[..=i];
                    if ancestor != key
                        && !previous.starts_with(ancestor)
                        && !nodes.contains_key(ancestor)
                    {
                        batch.push((ancestor, model::node(ancestor, 0, None, 0)?));
                    }
                }
            }
            batch.push((key, node));
            if !children {
                // One key may synthesize hundreds of ancestors. If it won't
                // fit, restart after the last *emitted* key, never after the
                // end of S3's larger page. Keep each key and its parents together.
                let mut cost = 0;
                for (_, n) in &batch {
                    cost += serde_json::to_vec(n).map_err(|_| BAD_RESPONSE)?.len() + 16;
                }
                if cost > remaining {
                    if nodes.is_empty() {
                        return Err(BAD_RESPONSE);
                    }
                    let next = Continuation {
                        token: None,
                        previous,
                    };
                    return Ok(Listing {
                        nodes: nodes.into_values().collect(),
                        marker,
                        next: Some(Cursor(
                            serde_json::to_string(&next).map_err(|_| BAD_RESPONSE)?,
                        )),
                    });
                }
                remaining -= cost;
                previous = key.to_owned();
            }
            for (path, node) in batch {
                if nodes.insert(path.to_owned(), node).is_some() {
                    return Err(BAD_RESPONSE);
                }
            }
        }
        let next = match field(root, "IsTruncated")? {
            "true" => {
                let token = field(root, "NextContinuationToken")?;
                if token.is_empty()
                    || token.len() > 8192
                    || continuation
                        .as_ref()
                        .is_some_and(|c| c.token.as_deref() == Some(token))
                {
                    return Err(BAD_RESPONSE);
                }
                Some(Cursor(
                    serde_json::to_string(&Continuation {
                        token: Some(token.into()),
                        previous,
                    })
                    .map_err(|_| BAD_RESPONSE)?,
                ))
            }
            "false" => None,
            _ => return Err(BAD_RESPONSE),
        };
        Ok(Listing {
            nodes: nodes.into_values().collect(),
            next,
            marker,
        })
    }

    pub(crate) async fn head(
        &self,
        key: &str,
        cancel: &CancellationToken,
    ) -> Result<(Node, reqwest::header::HeaderMap)> {
        let res = Request::new(Method::HEAD, Some(key))
            .send(self, cancel)
            .await?;
        let size = header(&res, "content-length")
            .and_then(|v| v.parse().ok())
            .ok_or(BAD_RESPONSE)?;
        let modified = header(&res, "last-modified")
            .and_then(|s| httpdate::parse_http_date(s).ok())
            .and_then(|d| d.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let node = model::node(
            key,
            size,
            Some(header(&res, "etag").ok_or(BAD_RESPONSE)?),
            modified,
        )?;
        Ok((node, res.headers().clone()))
    }
    pub(crate) async fn has_folder(&self, key: &str, cancel: &CancellationToken) -> Result<bool> {
        let listing = self.list(&format!("{key}/"), None, true, 1, cancel).await?;
        Ok(listing.marker.is_some() || !listing.nodes.is_empty() || listing.next.is_some())
    }
}

#[async_trait]
impl MetadataProvider for S3 {
    fn provider_id(&self) -> &'static str {
        PLUGIN_PROVIDER_ID
    }
    fn feed_mode(&self) -> FeedMode {
        FeedMode::FullSnapshot
    }
    async fn changes(
        &self,
        scope: &Scope,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<ChangePage> {
        self.check(scope, false)?;
        let page = self.list("", cursor, false, 100, cancel).await?;
        let mut changes = Vec::new();
        if cursor.is_none() {
            changes.push(Change::Upsert(model::node("", 0, None, 0)?))
        }
        changes.extend(page.nodes.into_iter().map(Change::Upsert));
        Ok(ChangePage {
            changes,
            checkpoint: match page.next {
                Some(c) => Checkpoint::Continue(c),
                None => Checkpoint::Complete(Cursor("s3-complete".into())),
            },
        })
    }
}
#[async_trait]
impl ReadProvider for S3 {
    fn supports_file_relocate(&self) -> bool {
        false
    }
    fn name_problem(&self, name: &str) -> Option<NameProblem> {
        model::name_problem(name)
    }
    async fn children(
        &self,
        scope: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage> {
        self.check(scope, false)?;
        let page = self
            .list(&model::folder(parent)?, cursor, true, 100, cancel)
            .await?;
        Ok(DirectoryPage {
            nodes: page.nodes,
            next: page.next,
        })
    }
    async fn node(&self, scope: &Scope, id: &str, cancel: &CancellationToken) -> Result<Node> {
        self.check(scope, false)?;
        if id == ROOT_ID {
            return model::node("", 0, None, 0);
        }
        if id.starts_with("dir:") {
            let dir = model::folder(id)?;
            let page = self.list(&dir, None, true, 1, cancel).await?;
            if let Some(marker) = page.marker {
                return Ok(marker);
            }
            if page.nodes.is_empty() {
                return Err(ProviderError::NotFound);
            }
            return model::node(&dir, 0, None, 0);
        }
        Ok(self.head(model::object(id)?, cancel).await?.0)
    }
    async fn read_range(
        &self,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        self.check(scope, false)?;
        let key = model::object(&node.id)?;
        if node.kind != NodeKind::File
            || node.target.is_some()
            || node.package
            || length as usize > cirrove_plugin_protocol::MAX_PAYLOAD_BYTES
        {
            return Err(INVALID);
        }
        let size = node.size;
        let count = (length as u64).min(size.saturating_sub(offset));
        if count == 0 {
            return Ok(vec![]);
        }
        let tag = model::etag(node.etag.as_deref().ok_or(INVALID)?)?;
        if node.content_version.as_deref().is_some_and(|v| v != tag) {
            return Err(ProviderError::VersionChanged);
        }
        let end = offset + count - 1;
        let mut request = Request::new(Method::GET, Some(key));
        request
            .headers
            .insert("range", format!("bytes={offset}-{end}"));
        request.headers.insert("if-match", tag.into());
        let res = request.send(self, cancel).await?;
        if header(&res, "etag") != Some(tag) {
            return Err(ProviderError::VersionChanged);
        }
        if res.status() != 206
            || header(&res, "content-range")
                != Some(format!("bytes {offset}-{end}/{size}").as_str())
            || header(&res, "content-encoding").is_some_and(|v| v != "identity")
        {
            return Err(BAD_RESPONSE);
        }
        let bytes = bounded(res, count as usize, cancel).await?;
        if bytes.len() != count as usize {
            return Err(BAD_RESPONSE);
        }
        Ok(bytes)
    }
    async fn item_web_url(
        &self,
        scope: &Scope,
        id: &str,
        _: &CancellationToken,
    ) -> Result<Option<String>> {
        self.check(scope, false)?;
        let rel = if id.starts_with("obj:") {
            model::object(id)?.to_owned()
        } else {
            model::folder(id)?
        };
        if self.origin.scheme() != "https" {
            return Ok(None);
        }
        let key = format!("{}{rel}", self.prefix);
        let bucket = &self.scope.collection;
        let url = if self
            .origin
            .domain()
            .is_some_and(|h| h.ends_with(".amazonaws.com"))
        {
            let view = if id.starts_with("obj:") {
                "object"
            } else {
                "buckets"
            };
            let origin = format!("https://{}.console.aws.amazon.com", self.signer.region);
            let manifest: cirrove_plugin_protocol::PluginManifest =
                serde_json::from_str(crate::MANIFEST).map_err(|_| INVALID)?;
            if !manifest.allowed_url_origins.contains(&origin) {
                return Ok(None);
            }
            format!(
                "{origin}/s3/{view}/{bucket}?prefix={}",
                sigv4::encode(&key, false)
            )
        } else {
            format!("{}{bucket}/{}", self.origin, sigv4::encode(&key, true))
        };
        Ok(Some(url))
    }
}
