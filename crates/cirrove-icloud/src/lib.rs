//! Experimental, native, read-only iCloud Drive transport.
//!
//! This module never invokes or reads another cloud client. Apple does not
//! publish a stable iCloud Drive API. The service has an internal read-only
//! account path and connection UI, but their live behavior and provider reliability
//! remain unvalidated.

#[cfg(test)]
mod cookie_tests;
#[cfg(test)]
mod download_tests;
mod file_create;
mod file_move;
mod file_rename;
mod file_trash;
mod native_trash;
pub use native_trash::ICloudNativeTrash;
mod folder_create;
mod folder_move;
mod folder_rename;
mod folder_trash;
mod handoff_transport;
#[cfg(feature = "write-probe")]
pub use handoff_transport::packages::NativeInstallPreflightProbe;
#[cfg(feature = "write-probe")]
mod metadata_shape_probe;
#[cfg(feature = "write-probe")]
mod owned_manifest_probe;
#[cfg(feature = "write-probe")]
mod owned_readiness_probe;
#[cfg(feature = "write-probe")]
mod owned_renewal_probe;
mod session_identity;
#[cfg(feature = "write-probe")]
pub use owned_manifest_probe::OwnedManifestObservation;
#[cfg(feature = "write-probe")]
pub use owned_readiness_probe::OwnedReadinessObservation;
#[cfg(feature = "write-probe")]
mod owned_file_rename;
#[cfg(feature = "write-probe")]
mod owned_folder;
#[cfg(feature = "write-probe")]
mod owned_folder_move;
#[cfg(feature = "write-probe")]
mod owned_folder_remove;
#[cfg(feature = "write-probe")]
mod owned_folder_rename;
mod owned_handoff;
#[cfg(feature = "write-probe")]
mod owned_mounted_file_move;
mod owned_mounted_replace;
#[cfg(feature = "write-probe")]
mod owned_move;
#[cfg(feature = "write-probe")]
mod owned_mutation;
#[cfg(feature = "write-probe")]
mod owned_package_create;
#[cfg(feature = "write-probe")]
mod owned_upload;
#[cfg(feature = "write-probe")]
pub use owned_package_create::{
    OwnedPackageCreate, OwnedPackagePlan, PackageAllocationRefusal, PackageCreateInspection,
};
mod package_semantic;
pub use package_semantic::package_flat_archive_semantic_identity_v2;
pub use package_semantic::{
    PACKAGE_SEMANTIC_IDENTITY_VERSION, PackageSemanticComparison, PackageSemanticIdentity,
    compare_package_archives, compare_package_archives_with_roots,
    package_archive_semantic_identity, package_archive_semantic_identity_versioned,
};
mod package_archive;
mod probe_timing;
#[cfg(feature = "write-probe")]
pub use package_archive::canonical_export;
#[cfg(feature = "write-probe")]
mod package_trash_probe;
#[cfg(feature = "write-probe")]
pub use package_trash_probe::{
    OwnedPackageRestoreProbe, OwnedPackageRestoreShape, OwnedPackageTrashProbe,
    PackageRestoreInspection, PackageRestorePhase, PackageTrashInspection, PackageTrashLocation,
    PackageTrashPhase, PackageTrashRefusal, RestorePathShape,
};
mod package_trash;
#[cfg(feature = "write-probe")]
pub use package_trash::{OwnedPackageTrashRequest, VerifiedPackageTrash};
#[cfg(feature = "write-probe")]
mod owned_fixture_read;
mod package_download;
#[cfg(feature = "write-probe")]
pub use owned_fixture_read::FixtureRepresentation;
mod package_upload;
pub use package_download::PackageDownload;
pub use package_upload::{PackageReceiptError, PackageUploadReceipt, parse_package_upload_receipt};
mod provider;
mod sealed_session;
#[cfg(feature = "write-probe")]
mod trash_lookup_probe;
#[cfg(feature = "write-probe")]
mod upload_stream_probe;
mod upload_transport;
#[cfg(feature = "write-probe")]
pub use upload_stream_probe::{UploadStreamBoundary, install_upload_stream_boundary};
#[cfg(feature = "write-probe")]
mod write_probe;
mod write_transport;
pub use file_create::ICloudFileCreate;
pub use file_move::ICloudFileMove;
pub use file_rename::ICloudFileRename;
pub use file_trash::ICloudFileTrash;
pub use folder_create::ICloudFolderCreate;
pub use folder_move::ICloudFolderMove;
pub use folder_rename::ICloudFolderRename;
pub use folder_trash::ICloudFolderTrash;
pub use handoff_transport::{HandoffObserved, HandoffPlan};
#[cfg(feature = "write-probe")]
pub use owned_file_rename::ICloudOwnedFixtureFileRename;
#[cfg(feature = "write-probe")]
pub use owned_folder::ICloudOwnedFixtureFolderCreate;
#[cfg(feature = "write-probe")]
pub use owned_folder_move::ICloudOwnedFixtureFolderMove;
#[cfg(feature = "write-probe")]
pub use owned_folder_remove::ICloudOwnedFixtureFolderRemove;
#[cfg(feature = "write-probe")]
pub use owned_folder_rename::ICloudOwnedFixtureFolderRename;
#[cfg(feature = "write-probe")]
pub use owned_handoff::ICloudHandoff as ICloudOwnedFixtureHandoff;
pub use owned_handoff::ICloudHandoff;
#[cfg(feature = "write-probe")]
pub use owned_mounted_file_move::ICloudOwnedMountedFileMove;
#[cfg(feature = "write-probe")]
pub use owned_mounted_replace::ICloudFileReplace as ICloudOwnedMountedReplace;
pub use owned_mounted_replace::{
    ICloudFileReplace, ICloudSealedSignIn, NativeReplacementAbandonEvidence,
    NativeReplacementAbandonRecord,
};
#[cfg(feature = "write-probe")]
pub use owned_move::{ICloudOwnedFixtureMove, ICloudOwnedMovePause};
#[cfg(feature = "write-probe")]
pub use owned_mutation::ICloudOwnedFixtureRemove;
#[cfg(feature = "write-probe")]
pub use owned_upload::ICloudOwnedFixtureUpload;
pub use provider::ICloudDrive;
pub use sealed_session::{
    SealedFolderCheckpointVault, SealedNativeTrashCheckpointVault, SealedSessionVault,
    SealedUploadCheckpointVault,
};
#[cfg(feature = "write-probe")]
pub use write_probe::{
    EmptyFolderMoveOutcome, HandoffOutcome, MoveCollisionOutcome, MoveProbeOutcome,
    OccupiedNameOutcome, PopulatedFolderMoveOutcome, RenameProbeOutcome, SameIdUpdateOutcome,
    StagedRegistrationPlan, TrashListingProbe, TrashProbeOutcome, TrashRestoreOutcome,
    ValidationFile, ValidationFolder,
};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{
    Client, Response, StatusCode,
    cookie::{CookieStore, Jar},
    header::{CONTENT_RANGE, HeaderMap, HeaderValue, RANGE},
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use srp::{Client as SrpClient, groups::G2048};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

const AUTH: &str = "https://idmsa.apple.com/appleauth/auth";
const SETUP: &str = "https://setup.icloud.com/setup/ws/1";
const DRIVE_PAGE: &str = "https://www.icloud.com/iclouddrive";

/// Only the fixed Drive landing page. Never accept downloads or sharing links.
pub fn is_browser_url(raw: &str) -> bool {
    raw.strip_suffix('/').unwrap_or(raw) == DRIVE_PAGE
}

const ICLOUD_ORIGIN: &str = "https://www.icloud.com";
// Public widget identifier embedded in the iCloud web authentication flow;
// this is not an OAuth client secret or an rclone credential.
const WEB_WIDGET_ID: &str = "d39ba9916b7251055b22c7f910e2ea796ee65e98b2ddecea8f5dde8d9d1a815d";
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.3.1 Safari/605.1.15";
pub const ROOT_ID: &str = "FOLDER::com.apple.CloudDocs::root";
const MAX_JSON: usize = 8 * 1024 * 1024;
/// Numeric file-length bound shared with Cirrove's journal and filesystem.
/// This is not an Apple service-limit or live-validation claim. Local quota,
/// remote quota and bounded transfer deadlines are enforced independently.
pub const MAX_WRITE_FILE_SIZE: u64 = i64::MAX as u64;
pub(crate) const UPLOAD_TRANSFER_TIMEOUT: Duration = Duration::from_secs(900);
pub(crate) const VERIFICATION_TRANSFER_TIMEOUT: Duration = Duration::from_secs(300);

const MAX_FILE: usize = 16 * 1024 * 1024;
const MAX_RANGE: u32 = 4 * 1024 * 1024;
const MAX_SESSION_SNAPSHOT: usize = 128 * 1024;
const MAX_COOKIE_RECORDS: usize = 128;
const MAX_COOKIE_RECORD: usize = 4096;

#[derive(Debug)]
pub(crate) struct StaleRead;

// StaleRead also covers missing items and ambiguous observations. Only a
// different, usable ETag on the exact file proves a revision conflict.
#[derive(Debug)]
struct RevisionMismatch;
impl std::fmt::Display for RevisionMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("iCloud returned a different file revision")
    }
}

fn check_file_etag(entry: &DriveEntry, id: &str, expected: &str) -> Result<()> {
    let usable = |tag: &str| handoff_transport::valid_etag(tag) && !tag.contains('*');
    if entry.drivewsid == id
        && entry.kind == "FILE"
        && entry.etag != expected
        && usable(expected)
        && usable(&entry.etag)
    {
        return Err(anyhow::Error::new(StaleRead).context(RevisionMismatch));
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct SessionRejected;

#[derive(Debug)]
pub(crate) struct PackageRepresentationRefused;

impl std::fmt::Display for PackageRepresentationRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("iCloud package representation is not ordinary file content")
    }
}
impl std::error::Error for PackageRepresentationRefused {}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DriveThrottled(pub Duration);

impl std::fmt::Display for DriveThrottled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "iCloud throttled requests; retry after {:?}", self.0)
    }
}
impl std::error::Error for DriveThrottled {}

