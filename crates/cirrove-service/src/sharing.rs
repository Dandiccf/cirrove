//! Inspect cloud sharing options (`item-sharing`) and create confirmed sharing
//! links (`create-share-link`).
//!
//! `item-sharing` is strictly read-only: it never creates a link or mutates a
//! grant. `create-share-link` requires an active writable mount, an exact
//! confirmation token matching the resolved item and revision, and re-checks
//! mount and item identity before and after network I/O. Sharing URLs are never
//! logged and are redacted in `Debug` output.
use crate::{SelectedMountRequest, accounts::Account, browser_url, engine::Engine};
use cirrove_auth::{AccessMode, AppRegistration};
pub use cirrove_core::sharing::{
    NativeSharingOptions, ShareAccess, ShareAudience, ShareConfirmation, ShareRestrictionCode,
    ShareTargetKind, parse_expiration_days_ahead, parse_yyyy_mm_dd, utc_date_after_days,
};
use cirrove_core::{
    Node, NodeKind, ProviderError, Scope,
    sharing::{PreparedShareLink, ShareError, ShareLinkParams, validate_expiration},
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Advertised by the daemon as `item-sharing: 1`.
pub const ITEM_SHARING_CAPABILITY: &str = "item-sharing";
/// Advertised by the daemon as `create-share-link: 1`.
pub const CREATE_SHARE_LINK_CAPABILITY: &str = "create-share-link";
/// Providers whose items support sharing inspection in Cirrove.
pub const PROVIDERS: [&str; 4] = browser_url::PROVIDERS;

pub const MAX_CONTROL_REQUEST_BYTES: usize = 8192;
const MAX_URL: usize = 2048;
const PROVIDER_DEADLINE: Duration = Duration::from_secs(5);
const PREPARE_DEADLINE: Duration = Duration::from_secs(4);
const DISPATCH_DEADLINE: Duration = Duration::from_secs(4);
const REQUEST_DEADLINE: Duration = Duration::from_secs(9);
const CLIENT_DEADLINE: Duration = Duration::from_secs(11);

pub const ROOT_RESTRICTION: &str = "Sharing links apply to a specific file or folder. Open this drive in the browser to view or manage drive-level access.";
pub const READ_ONLY_RESTRICTION: &str = "Allow changes is off for this connection. Turn on Allow changes in Cirrove to create sharing links here, or open this item in the browser.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemSharingRequest {
    pub selection: SelectedMountRequest,
    /// Relative to the mount. Empty for the mount root itself.
    pub path: String,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemSharingReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeSharingOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restriction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restriction_code: Option<ShareRestrictionCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

impl std::fmt::Debug for ItemSharingReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemSharingReply")
            .field("item_name", &self.item_name)
            .field("url", &self.url.as_ref().map(|_| "[redacted]"))
            .field("server", &self.server)
            .field("native", &self.native)
            .field("restriction", &self.restriction)
            .field("restriction_code", &self.restriction_code)
            .field("code", &self.code)
            .field("refusal", &self.refusal)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateShareLinkRequest {
    pub selection: SelectedMountRequest,
    pub path: String,
    pub confirmation: ShareConfirmation,
    pub audience: ShareAudience,
    pub access: ShareAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_on: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateShareLinkReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

impl std::fmt::Debug for CreateShareLinkReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateShareLinkReply")
            .field("url", &self.url.as_ref().map(|_| "[redacted]"))
            .field("server", &self.server)
            .field("code", &self.code)
            .field("refusal", &self.refusal)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    #[error("malformed sharing request")]
    InvalidRequest,
    #[error("this service manages no accounts")]
    NoAccounts,
    #[error("the drive is mounted for recovery only")]
    RecoveryOnly,
    #[error("the drive or selection changed, select the item again")]
    MountChanged,
    #[error("item has not been uploaded to the cloud yet")]
    PendingUpload,
    #[error("this provider does not support cloud sharing links in Cirrove")]
    UnsupportedProvider,
    #[error("the item was not found in the cloud")]
    NotFound,
    #[error("sign in to this account again")]
    SignInRequired,
    #[error("the account does not have permission to change sharing for this item")]
    PermissionDenied,
    #[error("sharing link creation is restricted by provider or server policy")]
    PolicyRestricted,
    #[error("enable Allow changes on this connection before creating a sharing link")]
    WriteAccessRequired,
    #[error("the item changed since sharing options were loaded, check it again")]
    ItemChanged,
    #[error("the provider returned an address that could not be verified")]
    UntrustedUrl,
    #[error(
        "Cirrove could not confirm whether the sharing link was created; check the item's sharing settings in the browser before trying again"
    )]
    Uncertain,
    #[error("sharing could not be checked with the provider, try again")]
    Unavailable,
    #[serde(other)]
    #[error("the sharing request could not be completed")]
    Unknown,
}

