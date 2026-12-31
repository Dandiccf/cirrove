//! External account enrollment and per-account subprocess startup.
use super::*;
use anyhow::ensure;
use cirrove_plugin_host::{
    PluginAccount, RegistryEntry, RemotePluginProvider, SandboxPolicy, TrustedPlugin, registry,
};
use cirrove_plugin_protocol::{
    PluginAuthSpec, PluginCollectionChoice, PluginManifest, SealedPluginSecrets,
    VerifiedPluginAccount, is_valid_plugin_id,
};
use secrecy::ExposeSecret;
use std::collections::BTreeMap;

pub fn installed(state: &Path) -> Result<Vec<TrustedPlugin>> {
    installed_with_system_dir(state, None)
}

fn system_plugins(system_dir: Option<&Path>) -> Result<Vec<TrustedPlugin>> {
    match system_dir {
        Some(dir) => registry::discover_for_test(dir),
        None => registry::discover_system(),
    }
}

/// A directory override is for synthetic, user-owned system bundles in tests only.
pub fn installed_with_system_dir(
    state: &Path,
    system_dir: Option<&Path>,
) -> Result<Vec<TrustedPlugin>> {
    private_dir(state)?;
    let mut plugins = system_plugins(system_dir)?;
    for entry in registry::load_registry(state)? {
        ensure!(
            !plugins
                .iter()
                .any(|p| p.entry().provider_id == entry.provider_id),
            "duplicate user and system plugin"
        );
        plugins.push(TrustedPlugin::from_entry(entry)?);
    }
    plugins.sort_by(|a, b| a.entry().provider_id.cmp(&b.entry().provider_id));
    Ok(plugins)
}

pub fn discover_healthy(state: &Path) -> Vec<TrustedPlugin> {
    discover_healthy_with_system_dir(state, None)
}

/// Use the same identity and pin checks as launch. A failed claim still
/// reserves its ID, so a second bundle cannot silently take its place.
pub fn discover_healthy_with_system_dir(
    state: &Path,
    system_dir: Option<&Path>,
) -> Vec<TrustedPlugin> {
    inventory(state, system_dir, None)
        .unwrap_or_default()
        .into_values()
        .filter_map(Result::ok)
        .collect()
}

const SYSTEM_DIR: &str = "/usr/lib/cirrove/plugins";

// The strict registry loader rejects duplicate IDs and malformed records as
// a group. For read-only discovery, keep each claim (including bad pins) and
// quarantine duplicate IDs before returning anything to the caller.
fn user_claims(state: &Path) -> Result<Vec<(String, Option<RegistryEntry>)>> {
    use std::io::Read;
    if let Ok(entries) = registry::load_registry(state) {
        return Ok(entries
            .into_iter()
            .map(|e| (e.provider_id.clone(), Some(e)))
            .collect());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state.join("plugins.json"))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == std::fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0
            && meta.len() <= 4 * 1024 * 1024,
        "registry is not private or exceeds limit"
    );
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Claim {
        Entry(RegistryEntry),
        Broken { provider_id: String },
        Other(serde::de::IgnoredAny),
    }
    let claims: Vec<Claim> = serde_json::from_reader(file.take(4 * 1024 * 1024))
        .map_err(|_| anyhow::anyhow!("invalid plugin registry"))?;
    Ok(claims
        .into_iter()
        .filter_map(|claim| match claim {
            Claim::Entry(e) => Some((e.provider_id.clone(), Some(e))),
            Claim::Broken { provider_id } => Some((provider_id, None)),
            Claim::Other(_) => None,
        })
        .collect())
}

