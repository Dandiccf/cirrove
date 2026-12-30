use crate::{BAD_RESPONSE, INVALID, ROOT_ID, Result};
use cirrove_core::{NameProblem, Node, NodeKind};

pub fn name_problem(name: &str) -> Option<NameProblem> {
    if name.len() > 255 {
        Some(NameProblem::TooLong)
    } else if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.contains('/')
        || name.chars().any(char::is_control)
    {
        Some(NameProblem::Invalid("invalid S3 key component"))
    } else {
        None
    }
}
pub fn validate(path: &str) -> Result<&str> {
    if path.len() > 1024
        || path
            .split('/')
            .any(|s| matches!(s, "" | "." | "..") || s.chars().any(char::is_control))
    {
        return Err(INVALID);
    }
    Ok(path)
}
pub fn object(id: &str) -> Result<&str> {
    validate(id.strip_prefix("obj:").ok_or(INVALID)?)
}
pub fn folder(id: &str) -> Result<String> {
    if id == ROOT_ID {
        return Ok(String::new());
    }
    Ok(format!(
        "{}/",
        validate(id.strip_prefix("dir:").ok_or(INVALID)?)?
    ))
}
pub fn destination(parent: &str, name: &str) -> Result<String> {
    if name_problem(name).is_some() {
        return Err(INVALID);
    }
    let key = format!("{}{name}", folder(parent)?);
    validate(&key)?;
    Ok(key)
}
pub fn etag(value: &str) -> Result<&str> {
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or(BAD_RESPONSE)?;
    if inner.is_empty()
        || value.len() > 256
        || inner
            .bytes()
            .any(|b| !b.is_ascii_graphic() || matches!(b, b'"' | b'*'))
    {
        return Err(BAD_RESPONSE);
    }
    Ok(value)
}
pub fn node(key: &str, size: u64, tag: Option<&str>, modified_unix: u64) -> Result<Node> {
    let (kind, id, path) = if key.is_empty() {
        (NodeKind::Folder, ROOT_ID.to_string(), "")
    } else if let Some(path) = key.strip_suffix('/') {
        if size != 0 {
            return Err(BAD_RESPONSE);
        }
        (NodeKind::Folder, format!("dir:{}", validate(path)?), path)
    } else {
        (NodeKind::File, format!("obj:{}", validate(key)?), key)
    };
    let (parent_id, name) = match path.rsplit_once('/') {
        Some((parent, name)) => (Some(format!("dir:{parent}")), name),
        None if path.is_empty() => (None, ""),
        None => (Some(ROOT_ID.into()), path),
    };
    let etag = tag.map(etag).transpose()?.map(String::from);
    if kind == NodeKind::File && etag.is_none() {
        return Err(BAD_RESPONSE);
    }
    Ok(Node {
        id,
        kind,
        name: name.into(),
        parent_id,
        size,
        modified_unix,
        etag: etag.clone(),
        content_version: etag,
        target: None,
        package: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_components_do_not_alias() {
        for path in [
            "", ".", "..", "/a", "a//b", "a/../b", "x/./y", "a/", "a\0", "a\nb", "x\u{7f}",
        ] {
            assert!(validate(path).is_err());
        }
        assert_eq!(object("obj:a/%2e%2e/b").expect("literal key"), "a/%2e%2e/b");
        assert!(node("x/", 1, None, 0).is_err());
    }
    #[test]
    fn single_strong_validator_only() {
        for tag in ["*", "W/\"x\"", "\"x\",\"y\"", "\"x\n\"", "raw", "\"\""] {
            assert!(etag(tag).is_err())
        }
    }
}
