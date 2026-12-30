//! Browser OAuth/PKCE, provider-specific OIDC identity and shared keyring refresh.
//! No raw token, callback URL or provider response is used in errors or logs.
mod callback_page;
pub mod dropbox;
pub mod google;
pub mod microsoft;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cirrove_core::ProviderError;
use cirrove_core::TokenSource;
use openidconnect::{
    AdditionalClaims, ClientId, CsrfToken, IdToken, IssuerUrl, Nonce, PkceCodeChallenge,
    PkceCodeVerifier,
    core::{
        CoreGenderClaim, CoreIdTokenVerifier, CoreJsonWebKeySet, CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm,
    },
};
use reqwest::{Client, Url, redirect::Policy};
use secrecy::{ExposeSecret, SecretString};
use secret_service::{Collection, EncryptionType, Error as SecretServiceError, SecretService};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};

pub const SCOPES: &str = "openid profile offline_access https://graph.microsoft.com/User.Read https://graph.microsoft.com/Files.Read.All";
const WRITE_SCOPES: &str = "openid profile offline_access https://graph.microsoft.com/User.Read https://graph.microsoft.com/Files.ReadWrite.All";

/// Requested consent, independent of whether a filesystem permits writes.
/// Old account/credential records remain read-only when this field is absent.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccessMode {
    #[default]
    ReadOnly,
    ReadWrite,
}
impl AccessMode {
    pub fn scopes(self) -> &'static str {
        match self {
            Self::ReadOnly => SCOPES,
            Self::ReadWrite => WRITE_SCOPES,
        }
    }
    /// Whether a token response carries at least what this mode needs.
    ///
    /// A read-only request is satisfied by a write grant, and that is not an
    /// oversight: where the account has already consented to the wider scope
    /// the provider may hand it back whatever is asked for, and refusing it
    /// would make an account that once allowed writes impossible to move back.
    /// What `ReadOnly` then means is that Cirrove will not write -- the mount
    /// refuses changes and no upload is attempted -- not that the token could
    /// not. Only the person can withdraw the permission, in their Microsoft
    /// account, and the window says so rather than implying this button does it.
    fn validate_grant(self, granted: Option<&str>) -> Result<()> {
        // OAuth may omit scope when it equals the requested scope. Never inspect
        // opaque access tokens to infer permissions; use the token response.
        let Some(granted) = granted else {
            return Ok(());
        };
        let scopes: Vec<_> = granted
            .split_ascii_whitespace()
            .map(|s| s.strip_prefix("https://graph.microsoft.com/").unwrap_or(s))
            .collect();
        let files = scopes.contains(&"Files.ReadWrite.All")
            || (self == Self::ReadOnly && scopes.contains(&"Files.Read.All"));
        if !files || !scopes.contains(&"User.Read") {
            return Err(ProviderError::Authentication.into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum AppRegistration {
    Microsoft {
        client_id: String,
        authority: String,
    },
    Google {
        client_id: String,
    },
    Dropbox {
        client_id: String,
    },
    /// Native Apple sign-in uses a keyring-backed web session, not OAuth.
    ICloud,
    /// Nextcloud uses Login Flow v2 against the user's chosen HTTPS instance.
    Nextcloud {
        server: String,
    },
    /// Public fields only. Credentials belong in the account's vault entry.
    Plugin {
        provider_id: String,
        display_name: String,
        config: std::collections::BTreeMap<String, String>,
    },
}

// Auth has no dependency on the plugin host. Mirror protocol v1 here so even
// standalone registration validation rejects invalid and built-in IDs.
fn valid_plugin_id(id: &str) -> bool {
    let Some((vendor, name)) = id.strip_prefix("ext.").and_then(|v| v.split_once('.')) else {
        return false;
    };
    [vendor, name].into_iter().all(|part| {
        (1..=32).contains(&part.len())
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

// The desktop card and core provider interface carry static IDs. Intern each
// validated plugin ID once across settings reloads.
fn plugin_id(id: &str) -> &'static str {
    use std::{
        collections::HashSet,
        sync::{Mutex, OnceLock},
    };
    static IDS: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    if !valid_plugin_id(id) {
        return "";
    }
    let mut ids = IDS
        .get_or_init(Default::default)
        .lock()
        .expect("plugin IDs");
    if let Some(&known) = ids.get(id) {
        return known;
    }
    let known: &'static str = id.to_owned().leak();
    ids.insert(known);
    known
}
impl AppRegistration {
    pub fn provider_id(&self) -> &'static str {
        match self {
            Self::Microsoft { .. } => "onedrive",
            Self::Google { .. } => "googledrive",
            Self::Dropbox { .. } => "dropbox",
            Self::ICloud => "icloud",
            Self::Nextcloud { .. } => "nextcloud",
            Self::Plugin { provider_id, .. } => plugin_id(provider_id),
        }
    }
    pub fn client_id(&self) -> &str {
        match self {
            Self::Microsoft { client_id, .. }
            | Self::Google { client_id }
            | Self::Dropbox { client_id } => client_id,
            Self::ICloud | Self::Nextcloud { .. } | Self::Plugin { .. } => "",
        }
    }
    /// Empty for providers without a Microsoft tenant selection. Retained for
    /// old desktop diagnostics; it is never used to route Google's authentication.
    pub fn authority(&self) -> &str {
        match self {
            Self::Microsoft { authority, .. } => authority,
            _ => "",
        }
    }
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Microsoft {
                client_id,
                authority,
            } => {
                uuid::Uuid::parse_str(client_id).context("application/client ID must be a UUID")?;
                if !matches!(authority.as_str(), "common" | "organizations" | "consumers") {
                    uuid::Uuid::parse_str(authority)
                        .context("tenant must be a UUID, common, organizations or consumers")?;
                }
            }
            Self::Google { client_id } => {
                let prefix = client_id
                    .strip_suffix(".apps.googleusercontent.com")
                    .context("Google client ID must end in .apps.googleusercontent.com")?;
                if prefix.is_empty()
                    || prefix.len() > 200
                    || !prefix
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    bail!("invalid Google client ID");
                }
            }
            Self::Dropbox { client_id } => {
                if client_id.is_empty()
                    || client_id.len() > 128
                    || !client_id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    bail!("invalid Dropbox app key");
                }
            }
            Self::Plugin {
                provider_id,
                display_name,
                config,
            } => {
                let valid = |v: &str, max| v.len() <= max && !v.chars().any(char::is_control);
                if !valid_plugin_id(provider_id)
                    || display_name.trim().is_empty()
                    || !valid(display_name, 256)
                    || config.len() > 64
                    || !config
                        .iter()
                        .all(|(k, v)| !k.trim().is_empty() && valid(k, 32) && valid(v, 4096))
                {
                    bail!("invalid plugin registration");
                }
            }
            Self::ICloud | Self::Nextcloud { .. } => {}
        }
        Ok(())
    }
    fn endpoint(&self, path: &str) -> Result<String> {
        match self {
            Self::Microsoft { authority, .. } => Ok(format!(
                "https://login.microsoftonline.com/{authority}/oauth2/v2.0/{path}"
            )),
            Self::Google { .. } => Ok(if path == "authorize" {
                "https://accounts.google.com/o/oauth2/v2/auth"
            } else {
                "https://oauth2.googleapis.com/token"
            }
            .into()),
            Self::Dropbox { .. } => Ok(if path == "authorize" {
                "https://www.dropbox.com/oauth2/authorize"
            } else {
                "https://api.dropboxapi.com/oauth2/token"
            }
            .into()),
            Self::ICloud => bail!("iCloud uses native sign-in, not OAuth"),
            Self::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
            Self::Nextcloud { .. } => bail!("Nextcloud uses the server's Login Flow v2"),
        }
    }
    fn scopes(&self, access: AccessMode) -> Result<&'static str> {
        match self {
            Self::Microsoft { .. } => Ok(access.scopes()),
            Self::Google { .. } => Ok(match access {
                AccessMode::ReadOnly => google::SCOPES,
                AccessMode::ReadWrite => google::WRITE_SCOPES,
            }),
            Self::Dropbox { .. } => Ok(match access {
                AccessMode::ReadOnly => dropbox::SCOPES,
                AccessMode::ReadWrite => dropbox::WRITE_SCOPES,
            }),
            Self::ICloud => bail!("iCloud uses native sign-in, not OAuth"),
            Self::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
            Self::Nextcloud { .. } => bail!("Nextcloud uses the server's Login Flow v2"),
        }
    }
    fn validate_grant(&self, access: AccessMode, granted: Option<&str>) -> Result<()> {
        self.scopes(access)?;
        match self {
            Self::Microsoft { .. } => access.validate_grant(granted),
            Self::Google { .. } => google::validate_grant(access, granted),
            Self::Dropbox { .. } => dropbox::validate_grant(access, granted),
            Self::ICloud => bail!("iCloud uses native sign-in, not OAuth"),
            Self::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
            Self::Nextcloud { .. } => bail!("Nextcloud uses the server's Login Flow v2"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Identity {
    /// Microsoft tenant, verified Google hosted domain, Dropbox home namespace or plugin tenant.
    pub tenant_id: String,
    pub subject: String,
    pub username: String,
    pub graph_user_id: String,
    pub display_name: String,
}

/// Owned secret state. Intentionally no Debug implementation.
#[derive(Serialize, Deserialize)]
pub struct Credentials {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    #[serde(default)]
    access: AccessMode,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
}
impl Credentials {
    pub fn access_token(&self) -> SecretString {
        SecretString::from(self.access_token.clone())
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()?)
}
async fn bounded_json<T: serde::de::DeserializeOwned>(
    mut response: reqwest::Response,
) -> Result<T> {
    if !response.status().is_success() {
        let status = response.status();
        if status.as_u16() == 429 || status.as_u16() == 503 {
            let delay = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(30);
            return Err(ProviderError::Throttled(Duration::from_secs(delay.max(1))).into());
        }
        if status.is_server_error() {
            return Err(ProviderError::Unavailable.into());
        }
        return Err(ProviderError::Authentication.into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::Error::from(ProviderError::Unavailable))?
    {
        if chunk.len() > 1024usize.saturating_mul(1024).saturating_sub(body.len()) {
            bail!("authentication response exceeds limit");
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("invalid authentication response"))
}

#[async_trait]
pub trait CredentialVault: Send + Sync {
    async fn load(&self, key: &str) -> Result<Option<SecretString>>;
    async fn save(&self, key: &str, value: SecretString) -> Result<()>;
    async fn remove(&self, key: &str) -> Result<()>;
}
/// Only Cirrove-owned entries are ever searched, updated or removed.
pub struct DesktopVault;

async fn default_collection<'a>(service: &'a SecretService<'_>) -> Result<Collection<'a>> {
    match service.get_default_collection().await {
        Ok(collection) => Ok(collection),
        Err(SecretServiceError::NoResult) => {
            // A Secret Service can be running without a collection on a new
            // desktop profile. Waiting until after OAuth to discover that loses
            // the grant the person just made. Create the ordinary default
            // collection while the sign-in action is in the foreground; the
            // desktop owns any password prompt and Cirrove never sees it.
            match service.create_collection("Login", "default").await {
                Ok(collection) => Ok(collection),
                // Another foreground request may have created it while this
                // one was waiting on the desktop prompt. Prefer that completed
                // collection over reporting a stale creation error.
                Err(create_error) => service.get_default_collection().await.map_err(|_| {
                    anyhow::anyhow!(create_error)
                        .context("cannot create the desktop keyring used for sign-in")
                }),
            }
        }
        Err(error) => Err(error).context("cannot open the default desktop keyring"),
    }
}

impl DesktopVault {
    /// Whether there is somewhere to keep a grant, asked before one is obtained.
    ///
    /// Connecting an account opens a browser, the person signs in, grants
    /// consent and chooses a drive -- and only then did anything discover there
    /// was no Secret Service to put the result in, which threw the whole
    /// sign-in away. Seen on a clean Arch machine on 2026-09-15, in the hands of
    /// the person doing it: "desktop Secret Service unavailable: zbus error:
    /// org.freedesktop.DBus.Error.ServiceUnknown", after the sign-in.
    ///
    /// Not a guarantee -- a keyring can go away between this and the save --
    /// but the difference between failing before a person's work and after it.
    pub async fn reachable() -> Result<()> {
        let service = SecretService::connect(EncryptionType::Dh)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "no desktop keyring is running, so a sign-in could not be saved. Cirrove keeps \
                 grants in the desktop's Secret Service; install gnome-keyring, or any other \
                 implementation your desktop offers, and sign in again."
                )
            })?;
        // Present is not the same as usable, and the difference has cost a
        // sign-in twice. On the Fedora VM the service was there and its
        // collection locked, which was written off as a peculiarity of a machine
        // that logs in automatically; on Arch there was no service at all.
        // Both end the same way -- a grant with nowhere to go, after the person
        // has done the work -- so both are asked about here.
        let collection = default_collection(&service).await?;
        if collection.is_locked().await.unwrap_or(false) {
            // Asking raises the desktop's own prompt, which is the right thing
            // to happen before a sign-in and the wrong thing to happen after.
            let _ = collection.unlock().await;
            if collection.is_locked().await.unwrap_or(true) {
                anyhow::bail!(
                    "the desktop keyring is locked, so a sign-in could not be saved. Unlock it \
                     -- most desktops ask for your login password -- and sign in again."
                );
            }
        }
        Ok(())
    }
}

fn attributes(key: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", "cirrove"), ("credential-id", key)])
}
#[async_trait]
impl CredentialVault for DesktopVault {
    async fn load(&self, key: &str) -> Result<Option<SecretString>> {
        let ss = SecretService::connect(EncryptionType::Dh)
            .await
            .context("desktop Secret Service unavailable")?;
        let result = ss
            .search_items(attributes(key))
            .await
            .context("cannot search Cirrove credentials")?;
        if let Some(item) = result.unlocked.first() {
            return Ok(Some(SecretString::from(
                String::from_utf8(
                    item.get_secret()
                        .await
                        .context("cannot read Cirrove credential")?,
                )
                .context("invalid credential encoding")?,
            )));
        }
        if !result.locked.is_empty() {
            bail!("desktop keyring is locked; unlock it and reconnect");
        }
        Ok(None)
    }
    async fn save(&self, key: &str, value: SecretString) -> Result<()> {
        // A keyring can acknowledge a write without retaining its value. Retry
        // only a failed readback, with a fresh encrypted session and the original
        // bytes still in memory. Transport/lock failures go back to the caller.
        for _ in 0..3 {
            write_desktop_secret(key, &value).await?;
            let restored = self.load(key).await?;
            if restored.is_some_and(|restored| {
                constant_time_eq(
                    restored.expose_secret().as_bytes(),
                    value.expose_secret().as_bytes(),
                )
            }) {
                return Ok(());
            }
        }
        bail!("desktop keyring did not retain the Cirrove credential correctly");
    }
    async fn remove(&self, key: &str) -> Result<()> {
        let ss = SecretService::connect(EncryptionType::Dh)
            .await
            .context("desktop Secret Service unavailable")?;
        let result = ss.search_items(attributes(key)).await?;
        if !result.locked.is_empty() {
            bail!("unlock the desktop keyring before removing this account");
        }
        for item in result.unlocked {
            item.delete().await?;
        }
        Ok(())
    }
}

async fn write_desktop_secret(key: &str, value: &SecretString) -> Result<()> {
    let ss = SecretService::connect(EncryptionType::Dh)
        .await
        .context("desktop Secret Service unavailable")?;
    let collection = default_collection(&ss).await?;
    if collection.is_locked().await? {
        collection
            .unlock()
            .await
            .context("unlock the desktop keyring to save Cirrove credentials")?;
    }
    let found = ss
        .search_items(attributes(key))
        .await
        .context("cannot find the Cirrove credential to update")?;
    let item = if let Some(item) = found.unlocked.into_iter().next() {
        item
    } else {
        if !found.locked.is_empty() {
            bail!("desktop keyring is locked; unlock it to update Cirrove credentials");
        }
        collection
            .create_item(
                if key.starts_with("upload/") {
                    "Cirrove upload session"
                } else if key.starts_with("icloud-probe-") {
                    "Cirrove iCloud session"
                } else {
                    "Cirrove cloud account"
                },
                attributes(key),
                value.expose_secret().as_bytes(),
                false,
                "application/json",
            )
            .await
            .context("cannot create Cirrove credential")?
    };
    // Explicitly set the value even for a newly created item. A successful
    // CreateItem response alone has not always retained its supplied secret.
    item.set_secret(value.expose_secret().as_bytes(), "application/json")
        .await
        .context("cannot save Cirrove credential")?;
    Ok(())
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    id_token: Option<String>,
    token_type: String,
    scope: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct MicrosoftClaims {
    tid: String,
    #[serde(default)]
    preferred_username: String,
}
impl AdditionalClaims for MicrosoftClaims {}
type MicrosoftIdToken = IdToken<
    MicrosoftClaims,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJwsSigningAlgorithm,
>;

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(1800);

pub struct PendingLogin {
    app: AppRegistration,
    access: AccessMode,
    listener: TcpListener,
    listener_v6: Option<TcpListener>,
    url: Url,
    redirect: Url,
    state: CsrfToken,
    nonce: Nonce,
    verifier: PkceCodeVerifier,
    client: Client,
    client_secret: Option<SecretString>,
}
async fn bind_callback_listeners(
    app: &AppRegistration,
) -> Result<(TcpListener, Option<TcpListener>)> {
    if matches!(app, AppRegistration::Google { .. }) {
        let v4 = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        return Ok((v4, None));
    }
    if matches!(app, AppRegistration::Dropbox { .. }) {
        let v4 = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, dropbox::REDIRECT_PORT))
            .await
            .context("cannot open the Dropbox callback port; close another sign-in and retry")?;
        let v6 = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, dropbox::REDIRECT_PORT))
            .await
            .ok();
        return Ok((v4, v6));
    }
    for attempt in 0..8 {
        let v4 = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let port = v4.local_addr()?.port();
        match TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
            Ok(v6) => return Ok((v4, Some(v6))),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse && attempt < 7 => continue,
            Err(_) => return Ok((v4, None)),
        }
    }
    let v4 = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    Ok((v4, None))
}
impl PendingLogin {
    pub async fn new(app: AppRegistration) -> Result<Self> {
        Self::with_access(app, AccessMode::ReadOnly).await
    }
    pub async fn with_access(app: AppRegistration, access: AccessMode) -> Result<Self> {
        app.validate()?;
        app.scopes(access)?;
        let dropbox = matches!(app, AppRegistration::Dropbox { .. });
        let (listener, listener_v6) = bind_callback_listeners(&app).await?;
        // Microsoft ignores localhost redirect ports; register http://localhost.
        let redirect = Url::parse(&format!(
            "http://{}:{}/",
            if matches!(app, AppRegistration::Google { .. }) {
                "127.0.0.1"
            } else {
                "localhost"
            },
            listener.local_addr()?.port()
        ))?;
        let state = CsrfToken::new_random();
        let nonce = Nonce::new_random();
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut url = Url::parse(&app.endpoint("authorize")?)?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", app.client_id()),
            ("response_type", "code"),
            ("redirect_uri", redirect.as_str()),
            ("scope", app.scopes(access)?),
            ("state", state.secret()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ]);
        if dropbox {
            url.query_pairs_mut()
                .append_pair("token_access_type", "offline");
        } else {
            url.query_pairs_mut().extend_pairs([
                ("response_mode", "query"),
                ("nonce", nonce.secret()),
                (
                    "prompt",
                    if matches!(app, AppRegistration::Google { .. }) {
                        "consent select_account"
                    } else {
                        "select_account"
                    },
                ),
            ]);
        }
        if matches!(app, AppRegistration::Google { .. }) {
            url.query_pairs_mut().append_pair("access_type", "offline");
        }
        Ok(Self {
            client_secret: None,
            app,
            access,
            listener,
            listener_v6,
            url,
            redirect,
            state,
            nonce,
            verifier,
            client: http_client()?,
        })
    }
    pub fn with_client_secret(mut self, secret: Option<SecretString>) -> Self {
        self.client_secret = secret;
        self
    }
    /// Pass directly to the browser; never log or persist this URL.
    pub fn authorization_url(&self) -> &Url {
        &self.url
    }
    pub async fn finish(self) -> Result<(Identity, Credentials)> {
        tokio::time::timeout(SIGN_IN_TIMEOUT, self.finish_inner())
            .await
            .context("sign-in timed out; try connecting again")?
    }
    async fn accept_callback(
        &self,
    ) -> std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)> {
        match &self.listener_v6 {
            Some(v6) => tokio::select! {
                res = self.listener.accept() => res,
                res = v6.accept() => res,
            },
            None => self.listener.accept().await,
        }
    }
    async fn finish_inner(self) -> Result<(Identity, Credentials)> {
        let code = loop {
            let (mut socket, _) = self.accept_callback().await?;
            let request = tokio::time::timeout(Duration::from_secs(3), async {
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = socket.read(&mut buf).await?;
                    if n == 0 || request.len() + n > 32768 {
                        bail!("invalid callback");
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                Ok::<_, anyhow::Error>(String::from_utf8(request)?)
            })
            .await;
            let request = request.ok().and_then(Result::ok);
            let outcome = request
                .as_deref()
                .and_then(|r| parse_callback(r, &self.redirect, self.state.secret()));
            let page = match (&self.app, &outcome) {
                (_, None) => callback_page::Page::Invalid,
                (_, Some(Err(_))) => callback_page::Page::Incomplete,
                (AppRegistration::Dropbox { .. }, Some(Ok(_))) => callback_page::Page::Continue,
                (_, Some(Ok(_))) => callback_page::Page::SelectDrive,
            };
            let reply = page.response(request.as_deref().unwrap_or_default());
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                socket.write_all(reply.as_bytes()).await?;
                socket.shutdown().await
            })
            .await;
            if let Some(outcome) = outcome {
                break outcome?;
            }
        };
        let mut form = vec![
            ("client_id", self.app.client_id()),
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect.as_str()),
            ("code_verifier", self.verifier.secret()),
        ];
        if !matches!(self.app, AppRegistration::Dropbox { .. }) {
            form.push(("scope", self.app.scopes(self.access)?));
        }
        if let Some(secret) = &self.client_secret {
            form.push(("client_secret", secret.expose_secret()));
        }
        let reply: TokenReply = bounded_json(
            self.client
                .post(self.app.endpoint("token")?)
                .form(&form)
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("sign-in token endpoint unavailable"))?,
        )
        .await?;
        if matches!(self.app, AppRegistration::Dropbox { .. }) {
            let identity =
                dropbox::identity_at(&self.client, &reply.access_token, dropbox::ACCOUNT_URL)
                    .await?;
            let credentials = credentials_for(&self.app, reply, None, self.access)?;
            return Ok((identity, credentials));
        }
        if matches!(self.app, AppRegistration::Google { .. }) {
            let identity =
                google::login_identity(&self.client, &reply, self.app.client_id(), &self.nonce)
                    .await?;
            let mut credentials = credentials_for(&self.app, reply, None, self.access)?;
            credentials.client_secret = self.client_secret.map(|s| s.expose_secret().to_owned());
            return Ok((identity, credentials));
        }
        let raw = reply
            .id_token
            .as_deref()
            .context("Microsoft did not provide an identity token")?;
        // Unverified tenant is only a routing hint. Accept it only after signature,
        // issuer, audience, expiry and nonce validation below.
        let payload = raw.split('.').nth(1).context("invalid identity token")?;
        let hint: MicrosoftClaims = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(payload)
                .map_err(|_| anyhow::anyhow!("invalid identity token"))?,
        )
        .map_err(|_| anyhow::anyhow!("identity token missing tenant"))?;
        let tenant = uuid::Uuid::parse_str(&hint.tid)
            .context("invalid identity tenant")?
            .to_string();
        if uuid::Uuid::parse_str(self.app.authority()).is_ok()
            && !tenant.eq_ignore_ascii_case(self.app.authority())
        {
            bail!("signed-in tenant does not match the selected tenant");
        }
        let keys: CoreJsonWebKeySet = bounded_json(
            self.client
                .get("https://login.microsoftonline.com/common/discovery/v2.0/keys")
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("identity keys unavailable"))?,
        )
        .await?;
        let (subject, username) =
            verify_id_token(raw, &tenant, self.app.client_id(), &self.nonce, keys)?;
        let user = graph_identity(&self.client, &reply.access_token).await?;
        let identity = Identity {
            tenant_id: tenant,
            subject,
            username: if user.user_principal_name.is_empty() {
                username
            } else {
                user.user_principal_name
            },
            graph_user_id: user.id,
            display_name: user.display_name,
        };
        let credentials = credentials_for(&self.app, reply, None, self.access)?;
        Ok((identity, credentials))
    }
}
fn verify_id_token(
    raw: &str,
    tenant: &str,
    client_id: &str,
    nonce: &Nonce,
    keys: CoreJsonWebKeySet,
) -> Result<(String, String)> {
    let verifier = CoreIdTokenVerifier::new_public_client(
        ClientId::new(client_id.to_owned()),
        IssuerUrl::new(format!("https://login.microsoftonline.com/{tenant}/v2.0"))?,
        keys,
    )
    .set_allowed_algs([CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256]);
    let token: MicrosoftIdToken = raw
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid identity token"))?;
    let claims = token
        .claims(&verifier, nonce)
        .map_err(|_| anyhow::anyhow!("Microsoft identity verification failed"))?;
    if claims.additional_claims().tid != tenant {
        bail!("Microsoft identity tenant mismatch");
    }
    Ok((
        claims.subject().as_str().to_owned(),
        claims.additional_claims().preferred_username.clone(),
    ))
}
fn parse_callback(request: &str, redirect: &Url, state: &str) -> Option<Result<String>> {
    let mut lines = request.lines();
    let line = lines.next()?;
    let mut fields = line.split_whitespace();
    if fields.next() != Some("GET") {
        return None;
    }
    let target = fields.next()?;
    if !target.starts_with("/?") {
        return None;
    }
    let host = lines.find_map(|l| {
        l.split_once(':')
            .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
            .map(|(_, v)| v.trim())
    })?;
    if host != format!("{}:{}", redirect.host_str()?, redirect.port()?) {
        return None;
    }
    let parsed = redirect.join(target).ok()?;
    let pairs: Vec<_> = parsed.query_pairs().collect();
    let values = |key: &str| {
        pairs
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_ref())
            .collect::<Vec<_>>()
    };
    let states = values("state");
    if states.len() != 1 || !constant_time_eq(states[0].as_bytes(), state.as_bytes()) {
        return None;
    }
    if !values("error").is_empty() {
        return Some(Err(anyhow::anyhow!("Sign-in was cancelled or denied")));
    }
    let codes = values("code");
    if codes.len() != 1 || codes[0].is_empty() {
        return None;
    }
    Some(Ok(codes[0].to_owned()))
}
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.ct_eq(b).into()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphUser {
    id: String,
    #[serde(default)]
    user_principal_name: String,
    #[serde(default)]
    display_name: String,
}
async fn graph_identity(client: &Client, token: &str) -> Result<GraphUser> {
    graph_identity_at(
        client,
        token,
        "https://graph.microsoft.com/v1.0/me?$select=id,displayName,userPrincipalName",
    )
    .await
}
async fn graph_identity_at(client: &Client, token: &str, endpoint: &str) -> Result<GraphUser> {
    bounded_json(
        client
            .get(endpoint)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| anyhow::Error::from(ProviderError::Unavailable))?,
    )
    .await
}
#[cfg(test)]
fn credentials(
    reply: TokenReply,
    previous: Option<&Credentials>,
    access: AccessMode,
) -> Result<Credentials> {
    credentials_for(
        &AppRegistration::Microsoft {
            client_id: String::new(),
            authority: String::new(),
        },
        reply,
        previous,
        access,
    )
}
fn credentials_for(
    app: &AppRegistration,
    reply: TokenReply,
    previous: Option<&Credentials>,
    access: AccessMode,
) -> Result<Credentials> {
    if !reply.token_type.eq_ignore_ascii_case("bearer") || reply.access_token.is_empty() {
        bail!("invalid authentication token type");
    }
    app.validate_grant(access, reply.scope.as_deref())?;
    if previous.is_some_and(|previous| previous.access != access) {
        bail!("permission changes require a new browser sign-in");
    }
    Ok(Credentials {
        access_token: reply.access_token,
        refresh_token: reply
            .refresh_token
            .or_else(|| previous.map(|p| p.refresh_token.clone()))
            .filter(|t| !t.is_empty())
            .context("provider did not grant offline access")?,
        expires_at: now().saturating_add(reply.expires_in),
        access,
        provider: Some(app.provider_id().into()),
        client_secret: previous.and_then(|p| p.client_secret.clone()),
    })
}
pub async fn saved_client_secret(
    vault: &dyn CredentialVault,
    key: &str,
) -> Result<Option<SecretString>> {
    let stored = load_raw_secret(vault, key).await?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    use secrecy::ExposeSecret;
    let credentials: Credentials = serde_json::from_str(stored.expose_secret())
        .map_err(|_| anyhow::anyhow!("invalid Cirrove credential"))?;
    Ok(credentials.client_secret.map(SecretString::from))
}
pub async fn save_credentials(
    vault: &dyn CredentialVault,
    key: &str,
    credentials: &Credentials,
) -> Result<()> {
    let encoded = SecretString::from(serde_json::to_string(credentials)?);
    save_raw_secret(vault, key, encoded).await
}