fn inventory(
    state: &Path,
    system_dir: Option<&Path>,
    wanted: Option<&str>,
) -> Result<BTreeMap<String, Result<TrustedPlugin>>> {
    private_dir(state)?;
    let mut plugins = BTreeMap::new();
    let matches = |id: &str| is_valid_plugin_id(id) && wanted.is_none_or(|w| w == id);
    let root = system_dir.unwrap_or(Path::new(SYSTEM_DIR));
    if root.try_exists()? {
        let uid = if system_dir.is_some() {
            std::fs::metadata("/proc/self")?.uid()
        } else {
            0
        };
        let meta = root.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.uid() == uid && meta.mode() & 0o022 == 0,
            "untrusted system plugin directory"
        );
        for child in std::fs::read_dir(root)? {
            let child = child?;
            let Ok(id) = child.file_name().into_string() else {
                continue;
            };
            if !matches(&id) {
                continue;
            }
            let bundle = (|| {
                let path = child.path();
                let trusted = if system_dir.is_some() {
                    TrustedPlugin::from_entry(RegistryEntry::enroll(&path)?)?
                } else {
                    ensure!(
                        path.symlink_metadata()?.uid() == 0,
                        "untrusted system plugin"
                    );
                    TrustedPlugin::for_verification(&path)?
                };
                ensure!(
                    trusted.entry().provider_id == id,
                    "plugin directory identity mismatch"
                );
                Ok(trusted)
            })();
            plugins.insert(id, bundle);
        }
    }
    for (id, entry) in user_claims(state)? {
        if matches(&id) {
            plugins
                .entry(id)
                .and_modify(|p| *p = Err(anyhow::anyhow!("duplicate plugin identity")))
                .or_insert_with(|| {
                    entry
                        .context("invalid plugin entry")
                        .and_then(TrustedPlugin::from_entry)
                });
        }
    }
    Ok(plugins)
}

pub fn install(state: &Path, dir: &Path) -> Result<RegistryEntry> {
    let entry = RegistryEntry::enroll(dir)?;
    let _lock = config_lock(state)?;
    let mut entries = registry::load_registry(state)?;
    ensure!(
        !entries.iter().any(|e| e.provider_id == entry.provider_id)
            && !Path::new(SYSTEM_DIR)
                .join(&entry.provider_id)
                .try_exists()?,
        "plugin already installed"
    );
    entries.push(entry.clone());
    registry::save_registry(state, &entries)?;
    Ok(entry)
}

pub fn remove(state: &Path, id: &str) -> Result<()> {
    ensure!(is_valid_plugin_id(id), "invalid plugin ID");
    let _lock = config_lock(state)?;
    ensure!(
        !Settings::load(state)?
            .accounts
            .iter()
            .any(|a| a.registration.provider_id() == id),
        "plugin is in use by a saved account"
    );
    let mut entries = registry::load_registry(state)?;
    let index = entries
        .iter()
        .position(|e| e.provider_id == id)
        .context("user plugin is not installed")?;
    entries.remove(index);
    registry::save_registry(state, &entries)
}

fn resolve(state: &Path, id: &str) -> Result<TrustedPlugin> {
    resolve_with_system_dir(state, id, None)
}

pub fn resolve_with_system_dir(
    state: &Path,
    id: &str,
    system_dir: Option<&Path>,
) -> Result<TrustedPlugin> {
    ensure!(is_valid_plugin_id(id), "invalid plugin ID");
    inventory(state, system_dir, Some(id))?
        .remove(id)
        .context("plugin is not installed")?
}

pub(super) fn validate(account: &Account) -> Result<()> {
    let valid =
        |v: &str| !v.trim().is_empty() && v.len() <= 4096 && !v.chars().any(char::is_control);
    ensure!(
        is_valid_plugin_id(account.registration.provider_id())
            && valid(&account.identity.subject)
            && valid(&account.identity.username)
            && (account.identity.tenant_id.is_empty() || valid(&account.identity.tenant_id))
            && valid(&account.drive.id)
            && valid(&account.root_id)
            && valid(&account.drive.name)
            && valid(&account.drive.drive_type),
        "invalid plugin account identity"
    );
    Ok(())
}

#[derive(Default)]
pub struct Fields {
    pub config: BTreeMap<String, String>,
    pub secrets: SealedPluginSecrets,
}