pub(crate) fn retry_after_delay(headers: &HeaderMap) -> Duration {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(|seconds| Duration::from_secs(seconds.clamp(1, 3600)))
        .unwrap_or(Duration::from_secs(30))
}

#[derive(Debug)]
pub(crate) struct StorageRefused;

impl std::fmt::Display for StorageRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("iCloud returned HTTP 507 Insufficient Storage")
    }
}
impl std::error::Error for StorageRefused {}

/// A missing resource on an exact metadata lookup, never a download failure.
#[derive(Debug)]
struct MissingItem;
impl std::fmt::Display for MissingItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("iCloud item not found")
    }
}
impl std::error::Error for MissingItem {}

/// Exact folder metadata identifies a recoverable item outside the active tree.
#[derive(Debug)]
pub(crate) struct InactiveFolder;
impl std::fmt::Display for InactiveFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("iCloud folder is outside the active namespace")
    }
}
impl std::error::Error for InactiveFolder {}

#[derive(Debug)]
pub(crate) struct IncompleteFolder;

impl std::fmt::Display for IncompleteFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("iCloud Drive returned an incomplete folder listing")
    }
}

impl std::error::Error for IncompleteFolder {}

impl std::fmt::Display for SessionRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Apple rejected the saved iCloud session; sign in again")
    }
}

impl std::error::Error for SessionRejected {}

/// Preserve typed revision, session and storage failures at a namespace-write boundary.
/// Other failures remain uncertain; no remote response text is exposed.
/// A refusal does not establish whether an earlier mutation committed.
pub fn mutation_error(error: anyhow::Error) -> cirrove_core::mutation::MutationError {
    if error.is::<RevisionMismatch>() {
        cirrove_core::mutation::MutationError::Conflict
    } else if error.downcast_ref::<StorageRefused>().is_some() {
        cirrove_core::mutation::MutationError::InsufficientStorage
    } else if let Some(DriveThrottled(delay)) = error.downcast_ref::<DriveThrottled>() {
        cirrove_core::ProviderError::Throttled(*delay).into()
    } else if error.downcast_ref::<SessionRejected>().is_some() {
        cirrove_core::ProviderError::Authentication.into()
    } else {
        cirrove_core::mutation::MutationError::Uncertain
    }
}

/// Signed content URLs can expire independently of the account session.
/// Only typed storage or rate-limit refusals survive this boundary; 401/403 stay uncertain.
pub(crate) fn content_request_failure_with_headers(
    status: StatusCode,
    headers: &HeaderMap,
    stage: &'static str,
) -> anyhow::Error {
    if status == StatusCode::INSUFFICIENT_STORAGE {
        StorageRefused.into()
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        DriveThrottled(retry_after_delay(headers)).into()
    } else {
        anyhow!("{stage} failed ({})", status.as_u16())
    }
}

fn content_request_failure(status: StatusCode, stage: &'static str) -> anyhow::Error {
    content_request_failure_with_headers(status, &HeaderMap::new(), stage)
}

pub(crate) fn drive_request_failure_with_headers(
    status: StatusCode,
    headers: &HeaderMap,
    stage: &'static str,
) -> anyhow::Error {
    // RFC 4918 section 11.5: server storage refusal requires a separate user
    // action before retry. It does not prove the user's account quota is full
    // or establish the outcome of an earlier mutation.
    if status == StatusCode::INSUFFICIENT_STORAGE {
        StorageRefused.into()
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        DriveThrottled(retry_after_delay(headers)).into()
    } else if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        SessionRejected.into()
    } else {
        anyhow!("{stage} failed ({})", status.as_u16())
    }
}

fn drive_request_failure(status: StatusCode, stage: &'static str) -> anyhow::Error {
    drive_request_failure_with_headers(status, &HeaderMap::new(), stage)
}

impl std::fmt::Display for StaleRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("iCloud file no longer matches the requested revision")
    }
}

impl std::error::Error for StaleRead {}

const LISTING_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInStep {
    Ready,
    NeedsTrustedDeviceCode,
}

/// A failed password sign-in request. The status and phase contain no account data.
#[derive(Debug)]
pub struct SignInResponseError {
    status: StatusCode,
    during_start: bool,
}

impl SignInResponseError {
    pub fn status_code(&self) -> u16 {
        self.status.as_u16()
    }

    pub fn during_start(&self) -> bool {
        self.during_start
    }
}

impl std::fmt::Display for SignInResponseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stage = if self.during_start {
            "start"
        } else {
            "complete"
        };
        write!(
            f,
            "Apple did not {stage} iCloud sign-in (HTTP {})",
            self.status_code()
        )
    }
}

impl std::error::Error for SignInResponseError {}

fn check_sign_in_start(status: StatusCode) -> Result<()> {
    if status != StatusCode::OK {
        return Err(SignInResponseError {
            status,
            during_start: true,
        }
        .into());
    }
    Ok(())
}

fn sign_in_completion(status: StatusCode) -> Result<SignInStep> {
    match status {
        StatusCode::OK => Ok(SignInStep::Ready),
        StatusCode::CONFLICT => Ok(SignInStep::NeedsTrustedDeviceCode),
        status => Err(SignInResponseError {
            status,
            during_start: false,
        }
        .into()),
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct DriveEntry {
    pub drivewsid: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub docwsid: String,
    #[serde(default, rename = "item_id", deserialize_with = "null_to_default")]
    pub item_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub zone: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub extension: String,
    #[serde(default, rename = "parentId", deserialize_with = "null_to_default")]
    pub parent_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub etag: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub size: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub items: Vec<DriveEntry>,
    #[serde(default, rename = "numberOfItems")]
    pub number_of_items: Option<usize>,
}

// Retain the folder envelope's recovery marker without changing public child
// entries or their serialized cursor fingerprints. Ordinary traversal preserves
// its existing semantics; direct active-node observations use the stricter view.
#[derive(Deserialize)]
struct FolderEnvelope {
    #[serde(flatten)]
    entry: DriveEntry,
    #[serde(default, rename = "restorePath")]
    restore_path: Option<serde_json::Value>,
}

impl DriveEntry {
    pub fn display_name(&self) -> String {
        if self.extension.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.name, self.extension)
        }
    }

    pub fn is_folder(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "FOLDER" | "APP_CONTAINER" | "APP_LIBRARY"
        )
    }
}

fn check_expected_revision(entry: &DriveEntry, expected: Option<(&str, u64)>) -> Result<()> {
    if let Some((etag, size)) = expected
        && (etag.is_empty() || entry.is_folder() || entry.etag != etag || entry.size != size)
    {
        return Err(StaleRead.into());
    }
    Ok(())
}

#[derive(Default, Deserialize)]
struct AccountInfo {
    #[serde(default, rename = "dsInfo")]
    ds_info: Option<serde_json::Value>,
    webservices: std::collections::HashMap<String, Option<WebService>>,
}

#[derive(Debug, Deserialize)]
struct WebService {
    url: Option<String>,
}

fn null_to_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
struct SrpChallenge {
    iteration: u32,
    salt: String,
    protocol: String,
    b: String,
    c: String,
}

#[derive(Deserialize)]
struct DownloadLocation {
    data_token: Option<DownloadToken>,
    package_token: Option<DownloadToken>,
}

// Deliberately no Debug: these URLs contain provider credentials.
enum ContentRepresentation {
    Data(Url),
    Package(Url),
}

impl DownloadLocation {
    fn resolve(self) -> Result<ContentRepresentation> {
        match (self.data_token, self.package_token) {
            (Some(data), None) => Ok(ContentRepresentation::Data(checked_content_url(&data.url)?)),
            (None, Some(package)) => Ok(ContentRepresentation::Package(checked_content_url(
                &package.url,
            )?)),
            (None, None) => bail!("iCloud did not provide a download location"),
            (Some(_), Some(_)) => bail!("iCloud returned ambiguous content representations"),
        }
    }
}

impl ContentRepresentation {
    #[cfg(any(test, feature = "write-probe"))]
    fn for_exact_read(self) -> Url {
        // Read callers still validate the complete length/range and source revision.
        // Package materialization with its own length is a separate open path.
        match self {
            Self::Data(url) | Self::Package(url) => url,
        }
    }

    fn for_ordinary_file(self) -> Result<Url> {
        match self {
            Self::Data(url) => Ok(url),
            Self::Package(_) => Err(PackageRepresentationRefused.into()),
        }
    }
}

#[derive(Deserialize)]
struct DownloadToken {
    url: String,
}

#[derive(Default, Serialize, Deserialize)]
struct SessionHeaders {
    scnt: String,
    session_id: String,
    session_token: String,
    trust_token: String,
    account_country: String,
    auth_attributes: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct CookieRecord {
    source: String,
    set_cookie: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lifetime: Option<CookieLifetime>,
}

// Kept inside the sealed snapshot, never exposed as authentication diagnostics.
// Legacy records have no receipt time. Their first-restoration anchor preserves
// compatibility, and becomes durable only if the caller explicitly saves again.
// Loading is read-only: reloading unchanged legacy ciphertext cannot recover the
// original deadline and can still re-anchor it. Do not invent it from filemtime.
#[derive(Clone, Serialize, Deserialize)]
struct CookieLifetime {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    received_at_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restored_at_unix: Option<i64>,
    expires_at_unix: Option<i64>,
}

impl CookieLifetime {
    fn at(cookie: &cookie::Cookie<'_>, at: i64, received: bool) -> Result<Self> {
        // Same RFC 6265 upper bound used by cookie_store, without overflowing
        // when a server supplies an extremely large Max-Age.
        const MAX_EXPIRY: i64 = 253_402_300_799; // 9999-12-31 23:59:59 UTC
        if !(0..=MAX_EXPIRY).contains(&at) {
            bail!("invalid iCloud cookie receipt time");
        }
        let expires_at_unix = if let Some(max_age) = cookie.max_age() {
            Some(if max_age.whole_seconds() <= 0 {
                0
            } else {
                at.saturating_add(max_age.whole_seconds()).min(MAX_EXPIRY)
            })
        } else {
            cookie.expires_datetime().map(|date| date.unix_timestamp())
        };
        Ok(Self {
            received_at_unix: received.then_some(at),
            restored_at_unix: (!received).then_some(at),
            expires_at_unix,
        })
    }

