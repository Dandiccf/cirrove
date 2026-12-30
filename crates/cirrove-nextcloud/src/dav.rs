use super::{Instance, valid_id};
use cirrove_core::{ItemRights, Node, NodeKind, ProviderError};
use reqwest::Url;
use roxmltree::{Document, Node as XmlNode};
use std::time::UNIX_EPOCH;

const DAV: &str = "DAV:";
const OC: &str = "http://owncloud.org/ns";
const NC: &str = "http://nextcloud.org/ns";
const MAX_ROWS: usize = 16_384;
const PROPERTIES: &str = concat!(
    "<oc:fileid/><oc:id/><oc:permissions/><oc:etag/><d:resourcetype/><d:getetag/><d:getcontentlength/><d:getlastmodified/>",
    "<nc:mount-type/><nc:is-mount-root/><oc:owner-id/>",
);

pub(super) fn propfind_body() -> String {
    format!(
        r#"<d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns"><d:prop>{PROPERTIES}</d:prop></d:propfind>"#
    )
}

pub(super) fn search_body(user: &str, id: &str) -> String {
    // SEARCH scopes are relative to /remote.php/dav/. The account UID in this
    // path is already encoded as one URI segment. XML escaping it still keeps
    // the path and the literal in separate query elements.
    let user = user
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<d:searchrequest xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns"><d:basicsearch><d:select><d:prop>{PROPERTIES}</d:prop></d:select><d:from><d:scope><d:href>/files/{user}</d:href><d:depth>infinity</d:depth></d:scope></d:from><d:where><d:eq><d:prop><oc:fileid/></d:prop><d:literal>{id}</d:literal></d:eq></d:where><d:limit><d:nresults>2</d:nresults></d:limit></d:basicsearch></d:searchrequest>"#
    )
}

#[derive(Clone)]
pub(super) struct Entry {
    pub id: String,
    pub dav_id: Option<String>,
    pub permissions: Option<String>,
    pub owner_id: Option<String>,
    pub path: Vec<String>,
    pub collection: bool,
    pub etag: Option<String>,
    pub size: u64,
    mount_type: Option<MountType>,
    mount_root: Option<bool>,
    modified_unix: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MountType {
    Local,
    NonLocal,
}

impl Entry {
    pub fn rights(&self) -> Option<ItemRights> {
        self.permissions.as_ref().map(|p| ItemRights {
            add: self.collection && p.contains('C') && p.contains('K'),
            edit: p.contains(['W', 'N']),
            delete: p.contains('D'),
        })
    }

    pub fn require(&self, flag: char) -> Result<(), ProviderError> {
        match &self.permissions {
            Some(p) if !p.contains(flag) => Err(ProviderError::Permission),
            None if self.mount_type == Some(MountType::NonLocal) => Err(ProviderError::Permission),
            _ => Ok(()),
        }
    }

    fn shared_or_mounted(&self) -> bool {
        self.permissions
            .as_ref()
            .is_some_and(|p| p.contains(['S', 'M']))
    }

    pub fn in_personal_home(&self, allow_mount_root: bool) -> bool {
        !self.shared_or_mounted()
            && self.mount_type == Some(MountType::Local)
            && self
                .mount_root
                .is_some_and(|mount_root| !mount_root || allow_mount_root)
    }