impl Fields {
    /// Fail closed on unknown or misclassified input. In particular a secret
    /// passed through --field must never reach the settings serializer.
    pub fn prepare(&mut self, manifest: &PluginManifest) -> Result<AppRegistration> {
        let PluginAuthSpec::Fields { fields } = &manifest.auth else {
            bail!("plugin OAuth sign-in is unavailable");
        };
        ensure!(
            self.config
                .keys()
                .all(|k| fields.iter().any(|f| f.id == *k && !f.secret))
                && self
                    .secrets
                    .0
                    .keys()
                    .all(|k| fields.iter().any(|f| f.id == *k && f.secret)),
            "unknown plugin field or incorrect secret flag"
        );
        for field in fields {
            let value = if field.secret {
                self.secrets.0.get(&field.id).map(|s| s.expose_secret())
            } else {
                if let Some(value) = &field.default_value {
                    self.config
                        .entry(field.id.clone())
                        .or_insert_with(|| value.clone());
                }
                self.config.get(&field.id).map(String::as_str)
            };
            ensure!(
                !field.required || value.is_some_and(|s| !s.is_empty()),
                "missing required plugin field: {}",
                field.id
            );
        }
        let registration = AppRegistration::Plugin {
            provider_id: manifest.provider_id.clone(),
            display_name: manifest.display_name.clone(),
            config: self.config.clone(),
        };
        registration.validate()?;
        Ok(registration)
    }
}

pub struct Connection {
    pub provider_id: String,
    pub label: String,
    pub mount_path: PathBuf,
    pub collection: Option<String>,
    pub access: AccessMode,
    pub fields: Fields,
}

pub fn supports_fields_auth(manifest: &PluginManifest) -> bool {
    matches!(manifest.auth, PluginAuthSpec::Fields { .. })
}

pub fn supports_writes(manifest: &PluginManifest) -> bool {
    let c = &manifest.capabilities;
    c.write_create
        || c.write_replace_if_match
        || c.folder_create
        || c.file_relocate
        || c.folder_rename
        || c.folder_move
        || c.file_remove
        || c.empty_folder_remove
}

fn check_write_support(manifest: &PluginManifest, write_enabled: bool) -> Result<()> {
    ensure!(
        !write_enabled || supports_writes(manifest),
        "plugin declares no writable operations"
    );
    Ok(())
}

// Bind the grant to the selected account and endpoint. This reserved key
// cannot be a manifest field and is never sent to the subprocess.
const BINDING: &str = "_cirrove_binding";

fn binding(account: &Account) -> Result<String> {
    Ok(serde_json::to_string(&(
        &account.id,
        &account.registration,
        &account.identity.subject,
        &account.identity.tenant_id,
        &account.drive.id,
        &account.root_id,
        account.access,
    ))?)
}

pub(super) fn seal(account: &Account, mut secrets: SealedPluginSecrets) -> Result<SecretString> {
    ensure!(
        secrets
            .0
            .insert(BINDING.into(), binding(account)?.into())
            .is_none(),
        "invalid plugin credential"
    );
    let encoded = secrets.encode()?;
    Ok(SecretString::from(
        std::str::from_utf8(&encoded)?.to_owned(),
    ))
}

async fn unseal(account: &Account, vault: &dyn CredentialVault) -> Result<SealedPluginSecrets> {
    let raw = cirrove_auth::load_raw_secret(vault, &account.credential_id)
        .await?
        .context("missing plugin credential")?;
    let mut secrets = SealedPluginSecrets::decode(raw.expose_secret().as_bytes())?;
    let bound = secrets
        .0
        .remove(BINDING)
        .context("unbound plugin credential")?;
    ensure!(
        bound.expose_secret() == binding(account)?,
        "plugin credential binding changed"
    );
    Ok(secrets)
}

fn check_cancelled(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(cirrove_core::ProviderError::Cancelled.into());
    }
    Ok(())
}