impl From<Refusal> for ItemSharingReply {
    fn from(code: Refusal) -> Self {
        Self {
            code: Some(code),
            refusal: Some(code.to_string()),
            ..Default::default()
        }
    }
}

impl From<Refusal> for CreateShareLinkReply {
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
            ProviderError::VersionChanged => Self::ItemChanged,
            _ => Self::Unavailable,
        }
    }
}

impl From<ShareError> for Refusal {
    fn from(error: ShareError) -> Self {
        match error {
            ShareError::Provider(error) => error.into(),
            ShareError::InvalidRequest => Self::InvalidRequest,
            ShareError::UnsupportedProvider => Self::UnsupportedProvider,
            ShareError::PolicyRestricted => Self::PolicyRestricted,
            ShareError::ItemChanged => Self::ItemChanged,
            ShareError::UntrustedUrl => Self::UntrustedUrl,
            ShareError::Uncertain => Self::Uncertain,
        }
    }
}

impl From<browser_url::Refusal> for Refusal {
    fn from(error: browser_url::Refusal) -> Self {
        match error {
            browser_url::Refusal::InvalidRequest => Self::InvalidRequest,
            browser_url::Refusal::NoAccounts => Self::NoAccounts,
            browser_url::Refusal::RecoveryOnly => Self::RecoveryOnly,
            browser_url::Refusal::MountChanged => Self::MountChanged,
            browser_url::Refusal::PendingUpload => Self::PendingUpload,
            browser_url::Refusal::UnsupportedProvider => Self::UnsupportedProvider,
            browser_url::Refusal::NotFound => Self::NotFound,
            browser_url::Refusal::SignInRequired => Self::SignInRequired,
            browser_url::Refusal::PermissionDenied => Self::PermissionDenied,
            browser_url::Refusal::UntrustedUrl => Self::UntrustedUrl,
            browser_url::Refusal::Unavailable | browser_url::Refusal::Unknown => Self::Unavailable,
        }
    }
}

pub(crate) fn valid_path(path: &str) -> bool {
    browser_url::valid_path(path)
}

fn configured_server(account: &Account) -> Option<cirrove_nextcloud::Instance> {
    match &account.registration {
        AppRegistration::Nextcloud { server } => cirrove_nextcloud::Instance::parse(server).ok(),
        _ => None,
    }
}

/// Validate a provider sharing page or newly created sharing link before it
/// leaves the daemon or is opened/copied by a client.
pub fn validate_sharing_url(provider: &str, server: Option<&str>, raw: &str) -> Option<Url> {
    if !cirrove_core::sharing::valid_raw_https_url(raw) {
        return None;
    }
    let after_scheme = raw.strip_prefix("https://")?;
    if provider == "nextcloud" {
        let raw_path = after_scheme
            .split_once('/')
            .map_or("", |(_, tail)| tail)
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .replace("%2e", ".");
        if raw_path
            .split('/')
            .any(|segment| matches!(segment, "." | ".."))
        {
            return None;
        }
    }
    let url = Url::parse(raw).ok()?;
    if url.as_str().len() > MAX_URL
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    let trusted = match provider {
        "onedrive" => cirrove_onedrive::is_sharing_url(&url),
        "googledrive" => {
            url.port().is_none() && matches!(host, "drive.google.com" | "docs.google.com")
        }
        "dropbox" => url.port().is_none() && host == "www.dropbox.com",
        "nextcloud" => {
            let base = cirrove_nextcloud::Instance::parse(server?).ok()?;
            let base = Url::parse(base.as_str()).ok()?;
            url.origin() == base.origin() && url.path().starts_with(base.path())
        }
        _ => false,
    };
    trusted.then_some(url)
}