    pub fn into_node(self, parent_id: String) -> Result<Node, ProviderError> {
        let name = self
            .path
            .into_iter()
            .last()
            .ok_or(ProviderError::Protocol("Nextcloud entry lacks a name"))?;
        Ok(Node {
            id: self.id,
            parent_id: Some(parent_id),
            name,
            kind: if self.collection {
                NodeKind::Folder
            } else {
                NodeKind::File
            },
            size: self.size,
            modified_unix: self.modified_unix,
            etag: self.etag,
            content_version: None,
            target: None,
            package: false,
        })
    }
}

pub(super) fn parse_multi_status(
    instance: &Instance,
    home: &Url,
    body: &[u8],
) -> Result<Vec<Entry>, ProviderError> {
    let text = std::str::from_utf8(body)
        .map_err(|_| ProviderError::Protocol("invalid Nextcloud XML encoding"))?;
    let document =
        Document::parse(text).map_err(|_| ProviderError::Protocol("invalid Nextcloud XML"))?;
    let root = document.root_element();
    if !root.has_tag_name((DAV, "multistatus")) {
        return Err(ProviderError::Protocol("invalid Nextcloud multistatus"));
    }
    let mut entries = Vec::new();
    for row in root
        .children()
        .filter(|row| row.has_tag_name((DAV, "response")))
    {
        if entries.len() == MAX_ROWS {
            return Err(ProviderError::Protocol(
                "Nextcloud directory exceeds listing limit",
            ));
        }
        if child(row, (DAV, "status")).is_some_and(|status| !status_ok(status)) {
            return Err(ProviderError::Protocol(
                "Nextcloud returned an incomplete directory",
            ));
        }
        let href = child(row, (DAV, "href"))
            .and_then(|href| href.text())
            .map(str::trim)
            .ok_or(ProviderError::Protocol("Nextcloud response lacks href"))?;
        let path = instance.href_path(href, home)?;
        let properties: Vec<_> = row
            .children()
            .filter(|child| child.has_tag_name((DAV, "propstat")))
            .filter(|stat| child(*stat, (DAV, "status")).is_some_and(status_ok))
            .filter_map(|stat| child(stat, (DAV, "prop")))
            .collect();
        let property = |name| properties.iter().find_map(|prop| child(*prop, name));
        let id = property((OC, "fileid"))
            .and_then(|prop| prop.text())
            .map(str::trim)
            .filter(|id| valid_id(id))
            .ok_or(ProviderError::Protocol("invalid Nextcloud file ID"))?
            .into();
        let kind = property((DAV, "resourcetype")).ok_or(ProviderError::Protocol(
            "Nextcloud did not identify resource type",
        ))?;
        let collection = child(kind, (DAV, "collection")).is_some();
        let dav_id = property((OC, "id"))
            .and_then(|prop| prop.text())
            .map(str::trim)
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 256
                    && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
            .map(str::to_owned);
        // A successful empty property is documented as local. Distinguish it
        // from an unavailable or malformed property.
        let mount_property = |name| {
            property((NC, name)).filter(|prop| {
                prop.attributes().len() == 0 && prop.children().all(|node| node.is_text())
            })
        };
        let mount_type = mount_property("mount-type").map(|prop| match prop.text() {
            None | Some("") => MountType::Local,
            Some(_) => MountType::NonLocal,
        });
        let mount_root = mount_property("is-mount-root")
            .and_then(|prop| prop.text())
            .and_then(|value| match value.trim() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            });
        // A successful empty mask explicitly grants nothing. Missing
        // properties (including 404 propstats) are a separate case.
        let mut masks = properties
            .iter()
            .flat_map(|prop| prop.children())
            .filter(|node| node.has_tag_name((OC, "permissions")));
        let permissions = if let Some(mask) = masks.next() {
            let flags = mask.text().unwrap_or("").trim();
            if masks.next().is_some()
                || !mask.children().all(|n| n.is_text())
                || flags.len() > 64
                || !flags.bytes().all(|b| b.is_ascii_alphabetic())
            {
                return Err(ProviderError::Protocol("invalid Nextcloud permissions"));
            }
            Some(flags.to_owned())
        } else {
            None
        };
        let etag = property((DAV, "getetag"))
            .and_then(|prop| prop.text())
            .map(str::trim)
            .filter(|value| strong_etag(value))
            .or_else(|| {
                // A collection change token is never a file If-Match validator.
                if !collection {
                    return None;
                }
                property((OC, "etag"))
                    .and_then(|prop| prop.text())
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty() && *tag != "\"\"" && tag.len() <= 1024)
            })
            .map(str::to_owned);
        let size = if collection {
            0
        } else {
            if etag.is_none() {
                return Err(ProviderError::Protocol(
                    "Nextcloud file lacks a strong ETag",
                ));
            }
            property((DAV, "getcontentlength"))
                .and_then(|prop| prop.text())
                .and_then(|length| length.trim().parse().ok())
                .ok_or(ProviderError::Protocol("Nextcloud file lacks content size"))?
        };
        let modified_unix = property((DAV, "getlastmodified"))
            .and_then(|prop| prop.text())
            .and_then(|date| httpdate::parse_http_date(date.trim()).ok())
            .and_then(|date| date.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_secs());
        entries.push(Entry {
            id,
            dav_id,
            permissions,
            owner_id: property((OC, "owner-id"))
                .and_then(|owner| owner.text())
                .filter(|value| !value.is_empty() && value.len() <= 256)
                .map(str::to_owned),
            path,
            collection,
            etag,
            size,
            mount_type,
            mount_root,
            modified_unix,
        });
    }
    Ok(entries)
}

pub(super) fn property_ok<'a, 'input>(
    row: XmlNode<'a, 'input>,
    name: (&str, &str),
) -> Option<XmlNode<'a, 'input>> {
    row.children()
        .filter(|node| node.has_tag_name((DAV, "propstat")))
        .filter(|node| {
            child(*node, (DAV, "status"))
                .and_then(|status| status.text())
                .and_then(|status| status.split_ascii_whitespace().nth(1))
                == Some("200")
        })
        .filter_map(|node| child(node, (DAV, "prop")))
        .find_map(|prop| child(prop, name))
}

pub(super) fn child<'a, 'input>(
    node: XmlNode<'a, 'input>,
    tag: (&str, &str),
) -> Option<XmlNode<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(tag))
}

fn status_ok(status: XmlNode<'_, '_>) -> bool {
    status
        .text()
        .and_then(|value| value.split_ascii_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .is_some_and(|code| (200..300).contains(&code))
}

pub(super) fn strong_etag(value: &str) -> bool {
    value.len() <= 1024
        && value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .is_some_and(|tag| {
                !tag.is_empty() && tag.bytes().all(|byte| matches!(byte, b'!' | b'#'..=b'~'))
            })
}

pub(super) fn conditional_etag(value: &str) -> bool {
    // Sabre splits If-Match at commas, including commas inside opaque tags.
    strong_etag(value) && !value.contains(',')
}
