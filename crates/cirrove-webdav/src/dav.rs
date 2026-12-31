use crate::{BAD, Result, WebDav, model};
use cirrove_core::{CancellationToken, Node, NodeKind, ProviderError as Error};
use reqwest::{Method, RequestBuilder, Response};
use roxmltree::{Document, Node as Xml};
use secrecy::ExposeSecret;
use std::{
    collections::HashSet,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PROPS: &str = r#"<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/><d:getlastmodified/></d:prop></d:propfind>"#;

pub async fn send(req: RequestBuilder, cancel: &CancellationToken) -> Result<Response> {
    let res = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(Error::Cancelled),
        res = req.send() => res.map_err(|_| Error::Unavailable)?,
    };
    match res.status().as_u16() {
        200..=299 => Ok(res),
        401 => Err(Error::Authentication),
        403 => Err(Error::Permission),
        404 => Err(Error::NotFound),
        405 | 409 | 412 | 416 => Err(Error::VersionChanged),
        429 | 503 => {
            let retry = res
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| {
                    s.parse().ok().map(Duration::from_secs).or_else(|| {
                        httpdate::parse_http_date(s)
                            .ok()?
                            .duration_since(SystemTime::now())
                            .ok()
                    })
                });
            Err(Error::Throttled(retry.unwrap_or(Duration::from_secs(1))))
        }
        408 | 500..=599 => Err(Error::Unavailable),
        _ => Err(BAD),
    }
}
pub async fn bounded(
    mut res: Response,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    while let Some(chunk) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(Error::Cancelled),
        chunk = res.chunk() => chunk.map_err(|_| Error::Unavailable)?,
    } {
        if chunk.len() > limit - data.len() {
            return Err(BAD);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

fn one<'a, 'b>(node: Xml<'a, 'b>, key: &str) -> Result<Xml<'a, 'b>> {
    let mut fields = node.children().filter(|n| n.has_tag_name(("DAV:", key)));
    let field = fields.next().ok_or(BAD)?;
    if fields.next().is_some() {
        return Err(BAD);
    }
    Ok(field)
}
fn text<'a>(node: Xml<'a, '_>) -> Result<&'a str> {
    if node.children().count() != 1 {
        return Err(BAD);
    }
    node.text().ok_or(BAD)
}
fn properties(row: Xml<'_, '_>, path: &str) -> Result<Node> {
    let mut props = Vec::new();
    for stat in row
        .children()
        .filter(|n| n.has_tag_name(("DAV:", "propstat")))
    {
        let status = text(one(stat, "status")?)?
            .split_ascii_whitespace()
            .nth(1)
            .ok_or(BAD)?;
        match status {
            "200" => props.push(one(stat, "prop")?),
            "404" => continue,
            _ => return Err(BAD),
        }
    }
    let field = |key: &str| {
        let mut fields = props
            .iter()
            .flat_map(|p| p.children())
            .filter(|n| n.has_tag_name(("DAV:", key)));
        let first = fields.next();
        if fields.next().is_some() {
            return Err(BAD);
        }
        Ok(first)
    };
    let kind = field("resourcetype")?.ok_or(BAD)?;
    let folder = kind
        .children()
        .any(|n| n.has_tag_name(("DAV:", "collection")));
    let size = if folder {
        0
    } else {
        text(field("getcontentlength")?.ok_or(BAD)?)?
            .trim()
            .parse()
            .map_err(|_| BAD)?
    };
    let etag = field("getetag")?
        .filter(|n| n.has_children())
        .map(text)
        .transpose()?
        .map(str::trim)
        .filter(|s| model::strong(s))
        .map(str::to_owned);
    let modified = field("getlastmodified")?
        .filter(|n| n.has_children())
        .map(text)
        .transpose()?
        .and_then(|s| httpdate::parse_http_date(s.trim()).ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs());
    Ok(model::node(path, folder, size, etag, modified))
}

impl WebDav {
    pub fn request(&self, method: Method, path: &str, folder: bool) -> Result<RequestBuilder> {
        Ok(self
            .client
            .request(method, model::url(&self.base, path, folder)?)
            .basic_auth(&self.username, Some(self.password.expose_secret()))
            .header("accept-encoding", "identity"))
    }
    pub async fn stat(&self, path: &str, folder: bool, cancel: &CancellationToken) -> Result<Node> {
        Ok(self.find(path, folder, false, cancel).await?.0)
    }
    pub async fn find(
        &self,
        path: &str,
        folder: bool,
        children: bool,
        cancel: &CancellationToken,
    ) -> Result<(Node, Vec<Node>)> {
        let req = self
            .request(
                Method::from_bytes(b"PROPFIND").map_err(|_| BAD)?,
                path,
                folder,
            )?
            .header("depth", if children { "1" } else { "0" })
            .header("content-type", "application/xml; charset=utf-8")
            .body(PROPS);
        let res = send(req, cancel).await?;
        if res.status() != 207 {
            return Err(BAD);
        }
        let body = bounded(res, 8 * 1024 * 1024, cancel).await?;
        let doc = Document::parse_with_options(
            std::str::from_utf8(&body).map_err(|_| BAD)?,
            roxmltree::ParsingOptions {
                nodes_limit: 250_000,
                ..Default::default()
            },
        )
        .map_err(|_| BAD)?;
        let root = doc.root_element();
        if !root.has_tag_name(("DAV:", "multistatus")) {
            return Err(BAD);
        }
        let mut current = None;
        let mut nodes = Vec::new();
        let mut seen = HashSet::new();
        for row in root.children().filter(|n| n.is_element()) {
            if row.tag_name().namespace() != Some("DAV:")
                || row.has_tag_name(("DAV:", "responsedescription"))
            {
                continue;
            }
            if !row.has_tag_name(("DAV:", "response"))
                || row.children().any(|n| n.has_tag_name(("DAV:", "status")))
            {
                return Err(BAD);
            }
            let href = text(one(row, "href")?)?;
            let rel = model::relative(&self.base, href)?;
            let node = properties(row, &rel)?;
            if rel == path {
                if (node.kind == NodeKind::Folder) != folder {
                    return Err(if path.is_empty() {
                        BAD
                    } else {
                        Error::VersionChanged
                    });
                }
                if current.replace(node).is_some() {
                    return Err(BAD);
                }
            } else {
                let parent = rel.rsplit_once('/').map_or("", |(p, _)| p);
                if !children || rel.is_empty() || parent != path || !seen.insert(rel) {
                    return Err(BAD);
                }
                nodes.push(node);
            }
        }
        Ok((current.ok_or(BAD)?, nodes))
    }
}