    fn validate(&self, cookie: &cookie::Cookie<'_>) -> Result<()> {
        let at = match (self.received_at_unix, self.restored_at_unix) {
            (Some(at), None) | (None, Some(at)) => at,
            _ => bail!("invalid saved iCloud cookie lifetime"),
        };
        if Self::at(cookie, at, self.received_at_unix.is_some())?.expires_at_unix
            != self.expires_at_unix
        {
            bail!("inconsistent saved iCloud cookie lifetime");
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct SessionSnapshot {
    version: u8,
    account_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trusted_dsid_hash: Option<String>,
    headers: SessionHeaders,
    drive_endpoint: String,
    docs_endpoint: String,
    cookies: Vec<CookieRecord>,
}

#[derive(Default)]
struct CookieRecords {
    records: Vec<CookieRecord>,
    revision: u64,
}

#[derive(Default)]
struct RecordingCookies {
    jar: Jar,
    records: Mutex<CookieRecords>,
    overflow: AtomicBool,
}

impl RecordingCookies {
    #[cfg(test)]
    fn records(&self) -> Result<Vec<CookieRecord>> {
        Ok(self.records_with_revision()?.0)
    }

    fn records_with_revision(&self) -> Result<(Vec<CookieRecord>, u64)> {
        let guard = self
            .records
            .lock()
            .map_err(|_| anyhow!("iCloud cookie store is unavailable"))?;
        if self.overflow.load(Ordering::Relaxed) {
            bail!("iCloud session contains too many cookies to save safely");
        }
        Ok((guard.records.clone(), guard.revision))
    }

    fn restore(&self, records: Vec<CookieRecord>) -> Result<()> {
        self.restore_at(
            records,
            cookie::time::OffsetDateTime::now_utc().unix_timestamp(),
        )
    }

    fn restore_at(&self, mut records: Vec<CookieRecord>, restored_at: i64) -> Result<()> {
        if records.len() > MAX_COOKIE_RECORDS {
            bail!("saved iCloud session has too many cookies");
        }
        for record in &mut records {
            if record.set_cookie.len() > MAX_COOKIE_RECORD {
                bail!("saved iCloud cookie exceeds limit");
            }
            let url = Url::parse(&record.source)
                .map_err(|_| anyhow!("invalid saved iCloud cookie source"))?;
            if !allowed_cookie_source(&url) || url.query().is_some() || url.fragment().is_some() {
                bail!("saved iCloud cookie source is outside Apple authentication");
            }
            let mut cookie = match cookie::Cookie::parse(record.set_cookie.as_str()) {
                Ok(cookie) => cookie,
                // reqwest ignores malformed headers. Do not turn an ignored
                // legacy header into loss of an otherwise usable saved session.
                Err(_) if record.lifetime.is_none() => continue,
                Err(_) => bail!("invalid saved iCloud cookie"),
            };
            if record.lifetime.is_none() {
                record.lifetime = Some(CookieLifetime::at(&cookie, restored_at, false)?);
            }
            let Some(lifetime) = record.lifetime.as_ref() else {
                bail!("missing saved iCloud cookie lifetime");
            };
            lifetime.validate(&cookie)?;
            if let Some(expires_at) = lifetime.expires_at_unix {
                // Replay expired records too: they must delete an earlier cookie
                // with the same name/domain/path rather than resurrecting it.
                // Live replay uses only absolute Expires; an elapsed deadline
                // uses Max-Age=0 as a tombstone, never a renewed positive age.
                cookie.set_max_age(
                    (expires_at <= restored_at).then_some(cookie::time::Duration::ZERO),
                );
                cookie.set_expires(
                    cookie::time::OffsetDateTime::from_unix_timestamp(expires_at)
                        .map_err(|_| anyhow!("invalid saved iCloud cookie expiration"))?,
                );
                self.jar.add_cookie_str(&cookie.to_string(), &url);
            } else {
                self.jar.add_cookie_str(&record.set_cookie, &url);
            }
        }
        *self
            .records
            .lock()
            .map_err(|_| anyhow!("iCloud cookie store is unavailable"))? = CookieRecords {
            records,
            revision: 0,
        };
        Ok(())
    }
}

impl CookieStore for RecordingCookies {
    fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        // Floor to seconds: at most one second early, never a renewed lifetime.
        let received_at = cookie::time::OffsetDateTime::now_utc().unix_timestamp();
        let headers: Vec<_> = cookie_headers.cloned().collect();
        if !allowed_cookie_source(url) {
            self.jar.set_cookies(&mut headers.iter(), url);
            return;
        }
        let mut source = url.clone();
        source.set_query(None);
        source.set_fragment(None);
        let Ok(mut records) = self.records.lock() else {
            self.overflow.store(true, Ordering::Relaxed);
            return;
        };
        // Apply and record approved responses in the same order, including
        // concurrent responses. The replay snapshot must agree with the jar.
        self.jar.set_cookies(&mut headers.iter(), url);
        for header in headers {
            let Ok(value) = header.to_str() else {
                self.overflow.store(true, Ordering::Relaxed);
                continue;
            };
            if value.len() > MAX_COOKIE_RECORD {
                self.overflow.store(true, Ordering::Relaxed);
                continue;
            }
            // Use the same parser as reqwest; invalid headers never enter its
            // jar and need not become replay records.
            let Ok(cookie) = cookie::Cookie::parse(value) else {
                continue;
            };
            let Ok(lifetime) = CookieLifetime::at(&cookie, received_at, true) else {
                self.overflow.store(true, Ordering::Relaxed);
                continue;
            };
            let Some(revision) = records.revision.checked_add(1) else {
                self.overflow.store(true, Ordering::Relaxed);
                continue;
            };
            // Conservative replay coalescing, not CookieStore normalization:
            // only the same approved response source and exact parsed scope /
            // security class can replace earlier records. Keep tombstones and
            // all nonmatches in their existing replay order.
            records.records.retain(|record| {
                if record.source != source.as_str() {
                    return true;
                }
                let Ok(prior) = cookie::Cookie::parse(record.set_cookie.as_str()) else {
                    return true;
                };
                !(prior.name() == cookie.name()
                    && prior.domain() == cookie.domain()
                    && prior.path() == cookie.path()
                    && prior.secure() == cookie.secure()
                    && prior.http_only() == cookie.http_only()
                    && prior.same_site() == cookie.same_site()
                    && prior.partitioned() == cookie.partitioned())
            });
            if records.records.len() >= MAX_COOKIE_RECORDS {
                self.overflow.store(true, Ordering::Relaxed);
                continue;
            }
            records.revision = revision;
            records.records.push(CookieRecord {
                source: source.as_str().into(),
                set_cookie: value.into(),
                lifetime: Some(lifetime),
            });
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        self.jar.cookies(url)
    }
}

fn allowed_cookie_source(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url
            .host_str()
            .is_some_and(|host| host == "idmsa.apple.com" || host.ends_with(".icloud.com"))
        && url.username().is_empty()
        && url.password().is_none()
}

fn account_hash(apple_id: &str) -> Result<String> {
    let normalized = apple_id.trim().to_lowercase();
    if normalized.is_empty() || normalized.len() > 320 {
        bail!("invalid Apple account identifier");
    }
    Ok(hex::encode(Sha256::digest(normalized.as_bytes())))
}

/// An account-specific Cirrove-owned keyring key without an address in its
/// Secret Service attributes.
pub fn probe_session_key(apple_id: &str) -> Result<String> {
    Ok(format!("icloud-probe-{}", account_hash(apple_id)?))
}

impl SessionHeaders {
    fn absorb(&mut self, headers: &HeaderMap) {
        for (name, field) in [
            ("scnt", &mut self.scnt),
            ("x-apple-id-session-id", &mut self.session_id),
            ("x-apple-session-token", &mut self.session_token),
            ("x-apple-twosv-trust-token", &mut self.trust_token),
            ("x-apple-id-account-country", &mut self.account_country),
            ("x-apple-auth-attributes", &mut self.auth_attributes),
        ] {
            if let Some(value) = headers.get(name).and_then(|value| value.to_str().ok()) {
                field.clear();
                field.push_str(value);
            }
        }
    }
}

/// An in-memory session. No account password, cookies or tokens are written to disk.
pub struct ICloudReadSession {
    http: Client,
    cookies: Arc<RecordingCookies>,
    account_hash: Option<String>,
    trusted_dsid_hash: Option<String>,
    frame: String,
    headers: SessionHeaders,
    drive_endpoint: Option<Url>,
    docs_endpoint: Option<Url>,
    write_staging_budget: ICloudWriteStagingBudget,
}

impl ICloudReadSession {
    /// A mounted read shares the live cookie jar and HTTP connection pool, but
    /// keeps response headers local to that request. Authentication and saved
    /// session ownership remain with the original session.
    pub(crate) fn read_only_fork(&self) -> Self {
        Self {
            http: self.http.clone(),
            cookies: self.cookies.clone(),
            account_hash: None,
            trusted_dsid_hash: None,
            frame: String::new(),
            headers: SessionHeaders::default(),
            drive_endpoint: self.drive_endpoint.clone(),
            docs_endpoint: self.docs_endpoint.clone(),
            write_staging_budget: self.write_staging_budget.clone(),
        }
    }

    pub fn new() -> Result<Self> {
        let cookies = Arc::new(RecordingCookies::default());
        let http = Client::builder()
            .cookie_provider(cookies.clone())
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(30))
            .build()
            .context("cannot create iCloud HTTP client")?;
        Ok(Self {
            http,
            cookies,
            account_hash: None,
            trusted_dsid_hash: None,
            frame: format!("auth-{}", Uuid::new_v4()),
            headers: SessionHeaders::default(),
            drive_endpoint: None,
            docs_endpoint: None,
            write_staging_budget: ICloudWriteStagingBudget::default(),
        })
    }

    /// Serialize only Cirrove's Apple web session material for storage in the
    /// desktop Secret Service. Never write this value to a normal file or log.
    pub fn session_snapshot(&self) -> Result<SecretString> {
        Ok(self.snapshot_with_cookie_revision()?.0)
    }

    fn snapshot_with_cookie_revision(&self) -> Result<(SecretString, u64)> {
        let (cookies, revision) = self.cookies.records_with_revision()?;
        let drive = self
            .drive_endpoint
            .as_ref()
            .context("iCloud sign-in is not complete")?;
        let docs = self
            .docs_endpoint
            .as_ref()
            .context("iCloud sign-in is not complete")?;
        let snapshot = SessionSnapshot {
            version: 1,
            account_hash: self
                .account_hash
                .clone()
                .context("iCloud account identity is not bound")?,
            trusted_dsid_hash: self.trusted_dsid_hash.clone(),
            headers: SessionHeaders {
                scnt: self.headers.scnt.clone(),
                session_id: self.headers.session_id.clone(),
                session_token: self.headers.session_token.clone(),
                trust_token: self.headers.trust_token.clone(),
                account_country: self.headers.account_country.clone(),
                auth_attributes: self.headers.auth_attributes.clone(),
            },
            drive_endpoint: drive.to_string(),
            docs_endpoint: docs.to_string(),
            cookies,
        };
        let value = serde_json::to_string(&snapshot)?;
        if value.len() > MAX_SESSION_SNAPSHOT {
            bail!("iCloud session exceeds the safe keyring limit");
        }
        Ok((SecretString::from(value), revision))
    }

    /// Reconstitute a keyring-backed session. A subsequent Apple request still
    /// decides whether the session is valid; this does not claim renewal.
    pub fn from_session_snapshot(value: &SecretString, apple_id: &str) -> Result<Self> {
        if value.expose_secret().len() > MAX_SESSION_SNAPSHOT {
            bail!("saved iCloud session exceeds limit");
        }
        let snapshot: SessionSnapshot = serde_json::from_str(value.expose_secret())
            .map_err(|_| anyhow!("invalid saved iCloud session"))?;
        if snapshot.version != 1
            || snapshot.headers.session_token.is_empty()
            || snapshot.account_hash != account_hash(apple_id)?
        {
            bail!("unsupported or incomplete saved iCloud session");
        }
        if snapshot
            .trusted_dsid_hash
            .as_deref()
            .is_some_and(|hash| !session_identity::valid_hash(hash))
        {
            bail!("saved iCloud account anchor is invalid");
        }
        let drive = checked_drive_endpoint(&snapshot.drive_endpoint)?;
        let docs = checked_drive_endpoint(&snapshot.docs_endpoint)?;
        let mut session = Self::new()?;
        session.cookies.restore(snapshot.cookies)?;
        session.account_hash = Some(snapshot.account_hash);
        session.trusted_dsid_hash = snapshot.trusted_dsid_hash;
        session.headers = snapshot.headers;
        session.drive_endpoint = Some(drive);
        session.docs_endpoint = Some(docs);
        #[cfg(feature = "test-support")]
        synthetic_account::attach(&mut session)?;
        Ok(session)
    }

    /// Starts Apple's SRP sign-in. The password is only used for the proof and
    /// is never sent, saved or included in an error.
    pub async fn sign_in(&mut self, apple_id: &str, password: &SecretString) -> Result<SignInStep> {
        let apple_id = apple_id.trim().to_lowercase();
        if apple_id.is_empty() || apple_id.len() > 320 {
            bail!("invalid Apple account identifier");
        }
        // Invalidate the completed session before changing its local identity.
        // A failed new attempt must neither export the old authenticated token
        // under another account nor reuse it through account_login. Keep the
        // configured HTTP client (including endpoint policy) unchanged.
        self.headers = SessionHeaders::default();
        self.drive_endpoint = None;
        self.docs_endpoint = None;
        self.trusted_dsid_hash = None;
        self.account_hash = Some(account_hash(&apple_id)?);
        self.start_auth().await?;
        self.federate(&apple_id).await?;

        let mut secret = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut secret[..]).map_err(|_| anyhow!("cannot create SRP secret"))?;
        let srp = SrpClient::<G2048, Sha256>::new_with_options(false);
        let a_pub = pad_2048(&srp.compute_public_ephemeral(&secret[..]))?;
        let response = self
            .auth_request(self.http.post(format!("{AUTH}/signin/init")).json(&json!({
                "a": STANDARD.encode(a_pub),
                "accountName": apple_id,
                "protocols": ["s2k", "s2k_fo"]
            })))
            .await?;
        check_sign_in_start(response.status())?;
        let challenge: SrpChallenge = read_json(response, "Apple SRP challenge").await?;
        let salt = STANDARD
            .decode(&challenge.salt)
            .context("invalid SRP salt")?;
        let b_pub = STANDARD
            .decode(&challenge.b)
            .context("invalid SRP challenge")?;
        let b_padded = pad_2048(&b_pub)?;
        let derived = Zeroizing::new(derive_password(
            password.expose_secret(),
            &salt,
            &challenge,
        )?);
        let verifier = srp
            .process_reply(
                &secret[..],
                apple_id.as_bytes(),
                &derived[..],
                &salt,
                &b_pub,
            )
            .map_err(|_| anyhow!("invalid SRP challenge"))?;
        let (m1, m2) = apple_proofs(
            apple_id.as_bytes(),
            &salt,
            &a_pub,
            &b_padded,
            verifier.key(),
        )?;

        let response = self
            .auth_request(
                self.http
                    .post(format!("{AUTH}/signin/complete"))
                    .query(&[("isRememberMeEnabled", "true")])
                    .json(&json!({
                        "accountName": apple_id,
                        "m1": STANDARD.encode(m1),
                        "m2": STANDARD.encode(m2),
                        "c": challenge.c,
                        "rememberMe": true,
                        "trustTokens": []
                    })),
            )
            .await?;
        let step = sign_in_completion(response.status())?;
        if step == SignInStep::Ready {
            self.account_login().await?;
        }
        Ok(step)
    }

    pub async fn request_trusted_device_code(&mut self) -> Result<()> {
        let mut response = self
            .auth_request(
                self.http
                    .put(format!("{AUTH}/verify/trusteddevice/securitycode")),
            )
            .await?;
        if trusted_device_push_get_fallback(response.status()) {
            response = self
                .auth_request(self.http.get(format!("{AUTH}/verify/trusteddevice")))
                .await?;
        }
        if !response.status().is_success() {
            bail!("Apple did not send a trusted-device code");
        }
        Ok(())
    }

    pub async fn verify_trusted_device_code(&mut self, code: &SecretString) -> Result<()> {
        let value = code.expose_secret().trim();
        if value.len() != 6 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            bail!("enter the six-digit code shown on your trusted device");
        }
        let response = self
            .auth_request(
                self.http
                    .post(format!("{AUTH}/verify/trusteddevice/securitycode"))
                    .json(&json!({"securityCode": {"code": value}})),
            )
            .await?;
        let accepted = response.status().is_success()
            || (response.status() == StatusCode::CONFLICT
                && !self.headers.session_token.is_empty());
        if !accepted {
            bail!("Apple did not accept the trusted-device code");
        }
        let response = self
            .auth_request(self.http.get(format!("{AUTH}/2sv/trust")))
            .await?;
        if !response.status().is_success() {
            bail!("Apple did not trust this sign-in session");
        }
        self.account_login().await
    }

