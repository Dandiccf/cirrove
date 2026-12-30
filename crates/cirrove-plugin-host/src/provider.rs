use crate::{
    Isolation, SandboxPolicy, TrustedPlugin,
    protocol::{RpcRequest as Q, RpcResponse as R, WireErrorCode as Code, *},
    supervisor::Supervisor,
};
use async_trait::async_trait;
use cirrove_core::{
    mutation::DeletionSupport,
    notifications::{ChangeHintSender, WatchEnd},
    sharing::*,
    *,
};
use secrecy::ExposeSecret;
use secrecy::SecretString;
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
};

mod writes;

#[derive(Clone)]
pub struct PluginAccount {
    pub scope: Scope,
    pub config: BTreeMap<String, String>,
    pub secrets: SealedPluginSecrets,
    pub write_enabled: bool,
}
#[derive(Clone)]
pub struct RemotePluginProvider {
    supervisor: Arc<Supervisor>,
    provider_id: &'static str,
    deletion: DeletionSupport,
}
pub(crate) fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 4096 && !id.chars().any(char::is_control)
}
pub(crate) fn valid_node(node: &Node, scope: &Scope) -> bool {
    valid_id(&node.id)
        && node
            .parent_id
            .as_deref()
            .is_none_or(|p| valid_id(p) && p != node.id)
        && (node.parent_id.is_none()
            || valid_id(&node.name)
                && !node.name.contains('/')
                && !matches!(node.name.as_str(), "." | ".."))
        && node.target.as_ref().is_none_or(|t| {
            t.collection == scope.collection && valid_id(&t.item) && node.kind == NodeKind::Shortcut
        })
}
pub fn trusted_url(m: &PluginManifest, config: &BTreeMap<String, String>, url: &str) -> bool {
    let Some(origin) = https_origin(url) else {
        return false;
    };
    m.allowed_url_origins.contains(&origin)
        || m.allow_configured_https_origin
            && config
                .get("endpoint")
                .and_then(|s| https_origin(s))
                .as_ref()
                == Some(&origin)
}
pub(crate) fn valid_account(account: &VerifiedPluginAccount) -> bool {
    let mut ids = HashSet::new();
    valid_id(&account.account_subject)
        && valid_id(&account.display_account)
        && (account.tenant_id.is_empty() || valid_id(&account.tenant_id))
        && !account.collections.is_empty()
        && account.collections.iter().all(|c| {
            valid_id(&c.root_id)
                && valid_id(&c.collection.id)
                && valid_id(&c.collection.name)
                && valid_id(&c.collection.drive_type)
                && !c.collection.web_url.chars().any(char::is_control)
                && ids.insert(&c.collection.id)
        })
}
const BAD: ProviderError = ProviderError::Protocol("invalid plugin response");