pub async fn load_raw_secret(
    vault: &dyn CredentialVault,
    key: &str,
) -> Result<Option<SecretString>> {
    tokio::time::timeout(Duration::from_secs(30), vault.load(key))
        .await
        .context("desktop keyring operation timed out")?
}

pub async fn save_raw_secret(
    vault: &dyn CredentialVault,
    key: &str,
    encoded: SecretString,
) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), vault.save(key, encoded))
        .await
        .context("desktop keyring operation timed out")?
}

/// A single instance is shared by every drive and content operation for an account.
/// A process-wide account-owner lock is held by the daemon (see service accounts).
pub struct TokenBroker {
    app: AppRegistration,
    token_url: String,
    identity_url: String,
    identity: Identity,
    key: String,
    vault: Arc<dyn CredentialVault>,
    client: Client,
    gate: Mutex<()>,
    memory: Mutex<Option<Credentials>>,
    require_write_access: bool,
}
impl TokenBroker {
    pub fn new(
        app: AppRegistration,
        identity: Identity,
        key: String,
        vault: Arc<dyn CredentialVault>,
    ) -> Result<Self> {
        app.validate()?;
        Ok(Self {
            token_url: app.endpoint("token")?,
            identity_url: match app {
                AppRegistration::Microsoft { .. } => {
                    "https://graph.microsoft.com/v1.0/me?$select=id,displayName,userPrincipalName"
                }
                AppRegistration::Google { .. } => {
                    "https://openidconnect.googleapis.com/v1/userinfo"
                }
                AppRegistration::Dropbox { .. } => dropbox::ACCOUNT_URL,
                AppRegistration::ICloud => bail!("iCloud does not use OAuth tokens"),
                AppRegistration::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
                AppRegistration::Nextcloud { .. } => bail!("Nextcloud does not use OAuth tokens"),
            }
            .into(),
            app,
            identity,
            key,
            vault,
            client: http_client()?,
            gate: Mutex::new(()),
            memory: Mutex::new(None),
            require_write_access: false,
        })
    }
    /// Require a saved write grant before returning a bearer for a write adapter.
    pub fn require_write_access(mut self) -> Self {
        self.require_write_access = true;
        self
    }

