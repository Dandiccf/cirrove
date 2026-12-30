use crate::{
    BAD_RESPONSE, INVALID, Result, S3,
    sigv4::{self, Headers},
};
use cirrove_core::{CancellationToken, ProviderError};
use reqwest::{Method, Response};
use std::time::{Duration, SystemTime};

pub(crate) struct Request<'a> {
    method: Method,
    key: Option<&'a str>,
    pub query: Vec<(&'static str, &'a str)>,
    pub headers: Headers,
    pub body: Vec<u8>,
}
impl<'a> Request<'a> {
    pub fn new(method: Method, key: Option<&'a str>) -> Self {
        Self {
            method,
            key,
            query: vec![],
            headers: Headers::new(),
            body: vec![],
        }
    }
    pub async fn send(self, s3: &S3, cancel: &CancellationToken) -> Result<Response> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let mut url = s3.base.clone();
        if let Some(key) = self.key {
            let path = format!("{}{key}", s3.prefix);
            if path.len() > 1024 {
                return Err(INVALID);
            }
            url.set_path(&format!("{}{}", s3.base.path(), sigv4::encode(&path, true)));
        }
        if !self.query.is_empty() {
            url.set_query(Some(&sigv4::query(&self.query)))
        }
        let date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let headers = s3
            .signer
            .sign(self.method.as_str(), &url, &date, &self.body, self.headers);
        let mut req = s3.client.request(self.method, url);
        for (name, value) in headers {
            let mut value = reqwest::header::HeaderValue::from_str(&value).map_err(|_| INVALID)?;
            value.set_sensitive(matches!(name, "authorization" | "x-amz-security-token"));
            req = req.header(name, value);
        }
        let res = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            res = req.body(self.body).send() => res.map_err(|_| ProviderError::Unavailable)?,

        };
        match res.status().as_u16() {
            200..=299 => Ok(res),
            401 => Err(ProviderError::Authentication),
            403 => Err(ProviderError::Permission),
            404 => Err(ProviderError::NotFound),
            409 | 412 | 416 => Err(ProviderError::VersionChanged),
            429 | 503 => {
                let wait = header(&res, "retry-after").and_then(|s| {
                    s.parse().ok().map(Duration::from_secs).or_else(|| {
                        httpdate::parse_http_date(s)
                            .ok()?
                            .duration_since(SystemTime::now())
                            .ok()
                    })
                });
                Err(ProviderError::Throttled(
                    wait.unwrap_or(Duration::from_secs(1)),
                ))
            }
            500..=599 | 408 => Err(ProviderError::Unavailable),
            _ => Err(BAD_RESPONSE),
        }
    }
}

pub fn header<'a>(res: &'a Response, key: &str) -> Option<&'a str> {
    res.headers().get(key)?.to_str().ok()
}

pub async fn bounded(
    mut res: Response,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = tokio::select! {
        _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
        result = res.chunk() => result.map_err(|_| ProviderError::Unavailable)?,
    } {
        if chunk.len() > limit - bytes.len() {
            return Err(BAD_RESPONSE);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
pub async fn xml(res: Response, cancel: &CancellationToken) -> Result<String> {
    String::from_utf8(bounded(res, 2 * 1024 * 1024, cancel).await?).map_err(|_| BAD_RESPONSE)
}

pub fn parse<'a>(input: &'a str, root: &str) -> Result<roxmltree::Document<'a>> {
    let doc = roxmltree::Document::parse_with_options(
        input,
        roxmltree::ParsingOptions {
            nodes_limit: 40000,
            ..Default::default()
        },
    )
    .map_err(|_| BAD_RESPONSE)?;
    if !doc.root_element().has_tag_name(root) {
        return Err(BAD_RESPONSE);
    }
    Ok(doc)
}

pub fn field<'a>(node: roxmltree::Node<'a, '_>, key: &str) -> Result<&'a str> {
    let mut matches = node.children().filter(|n| n.has_tag_name(key));
    let n = matches.next().ok_or(BAD_RESPONSE)?;
    if matches.next().is_some() || n.children().count() != 1 {
        return Err(BAD_RESPONSE);
    }
    n.text().ok_or(BAD_RESPONSE)
}
