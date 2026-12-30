//! External account enrollment and per-account subprocess startup.
use super::*;
use anyhow::ensure;
use cirrove_plugin_host::{
    PluginAccount, RegistryEntry, RemotePluginProvider, SandboxPolicy, TrustedPlugin, registry,
};
use cirrove_plugin_protocol::{
    PluginAuthSpec, PluginManifest, SealedPluginSecrets, is_valid_plugin_id,
};
use secrecy::ExposeSecret;
use std::collections::BTreeMap;

pub fn installed(state: &Path) -> Result<Vec<TrustedPlugin>> {
    private_dir(state)?;
    let mut plugins = registry::discover_system()?;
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
    ensure!(is_valid_plugin_id(id), "invalid plugin ID");
    let user = registry::load_registry(state)?
        .into_iter()
        .find(|e| e.provider_id == id);
    let system = registry::discover_system()?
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

fn check_write_support(manifest: &PluginManifest, write_enabled: bool) -> Result<()> {
    let c = &manifest.capabilities;
    ensure!(
        !write_enabled
            || c.write_create
            || c.write_replace_if_match
            || c.folder_create
            || c.file_relocate
            || c.folder_rename
            || c.folder_move
            || c.file_remove
            || c.empty_folder_remove,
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

pub async fn connect(
    state: &Path,
    input: Connection,
    vault: &dyn CredentialVault,
) -> Result<Account> {
    connect_with_socket(state, input, vault, None).await
}

pub async fn connect_with_socket(
    state: &Path,
    mut input: Connection,
    vault: &dyn CredentialVault,
    socket: Option<&Path>,
) -> Result<Account> {
    ensure!(valid_label(&input.label), "invalid account label");
    private_dir(state)?;
    // Refuse an incompatible service before launching the plugin. Recheck
    // after verification in case the service changed during enrollment.
    require_daemon_capability(state, socket, crate::EXTERNAL_PROVIDER_PLUGINS_CAPABILITY).await?;
    let trusted = resolve(state, &input.provider_id)?;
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
            provider: input.provider_id.clone(),
            account: id.clone(),
            collection: input
                .collection
                .clone()
                .unwrap_or_else(|| "discovery".into()),
        },
        config: input.fields.config,
        secrets: input.fields.secrets,
        write_enabled,
    };
    let provider = RemotePluginProvider::connect(
        trusted.clone(),
        session.clone(),
        SandboxPolicy::AutoPreferBubblewrap,
    )
    .await?;
    let cancel = CancellationToken::new();
    let verified = provider.verify_account(&cancel).await;
    provider.shutdown().await;
    let (identity, rotated) = verified?;
    if let Some(updated) = rotated {
        session.secrets = updated;
    }
    ensure!(
        input.collection.is_some() || identity.collections.len() == 1,
        "multiple collections available, specify --collection with a collection ID"
    );
    let choice = identity
        .collections
        .into_iter()
        .find(|c| {
            input
                .collection
                .as_ref()
                .is_none_or(|id| id == &c.collection.id)
        })
        .context("plugin did not offer the selected collection")?;
    session.scope.collection.clone_from(&choice.collection.id);
    let provider = RemotePluginProvider::connect(
        trusted.clone(),
        session.clone(),
        SandboxPolicy::AutoPreferBubblewrap,
    )
    .await?;
    let root = provider
        .node(&session.scope, &choice.root_id, &cancel)
        .await;
    provider.shutdown().await;
    let root = root?;
    ensure!(
        root.kind == cirrove_core::NodeKind::Folder && root.target.is_none() && !root.package,
        "invalid plugin collection root"
    );
    let account = Account {
        id,
        label: input.label,
        registration,
        identity: Identity {
            subject: identity.account_subject,
            username: identity.display_account.clone(),
            display_name: identity.display_account,
            graph_user_id: String::new(),
            tenant_id: identity.tenant_id,
        },
        credential_id: uuid::Uuid::new_v4().to_string(),
        access: input.access,
        drive: choice.collection,
        root_id: choice.root_id,
        mount_path,
        enabled: true,
        poll_seconds: 60,
        cache_bytes: 5 * 1024 * 1024 * 1024,
    };
    account
        .require_settings_support(state, socket, account.access, &account.identity.tenant_id)
        .await?;
    let snapshot = seal(&account, session.secrets)?;
    save_native_connection_with(state, &account, snapshot, vault, |settings, state| {
        // Removal and commit use the same lock. Never publish under a changed pin.
        let current = resolve(state, &input.provider_id)?;
        ensure!(
            current.entry().sha256 == trusted.entry().sha256
                && current.manifest() == trusted.manifest(),
            "plugin changed during connection"
        );
        settings.save(state)
    })
    .await?;
    Ok(account)
}

pub async fn provider(
    state: &Path,
    account: &Account,
    vault: &dyn CredentialVault,
    recovery_only: bool,
) -> Result<Arc<RemotePluginProvider>> {
    let AppRegistration::Plugin {
        provider_id,
        config,
        ..
    } = &account.registration
    else {
        bail!("expected a plugin registration");
    };
    account.registration.validate()?;
    validate(account)?;
    let trusted = resolve(state, provider_id)?;
    let write_enabled = !recovery_only && account.access == AccessMode::ReadWrite;
    check_write_support(trusted.manifest(), write_enabled)?;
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
    let session = PluginAccount {
        scope: Scope {
            provider: provider_id.clone(),
            account: account.id.clone(),
            collection: account.drive.id.clone(),
        },
        config: config.clone(),
        secrets,
        write_enabled,
    };
    Ok(Arc::new(
        RemotePluginProvider::connect(trusted, session, SandboxPolicy::AutoPreferBubblewrap)
            .await?,
    ))
}