    pub async fn list_folder(&mut self, folder_id: &str) -> Result<Vec<DriveEntry>> {
        Ok(self.folder_metadata(folder_id).await?.items)
    }

    /// Exact folder envelope plus its complete child inventory. Callers can
    /// validate the known folder itself without enumerating its ancestors.
    pub(crate) async fn folder_metadata(&mut self, folder_id: &str) -> Result<DriveEntry> {
        self.list_folder_projection(folder_id, false).await
    }

    /// Read-only experiment; an incomplete partial response is still refused.
    #[cfg(feature = "write-probe")]
    pub async fn probe_list_folder_partial(
        &mut self,
        folder_id: &str,
    ) -> Result<Option<Vec<DriveEntry>>> {
        match self.list_folder_projection(folder_id, true).await {
            Ok(folder) => Ok(Some(folder.items)),
            Err(error) if error.downcast_ref::<IncompleteFolder>().is_some() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Active namespace observation must not resurrect a recoverable folder.
    pub(crate) async fn active_folder_metadata(&mut self, folder_id: &str) -> Result<DriveEntry> {
        let envelope = self.folder_metadata_envelope(folder_id, false).await?;
        if envelope.restore_path.is_some() {
            return Err(InactiveFolder.into());
        }
        Ok(envelope.entry)
    }

    async fn list_folder_projection(
        &mut self,
        folder_id: &str,
        partial: bool,
    ) -> Result<DriveEntry> {
        Ok(self
            .folder_metadata_envelope(folder_id, partial)
            .await?
            .entry)
    }

    async fn folder_metadata_envelope(
        &mut self,
        folder_id: &str,
        partial: bool,
    ) -> Result<FolderEnvelope> {
        let _timing = probe_timing::Timing::start(if partial {
            "partial folder metadata"
        } else if folder_id == ROOT_ID {
            "root folder metadata"
        } else {
            "folder metadata"
        });
        let endpoint = self
            .drive_endpoint
            .as_ref()
            .context("iCloud sign-in is not complete")?;
        if folder_id.is_empty() || folder_id.len() > 512 || folder_id.contains('/') {
            bail!("invalid iCloud folder ID");
        }
        let url = endpoint
            .join("retrieveItemDetailsInFolders")
            .context("invalid iCloud Drive endpoint")?;
        let response = self
            .http
            .post(url)
            .timeout(LISTING_TIMEOUT)
            .header("origin", ICLOUD_ORIGIN)
            .header("referer", format!("{ICLOUD_ORIGIN}/"))
            .json(&json!([{
                "drivewsid": folder_id,
                "partialData": partial,
                "includeHierarchy": false
            }]))
            .send()
            .await
            .map_err(|error| {
                let reason = if error.is_timeout() {
                    "timed out"
                } else if error.is_connect() {
                    "could not connect"
                } else if error.is_request() {
                    "could not send request"
                } else {
                    "network error"
                };
                anyhow!("iCloud Drive listing request failed ({reason})")
            })?;
        self.headers.absorb(response.headers());
        if !response.status().is_success() {
            if response.status() == StatusCode::NOT_FOUND && folder_id != ROOT_ID {
                return Err(MissingItem.into());
            }
            // Apple folder-metadata validation can refuse a saved session with
            // 421. Keep this reauthentication boundary local to the existing
            // authenticated listing endpoint. Generic and signed-content 421
            // remain uncertain; other statuses keep their existing classification.
            if response.status() == StatusCode::MISDIRECTED_REQUEST {
                return Err(SessionRejected.into());
            }
            return Err(drive_request_failure_with_headers(
                response.status(),
                response.headers(),
                "iCloud Drive listing",
            ));
        }
        #[cfg(feature = "write-probe")]
        let mut folders: Vec<FolderEnvelope> = if partial {
            let value: serde_json::Value =
                read_json(response, "iCloud partial folder listing").await?;
            let first = &value[0];
            eprintln!(
                "Partial listing shape: {}",
                serde_json::json!({
                    "array":value.is_array(), "one_folder":value.as_array().is_some_and(|a|a.len()==1),
                    "matching_id":first["drivewsid"].as_str()==Some(folder_id),
                    "type_present":first["type"].is_string(),
                    "items_present":first["items"].is_array(),
                    "count_present":first["numberOfItems"].is_u64(),
                    "count_matches":first["items"].as_array().zip(first["numberOfItems"].as_u64()).is_some_and(|(a,n)|a.len() as u64==n),
                    "status_ok":first["status"].as_str()==Some("OK"),
                "child_ids_present":first["items"].as_array().is_some_and(|a|a.iter().all(|n|n["drivewsid"].is_string())),
                "child_types_present":first["items"].as_array().is_some_and(|a|a.iter().all(|n|n["type"].is_string())),
                "child_items_null":first["items"].as_array().is_some_and(|a|a.iter().any(|n|n.get("items").is_some_and(serde_json::Value::is_null))),
                "children_decode":first["items"].as_array().is_some_and(|a|a.iter().all(|n|serde_json::from_value::<DriveEntry>(n.clone()).is_ok()))
                })
            );
            serde_json::from_value(value).map_err(|_| anyhow!("partial folder schema mismatch"))?
        } else {
            read_json(response, "iCloud folder listing").await?
        };
        #[cfg(not(feature = "write-probe"))]
        let mut folders: Vec<FolderEnvelope> = read_json(response, "iCloud folder listing").await?;
        if folders.len() != 1 || folders[0].entry.drivewsid != folder_id {
            bail!("iCloud Drive returned an unexpected folder identity");
        }
        let folder = folders.remove(0);
        if folder.entry.number_of_items != Some(folder.entry.items.len()) {
            return Err(IncompleteFolder.into());
        }
        for item in &folder.entry.items {
            if item.drivewsid.is_empty() || item.name.is_empty() {
                bail!("iCloud Drive returned an item without identity or name");
            }
        }
        Ok(folder)
    }

    pub async fn list_root(&mut self) -> Result<Vec<DriveEntry>> {
        self.list_folder(ROOT_ID).await
    }

    /// Fetch a small ordinary file by provider ID. This is an experimental
    /// validation read, not yet the mounted version-bound `ReadProvider` path.
    pub async fn read_small_file(&mut self, drive_id: &str) -> Result<Vec<u8>> {
        self.read_small_file_with_parent(drive_id, None).await
    }

    /// Validate a file through its known parent listing. This also covers
    /// accounts where Apple's individual-item lookup rejects a valid Drive ID.
    pub async fn read_small_file_in_folder(
        &mut self,
        folder_id: &str,
        drive_id: &str,
    ) -> Result<Vec<u8>> {
        self.read_small_file_with_parent(drive_id, Some(folder_id))
            .await
    }

    async fn read_small_file_with_parent(
        &mut self,
        drive_id: &str,
        folder_id: Option<&str>,
    ) -> Result<Vec<u8>> {
        let before = self.item_for_read(drive_id, folder_id).await?;
        if before.is_folder() || before.size > MAX_FILE as u64 || before.etag.is_empty() {
            bail!("file is not eligible for the bounded read-only probe");
        }
        let signed_url = self.ordinary_download_url(drive_id).await?;
        let mut response = self
            .http
            .get(signed_url)
            .send()
            .await
            .map_err(|_| anyhow!("iCloud content request failed"))?;
        if response.status() != StatusCode::OK {
            return Err(content_request_failure_with_headers(
                response.status(),
                response.headers(),
                "iCloud content request",
            ));
        }
        let mut bytes = Vec::with_capacity(before.size as usize);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("iCloud content response was interrupted"))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_FILE {
                bail!("iCloud file exceeds the bounded probe limit");
            }
            bytes.extend_from_slice(&chunk);
        }
        let after = self.item_for_read(drive_id, folder_id).await?;
        if before.etag != after.etag
            || before.size != after.size
            || bytes.len() as u64 != before.size
        {
            bail!("iCloud file changed during the read or returned an unexpected size");
        }
        Ok(bytes)
    }