    pub async fn invalidate(&self, rejected: &SecretString) {
        if let Some(c) = self.memory.lock().await.as_mut() {
            // A delayed 401 for the old token must not invalidate a newer grant.
            if constant_time_eq(
                c.access_token.as_bytes(),
                rejected.expose_secret().as_bytes(),
            ) {
                c.expires_at = 0;
            }
        }
    }
    async fn token(&self) -> Result<SecretString> {
        let _guard = self.gate.lock().await;
        let mut state = self.memory.lock().await;
        if state.is_none() {
            let encoded = self
                .vault
                .load(&self.key)
                .await
                // A failed lookup cannot establish that the grant is missing.
                // Keep memory empty so the next attempt consults the vault again.
                .map_err(|_| ProviderError::Unavailable)?
                .ok_or(ProviderError::Authentication)?;
            *state = Some(
                serde_json::from_str(encoded.expose_secret())
                    .map_err(|_| anyhow::anyhow!("invalid Cirrove credential"))?,
            );
        }
        let previous = state.as_ref().context("credential unavailable")?;
        if previous.provider.as_deref().unwrap_or("onedrive") != self.app.provider_id() {
            bail!("credential belongs to a different provider");
        }
        if self.require_write_access && previous.access != AccessMode::ReadWrite {
            bail!("credential has read-only access; sign in again to allow changes");
        }
        if previous.expires_at > now().saturating_add(90) {
            return Ok(previous.access_token());
        }
        let mut form = vec![
            ("client_id", self.app.client_id()),
            ("grant_type", "refresh_token"),
            ("refresh_token", previous.refresh_token.as_str()),
        ];
        // Omit scope to retain the Dropbox grant as issued. Asking for the new
        // sharing scopes during refresh would reject older four-scope grants.
        if !matches!(self.app, AppRegistration::Dropbox { .. }) {
            form.push(("scope", self.app.scopes(previous.access)?));
        }
        if let Some(secret) = &previous.client_secret {
            form.push(("client_secret", secret.as_str()));
        }
        let response = self
            .client
            .post(&self.token_url)
            .form(&form)
            .send()
            .await
            .map_err(|_| anyhow::Error::from(ProviderError::Unavailable))?;
        let reply: TokenReply = bounded_json(response).await?;
        match self.app {
            AppRegistration::Microsoft { .. } => {
                let user = graph_identity_at(&self.client, &reply.access_token, &self.identity_url)
                    .await?;
                if user.id != self.identity.graph_user_id {
                    bail!("refreshed token belongs to a different Microsoft account");
                }
            }
            AppRegistration::Google { .. } => {
                let subject =
                    google::subject_at(&self.client, &reply.access_token, &self.identity_url)
                        .await?;
                if subject != self.identity.subject {
                    bail!("refreshed token belongs to a different Google account");
                }
            }
            AppRegistration::Dropbox { .. } => {
                let identity =
                    dropbox::identity_at(&self.client, &reply.access_token, &self.identity_url)
                        .await?;
                if identity.subject != self.identity.subject
                    || identity.tenant_id != self.identity.tenant_id
                {
                    bail!("refreshed token belongs to a different Dropbox account or namespace");
                }
            }
            AppRegistration::ICloud => bail!("iCloud does not use OAuth tokens"),
            AppRegistration::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
            AppRegistration::Nextcloud { .. } => bail!("Nextcloud does not use OAuth tokens"),
        }
        let next = credentials_for(&self.app, reply, Some(previous), previous.access)?;
        // Persist rotation before using the new token; a keyring failure is visible.
        save_credentials(self.vault.as_ref(), &self.key, &next).await?;
        let token = next.access_token();
        *state = Some(next);
        tracing::info!("authorization refreshed and saved");
        Ok(token)
    }
}
#[async_trait]
impl TokenSource for TokenBroker {
    async fn access_token(&self) -> std::result::Result<SecretString, ProviderError> {
        tokio::time::timeout(Duration::from_secs(40), self.token())
            .await
            .map_err(|_| ProviderError::Unavailable)?
            .map_err(|e| {
                e.downcast::<ProviderError>()
                    .unwrap_or(ProviderError::Authentication)
            })
    }
    async fn invalidate(&self, rejected: &SecretString) {
        TokenBroker::invalidate(self, rejected).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn plugin_registration_is_bounded_and_cannot_shadow_builtins() {
        let registration = |id: &str, name: &str, value: &str| {
            serde_json::from_value::<AppRegistration>(serde_json::json!({
                "provider":"plugin", "provider_id":id, "display_name":name, "config":{"region":value}
            })).unwrap()
        };
        let id = "ext.vendor.storage";
        let valid = registration(id, "Storage", "eu");
        valid.validate().unwrap();
        assert_eq!(valid.provider_id(), id);
        for bad in ["onedrive", "ext.bad-.name", "ext.vendor.Upper", "ext.a.b.c"] {
            assert!(registration(bad, "Storage", "eu").validate().is_err());
        }
        for name in [" ", "bad\nname", &"x".repeat(257)] {
            assert!(registration(id, name, "eu").validate().is_err());
        }
        for value in ["bad\0value", &"x".repeat(4097)] {
            assert!(registration(id, "Storage", value).validate().is_err());
        }
    }

    #[test]
    fn callback_requires_bound_host_single_matching_state_and_code() {
        let url = Url::parse("http://localhost:1234/").unwrap();
        let good = "GET /?code=hello&state=expected HTTP/1.1\r\nHost: localhost:1234\r\n\r\n";
        assert_eq!(
            parse_callback(good, &url, "expected").unwrap().unwrap(),
            "hello"
        );
        for bad in [
            good.replace("expected", "wrong"),
            good.replace("state=expected", "state=expected&state=expected"),
            good.replace("localhost:1234", "evil.example"),
            good.replace("GET", "POST"),
        ] {
            assert!(parse_callback(&bad, &url, "expected").is_none());
        }
    }
    #[test]
    fn google_callback_requires_its_exact_loopback_host_and_port() {
        let url = Url::parse("http://127.0.0.1:1234/").unwrap();
        let good = "GET /?code=hello&state=expected HTTP/1.1\r\nHost: 127.0.0.1:1234\r\n\r\n";
        assert_eq!(
            parse_callback(good, &url, "expected").unwrap().unwrap(),
            "hello"
        );
        for bad in [
            good.replace("127.0.0.1:1234", "localhost:1234"),
            good.replace("127.0.0.1:1234", "127.0.0.1:1235"),
            good.replace("127.0.0.1:1234", "127.0.0.2:1234"),
            good.replace("expected", "wrong"),
            good.replace("state=expected", "state=expected&state=expected"),
            good.replace("code=hello", "code=hello&code=second"),
        ] {
            assert!(parse_callback(&bad, &url, "expected").is_none());
        }
    }
    #[tokio::test]
    async fn authorization_requests_pkce_nonce_read_only_scopes_and_account_picker() {
        let pending = PendingLogin::new(AppRegistration::Microsoft {
            client_id: uuid::Uuid::new_v4().to_string(),
            authority: "common".into(),
        })
        .await
        .unwrap();
        let pairs: HashMap<_, _> = pending.authorization_url().query_pairs().collect();
        assert_eq!(pairs["code_challenge_method"], "S256");
        assert_eq!(pairs["prompt"], "select_account");
        assert!(!pairs["scope"].contains("Write"));
        assert!(!pairs["nonce"].is_empty());
    }
    #[tokio::test]
    async fn write_consent_is_explicit_and_validates_granted_permissions() {
        let pending = PendingLogin::with_access(
            AppRegistration::Microsoft {
                client_id: uuid::Uuid::new_v4().to_string(),
                authority: "common".into(),
            },
            AccessMode::ReadWrite,
        )
        .await
        .unwrap();
        let pairs: HashMap<_, _> = pending.authorization_url().query_pairs().collect();
        assert_eq!(pairs["scope"], WRITE_SCOPES);
        assert_eq!(pairs["prompt"], "select_account");
        assert!(
            AccessMode::ReadWrite
                .validate_grant(Some("User.Read Files.Read.All"))
                .is_err()
        );
        assert!(
            AccessMode::ReadWrite
                .validate_grant(Some("User.Read Files.ReadWrite.All"))
                .is_ok()
        );
        assert!(
            AccessMode::ReadWrite
                .validate_grant(Some(WRITE_SCOPES))
                .is_ok()
        );
        assert!(
            AccessMode::ReadOnly
                .validate_grant(Some("User.Read Files.ReadWrite.All"))
                .is_ok()
        );
        assert!(
            AccessMode::ReadWrite
                .validate_grant(Some("User.Read Files.ReadWrite"))
                .is_err()
        );
        assert!(
            AccessMode::ReadWrite
                .validate_grant(Some("User.Read https://evil.invalid/Files.ReadWrite.All"))
                .is_err()
        );
    }
    #[test]
    fn old_credentials_default_to_read_only_and_refresh_cannot_upgrade_them() {
        let old: Credentials = serde_json::from_str(
            r#"{"access_token":"synthetic","refresh_token":"synthetic","expires_at":0}"#,
        )
        .unwrap();
        assert_eq!(old.access, AccessMode::ReadOnly);
        let reply = || {
            serde_json::from_str::<TokenReply>(r#"{"access_token":"synthetic-next","expires_in":3600,"token_type":"Bearer","scope":"User.Read Files.ReadWrite.All"}"#).unwrap()
        };
        assert!(credentials(reply(), Some(&old), AccessMode::ReadWrite).is_err());
        // A server may return a previously granted superset. Local opt-in remains unchanged.
        let next = credentials(reply(), Some(&old), AccessMode::ReadOnly).unwrap();
        assert_eq!(next.access, AccessMode::ReadOnly);
        assert!(!next.access.scopes().contains("Write"));
    }
    #[test]
    fn app_registration_does_not_accept_arbitrary_authority_urls() {
        let app = AppRegistration::Microsoft {
            client_id: uuid::Uuid::new_v4().to_string(),
            authority: "https://evil.example".into(),
        };
        assert!(app.validate().is_err());
    }
    #[test]
    fn microsoft_identity_requires_signature_issuer_audience_nonce_and_expiry() {
        use openidconnect::{
            Audience, IdTokenClaims, PrivateSigningKey, StandardClaims, SubjectIdentifier,
            core::CoreRsaPrivateSigningKey,
        };
        let key = CoreRsaPrivateSigningKey::from_pem(
            include_str!("../tests/fixtures/synthetic-rsa.pem"),
            None,
        )
        .unwrap();
        let keys = CoreJsonWebKeySet::new(vec![key.as_verification_key()]);
        let tenant = "00000000-0000-4000-8000-000000000001";
        let client = "00000000-0000-4000-8000-000000000002";
        let nonce = Nonce::new("synthetic-nonce".into());
        let signed = |issuer: String,
                      audience: &str,
                      nonce: Nonce,
                      expires: chrono::DateTime<chrono::Utc>| {
            MicrosoftIdToken::new(
                IdTokenClaims::new(
                    IssuerUrl::new(issuer).unwrap(),
                    vec![Audience::new(audience.into())],
                    expires,
                    chrono::Utc::now(),
                    StandardClaims::new(SubjectIdentifier::new("synthetic-subject".into())),
                    MicrosoftClaims {
                        tid: tenant.into(),
                        preferred_username: "fixture@example.invalid".into(),
                    },
                )
                .set_nonce(Some(nonce)),
                &key,
                CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
                None,
                None,
            )
            .unwrap()
            .to_string()
        };
        let issuer = format!("https://login.microsoftonline.com/{tenant}/v2.0");
        let future = chrono::Utc::now() + chrono::Duration::minutes(5);
        let good = signed(issuer.clone(), client, nonce.clone(), future);
        assert_eq!(
            verify_id_token(&good, tenant, client, &nonce, keys.clone())
                .unwrap()
                .0,
            "synthetic-subject"
        );
        for bad in [
            signed("https://evil.example".into(), client, nonce.clone(), future),
            signed(issuer.clone(), "other-client", nonce.clone(), future),
            signed(issuer.clone(), client, Nonce::new("wrong".into()), future),
            signed(
                issuer,
                client,
                nonce.clone(),
                chrono::Utc::now() - chrono::Duration::minutes(5),
            ),
        ] {
            assert!(verify_id_token(&bad, tenant, client, &nonce, keys.clone()).is_err());
        }
        let mut parts: Vec<_> = good.split('.').map(str::to_owned).collect();
        parts[1] = URL_SAFE_NO_PAD.encode(br#"{"sub":"attacker"}"#);
        assert!(verify_id_token(&parts.join("."), tenant, client, &nonce, keys).is_err());
    }
    #[derive(Default)]
    pub(super) struct MemoryVault {
        value: Mutex<Option<SecretString>>,
        fail_load: std::sync::atomic::AtomicBool,
        fail_save: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl CredentialVault for MemoryVault {
        async fn load(&self, _: &str) -> Result<Option<SecretString>> {
            if self.fail_load.load(std::sync::atomic::Ordering::SeqCst) {
                bail!("synthetic keyring unavailable");
            }
            Ok(self.value.lock().await.clone())
        }
        async fn save(&self, _: &str, value: SecretString) -> Result<()> {
            if self.fail_save.load(std::sync::atomic::Ordering::SeqCst) {
                bail!("synthetic keyring unavailable");
            }
            *self.value.lock().await = Some(value);
            Ok(())
        }
        async fn remove(&self, _: &str) -> Result<()> {
            *self.value.lock().await = None;
            Ok(())
        }
    }
    async fn broker_fixture(
        access: AccessMode,
    ) -> (
        Arc<TokenBroker>,
        Arc<MemoryVault>,
        Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        broker_fixture_for(access, false, false).await
    }
    async fn broker_fixture_for(
        access: AccessMode,
        google: bool,
        google_secret: bool,
    ) -> (
        Arc<TokenBroker>,
        Arc<MemoryVault>,
        Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let count = count.clone();
                tokio::spawn(async move {
                    let mut bytes = vec![];
                    let mut chunk = [0u8; 1024];
                    loop {
                        let read = socket.read(&mut chunk).await.unwrap();
                        if read == 0 {
                            return;
                        }
                        bytes.extend_from_slice(&chunk[..read]);
                        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            let headers = String::from_utf8_lossy(&bytes[..end]);
                            let length = headers
                                .lines()
                                .find_map(|line| {
                                    let (name, value) = line.split_once(':')?;
                                    name.eq_ignore_ascii_case("content-length")
                                        .then(|| value.trim().parse::<usize>().unwrap())
                                })
                                .unwrap_or(0);
                            if bytes.len() >= end + 4 + length {
                                break;
                            }
                        }
                        assert!(bytes.len() < 16384);
                    }
                    let request = String::from_utf8_lossy(&bytes);
                    let body = if request.starts_with("POST /token ") {
                        let form: HashMap<_, _> = url::form_urlencoded::parse(
                            request.split_once("\r\n\r\n").unwrap().1.as_bytes(),
                        )
                        .collect();
                        assert_eq!(
                            form["scope"],
                            if google {
                                google::SCOPES
                            } else {
                                access.scopes()
                            }
                        );
                        if google {
                            assert_eq!(
                                form.get("client_secret").map(|value| value.as_ref()),
                                google_secret.then_some("synthetic-client-secret")
                            );
                        }
                        count.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        r#"{"token_type":"Bearer","access_token":"synthetic-fresh","refresh_token":"synthetic-rotated","expires_in":3600}"#
                    } else if google {
                        r#"{"sub":"synthetic-user"}"#
                    } else {
                        r#"{"id":"synthetic-user","displayName":"Synthetic","userPrincipalName":"fixture@example.invalid"}"#
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        let vault = Arc::new(MemoryVault::default());
        vault
            .save(
                "key",
                SecretString::from(
                    serde_json::to_string(&Credentials {
                        access_token: "synthetic-expired".into(),
                        refresh_token: "synthetic-old-refresh".into(),
                        expires_at: 0,
                        access,
                        provider: google.then(|| "googledrive".into()),
                        client_secret: (google && google_secret)
                            .then(|| "synthetic-client-secret".into()),
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        let mut broker = TokenBroker::new(
            if google {
                AppRegistration::Google {
                    client_id: "123-example.apps.googleusercontent.com".into(),
                }
            } else {
                AppRegistration::Microsoft {
                    client_id: uuid::Uuid::new_v4().to_string(),
                    authority: "common".into(),
                }
            },
            Identity {
                tenant_id: uuid::Uuid::new_v4().to_string(),
                subject: if google { "synthetic-user" } else { "subject" }.into(),
                username: "fixture@example.invalid".into(),
                graph_user_id: "synthetic-user".into(),
                display_name: "Synthetic".into(),
            },
            "key".into(),
            vault.clone(),
        )
        .unwrap();
        broker.token_url = format!("{base}/token");
        broker.identity_url = format!("{base}/me");
        (Arc::new(broker), vault, requests, server)
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn simultaneous_expiry_rotates_once_and_stale_401_cannot_expire_new_token() {
        use std::sync::atomic::Ordering;
        let (broker, vault, requests, server) = broker_fixture(AccessMode::ReadOnly).await;
        let mut jobs = tokio::task::JoinSet::new();
        for _ in 0..32 {
            let broker = broker.clone();
            jobs.spawn(async move { broker.access_token().await.unwrap() });
        }
        while let Some(result) = jobs.join_next().await {
            assert_eq!(result.unwrap().expose_secret(), "synthetic-fresh");
        }
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        let stored = vault.load("key").await.unwrap().unwrap();
        let decoded: Credentials = serde_json::from_str(stored.expose_secret()).unwrap();
        assert_eq!(decoded.refresh_token, "synthetic-rotated");
        broker
            .invalidate(&SecretString::from("synthetic-expired"))
            .await;
        broker.access_token().await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        server.abort();
        let _ = server.await;
    }
    #[tokio::test]
    async fn unavailable_keyring_retries_without_requesting_another_sign_in() {
        use std::sync::atomic::Ordering;
        let (broker, vault, requests, server) = broker_fixture(AccessMode::ReadOnly).await;
        vault.fail_load.store(true, Ordering::SeqCst);
        assert!(matches!(
            broker.access_token().await,
            Err(ProviderError::Unavailable)
        ));
        assert_eq!(requests.load(Ordering::SeqCst), 0);
        vault.fail_load.store(false, Ordering::SeqCst);
        assert!(broker.access_token().await.is_ok());
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn missing_keyring_entry_still_requires_sign_in() {
        use std::sync::atomic::Ordering;
        let (broker, vault, requests, server) = broker_fixture(AccessMode::ReadOnly).await;
        vault.remove("key").await.unwrap();
        assert!(matches!(
            broker.access_token().await,
            Err(ProviderError::Authentication)
        ));
        assert_eq!(requests.load(Ordering::SeqCst), 0);
        server.abort();
    }

    #[tokio::test]
    async fn credentials_are_not_used_when_rotation_cannot_be_persisted() {
        let (broker, vault, _, server) = broker_fixture(AccessMode::ReadOnly).await;
        vault
            .fail_save
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(broker.access_token().await.is_err());
        let stored = vault.load("key").await.unwrap().unwrap();
        let decoded: Credentials = serde_json::from_str(stored.expose_secret()).unwrap();
        assert_eq!(decoded.refresh_token, "synthetic-old-refresh");
        server.abort();
        let _ = server.await;
    }
    #[tokio::test]
    async fn explicitly_granted_write_scope_survives_refresh_and_keyring_roundtrip() {
        let (broker, vault, requests, server) = broker_fixture(AccessMode::ReadWrite).await;
        assert_eq!(
            broker.access_token().await.unwrap().expose_secret(),
            "synthetic-fresh"
        );
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
        let stored = vault.load("key").await.unwrap().unwrap();
        let decoded: Credentials = serde_json::from_str(stored.expose_secret()).unwrap();
        assert_eq!(decoded.access, AccessMode::ReadWrite);
        server.abort();
        let _ = server.await;
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn google_refresh_shares_rotation_stale_401_and_keyring_guards() {
        use std::sync::atomic::Ordering;
        let (broker, vault, requests, server) =
            broker_fixture_for(AccessMode::ReadOnly, true, true).await;
        let mut jobs = tokio::task::JoinSet::new();
        for _ in 0..16 {
            let broker = broker.clone();
            jobs.spawn(async move { broker.access_token().await.unwrap() });
        }
        while let Some(result) = jobs.join_next().await {
            assert_eq!(result.unwrap().expose_secret(), "synthetic-fresh");
        }
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        let stored: Credentials =
            serde_json::from_str(vault.load("key").await.unwrap().unwrap().expose_secret())
                .unwrap();
        assert_eq!(stored.provider.as_deref(), Some("googledrive"));
        assert_eq!(
            stored.client_secret.as_deref(),
            Some("synthetic-client-secret")
        );
        broker
            .invalidate(&SecretString::from("synthetic-expired"))
            .await;
        assert!(broker.access_token().await.is_ok());
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        broker
            .invalidate(&SecretString::from("synthetic-fresh"))
            .await;
        vault.fail_save.store(true, Ordering::SeqCst);
        assert!(
            broker.access_token().await.is_err(),
            "failed rotation must not become usable"
        );
        server.abort();
    }
    #[tokio::test]
    async fn google_public_desktop_client_refreshes_without_a_client_secret() {
        let (broker, vault, requests, server) =
            broker_fixture_for(AccessMode::ReadOnly, true, false).await;
        assert_eq!(
            broker.access_token().await.unwrap().expose_secret(),
            "synthetic-fresh"
        );
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
        let stored: Credentials =
            serde_json::from_str(vault.load("key").await.unwrap().unwrap().expose_secret())
                .unwrap();
        assert_eq!(stored.provider.as_deref(), Some("googledrive"));
        assert!(stored.client_secret.is_none());
        server.abort();
    }
    #[tokio::test]
    async fn google_refresh_rejects_a_different_subject_and_foreign_credentials() {
        let (broker, vault, _, server) = broker_fixture_for(AccessMode::ReadOnly, true, true).await;
        let mut broker = Arc::try_unwrap(broker).ok().unwrap();
        broker.identity.subject = "another-user".into();
        assert!(broker.access_token().await.is_err());
        let stored = vault.load("key").await.unwrap().unwrap();
        assert!(stored.expose_secret().contains("synthetic-expired"));
        let (microsoft, _, _, ms_server) = broker_fixture(AccessMode::ReadOnly).await;
        let mut microsoft = Arc::try_unwrap(microsoft).ok().unwrap();
        microsoft.vault = vault;
        assert!(microsoft.access_token().await.is_err());
        server.abort();
        ms_server.abort();
    }
    #[tokio::test(start_paused = true)]
    async fn callback_listener_stays_open_past_ten_minutes_and_accepts_ipv6_localhost() {
        let pending = PendingLogin::new(AppRegistration::Microsoft {
            client_id: uuid::Uuid::new_v4().to_string(),
            authority: "consumers".into(),
        })
        .await
        .unwrap();
        let port = pending.redirect.port().unwrap();
        let state = pending.state.secret().to_owned();
        let login = tokio::spawn(async move { pending.finish().await });
        tokio::task::yield_now().await;

        // Interactive sign-in with password managers and 2FA can exceed 10 minutes;
        // at 20 minutes the callback port must still serve the Cirrove HTML page.
        tokio::time::advance(Duration::from_secs(1200)).await;
        tokio::task::yield_now().await;
        assert!(
            !login.is_finished(),
            "sign-in callback listener closed prematurely before 30 minutes"
        );

        let ipv6_available = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0))
            .await
            .is_ok();
        let mut stream = if ipv6_available {
            tokio::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port))
                .await
                .expect("localhost callback must accept IPv6 [::1] connections")
        } else {
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap()
        };
        let req = format!(
            "GET /?error=access_denied&state={state} HTTP/1.1\r\nHost: localhost:{port}\r\nAccept-Language: de-DE\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(reply.contains("<h1>Anmeldung nicht abgeschlossen</h1>"));
        let Err(err) = login.await.unwrap() else {
            panic!("expected cancelled sign-in error");
        };
        let err = err.to_string();
        assert!(
            err.contains("Sign-in was cancelled or denied"),
            "unexpected login error: {err}"
        );

        // Past 30 minutes without a browser callback, sign-in still times out cleanly.
        let expiring = PendingLogin::new(AppRegistration::Microsoft {
            client_id: uuid::Uuid::new_v4().to_string(),
            authority: "consumers".into(),
        })
        .await
        .unwrap();
        let expiring_login = tokio::spawn(async move { expiring.finish().await });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(1801)).await;
        let Err(timeout_err) = expiring_login.await.unwrap() else {
            panic!("expected sign-in timeout after 30 minutes");
        };
        let timeout_err = format!("{timeout_err:#}");
        assert!(timeout_err.contains("sign-in timed out; try connecting again"));
    }
}
