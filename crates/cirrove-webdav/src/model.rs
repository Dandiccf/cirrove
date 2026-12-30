use crate::{BAD, INVALID, ROOT, Result};
use cirrove_core::{NameProblem, Node, NodeKind};
use cirrove_plugin_sdk::protocol::https_origin;
use percent_encoding::percent_decode_str;
use reqwest::Url;

pub fn name_problem(name: &str) -> Option<NameProblem> {
    if name.len() > 255 {
        Some(NameProblem::TooLong)
    } else if name.trim().is_empty()
        || name.trim_ascii() != name
        || matches!(name, "." | "..")
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        Some(NameProblem::Invalid("invalid WebDAV name"))
    } else {
        None
    }
}
fn validate(path: &str) -> Result<&str> {
    if path.len() > 1024
        || path.split('/').count() > 128
        || path.split('/').any(|s| name_problem(s).is_some())
    {
        Err(INVALID)
    } else {
        Ok(path)
    }
}
pub fn parse_id(id: &str) -> Result<(&str, bool)> {
    if id == ROOT {
        return Ok(("", true));
    }
    let (kind, path) = id.split_once(':').ok_or(INVALID)?;
    if !matches!(kind, "file" | "dir") {
        return Err(INVALID);
    }
    Ok((validate(path)?, kind == "dir"))
}
pub fn destination(parent: &str, name: &str) -> Result<String> {
    let (dir, folder) = parse_id(parent)?;
    if !folder || name_problem(name).is_some() {
        return Err(INVALID);
    }
    let path = if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    };
    validate(&path)?;
    Ok(path)
}

// Decode the original URI path, before a URL parser can erase dot segments.
fn decode(raw: &str) -> Result<Vec<String>> {
    if raw.is_empty() || raw == "/" {
        return Ok(vec![]);
    }
    let path = raw.strip_prefix('/').ok_or(BAD)?;
    path.strip_suffix('/')
        .unwrap_or(path)
        .split('/')
        .map(|s| {
            for (i, _) in s.match_indices('%') {
                if !s
                    .as_bytes()
                    .get(i + 1..i + 3)
                    .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
                {
                    return Err(BAD);
                }
            }
            let name = percent_decode_str(s).decode_utf8().map_err(|_| BAD)?;
            if name_problem(&name).is_some() {
                return Err(BAD);
            }
            Ok(name.into_owned())
        })
        .collect()
}
pub fn base(endpoint: &str, root: &str) -> Result<Url> {
    let origin = https_origin(endpoint).ok_or(INVALID)?;
    let raw = endpoint.strip_prefix(&origin).ok_or(INVALID)?;
    if raw.contains(['?', '#']) || root.starts_with("//") {
        return Err(INVALID);
    }
    let mut segments = decode(raw)?;
    let sub = root.strip_prefix('/').unwrap_or(root);
    if !sub.is_empty() {
        segments.extend(
            validate(sub.strip_suffix('/').unwrap_or(sub))?
                .split('/')
                .map(str::to_owned),
        );
    }
    let mut url = Url::parse(&origin).map_err(|_| INVALID)?;
    url.path_segments_mut()
        .map_err(|_| INVALID)?
        .extend(segments)
        .push("");
    https_origin(url.as_str()).ok_or(INVALID)?;
    Ok(url)
}
pub fn url(base: &Url, path: &str, folder: bool) -> Result<Url> {
    let mut url = base.clone();
    if !path.is_empty() {
        let mut segments = url.path_segments_mut().map_err(|_| INVALID)?;
        segments.pop_if_empty().extend(validate(path)?.split('/'));
        if folder {
            segments.push("");
        }
    }
    Ok(url)
}
pub fn relative(base: &Url, href: &str) -> Result<String> {
    if href.is_empty()
        || href.len() > 8192
        || href.contains(['?', '#', '\\'])
        || href.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(BAD);
    }
    let raw = if href.starts_with('/') {
        href
    } else {
        href.strip_prefix(&base.origin().ascii_serialization())
            .ok_or(BAD)?
    };
    let segments = decode(raw)?;
    let prefix = decode(base.path())?;
    let suffix = segments.strip_prefix(prefix.as_slice()).ok_or(BAD)?;
    let path = suffix.join("/");
    if !path.is_empty() {
        validate(&path)?;
    }
    Ok(path)
}
// Some servers split If-Match on commas even inside a quoted tag.
// Accept only a single unambiguous validator, never a list or wildcard.
pub fn strong(tag: &str) -> bool {
    tag.len() <= 1024
        && tag
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .is_some_and(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'*' | b','))
            })
}
pub fn node(path: &str, folder: bool, size: u64, etag: Option<String>, modified_unix: u64) -> Node {
    let (parent_id, name) = match path.rsplit_once('/') {
        Some((parent, name)) => (Some(format!("dir:{parent}")), name),
        None if path.is_empty() => (None, ""),
        None => (Some(ROOT.into()), path),
    };
    let id = if path.is_empty() {
        ROOT.into()
    } else if folder {
        format!("dir:{path}")
    } else {
        format!("file:{path}")
    };
    Node {
        id,
        parent_id,
        name: name.into(),
        kind: if folder {
            NodeKind::Folder
        } else {
            NodeKind::File
        },
        size,
        modified_unix,
        content_version: etag.clone(),
        etag,
        target: None,
        package: false,
    }
}
