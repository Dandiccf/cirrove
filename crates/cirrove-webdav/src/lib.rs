//! HTTPS WebDAV provider for the Cirrove v1 process protocol.
mod dav;
mod model;
mod mutation;
mod read;
mod upload;

use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, CollectionInfo, ProviderError, Scope, mutation::DeletionSupport,
};
use cirrove_plugin_sdk::{
    Config, CoreProviderPlugin, ExternalPlugin, Reply, Verification, protocol::*,
};
use reqwest::{Client, Url};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

pub const MANIFEST: &str = include_str!("../manifest.json");
pub const PLUGIN_PROVIDER_ID: &str = "ext.cirrove.webdav";
const ROOT: &str = "root";
const INVALID: ProviderError = ProviderError::Protocol("invalid WebDAV identity");
const BAD: ProviderError = ProviderError::Protocol("invalid WebDAV response");
type Result<T> = std::result::Result<T, ProviderError>;

struct WebDav {
    client: Client,
    base: Url,
    username: String,
    password: SecretString,
    scope: Scope,
    write: bool,
    uploads: upload::Uploads,
    pages: read::Pages,
}
impl WebDav {
    fn new(
        account: &str,
        mut config: Config,
        write: bool,
        SealedPluginSecrets(mut secrets): SealedPluginSecrets,
    ) -> std::result::Result<Self, WireError> {
        use WireErrorCode as Code;
        let endpoint = config.remove("endpoint").ok_or(Code::Invalid)?;
        let base = model::base(&endpoint, &config.remove("root_path").unwrap_or_default())
            .map_err(|_| Code::Invalid)?;
        let username = config.remove("username").ok_or(Code::Invalid)?;
        if !config.is_empty()
            || username.trim().is_empty()
            || username.len() > 1024
            || username.contains(':')
            || username.chars().any(char::is_control)
        {
            return Err(Code::Invalid.into());
        }
        secrets.remove("cirrove_canary");
        let password = secrets.remove("password").ok_or(Code::Authentication)?;
        if !secrets.is_empty()
            || password.expose_secret().is_empty()
            || password.expose_secret().chars().any(char::is_control)
        {
            return Err(Code::Authentication.into());
        }
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| Code::Unavailable)?;
        Ok(Self {
            client,
            base,
            username,
            password,
            scope: Scope {
                provider: PLUGIN_PROVIDER_ID.into(),
                account: account.into(),
                collection: "webdav".into(),
            },
            write,
            uploads: Default::default(),
            pages: Default::default(),
        })
    }
    fn check(&self, scope: &Scope, write: bool) -> Result<()> {
        if scope != &self.scope || (write && !self.write) {
            Err(ProviderError::Permission)
        } else {
            Ok(())
        }
    }
    async fn verify(&self, cancel: &CancellationToken) -> Result<VerifiedPluginAccount> {
        self.stat("", true, cancel).await?;
        let host = self.base.host_str().ok_or(INVALID)?;
        Ok(VerifiedPluginAccount {
            account_subject: hex::encode(Sha256::digest(format!(
                "{}\n{}",
                self.base, self.username
            ))),
            display_account: format!("{}@{host}", self.username),
            tenant_id: String::new(),
            collections: vec![PluginCollectionChoice {
                root_id: ROOT.into(),
                collection: CollectionInfo {
                    id: self.scope.collection.clone(),
                    name: format!("WebDAV ({host})"),
                    drive_type: "webdav".into(),
                    web_url: self.base.to_string(),
                },
            }],
        })
    }
}
#[derive(Default)]
pub struct Plugin(OnceLock<(Arc<WebDav>, CoreProviderPlugin<WebDav>)>);
#[async_trait]
impl ExternalPlugin for Plugin {
    fn provider_id(&self) -> &str {
        PLUGIN_PROVIDER_ID
    }
    async fn handshake(
        &self,
        account: &str,
        config: Config,
        write: bool,
        secrets: SealedPluginSecrets,
    ) -> std::result::Result<DeletionSupport, WireError> {
        let dav = Arc::new(WebDav::new(account, config, write, secrets)?);
        let adapter = CoreProviderPlugin::from_arc(dav.clone())
            .with_uploads()
            .with_mutations();
        self.0
            .set((dav, adapter))
            .map_err(|_| WireErrorCode::Protocol)?;
        Ok(DeletionSupport::default())
    }
    async fn verify_account(
        &self,
        config: Config,
        write: bool,
        secrets: SealedPluginSecrets,
        cancel: &CancellationToken,
    ) -> Verification {
        let (bound, _) = self.0.get().ok_or(WireErrorCode::Authentication)?;
        let dav = WebDav::new(&bound.scope.account, config, write, secrets)?;
        if dav.base != bound.base || dav.username != bound.username || write != bound.write {
            return Err(WireErrorCode::Permission.into());
        }
        Ok((dav.verify(cancel).await?, None))
    }
    async fn handle(&self, q: RpcRequest, bytes: Vec<u8>, cancel: &CancellationToken) -> Reply {
        let (dav, adapter) = self.0.get().ok_or(WireErrorCode::Authentication)?;
        // The core adapter has no abort hook for process-local staging.
        if let RpcRequest::AbortUpload {
            request,
            checkpoint,
        } = q
        {
            dav.abort(&request, &checkpoint).await?;
            return Ok((RpcResponse::AbortedOk, vec![]));
        }
        adapter.handle(q, bytes, cancel).await
    }
}