    /// Read one exact, bounded byte range while checking the enclosing file's
    /// identity, ETag and size in its known parent folder on both sides.
    pub async fn read_range_in_folder(
        &mut self,
        folder_id: &str,
        drive_id: &str,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>> {
        self.read_range_in_folder_for_revision(folder_id, drive_id, offset, length, None)
            .await
    }

    /// The mounted cache may only receive bytes for the exact node revision it
    /// requested. The caller supplies the metadata it already published.
    pub(crate) async fn read_range_in_folder_for_revision(
        &mut self,
        folder_id: &str,
        drive_id: &str,
        offset: u64,
        length: u32,
        expected_revision: Option<(&str, u64)>,
    ) -> Result<Vec<u8>> {
        if length == 0 || length > MAX_RANGE {
            bail!("iCloud range length is outside the probe limit");
        }
        let before = self
            .item_for_read(drive_id, Some(folder_id))
            .await
            .context("iCloud read: initial parent lookup")?;
        check_expected_revision(&before, expected_revision)
            .context("iCloud read: initial revision check")?;
        if before.is_folder() || before.etag.is_empty() {
            bail!("file is not eligible for the bounded read-only probe");
        }
        if before.size == 0 {
            let _ = self
                .ordinary_download_url(drive_id)
                .await
                .context("iCloud read: download lookup")?;
            let after = self
                .item_for_read(drive_id, Some(folder_id))
                .await
                .context("iCloud read: final parent lookup")?;
            check_expected_revision(&after, expected_revision)
                .context("iCloud read: final revision check")?;
            if before.etag != after.etag || before.size != after.size {
                if expected_revision.is_some() {
                    return Err(StaleRead.into());
                }
                bail!("iCloud file changed during the range read");
            }
            return Ok(Vec::new());
        }
        let expected = before.size.saturating_sub(offset).min(u64::from(length));
        if expected == 0 {
            return Ok(Vec::new());
        }
        let end = offset
            .checked_add(expected - 1)
            .context("iCloud range overflow")?;
        let signed_url = self
            .ordinary_download_url(drive_id)
            .await
            .context("iCloud read: download lookup")?;
        let response = self
            .http
            .get(signed_url)
            .timeout(VERIFICATION_TRANSFER_TIMEOUT)
            .header(RANGE, format!("bytes={offset}-{end}"))
            .send()
            .await
            .map_err(|_| anyhow!("iCloud range request failed"))?;
        let bytes = read_exact_range_response(response, offset, end, before.size)
            .await
            .context("iCloud read: content response")?;
        let after = self
            .item_for_read(drive_id, Some(folder_id))
            .await
            .context("iCloud read: final parent lookup")?;
        check_expected_revision(&after, expected_revision)
            .context("iCloud read: final revision check")?;
        if before.etag != after.etag || before.size != after.size {
            if expected_revision.is_some() {
                return Err(StaleRead.into());
            }
            bail!("iCloud file changed during the range read");
        }
        Ok(bytes)
    }

    /// Hash a bounded file without retaining its contents. The complete
    /// response and both metadata observations must agree on one revision.
    /// Unlike range-by-range verification, this needs only one download
    /// lookup, while the expected full digest still detects mixed contents.
    pub async fn hash_file_in_folder_for_revision(
        &mut self,
        folder_id: &str,
        drive_id: &str,
        etag: &str,
        size: u64,
    ) -> Result<String> {
        if etag.is_empty() || size > MAX_WRITE_FILE_SIZE {
            bail!("iCloud file is outside the bounded verification limit");
        }
        let before = self.item_for_read(drive_id, Some(folder_id)).await?;
        check_file_etag(&before, drive_id, etag)?;
        if before.is_folder() || before.etag != etag || before.size != size {
            bail!("iCloud file changed before bounded verification");
        }
        // A logical size of zero does not prove that this is an ordinary blob.
        // Package/ambiguous representations must also be refused before an
        // empty source can qualify for replacement.
        let signed_url = self.ordinary_download_url(drive_id).await?;
        let mut hash = Sha256::new();
        if size > 0 {
            let headers = probe_timing::Timing::start("verification download headers");
            let mut response = self
                .http
                .get(signed_url)
                .timeout(VERIFICATION_TRANSFER_TIMEOUT)
                .send()
                .await
                .map_err(|_| anyhow!("iCloud verification download failed"))?;
            if response.status() != StatusCode::OK {
                return Err(content_request_failure_with_headers(
                    response.status(),
                    response.headers(),
                    "iCloud verification download",
                ));
            }
            headers.finish();
            let _body = probe_timing::Timing::start("verification download body");
            let mut received = 0u64;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow!("iCloud verification download interrupted"))?
            {
                received = received.saturating_add(chunk.len() as u64);
                if received > size {
                    bail!("iCloud verification download exceeded the expected size");
                }
                hash.update(&chunk);
            }
            if received != size {
                bail!("iCloud verification download was incomplete");
            }
        }
        let after = self.item_for_read(drive_id, Some(folder_id)).await?;
        check_file_etag(&after, drive_id, etag)?;
        if after.is_folder() || after.etag != etag || after.size != size {
            bail!("iCloud file changed during bounded verification");
        }
        Ok(hex::encode(hash.finalize()))
    }