async fn launch(
    trusted: &TrustedPlugin,
    session: &PluginAccount,
    cancel: &CancellationToken,
) -> Result<RemotePluginProvider> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cirrove_core::ProviderError::Cancelled.into()),
        result = RemotePluginProvider::connect(
            trusted.clone(), session.clone(), SandboxPolicy::AutoPreferBubblewrap,
        ) => result,
    }
}

async fn verify(
    trusted: &TrustedPlugin,
    session: &mut PluginAccount,
    cancel: &CancellationToken,
) -> Result<VerifiedPluginAccount> {
    let provider = launch(trusted, session, cancel).await?;
    let result = provider.verify_account(cancel).await;
    provider.shutdown().await;
    check_cancelled(cancel)?;
    let (verified, rotated) = result?;
    if let Some(updated) = rotated {
        session.secrets = updated;
    }
    Ok(verified)
}

async fn verify_root(
    trusted: &TrustedPlugin,
    session: &PluginAccount,
    root_id: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let provider = launch(trusted, session, cancel).await?;
    let root = provider.node(&session.scope, root_id, cancel).await;
    provider.shutdown().await;
    check_cancelled(cancel)?;
    let root = root?;
    ensure!(
        root.kind == cirrove_core::NodeKind::Folder && root.target.is_none() && !root.package,
        "invalid plugin collection root"
    );
    Ok(())
}

// Removal and publication use the same lock. Check the original manifest as
// well as the executable, including for a package updated during sign-in.
fn check_pin(state: &Path, trusted: &TrustedPlugin, system_dir: Option<&Path>) -> Result<()> {
    let current = resolve_with_system_dir(state, &trusted.entry().provider_id, system_dir)?;
    ensure!(
        current.entry().sha256 == trusted.entry().sha256
            && current.manifest() == trusted.manifest(),
        "plugin changed during connection"
    );
    Ok(())
}

pub async fn connect(
    state: &Path,
    input: Connection,
    vault: &dyn CredentialVault,
) -> Result<Account> {
    connect_with_socket(state, input, vault, None).await
}

pub async fn connect_with_socket(
    state: &Path,
    input: Connection,
    vault: &dyn CredentialVault,
    socket: Option<&Path>,
) -> Result<Account> {
    let cancel = CancellationToken::new();
    begin_connect_with_socket(state, input, socket, &cancel)
        .await?
        .finish(None, vault, &cancel)
        .await
}

/// Holds verified choices and the grant in memory, without keeping a child
/// process or a settings lock alive while the user chooses a collection.
pub struct PendingPluginConnection {
    state: PathBuf,
    socket: Option<PathBuf>,
    system_dir: Option<PathBuf>,
    trusted: TrustedPlugin,
    registration: AppRegistration,
    session: PluginAccount,
    verified: VerifiedPluginAccount,
    label: String,
    mount_path: PathBuf,
    access: AccessMode,
    preset_collection: Option<String>,
}