struct GoogleFormatSpec {
    folder_id_prefix: &'static str,
    folder_version_prefix: &'static str,
    export_id_prefix: &'static str,
    export_version_prefix: &'static str,
}

const GOOGLE_FORMATS: [GoogleFormatSpec; 9] = [
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_docx_",
        folder_version_prefix: "google-format-docx:",
        export_id_prefix: "cirrove_export_docx_",
        export_version_prefix: "google-export-docx:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_document_pdf_",
        folder_version_prefix: "google-format-document-pdf:",
        export_id_prefix: "cirrove_export_document_pdf_",
        export_version_prefix: "google-export-document-pdf:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_odt_",
        folder_version_prefix: "google-format-odt:",
        export_id_prefix: "cirrove_export_odt_",
        export_version_prefix: "google-export-odt:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_xlsx_",
        folder_version_prefix: "google-format-xlsx:",
        export_id_prefix: "cirrove_export_xlsx_",
        export_version_prefix: "google-export-xlsx:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_spreadsheet_pdf_",
        folder_version_prefix: "google-format-spreadsheet-pdf:",
        export_id_prefix: "cirrove_export_spreadsheet_pdf_",
        export_version_prefix: "google-export-spreadsheet-pdf:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_ods_",
        folder_version_prefix: "google-format-ods:",
        export_id_prefix: "cirrove_export_ods_",
        export_version_prefix: "google-export-ods:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_pptx_",
        folder_version_prefix: "google-format-pptx:",
        export_id_prefix: "cirrove_export_pptx_",
        export_version_prefix: "google-export-pptx:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_presentation_pdf_",
        folder_version_prefix: "google-format-presentation-pdf:",
        export_id_prefix: "cirrove_export_presentation_pdf_",
        export_version_prefix: "google-export-presentation-pdf:",
    },
    GoogleFormatSpec {
        folder_id_prefix: "cirrove_format_odp_",
        folder_version_prefix: "google-format-odp:",
        export_id_prefix: "cirrove_export_odp_",
        export_version_prefix: "google-export-odp:",
    },
];

fn google_format_source(id: &str) -> Option<&str> {
    GOOGLE_FORMATS
        .iter()
        .find_map(|spec| id.strip_prefix(spec.folder_id_prefix))
}

pub(crate) fn google_source_id(node: &Node) -> Result<&str, Refusal> {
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

pub(crate) fn resolved_target_id<'a>(provider: &str, node: &'a Node) -> Result<&'a str, Refusal> {
    match provider {
        "googledrive" => google_source_id(node),
        _ => Ok(node.id.as_str()),
    }
}

pub(crate) fn resolved_target_kind(
    provider: &str,
    node: &Node,
    target_id: &str,
) -> ShareTargetKind {
    if provider == "googledrive" && node.id != target_id {
        return ShareTargetKind::Package;
    }
    if node.package {
        ShareTargetKind::Package
    } else if node.kind == NodeKind::Folder {
        ShareTargetKind::Folder
    } else {
        ShareTargetKind::File
    }
}

