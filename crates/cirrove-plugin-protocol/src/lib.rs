//! Versioned out-of-process external provider plugin wire contract (`v1`).
//!
//! External plugins run as isolated subprocesses speaking length-prefixed frames
//! over stdin/stdout (or a private Unix stream):
//! `[u32 header_len_be][utf8_json_header][u32 payload_len_be][raw_binary_payload]`.
//!
//! Security invariants:
//! - Provider IDs must reside in `ext.<vendor>.<name>` and never shadow built-ins.
//! - Credentials, tokens, cursors, upload checkpoints and sharing URLs must be
//!   redacted in `Debug` implementations and never logged to stderr.
use cirrove_core::{
    Change, CollectionInfo, FeedMode, Node, Scope,
    mutation::{DeletionSupport, MutationReceipt, MutationRequest},
    sharing::{
        CreatedShareLink, NativeSharingOptions, ShareAccess, ShareAudience, ShareConfirmation,
    },
    upload::UploadRequest,
};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_HEADER_BYTES: usize = 1024 * 1024;
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

pub const BUILTIN_PROVIDER_IDS: [&str; 5] =
    ["onedrive", "googledrive", "dropbox", "nextcloud", "icloud"];

/// Validate `ext.<vendor>.<name>` where `<vendor>` and `<name>` are 1..=32 ASCII
/// lowercase letters, digits, or hyphens (starting with a lowercase letter/digit).
pub fn is_valid_plugin_id(id: &str) -> bool {
    if id.len() > 72 || BUILTIN_PROVIDER_IDS.contains(&id) {
        return false;
    }
    let mut parts = id.split('.');
    let (Some("ext"), Some(vendor), Some(name), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let valid_segment = |seg: &str| {
        !seg.is_empty()
            && seg.len() <= 32
            && seg
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && !seg.ends_with('-')
            && seg
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    valid_segment(vendor) && valid_segment(name)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub protocol_version: u32,
    pub provider_id: String,
    pub display_name: String,
    pub vendor: String,
    pub plugin_version: String,
    pub executable: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage_url: Option<String>,
    pub capabilities: PluginCapabilities,
    pub auth: PluginAuthSpec,
    /// HTTPS origins (`https://host[:port]`) allowed for `item_web_url`,
    /// `item_sharing`, `create_share_link`, and dynamic endpoint validation.
    #[serde(default)]
    pub allowed_url_origins: Vec<String>,
    /// Allow the user's configured HTTPS endpoint origin (for self-hosted S3/WebDAV).
    #[serde(default)]
    pub allow_configured_https_origin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireFeedMode {
    Incremental,
    FullSnapshot,
}

impl From<WireFeedMode> for FeedMode {
    fn from(mode: WireFeedMode) -> Self {
        match mode {
            WireFeedMode::Incremental => Self::Incremental,
            WireFeedMode::FullSnapshot => Self::FullSnapshot,
        }
    }
}

impl From<FeedMode> for WireFeedMode {
    fn from(mode: FeedMode) -> Self {
        match mode {
            FeedMode::Incremental => Self::Incremental,
            FeedMode::FullSnapshot => Self::FullSnapshot,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCapabilities {
    pub feed_mode: WireFeedMode,
    #[serde(default)]
    pub unknown_directories_require_fetch: bool,
    #[serde(default)]
    pub watch_changes: bool,
    #[serde(default)]
    pub write_create: bool,
    /// Must be `true` to allow overwriting existing remote files via FUSE.
    /// Plugins without strong conditional ETag/revision checks must leave this `false`.
    #[serde(default)]
    pub write_replace_if_match: bool,
    #[serde(default)]
    pub folder_create: bool,
    #[serde(default)]
    pub file_relocate: bool,
    #[serde(default)]
    pub folder_rename: bool,
    #[serde(default)]
    pub folder_move: bool,
    #[serde(default)]
    pub file_remove: bool,
    #[serde(default)]
    pub empty_folder_remove: bool,
    #[serde(default)]
    pub recycle_bin: bool,
    #[serde(default)]
    pub permanent_delete: bool,
    #[serde(default)]
    pub browser_url: bool,
    #[serde(default)]
    pub native_sharing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginAuthSpec {
    /// Declarative credential & configuration fields rendered by CLI and GTK4.
    Fields { fields: Vec<PluginAuthField> },
    /// OAuth 2.0 Authorization Code + PKCE S256 brokered by `cirroved`.
    Oauth2Pkce {
        authorization_endpoint: String,
        token_endpoint: String,
        read_scopes: Vec<String>,
        #[serde(default)]
        write_scopes: Vec<String>,
        #[serde(default)]
        extra_fields: Vec<PluginAuthField>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginAuthField {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
}

/// Verified account binding returned during initial connection / reauth.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedPluginAccount {
    pub account_subject: String,
    pub display_account: String,
    #[serde(default)]
    pub tenant_id: String,
    pub collections: Vec<PluginCollectionChoice>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCollectionChoice {
    pub collection: CollectionInfo,
    pub root_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireErrorCode {
    VersionChanged,
    Cancelled,
    Authentication,
    Permission,
    NotFound,
    CursorExpired,
    Throttled,
    Unavailable,
    Protocol,
    Conflict,
    CreateNotSent,
    Quota,
    InsufficientStorage,
    Locked,
    SessionGone,
    CheckpointInvalid,
    Uncertain,
    Invalid,
    Unsupported,
    PolicyRestricted,
    UntrustedUrl,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireError {
    pub code: WireErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    pub message: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireShareInquiry {
    pub item_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeSharingOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restriction: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireShareCreateRequest {
    pub scope: Scope,
    pub tenant: String,
    pub confirmation: ShareConfirmation,
    pub audience: ShareAudience,
    pub access: ShareAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_on: Option<String>,
}

/// Host -> Plugin requests. Binary payload (when used, e.g. upload chunk bytes or
/// sealed credential material) travels in the frame's raw payload section so
/// secrets and file bytes are never Base64-inflated inside JSON headers.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RpcRequest {
    Handshake {
        protocol_version: u32,
        provider_id: String,
        account_id: String,
        /// Non-secret public configuration fields (`secret == false`).
        config: std::collections::BTreeMap<String, String>,
        write_enabled: bool,
    },
    /// Verify credentials (passed as UTF-8 JSON in the frame's binary payload)
    /// and list selectable collections + root IDs without mutating remote data.
    VerifyAccount {
        config: std::collections::BTreeMap<String, String>,
        write_enabled: bool,
    },
    Changes {
        scope: Scope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    PollChangeHint {
        scope: Scope,
    },
    Node {
        scope: Scope,
        id: String,
    },
    Children {
        scope: Scope,
        parent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    /// Returns raw file range bytes in the response frame's binary payload.
    ReadRange {
        scope: Scope,
        node: Node,
        offset: u64,
        length: u32,
    },
    ValidateName {
        name: String,
    },
    BeginUpload {
        request: UploadRequest,
    },
    /// Binary payload holds the exact chunk `[offset .. offset + payload_len]`.
    UploadChunk {
        request: UploadRequest,
        checkpoint: String,
        offset: u64,
    },
    CommitUpload {
        request: UploadRequest,
        checkpoint: String,
    },
    InspectUpload {
        request: UploadRequest,
        checkpoint: String,
    },
    ReconcileUpload {
        request: UploadRequest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkpoint: Option<String>,
    },
    AbortUpload {
        request: UploadRequest,
        checkpoint: String,
    },
    ApplyMutation {
        request: MutationRequest,
    },
    ReconcileMutation {
        request: MutationRequest,
    },
    DeletePermanently {
        scope: Scope,
        item: String,
        etag: String,
    },
    ItemWebUrl {
        scope: Scope,
        id: String,
    },
    ItemSharing {
        scope: Scope,
        id: String,
        tenant: String,
    },
    PrepareShareLink {
        request: WireShareCreateRequest,
    },
    DispatchShareLink {
        prepared_token: String,
    },
    Cancel {
        target_request_id: u64,
    },
    Shutdown,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum WireUploadStep {
    Prepared {
        checkpoint: String,
        next_offset: u64,
        chunk_length: u32,
    },
    Continue {
        checkpoint: String,
        next_offset: u64,
        chunk_length: u32,
    },
    ReadyToCommit {
        checkpoint: String,
    },
    Complete {
        node: Node,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WireUploadReconciliation {
    Committed { node: Node },
    Uncommitted,
    Conflict,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WireMutationReconciliation {
    Applied { receipt: MutationReceipt },
    NotApplied,
    Conflict,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RpcResponse {
    HandshakeOk {
        protocol_version: u32,
        provider_id: String,
        deletion: DeletionSupport,
    },
    VerifiedAccount {
        account: VerifiedPluginAccount,
        /// Optional rotated/normalized secret JSON returned in the binary payload.
        has_updated_secret_payload: bool,
    },
    ChangesPage {
        changes: Vec<Change>,
        cursor: String,
        complete: bool,
    },
    ChangeHint {
        changed: bool,
    },
    NodeOk {
        node: Node,
    },
    ChildrenPage {
        nodes: Vec<Node>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_cursor: Option<String>,
    },
    /// Raw bytes are carried in the response frame's binary payload.
    ReadRangeOk,
    NameValidation {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        too_long: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invalid_reason: Option<String>,
    },
    UploadStepOk {
        step: WireUploadStep,
    },
    UploadReconciled {
        reconciliation: WireUploadReconciliation,
    },
    AbortedOk,
    MutationApplied {
        receipt: MutationReceipt,
    },
    MutationReconciled {
        reconciliation: WireMutationReconciliation,
    },
    DeletedPermanentlyOk,
    WebUrlOk {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    ShareInquiryOk {
        inquiry: WireShareInquiry,
    },
    SharePreparedOk {
        prepared_token: String,
    },
    ShareCreatedOk {
        url: String,
    },
    Ack,
    Error {
        error: WireError,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestEnvelope {
    pub id: u64,
    pub request: RpcRequest,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseEnvelope {
    pub id: u64,
    pub response: RpcResponse,
}

impl std::fmt::Debug for RpcRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RpcRequest([redacted])")
    }
}

impl std::fmt::Debug for RpcResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RpcResponse([redacted])")
    }
}

/// Sealed secret map stored in Cirrove's `CredentialVault` by the host and
/// delivered to the plugin only in the binary payload of `Handshake`/`VerifyAccount`.
#[derive(Clone, Default)]
pub struct SealedPluginSecrets(pub std::collections::BTreeMap<String, SecretString>);

impl std::fmt::Debug for SealedPluginSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SealedPluginSecrets([redacted])")
    }
}

pub fn into_created_share_link(url: String) -> CreatedShareLink {
    CreatedShareLink { url }
}

mod server;
pub use server::serve_requests;
mod frame;
pub use frame::sync::{read_frame as read_frame_sync, write_frame as write_frame_sync};
pub use frame::{read_frame, sync, write_frame};
mod errors;
mod validation;

impl SealedPluginSecrets {
    pub fn encode(&self) -> anyhow::Result<secrecy::zeroize::Zeroizing<Vec<u8>>> {
        use secrecy::ExposeSecret;
        let values: std::collections::BTreeMap<_, _> =
            self.0.iter().map(|(k, v)| (k, v.expose_secret())).collect();
        let mut bytes = secrecy::zeroize::Zeroizing::new(Vec::new());
        serde_json::to_writer(&mut *bytes, &values)
            .map_err(|_| anyhow::anyhow!("secret encoding failed"))?;
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> anyhow::Result<Self> {
        use serde::de::{Deserializer, Error, MapAccess, Visitor};
        struct SecretMap;
        impl<'de> Visitor<'de> for SecretMap {
            type Value = SealedPluginSecrets;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a secret map")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut secrets = SealedPluginSecrets::default();
                while let Some((id, value)) = map.next_entry::<String, String>()? {
                    if secrets.0.insert(id, value.into()).is_some() {
                        return Err(A::Error::custom("duplicate secret field"));
                    }
                }
                Ok(secrets)
            }
        }
        let mut decoder = serde_json::Deserializer::from_slice(bytes);
        let invalid = |_| anyhow::anyhow!("invalid secret map");
        let secrets = (&mut decoder).deserialize_map(SecretMap).map_err(invalid)?;
        decoder.end().map_err(invalid)?;
        Ok(secrets)
    }
}
pub use validation::https_origin;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_secret_fields_are_ambiguous() {
        assert!(SealedPluginSecrets::decode(br#"{"key":"a","key":"b"}"#).is_err());
    }

    #[test]
    fn secret_and_wire_diagnostics_are_redacted() -> anyhow::Result<()> {
        let sealed = SealedPluginSecrets::decode(br#"{"key":"sentinel"}"#)?;
        assert!(!format!("{sealed:?}").contains("sentinel"));
        assert_eq!(&**sealed.encode()?, br#"{"key":"sentinel"}"#);
        let error = WireError {
            code: WireErrorCode::Protocol,
            retry_after_ms: None,
            message: "sentinel".into(),
        };
        assert!(!format!("{error:?}").contains("sentinel"));
        Ok(())
    }
}