pub async fn begin_connect_with_socket(
    state: &Path,
    input: Connection,
    socket: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<PendingPluginConnection> {
    begin_connect_with_system_dir(state, input, socket, cancel, None).await
}

pub async fn begin_connect_with_system_dir(
    state: &Path,
    mut input: Connection,
    socket: Option<&Path>,
    cancel: &CancellationToken,
    system_dir: Option<&Path>,
) -> Result<PendingPluginConnection> {
    check_cancelled(cancel)?;
    ensure!(valid_label(&input.label), "invalid account label");
    private_dir(state)?;
    // Refuse an incompatible service before launching the plugin. Recheck
    // after verification in case the service changed during enrollment.
    require_daemon_capability(state, socket, crate::EXTERNAL_PROVIDER_PLUGINS_CAPABILITY).await?;
    let trusted = resolve_with_system_dir(state, &input.provider_id, system_dir)?;
    let registration = input.fields.prepare(trusted.manifest())?;
    let write_enabled = input.access == AccessMode::ReadWrite;
    check_write_support(trusted.manifest(), write_enabled)?;
    ensure_mount_outside_state(state, &input.mount_path)?;
    crate::manager::validate_mount_directory(&input.mount_path)?;
    let mount_path = input.mount_path.canonicalize()?;
    ensure!(
        !Settings::load(state)?
            .accounts
            .iter()
            .any(|a| a.label == input.label || a.mount_path == mount_path),
        "this label or mount path is already configured"
    );
    let id = uuid::Uuid::new_v4().to_string();
    // The handshake binds the account, not the collection. Only VerifyAccount
    // determines which collection IDs and roots may be persisted.
    let mut session = PluginAccount {
        scope: Scope {
            provider: input.provider_id,
            account: id,
            collection: input
                .collection
                .clone()
                .unwrap_or_else(|| "discovery".into()),
        },
        config: input.fields.config,
        secrets: input.fields.secrets,
        write_enabled,
    };
    let verified = verify(&trusted, &mut session, cancel).await?;
    Ok(PendingPluginConnection {
        state: state.into(),
        socket: socket.map(Path::to_owned),
        system_dir: system_dir.map(Path::to_owned),
        trusted,
        registration,
        session,
        verified,
        label: input.label,
        mount_path,
        access: input.access,
        preset_collection: input.collection,
    })
}

impl PendingPluginConnection {
    pub fn collections(&self) -> &[PluginCollectionChoice] {
        &self.verified.collections
    }

    pub fn display_account(&self) -> &str {
        &self.verified.display_account
    }

    pub async fn finish(
        mut self,
        selected_collection: Option<&str>,
        vault: &dyn CredentialVault,
        cancel: &CancellationToken,
    ) -> Result<Account> {
        check_cancelled(cancel)?;
        let selected = selected_collection.or(self.preset_collection.as_deref());
        let identity = self.verified;
        ensure!(
            selected.is_some() || identity.collections.len() == 1,
            "multiple collections available, specify --collection with a collection ID"
        );
        let choice = identity
            .collections
            .into_iter()
            .find(|c| selected.is_none_or(|id| id == c.collection.id))
            .context("plugin did not offer the selected collection")?;
        self.session
            .scope
            .collection
            .clone_from(&choice.collection.id);
        // The collection picker can remain open across a service restart.
        require_daemon_capability(
            &self.state,
            self.socket.as_deref(),
            crate::EXTERNAL_PROVIDER_PLUGINS_CAPABILITY,
        )
        .await?;
        verify_root(&self.trusted, &self.session, &choice.root_id, cancel).await?;
        let account = Account {
            id: self.session.scope.account,
            label: self.label,
            registration: self.registration,
            identity: Identity {
                subject: identity.account_subject,
                username: identity.display_account.clone(),
                display_name: identity.display_account,
                graph_user_id: String::new(),
                tenant_id: identity.tenant_id,
            },
            credential_id: uuid::Uuid::new_v4().to_string(),
            access: self.access,
            drive: choice.collection,
            root_id: choice.root_id,
            mount_path: self.mount_path,
            enabled: true,
            poll_seconds: 60,
            cache_bytes: 5 * 1024 * 1024 * 1024,
        };
        Publication {
            state: &self.state,
            socket: self.socket.as_deref(),
            trusted: &self.trusted,
            system_dir: self.system_dir.as_deref(),
            cancel,
        }
        .save(None, account, self.session.secrets, vault)
        .await
    }
}

fn saved_session(
    account: &Account,
    secrets: SealedPluginSecrets,
    write_enabled: bool,
) -> Result<PluginAccount> {
    let AppRegistration::Plugin {
        provider_id,
        config,
        ..
    } = &account.registration
    else {
        bail!("expected a plugin registration");
    };
    Ok(PluginAccount {
        scope: Scope {
            provider: provider_id.clone(),
            account: account.id.clone(),
            collection: account.drive.id.clone(),
        },
        config: config.clone(),
        secrets,
        write_enabled,
    })
}

async fn existing_plugin(
    state: &Path,
    account_id: &str,
    socket: Option<&Path>,
) -> Result<(Account, TrustedPlugin)> {
    private_dir(state)?;
    let account = Settings::load(state)?
        .accounts
        .into_iter()
        .find(|a| a.id == account_id)
        .context("unknown account ID")?;
    let AppRegistration::Plugin { provider_id, .. } = &account.registration else {
        bail!("expected a plugin registration");
    };
    require_daemon_capability(state, socket, crate::EXTERNAL_PROVIDER_PLUGINS_CAPABILITY).await?;
    let trusted = resolve(state, provider_id)?;
    Ok((account, trusted))
}

// Never attach an existing journal to a different namespace. Probe the root
// using a fresh handshake so it also exercises any newly rotated credentials.
async fn verify_existing(
    trusted: &TrustedPlugin,
    account: &Account,
    secrets: SealedPluginSecrets,
    cancel: &CancellationToken,
) -> Result<SealedPluginSecrets> {
    let mut session = saved_session(account, secrets, account.access == AccessMode::ReadWrite)?;
    let verified = verify(trusted, &mut session, cancel).await?;
    ensure!(
        verified.account_subject == account.identity.subject
            && verified.tenant_id == account.identity.tenant_id
            && verified
                .collections
                .iter()
                .any(|c| c.collection.id == account.drive.id && c.root_id == account.root_id),
        "plugin account or collection changed"
    );
    verify_root(trusted, &session, &account.root_id, cancel).await?;
    Ok(session.secrets)
}

pub async fn reauthenticate_with_socket(
    state: &Path,
    account_id: &str,
    mut fields: Fields,
    vault: &dyn CredentialVault,
    socket: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<Account> {
    check_cancelled(cancel)?;
    let (original, trusted) = existing_plugin(state, account_id, socket).await?;
    let AppRegistration::Plugin { config, .. } = &original.registration else {
        bail!("expected a plugin registration");
    };
    check_write_support(trusted.manifest(), original.access == AccessMode::ReadWrite)?;
    ensure!(
        fields
            .config
            .iter()
            .all(|(key, value)| config.get(key) == Some(value)),
        "cannot change plugin endpoint or configuration on an existing drive; connect a new drive instead"
    );
    fields.config.clone_from(config);
    fields.prepare(trusted.manifest())?;
    // A changed manifest must not introduce new defaults during rotation.
    ensure!(
        &fields.config == config,
        "cannot change plugin configuration during sign-in"
    );
    let secrets = verify_existing(&trusted, &original, fields.secrets, cancel).await?;
    Publication {
        state,
        socket,
        trusted: &trusted,
        system_dir: None,
        cancel,
    }
    .save(Some(&original), original.clone(), secrets, vault)
    .await
}

pub async fn set_access_with_socket(
    state: &Path,
    account_id: &str,
    access: AccessMode,
    vault: &dyn CredentialVault,
    socket: Option<&Path>,
) -> Result<Account> {
    let (original, trusted) = existing_plugin(state, account_id, socket).await?;
    if access == AccessMode::ReadWrite {
        ensure!(
            supports_fields_auth(trusted.manifest()),
            "plugin OAuth sign-in is unavailable"
        );
        check_write_support(trusted.manifest(), true)?;
    }
    let mut secrets = unseal(&original, vault).await?;
    if access == original.access {
        return Ok(original);
    }
    let cancel = CancellationToken::new();
    let mut updated = original.clone();
    updated.access = access;
    if access == AccessMode::ReadWrite {
        secrets = verify_existing(&trusted, &updated, secrets, &cancel).await?;
    }
    Publication {
        state,
        socket,
        trusted: &trusted,
        system_dir: None,
        cancel: &cancel,
    }
    .save(Some(&original), updated, secrets, vault)
    .await
}

/// Both enrollment and grant changes publish a fresh vault key. Keep the
/// socket and vault awaits outside the settings transaction.
struct Publication<'a> {
    state: &'a Path,
    socket: Option<&'a Path>,
    trusted: &'a TrustedPlugin,
    system_dir: Option<&'a Path>,
    cancel: &'a CancellationToken,
}

async fn wait_for_release(
    state: &Path,
    id: &str,
    cancel: &CancellationToken,
) -> Result<ConfigLock> {
    use std::time::Duration;
    let directory = state.join("accounts").join(id);
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            check_cancelled(cancel)?;
            match account_lock(&directory) {
                // This lease ends with publication. Explicitly unlock it even
                // if a concurrent fork retained a copy until exec.
                Ok(file) => {
                    return Ok(ConfigLock {
                        file,
                        pid: std::process::id(),
                    });
                }
                Err(error) => {
                    let busy = error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock);
                    if !busy {
                        return Err(error);
                    }
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => check_cancelled(cancel)?,
                _ = tokio::time::sleep(Duration::from_millis(200)) => (),
            }
        }
    })
    .await
    .context("account did not stop; close files in this mount and try again")?
}