fn is_ascii_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn is_lower_hex(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn google_node_matches_version(node: &Node, target_id: &str, expected: &str) -> bool {
    if !is_ascii_digits(expected) {
        return false;
    }
    if node.id.starts_with("cirrove_export_") {
        if node.package || node.kind != NodeKind::File || node.etag.is_some() {
            return false;
        }
        let Some(spec) = GOOGLE_FORMATS
            .iter()
            .find(|spec| node.id.starts_with(spec.export_id_prefix))
        else {
            return false;
        };
        let Some(id_hex) = node.id.strip_prefix(spec.export_id_prefix) else {
            return false;
        };
        if id_hex.len() != 64 || !is_lower_hex(id_hex) {
            return false;
        }
        let expected_parent = format!("{}{target_id}", spec.folder_id_prefix);
        if node.parent_id.as_deref() != Some(expected_parent.as_str()) {
            return false;
        }
        let Some(rest) = node
            .content_version
            .as_deref()
            .and_then(|cv| cv.strip_prefix(spec.export_version_prefix))
        else {
            return false;
        };
        let Some((ver, digest)) = rest.split_once(':') else {
            return false;
        };
        return is_ascii_digits(ver) && ver == expected && is_lower_hex(digest);
    }
    if node.id.starts_with("cirrove_format_") {
        if !node.package
            || node.kind != NodeKind::Folder
            || node.etag.is_some()
            || node.parent_id.as_deref() != Some(target_id)
        {
            return false;
        }
        let Some(spec) = GOOGLE_FORMATS
            .iter()
            .find(|spec| node.id.strip_prefix(spec.folder_id_prefix) == Some(target_id))
        else {
            return false;
        };
        let Some(ver) = node
            .content_version
            .as_deref()
            .and_then(|cv| cv.strip_prefix(spec.folder_version_prefix))
        else {
            return false;
        };
        return is_ascii_digits(ver) && ver == expected;
    }
    if let Some(suffix) = node.id.strip_prefix("cirrove_native_link_") {
        return !suffix.is_empty()
            && !node.package
            && node.kind == NodeKind::File
            && node.etag.is_none()
            && node.parent_id.as_deref() == Some(target_id)
            && node.content_version.as_deref() == Some("google-native-link:v1");
    }
    if node.id != target_id || node.id.starts_with("cirrove_") {
        return false;
    }
    if node.package {
        if node.kind != NodeKind::Folder {
            return false;
        }
        let Some(ver_e) = node
            .etag
            .as_deref()
            .and_then(|tag| tag.strip_prefix("google-version:"))
        else {
            return false;
        };
        let Some(cv) = node.content_version.as_deref() else {
            return false;
        };
        let Some(ver_c) = [
            "google-native-document:",
            "google-native-spreadsheet:",
            "google-native-presentation:",
        ]
        .into_iter()
        .find_map(|prefix| cv.strip_prefix(prefix)) else {
            return false;
        };
        return is_ascii_digits(ver_e)
            && is_ascii_digits(ver_c)
            && ver_e == expected
            && ver_c == expected;
    }

    let mut saw_matching_version = false;
    if let Some(tag) = node.etag.as_deref() {
        let Some(ver_e) = tag.strip_prefix("google-version:") else {
            return false;
        };
        if !is_ascii_digits(ver_e) || ver_e != expected {
            return false;
        }
        saw_matching_version = true;
    }
    if let Some(cv) = node.content_version.as_deref() {
        if let Some(ver_c) = cv.strip_prefix("google-version:") {
            if !is_ascii_digits(ver_c) || ver_c != expected {
                return false;
            }
            saw_matching_version = true;
        } else if let Some(rev) = cv.strip_prefix("google-revision:") {
            if !saw_matching_version || rev.is_empty() || rev.chars().any(char::is_control) {
                return false;
            }
        } else {
            return false;
        }
    }
    saw_matching_version
}

/// Compare the locally indexed/projected revision with `confirmation.revision`,
/// including looking up the cached enclosing Google package node (and format
/// folder) without waking cold package exports.
pub(crate) async fn check_local_revision(
    engine: &std::sync::Arc<Engine>,
    scope: &Scope,
    node: &Node,
    target_id: &str,
    expected_revision: Option<&str>,
) -> bool {
    let Some(expected) = expected_revision.filter(|rev| !rev.is_empty()) else {
        return false;
    };
    if node
        .etag
        .as_deref()
        .is_some_and(|tag| tag.starts_with("working:"))
    {
        return false;
    }
    match engine.provider.provider_id() {
        "googledrive" => {
            if !google_node_matches_version(node, target_id, expected) {
                return false;
            }
            if node.id != target_id {
                if let Some(parent_id) = node.parent_id.as_deref()
                    && parent_id != target_id
                {
                    let Ok(parent_node) = engine.status_node(scope, parent_id, true).await else {
                        return false;
                    };
                    if !parent_node.id.starts_with("cirrove_format_")
                        || !google_node_matches_version(&parent_node, target_id, expected)
                    {
                        return false;
                    }
                }
                let Ok(source_node) = engine.status_node(scope, target_id, true).await else {
                    return false;
                };
                return source_node.package
                    && google_node_matches_version(&source_node, target_id, expected);
            }
            true
        }
        "onedrive" | "nextcloud" => match node.etag.as_deref() {
            Some(local_etag) => local_etag == expected,
            None => true,
        },
        _ => true,
    }
}

async fn bounded_within<T>(
    deadline: Duration,
    on_timeout: Refusal,
    lookup: impl Future<Output = Result<T, ShareError>>,
) -> Result<T, Refusal> {
    match tokio::time::timeout(deadline, lookup).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(err.into()),
        Err(_) => Err(on_timeout),
    }
}

