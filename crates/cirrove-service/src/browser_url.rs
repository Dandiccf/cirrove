//! Open one selected cloud item on its provider's website.
//!
//! The selection names a mount, the daemon turns its relative path into an
//! account, collection and item ID, and only an address on that provider (or
//! the configured Nextcloud instance) leaves this module. Nothing here creates
//! a sharing link or changes a grant, and addresses are never logged.
use crate::{SelectedMountRequest, accounts::Account, engine::Engine};
use cirrove_auth::AppRegistration;
use cirrove_core::{Node, NodeKind, ProviderError, Scope};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

/// Advertised by the daemon as `item-web-url: 1`.
pub const CAPABILITY: &str = "item-web-url";
/// Providers whose items can have a verified browser address.
pub const PROVIDERS: [&str; 4] = ["onedrive", "googledrive", "nextcloud", "dropbox"];

pub fn supports_provider(id: &str) -> bool {
    PROVIDERS.contains(&id)
}
const MAX_URL: usize = 2048;
/// One provider lookup. A person is waiting for a window to open.
const PROVIDER_DEADLINE: Duration = Duration::from_secs(5);
/// Path resolution and the lookup together.
const REQUEST_DEADLINE: Duration = Duration::from_secs(7);
/// Longer than the daemon's own deadline, so its reason reaches the person.
const CLIENT_DEADLINE: Duration = Duration::from_secs(9);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemWebUrlRequest {
    pub selection: SelectedMountRequest,
    /// Relative to the mount. Empty for the mount root itself.
    pub path: String,
}

/// Exactly one of `url` and `refusal` is present.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ItemWebUrlReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The Nextcloud instance this account is configured with, so a client can
    /// repeat the origin check. Absent for providers with fixed origins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Stable reason for programs, for example `pending_upload`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Refusal>,
    /// The same reason for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    #[error("malformed browser address request")]
    InvalidRequest,
    #[error("this service manages no accounts")]
    NoAccounts,
    #[error("the drive is mounted for recovery only")]
    RecoveryOnly,
    #[error("the drive or selection changed, select the item again")]
    MountChanged,
    #[error("item has not been uploaded to the cloud yet")]
    PendingUpload,
    #[error("this provider has no verified browser address for the item")]
    UnsupportedProvider,
    #[error("the item was not found in the cloud")]
    NotFound,
    #[error("sign in to this account again")]
    SignInRequired,
    #[error("the account cannot access this item")]
    PermissionDenied,
    #[error("the provider returned an address that could not be verified")]
    UntrustedUrl,
    #[error("the item could not be checked with the provider, try again")]
    Unavailable,
    /// A newer daemon may refuse for a reason this client does not know.
    #[serde(other)]
    #[error("the item could not be opened")]
    Unknown,
}

impl From<Refusal> for ItemWebUrlReply {
    fn from(code: Refusal) -> Self {
        Self {
            code: Some(code),
            refusal: Some(code.to_string()),
            ..Default::default()
        }
    }
}

impl From<ProviderError> for Refusal {
    fn from(error: ProviderError) -> Self {
        match error {
            ProviderError::NotFound => Self::NotFound,
            ProviderError::Authentication => Self::SignInRequired,
            ProviderError::Permission => Self::PermissionDenied,
            ProviderError::Protocol(
                "Graph item has no trusted browser address"
                | "invalid Dropbox browser URL"
                | "oversized Dropbox browser URL",
            ) => Self::UntrustedUrl,
            _ => Self::Unavailable,
        }
    }
}