impl Publication<'_> {
    async fn save(
        self,
        original: Option<&Account>,
        mut account: Account,
        secrets: SealedPluginSecrets,
        vault: &dyn CredentialVault,
    ) -> Result<Account> {
        let state = self.state;
        check_cancelled(self.cancel)?;
        if original.is_some() {
            account.credential_id = uuid::Uuid::new_v4().to_string();
        }
        Settings {
            version: 2,
            accounts: vec![account.clone()],
        }
        .validate()?;
        let snapshot = seal(&account, secrets)?;
        let staged = cirrove_auth::save_raw_secret(vault, &account.credential_id, snapshot).await;
        let mut obsolete = Some(account.credential_id.clone());
        let published = async {
            staged?;
            check_cancelled(self.cancel)?;
            let Some(old) = original else {
                return self.commit(&account, None, &mut obsolete).await;
            };

            // Refuse an incompatible service before even disabling the drive.
            // Suspension compares the exact pre-vault settings snapshot.
            self.require_support(&account).await?;
            check_cancelled(self.cancel)?;
            let (_operation, mut desired) = suspend_validated_account(state, old)?;
            let _owner = wait_for_release(state, &account.id, self.cancel).await?;
            account.enabled = desired.enabled;
            if let Err(error) = self.commit(&account, Some(old), &mut obsolete).await {
                // A failed sync after rename leaves both keys live until we
                // have a durable rollback and can prove the new key unused.
                if desired.rollback().is_ok()
                    && obsolete.is_none()
                    && let Ok(_lock) = config_lock(state)
                    && Settings::load(state).is_ok_and(|settings| {
                        !settings
                            .accounts
                            .iter()
                            .any(|a| a.credential_id == account.credential_id)
                    })
                {
                    obsolete = Some(account.credential_id.clone());
                }
                return Err(error);
            }
            desired.completed = true;
            let _ = std::fs::remove_file(restore_marker(state, &account.id));
            Ok(())
        }
        .await;
        if let Some(key) = obsolete {
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(30), vault.remove(&key)).await;
        }
        published?;
        Ok(account)
    }

    async fn require_support(&self, account: &Account) -> Result<Option<VerifiedDaemon>> {
        // For plugin accounts this calls require_daemon_capability.
        account
            .require_settings_support(
                self.state,
                self.socket,
                account.access,
                &account.identity.tenant_id,
            )
            .await
    }

    async fn commit(
        &self,
        account: &Account,
        original: Option<&Account>,
        obsolete: &mut Option<String>,
    ) -> Result<()> {
        let state = self.state;
        // A manager can start or be replaced while its socket answers.
        // Recheck the responding lock owner just before publishing.
        for _ in 0..3 {
            check_cancelled(self.cancel)?;
            let verified = self.require_support(account).await?;
            let _lock = config_lock(state)?;
            let mut settings = Settings::load(state)?;
            let referenced = |settings: &Settings, key: &str| {
                settings.accounts.iter().any(|a| a.credential_id == key)
            };
            if referenced(&settings, &account.credential_id) {
                *obsolete = None;
                bail!("plugin credential already in use");
            }
            check_pin(state, self.trusted, self.system_dir)?;
            if let Some(old) = original {
                let current = settings
                    .accounts
                    .iter_mut()
                    .find(|a| a.id == old.id)
                    .context("account removed during sign-in")?;
                let mut suspended = old.clone();
                suspended.enabled = false;
                ensure!(
                    serde_json::to_value(&*current)? == serde_json::to_value(suspended)?,
                    "account changed during sign-in; try again"
                );
                *current = account.clone();
            } else {
                crate::manager::validate_mount_directory(&account.mount_path)?;
                settings.accounts.push(account.clone());
            }
            check_cancelled(self.cancel)?;
            match settings.save_for_verified_daemon(state, verified.as_ref()) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    // A failed directory sync can follow the rename. On an
                    // existing drive DesiredState can still durably roll it back.
                    if !Settings::load(state).is_ok_and(|s| !referenced(&s, &account.credential_id))
                    {
                        *obsolete = None;
                    }
                    return Err(error);
                }
            }
            *obsolete = original
                .map(|old| old.credential_id.clone())
                .filter(|key| !referenced(&settings, key));
            return Ok(());
        }
        bail!("Cirrove service changed during sign-in; try again")
    }
}