async fn bounded<T>(lookup: impl Future<Output = Result<T, ShareError>>) -> Result<T, Refusal> {
    bounded_within(PROVIDER_DEADLINE, Refusal::Unavailable, lookup).await
}

pub(crate) async fn inquire_sharing(
    engine: &Engine,
    scope: &Scope,
    node: &Node,
    at_mount_root: bool,
    writable_connection: bool,
) -> Result<ItemSharingReply, Refusal> {
    let account = &engine.account;
    let provider = engine.provider.provider_id();
    let server = configured_server(account).map(|instance| instance.as_str().to_owned());

    let is_root =
        at_mount_root || (node.id == account.root_id && scope.collection == account.drive.id);
    if is_root {
        let web = browser_url::item_url(engine, scope, node).await?;
        let raw_url = web.url.ok_or(Refusal::UntrustedUrl)?;
        let checked = validate_sharing_url(provider, server.as_deref(), &raw_url)
            .ok_or(Refusal::UntrustedUrl)?;
        let drive_name = if !account.drive.name.is_empty() {
            account.drive.name.clone()
        } else {
            account.label.clone()
        };
        return Ok(ItemSharingReply {
            item_name: Some(drive_name),
            url: Some(checked.into()),
            server,
            native: None,
            restriction: Some(ROOT_RESTRICTION.into()),
            restriction_code: Some(ShareRestrictionCode::MountRoot),
            ..Default::default()
        });
    }

    let target_id = resolved_target_id(provider, node)?;
    let inquiry = bounded(engine.provider.item_sharing(
        scope,
        target_id,
        &account.identity.tenant_id,
        &engine.cancel,
    ))
    .await?;
    let raw_url = inquiry.url.ok_or(Refusal::UntrustedUrl)?;
    let checked_url =
        validate_sharing_url(provider, server.as_deref(), &raw_url).ok_or(Refusal::UntrustedUrl)?;

    let (native, restriction, restriction_code) = match inquiry.native {
        Some(options) if writable_connection && account.access == AccessMode::ReadWrite => {
            (Some(options), None, None)
        }
        Some(_) => (
            None,
            Some(READ_ONLY_RESTRICTION.into()),
            Some(ShareRestrictionCode::ReadOnlyMount),
        ),
        None => (None, inquiry.restriction, inquiry.restriction_code),
    };

    Ok(ItemSharingReply {
        item_name: Some(if inquiry.item_name.is_empty() {
            node.name.clone()
        } else {
            inquiry.item_name
        }),
        url: Some(checked_url.into()),
        server,
        native,
        restriction,
        restriction_code,
        ..Default::default()
    })
}

pub(crate) async fn prepare_create_share_link(
    engine: &Engine,
    scope: &Scope,
    request: &CreateShareLinkRequest,
) -> Result<Box<dyn PreparedShareLink>, Refusal> {
    let account = &engine.account;
    if let Some(raw_date) = request.expires_on.as_deref() {
        validate_expiration(Some(raw_date), true, false, None, SystemTime::now())?;
    }
    let params = ShareLinkParams {
        confirmation: request.confirmation.clone(),
        audience: request.audience,
        access: request.access,
        expires_on: request.expires_on.clone(),
    };
    bounded_within(
        PREPARE_DEADLINE,
        Refusal::Unavailable,
        engine.provider.prepare_share_link(
            scope,
            &account.identity.tenant_id,
            &params,
            &engine.cancel,
        ),
    )
    .await
}

pub(crate) async fn execute_prepared_share_link(
    engine: &Engine,
    prepared: Box<dyn PreparedShareLink>,
) -> Result<CreateShareLinkReply, Refusal> {
    let account = &engine.account;
    let provider = engine.provider.provider_id();
    let server = configured_server(account).map(|instance| instance.as_str().to_owned());

    let created = bounded_within(
        DISPATCH_DEADLINE,
        Refusal::Uncertain,
        prepared.dispatch(&engine.cancel),
    )
    .await
    .map_err(|refusal| match refusal {
        Refusal::UntrustedUrl => Refusal::Uncertain,
        other => other,
    })?;
    let checked = validate_sharing_url(provider, server.as_deref(), &created.url)
        .ok_or(Refusal::Uncertain)?;
    Ok(CreateShareLinkReply {
        url: Some(checked.into()),
        server,
        ..Default::default()
    })
}