    async fn ordinary_download_url(&mut self, drive_id: &str) -> Result<Url> {
        self.download_representation(drive_id)
            .await?
            .for_ordinary_file()
    }

    async fn download_representation(&mut self, drive_id: &str) -> Result<ContentRepresentation> {
        let _timing = probe_timing::Timing::start("download lookup");
        let (zone, doc_id) = split_file_id(drive_id)?;
        let endpoint = self
            .docs_endpoint
            .as_ref()
            .context("iCloud sign-in is not complete")?;
        let url = endpoint
            .join(&format!("ws/{zone}/download/by_id"))
            .context("invalid iCloud document endpoint")?;
        let response = self
            .http
            .get(url)
            .query(&[("document_id", doc_id)])
            .header("origin", ICLOUD_ORIGIN)
            .header("referer", format!("{ICLOUD_ORIGIN}/"))
            .send()
            .await
            .map_err(|_| anyhow!("iCloud download lookup failed"))?;
        if !response.status().is_success() {
            return Err(drive_request_failure_with_headers(
                response.status(),
                response.headers(),
                "iCloud download lookup",
            ));
        }
        let location: DownloadLocation = read_json(response, "iCloud download lookup").await?;
        location.resolve()
    }

    async fn item_for_read(
        &mut self,
        drive_id: &str,
        folder_id: Option<&str>,
    ) -> Result<DriveEntry> {
        if let Some(folder_id) = folder_id {
            let matches: Vec<_> = self
                .list_folder(folder_id)
                .await?
                .into_iter()
                .filter(|item| item.drivewsid == drive_id)
                .collect();
            match matches.as_slice() {
                [item] => Ok(item.clone()),
                _ => bail!("iCloud folder did not contain exactly one matching file"),
            }
        } else {
            self.item_by_id(drive_id).await
        }
    }

    async fn item_by_id(&mut self, drive_id: &str) -> Result<DriveEntry> {
        serde_json::from_value(self.item_details(drive_id).await?)
            .map_err(|_| anyhow!("invalid iCloud item metadata"))
    }

    /// Exact-ID response, retaining recovery fields for guarded callers.
    /// This endpoint wraps both the request and response in an `items` object.
    async fn item_details(&mut self, drive_id: &str) -> Result<serde_json::Value> {
        let _timing = probe_timing::Timing::start("exact item metadata");
        let _ = split_file_id(drive_id)?;
        let endpoint = self
            .drive_endpoint
            .as_ref()
            .context("iCloud sign-in is not complete")?;
        let url = endpoint
            .join("retrieveItemDetails")
            .context("invalid iCloud Drive endpoint")?;
        let response = self
            .http
            .post(url)
            .header("origin", ICLOUD_ORIGIN)
            .header("referer", format!("{ICLOUD_ORIGIN}/"))
            .json(&json!({"items": [{
                "drivewsid": drive_id,
                "partialData": false,
                "includeHierarchy": false
            }]}))
            .send()
            .await
            .map_err(|_| anyhow!("iCloud item lookup failed"))?;
        if !response.status().is_success() {
            if response.status() == StatusCode::NOT_FOUND {
                return Err(MissingItem.into());
            }
            return Err(drive_request_failure_with_headers(
                response.status(),
                response.headers(),
                "iCloud item lookup",
            ));
        }
        #[derive(Deserialize)]
        struct Items {
            items: Vec<serde_json::Value>,
        }
        let reply: Items = read_json(response, "iCloud item lookup").await?;
        match reply.items.as_slice() {
            [item]
                if item.get("drivewsid").and_then(serde_json::Value::as_str) == Some(drive_id) =>
            {
                Ok(item.clone())
            }
            _ => bail!("iCloud returned an unexpected item identity"),
        }
    }

    async fn start_auth(&mut self) -> Result<()> {
        let response = self
            .http
            .get(format!("{AUTH}/authorize/signin"))
            .query(&[
                ("frame_id", self.frame.as_str()),
                ("language", "en_US"),
                ("skVersion", "7"),
                ("iframeId", self.frame.as_str()),
                ("client_id", WEB_WIDGET_ID),
                ("redirect_uri", ICLOUD_ORIGIN),
                ("response_type", "code"),
                ("response_mode", "web_message"),
                ("state", self.frame.as_str()),
                ("authVersion", "latest"),
            ])
            .send()
            .await
            .map_err(|_| anyhow!("cannot start Apple sign-in"))?;
        self.headers.absorb(response.headers());
        if response.status() != StatusCode::OK {
            bail!("Apple sign-in could not start");
        }
        Ok(())
    }

    async fn federate(&mut self, apple_id: &str) -> Result<()> {
        let response = self
            .auth_request(
                self.http
                    .post(format!("{AUTH}/federate"))
                    .query(&[("isRememberMeEnabled", "true")])
                    .json(&json!({"accountName": apple_id, "rememberMe": true})),
            )
            .await?;
        if response.status() != StatusCode::OK {
            bail!("Apple account discovery failed");
        }
        Ok(())
    }

    async fn account_login(&mut self) -> Result<()> {
        if self.headers.session_token.is_empty() {
            bail!("Apple did not issue an account session");
        }
        let response = self
            .http
            .post(format!("{SETUP}/accountLogin"))
            .header("origin", ICLOUD_ORIGIN)
            .header("referer", format!("{ICLOUD_ORIGIN}/"))
            .json(&json!({
                "accountCountryCode": self.headers.account_country,
                "dsWebAuthToken": self.headers.session_token,
                "extended_login": true,
                "trustToken": self.headers.trust_token
            }))
            .send()
            .await
            .map_err(|_| anyhow!("iCloud account session failed"))?;
        self.headers.absorb(response.headers());
        if !response.status().is_success() {
            bail!(
                "iCloud account session was rejected ({})",
                response.status().as_u16()
            );
        }
        let account: AccountInfo = read_json(response, "iCloud account login").await?;
        self.accept_account_login(account)
    }

    fn accept_account_login(&mut self, account: AccountInfo) -> Result<()> {
        let drive = account
            .webservices
            .get("drivews")
            .and_then(Option::as_ref)
            .and_then(|service| service.url.as_deref())
            .context("this Apple account did not expose iCloud Drive")?;
        let docs = account
            .webservices
            .get("docws")
            .and_then(Option::as_ref)
            .and_then(|service| service.url.as_deref())
            .context("this Apple account did not expose iCloud documents")?;
        let drive = checked_drive_endpoint(drive)?;
        let docs = checked_drive_endpoint(docs)?;
        let anchor = account
            .ds_info
            .as_ref()
            .and_then(|info| session_identity::dsid_hash(&info["dsid"]));
        self.drive_endpoint = Some(drive);
        self.docs_endpoint = Some(docs);
        // Only a successful accountLogin captures this anchor. Missing or
        // malformed optional identity metadata clears any previous anchor;
        // neither validate nor a restored legacy snapshot may create one.
        self.trusted_dsid_hash = anchor;
        Ok(())
    }

    async fn auth_request(&mut self, builder: reqwest::RequestBuilder) -> Result<Response> {
        let builder = builder
            .header("accept", "application/json")
            .header("origin", "https://idmsa.apple.com")
            .header("referer", "https://idmsa.apple.com/")
            .header("x-apple-widget-key", WEB_WIDGET_ID)
            .header("x-apple-oauth-client-id", WEB_WIDGET_ID)
            .header("x-apple-oauth-client-type", "firstPartyAuth")
            .header("x-apple-oauth-redirect-uri", ICLOUD_ORIGIN)
            .header("x-apple-oauth-require-grant-code", "true")
            .header("x-apple-oauth-response-mode", "web_message")
            .header("x-apple-oauth-response-type", "code")
            .header("x-apple-oauth-state", self.frame.as_str())
            .header("x-apple-frame-id", self.frame.as_str())
            .header("x-requested-with", "XMLHttpRequest")
            .header("x-apple-mandate-security-upgrade", "0")
            .header("x-apple-i-require-ue", "true")
            .header(
                "x-apple-i-fd-client-info",
                format!("{{\"U\":\"{USER_AGENT}\",\"L\":\"en-US\",\"Z\":\"GMT-05:00\",\"V\":\"1.1\",\"F\":\"\"}}"),
            );
        let builder = if self.headers.scnt.is_empty() {
            builder
        } else {
            builder.header("scnt", self.headers.scnt.as_str())
        };
        let builder = if self.headers.session_id.is_empty() {
            builder
        } else {
            builder.header("x-apple-id-session-id", self.headers.session_id.as_str())
        };
        let builder = if self.headers.auth_attributes.is_empty() {
            builder
        } else {
            builder.header(
                "x-apple-auth-attributes",
                self.headers.auth_attributes.as_str(),
            )
        };
        let response = builder
            .send()
            .await
            .map_err(|_| anyhow!("Apple sign-in network request failed"))?;
        self.headers.absorb(response.headers());
        Ok(response)
    }
}

fn trusted_device_push_get_fallback(status: StatusCode) -> bool {
    status == StatusCode::METHOD_NOT_ALLOWED
}

fn checked_drive_endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow!("invalid iCloud Drive endpoint"))?;
    let host = url
        .host_str()
        .context("iCloud Drive endpoint has no host")?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !(host == "icloud.com" || host.ends_with(".icloud.com"))
        || url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("iCloud Drive endpoint is outside Apple's expected domain");
    }
    Ok(url)
}

fn checked_content_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow!("invalid iCloud content location"))?;
    let host = url
        .host_str()
        .context("iCloud content location has no host")?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !(host == "icloud-content.com" || host.ends_with(".icloud-content.com"))
        || url.username() != ""
        || url.password().is_some()
        || url.fragment().is_some()
    {
        bail!("iCloud content location is outside Apple's expected domain");
    }
    Ok(url)
}

fn split_file_id(id: &str) -> Result<(&str, &str)> {
    let mut parts = id.split("::");
    let (Some("FILE"), Some(zone), Some(doc_id), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("invalid iCloud file identity");
    };
    if zone.is_empty()
        || zone.len() > 160
        || !zone
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
        || doc_id.is_empty()
        || doc_id.len() > 256
    {
        bail!("invalid iCloud file identity");
    }
    Ok((zone, doc_id))
}