/// Path resolution reports through several error types. Keep only the reason,
/// never the text of an error that crossed the provider boundary.
pub(crate) fn resolution_refusal(error: &anyhow::Error) -> Refusal {
    if let Some(error) = error.downcast_ref::<ProviderError>() {
        return error.clone().into();
    }
    match error
        .downcast_ref::<std::io::Error>()
        .map(std::io::Error::kind)
    {
        Some(std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Refusal::NotFound,
        _ => Refusal::Unavailable,
    }
}

pub(crate) fn valid_path(path: &str) -> bool {
    path.is_empty()
        || (path.len() <= 16384
            && path.split('/').count() <= 128
            && !path.contains('\0')
            && path.split('/').all(|part| !matches!(part, "" | "." | "..")))
}

/// The instance a Nextcloud account is configured with, as a base address that
/// ends in a slash. A client can then compare it as plain text.
fn configured_server(account: &Account) -> Option<cirrove_nextcloud::Instance> {
    match &account.registration {
        AppRegistration::Nextcloud { server } => cirrove_nextcloud::Instance::parse(server).ok(),
        _ => None,
    }
}

/// The only way an address leaves the daemon, and the check a client repeats.
/// `server` is the configured instance and only applies to Nextcloud.
pub fn validate_browser_url(provider: &str, server: Option<&str>, raw: &str) -> Option<Url> {
    // Look at the text before parsing: the parser drops tabs and newlines,
    // turns backslashes into slashes and forgets an empty `user@`.
    if raw.len() > MAX_URL
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let authority = raw
        .strip_prefix("https://")?
        .split(['/', '?', '#'])
        .next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?;
    let trusted = match provider {
        "onedrive" => cirrove_onedrive::is_browser_url(&url),
        "googledrive" => {
            url.port().is_none() && matches!(host, "drive.google.com" | "docs.google.com")
        }
        "dropbox" => url.port().is_none() && host == "www.dropbox.com",
        // `Instance` insists on HTTPS and normalizes the base to end in a slash,
        // so a sibling such as `/nextcloud-other` cannot match the prefix.
        "nextcloud" => {
            let base = cirrove_nextcloud::Instance::parse(server?).ok()?;
            let base = Url::parse(base.as_str()).ok()?;
            url.origin() == base.origin() && url.path().starts_with(base.path())
        }
        _ => false,
    };
    trusted.then_some(url)
}

const GOOGLE_FORMAT_PREFIXES: [&str; 9] = [
    "cirrove_format_docx_",
    "cirrove_format_document_pdf_",
    "cirrove_format_odt_",
    "cirrove_format_xlsx_",
    "cirrove_format_spreadsheet_pdf_",
    "cirrove_format_ods_",
    "cirrove_format_pptx_",
    "cirrove_format_presentation_pdf_",
    "cirrove_format_odp_",
];

fn google_format_source(id: &str) -> Option<&str> {
    GOOGLE_FORMAT_PREFIXES
        .iter()
        .find_map(|prefix| id.strip_prefix(prefix))
}

/// The document behind a generated entry of a Google Docs, Sheets or Slides package.
///
/// Only a format folder spells out its source ID. An export or browser link
/// carries a digest of it, so those two are followed through their parent: a
/// format folder for an export, the document itself for the link.
fn google_source_id(node: &Node) -> Result<&str, Refusal> {
    let source = if let Some(source) = google_format_source(&node.id) {
        source
    } else if node.id.starts_with("cirrove_export_") || node.id.starts_with("cirrove_native_link_")
    {
        let parent = node.parent_id.as_deref().ok_or(Refusal::Unavailable)?;
        google_format_source(parent).unwrap_or(parent)
    } else {
        &node.id
    };
    if source.is_empty()
        || source.len() > 128
        || source.starts_with("cirrove_")
        || !source
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(Refusal::Unavailable);
    }
    Ok(source)
}

async fn bounded<T>(lookup: impl Future<Output = Result<T, ProviderError>>) -> Result<T, Refusal> {
    match tokio::time::timeout(PROVIDER_DEADLINE, lookup).await {
        Ok(result) => Ok(result?),
        Err(_) => Err(Refusal::Unavailable),
    }
}

/// Ask the provider about the resolved item and return a verified address.
pub(crate) async fn item_url(
    engine: &Engine,
    scope: &Scope,
    node: &Node,
) -> Result<ItemWebUrlReply, Refusal> {
    let account = &engine.account;
    let provider = engine.provider.provider_id();
    let server = configured_server(account);
    let item = match provider {
        "googledrive" => google_source_id(node)?,
        _ => node.id.as_str(),
    };
    let known = bounded(engine.provider.item_web_url(scope, item, &engine.cancel)).await?;
    let root = item == account.root_id && scope.collection == account.drive.id;
    let url = match (known, provider) {
        (Some(url), _) => url,
        (None, "googledrive") => google_url(engine, scope, item, root).await?,
        (None, "nextcloud") => nextcloud_url(engine, scope, item, root, server.as_ref()).await?,
        (None, _) => return Err(Refusal::UnsupportedProvider),
    };
    let server = server.as_ref().map(|instance| instance.as_str().to_owned());
    let url =
        validate_browser_url(provider, server.as_deref(), &url).ok_or(Refusal::UntrustedUrl)?;
    Ok(ItemWebUrlReply {
        url: Some(url.into()),
        server,
        ..Default::default()
    })
}