/// Answer the `item-sharing` control request.
pub(crate) async fn handle_item_sharing(
    body: &str,
    manager: Option<&crate::manager::Manager>,
) -> ItemSharingReply {
    let result = async {
        let request: ItemSharingRequest =
            serde_json::from_str(body).map_err(|_| Refusal::InvalidRequest)?;
        if !valid_path(&request.path) {
            return Err(Refusal::InvalidRequest);
        }
        manager
            .ok_or(Refusal::NoAccounts)?
            .item_sharing(&request)
            .await
    };
    match tokio::time::timeout(REQUEST_DEADLINE, result).await {
        Ok(Ok(reply)) => reply,
        Ok(Err(refusal)) => refusal.into(),
        Err(_) => Refusal::Unavailable.into(),
    }
}

/// Answer the `create-share-link` control request.
pub(crate) async fn handle_create_share_link(
    body: &str,
    manager: Option<&crate::manager::Manager>,
) -> CreateShareLinkReply {
    let dispatched = std::sync::atomic::AtomicBool::new(false);
    let result = async {
        let request: CreateShareLinkRequest =
            serde_json::from_str(body).map_err(|_| Refusal::InvalidRequest)?;
        if request.path.is_empty()
            || !valid_path(&request.path)
            || request.confirmation.collection.is_empty()
            || request.confirmation.item_id.is_empty()
            || request
                .confirmation
                .revision
                .as_deref()
                .is_none_or(str::is_empty)
        {
            return Err(Refusal::InvalidRequest);
        }
        if let Some(raw_date) = request.expires_on.as_deref() {
            validate_expiration(Some(raw_date), true, false, None, SystemTime::now())?;
        }
        manager
            .ok_or(Refusal::NoAccounts)?
            .create_share_link(&request, &dispatched)
            .await
    };
    match tokio::time::timeout(REQUEST_DEADLINE, result).await {
        Ok(Ok(reply)) => reply,
        Ok(Err(refusal)) => refusal.into(),
        Err(_) if dispatched.load(std::sync::atomic::Ordering::SeqCst) => Refusal::Uncertain.into(),
        Err(_) => Refusal::Unavailable.into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShareClientError {
    #[error("the selected path is too long for a Cirrove sharing request")]
    RequestTooLong,
    #[error("this Cirrove service cannot manage cloud sharing, update it first")]
    CapabilityUnavailable,
    #[error("Cirrove service is not reachable")]
    ServiceUnreachable,
    #[error("{message}")]
    Refused {
        code: Option<Refusal>,
        message: String,
    },
}

pub fn ensure_control_request_fits<B: Serialize>(verb: &str, body: &B) -> anyhow::Result<()> {
    let encoded = serde_json::to_string(body)?;
    let wire_bytes = verb.len() + 1 + encoded.len() + 1;
    if wire_bytes > MAX_CONTROL_REQUEST_BYTES {
        return Err(anyhow::Error::new(ShareClientError::RequestTooLong));
    }
    Ok(())
}

fn normalize_pinned_server(provider: &str, server: Option<&str>) -> Option<Option<String>> {
    if provider == "nextcloud" {
        let instance = cirrove_nextcloud::Instance::parse(server?).ok()?;
        Some(Some(instance.as_str().to_owned()))
    } else if server.is_some() {
        None
    } else {
        Some(None)
    }
}

/// Client helper: query `item-sharing` and re-validate the returned URL.
pub async fn item_sharing(
    socket: &Path,
    request: &ItemSharingRequest,
) -> anyhow::Result<ItemSharingReply> {
    ensure_control_request_fits(ITEM_SHARING_CAPABILITY, request)?;
    let capabilities = crate::capabilities(socket).await?;
    if capabilities.capabilities.get(ITEM_SHARING_CAPABILITY) != Some(&1) {
        return Err(anyhow::Error::new(ShareClientError::CapabilityUnavailable));
    }
    let reply: ItemSharingReply = crate::request_within(
        socket,
        ITEM_SHARING_CAPABILITY,
        Some(request),
        "Cirrove item sharing",
        CLIENT_DEADLINE,
    )
    .await?;
    if reply.refusal.is_some() || reply.code.is_some() {
        let code = reply.code;
        let message = reply
            .refusal
            .unwrap_or_else(|| code.unwrap_or(Refusal::Unknown).to_string());
        return Err(anyhow::Error::new(ShareClientError::Refused {
            code,
            message,
        }));
    }
    let untrusted = || {
        anyhow::Error::new(ShareClientError::Refused {
            code: Some(Refusal::UntrustedUrl),
            message: Refusal::UntrustedUrl.to_string(),
        })
    };
    let pinned_server =
        normalize_pinned_server(&request.selection.provider, reply.server.as_deref())
            .ok_or_else(untrusted)?;
    let raw_url = reply.url.as_deref().ok_or_else(untrusted)?;
    let checked = validate_sharing_url(
        &request.selection.provider,
        pinned_server.as_deref(),
        raw_url,
    )
    .ok_or_else(untrusted)?;
    Ok(ItemSharingReply {
        url: Some(checked.into()),
        server: pinned_server,
        ..reply
    })
}

/// Client helper: send `create-share-link` and re-validate the returned URL
/// strictly against the `expected_server` pinned from `item-sharing`.
///
/// Pre-send failures (request > 8,192 bytes, invalid `expected_server`, missing
/// capability, or socket `connect()` failure before any `create-share-link`
/// bytes are written) report their non-uncertain errors. Any failure after
/// connecting and beginning to transmit `create-share-link` — including socket
/// drops, timeouts, malformed JSON, or unverifiable non-refusal replies —
/// reports `Refusal::Uncertain` so the caller does not invite duplicate grants.
pub async fn create_share_link(
    socket: &Path,
    request: &CreateShareLinkRequest,
    expected_server: Option<&str>,
) -> anyhow::Result<Url> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    ensure_control_request_fits(CREATE_SHARE_LINK_CAPABILITY, request)?;
    let pinned_expected = normalize_pinned_server(&request.selection.provider, expected_server)
        .ok_or_else(|| {
            anyhow::Error::new(ShareClientError::Refused {
                code: Some(Refusal::UntrustedUrl),
                message: Refusal::UntrustedUrl.to_string(),
            })
        })?;
    let capabilities = crate::capabilities(socket).await?;
    if capabilities.capabilities.get(CREATE_SHARE_LINK_CAPABILITY) != Some(&1) {
        return Err(anyhow::Error::new(ShareClientError::CapabilityUnavailable));
    }

    let mut line = String::from(CREATE_SHARE_LINK_CAPABILITY);
    line.push(' ');
    line.push_str(&serde_json::to_string(request)?);
    line.push('\n');

    let deadline = tokio::time::Instant::now() + CLIENT_DEADLINE;
    let mut stream =
        match tokio::time::timeout_at(deadline, tokio::net::UnixStream::connect(socket)).await {
            Ok(Ok(stream)) => stream,
            _ => return Err(anyhow::Error::new(ShareClientError::ServiceUnreachable)),
        };

    let uncertain = || {
        anyhow::Error::new(ShareClientError::Refused {
            code: Some(Refusal::Uncertain),
            message: Refusal::Uncertain.to_string(),
        })
    };

    let raw_reply = tokio::time::timeout_at(deadline, async {
        stream.write_all(line.as_bytes()).await.ok()?;
        let mut buf = Vec::new();
        stream
            .take(1024 * 1024 + 1)
            .read_to_end(&mut buf)
            .await
            .ok()?;
        if buf.is_empty() || buf.len() > 1024 * 1024 {
            return None;
        }
        serde_json::from_slice::<CreateShareLinkReply>(&buf).ok()
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(uncertain)?;

    if raw_reply.refusal.is_some() || raw_reply.code.is_some() {
        let code = raw_reply.code;
        let message = raw_reply
            .refusal
            .unwrap_or_else(|| code.unwrap_or(Refusal::Unknown).to_string());
        return Err(anyhow::Error::new(ShareClientError::Refused {
            code,
            message,
        }));
    }

    let reply_server =
        normalize_pinned_server(&request.selection.provider, raw_reply.server.as_deref())
            .ok_or_else(uncertain)?;
    if reply_server != pinned_expected {
        return Err(uncertain());
    }
    raw_reply
        .url
        .and_then(|url| {
            validate_sharing_url(
                &request.selection.provider,
                pinned_expected.as_deref(),
                &url,
            )
        })
        .ok_or_else(uncertain)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[derive(Clone)]
enum PathStep {
    Root(OsString),
    Parent,
    Normal(OsString),
}

fn push_steps(path: &Path, front: bool, queue: &mut VecDeque<PathStep>) {
    let steps: Vec<PathStep> = path
        .components()
        .filter_map(|component| match component {
            Component::Prefix(p) => Some(PathStep::Root(p.as_os_str().to_owned())),
            Component::RootDir => Some(PathStep::Root(Component::RootDir.as_os_str().to_owned())),
            Component::CurDir => None,
            Component::ParentDir => Some(PathStep::Parent),
            Component::Normal(part) => Some(PathStep::Normal(part.to_owned())),
        })
        .collect();
    if front {
        for step in steps.into_iter().rev() {
            queue.push_front(step);
        }
    } else {
        queue.extend(steps);
    }
}

/// Follow host symlinks outside mounted Cirrove drives, then resolve components
/// inside a mount purely lexically so cold FUSE package exports are never woken.
pub fn resolve_outside_mounts(path: &Path, mounts: &[PathBuf]) -> anyhow::Result<PathBuf> {
    let raw = std::path::absolute(path)?;
    let inside_mount = |candidate: &Path| {
        mounts
            .iter()
            .any(|mount| candidate == mount || candidate.starts_with(mount))
    };
    let mut queue = VecDeque::new();
    push_steps(&raw, false, &mut queue);
    let mut resolved = PathBuf::new();
    let mut followed = 0usize;
    while let Some(step) = queue.pop_front() {
        match step {
            PathStep::Root(root) => resolved.push(root),
            PathStep::Parent => {
                resolved.pop();
            }
            PathStep::Normal(part) => {
                resolved.push(part);
                if !inside_mount(&resolved)
                    && let Ok(meta) = std::fs::symlink_metadata(&resolved)
                    && meta.file_type().is_symlink()
                {
                    followed += 1;
                    if followed > 40 {
                        anyhow::bail!("too many symbolic links while resolving path");
                    }
                    let target = std::fs::read_link(&resolved)?;
                    if target.is_absolute() {
                        resolved.clear();
                    } else {
                        resolved.pop();
                    }
                    push_steps(&target, true, &mut queue);
                }
            }
        }
    }
    Ok(resolved)
}

/// Resolve `path` lexically inside mounted Cirrove drives and bind it to the
/// innermost active mount reported by `status`.
pub fn select_mounted_path(
    status: &crate::Status,
    path: &Path,
) -> anyhow::Result<(PathBuf, ItemSharingRequest)> {
    use anyhow::Context;
    let mounts: Vec<PathBuf> = status
        .accounts
        .iter()
        .filter(|account| account.mounted)
        .map(|account| normalize_lexical(&account.mount_path))
        .collect();
    let resolved = resolve_outside_mounts(path, &mounts)?;
    let account = status
        .accounts
        .iter()
        .filter(|account| {
            account.mounted && resolved.starts_with(normalize_lexical(&account.mount_path))
        })
        .max_by_key(|account| normalize_lexical(&account.mount_path).components().count())
        .context("this path is not inside a mounted Cirrove drive")?;
    if account.recovery_only {
        anyhow::bail!("{}", Refusal::RecoveryOnly);
    }
    let mount = normalize_lexical(&account.mount_path);
    let relative = resolved
        .strip_prefix(&mount)?
        .to_str()
        .context("this path is not valid UTF-8")?
        .to_owned();
    Ok((
        resolved,
        ItemSharingRequest {
            selection: SelectedMountRequest {
                label: account.label.clone(),
                account: account.account_id.clone(),
                provider: account.provider.clone(),
                drive: account.drive_id.clone(),
                root: account.root_id.clone(),
                mount: account.mount_path.clone(),
            },
            path: relative,
        },
    ))
}

#[cfg(test)]
#[path = "sharing/tests.rs"]
mod tests;