fn content_range_matches(value: &str, start: u64, end: u64, size: u64) -> bool {
    let Some(range) = value.strip_prefix("bytes ") else {
        return false;
    };
    let Some((bounds, total)) = range.split_once('/') else {
        return false;
    };
    let Some((first, last)) = bounds.split_once('-') else {
        return false;
    };
    matches!(
        (first.parse::<u64>(), last.parse::<u64>(), total.parse::<u64>()),
        (Ok(actual_start), Ok(actual_end), Ok(actual_size))
            if actual_start == start && actual_end == end && actual_size == size
    )
}

fn diagnose_range_response(reason: &'static str) {
    if std::env::var_os("CIRROVE_ICLOUD_PROBE_DIAGNOSTICS").is_some() {
        eprintln!("iCloud content response rejected: {reason}");
    }
}

fn checked_range_response_length(
    response: &Response,
    offset: u64,
    end: u64,
    size: u64,
) -> Result<usize> {
    if response.status() == StatusCode::TOO_MANY_REQUESTS
        || response.status() == StatusCode::INSUFFICIENT_STORAGE
    {
        return Err(content_request_failure_with_headers(
            response.status(),
            response.headers(),
            "iCloud range response",
        ));
    }
    if response
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .is_some_and(|v| v != "identity")
    {
        bail!("iCloud range response has an unsupported content encoding");
    }
    if response.status() == StatusCode::OK && offset == 0 && end.checked_add(1) == Some(size) {
        if let Some(content_range) = response.headers().get(CONTENT_RANGE)
            && !content_range
                .to_str()
                .is_ok_and(|value| content_range_matches(value, offset, end, size))
        {
            diagnose_range_response("complete response has mismatched Content-Range");
            bail!("iCloud complete response identified different bytes");
        }
    } else if response.status() == StatusCode::PARTIAL_CONTENT {
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| {
                diagnose_range_response("partial response lacks Content-Range");
                anyhow!("iCloud range response omitted Content-Range")
            })?;
        if !content_range_matches(content_range, offset, end, size) {
            diagnose_range_response("partial response has mismatched Content-Range");
            bail!("iCloud range response identified different bytes");
        }
    } else {
        diagnose_range_response("unexpected HTTP status or full response for partial range");
        bail!("iCloud range response did not identify the requested bytes");
    }
    let expected = end
        .checked_sub(offset)
        .and_then(|length| length.checked_add(1))
        .and_then(|length| usize::try_from(length).ok())
        .context("iCloud range exceeds memory bound")?;
    if response
        .content_length()
        .is_some_and(|length| length != expected as u64)
    {
        bail!("iCloud range response length disagrees with its range");
    }
    Ok(expected)
}