/// A fresh lookup, so a stale index row does not open a missing page.
async fn confirm(engine: &Engine, scope: &Scope, item: &str) -> Result<Node, Refusal> {
    let node = bounded(engine.provider.node(scope, item, &engine.cancel)).await?;
    if node.id != item {
        return Err(Refusal::Unavailable);
    }
    Ok(node)
}

/// The addresses Drive itself uses. Neither form grants anyone access.
async fn google_url(
    engine: &Engine,
    scope: &Scope,
    item: &str,
    root: bool,
) -> Result<String, Refusal> {
    if root && !engine.account.drive.web_url.is_empty() {
        return Ok(engine.account.drive.web_url.clone());
    }
    let node = confirm(engine, scope, item).await?;
    // The ID alphabet was checked above and needs no further encoding.
    Ok(if node.kind == NodeKind::Folder && !node.package {
        format!("https://drive.google.com/drive/folders/{item}")
    } else {
        format!("https://drive.google.com/open?id={item}")
    })
}

/// Nextcloud's own internal link, which requires an existing right to the file.
async fn nextcloud_url(
    engine: &Engine,
    scope: &Scope,
    item: &str,
    root: bool,
    server: Option<&cirrove_nextcloud::Instance>,
) -> Result<String, Refusal> {
    let instance = server.ok_or(Refusal::UntrustedUrl)?;
    let url = if root {
        instance.endpoint(&["apps", "files", ""])
    } else {
        if item.is_empty() || item.len() > 32 || !item.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Refusal::Unavailable);
        }
        confirm(engine, scope, item).await?;
        instance.endpoint(&["f", item])
    };
    url.map(String::from).map_err(|_| Refusal::UntrustedUrl)
}

/// Answer the `item-web-url` control request.
pub(crate) async fn handle(
    body: &str,
    manager: Option<&crate::manager::Manager>,
) -> ItemWebUrlReply {
    let result = async {
        let request: ItemWebUrlRequest =
            serde_json::from_str(body).map_err(|_| Refusal::InvalidRequest)?;
        if !valid_path(&request.path) {
            return Err(Refusal::InvalidRequest);
        }
        manager
            .ok_or(Refusal::NoAccounts)?
            .item_web_url(&request)
            .await
    };
    match tokio::time::timeout(REQUEST_DEADLINE, result).await {
        Ok(Ok(reply)) => reply,
        Ok(Err(refusal)) => refusal.into(),
        Err(_) => Refusal::Unavailable.into(),
    }
}

/// Ask the daemon for a selected item's address and check it again here.
/// A refusal becomes the error, in the daemon's words.
pub async fn item_web_url(socket: &Path, request: &ItemWebUrlRequest) -> anyhow::Result<Url> {
    let capabilities = crate::capabilities(socket).await?;
    anyhow::ensure!(
        capabilities.capabilities.get(CAPABILITY) == Some(&1),
        "this Cirrove service cannot open items in the browser, update it first"
    );
    let reply: ItemWebUrlReply = crate::request_within(
        socket,
        CAPABILITY,
        Some(request),
        "Cirrove browser address",
        CLIENT_DEADLINE,
    )
    .await?;
    if let Some(refusal) = reply.refusal {
        anyhow::bail!("{refusal}");
    }
    reply
        .url
        .and_then(|url| {
            validate_browser_url(&request.selection.provider, reply.server.as_deref(), &url)
        })
        .ok_or_else(|| anyhow::anyhow!("{}", Refusal::UntrustedUrl))
}

#[cfg(test)]
#[path = "browser_url/tests.rs"]
mod tests;