pub async fn provider(
    state: &Path,
    account: &Account,
    vault: &dyn CredentialVault,
    recovery_only: bool,
) -> Result<Arc<RemotePluginProvider>> {
    provider_with_owner(state, account, vault, recovery_only)
        .await
        .map(|(provider, _owner)| provider)
}

/// Hand the startup lease directly to the engine so a rotation cannot retire
/// the grant between the last settings check and engine construction.
pub async fn provider_with_owner(
    state: &Path,
    account: &Account,
    vault: &dyn CredentialVault,
    recovery_only: bool,
) -> Result<(Arc<RemotePluginProvider>, Arc<File>)> {
    let AppRegistration::Plugin { provider_id, .. } = &account.registration else {
        bail!("expected a plugin registration");
    };
    account.registration.validate()?;
    validate(account)?;
    ensure!(
        uuid::Uuid::parse_str(&account.id).is_ok(),
        "invalid account ID"
    );
    let trusted = resolve(state, provider_id)?;
    let write_enabled = !recovery_only && account.access == AccessMode::ReadWrite;
    check_write_support(trusted.manifest(), write_enabled)?;

    // The keyring may stall across suspension, rotation or a change of access.
    // Wait without either lock, then check the grant under account ownership.
    let secrets = unseal(account, vault).await?;
    let directory = state.join("accounts").join(&account.id);
    private_dir(&directory)?;
    let owner = Arc::new(account_lock(&directory)?);
    {
        let _lock = config_lock(state)?;
        // A missing settings file leaves no grant authorized for startup.
        let settings = Settings::load(state)?;
        ensure!(
            settings.accounts.iter().any(|current| {
                current.id == account.id
                    && current.credential_id == account.credential_id
                    && current.access == account.access
                    && current.registration == account.registration
                    && current.identity.subject == account.identity.subject
                    && current.identity.tenant_id == account.identity.tenant_id
                    && current.drive.id == account.drive.id
                    && current.root_id == account.root_id
                    && (recovery_only || current.enabled)
            }),
            "account settings changed during plugin startup"
        );
        check_pin(state, &trusted, None)
            .context("account settings changed during plugin startup")?;
    }
    let session = saved_session(account, secrets, write_enabled)?;
    let provider =
        RemotePluginProvider::connect(trusted, session, SandboxPolicy::AutoPreferBubblewrap)
            .await?;
    Ok((Arc::new(provider), owner))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[tokio::test]
    async fn publication_releases_owner_even_when_a_child_retains_the_descriptor() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let owner = wait_for_release(tmp.path(), "fixture", &CancellationToken::new()).await?;
        // Simulate an unrelated fork before exec closes its inherited copy.
        let _inherited = owner.as_fd().try_clone_to_owned()?;
        drop(owner);
        account_lock(&tmp.path().join("accounts/fixture"))?;
        Ok(())
    }
}