async fn read_exact_range_response(
    mut response: Response,
    offset: u64,
    end: u64,
    size: u64,
) -> Result<Vec<u8>> {
    let expected = checked_range_response_length(&response, offset, end, size)?;
    let mut bytes = Vec::with_capacity(expected);
    while let Some(chunk) = response.chunk().await.map_err(|_| {
        diagnose_range_response("response stream interrupted");
        anyhow!("iCloud range response was interrupted")
    })? {
        if bytes.len().saturating_add(chunk.len()) > expected {
            diagnose_range_response("response exceeds requested length");
            bail!("iCloud range response exceeded the requested length");
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != expected {
        diagnose_range_response("response shorter than requested");
        bail!("iCloud range response was shorter than requested");
    }
    Ok(bytes)
}

async fn read_json<T: serde::de::DeserializeOwned>(
    mut response: Response,
    stage: &'static str,
) -> Result<T> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow!("iCloud response was interrupted"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_JSON {
            bail!("iCloud response exceeds the safe metadata limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        let kind = match error.classify() {
            serde_json::error::Category::Data => "unexpected JSON shape",
            serde_json::error::Category::Eof => "incomplete JSON",
            serde_json::error::Category::Syntax if bytes.starts_with(b"<") => {
                "HTML instead of JSON"
            }
            serde_json::error::Category::Syntax => "invalid JSON",
            serde_json::error::Category::Io => "interrupted JSON",
        };
        anyhow!("invalid {stage} response ({kind})")
    })
}

fn derive_password(password: &str, salt: &[u8], challenge: &SrpChallenge) -> Result<[u8; 32]> {
    if challenge.iteration == 0 || challenge.iteration > 1_000_000 || salt.is_empty() {
        bail!("invalid Apple SRP parameters");
    }
    let digest = Sha256::digest(password.as_bytes());
    let input = match challenge.protocol.as_str() {
        "s2k" => digest.to_vec(),
        "s2k_fo" => hex::encode(digest).into_bytes(),
        _ => bail!("unsupported Apple SRP protocol"),
    };
    let mut output = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(&input, salt, challenge.iteration, &mut output);
    Ok(output)
}

fn pad_2048(value: &[u8]) -> Result<[u8; 256]> {
    if value.is_empty() || value.len() > 256 {
        bail!("invalid SRP group value");
    }
    let mut padded = [0u8; 256];
    padded[256 - value.len()..].copy_from_slice(value);
    Ok(padded)
}

fn apple_proofs(
    username: &[u8],
    salt: &[u8],
    a: &[u8; 256],
    b: &[u8; 256],
    premaster: &[u8],
) -> Result<([u8; 32], [u8; 32])> {
    // RFC 5054's 2048-bit N. Apple's variant hashes a fixed-width shared secret.
    const N: &str = concat!(
        "ac6bdb41324a9a9bf166de5e1389582faf72b6651987ee07fc3192943db56050",
        "a37329cbb4a099ed8193e0757767a13dd52312ab4b03310dcd7f48a9da04fd50",
        "e8083969edb767b0cf6095179a163ab3661a05fbd5faaaE82918a9962f0b93b8",
        "55f97993ec975eeaa80d740adbf4ff747359d041d5c33ea71d281e446b14773b",
        "ca97b43a23fb801676bd207a436c6481f1d2b9078717461a5b9d32e688f87748",
        "544523b524b0d57d5ea77a2775d2ecfa032cfbdbf52fb3786160279004e57ae6",
        "af874e7303ce53299ccc041c7bc308d82a5698f3a8d0c38271ae35f8e9dbfbb",
        "694b5c803d89f7ae435de236d525f54759b65e372fcd68ef20fa7111f9e4aff73"
    );
    let n = hex::decode(N).context("invalid built-in SRP group")?;
    if n.len() != 256 {
        bail!("invalid built-in SRP group width");
    }
    let mut g = [0u8; 256];
    g[255] = 2;
    let hg = Sha256::digest(g);
    let hn = Sha256::digest(n);
    let mut xor = [0u8; 32];
    for index in 0..32 {
        xor[index] = hg[index] ^ hn[index];
    }
    let key = Sha256::digest(pad_2048(premaster)?);
    let username_hash = Sha256::digest(username);
    let m1 = Sha256::new()
        .chain_update(xor)
        .chain_update(username_hash)
        .chain_update(salt)
        .chain_update(a)
        .chain_update(b)
        .chain_update(key)
        .finalize();
    let m2 = Sha256::new()
        .chain_update(a)
        .chain_update(m1)
        .chain_update(key)
        .finalize();
    Ok((m1.into(), m2.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    #[test]
    fn sign_in_errors_keep_the_phase_and_status() -> Result<()> {
        check_sign_in_start(StatusCode::OK)?;
        let Err(start_error) = check_sign_in_start(StatusCode::TOO_MANY_REQUESTS) else {
            bail!("an unsuccessful start response was accepted");
        };
        let start = start_error.downcast::<SignInResponseError>()?;
        assert!(start.during_start());
        assert_eq!(start.status_code(), 429);
        assert_eq!(sign_in_completion(StatusCode::OK)?, SignInStep::Ready);
        assert_eq!(
            sign_in_completion(StatusCode::CONFLICT)?,
            SignInStep::NeedsTrustedDeviceCode
        );
        for status in [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let Err(error) = sign_in_completion(status) else {
                bail!("an unsuccessful response was accepted");
            };
            let response = error.downcast::<SignInResponseError>()?;
            assert!(!response.during_start());
            assert_eq!(response.status_code(), status.as_u16());
        }
        Ok(())
    }

    async fn synthetic_range_response(
        status: &'static str,
        content_range: Option<&'static str>,
        body: &'static [u8],
    ) -> Result<Response> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("fixture accepts a request");
            let range = content_range
                .map(|range| format!("Content-Range: {range}\r\n"))
                .unwrap_or_default();
            let headers = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{range}Connection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(headers.as_bytes())
                .await
                .expect("fixture writes headers");
            stream.write_all(body).await.expect("fixture writes body");
        });
        Ok(Client::new()
            .get(format!("http://{address}/"))
            .send()
            .await?)
    }

    async fn item_lookup_fixture(reply: serde_json::Value) -> Result<ICloudReadSession> {
        use tokio::io::AsyncReadExt;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut bytes = Vec::new();
            let end = loop {
                let mut part = [0u8; 1024];
                let count = stream.read(&mut part).await.expect("request");
                assert!(count > 0 && bytes.len() < 8192);
                bytes.extend_from_slice(&part[..count]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&bytes[..end])
                .expect("headers")
                .to_lowercase();
            assert!(headers.starts_with("post /retrieveitemdetails "));
            let length: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .expect("body length")
                .parse()
                .expect("length");
            while bytes.len() - end < length {
                let mut part = [0u8; 1024];
                let count = stream.read(&mut part).await.expect("body");
                assert!(count > 0);
                bytes.extend_from_slice(&part[..count]);
            }
            let body: serde_json::Value =
                serde_json::from_slice(&bytes[end..end + length]).expect("json");
            let valid = body
                == json!({"items":[{"drivewsid":"FILE::com.apple.CloudDocs::fixture",
                "partialData":false,"includeHierarchy":false}]});
            let status = if valid { "200 OK" } else { "400 Bad Request" };
            let data = serde_json::to_vec(&reply).expect("reply");
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len()
            );
            stream.write_all(header.as_bytes()).await.expect("header");
            stream.write_all(&data).await.expect("data");
        });
        let mut session = ICloudReadSession::new()?;
        session.drive_endpoint = Some(format!("http://{address}/").parse()?);
        Ok(session)
    }

    #[tokio::test]
    async fn item_lookup_uses_object_envelope_and_exact_response_identity() -> Result<()> {
        let id = "FILE::com.apple.CloudDocs::fixture";
        let entry =
            json!({"drivewsid":id,"type":"FILE","name":"fixture","size":0,"etag":"revision"});
        let mut session = item_lookup_fixture(json!({"items":[entry.clone()]})).await?;
        assert_eq!(session.item_by_id(id).await?.drivewsid, id);
        for reply in [
            json!({"items":[]}),
            json!({"items":[entry.clone(),entry.clone()]}),
            json!({"items":[{"drivewsid":"FILE::com.apple.CloudDocs::other","type":"FILE"}]}),
            json!([entry]),
        ] {
            let mut session = item_lookup_fixture(reply).await?;
            assert!(session.item_by_id(id).await.is_err());
        }
        Ok(())
    }

    #[test]
    fn trusted_device_push_retries_get_only_when_put_is_unsupported() {
        assert!(trusted_device_push_get_fallback(
            StatusCode::METHOD_NOT_ALLOWED
        ));
        assert!(!trusted_device_push_get_fallback(StatusCode::OK));
        assert!(!trusted_device_push_get_fallback(StatusCode::UNAUTHORIZED));
        assert!(!trusted_device_push_get_fallback(
            StatusCode::TOO_MANY_REQUESTS
        ));
    }

    #[test]
    fn rejects_untrusted_drive_endpoint() {
        assert!(checked_drive_endpoint("http://drivews.icloud.com/").is_err());
        assert!(checked_drive_endpoint("https://drivews.icloud.com.evil.test/").is_err());
        assert!(checked_drive_endpoint("https://example.com/").is_err());
        assert!(checked_drive_endpoint("https://drivews.icloud.com/").is_ok());
        assert!(checked_content_url("https://cvws.icloud-content.com/B/file?token=secret").is_ok());
        assert!(checked_content_url("https://cvws.icloud-content.com.evil.test/B/file").is_err());
    }

    #[test]
    fn password_derivation_rejects_unbounded_work_and_unknown_protocol() {
        let mut challenge = SrpChallenge {
            iteration: 1_000_001,
            salt: String::new(),
            protocol: "s2k".into(),
            b: String::new(),
            c: String::new(),
        };
        assert!(derive_password("secret", b"salt", &challenge).is_err());
        challenge.iteration = 1;
        challenge.protocol = "unknown".into();
        assert!(derive_password("secret", b"salt", &challenge).is_err());
    }

    #[test]
    fn folder_entry_retains_opaque_identity() -> Result<()> {
        let entry: DriveEntry = serde_json::from_value(json!({
            "drivewsid": "FOLDER::zone::opaque",
            "name": "Example",
            "type": "FOLDER",
            "items": []
        }))?;
        assert_eq!(entry.drivewsid, "FOLDER::zone::opaque");
        assert!(entry.is_folder());
        Ok(())
    }

    #[test]
    fn mounted_range_guard_refuses_a_different_revision_or_size() -> Result<()> {
        let mut entry: DriveEntry = serde_json::from_value(json!({
            "drivewsid": "FILE::zone::opaque",
            "name": "Example",
            "type": "FILE",
            "size": 12,
            "etag": "revision-a"
        }))?;
        check_expected_revision(&entry, Some(("revision-a", 12)))?;
        assert!(
            check_expected_revision(&entry, Some(("revision-b", 12)))
                .is_err_and(|error| error.downcast_ref::<StaleRead>().is_some())
        );
        entry.size = 13;
        assert!(
            check_expected_revision(&entry, Some(("revision-a", 12)))
                .is_err_and(|error| error.downcast_ref::<StaleRead>().is_some())
        );
        Ok(())
    }

    #[test]
    fn optional_service_and_item_fields_may_be_null() -> Result<()> {
        let account: AccountInfo = serde_json::from_value(json!({
            "webservices": {
                "drivews": {"url": "https://p01-drivews.icloud.com/"},
                "unused": null
            }
        }))?;
        assert!(
            account
                .webservices
                .get("unused")
                .is_some_and(Option::is_none)
        );
        let entry: DriveEntry = serde_json::from_value(json!({
            "drivewsid": "FOLDER::com.apple.CloudDocs::root",
            "type": "FOLDER",
            "name": null,
            "size": null,
            "items": null
        }))?;
        assert!(entry.items.is_empty());
        assert_eq!(entry.size, 0);
        Ok(())
    }

    #[test]
    fn content_range_requires_exact_bounds_and_file_size() {
        assert!(content_range_matches("bytes 17-31/100", 17, 31, 100));
        for value in [
            "bytes 17-30/100",
            "bytes 17-31/101",
            "bytes */100",
            "bytes 17-31/*",
            "bytes 17-31/100, bytes 40-42/100",
            "17-31/100",
        ] {
            assert!(!content_range_matches(value, 17, 31, 100));
        }
    }

    #[tokio::test]
    async fn complete_file_response_may_be_ok_but_a_subrange_still_requires_partial_content()
    -> Result<()> {
        let full = synthetic_range_response("200 OK", None, b"ninebytes").await?;
        assert_eq!(
            read_exact_range_response(full, 0, 8, 9).await?,
            b"ninebytes"
        );

        let full_with_range =
            synthetic_range_response("200 OK", Some("bytes 0-8/9"), b"ninebytes").await?;
        assert_eq!(
            read_exact_range_response(full_with_range, 0, 8, 9).await?,
            b"ninebytes"
        );

        let wrong_full_range =
            synthetic_range_response("200 OK", Some("bytes 0-7/9"), b"ninebytes").await?;
        assert!(
            read_exact_range_response(wrong_full_range, 0, 8, 9)
                .await
                .is_err()
        );

        let ignored_range = synthetic_range_response("200 OK", None, b"ninebytes").await?;
        assert!(
            read_exact_range_response(ignored_range, 1, 8, 9)
                .await
                .is_err()
        );

        let unexpected_bytes = synthetic_range_response("200 OK", None, b"ninebytes!").await?;
        assert!(
            read_exact_range_response(unexpected_bytes, 0, 8, 9)
                .await
                .is_err()
        );

        let exact =
            synthetic_range_response("206 Partial Content", Some("bytes 1-8/9"), b"inebytes")
                .await?;
        assert_eq!(
            read_exact_range_response(exact, 1, 8, 9).await?,
            b"inebytes"
        );
        let unproven = synthetic_range_response("206 Partial Content", None, b"inebytes").await?;
        assert!(read_exact_range_response(unproven, 1, 8, 9).await.is_err());
        Ok(())
    }

    #[test]
    fn saved_session_restores_only_apple_cookies_and_rejects_other_hosts() -> Result<()> {
        let mut session = ICloudReadSession::new()?;
        session.account_hash = Some(account_hash("person@example.com")?);
        session.headers.session_token = "synthetic-session-token".into();
        session.drive_endpoint = Some(checked_drive_endpoint("https://p01-drivews.icloud.com/")?);
        session.docs_endpoint = Some(checked_drive_endpoint("https://p01-docws.icloud.com/")?);
        let source = Url::parse("https://setup.icloud.com/setup/ws/1/accountLogin")?;
        let cookie = HeaderValue::from_static("synthetic=private-value; Path=/; Secure; HttpOnly");
        session
            .cookies
            .set_cookies(&mut [&cookie].into_iter(), &source);
        let snapshot = session.session_snapshot()?;
        let restored = ICloudReadSession::from_session_snapshot(&snapshot, "person@example.com")?;
        assert_eq!(
            session.cookies.cookies(&source),
            restored.cookies.cookies(&source)
        );
        let mut invalid: serde_json::Value = serde_json::from_str(snapshot.expose_secret())?;
        invalid["cookies"][0]["source"] = "https://other.example/".into();
        let invalid = SecretString::from(serde_json::to_string(&invalid)?);
        assert!(ICloudReadSession::from_session_snapshot(&invalid, "person@example.com").is_err());
        let mut invalid: serde_json::Value = serde_json::from_str(snapshot.expose_secret())?;
        invalid["cookies"][0]["source"] = "https://setup.icloud.com:8443/".into();
        let invalid = SecretString::from(serde_json::to_string(&invalid)?);
        assert!(ICloudReadSession::from_session_snapshot(&invalid, "person@example.com").is_err());
        assert!(
            ICloudReadSession::from_session_snapshot(&snapshot, "someone-else@example.com")
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn apple_proof_matches_independent_sha256_vector() -> Result<()> {
        let a = pad_2048(&[2])?;
        let b = pad_2048(&[3])?;
        let (m1, m2) = apple_proofs(b"user@example.com", b"salt", &a, &b, &[1])?;
        assert_eq!(
            hex::encode(m1),
            "a740d1d9c747fe9821d1a4f2b7d399b43af822b513482cc85682e41f4f4f551f"
        );
        assert_eq!(
            hex::encode(m2),
            "236d05a9a5c2ffd140a11d41bdc04aa08c197c4feab51d2a9c6b290e1486013f"
        );
        Ok(())
    }

    #[test]
    fn file_id_is_opaque_but_cannot_choose_an_endpoint() -> Result<()> {
        assert_eq!(
            split_file_id("FILE::com.apple.CloudDocs::abc-123")?,
            ("com.apple.CloudDocs", "abc-123")
        );
        assert!(split_file_id("FILE::evil/path::abc").is_err());
        assert!(split_file_id("FOLDER::com.apple.CloudDocs::abc").is_err());
        Ok(())
    }
}

#[cfg(test)]
mod storage_refusal_tests;

mod package_create;
mod package_transport;
mod package_wire;
pub use package_create::ICloudPackageCreate;
mod write_staging;
pub use write_staging::WriteStagingBudget as ICloudWriteStagingBudget;

mod native_restore;
pub use native_restore::{ICloudNativeRestore, NativeRestoreRequest};

#[cfg(feature = "test-support")]
mod synthetic_account;
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub use synthetic_account::SyntheticAccount;
