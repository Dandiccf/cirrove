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

pub fn install(state: &Path, dir: &Path) -> Result<RegistryEntry> {
    let entry = RegistryEntry::enroll(dir)?;
    let _lock = config_lock(state)?;
    let mut entries = registry::load_registry(state)?;
    ensure!(
        !entries.iter().any(|e| e.provider_id == entry.provider_id)
            && !registry::discover_system()?
                .iter()
                .any(|p| p.entry().provider_id == entry.provider_id),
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
    let user = registry::load_registry(state)?
        .into_iter()
        .find(|e| e.provider_id == id);
    let system = system_plugins(system_dir)?
        .into_iter()
        .find(|p| p.entry().provider_id == id);
    match (user, system) {
        (Some(entry), None) => TrustedPlugin::from_entry(entry),
        (None, Some(plugin)) => Ok(plugin),
        (Some(_), Some(_)) => bail!("duplicate user and system plugin"),
        _ => bail!("plugin is not installed"),
    }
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
        account
            .require_settings_support(
                &self.state,
                self.socket.as_deref(),
                account.access,
                &account.identity.tenant_id,
            )
            .await?;
        check_cancelled(cancel)?;
        let snapshot = seal(&account, self.session.secrets)?;
        save_native_connection_with(&self.state, &account, snapshot, vault, |settings, state| {
            check_pin(state, &self.trusted, self.system_dir.as_deref())?;
            crate::manager::validate_mount_directory(&account.mount_path)?;
            check_cancelled(cancel)?;
            settings.save(state)
        })
        .await?;
        Ok(account)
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
    for (key, value) in config {
        fields
            .config
            .entry(key.clone())
            .or_insert_with(|| value.clone());
    }
    let mut updated = original.clone();
    updated.registration = fields.prepare(trusted.manifest())?;
    ensure!(
        config.get("endpoint") == fields.config.get("endpoint"),
        "cannot change plugin endpoint on an existing drive; connect a new drive instead"
    );
    let secrets = verify_existing(&trusted, &updated, fields.secrets, cancel).await?;
    updated
        .require_settings_support(state, socket, updated.access, &updated.identity.tenant_id)
        .await?;
    replace_grant(state, &original, updated, &trusted, secrets, vault, cancel).await
}

pub async fn set_access_with_socket(
    state: &Path,
    account_id: &str,
    access: AccessMode,
    vault: &dyn CredentialVault,
    socket: Option<&Path>,
) -> Result<Account> {
    let (original, trusted) = existing_plugin(state, account_id, socket).await?;
    check_write_support(trusted.manifest(), access == AccessMode::ReadWrite)?;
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
    updated
        .require_settings_support(state, socket, access, &updated.identity.tenant_id)
        .await?;
    replace_grant(state, &original, updated, &trusted, secrets, vault, &cancel).await
}

/// Stage a new vault entry before taking either lock. A stale verifier must
/// never overwrite another operation's grant, even if the drive ID still matches.
async fn replace_grant(
    state: &Path,
    original: &Account,
    mut updated: Account,
    trusted: &TrustedPlugin,
    secrets: SealedPluginSecrets,
    vault: &dyn CredentialVault,
    cancel: &CancellationToken,
) -> Result<Account> {
    check_cancelled(cancel)?;
    updated.credential_id = uuid::Uuid::new_v4().to_string();
    let snapshot = seal(&updated, secrets)?;
    let staged = cirrove_auth::save_raw_secret(vault, &updated.credential_id, snapshot).await;
    let referenced =
        |settings: &Settings, key: &str| settings.accounts.iter().any(|a| a.credential_id == key);
    // This fresh, private key is disposable until we attempt publication.
    let mut obsolete = Some(&updated.credential_id);
    let result = (|| -> Result<()> {
        staged?;
        let _lock = config_lock(state)?;
        let _operation = account_operation(state, &original.id)?;
        let mut settings = Settings::load(state)?;
        if referenced(&settings, &updated.credential_id) {
            obsolete = None;
            bail!("plugin credential already in use");
        }
        let current = settings
            .accounts
            .iter_mut()
            .find(|a| a.id == original.id)
            .context("account removed during sign-in")?;
        ensure!(
            serde_json::to_value(&*current)? == serde_json::to_value(original)?,
            "account changed during sign-in; try again"
        );
        check_pin(state, trusted, None)?;
        check_cancelled(cancel)?;
        *current = updated.clone();
        // A directory sync error may follow rename. Keep both keys unless
        // publication is durable or readback proves the new key is unused.
        obsolete = None;
        if let Err(error) = settings.save(state) {
            if Settings::load(state).is_ok_and(|s| !referenced(&s, &updated.credential_id)) {
                obsolete = Some(&updated.credential_id);
            }
            return Err(error);
        }
        if !referenced(&settings, &original.credential_id) {
            obsolete = Some(&original.credential_id);
        }
        Ok(())
    })();
    if let Some(key) = obsolete {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(30), vault.remove(key)).await;
    }
    result?;
    Ok(updated)
}

pub async fn provider(
    state: &Path,
    account: &Account,
    vault: &dyn CredentialVault,
    recovery_only: bool,
) -> Result<Arc<RemotePluginProvider>> {
    account.registration.validate()?;
    validate(account)?;
    let trusted = resolve(state, account.registration.provider_id())?;
    let write_enabled = !recovery_only && account.access == AccessMode::ReadWrite;
    check_write_support(trusted.manifest(), write_enabled)?;
    let secrets = unseal(account, vault).await?;
    let session = saved_session(account, secrets, write_enabled)?;
    Ok(Arc::new(
        RemotePluginProvider::connect(trusted, session, SandboxPolicy::AutoPreferBubblewrap)
            .await?,
    ))
}