impl RemotePluginProvider {
    pub async fn connect(
        plugin: TrustedPlugin,
        account: PluginAccount,
        policy: SandboxPolicy,
    ) -> anyhow::Result<Self> {
        let scope = &account.scope;
        anyhow::ensure!(
            scope.provider == plugin.manifest.provider_id
                && valid_id(&scope.account)
                && valid_id(&scope.collection),
            "invalid account scope"
        );
        // Core requires a static provider ID. Intern once per trusted installation,
        // never once per connection or from a response controlled by the subprocess.
        static IDS: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
        let provider_id = {
            let mut ids = IDS.get_or_init(Default::default).lock().expect("id table");
            if let Some(&id) = ids.get(scope.provider.as_str()) {
                id
            } else {
                let id: &'static str = scope.provider.clone().leak();
                ids.insert(id);
                id
            }
        };
        let supervisor = Arc::new(Supervisor::new(plugin, account, policy));
        let (_, mut deletion) = supervisor.connect().await?;
        let caps = &supervisor.plugin.manifest.capabilities;
        deletion.recycle_bin &= supervisor.account.write_enabled && caps.recycle_bin;
        deletion.permanent &= supervisor.account.write_enabled && caps.permanent_delete;
        Ok(Self {
            supervisor,
            provider_id,
            deletion,
        })
    }
    pub async fn isolation(&self) -> anyhow::Result<Isolation> {
        Ok(self.supervisor.connect().await?.0)
    }
    pub async fn shutdown(&self) {
        self.supervisor.shutdown().await
    }
    pub async fn verify_account(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(VerifiedPluginAccount, Option<SealedPluginSecrets>), ProviderError> {
        let a = &self.supervisor.account;
        let (reply, payload) = self
            .supervisor
            .call(
                Q::VerifyAccount {
                    config: a.config.clone(),
                    write_enabled: a.write_enabled,
                },
                a.secrets.encode().map_err(|_| BAD)?,
                cancel,
            )
            .await?;
        let R::VerifiedAccount {
            account,
            has_updated_secret_payload,
        } = reply
        else {
            return Err(BAD);
        };
        if !valid_account(&account) {
            return Err(BAD);
        }
        for c in &account.collections {
            if !c.collection.web_url.is_empty() {
                self.check_url(&c.collection.web_url).map_err(|_| BAD)?;
            }
        }
        let updated = has_updated_secret_payload
            .then(|| SealedPluginSecrets::decode(&payload))
            .transpose()
            .map_err(|_| BAD)?;
        Ok((account, updated))
    }
    fn caps(&self) -> &PluginCapabilities {
        &self.supervisor.plugin.manifest.capabilities
    }
    fn writable(&self) -> bool {
        self.supervisor.account.write_enabled
    }
    fn check(&self, scope: &Scope, id: &str) -> Result<(), ProviderError> {
        if scope != &self.supervisor.account.scope || !valid_id(id) {
            return Err(BAD);
        }
        Ok(())
    }
    fn check_url(&self, url: &str) -> Result<(), ShareError> {
        if trusted_url(
            &self.supervisor.plugin.manifest,
            &self.supervisor.account.config,
            url,
        ) {
            Ok(())
        } else {
            Err(ShareError::UntrustedUrl)
        }
    }
    async fn rpc(&self, q: Q, c: &CancellationToken) -> Result<R, WireError> {
        let (r, bytes) = self.supervisor.call(q, Default::default(), c).await?;
        if !bytes.is_empty() {
            return Err(Code::Protocol.into());
        }
        Ok(r)
    }
}
#[async_trait]
impl MetadataProvider for RemotePluginProvider {
    fn provider_id(&self) -> &'static str {
        self.provider_id
    }
    fn feed_mode(&self) -> FeedMode {
        self.caps().feed_mode.into()
    }
    async fn watch_changes(
        &self,
        s: &Scope,
        hints: ChangeHintSender,
        c: &CancellationToken,
    ) -> Result<WatchEnd, ProviderError> {
        self.check(s, &s.collection)?;
        if !self.caps().watch_changes {
            return Ok(WatchEnd::Unsupported);
        }
        hints.connected();
        loop {
            match self.rpc(Q::PollChangeHint { scope: s.clone() }, c).await? {
                R::ChangeHint { changed } => {
                    if changed {
                        hints.changed()
                    }
                }
                _ => return Err(BAD),
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }
    async fn changes(
        &self,
        s: &Scope,
        cursor: Option<&Cursor>,
        c: &CancellationToken,
    ) -> Result<ChangePage, ProviderError> {
        self.check(s, &s.collection)?;
        let R::ChangesPage {
            changes,
            cursor: next,
            complete,
        } = self
            .rpc(
                Q::Changes {
                    scope: s.clone(),
                    cursor: cursor.map(|v| v.0.clone()),
                },
                c,
            )
            .await?
        else {
            return Err(BAD);
        };
        if next.is_empty()
            || (!complete && cursor.is_some_and(|x| x.0 == next))
            || !changes.iter().all(|change| match change {
                Change::Delete { id } => valid_id(id),
                Change::Upsert(n) => valid_node(n, s),
            })
        {
            return Err(BAD);
        }
        Ok(ChangePage {
            changes,
            checkpoint: if complete {
                Checkpoint::Complete(Cursor(next))
            } else {
                Checkpoint::Continue(Cursor(next))
            },
        })
    }
}

#[async_trait]
impl ReadProvider for RemotePluginProvider {
    fn unknown_directories_require_fetch(&self) -> bool {
        self.caps().unknown_directories_require_fetch
    }
    fn supports_file_relocate(&self) -> bool {
        self.writable() && self.caps().file_relocate
    }
    async fn validate_name_async(
        &self,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<NameProblem>, ProviderError> {
        let R::NameValidation {
            too_long,
            invalid_reason,
        } = self
            .rpc(Q::ValidateName { name: name.into() }, cancel)
            .await?
        else {
            return Err(BAD);
        };
        // NameProblem may be logged. Never forward arbitrary plugin text.
        Ok(if too_long == Some(true) {
            Some(NameProblem::TooLong)
        } else if invalid_reason.is_some() {
            Some(NameProblem::Invalid("a provider-restricted name"))
        } else {
            None
        })
    }
    fn supports_same_parent_folder_rename(&self) -> bool {
        self.writable() && self.caps().folder_rename
    }
    fn supports_cross_parent_folder_move(&self) -> bool {
        self.writable() && self.caps().folder_move
    }
    async fn node(
        &self,
        s: &Scope,
        id: &str,
        c: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        self.check(s, id)?;
        match self
            .rpc(
                Q::Node {
                    scope: s.clone(),
                    id: id.into(),
                },
                c,
            )
            .await?
        {
            R::NodeOk { node } if node.id == id && valid_node(&node, s) => Ok(node),
            _ => Err(BAD),
        }
    }
    async fn children(
        &self,
        s: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        c: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.check(s, parent)?;
        let R::ChildrenPage { nodes, next_cursor } = self
            .rpc(
                Q::Children {
                    scope: s.clone(),
                    parent: parent.into(),
                    cursor: cursor.map(|x| x.0.clone()),
                },
                c,
            )
            .await?
        else {
            return Err(BAD);
        };
        let mut ids = HashSet::new();
        if next_cursor
            .as_ref()
            .is_some_and(|x| x.is_empty() || cursor.is_some_and(|v| v.0 == *x))
            || !nodes.iter().all(|n| {
                valid_node(n, s) && n.parent_id.as_deref() == Some(parent) && ids.insert(&n.id)
            })
        {
            return Err(BAD);
        }
        Ok(DirectoryPage {
            nodes,
            next: next_cursor.map(Cursor),
        })
    }
    async fn read_range(
        &self,
        s: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        c: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        self.check(s, &node.id)?;
        if !valid_node(node, s)
            || length as usize > MAX_PAYLOAD_BYTES
            || offset.checked_add(length as u64).is_none()
        {
            return Err(BAD);
        }
        let (reply, mut bytes) = self
            .supervisor
            .call(
                Q::ReadRange {
                    scope: s.clone(),
                    node: node.clone(),
                    offset,
                    length,
                },
                Default::default(),
                c,
            )
            .await?;
        if !matches!(reply, R::ReadRangeOk)
            || bytes.len() != (length as u64).min(node.size.saturating_sub(offset)) as usize
        {
            return Err(BAD);
        }
        Ok(std::mem::take(&mut *bytes))
    }
    async fn item_web_url(
        &self,
        s: &Scope,
        id: &str,
        c: &CancellationToken,
    ) -> Result<Option<String>, ProviderError> {
        self.check(s, id)?;
        if !self.caps().browser_url {
            return Ok(None);
        }
        let R::WebUrlOk { url } = self
            .rpc(
                Q::ItemWebUrl {
                    scope: s.clone(),
                    id: id.into(),
                },
                c,
            )
            .await?
        else {
            return Err(BAD);
        };
        if let Some(u) = &url {
            self.check_url(u)
                .map_err(|_| ProviderError::from(WireError::from(Code::UntrustedUrl)))?;
        }
        Ok(url)
    }
    async fn item_sharing(
        &self,
        s: &Scope,
        id: &str,
        tenant: &str,
        c: &CancellationToken,
    ) -> Result<ProviderSharingInquiry, ShareError> {
        self.check(s, id)?;
        if !self.caps().native_sharing && !self.caps().browser_url {
            return Err(ShareError::UnsupportedProvider);
        }
        let R::ShareInquiryOk { inquiry } = self
            .rpc(
                Q::ItemSharing {
                    scope: s.clone(),
                    id: id.into(),
                    tenant: tenant.into(),
                },
                c,
            )
            .await?
        else {
            return Err(BAD.into());
        };
        if let Some(url) = &inquiry.url {
            self.check_url(url)?;
        }
        if inquiry.native.as_ref().is_some_and(|n| {
            n.confirmation.collection != s.collection
                || n.confirmation.item_id != id
                || !self.caps().native_sharing
        }) {
            return Err(BAD.into());
        }
        Ok(ProviderSharingInquiry {
            item_name: inquiry.item_name,
            url: inquiry.url,
            native: inquiry.native.filter(|_| self.writable()),
            restriction: inquiry
                .restriction
                .map(|_| "plugin policy restriction".into()),
            restriction_code: None,
        })
    }
    async fn prepare_share_link(
        &self,
        s: &Scope,
        tenant: &str,
        params: &ShareLinkParams,
        c: &CancellationToken,
    ) -> Result<Box<dyn PreparedShareLink>, ShareError> {
        self.check(s, &params.confirmation.item_id)?;
        if !self.writable()
            || !self.caps().native_sharing
            || params.confirmation.collection != s.collection
        {
            return Err(ShareError::PolicyRestricted);
        }
        let request = WireShareCreateRequest {
            scope: s.clone(),
            tenant: tenant.into(),
            confirmation: params.confirmation.clone(),
            audience: params.audience,
            access: params.access,
            expires_on: params.expires_on.clone(),
        };
        // A prepared token belongs to this process. Never send it to a
        // replacement child, which may have reused the same token.
        let connection = self
            .supervisor
            .session()
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        let (reply, _) = connection
            .call(Q::PrepareShareLink { request }, Default::default(), c)
            .await?;
        let R::SharePreparedOk { prepared_token } = reply else {
            return Err(BAD.into());
        };
        if prepared_token.is_empty() {
            return Err(BAD.into());
        }
        Ok(Box::new(Share(
            self.clone(),
            prepared_token.into(),
            connection,
        )))
    }
}
struct Share(
    RemotePluginProvider,
    SecretString,
    crate::supervisor::Connection,
);
#[async_trait]
impl PreparedShareLink for Share {
    async fn dispatch(
        self: Box<Self>,
        c: &CancellationToken,
    ) -> Result<CreatedShareLink, ShareError> {
        let (R::ShareCreatedOk { url }, _) = self
            .2
            .call(
                Q::DispatchShareLink {
                    prepared_token: self.1.expose_secret().into(),
                },
                Default::default(),
                c,
            )
            .await?
        else {
            return Err(ShareError::Uncertain);
        };
        self.0.check_url(&url)?;
        Ok(CreatedShareLink { url })
    }
}

#[test]
fn account_display_metadata_rejects_control_characters() {
    let account = VerifiedPluginAccount {
        account_subject: "subject".into(),
        display_account: "user".into(),
        tenant_id: String::new(),
        collections: vec![PluginCollectionChoice {
            collection: CollectionInfo {
                id: "drive".into(),
                name: "Library".into(),
                drive_type: "test".into(),
                web_url: String::new(),
            },
            root_id: "root".into(),
        }],
    };
    assert!(valid_account(&account));
    for field in 0..5 {
        let mut bad = account.clone();
        let collection = &mut bad.collections[0].collection;
        match field {
            0 => collection.name.push('\0'),
            1 => collection.drive_type.clear(),
            2 => collection.web_url.push('\n'),
            3 => bad.display_account.push('\t'),
            _ => bad.tenant_id.push('\r'),
        }
        assert!(!valid_account(&bad), "field {field}");
    }
}
