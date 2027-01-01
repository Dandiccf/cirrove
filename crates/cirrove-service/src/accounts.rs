//! Atomic non-secret account configuration. Tokens are exclusively in Secret Service.
mod nextcloud;
pub mod plugin;
pub use nextcloud::{connect_nextcloud, connect_nextcloud_with_socket};

use crate::private_dir;
use anyhow::{Context, Result, bail};
use cirrove_auth::{
    AccessMode, AppRegistration, CredentialVault, DesktopVault, Identity, PendingLogin,
    TokenBroker, save_credentials,
};
use cirrove_core::{
    CancellationToken, CollectionInfo as DriveInfo, ReadProvider, Scope, TokenSource,
};
use cirrove_dropbox::{DropboxProvider, MountedShare, ROOT_ID as DROPBOX_ROOT_ID};
use cirrove_googledrive::GoogleDrive;
use cirrove_icloud::{
    ICloudDrive, ICloudReadSession, ROOT_ID, SealedSessionVault, probe_session_key,
};
use cirrove_onedrive::{OneDrive, StaticToken};
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

const DROPBOX_COLLECTION_TYPE: &str = "dropbox_home";
const DROPBOX_MOUNTED_SHARE_TYPE: &str = "dropbox_shared_folder";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub registration: AppRegistration,
    pub identity: Identity,
    pub credential_id: String,
    #[serde(default)]
    pub access: AccessMode,
    pub drive: DriveInfo,
    pub root_id: String,
    pub mount_path: PathBuf,
    pub enabled: bool,
    pub poll_seconds: u64,
    pub cache_bytes: u64,
}
impl Account {
    pub fn is_dropbox_mounted_share(&self) -> bool {
        matches!(self.registration, AppRegistration::Dropbox { .. })
            && self.drive.drive_type == DROPBOX_MOUNTED_SHARE_TYPE
    }

    // Reauthentication may change both access and the verified Google domain.
    // Check the values that will be published, before storing any credentials.
    async fn require_settings_support(
        &self,
        state: &Path,
        socket: Option<&Path>,
        access: AccessMode,
        tenant: &str,
    ) -> Result<Option<VerifiedDaemon>> {
        let capability = match &self.registration {
            AppRegistration::Dropbox { .. } if self.is_dropbox_mounted_share() => {
                dropbox_share_capability(access)
            }
            AppRegistration::Google { .. } if !tenant.is_empty() => {
                crate::GOOGLE_WORKSPACE_DOMAIN_CAPABILITY
            }
            AppRegistration::Nextcloud { .. } if access == AccessMode::ReadWrite => {
                crate::NEXTCLOUD_WRITES_CAPABILITY
            }
            AppRegistration::Plugin { .. } => crate::EXTERNAL_PROVIDER_PLUGINS_CAPABILITY,
            _ => return Ok(None),
        };
        require_daemon_capability(state, socket, capability).await
    }

    fn validate_dropbox_collection(&self) -> Result<()> {
        if !cirrove_auth::dropbox::valid_home_namespace(&self.identity.tenant_id)
            || !self.identity.subject.starts_with("dbid:")
            || self.identity.subject != self.identity.graph_user_id
        {
            bail!("invalid Dropbox account identity");
        }
        match self.drive.drive_type.as_str() {
            DROPBOX_COLLECTION_TYPE
                if self.root_id == DROPBOX_ROOT_ID && self.drive.id == self.identity.tenant_id =>
            {
                Ok(())
            }
            DROPBOX_MOUNTED_SHARE_TYPE
                if self.drive.id != self.identity.tenant_id
                    && cirrove_dropbox::valid_share_namespace(&self.drive.id)
                    && cirrove_dropbox::valid_share_mount_id(&self.root_id) =>
            {
                Ok(())
            }
            _ => bail!("invalid Dropbox collection"),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub version: u32,
    pub accounts: Vec<Account>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 2,
            accounts: vec![],
        }
    }
}

#[cfg(feature = "test-support")]
thread_local! {
    static BEFORE_SETTINGS_PUBLISH: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    static BEFORE_VERIFIED_RENAME: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

/// Run once on this thread after staging settings and before `publish` acquires any offline lock.
#[cfg(feature = "test-support")]
pub fn before_settings_publish_for_test(hook: impl FnOnce() + 'static) {
    BEFORE_SETTINGS_PUBLISH.set(Some(Box::new(hook)));
}

/// Run once on this thread after checking the daemon and just before publication.
#[cfg(feature = "test-support")]
pub fn before_verified_rename_for_test(hook: impl FnOnce() + 'static) {
    BEFORE_VERIFIED_RENAME.set(Some(Box::new(hook)));
}

impl Settings {
    pub fn load(state: &Path) -> Result<Self> {
        match std::fs::read(state.join("accounts.json")) {
            Ok(bytes) => {
                if bytes.len() > 1024 * 1024 {
                    bail!("account settings exceed limit");
                }
                #[derive(Deserialize)]
                struct Header {
                    version: u32,
                }
                // Preserve the typed JSON error (and source location) for a
                // malformed version; the desktop distinguishes it from a real
                // future-format version instead of displaying private input.
                let header: Header =
                    serde_json::from_slice(&bytes).context("invalid Cirrove account settings")?;
                if header.version == 2 {
                    let settings: Self = serde_json::from_slice(&bytes)
                        .context("invalid Cirrove account settings")?;
                    settings.validate_for_state(state)?;
                    return Ok(settings);
                }
                let mut value: serde_json::Value =
                    serde_json::from_slice(&bytes).context("invalid Cirrove account settings")?;
                match header.version {
                    1 => {
                        // Read-old is purely in memory. Merely showing accounts must
                        // neither rewrite configuration nor surprise a running daemon.
                        if let Some(accounts) =
                            value.get_mut("accounts").and_then(|v| v.as_array_mut())
                        {
                            for account in accounts {
                                if let Some(registration) = account
                                    .get_mut("registration")
                                    .and_then(|v| v.as_object_mut())
                                {
                                    if registration
                                        .get("provider")
                                        .is_some_and(|p| p != "microsoft")
                                    {
                                        bail!("version 1 settings cannot contain another provider");
                                    }
                                    registration.insert("provider".into(), "microsoft".into());
                                }
                            }
                        }
                        value["version"] = 2.into();
                    }
                    _ => bail!("unsupported account settings version"),
                }
                let settings: Self =
                    serde_json::from_value(value).context("invalid Cirrove account settings")?;
                settings.validate_for_state(state)?;
                Ok(settings)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn validate(&self) -> Result<()> {
        if self.version != 2 {
            bail!("unsupported account settings version");
        }
        let mut ids = std::collections::HashSet::new();
        let mut labels = std::collections::HashSet::new();
        let mut paths = std::collections::HashSet::new();
        for account in &self.accounts {
            account.registration.validate()?;
            if matches!(account.registration, AppRegistration::Plugin { .. }) {
                plugin::validate(account)?;
            }
            if matches!(account.registration, AppRegistration::Nextcloud { .. }) {
                nextcloud::validate(account)?;
            }
            if matches!(account.registration, AppRegistration::Google { .. })
                && (account.drive.id != account.root_id
                    || !matches!(
                        account.drive.drive_type.as_str(),
                        "my_drive" | "shared_drive"
                    )
                    || account.identity.subject.is_empty()
                    || (!account.identity.tenant_id.is_empty()
                        && cirrove_googledrive::workspace_domain(&account.identity.tenant_id)
                            .is_none()))
            {
                bail!("invalid selected Google Drive");
            }
            if matches!(account.registration, AppRegistration::ICloud)
                && (account.drive.id != "drive"
                    || account.drive.drive_type != "icloud_drive"
                    || account.root_id != "FOLDER::com.apple.CloudDocs::root"
                    || account.identity.username.is_empty()
                    || !account.identity.tenant_id.is_empty()
                    || !account.identity.graph_user_id.is_empty())
            {
                bail!("invalid iCloud Drive");
            }
            if matches!(account.registration, AppRegistration::Dropbox { .. }) {
                account.validate_dropbox_collection()?;
            }
            if !valid_label(&account.label)
                || uuid::Uuid::parse_str(&account.id).is_err()
                || uuid::Uuid::parse_str(&account.credential_id).is_err()
                || account.drive.id.is_empty()
                || account.root_id.is_empty()
                || !account.mount_path.is_absolute()
                || account
                    .mount_path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                || account
                    .mount_path
                    .components()
                    .collect::<PathBuf>()
                    .as_os_str()
                    != account.mount_path.as_os_str()
                || account.poll_seconds < 10
                || account.cache_bytes < 8 * 1024 * 1024
            {
                bail!("invalid account configuration");
            }
            if !ids.insert(&account.id)
                || !labels.insert(&account.label)
                || !paths.insert(&account.mount_path)
            {
                bail!("duplicate account or mount path");
            }
        }
        Ok(())
    }
    fn validate_for_state(&self, state: &Path) -> Result<()> {
        self.validate()?;
        for account in &self.accounts {
            ensure_mount_outside_state_for_saved_account(state, &account.mount_path)?;
        }
        Ok(())
    }
    pub(crate) fn save(&self, state: &Path) -> Result<()> {
        self.save_with(state, |tmp, destination| {
            std::fs::rename(tmp, destination)?;
            Ok(true)
        })?;
        Ok(())
    }

    // A false result leaves the old settings in place. Retry the socket
    // exchange only after releasing the settings lock.
    pub(crate) fn save_for_verified_daemon(
        &self,
        state: &Path,
        verified: Option<&VerifiedDaemon>,
    ) -> Result<bool> {
        self.save_with(state, |tmp, destination| {
            // The caller holds config_lock throughout. Online, the peer owns
            // daemon.lock and can exit during rename, so stage the previous
            // bytes before the last pre-publication check.
            let rollback;
            let _guard;
            if let Some(peer) = verified {
                rollback = stage_settings_rollback(state, destination)?;
                if !peer.unchanged(state)? {
                    return Ok(false);
                }
            } else {
                rollback = None;
                // Offline, exclude startup across rename even if a fork
                // inherits the descriptor.
                _guard = match daemon_lock(state) {
                    Ok(file) => ConfigLock {
                        file,
                        pid: std::process::id(),
                    },
                    Err(error)
                        if error
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) =>
                    {
                        return Ok(false);
                    }
                    Err(error) => return Err(error),
                };
            }
            #[cfg(feature = "test-support")]
            if let Some(hook) = BEFORE_VERIFIED_RENAME.take() {
                hook();
            }
            std::fs::rename(tmp, destination)?;
            if let Some(peer) = verified {
                let check = peer.unchanged(state);
                // Restore on a changed owner or an inconclusive check. Only
                // retry the socket exchange after a durable rollback.
                if !matches!(check, Ok(true)) {
                    match rollback {
                        Some(previous) => std::fs::rename(previous, destination)?,
                        None => std::fs::remove_file(destination)?,
                    }
                    File::open(state)?.sync_all()?;
                    return check;
                }
            }
            Ok(true)
        })
    }

    fn save_with(
        &self,
        state: &Path,
        publish: impl FnOnce(&Path, &Path) -> Result<bool>,
    ) -> Result<bool> {
        self.validate_for_state(state)?;
        let tmp = state.join(format!(".accounts-{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp)?;
            let bytes = serde_json::to_vec_pretty(self)?;
            anyhow::ensure!(bytes.len() <= 1024 * 1024, "account settings exceed limit");
            file.write_all(&bytes)?;
            file.sync_all()?;
            #[cfg(feature = "test-support")]
            if let Some(hook) = BEFORE_SETTINGS_PUBLISH.take() {
                hook();
            }
            if !publish(&tmp, &state.join("accounts.json"))? {
                return Ok(false);
            }
            File::open(state)?.sync_all()?;
            Ok(true)
        })();
        if tmp.exists() {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
}

fn stage_settings_rollback(state: &Path, destination: &Path) -> Result<Option<tempfile::TempPath>> {
    use std::os::unix::fs::PermissionsExt;

    let bytes = match std::fs::read(destination) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // TempPath unlinks an unused copy on every return path.
    let mut previous = tempfile::Builder::new()
        .prefix(&format!(".accounts-rollback-{}.tmp", uuid::Uuid::new_v4()))
        .rand_bytes(0)
        .permissions(std::fs::Permissions::from_mode(0o600))
        .tempfile_in(state)?;
    previous.write_all(&bytes)?;
    previous.as_file().sync_all()?;
    Ok(Some(previous.into_temp_path()))
}

pub fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 48
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
/// Exclusive settings critical section, independent of unrelated inherited FDs.
/// The guard cannot clone its descriptor or transfer unlock ownership to a child.
pub struct ConfigLock {
    file: File,
    pid: u32,
}
impl Drop for ConfigLock {
    fn drop(&mut self) {
        // flock belongs to the open file description: close alone can leave an
        // unrelated fork-before-exec child holding it. Only the acquiring
        // process may end this critical section; a forked guard must not unlock
        // the parent's still-live owner. An unlock error stays conservative.
        if self.pid == std::process::id() {
            let _ = fs2::FileExt::unlock(&self.file);
        }
    }
}
#[cfg(test)]
impl std::os::fd::AsFd for ConfigLock {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        std::os::fd::AsFd::as_fd(&self.file)
    }
}
#[cfg(test)]
impl std::os::fd::AsRawFd for ConfigLock {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(&self.file)
    }
}
pub fn config_lock(state: &Path) -> Result<ConfigLock> {
    private_dir(state)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state.join("settings.lock"))?;
    fs2::FileExt::try_lock_exclusive(&file)
        .context("another Cirrove settings operation is running")?;
    Ok(ConfigLock {
        file,
        pid: std::process::id(),
    })
}
pub fn daemon_lock(state: &Path) -> Result<File> {
    private_dir(state)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state.join("daemon.lock"))?;
    fs2::FileExt::try_lock_exclusive(&file)
        .context("another Cirrove daemon already owns these accounts")?;
    Ok(file)
}

// Probe the same flock as daemon_lock without creating state or holding a
// lock across a control request. A stale lock file alone means nothing.
fn held_daemon_lock(state: &Path) -> Result<Option<std::fs::Metadata>> {
    // A read-only probe must not generate a CLOSE_WRITE on the owner's watch.
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(state.join("daemon.lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("cannot open the Cirrove daemon lock"),
    };
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => {
            fs2::FileExt::unlock(&file)?;
            Ok(None)
        }
        // Stat the exact file we probed, without resolving the path a second time.
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(Some(file.metadata()?)),
        Err(error) => Err(error).context("cannot check the Cirrove daemon lock"),
    }
}

pub fn account_lock(directory: &Path) -> Result<File> {
    private_dir(directory)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(directory.join("owner.lock"))?;
    fs2::FileExt::try_lock_exclusive(&file).context("Cirrove account is still stopping")?;
    Ok(file)
}
pub(crate) fn account_operation(state: &Path, id: &str) -> Result<ConfigLock> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state.join(format!("operation-{id}.lock")))?;
    fs2::FileExt::try_lock_exclusive(&file)
        .context("another operation is changing this account")?;
    Ok(ConfigLock {
        file,
        pid: std::process::id(),
    })
}
/// Why the browser did not start, in words the reader can act on.
///
/// "could not start the browser: No such file or directory (os error 2)" is
/// what a person saw on a fresh Arch install when they pressed Sign in with
/// Microsoft, and it names neither the program nor the package. `xdg-open` is
/// the only way this opens a browser; on Fedora and Debian a desktop pulls it
/// in and it was never missing, which is why the message had never been read by
/// anyone who needed it.
fn browser_failure(error: std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        return anyhow::anyhow!(
            "could not open a browser: xdg-open is not installed. It is in the xdg-utils \
             package on every distribution Cirrove ships for, and signing in needs it."
        );
    }
    anyhow::Error::new(error).context("could not start the browser")
}

fn google_client_secret(
    app: &AppRegistration,
    secret: Option<SecretString>,
) -> Result<Option<SecretString>> {
    let secret = if matches!(
        app,
        AppRegistration::Google { client_id }
            if client_id == cirrove_auth::google::CIRROVE_DESKTOP_CLIENT_ID
    ) {
        Some(
            secret
                .or_else(cirrove_auth::google::bundled_desktop_client_secret)
                .context(
                    "this build lacks Cirrove's Google Desktop OAuth client_secret; use an \
                     official build or choose a custom Desktop OAuth client JSON",
                )?,
        )
    } else {
        secret
    };
    Ok(secret)
}

async fn browser_login_with_secret(
    app: AppRegistration,
    access: AccessMode,
    secret: Option<secrecy::SecretString>,
) -> Result<(Identity, cirrove_auth::Credentials)> {
    let provider_name = match &app {
        AppRegistration::Microsoft { .. } => "Microsoft",
        AppRegistration::Google { .. } => "Google",
        AppRegistration::Dropbox { .. } => "Dropbox",
        AppRegistration::ICloud => bail!("iCloud uses native sign-in"),
        AppRegistration::Nextcloud { .. } => bail!("Nextcloud uses native sign-in"),
        AppRegistration::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
    };
    let pending = PendingLogin::with_access(app, access)
        .await?
        .with_client_secret(secret);
    if access == AccessMode::ReadWrite {
        println!(
            "Requesting write consent. An account with this grant is mounted writable, \
             so applications can change cloud files through it."
        );
    }
    if provider_name == "Google" {
        println!(
            "Google grants {} access to Drive files across your account. Cirrove mounts only the drive you choose. \
             Your name, email, file names, metadata and opened content are stored \
             locally; sign-in credentials stay in your desktop keyring. With write access, edits to ordinary files are sent directly to Google, \
             not to a Cirrove server. Removing a connection retains recoverable local data until you discard it.",
            if access == AccessMode::ReadWrite {
                "read and write"
            } else {
                "read-only"
            }
        );
    }
    println!(
        "Opening {provider_name} sign-in in your browser. Select the account you want to connect."
    );
    let mut child = open_signin_browser(pending.authorization_url().as_str())?;
    await_browser_login(&mut child, pending.finish()).await
}
fn open_signin_browser(url: &str) -> Result<tokio::process::Child> {
    tokio::process::Command::new("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(browser_failure)
}
async fn await_browser_login<T>(
    child: &mut tokio::process::Child,
    login: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::pin!(login);
    tokio::select! {biased;
        result=&mut login=>result,
        status=child.wait()=>{
            // xdg-open ran and gave up. On a desktop with no browser installed
            // at all -- which a minimal Arch is -- that is the whole story, and
            // "check xdg-open" sent the reader to the one thing that was fine.
            if !status.context("browser launcher failed")?.success(){bail!("xdg-open could not open a browser. Check that a web browser is installed and is the default for http and https.");}
            login.await
        }
    }
}
/// Temporarily disables just this account and waits for its owned workers to
/// release credentials before replacing a grant. Other accounts keep running.
/// Where a sign-in records the desired state it is about to overwrite.
///
/// The disable has to be durable, so the intent to undo it has to be durable too,
/// or the two disagree exactly when it matters. Without this, an interrupted run
/// left the account disabled and a *later successful* run inherited that: it read
/// the already-disabled file as the account's own wish and faithfully preserved
/// it, so the drive stayed unmounted through a sign-in that reported nothing
/// wrong. That is the failure this file prevents.
pub(crate) fn restore_marker(state: &Path, id: &str) -> PathBuf {
    state.join(format!("restore-{id}.json"))
}

/// The desired state a sign-in interrupted, if one did.
///
/// Present means some run disabled this account and never put it back, so the
/// `enabled` recorded in settings is that run's leftover rather than anything the
/// user asked for.
pub(crate) fn interrupted_desired_state(state: &Path, id: &str) -> Option<bool> {
    let bytes = std::fs::read(restore_marker(state, id)).ok()?;
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()?
        .get("enabled")?
        .as_bool()
}

fn write_restore_marker(state: &Path, id: &str, enabled: bool) -> Result<()> {
    let path = restore_marker(state, id);
    let temp = state.join(format!(".restore-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(&serde_json::to_vec(
            &serde_json::json!({ "enabled": enabled }),
        )?)?;
        file.sync_all()?;
        std::fs::rename(&temp, &path)?;
        File::open(state)?.sync_all()?;
        Ok(())
    })();
    if temp.exists() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

/// Undo a sign-in that never put an account back, when none is running.
///
/// The daemon does this because the user cannot see what to undo: an interrupted
/// sign-in leaves the account disabled, a disabled account is not mounted, and a
/// missing mount looks like nothing at all. Gated on the per-account operation
/// lock, so it can never fight a sign-in still waiting on a browser -- that lock
/// is held for exactly as long as the disable is meant to last.
pub fn heal_interrupted_sign_ins(state: &Path) -> Result<bool> {
    heal_interrupted_accounts(state, Settings::load(state)?.accounts)
}

fn heal_interrupted_accounts(state: &Path, accounts: Vec<Account>) -> Result<bool> {
    let mut healed = false;
    for account in accounts {
        // This is only a cheap hint. A new marker can wait for the next pass;
        // any present marker is reread after ownership below.
        if !restore_marker(state, &account.id).exists() {
            continue;
        }
        let Ok(_operation) = account_operation(state, &account.id) else {
            continue; // a sign-in is in progress; its own guard owns the restore
        };
        let _lock = config_lock(state)?;
        // The outer inventory is only an identity list. A preference or sign-in
        // may have finished since it was read; neither its marker nor enabled
        // value is authoritative until both locks are held.
        let Some(enabled) = interrupted_desired_state(state, &account.id) else {
            continue;
        };
        let mut settings = Settings::load(state)?;
        let Some(stored) = settings.accounts.iter_mut().find(|a| a.id == account.id) else {
            continue;
        };
        if stored.enabled != enabled {
            stored.enabled = enabled;
            settings.save(state)?;
            healed = true;
            tracing::warn!(
                account = %account.id,
                "restored an account that an interrupted sign-in left disabled"
            );
        }
        let _ = std::fs::remove_file(restore_marker(state, &account.id));
    }
    Ok(healed)
}

/// Puts an account's desired state back after a sign-in attempt.
///
/// Sign-in has to disable the account durably, because that is how the daemon is
/// asked to release the mount, and it then waits on a human in a browser. So the
/// window between disabling and restoring is long and easy to interrupt, and an
/// interrupted run used to leave the account disabled with nothing said: the
/// drive simply stopped being mounted, across reboots, until somebody noticed.
///
/// Restoring from `Drop` closes that for a panic or an early return. It cannot
/// close it for process death, which is why `reauthenticate` says out loud what
/// to run if the attempt does not finish.
struct DesiredState {
    state: PathBuf,
    id: String,
    enabled: bool,
    // The original mode used by rollback if a failed durable commit renamed
    // settings before its final directory sync failed.
    access: Option<AccessMode>,
    credential_id: Option<String>,
    completed: bool,
}
impl DesiredState {
    /// Report durable completion explicitly. Drop is rollback, never success.
    fn complete(self, requested: Option<AccessMode>) -> Result<()> {
        self.complete_with(requested, Settings::save)
    }
    fn complete_with(
        mut self,
        requested: Option<AccessMode>,
        persist: impl FnOnce(&Settings, &Path) -> Result<()>,
    ) -> Result<()> {
        self.restore_with(requested, None, persist)?;
        self.completed = true;
        Ok(())
    }
    fn restore_with(
        &self,
        access: Option<AccessMode>,
        credential_id: Option<&str>,
        persist: impl FnOnce(&Settings, &Path) -> Result<()>,
    ) -> Result<()> {
        let _lock = config_lock(&self.state)?;
        let mut settings = Settings::load(&self.state)?;
        let account = settings
            .accounts
            .iter_mut()
            .find(|a| a.id == self.id)
            .context("account removed during sign-in")?;
        settle(account, self.enabled, access);
        if let Some(key) = credential_id {
            account.credential_id = key.to_owned();
        }
        persist(&settings, &self.state)?;
        // Only after settings are durable; otherwise restart still needs this wish.
        let _ = std::fs::remove_file(restore_marker(&self.state, &self.id));
        Ok(())
    }
    fn rollback(&mut self) -> Result<()> {
        self.rollback_with(Settings::save)
    }
    fn rollback_with(
        &mut self,
        persist: impl FnOnce(&Settings, &Path) -> Result<()>,
    ) -> Result<()> {
        if self.completed {
            return Ok(());
        }
        let result = self.restore_with(self.access, self.credential_id.as_deref(), persist);
        if let Err(ref error) = result {
            tracing::error!(
                %error,
                account = %self.id,
                "could not restore this account's desired state after sign-in; \
                 re-enable it with `cirrove enable <label>`"
            );
        }
        // Prevent Drop from repeating an unverified rollback attempt.
        self.completed = true;
        result
    }
}

/// Independent keyring entries let a settings rename switch the grant and
/// its mode together. The original stays usable until that rename is durable.
async fn complete_reauth(
    desired: DesiredState,
    original: &Account,
    requested: AccessMode,
    vault: &dyn CredentialVault,
    save: impl AsyncFnOnce(&str) -> Result<()>,
    persist: impl FnOnce(&Settings, &Path) -> Result<()>,
) -> Result<()> {
    complete_reauth_with_rollback(
        desired,
        original,
        requested,
        vault,
        save,
        persist,
        Settings::save,
    )
    .await
}

async fn complete_reauth_with_rollback(
    mut desired: DesiredState,
    original: &Account,
    requested: AccessMode,
    vault: &dyn CredentialVault,
    save: impl AsyncFnOnce(&str) -> Result<()>,
    persist: impl FnOnce(&Settings, &Path) -> Result<()>,
    rollback_persist: impl FnOnce(&Settings, &Path) -> Result<()>,
) -> Result<()> {
    let next = uuid::Uuid::new_v4().to_string();
    let result = save(&next)
        .await
        .and_then(|()| desired.restore_with(Some(requested), Some(&next), persist));
    let state = desired.state.clone();
    // A directory sync can fail after rename. Require explicit durability of
    // either forward publication or rollback before deleting any credential; if
    // neither directory sync succeeded, retain both keys in the vault.
    let durable_obsolete = if result.is_ok() {
        desired.completed = true;
        drop(desired);
        (original.credential_id != next).then_some(original.credential_id.as_str())
    } else {
        let rollback_durable = desired
            .rollback_with(|settings, state| {
                if matches!(original.registration, AppRegistration::Google { .. }) {
                    let restored =
                        with_google_tenant(settings, &original.id, &original.identity.tenant_id)?;
                    rollback_persist(&restored, state)
                } else {
                    rollback_persist(settings, state)
                }
            })
            .is_ok();
        drop(desired);
        rollback_durable.then_some(next.as_str())
    };
    if let Some(obsolete) = durable_obsolete {
        let unreferenced = (|| -> Result<bool> {
            let _lock = config_lock(&state)?;
            let settings = Settings::load(&state)?;
            Ok(!settings
                .accounts
                .iter()
                .any(|a| a.credential_id == obsolete))
        })()
        .unwrap_or(false);
        if unreferenced {
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(30), vault.remove(obsolete))
                    .await;
        }
    }
    result
}

impl Drop for DesiredState {
    fn drop(&mut self) {
        let _ = self.rollback();
    }
}

/// Restore an account after a sign-in attempt, adopting the requested permission
/// mode only if that attempt actually succeeded.
///
/// The recorded mode is what `Writeback::new` consults before allowing writes, so
/// recording a mode the credential does not have is worse than refusing the
/// upgrade: writes would be admitted locally and then refused by the provider,
/// after an application believed its save had been accepted. A refused consent, a
/// different account chosen in the browser and an unreadable drive root all land
/// here as `succeeded == false`.
fn settle(account: &mut Account, enabled: bool, granted: Option<AccessMode>) {
    account.enabled = enabled;
    if let Some(access) = granted {
        account.access = access;
    }
}

fn with_google_tenant(settings: &Settings, id: &str, tenant: &str) -> Result<Settings> {
    let mut updated = settings.clone();
    updated
        .accounts
        .iter_mut()
        .find(|a| a.id == id)
        .context("account removed during sign-in")?
        .identity
        .tenant_id = tenant.to_owned();
    Ok(updated)
}

async fn verify_microsoft_connection(graph: &OneDrive, original: &Account) -> Result<()> {
    let root = graph
        .root(&original.drive.id, &CancellationToken::new())
        .await?;
    if root.id != original.root_id {
        bail!("OneDrive root identity changed");
    }
    Ok(())
}

/// Sign in again for an existing account, optionally changing its permission mode.
///
/// `access: None` preserves what the account already has, which is the ordinary
/// case: a grant that expired or was revoked. `Some(mode)` requests a different
/// one, and this is the only way to move an account between read-only and
/// writable. Without it the alternatives were both destructive -- `connect`
/// refuses an existing label or mount path, so upgrading meant deleting the
/// account and re-indexing the drive from nothing.
///
/// The stored mode changes only after the browser grant is validated and the
/// selected drive's root is read back, so a refused or abandoned consent leaves
/// the account exactly as it was.
pub async fn reauthenticate(
    state: PathBuf,
    label: String,
    access: Option<AccessMode>,
) -> Result<()> {
    reauthenticate_with_socket(state, label, access, None).await
}

pub async fn reauthenticate_with_socket(
    state: PathBuf,
    label: String,
    access: Option<AccessMode>,
    socket: Option<&Path>,
) -> Result<()> {
    let original = Settings::load(&state)?
        .accounts
        .into_iter()
        .find(|a| a.label == label)
        .context("unknown account label")?;
    let requested = access.unwrap_or(original.access);
    if matches!(original.registration, AppRegistration::Plugin { .. }) {
        bail!("plugin sign-in requires connect-plugin");
    }
    // Suspending the account also publishes settings. Reject known
    // incompatibilities before disabling the mount or starting sign-in.
    original
        .require_settings_support(&state, socket, requested, &original.identity.tenant_id)
        .await?;
    if matches!(original.registration, AppRegistration::Nextcloud { .. }) {
        return nextcloud::reauthenticate(&state, &original, requested, socket).await;
    }
    let (_operation, desired) = suspend_validated_account(&state, &original)?;
    if desired.enabled != original.enabled {
        println!(
            "{label} was left disabled by an interrupted sign-in; restoring it after this one."
        );
    }
    if desired.enabled {
        println!(
            "{label} is disabled while you sign in. If this does not finish, run \
             `cirrove enable {label}` to put it back."
        );
    }
    let result = async {
        let directory = state.join("accounts").join(&original.id);
        let _owner = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if let Ok(owner) = account_lock(&directory) {
                    break owner;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        })
        .await
        .context("account did not stop; close files in this mount and try again")?;
        // The same question as `begin_connect`, for the same reason: a
        // re-sign-in is a person's minutes too, and a keyring that cannot take
        // the grant afterwards has wasted all of them.
        DesktopVault::reachable().await?;
        let secret = if matches!(original.registration, AppRegistration::Google { .. }) {
            let saved =
                cirrove_auth::saved_client_secret(&DesktopVault, &original.credential_id).await?;
            google_client_secret(&original.registration, saved)?
        } else {
            None
        };
        let (identity, credentials) =
            browser_login_with_secret(original.registration.clone(), requested, secret).await?;
        let google = matches!(original.registration, AppRegistration::Google { .. });
        if (!google && identity.tenant_id != original.identity.tenant_id)
            || (google && identity.subject != original.identity.subject)
            || identity.graph_user_id != original.identity.graph_user_id
        {
            bail!("different account selected; use connect with a new label to add it");
        }
        let tokens = Arc::new(StaticToken(credentials.access_token()));
        match original.registration {
            AppRegistration::Microsoft { .. } => {
                let graph = OneDrive::new(original.id.clone(), tokens)?;
                verify_microsoft_connection(&graph, &original).await?;
            }
            AppRegistration::Google { .. } => {
                let root =
                    GoogleDrive::new(original.id.clone(), original.drive.id.clone(), tokens)?
                        .for_collection(&original.drive)?
                        .root(&CancellationToken::new())
                        .await?;
                if root.id != original.root_id {
                    bail!("Google root identity changed");
                }
            }
            AppRegistration::Dropbox { .. } => {
                let scope = Scope {
                    account: original.id.clone(),
                    provider: cirrove_dropbox::PROVIDER_ID.into(),
                    collection: original.drive.id.clone(),
                };
                let provider = configured_dropbox(&original, tokens)?;
                let cancel = CancellationToken::new();
                if original.is_dropbox_mounted_share() {
                    provider.verify_mounted_share(&cancel).await?;
                } else {
                    provider
                        .children(&scope, &original.root_id, None, &cancel)
                        .await?;
                }
            }
            AppRegistration::ICloud => bail!("iCloud uses native sign-in"),
            AppRegistration::Nextcloud { .. } => bail!("Nextcloud uses native sign-in"),
            AppRegistration::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
        }
        original
            .require_settings_support(&state, socket, requested, &identity.tenant_id)
            .await?;
        complete_reauth(
            desired,
            &original,
            requested,
            &DesktopVault,
            async |key| save_credentials(&DesktopVault, key, &credentials).await,
            |settings, state| {
                if google {
                    // Pre-Workspace accounts have no tenant. Only a fresh signed
                    // identity for the same subject may set or clear it.
                    with_google_tenant(settings, &original.id, &identity.tenant_id)?.save(state)
                } else {
                    settings.save(state)
                }
            },
        )
        .await
    }
    .await;
    result?;
    println!("{label} is signed in again; permission is now {requested:?}.");
    Ok(())
}

/// Native reauthentication intent captured before password/2FA entry.
/// The exact original settings are revalidated under the account operation lock
/// after same-account session validation. Dropping this pending intent changes
/// neither settings nor the mounted account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ICloudFinishStage {
    CheckingDrive,
    SavingAndMounting,
}

pub struct PendingICloudReauthentication {
    state: PathBuf,
    original: Account,
    requested: Option<AccessMode>,
}

pub fn begin_reauthenticate_icloud(
    state: PathBuf,
    label: String,
    requested: Option<AccessMode>,
) -> Result<PendingICloudReauthentication> {
    let original = Settings::load(&state)?
        .accounts
        .into_iter()
        .find(|account| account.label == label)
        .context("unknown account label")?;
    if !matches!(original.registration, AppRegistration::ICloud) {
        bail!("this operation requires an iCloud connection");
    }
    Ok(PendingICloudReauthentication {
        state,
        original,
        requested,
    })
}

impl PendingICloudReauthentication {
    pub fn account_id(&self) -> &str {
        &self.original.id
    }

    pub fn apple_id(&self) -> &str {
        &self.original.identity.username
    }

    /// Apple grants a native session; this is Cirrove's local access policy,
    /// not a narrower Apple OAuth permission.
    pub fn access(&self) -> AccessMode {
        self.requested.unwrap_or(self.original.access)
    }

    pub async fn finish(self, session: ICloudReadSession) -> Result<()> {
        self.finish_with_progress(session, |_| {}).await
    }

    pub async fn finish_with_progress(
        self,
        mut session: ICloudReadSession,
        mut progress: impl FnMut(ICloudFinishStage),
    ) -> Result<()> {
        progress(ICloudFinishStage::CheckingDrive);
        DesktopVault::reachable().await?;
        session
            .list_root()
            .await
            .context("iCloud Drive root is unavailable")?;
        let snapshot = session.session_snapshot()?;
        self.validate_snapshot(&snapshot)?;
        progress(ICloudFinishStage::SavingAndMounting);
        let Self {
            state,
            original,
            requested,
        } = self;

        let (_operation, desired) = suspend_validated_account(&state, &original)?;
        let result = save_reauthenticated_icloud_session(&state, &original, snapshot).await;
        complete_icloud_session_save(desired, requested, result)
    }

    fn validate_snapshot(&self, snapshot: &SecretString) -> Result<()> {
        ICloudReadSession::from_session_snapshot(snapshot, &self.original.identity.username)
            .context("a different Apple account signed in")?;
        Ok(())
    }
}

async fn save_reauthenticated_icloud_session(
    state: &Path,
    original: &Account,
    snapshot: SecretString,
) -> Result<()> {
    let directory = state.join("accounts").join(&original.id);
    let owner = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if let Ok(owner) = account_lock(&directory) {
                break owner;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    })
    .await
    .context("account did not stop; close files in this mount and try again")?;
    // The account has one sealed session file whose authenticated
    // binding includes this key ID. Rotating only the keyring entry
    // would invalidate the file, and removing it would delete the session.
    SealedSessionVault::new(state, &original.id)?
        .save_owned(&original.credential_id, snapshot, &owner)
        .await
}

fn complete_icloud_session_save(
    desired: DesiredState,
    requested: Option<AccessMode>,
    saved: Result<()>,
) -> Result<()> {
    match saved {
        Ok(()) => desired.complete(requested),
        Err(error) => {
            drop(desired);
            Err(error)
        }
    }
}

/// Compatibility wrapper for callers that already hold an authenticated session.
/// Ordinary reauthentication preserves mode. New interactive callers should
/// capture `begin_reauthenticate_icloud` before collecting password and 2FA.
pub async fn reauthenticate_icloud_with_session(
    state: PathBuf,
    label: String,
    session: ICloudReadSession,
) -> Result<()> {
    begin_reauthenticate_icloud(state, label, None)?
        .finish(session)
        .await
}
/// Check the exact settings snapshot under both locks before suspending a mount.
/// Refuse a changed account before saving credentials or changing desired state.
fn suspend_validated_account(
    state: &Path,
    original: &Account,
) -> Result<(ConfigLock, DesiredState)> {
    let operation = account_operation(state, &original.id)?;
    let lock = config_lock(state)?;
    let mut settings = Settings::load(state)?;
    let account = settings
        .accounts
        .iter_mut()
        .find(|account| account.id == original.id)
        .context("account removed during sign-in")?;
    if serde_json::to_value(&*account)? != serde_json::to_value(original)? {
        bail!("account changed during sign-in; try again");
    }
    let enabled = interrupted_desired_state(state, &original.id).unwrap_or(account.enabled);
    write_restore_marker(state, &original.id, enabled)?;
    let desired = DesiredState {
        state: state.into(),
        id: original.id.clone(),
        enabled,
        access: Some(original.access),
        credential_id: Some(original.credential_id.clone()),
        completed: false,
    };
    account.enabled = false;
    let disabled = settings.save(state);
    // Drop rollback must never try to acquire the lock still held here.
    drop(lock);
    disabled?;
    Ok((operation, desired))
}

pub fn provider(account: &Account) -> Result<Arc<dyn ReadProvider>> {
    provider_with_state(account, &crate::state_dir()?)
}

pub fn provider_with_state(account: &Account, state: &Path) -> Result<Arc<dyn ReadProvider>> {
    match account.registration {
        AppRegistration::Microsoft { .. } => Ok(onedrive_provider(account)?),
        AppRegistration::Google { .. } => Ok(google_provider(account)?),
        AppRegistration::Dropbox { .. } => Ok(dropbox_provider(account, AccessMode::ReadOnly)?),
        AppRegistration::Nextcloud { .. } => Ok(nextcloud::provider(account)?),
        AppRegistration::Plugin { .. } => bail!("plugin providers require asynchronous startup"),
        AppRegistration::ICloud => {
            let scope = Scope {
                account: account.id.clone(),
                provider: "icloud".into(),
                collection: account.drive.id.clone(),
            };
            Ok(Arc::new(
                ICloudDrive::on_demand_from_sealed_session(
                    scope,
                    account.identity.username.clone(),
                    account.credential_id.clone(),
                    state,
                )?
                .with_package_artifacts(state, account.cache_bytes)?,
            ))
        }
    }
}
pub(crate) fn provider_with_owned_state(
    account: &Account,
    state: &Path,
    owner: Arc<File>,
) -> Result<Arc<dyn ReadProvider>> {
    if !matches!(account.registration, AppRegistration::ICloud) {
        bail!("owned session writeback requires an iCloud account");
    }
    let scope = Scope {
        account: account.id.clone(),
        provider: "icloud".into(),
        collection: account.drive.id.clone(),
    };
    Ok(Arc::new(
        ICloudDrive::on_demand_from_owned_sealed_session(
            scope,
            account.identity.username.clone(),
            account.credential_id.clone(),
            state,
            owner,
        )?
        .with_package_artifacts(state, account.cache_bytes)?,
    ))
}

fn oauth_broker(account: &Account, required: AccessMode) -> Result<TokenBroker> {
    let broker = TokenBroker::new(
        account.registration.clone(),
        account.identity.clone(),
        account.credential_id.clone(),
        Arc::new(DesktopVault),
    )?;
    if required == AccessMode::ReadWrite {
        anyhow::ensure!(
            account.access == AccessMode::ReadWrite,
            "write access required"
        );
        Ok(broker.require_write_access())
    } else {
        Ok(broker)
    }
}

/// A sign-in can replace the grant and stop before updating settings. Check
/// its recorded scope under account ownership, without refreshing a token or
/// requiring connectivity. The shared broker also enforces it on token use.
pub(crate) async fn check_write_grant(account: &Account) -> Result<()> {
    use secrecy::ExposeSecret;
    #[derive(Deserialize)]
    struct Grant {
        access: AccessMode,
        provider: Option<String>,
    }
    if !matches!(
        account.registration,
        AppRegistration::Microsoft { .. }
            | AppRegistration::Google { .. }
            | AppRegistration::Dropbox { .. }
    ) {
        return Ok(());
    }
    let encoded = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        DesktopVault.load(&account.credential_id),
    )
    .await
    .context("desktop keyring operation timed out")??
    .context("missing credential for writable mount")?;
    let grant: Grant = serde_json::from_str(encoded.expose_secret())
        .map_err(|_| anyhow::anyhow!("could not verify saved write access"))?;
    anyhow::ensure!(
        grant.access == AccessMode::ReadWrite
            && grant.provider.as_deref().unwrap_or("onedrive")
                == account.registration.provider_id(),
        "credential lacks write access for this provider, sign in again"
    );
    Ok(())
}

pub fn google_provider(account: &Account) -> Result<Arc<GoogleDrive>> {
    google_adapter(account, AccessMode::ReadOnly)
}

fn google_adapter(account: &Account, required: AccessMode) -> Result<Arc<GoogleDrive>> {
    if !matches!(account.registration, AppRegistration::Google { .. }) {
        bail!("this operation requires a Google Drive connection");
    }
    let broker = oauth_broker(account, required)?;
    Ok(Arc::new(
        GoogleDrive::new(
            account.id.clone(),
            account.drive.id.clone(),
            Arc::new(broker),
        )?
        .for_collection(&account.drive)?,
    ))
}
fn dropbox_provider(account: &Account, required: AccessMode) -> Result<Arc<DropboxProvider>> {
    account.validate_dropbox_collection()?;
    let broker = oauth_broker(account, required)?;
    Ok(Arc::new(configured_dropbox(account, Arc::new(broker))?))
}

fn configured_dropbox(account: &Account, tokens: Arc<dyn TokenSource>) -> Result<DropboxProvider> {
    let provider = if account.is_dropbox_mounted_share() {
        DropboxProvider::new_mounted_share(
            account.id.clone(),
            account.identity.tenant_id.clone(),
            account.drive.id.clone(),
            account.root_id.clone(),
            tokens,
        )?
    } else {
        DropboxProvider::new(account.id.clone(), account.drive.id.clone(), tokens)?
    };
    let writable = account.access == AccessMode::ReadWrite;
    Ok(provider
        .with_write_access(writable)
        .with_native_sharing(writable))
}

pub fn write_provider(account: &Account) -> Result<Arc<dyn crate::writable::WriteProvider>> {
    Ok(writable_adapters(account)?.1)
}

pub(crate) fn writable_adapters(
    account: &Account,
) -> Result<(
    Arc<dyn ReadProvider>,
    Arc<dyn crate::writable::WriteProvider>,
)> {
    fn shared<T: ReadProvider + crate::writable::WriteProvider + 'static>(
        adapter: Arc<T>,
    ) -> (
        Arc<dyn ReadProvider>,
        Arc<dyn crate::writable::WriteProvider>,
    ) {
        (adapter.clone(), adapter)
    }
    anyhow::ensure!(
        account.access == AccessMode::ReadWrite,
        "write access required"
    );
    Ok(match account.registration {
        AppRegistration::Microsoft { .. } => {
            shared(onedrive_adapter(account, AccessMode::ReadWrite)?)
        }
        AppRegistration::Google { .. } => shared(google_adapter(account, AccessMode::ReadWrite)?),
        AppRegistration::Dropbox { .. } => {
            shared(dropbox_provider(account, AccessMode::ReadWrite)?)
        }
        AppRegistration::Nextcloud { .. } => shared(nextcloud::provider(account)?),
        AppRegistration::ICloud => bail!("iCloud writes require the account journal context"),
        AppRegistration::Plugin { .. } => bail!("plugin providers require asynchronous startup"),
    })
}
/// The iCloud router needs the journal and metadata owned by this mount.
/// Ordinary iCloud writes use this context-bound factory; the context-free
/// factory must never construct a writer without its journal and metadata.
pub fn write_provider_with_context(
    account: &Account,
    context: &crate::manager::WriteContext,
) -> Result<Arc<dyn crate::writable::WriteProvider>> {
    if matches!(account.registration, AppRegistration::ICloud) {
        return Ok(Arc::new(crate::icloud_writes::ICloudWriteProvider::new(
            account, context,
        )?));
    }
    write_provider(account)
}
/// Microsoft-only validation and write workers must refuse other accounts before
/// loading credentials or making a request.
pub fn onedrive_provider(account: &Account) -> Result<Arc<OneDrive>> {
    onedrive_adapter(account, AccessMode::ReadOnly)
}

fn onedrive_adapter(account: &Account, required: AccessMode) -> Result<Arc<OneDrive>> {
    if !matches!(account.registration, AppRegistration::Microsoft { .. }) {
        bail!("this operation requires a OneDrive connection");
    }
    let broker = oauth_broker(account, required)?;
    let graph = OneDrive::new(account.id.clone(), Arc::new(broker))?
        .with_mounted_drive(&account.drive.id)
        .with_checkout_identity(&account.identity.graph_user_id, &account.identity.tenant_id);
    // The read-session path is the default since 2026-09-10. This is the escape
    // hatch, not an opt-in: a tenant that misbehaves under sessions can be put
    // back on per-block revalidation without a rebuild, and the variable is read
    // here rather than baked in so that the fallback survives a restart.
    let graph = match std::env::var_os("CIRROVE_CONSERVATIVE_READS") {
        Some(value) if value == "1" => graph.without_read_sessions(),
        _ => graph,
    };
    Ok(Arc::new(graph))
}
/// The adapter with the read-session path selected regardless of environment.
///
/// The builder consumes the adapter, so a measurement cannot flip an existing
/// `Arc<OneDrive>`; it has to be constructed this way from the start. This and
/// its conservative twin exist so an A/B arm names itself instead of inheriting
/// whatever the default happens to be, which is what makes the comparison
/// survive a change to that default.
pub fn read_session_provider(account: &Account) -> Result<Arc<OneDrive>> {
    Ok(Arc::new(base_provider(account)?.with_read_sessions()))
}
/// The control arm: per-cache-block revalidation, environment ignored.
pub fn conservative_read_provider(account: &Account) -> Result<Arc<OneDrive>> {
    Ok(Arc::new(base_provider(account)?.without_read_sessions()))
}
fn base_provider(account: &Account) -> Result<OneDrive> {
    if !matches!(account.registration, AppRegistration::Microsoft { .. }) {
        bail!("this operation requires a OneDrive connection");
    }
    let broker = TokenBroker::new(
        account.registration.clone(),
        account.identity.clone(),
        account.credential_id.clone(),
        Arc::new(DesktopVault),
    )?;
    Ok(OneDrive::new(account.id.clone(), Arc::new(broker))?
        .with_mounted_drive(&account.drive.id)
        .with_checkout_identity(&account.identity.graph_user_id, &account.identity.tenant_id))
}
/// Refuse to migrate a store that a running daemon is using.
///
/// Opening a store migrates it, and a daemon built before that schema then
/// cannot read its own index: its feeds go offline with "local metadata
/// operation failed" while the mount stays up, which looks like a network fault
/// rather than what it is. Any tool sharing a state directory with a running
/// service has to check before it opens, not after.
///
/// This exists because it happened. A pin command run against a live state
/// directory migrated the account it was only meant to report an error about.
fn refuse_to_migrate_under_a_running_daemon(state: &Path, db: &Path) -> Result<()> {
    if daemon_lock(state).is_ok() {
        return Ok(()); // nothing is running; migrating on open is the normal path
    }
    let version = match cirrove_store::schema_version(db) {
        Ok(version) => version,
        // Absent really is nothing to migrate. Present and unreadable is a
        // different thing and must not borrow that answer: a daemon is running,
        // and a guard that opens the gate whenever it cannot see is worse than
        // no guard, because the caller believes it was checked. SQLite can fail
        // this read for reasons that pass -- a busy database, a hot journal, no
        // descriptors left -- and every one of them used to disable the refusal
        // silently.
        Err(_) if !db.exists() => return Ok(()),
        Err(error) => bail!(
            "a daemon is running and this account's index at {} could not be read \
             to check its schema ({error}). Refusing rather than guessing: opening \
             it here may migrate it and stop that daemon reading its own metadata. \
             Stop cirroved and try again.",
            db.display()
        ),
    };
    if version < cirrove_store::SCHEMA_VERSION {
        bail!(
            "this account's index is at schema {version} and this build writes {}. \
             A daemon is running and was built for {version}; opening the index here would \
             migrate it and stop that daemon reading its own metadata. \
             Install the matching build and restart cirroved first.",
            cirrove_store::SCHEMA_VERSION
        );
    }
    Ok(())
}
/// Record or release a pin from outside the daemon.
///
/// Writes the registry directly rather than commanding the running service. The
/// daemon re-reads reservations on its status cycle, so a pin made here takes
/// effect within seconds without a control verb, and one made while no daemon
/// runs is already in place when the next mount reads pins at construction.
///
/// The account operation lock is held for the write, so this cannot interleave
/// with a sign-in that is changing the same account.
pub fn set_pin(
    state: &Path,
    label: &str,
    item: &str,
    recursive: bool,
    bytes: Option<u64>,
) -> Result<String> {
    let account = Settings::load(state)?
        .accounts
        .into_iter()
        .find(|a| a.label == label)
        .context("unknown account")?;
    let _operation = account_operation(state, &account.id)?;
    let directory = state.join("accounts").join(&account.id);
    let scope = cirrove_core::Scope {
        account: account.id.clone(),
        provider: account.registration.provider_id().into(),
        collection: account.drive.id.clone(),
    };
    let key = serde_json::to_string(&scope)?;
    let db = directory.join("metadata.db");
    refuse_to_migrate_under_a_running_daemon(state, &db)?;
    let mut store = cirrove_store::Store::open(db)?;
    let reserved = match bytes {
        Some(bytes) => bytes,
        // Taken from the local index rather than the provider: pinning should not
        // need the network, and an item nobody has indexed is one whose size this
        // command cannot honestly guess.
        None => {
            store
                .node(&scope, item)?
                .context("item is not in the local index; pass --bytes to pin it anyway")?
                .size
        }
    };
    let headroom = (account.cache_bytes / 10)
        .max(8 * 4 * 1024 * 1024)
        .min(account.cache_bytes);
    let budget = account.cache_bytes.saturating_sub(headroom);
    match store.pin(&key, item, recursive, reserved, budget)? {
        Ok(pin) => Ok(format!(
            "pinned {} reserving {} bytes{}",
            pin.item,
            pin.reserved,
            if pin.recursive { ", recursively" } else { "" }
        )),
        Err(refusal) => bail!("{refusal}"),
    }
}
pub fn clear_pin(state: &Path, label: &str, item: &str) -> Result<String> {
    let account = Settings::load(state)?
        .accounts
        .into_iter()
        .find(|a| a.label == label)
        .context("unknown account")?;
    let _operation = account_operation(state, &account.id)?;
    let scope = cirrove_core::Scope {
        account: account.id.clone(),
        provider: account.registration.provider_id().into(),
        collection: account.drive.id.clone(),
    };
    let key = serde_json::to_string(&scope)?;
    let db = state.join("accounts").join(&account.id).join("metadata.db");
    refuse_to_migrate_under_a_running_daemon(state, &db)?;
    let mut store = cirrove_store::Store::open(db)?;
    Ok(if store.unpin(&key, item)? {
        format!("released {item}")
    } else {
        format!("{item} was not pinned")
    })
}
/// Complete browser sign-in, display verified identity and let the caller choose a
/// drive. Persistence happens only after the selected drive's root is verified.
/// A sign-in that has happened and a drive that has not yet been chosen.
///
/// `connect` used to do both in one call and ask for the drive on stdin, which
/// a window cannot answer. Split, the window shows the drives and finishes with
/// the one the user picks; the CLI does the same with a prompt. Nothing is saved
/// until `finish`: dropping this forgets the grant, which is the right outcome
/// for a sign-in the user walked away from.
pub struct PendingConnection {
    state: PathBuf,
    label: String,
    app: AppRegistration,
    mount_path: PathBuf,
    access: AccessMode,
    id: String,
    identity: Identity,
    credentials: cirrove_auth::Credentials,
    provider: ConnectionProvider,
    drives: Vec<DriveInfo>,
}
enum ConnectionProvider {
    Microsoft(OneDrive),
    Google(GoogleDrive),
    Dropbox(Box<DropboxProvider>),
    DropboxShares(Vec<MountedShare>),
}
impl PendingConnection {
    /// Who signed in.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }
    /// The drives this account can mount, the default Documents drive first.
    pub fn drives(&self) -> &[DriveInfo] {
        &self.drives
    }
    /// Save the account with this drive. A drive not in the list is looked up,
    /// so a caller who knows an id can name one the listing missed.
    pub async fn finish(self, drive_id: &str) -> Result<Account> {
        self.finish_with_socket(drive_id, None).await
    }

    pub async fn finish_with_socket(
        self,
        drive_id: &str,
        socket: Option<&Path>,
    ) -> Result<Account> {
        let cancel = CancellationToken::new();
        let (drive, root_id, poll_seconds) = match &self.provider {
            ConnectionProvider::Microsoft(graph) => {
                let drive = match self.drives.iter().find(|d| d.id == drive_id) {
                    Some(drive) => drive.clone(),
                    None => graph.drive(drive_id, &cancel).await?,
                };
                let root = graph.root(&drive.id, &cancel).await?;
                (drive, root.id, 30)
            }
            ConnectionProvider::Google(google) => {
                let drive = self
                    .drives
                    .iter()
                    .find(|d| d.id == drive_id)
                    .cloned()
                    .context("Google drive was not offered at sign-in")?;
                let root = google.clone().for_collection(&drive)?.root(&cancel).await?;
                if root.id != drive.id {
                    bail!("Google root identity changed");
                }
                (drive, root.id, 30)
            }
            ConnectionProvider::Dropbox(dropbox) => {
                let drive = self
                    .drives
                    .iter()
                    .find(|drive| drive.id == drive_id)
                    .cloned()
                    .context("Dropbox home was not offered at sign-in")?;
                let scope = Scope {
                    account: self.id.clone(),
                    provider: cirrove_dropbox::PROVIDER_ID.into(),
                    collection: drive.id.clone(),
                };
                dropbox
                    .children(&scope, DROPBOX_ROOT_ID, None, &cancel)
                    .await?;
                (drive, DROPBOX_ROOT_ID.into(), 300)
            }
            ConnectionProvider::DropboxShares(shares) => {
                let share = shares
                    .iter()
                    .find(|share| share.namespace == drive_id)
                    .context("Dropbox shared folder was not offered at sign-in")?;
                let drive = self
                    .drives
                    .iter()
                    .find(|drive| drive.id == drive_id)
                    .cloned()
                    .context("missing Dropbox shared-folder selection")?;
                let provider = DropboxProvider::new_mounted_share(
                    self.id.clone(),
                    self.identity.tenant_id.clone(),
                    share.namespace.clone(),
                    share.mount_id.clone(),
                    Arc::new(StaticToken(self.credentials.access_token())),
                )?
                .with_write_access(self.access == AccessMode::ReadWrite);
                provider.verify_mounted_share(&cancel).await?;
                (drive, provider.root_id().to_owned(), 300)
            }
        };
        if self.mount_path.exists() && std::fs::read_dir(&self.mount_path)?.next().is_some() {
            bail!("mount directory must be empty");
        }
        let account = Account {
            id: self.id,
            label: self.label,
            registration: self.app,
            identity: self.identity,
            credential_id: uuid::Uuid::new_v4().to_string(),
            access: self.access,
            drive,
            root_id,
            mount_path: self.mount_path,
            enabled: true,
            poll_seconds,
            cache_bytes: 5 * 1024 * 1024 * 1024,
        };
        save_oauth_connection(
            &self.state,
            socket,
            account,
            &self.credentials,
            &DesktopVault,
        )
        .await
    }
}

async fn save_oauth_connection(
    state: &Path,
    socket: Option<&Path>,
    account: Account,
    credentials: &cirrove_auth::Credentials,
    vault: &dyn CredentialVault,
) -> Result<Account> {
    account
        .require_settings_support(state, socket, account.access, &account.identity.tenant_id)
        .await?;
    // Store the grant before acquiring the settings lock. Keyring awaits
    // and cleanup never span a shared filesystem configuration lock.
    save_credentials(vault, &account.credential_id, credentials).await?;
    let saved = (|| -> Result<()> {
        let _lock = config_lock(state)?;
        let mut settings = Settings::load(state)?;
        if settings
            .accounts
            .iter()
            .any(|a| a.label == account.label || a.mount_path == account.mount_path)
        {
            bail!("account settings changed during sign-in; try another label or path");
        }
        settings.accounts.push(account.clone());
        settings.save(state)
    })();
    if let Err(error) = saved {
        let _ = vault.remove(&account.credential_id).await;
        return Err(error);
    }
    Ok(account)
}
/// Persist an already authenticated native Apple session as a read-only drive.
/// The caller collects the password and trusted-device code locally; neither
/// is passed here. Apple requests and keyring awaits finish before the shared
/// settings lock is acquired.
pub async fn connect_icloud_with_session(
    state: PathBuf,
    label: String,
    mount_path: PathBuf,
    apple_id: String,
    session: ICloudReadSession,
) -> Result<Account> {
    connect_icloud_with_session_and_access(
        state,
        label,
        mount_path,
        apple_id,
        session,
        AccessMode::ReadOnly,
    )
    .await
}

/// Explicit native connection policy. Defaults remain in the compatibility
/// wrapper; password/2FA callers carry their selected mode to this final step.
/// Writes require explicit selection; the compatibility wrapper stays read-only.
pub async fn connect_icloud_with_session_and_access(
    state: PathBuf,
    label: String,
    mount_path: PathBuf,
    apple_id: String,
    session: ICloudReadSession,
    access: AccessMode,
) -> Result<Account> {
    connect_icloud_with_session_and_access_progress(
        state,
        label,
        mount_path,
        apple_id,
        session,
        access,
        |_| {},
    )
    .await
}

pub async fn connect_icloud_with_session_and_access_progress(
    state: PathBuf,
    label: String,
    mount_path: PathBuf,
    apple_id: String,
    mut session: ICloudReadSession,
    access: AccessMode,
    mut progress: impl FnMut(ICloudFinishStage),
) -> Result<Account> {
    if !valid_label(&label) {
        bail!("use a label of 1–48 letters, digits, hyphens or underscores");
    }
    let apple_id = apple_id.trim().to_lowercase();
    let subject = probe_session_key(&apple_id)?;
    ensure_mount_outside_state(&state, &mount_path)?;
    crate::manager::validate_mount_directory(&mount_path)?;
    let mount_path = std::fs::canonicalize(mount_path)?;
    {
        let _lock = config_lock(&state)?;
        let settings = Settings::load(&state)?;
        if settings
            .accounts
            .iter()
            .any(|account| account.label == label || account.mount_path == mount_path)
        {
            bail!("this label or mount path is already configured");
        }
    }
    progress(ICloudFinishStage::CheckingDrive);
    DesktopVault::reachable().await?;
    session
        .list_root()
        .await
        .context("iCloud Drive root is unavailable")?;
    let snapshot = session.session_snapshot()?;
    ICloudReadSession::from_session_snapshot(&snapshot, &apple_id)
        .context("signed-in Apple account does not match the selected identifier")?;
    progress(ICloudFinishStage::SavingAndMounting);
    let account = Account {
        id: uuid::Uuid::new_v4().to_string(),
        label,
        registration: AppRegistration::ICloud,
        identity: Identity {
            tenant_id: String::new(),
            subject,
            username: apple_id,
            graph_user_id: String::new(),
            display_name: "iCloud Drive".into(),
        },
        credential_id: uuid::Uuid::new_v4().to_string(),
        access,
        drive: DriveInfo {
            id: "drive".into(),
            name: "iCloud Drive".into(),
            drive_type: "icloud_drive".into(),
            web_url: "https://www.icloud.com/iclouddrive".into(),
        },
        root_id: ROOT_ID.into(),
        mount_path,
        enabled: true,
        poll_seconds: 60,
        cache_bytes: 5 * 1024 * 1024 * 1024,
    };
    let sealed = SealedSessionVault::new(&state, &account.id)?;
    save_native_connection_owned(state, account.clone(), snapshot, Arc::new(sealed)).await?;
    Ok(account)
}

// Persistence owns its inputs independently of the interactive waiter. Dropping
// that waiter before credential save finishes cancels publication, but does not
// interrupt credential readback or cleanup. Once the synchronous settings commit
// starts, it completes and preserves uncertain-publication retention semantics.
async fn save_native_connection_owned(
    state: PathBuf,
    account: Account,
    snapshot: SecretString,
    vault: Arc<dyn CredentialVault>,
) -> Result<()> {
    let (send, receive) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = save_native_connection_with(
            &state,
            &account,
            snapshot,
            vault.as_ref(),
            |settings, location| {
                if send.is_closed() {
                    bail!("connection cancelled before settings publication");
                }
                settings.save(location)
            },
        )
        .await;
        let _ = send.send(result);
    });
    receive
        .await
        .context("connection persistence task did not finish")?
}

async fn save_native_connection_with(
    state: &Path,
    account: &Account,
    snapshot: SecretString,
    vault: &dyn CredentialVault,
    persist: impl FnOnce(&Settings, &Path) -> Result<()>,
) -> Result<()> {
    // Validate the candidate identity before any
    // credential write. The final locked check still detects concurrent edits.
    Settings {
        version: 2,
        accounts: vec![account.clone()],
    }
    .validate()?;
    let credential_saved = if matches!(account.registration, AppRegistration::Plugin { .. }) {
        cirrove_auth::save_raw_secret(vault, &account.credential_id, snapshot).await
    } else {
        vault.save(&account.credential_id, snapshot).await
    };
    let mut safe_to_remove = false;
    let saved = (|| -> Result<()> {
        let _lock = config_lock(state)?;
        let mut settings = Settings::load(state)?;
        let references_session = |existing: &Account| {
            existing.id == account.id || existing.credential_id == account.credential_id
        };
        safe_to_remove = !settings.accounts.iter().any(references_session);
        credential_saved?;
        if settings.accounts.iter().any(|existing| {
            existing.label == account.label || existing.mount_path == account.mount_path
        }) {
            bail!("account settings changed during sign-in; try another label or path");
        }
        settings.accounts.push(account.clone());
        let result = persist(&settings, state);
        if result.is_err() {
            // An error after atomic rename can leave the enabled account
            // published. Keep its session; an uncertain readback is not proof
            // that removing credentials is safe. Check under the same lock.
            safe_to_remove = Settings::load(state)
                .map(|published| !published.accounts.iter().any(references_session))
                .unwrap_or(false);
        }
        result
    })();
    if let Err(error) = saved {
        if safe_to_remove {
            let _ = vault.remove(&account.credential_id).await;
        }
        return Err(error);
    }
    Ok(())
}
/// Check the label and mount path, sign in through the browser, and list the
/// drives. The account is not saved until `PendingConnection::finish`.
pub async fn begin_connect(
    state: PathBuf,
    label: String,
    app: AppRegistration,
    mount_path: PathBuf,
    access: AccessMode,
) -> Result<PendingConnection> {
    begin_connect_with_secret(
        state,
        label,
        app,
        mount_path,
        access,
        None,
        DriveSelection::List,
    )
    .await
}

pub async fn begin_connect_dropbox_shared(
    state: PathBuf,
    label: String,
    client_id: String,
    mount_path: PathBuf,
) -> Result<PendingConnection> {
    begin_connect_dropbox_shared_with_access(
        state,
        label,
        client_id,
        mount_path,
        AccessMode::ReadOnly,
    )
    .await
}

pub async fn begin_connect_dropbox_shared_with_access(
    state: PathBuf,
    label: String,
    client_id: String,
    mount_path: PathBuf,
    access: AccessMode,
) -> Result<PendingConnection> {
    begin_connect_dropbox_shared_with_socket(state, label, client_id, mount_path, access, None)
        .await
}

pub async fn begin_connect_dropbox_shared_with_socket(
    state: PathBuf,
    label: String,
    client_id: String,
    mount_path: PathBuf,
    access: AccessMode,
    socket: Option<&Path>,
) -> Result<PendingConnection> {
    require_daemon_capability(&state, socket, dropbox_share_capability(access)).await?;
    begin_connect_with_secret(
        state,
        label,
        AppRegistration::Dropbox { client_id },
        mount_path,
        access,
        None,
        DriveSelection::DropboxShares,
    )
    .await
}

fn dropbox_share_capability(access: AccessMode) -> &'static str {
    match access {
        AccessMode::ReadOnly => crate::DROPBOX_MOUNTED_SHARES_CAPABILITY,
        AccessMode::ReadWrite => crate::DROPBOX_WRITABLE_MOUNTED_SHARES_CAPABILITY,
    }
}

#[derive(Debug)]
pub(crate) struct VerifiedDaemon {
    watch: std::os::fd::OwnedFd,
    pid: i32,
    start_ticks: u64,
    lock_fd: u32,
    lock_id: (u64, u64),
    socket: PathBuf,
    socket_id: (u64, u64),
}

fn file_id(meta: &std::fs::Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

fn start_ticks(pid: i32) -> Result<u64> {
    // Field 2 (comm) can itself contain spaces and closing parentheses.
    let stat = std::fs::read(format!("/proc/{pid}/stat"))?;
    let fields = stat
        .rsplit(|&b| b == b')')
        .next()
        .context("missing process stat")?;
    Ok(std::str::from_utf8(fields)?
        .split_ascii_whitespace()
        .nth(22 - 3)
        .context("missing process start time")?
        .parse()?)
}

fn owns_flock(pid: i32, fd: u32, lock_id: (u64, u64)) -> bool {
    // Another descriptor can still refer to the same inode after unlock.
    std::fs::metadata(format!("/proc/{pid}/fd/{fd}")).is_ok_and(|meta| file_id(&meta) == lock_id)
        && std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")).is_ok_and(|info| {
            info.lines().any(|line| {
                let mut fields = line.split_ascii_whitespace();
                fields.next() == Some("lock:")
                    && fields.nth(1) == Some("FLOCK")
                    && fields.next() == Some("ADVISORY")
                    && fields.next() == Some("WRITE")
                    && fields.next().and_then(|owner| owner.parse().ok()) == Some(pid)
            })
        })
}

impl VerifiedDaemon {
    fn peer(
        stream: &tokio::net::UnixStream,
        watch: std::os::fd::OwnedFd,
        lock: &std::fs::Metadata,
        socket: &Path,
        socket_id: (u64, u64),
    ) -> Result<Option<Self>> {
        let pid = stream
            .peer_cred()?
            .pid()
            .context("missing Cirrove service peer PID")?;
        let start_ticks = start_ticks(pid)?;
        let lock_id = file_id(lock);
        let descriptors = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .context("cannot verify the Cirrove service's open files")?;
        for entry in descriptors {
            // Unrelated descriptors may close mid-scan.
            let lock_fd = entry?.file_name().to_string_lossy().parse()?;
            if owns_flock(pid, lock_fd, lock_id) {
                return Ok(Some(Self {
                    watch,
                    pid,
                    start_ticks,
                    lock_fd,
                    lock_id,
                    socket: socket.to_owned(),
                    socket_id,
                }));
            }
        }
        Ok(None)
    }

    // Only local checks here. A changed owner needs a new socket exchange
    // after dropping the settings lock.
    fn unchanged(&self, state: &Path) -> Result<bool> {
        // A close and reopen can reuse both the inode and descriptor number.
        // Reject any event (including overflow) or read failure, and check
        // again for changes during the /proc and socket lookups.
        let mut buf = [std::mem::MaybeUninit::uninit(); 256];
        let mut events = inotify::Reader::new(&self.watch, &mut buf);
        let mut quiet = || matches!(events.next(), Err(rustix::io::Errno::WOULDBLOCK));
        if !quiet() {
            return Ok(false);
        }
        Ok(
            held_daemon_lock(state)?.is_some_and(|lock| file_id(&lock) == self.lock_id)
                && start_ticks(self.pid).ok() == Some(self.start_ticks)
                && owns_flock(self.pid, self.lock_fd, self.lock_id)
                && std::fs::metadata(&self.socket)
                    .is_ok_and(|meta| file_id(&meta) == self.socket_id)
                && quiet(),
        )
    }
}

/// Ignore absent or stale sockets and unrelated listeners found by discovery.
async fn check_daemon_socket(
    state: &Path,
    socket: &Path,
    explicit: bool,
    capability: &str,
) -> Result<Option<VerifiedDaemon>> {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};

    tokio::time::timeout(crate::EXCHANGE_TIMEOUT, async {
        // Snapshot the endpoint before connecting, including for a custom
        // socket reached through a symlink.
        let socket_id = match std::fs::metadata(socket) {
            Ok(meta) => file_id(&meta),
            Err(error) if error.kind() == NotFound => return Ok(None),
            Err(error) => return Err(error).context("cannot inspect Cirrove service socket"),
        };
        let stream = match tokio::net::UnixStream::connect(socket).await {
            Ok(stream) => stream,
            Err(error) if matches!(error.kind(), NotFound | ConnectionRefused) => return Ok(None),
            Err(error) => return Err(error).context("Cirrove service is not reachable"),
        };
        // Arm before identifying the owner or sending the capability request.
        // A socket alone need not have an associated daemon lock.
        let watch = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
        let lock = match inotify::add_watch(
            &watch,
            state.join("daemon.lock"),
            WatchFlags::CLOSE_WRITE | WatchFlags::DELETE_SELF | WatchFlags::MOVE_SELF,
        ) {
            Ok(_) => held_daemon_lock(state)?,
            Err(rustix::io::Errno::NOENT) => None,
            Err(error) => return Err(error).context("cannot watch the Cirrove daemon lock"),
        };
        let verified = if let Some(lock) = lock {
            let peer = VerifiedDaemon::peer(&stream, watch, &lock, socket, socket_id)?;
            if peer.is_none() {
                if explicit {
                    bail!(
                        "the selected control socket belongs to a different Cirrove state directory"
                    );
                }
                return Ok(None);
            }
            peer
        } else {
            None
        };
        match crate::exchange::<crate::Capabilities>(stream, "capabilities\n").await {
            Ok(reply) if reply.capabilities.get(capability) == Some(&1) => Ok(verified),
            _ => bail!(
                "this connection needs the current Cirrove service; restart it with \
                 `systemctl --user restart cirroved.service` and try again"
            ),
        }
    })
    .await
    .context("Cirrove capabilities timed out")?
}

fn is_default_state(state: &Path) -> bool {
    crate::state_dir().is_ok_and(|default| {
        state == default
            || state
                .canonicalize()
                .ok()
                .zip(default.canonicalize().ok())
                .is_some_and(|(selected, default)| selected == default)
    })
}

async fn require_daemon_capability(
    state: &Path,
    socket: Option<&Path>,
    capability: &str,
) -> Result<Option<VerifiedDaemon>> {
    let local = state.join("control.sock");
    let local_peer = check_daemon_socket(state, &local, socket == Some(&local), capability).await?;
    let verified = if let Some(path) = socket {
        if path == local {
            local_peer
        } else {
            check_daemon_socket(state, path, true, capability).await?
        }
    } else {
        // cirroved --state-dir still defaults to the runtime socket. Only
        // consult it for custom state when an owner has no local listener.
        if !is_default_state(state) && (local_peer.is_some() || held_daemon_lock(state)?.is_none())
        {
            return Ok(local_peer);
        }
        match crate::socket_path() {
            Ok(runtime) if runtime != local => {
                check_daemon_socket(state, &runtime, false, capability)
                    .await?
                    .or(local_peer)
            }
            _ => local_peer,
        }
    };
    if verified.is_none() && held_daemon_lock(state)?.is_some() {
        bail!(
            "a running Cirrove service owns this state directory on another control socket; \
             pass its --socket path or stop the daemon first"
        );
    }
    Ok(verified)
}

pub async fn begin_connect_google(
    state: PathBuf,
    label: String,
    client_file: PathBuf,
    mount_path: PathBuf,
) -> Result<PendingConnection> {
    begin_connect_google_with_access(state, label, client_file, mount_path, AccessMode::ReadOnly)
        .await
}
pub async fn begin_connect_google_with_access(
    state: PathBuf,
    label: String,
    client_file: PathBuf,
    mount_path: PathBuf,
    access: AccessMode,
) -> Result<PendingConnection> {
    let client = cirrove_auth::google::DesktopClient::load(&client_file)?;
    begin_connect_with_secret(
        state,
        label,
        client.registration,
        mount_path,
        access,
        client.secret,
        DriveSelection::List,
    )
    .await
}
/// Reuse only the OAuth application registration from another local Google
/// connection. The new account still completes its own browser consent and
/// receives a separate credential entry.
pub async fn begin_connect_google_with_existing_app(
    state: PathBuf,
    label: String,
    existing_account_id: String,
    mount_path: PathBuf,
    access: AccessMode,
) -> Result<PendingConnection> {
    let existing = Settings::load(&state)?
        .accounts
        .into_iter()
        .find(|account| {
            account.id == existing_account_id
                && matches!(account.registration, AppRegistration::Google { .. })
        })
        .context("existing Google connection is no longer configured")?;
    let secret = cirrove_auth::saved_client_secret(&DesktopVault, &existing.credential_id).await?;
    begin_connect_with_secret(
        state,
        label,
        existing.registration,
        mount_path,
        access,
        secret,
        DriveSelection::List,
    )
    .await
}
enum DriveSelection<'a> {
    List,
    Microsoft(&'a str),
    Site(&'a cirrove_onedrive::SharePointSite),
    DropboxShares,
}

async fn begin_connect_with_secret(
    state: PathBuf,
    label: String,
    app: AppRegistration,
    mount_path: PathBuf,
    access: AccessMode,
    secret: Option<secrecy::SecretString>,
    selection: DriveSelection<'_>,
) -> Result<PendingConnection> {
    app.validate()?;
    let secret = google_client_secret(&app, secret)?;
    if !valid_label(&label) {
        bail!("use a label of 1–48 letters, digits, hyphens or underscores");
    }
    if !mount_path.is_absolute() {
        bail!("mount path must be absolute");
    }
    ensure_mount_outside_state(&state, &mount_path)?;
    crate::manager::validate_mount_directory(&mount_path)?;
    let mount_path = std::fs::canonicalize(mount_path)?;
    {
        let _lock = config_lock(&state)?;
        let settings = Settings::load(&state)?;
        if settings
            .accounts
            .iter()
            .any(|a| a.label == label || a.mount_path == mount_path)
        {
            bail!("this label or mount path is already configured");
        }
    }
    // Before the browser, not after. A sign-in is minutes of a person's
    // attention and it cannot be handed back: discovering afterwards that there
    // is nowhere to keep the grant throws all of it away, which is what
    // happened on a clean Arch machine on 2026-09-15.
    DesktopVault::reachable().await?;
    let (identity, credentials) = browser_login_with_secret(app.clone(), access, secret).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let tokens = Arc::new(StaticToken(credentials.access_token()));
    let (provider, drives) = match app {
        AppRegistration::Microsoft { .. } => {
            let graph = OneDrive::new(id.clone(), tokens)?;
            let cancel = CancellationToken::new();
            let drives = match selection {
                DriveSelection::Site(site) => graph.drives_with_site(site, &cancel).await?,
                DriveSelection::Microsoft(id) => graph.connection_drives(Some(id), &cancel).await?,
                _ => graph.connection_drives(None, &cancel).await?,
            };
            (ConnectionProvider::Microsoft(graph), drives)
        }
        AppRegistration::Google { .. } => {
            let google = GoogleDrive::new(id.clone(), "root".into(), tokens)?;
            let drives = google.collections(&CancellationToken::new()).await?;
            (ConnectionProvider::Google(google), drives)
        }
        AppRegistration::Dropbox { .. } => {
            let drive = DriveInfo {
                id: identity.tenant_id.clone(),
                name: "Dropbox".into(),
                drive_type: DROPBOX_COLLECTION_TYPE.into(),
                web_url: "https://www.dropbox.com/home".into(),
            };
            let dropbox = DropboxProvider::new(id.clone(), drive.id.clone(), tokens)?;
            if matches!(selection, DriveSelection::DropboxShares) {
                let shares = dropbox.mounted_shares(&CancellationToken::new()).await?;
                anyhow::ensure!(
                    !shares.is_empty(),
                    "no readable mounted Dropbox shared folders were found"
                );
                let drives = shares
                    .iter()
                    .map(|share| DriveInfo {
                        id: share.namespace.clone(),
                        name: share.path.clone(),
                        drive_type: DROPBOX_MOUNTED_SHARE_TYPE.into(),
                        web_url: "https://www.dropbox.com/home".into(),
                    })
                    .collect();
                (ConnectionProvider::DropboxShares(shares), drives)
            } else {
                (ConnectionProvider::Dropbox(Box::new(dropbox)), vec![drive])
            }
        }
        AppRegistration::ICloud => bail!("iCloud uses native sign-in"),
        AppRegistration::Nextcloud { .. } => bail!("Nextcloud uses native sign-in"),
        AppRegistration::Plugin { .. } => bail!("plugin sign-in requires connect-plugin"),
    };
    Ok(PendingConnection {
        state,
        label,
        app,
        mount_path,
        access,
        id,
        identity,
        credentials,
        provider,
        drives,
    })
}
/// Details shown next to each offered drive in the window and terminal.
pub fn drive_choice_subtitles(drives: &[DriveInfo]) -> Vec<String> {
    let mut names = std::collections::HashMap::new();
    for drive in drives {
        *names.entry(drive.name.trim()).or_insert(0usize) += 1;
    }
    drives
        .iter()
        .map(|drive| {
            let mut detail = drive.drive_type.clone();
            let location = reqwest::Url::parse(&drive.web_url).ok().filter(|url| {
                url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
            });
            let show_id = location.is_none() || names[drive.name.trim()] > 1;
            if let Some(mut url) = location {
                url.set_query(None);
                url.set_fragment(None);
                detail.push_str(" · ");
                detail.push_str(url.as_str());
            }
            if show_id {
                detail.push_str(" · ");
                detail.push_str(&drive.id);
            }
            detail
        })
        .collect()
}

/// A drive ID is an opaque identifier, not a sharing link or a path.
pub fn valid_microsoft_drive_id(id: &str) -> bool {
    !matches!(id, "" | "." | "..")
        && !id
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '?' | '#'))
}

/// A known library can be accessible even when the user has no home drive.
pub async fn begin_connect_microsoft(
    state: PathBuf,
    label: String,
    app: AppRegistration,
    mount_path: PathBuf,
    access: AccessMode,
    drive_id: Option<&str>,
) -> Result<PendingConnection> {
    begin_connect_microsoft_with_site(state, label, app, mount_path, access, drive_id, None).await
}

pub async fn begin_connect_microsoft_with_site(
    state: PathBuf,
    label: String,
    app: AppRegistration,
    mount_path: PathBuf,
    access: AccessMode,
    drive_id: Option<&str>,
    site: Option<&cirrove_onedrive::SharePointSite>,
) -> Result<PendingConnection> {
    if !matches!(app, AppRegistration::Microsoft { .. }) {
        bail!("expected a Microsoft registration");
    }
    if drive_id.is_some() && site.is_some() {
        bail!("site selection excludes a direct drive ID");
    }
    if drive_id.is_some_and(|id| !valid_microsoft_drive_id(id)) {
        bail!("enter a Microsoft drive ID, not a URL or path");
    }
    let selection = match (drive_id, site) {
        (Some(id), None) => DriveSelection::Microsoft(id),
        (None, Some(site)) => DriveSelection::Site(site),
        (None, None) => DriveSelection::List,
        (Some(_), Some(_)) => unreachable!(),
    };
    begin_connect_with_secret(state, label, app, mount_path, access, None, selection).await
}

pub async fn connect(
    state: PathBuf,
    label: String,
    app: AppRegistration,
    mount_path: PathBuf,
    drive_id: Option<String>,
    site: Option<cirrove_onedrive::SharePointSite>,
    access: AccessMode,
) -> Result<()> {
    let pending = if let Some(site) = site {
        anyhow::ensure!(
            matches!(app, AppRegistration::Microsoft { .. }) && drive_id.is_none(),
            "site selection requires Microsoft and excludes a drive ID"
        );
        begin_connect_with_secret(
            state,
            label,
            app,
            mount_path,
            access,
            None,
            DriveSelection::Site(&site),
        )
        .await?
    } else {
        begin_connect_microsoft(state, label, app, mount_path, access, drive_id.as_deref()).await?
    };
    let identity = pending.identity();
    println!(
        "Signed in: {} ({})\nTenant: {}",
        identity.display_name, identity.username, identity.tenant_id
    );
    let drive = match drive_id {
        Some(drive) => drive,
        None => {
            let drives = pending.drives();
            for (index, (drive, detail)) in drives
                .iter()
                .zip(drive_choice_subtitles(drives))
                .enumerate()
            {
                println!("{}. {} · {}", index + 1, drive.name, detail);
            }
            // The ids, for an error that can actually be acted on. By the time
            // this question is asked the browser half has already succeeded, so
            // failing here throws away a sign-in the person has just done.
            let listing = drives
                .iter()
                .map(|drive| format!("  --drive-id {}   ({})", drive.id, drive.name))
                .collect::<Vec<_>>()
                .join("\n");
            let selected = tokio::task::spawn_blocking(move || -> Result<usize> {
                print!("Drive number to mount (Enter cancels): ");
                std::io::stdout().flush()?;
                let mut line = String::new();
                let read = std::io::stdin().read_line(&mut line)?;
                drive_choice(read, &line, &listing)
            })
            .await??;
            drives
                .get(selected.checked_sub(1).context("invalid drive number")?)
                .context("invalid drive number")?
                .id
                .clone()
        }
    };
    let account = pending.finish(&drive).await?;
    println!(
        "Connected {}. Mount location: {}",
        account.label,
        account.mount_path.display()
    );
    Ok(())
}
pub fn set_enabled(state: &Path, label: &str, enabled: bool) -> Result<()> {
    // The command line wants a sentence; the window wants the kind, and gets it
    // from set_enabled_by_id. PreferenceRefusal implements Error, so `?` here
    // turns the kind into that sentence without either side losing anything.
    Ok(update_enabled(
        state,
        |account| account.label == label,
        enabled,
    )?)
}
/// Desktop actions address the persisted account identity, never a reusable label.
/// Why a mount-preference change did not happen.
///
/// A kind rather than a message. The window has to say something different for
/// each of these -- they have different remedies -- and it must not show a raw
/// error. Until now all four collapsed into one sentence guessing that another
/// operation might be running, which was the wrong guess three times in four.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreferenceRefusal {
    /// Another window, the tray or the command line holds the settings lock,
    /// or this account already has an operation in flight.
    Busy,
    /// The account is not in the settings any more: removed somewhere else
    /// while this window was showing it.
    NotConfigured,
    /// The settings could not be read.
    Unreadable,
    /// The settings could not be written back.
    Unwritable,
}

impl std::fmt::Display for PreferenceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "another Cirrove operation is running; try again in a moment",
            Self::NotConfigured => "that connection is no longer configured",
            Self::Unreadable => "the saved connections could not be read",
            Self::Unwritable => "the saved connections could not be written",
        })
    }
}
impl std::error::Error for PreferenceRefusal {}

pub fn set_enabled_by_id(
    state: &Path,
    id: &str,
    enabled: bool,
) -> std::result::Result<(), PreferenceRefusal> {
    update_enabled(state, |account| account.id == id, enabled)
}
fn update_enabled(
    state: &Path,
    select: impl Fn(&Account) -> bool,
    enabled: bool,
) -> std::result::Result<(), PreferenceRefusal> {
    update_enabled_with(state, select, enabled, Settings::save)
}

fn update_enabled_with(
    state: &Path,
    select: impl Fn(&Account) -> bool,
    enabled: bool,
    persist: impl FnOnce(&Settings, &Path) -> Result<()>,
) -> std::result::Result<(), PreferenceRefusal> {
    let _lock = config_lock(state).map_err(|_| PreferenceRefusal::Busy)?;
    let mut settings = Settings::load(state).map_err(|_| PreferenceRefusal::Unreadable)?;
    let account = settings
        .accounts
        .iter_mut()
        .find(|a| select(a))
        .ok_or(PreferenceRefusal::NotConfigured)?;
    // Held per account, so this is "this drive is busy" and not "Cirrove is".
    let _operation = account_operation(state, &account.id).map_err(|_| PreferenceRefusal::Busy)?;
    let marker = restore_marker(state, &account.id);
    if marker.exists() {
        // Supersede an interrupted sign-in's old wish before changing settings.
        // A later persistence error can still leave this explicit intent for
        // healing (including an error after marker rename); it is not rollback.
        write_restore_marker(state, &account.id, enabled)
            .map_err(|_| PreferenceRefusal::Unwritable)?;
    }
    account.enabled = enabled;
    persist(&settings, state).map_err(|_| PreferenceRefusal::Unwritable)?;
    // Failure to remove is harmless: any retained marker now holds the latest
    // explicit wish, and future preference changes supersede it again.
    let _ = std::fs::remove_file(marker);
    Ok(())
}
/// Remove an account, refusing while it still holds work nobody has sent.
///
/// Built because milestone 3 asks that unsent changes survive "account disable
/// and removal" and there was no removal path at all -- so a test of the clause
/// would have asserted that a thing which does not exist does not delete a
/// journal, and would have passed before and after any change for the same
/// reason.
///
/// Three deliberate narrownesses. It refuses while the account is enabled, so
/// removal never races a live mount and reuses machinery that already exists.
/// It refuses when the journal still holds unsent records, naming how many,
/// unless the caller says explicitly to discard them -- that refusal is the
/// clause. And it MOVES the account directory to `removed/` rather than
/// deleting it, which is what AGENTS.md asks of anything that would otherwise
/// be a recursive delete near a mount; a human empties that directory.
///
/// The mount directory itself is never touched. A stray local file there is
/// already asserted to survive a remount, and removal must not become the
/// exception.
pub fn forget(state: &Path, label: &str, discard_unsent: bool) -> Result<String> {
    forget_selected(state, |a| a.label == label, discard_unsent)
}

/// A confirmation in the desktop belongs to the selected settings UUID.
pub fn forget_by_id(state: &Path, id: &str, discard_unsent: bool) -> Result<String> {
    forget_selected(state, |a| a.id == id, discard_unsent)
}

fn forget_selected(
    state: &Path,
    selected: impl Fn(&Account) -> bool,
    discard_unsent: bool,
) -> Result<String> {
    let _lock = config_lock(state)?;
    let mut settings = Settings::load(state)?;
    let index = settings
        .accounts
        .iter()
        .position(selected)
        .context("the selected account is no longer configured")?;
    let account = settings.accounts[index].clone();
    let label = &account.label;
    let _operation = account_operation(state, &account.id)?;
    if account.enabled {
        bail!("{label} is still enabled; disable it first so removal cannot race a running mount");
    }
    let directory = state.join("accounts").join(&account.id);
    // A read-only engine has no upload journal lock. Keep its ownership
    // fence through the directory move and settings commit.
    let _owner = account_lock(&directory)?;
    let unsent = unsent_uploads(&directory, &account.id)?;
    if unsent > 0 && !discard_unsent {
        bail!(
            "{label} still holds {unsent} change(s) that have not reached the cloud. \
Enable it and let them upload, or pass --discard-unsent to remove them with it."
        );
    }
    let removed = state.join("removed");
    private_dir(&removed)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let target = removed.join(format!("{}-{stamp}", account.id));
    if directory.exists() {
        std::fs::rename(&directory, &target)
            .with_context(|| format!("could not move {} aside", directory.display()))?;
    }
    settings.accounts.remove(index);
    settings.save(state)?;
    Ok(format!(
        "removed {label}; its local data was moved to {} rather than deleted{}",
        target.display(),
        if unsent > 0 {
            format!(", including {unsent} unsent change(s)")
        } else {
            String::new()
        }
    ))
}
/// One connection's data, set aside by `forget` and still on the disk.
#[derive(Clone, Debug)]
pub struct SetAside {
    /// The directory name under `removed/`: the account id and when it went.
    pub name: String,
    pub bytes: u64,
    pub removed_at: u64,
}

/// What Cirrove is keeping on this computer, and which of it can be reclaimed.
#[derive(Clone, Debug)]
pub struct LocalData {
    pub state_dir: PathBuf,
    /// Connections that still exist, with what each one's cache and index cost.
    pub live: Vec<(String, u64)>,
    /// Connections already removed, whose data `forget` moved aside rather than
    /// deleted. Nothing else ever looks at these, so without this they sit
    /// there for good -- which is how an uninstall leaves gigabytes behind that
    /// the person believed they had removed.
    pub set_aside: Vec<SetAside>,
    /// Everything else under the state directory: the settings file, locks,
    /// the shared index.
    pub other_bytes: u64,
}

impl LocalData {
    pub fn total_bytes(&self) -> u64 {
        self.live.iter().map(|(_, b)| b).sum::<u64>()
            + self.set_aside.iter().map(|a| a.bytes).sum::<u64>()
            + self.other_bytes
    }
    pub fn reclaimable_bytes(&self) -> u64 {
        self.set_aside.iter().map(|a| a.bytes).sum()
    }
}

/// Bytes under a directory, following nothing and failing on nothing.
///
/// A size that cannot be read is reported as zero rather than as an error: this
/// exists to tell a person roughly what their disk is being used for, and one
/// unreadable file is not a reason to refuse to answer at all.
fn directory_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => directory_bytes(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

/// Report what is on the disk, so the choice to keep or remove it can be made
/// on numbers rather than on a path from the documentation.
pub fn local_data(state: &Path) -> Result<LocalData> {
    let settings = Settings::load(state).unwrap_or_default();
    let live: Vec<(String, u64)> = settings
        .accounts
        .iter()
        .map(|account| {
            (
                account.label.clone(),
                directory_bytes(&state.join("accounts").join(&account.id)),
            )
        })
        .collect();
    let mut set_aside = Vec::new();
    let removed = state.join("removed");
    let real_removed_dir = std::fs::symlink_metadata(&removed)
        .map(|meta| meta.is_dir() && !meta.file_type().is_symlink())
        .unwrap_or(false);
    if real_removed_dir && let Ok(entries) = std::fs::read_dir(&removed) {
        for entry in entries.flatten() {
            if !entry.file_type().map(|k| k.is_dir()).unwrap_or(false) {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(removed_at) = valid_set_aside_name(&name) else {
                continue;
            };
            set_aside.push(SetAside {
                bytes: directory_bytes(&entry.path()),
                name,
                removed_at,
            });
        }
    }
    set_aside.sort_by_key(|a| a.removed_at);
    let accounts_total = directory_bytes(&state.join("accounts"));
    let live_total: u64 = live.iter().map(|(_, b)| *b).sum();
    let removed_total = if real_removed_dir {
        directory_bytes(&removed)
    } else {
        0
    };
    Ok(LocalData {
        state_dir: state.to_path_buf(),
        live,
        set_aside,
        // Everything under the state directory that is neither a live account
        // nor a set-aside one.
        other_bytes: directory_bytes(state)
            .saturating_sub(accounts_total)
            .saturating_sub(removed_total)
            .saturating_add(accounts_total.saturating_sub(live_total)),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathInspectability {
    Complete,
    SymlinkLoop,
    Inaccessible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MountCheckMode {
    Connect,
    SavedAccount,
    DiscardSetAside,
}

fn resolve_path_following_symlinks(
    path: &Path,
    allow_dot_components: bool,
) -> Result<(PathBuf, PathInspectability)> {
    use std::collections::VecDeque;
    use std::path::Component;

    enum PathStep {
        Root,
        Parent,
        Normal(std::ffi::OsString),
    }

    if !path.is_absolute()
        || (!allow_dot_components
            && path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir)))
    {
        bail!("path must be absolute and normalized");
    }
    let mut queue: VecDeque<PathStep> = path
        .components()
        .filter_map(|c| match c {
            Component::RootDir | Component::Prefix(_) => Some(PathStep::Root),
            Component::CurDir => None,
            Component::ParentDir => Some(PathStep::Parent),
            Component::Normal(s) => Some(PathStep::Normal(s.to_os_string())),
        })
        .collect();
    let mut resolved = PathBuf::from("/");
    let mut hops = 0usize;
    let mut missing_depth = 0usize;

    let drain_remaining = |mut acc: PathBuf, remaining: VecDeque<PathStep>| {
        for rem in remaining {
            match rem {
                PathStep::Root => acc = PathBuf::from("/"),
                PathStep::Parent => {
                    let _ = acc.pop();
                }
                PathStep::Normal(s) => acc.push(s),
            }
        }
        acc
    };

    while let Some(step) = queue.pop_front() {
        match step {
            PathStep::Root => {
                resolved = PathBuf::from("/");
                missing_depth = 0;
            }
            PathStep::Parent => {
                let _ = resolved.pop();
                missing_depth = missing_depth.saturating_sub(1);
            }
            PathStep::Normal(part) => {
                if missing_depth > 0 {
                    resolved.push(part);
                    missing_depth += 1;
                    continue;
                }
                let candidate = resolved.join(&part);
                match std::fs::symlink_metadata(&candidate) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        hops += 1;
                        if hops > 40 {
                            return Ok((
                                drain_remaining(candidate, queue),
                                PathInspectability::SymlinkLoop,
                            ));
                        }
                        let Ok(target) = std::fs::read_link(&candidate) else {
                            return Ok((
                                drain_remaining(candidate, queue),
                                PathInspectability::Inaccessible,
                            ));
                        };
                        let mut steps = Vec::new();
                        for comp in target.components() {
                            match comp {
                                Component::RootDir | Component::Prefix(_) => {
                                    steps.push(PathStep::Root);
                                }
                                Component::CurDir => {}
                                Component::ParentDir => steps.push(PathStep::Parent),
                                Component::Normal(s) => {
                                    steps.push(PathStep::Normal(s.to_os_string()));
                                }
                            }
                        }
                        for next in steps.into_iter().rev() {
                            queue.push_front(next);
                        }
                    }
                    Ok(_) => {
                        resolved = candidate;
                    }
                    Err(err) => {
                        if !matches!(
                            err.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) {
                            return Ok((
                                drain_remaining(candidate, queue),
                                PathInspectability::Inaccessible,
                            ));
                        }
                        resolved = candidate;
                        missing_depth = 1;
                    }
                }
            }
        }
    }
    Ok((resolved, PathInspectability::Complete))
}

fn check_mount_outside_state(state: &Path, mount_path: &Path, mode: MountCheckMode) -> Result<()> {
    let (resolved_state, state_status) = resolve_path_following_symlinks(state, true)?;
    match state_status {
        PathInspectability::Complete => {}
        PathInspectability::SymlinkLoop => {
            bail!("state path contains a cyclic symbolic link");
        }
        PathInspectability::Inaccessible => {
            bail!("state path traverses an inaccessible directory");
        }
    }
    let (resolved_mount, mount_status) = resolve_path_following_symlinks(mount_path, false)?;
    match (mode, mount_status) {
        (MountCheckMode::Connect, PathInspectability::SymlinkLoop) => {
            bail!("mount path contains a cyclic symbolic link");
        }
        (
            MountCheckMode::Connect | MountCheckMode::DiscardSetAside,
            PathInspectability::Inaccessible,
        ) => {
            bail!("mount path traverses an inaccessible directory");
        }
        _ => {}
    }
    let resolved_overlaps = mount_status == PathInspectability::Complete
        && (resolved_mount.starts_with(&resolved_state)
            || resolved_state.starts_with(&resolved_mount));
    if resolved_overlaps
        || mount_path.starts_with(&resolved_state)
        || resolved_state.starts_with(mount_path)
    {
        bail!("mount path cannot overlap Cirrove's state directory");
    }
    Ok(())
}

pub fn ensure_mount_outside_state(state: &Path, mount_path: &Path) -> Result<()> {
    check_mount_outside_state(state, mount_path, MountCheckMode::Connect)
}

fn ensure_mount_outside_state_for_saved_account(state: &Path, mount_path: &Path) -> Result<()> {
    check_mount_outside_state(state, mount_path, MountCheckMode::SavedAccount)
}

fn valid_set_aside_name(name: &str) -> Option<u64> {
    let (account_id, stamp) = name.rsplit_once('-')?;
    if stamp.is_empty() || !stamp.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let removed_at = stamp.parse::<u64>().ok()?;
    uuid::Uuid::parse_str(account_id).ok()?;
    Some(removed_at)
}

pub(crate) fn decode_mountinfo_bytes(encoded: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(encoded.len());
    let mut i = 0;
    while i < encoded.len() {
        if encoded[i] == b'\\'
            && i + 3 < encoded.len()
            && encoded[i + 1..=i + 3]
                .iter()
                .all(|b| matches!(b, b'0'..=b'7'))
        {
            let val = (encoded[i + 1] - b'0') * 64
                + (encoded[i + 2] - b'0') * 8
                + (encoded[i + 3] - b'0');
            out.push(val);
            i += 4;
        } else {
            out.push(encoded[i]);
            i += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(out))
}

pub(crate) fn parse_mountinfo_line(line: &[u8]) -> Result<(PathBuf, &[u8], &[u8])> {
    let sep = line
        .windows(3)
        .position(|w| w == b" - ")
        .context("malformed /proc/self/mountinfo line: missing separator")?;
    let before = &line[..sep];
    let after = &line[sep + 3..];
    // Linux show_mountinfo separates fields strictly with ASCII space (0x20)
    // and escapes only space, tab, newline and backslash; splitting on Unicode
    // whitespace would misalign fields when root contains NBSP or VT/FF/CR.
    let mut fields = before.split(|&b| b == b' ');
    let _mount_id = fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing mount_id")?;
    let _parent_id = fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing parent_id")?;
    let _dev = fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing device")?;
    let _root = fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing root")?;
    let raw_target = fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing mount_point")?;
    let _opts = fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing mount_options")?;

    let mut fs_fields = after.split(|&b| b == b' ');
    let fs_type = fs_fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing fs_type")?;
    // Linux permits an empty mount_source (e.g. `mount -t tmpfs "" <dir>`),
    // rendered as two spaces between fs_type and super_options (`tmpfs  rw`).
    let fs_source = fs_fields
        .next()
        .context("malformed /proc/self/mountinfo: missing mount_source")?;
    let _super_opts = fs_fields
        .next()
        .filter(|f| !f.is_empty())
        .context("malformed /proc/self/mountinfo: missing super_options")?;
    Ok((decode_mountinfo_bytes(raw_target), fs_type, fs_source))
}

pub fn ensure_no_mounts_under_removed(
    mountinfo: impl AsRef<[u8]>,
    canonical_removed: &Path,
) -> Result<()> {
    for line in mountinfo.as_ref().split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let (mount_point, _, _) = parse_mountinfo_line(line)?;
        if mount_point.starts_with(canonical_removed) {
            bail!(
                "refusing to discard set-aside data: active mount at {}",
                mount_point.display()
            );
        }
    }
    Ok(())
}

/// Open a child directory beneath `parent_fd` without following symlinks or
/// crossing any mountpoint (including same-device bind mounts and foreign mount
/// namespaces). Falls back to `openat(..., O_NOFOLLOW)` + `st_dev` verification
/// only when the running kernel returns `ENOSYS` for `openat2`.
fn open_beneath_no_xdev(
    parent_fd: std::os::fd::BorrowedFd<'_>,
    name: &std::ffi::OsStr,
    expected_dev: u64,
) -> std::io::Result<std::os::fd::OwnedFd> {
    open_beneath_no_xdev_with(
        parent_fd,
        name,
        expected_dev,
        |dirfd, child, oflags, mode, resolve| {
            rustix::fs::openat2(dirfd, child, oflags, mode, resolve)
        },
    )
}

fn open_beneath_no_xdev_with(
    parent_fd: std::os::fd::BorrowedFd<'_>,
    name: &std::ffi::OsStr,
    expected_dev: u64,
    try_openat2: impl FnOnce(
        std::os::fd::BorrowedFd<'_>,
        &std::ffi::OsStr,
        rustix::fs::OFlags,
        rustix::fs::Mode,
        rustix::fs::ResolveFlags,
    ) -> rustix::io::Result<std::os::fd::OwnedFd>,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, ResolveFlags, fstat, openat};
    use std::os::unix::ffi::OsStrExt;

    let oflags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let resolve = ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS | ResolveFlags::BENEATH;
    let fd = match try_openat2(parent_fd, name, oflags, Mode::empty(), resolve) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOSYS) => {
            let bytes = name.as_bytes();
            if bytes.is_empty() || bytes == b".." || bytes.contains(&b'/') {
                return Err(std::io::Error::from_raw_os_error(libc::EXDEV));
            }
            openat(parent_fd, name, oflags, Mode::empty()).map_err(std::io::Error::from)?
        }
        Err(err) => return Err(std::io::Error::from(err)),
    };
    let stat = fstat(&fd).map_err(std::io::Error::from)?;
    if stat.st_dev as u64 != expected_dev {
        return Err(std::io::Error::from_raw_os_error(libc::EXDEV));
    }
    Ok(fd)
}

/// Delete the data of connections that were already removed.
///
/// Touches `removed/` and nothing else, ever. A live account's data is not
/// reachable from here by any argument, which is the point: the dangerous
/// version of this command would be one that could be talked into deleting a
/// drive someone is still using.
pub fn discard_set_aside(state: &Path) -> Result<(usize, u64)> {
    use rustix::fs::{AtFlags, Dir, FileType, fstat, statat};
    use std::os::fd::AsFd;
    use std::os::unix::fs::MetadataExt;

    let _lock = config_lock(state)?;
    let settings = Settings::load(state)?;
    let state_fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(state)
        .with_context(|| format!("could not open state directory {}", state.display()))?;
    let expected_uid = std::fs::metadata("/proc/self")?.uid();
    let state_stat = fstat(&state_fd).map_err(std::io::Error::from)?;
    if state_stat.st_uid != expected_uid || (state_stat.st_mode & 0o077) != 0 {
        bail!("state directory must be owned by the current user with mode 0700");
    }

    let removed_path = state.join("removed");
    match statat(&state_fd, "removed", AtFlags::SYMLINK_NOFOLLOW) {
        Err(err) if err == rustix::io::Errno::NOENT => return Ok((0, 0)),
        Err(err) => {
            return Err(std::io::Error::from(err))
                .with_context(|| format!("could not inspect {}", removed_path.display()));
        }
        Ok(stat) => {
            if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
                bail!(
                    "refusing to discard set-aside data: {} is not a real directory",
                    removed_path.display()
                );
            }
        }
    }

    let removed_fd = open_beneath_no_xdev(
        state_fd.as_fd(),
        std::ffi::OsStr::new("removed"),
        state_stat.st_dev as u64,
    )
    .with_context(|| format!("could not open {}", removed_path.display()))?;
    let removed_stat = fstat(&removed_fd).map_err(std::io::Error::from)?;
    if FileType::from_raw_mode(removed_stat.st_mode) != FileType::Directory
        || removed_stat.st_uid != expected_uid
        || (removed_stat.st_mode & 0o077) != 0
    {
        bail!(
            "refusing to discard set-aside data: {} must be a private directory (mode 0700)",
            removed_path.display()
        );
    }
    if removed_stat.st_dev != state_stat.st_dev {
        bail!(
            "refusing to discard set-aside data: {} crosses a filesystem boundary",
            removed_path.display()
        );
    }

    let canonical_removed = std::fs::canonicalize(&removed_path)?;
    let canonical_meta = std::fs::symlink_metadata(&canonical_removed)?;
    if canonical_meta.dev() != removed_stat.st_dev as u64
        || canonical_meta.ino() != removed_stat.st_ino as u64
    {
        bail!("refusing to discard set-aside data: removed/ changed during inspection");
    }
    for account in &settings.accounts {
        check_mount_outside_state(state, &account.mount_path, MountCheckMode::DiscardSetAside)?;
        if account.mount_path.starts_with(&canonical_removed)
            || canonical_removed.starts_with(&account.mount_path)
        {
            bail!("refusing to discard set-aside data: configured mount overlaps removed/");
        }
    }
    let mountinfo =
        std::fs::read("/proc/self/mountinfo").context("could not inspect /proc/self/mountinfo")?;
    ensure_no_mounts_under_removed(&mountinfo, &canonical_removed)?;

    let scan_fd = open_beneath_no_xdev(
        removed_fd.as_fd(),
        std::ffi::OsStr::new("."),
        removed_stat.st_dev as u64,
    )?;
    let mut targets = Vec::new();
    for entry in Dir::read_from(&scan_fd).map_err(std::io::Error::from)? {
        let entry = entry.map_err(std::io::Error::from)?;
        let raw_name = entry.file_name().to_bytes();
        if raw_name == b"." || raw_name == b".." {
            continue;
        }
        let Ok(name) = std::str::from_utf8(raw_name) else {
            bail!(
                "refusing to discard set-aside data: unexpected non-UTF-8 entry in {}",
                removed_path.display()
            );
        };
        if valid_set_aside_name(name).is_none() {
            bail!(
                "refusing to discard set-aside data: unexpected entry {:?} in {}",
                name,
                removed_path.display()
            );
        }
        let entry_stat =
            statat(&removed_fd, name, AtFlags::SYMLINK_NOFOLLOW).map_err(std::io::Error::from)?;
        if FileType::from_raw_mode(entry_stat.st_mode) != FileType::Directory {
            bail!(
                "refusing to discard set-aside data: {:?} in {} is not a real directory",
                name,
                removed_path.display()
            );
        }
        if entry_stat.st_dev != removed_stat.st_dev || entry_stat.st_uid != expected_uid {
            bail!(
                "refusing to discard set-aside data: {:?} crosses device or owner boundary",
                name
            );
        }
        targets.push(name.to_owned());
    }
    drop(scan_fd);

    let mut count = 0usize;
    let mut bytes = 0u64;
    for target in &targets {
        bytes += remove_dir_contents_at(
            removed_fd.as_fd(),
            std::ffi::OsStr::new(target),
            removed_stat.st_dev as u64,
            expected_uid,
        )
        .with_context(|| format!("could not delete {}", removed_path.join(target).display()))?;
        count += 1;
    }
    Ok((count, bytes))
}

fn remove_dir_contents_at(
    parent_fd: std::os::fd::BorrowedFd<'_>,
    name: &std::ffi::OsStr,
    expected_dev: u64,
    expected_uid: u32,
) -> Result<u64> {
    use rustix::fs::{AtFlags, Dir, FileType, fstat, statat, unlinkat};
    use std::os::fd::AsFd;
    use std::os::unix::ffi::OsStrExt;

    let stat = statat(parent_fd, name, AtFlags::SYMLINK_NOFOLLOW).map_err(std::io::Error::from)?;
    if stat.st_dev as u64 != expected_dev || stat.st_uid != expected_uid {
        bail!("refusing to cross filesystem or owner boundary while discarding set-aside data");
    }
    let kind = FileType::from_raw_mode(stat.st_mode);
    if kind == FileType::Directory {
        let dir_fd = open_beneath_no_xdev(parent_fd, name, expected_dev)?;
        let open_stat = fstat(&dir_fd).map_err(std::io::Error::from)?;
        if open_stat.st_dev as u64 != expected_dev
            || open_stat.st_ino != stat.st_ino
            || open_stat.st_uid != expected_uid
        {
            bail!("directory changed while discarding set-aside data");
        }
        let iter_fd =
            open_beneath_no_xdev(dir_fd.as_fd(), std::ffi::OsStr::new("."), expected_dev)?;
        let mut children = Vec::new();
        for entry in Dir::read_from(&iter_fd).map_err(std::io::Error::from)? {
            let entry = entry.map_err(std::io::Error::from)?;
            let raw = entry.file_name().to_bytes();
            if raw == b"." || raw == b".." {
                continue;
            }
            children.push(std::ffi::OsString::from(std::ffi::OsStr::from_bytes(raw)));
        }
        drop(iter_fd);
        let mut total = 0u64;
        for child in &children {
            total += remove_dir_contents_at(dir_fd.as_fd(), child, expected_dev, expected_uid)?;
        }
        drop(dir_fd);
        unlinkat(parent_fd, name, AtFlags::REMOVEDIR).map_err(std::io::Error::from)?;
        Ok(total)
    } else {
        let size = if kind == FileType::RegularFile {
            u64::try_from(stat.st_size).unwrap_or(0)
        } else {
            0
        };
        unlinkat(parent_fd, name, AtFlags::empty()).map_err(std::io::Error::from)?;
        Ok(size)
    }
}

/// How many changes an account still holds that have not reached the cloud.
///
/// For a window deciding what to ask before removing an account: with zero the
/// question is "remove?", with more it is "remove and discard these?". Takes the
/// same locks `forget` takes and refuses an enabled account for the same reason.
pub fn unsent_changes(state: &Path, label: &str) -> Result<usize> {
    unsent_selected(state, |a| a.label == label)
}

pub fn unsent_changes_by_id(state: &Path, id: &str) -> Result<usize> {
    unsent_selected(state, |a| a.id == id)
}

fn unsent_selected(state: &Path, selected: impl Fn(&Account) -> bool) -> Result<usize> {
    let _lock = config_lock(state)?;
    let account = Settings::load(state)?
        .accounts
        .into_iter()
        .find(selected)
        .context("the selected account is no longer configured")?;
    let label = &account.label;
    let _operation = account_operation(state, &account.id)?;
    if account.enabled {
        bail!("{label} is still enabled; disable it first");
    }
    unsent_uploads(&state.join("accounts").join(&account.id), &account.id)
}
/// How many uploads are still waiting, without disturbing them.
///
/// Opening the journal takes its lock, so this runs only under
/// `account_operation` and only for an account nothing is running.
fn unsent_uploads(directory: &Path, owner: &str) -> Result<usize> {
    let journal = directory.join("journal");
    if !journal.exists() {
        return Ok(0);
    }
    let open = crate::journal::UploadJournal::open(&journal, owner, u64::MAX)
        .context("could not read the account's pending uploads")?;
    open.unsent_work()
        .context("could not count the account's unsent changes")
}
pub async fn keyring_check() -> Result<()> {
    let key = format!("selftest-{}", uuid::Uuid::new_v4());
    let value = secrecy::SecretString::from("cirrove-synthetic-keyring-check");
    let vault = DesktopVault;
    vault.save(&key, value).await?;
    let result = vault.load(&key).await;
    vault.remove(&key).await?;
    use secrecy::ExposeSecret;
    if result?.as_ref().map(|v| v.expose_secret()) != Some("cirrove-synthetic-keyring-check") {
        bail!("desktop keyring verification failed");
    }
    println!("Desktop keyring write/read/removal passed using a synthetic Cirrove credential.");
    Ok(())
}
/// Which drive the person picked, or an error that says what to do instead.
///
/// `read` is what `read_line` returned: zero means end of input, which is what
/// a command with nothing connected to its input sees. That is not the same as
/// someone pressing Enter to cancel, and it is the case that matters -- a
/// desktop sign-in reaches `connect` with no terminal, gets all the way through
/// the browser, and would otherwise be told that an empty string is not an
/// integer. The grant is already spent by then, so the message has to name the
/// flag that avoids the question rather than describe a parse failure.
fn drive_choice(read: usize, line: &str, listing: &str) -> Result<usize> {
    let answer = line.trim();
    if read == 0 {
        bail!(
            "no drive was chosen: this command asks which drive to mount and \
             nothing is connected to its input. The sign-in itself succeeded. \
             Run it again naming the drive, which skips the question:\n{listing}"
        );
    }
    if answer.is_empty() {
        bail!("cancelled: no drive was chosen. To connect without being asked:\n{listing}");
    }
    answer
        .parse::<usize>()
        .with_context(|| format!("{answer:?} is not a drive number"))
}

/// An offline account held against mount, settings changes and journal workers.
/// No credentials, provider, migration or recovery worker is constructed.
pub struct OfflineRecovery {
    account_id: String,
    journal: crate::journal::RecoveryJournal,
    state: PathBuf,
    mounts: Vec<PathBuf>,
    _operation: ConfigLock,
    _owner: File,
}
impl OfflineRecovery {
    pub fn open(state: &Path, label: &str) -> Result<Self> {
        let resolved = state.canonicalize()?;
        let state = resolved.as_path();
        let _settings = config_lock(state)?;
        let settings = Settings::load(state)?;
        let account = settings
            .accounts
            .iter()
            .find(|a| a.label == label)
            .context("no account carries that label")?;
        let operation = account_operation(state, &account.id)?;
        if account.enabled {
            bail!(
                "disable this account before offline recovery; use export-save for an active drive"
            );
        }
        let directory = state.join("accounts").join(&account.id);
        if !directory.is_dir() {
            bail!("this account has no retained local data");
        }
        let owner = account_lock(&directory)?;
        let journal =
            crate::journal::RecoveryJournal::open(&directory.join("journal"), &account.id)
                .context("could not open the retained journal for read-only recovery")?;
        Ok(Self {
            account_id: account.id.clone(),
            journal,
            state: state.canonicalize()?,
            mounts: settings
                .accounts
                .iter()
                .map(|a| a.mount_path.clone())
                .collect(),
            _operation: operation,
            _owner: owner,
        })
    }
    pub fn account_id(&self) -> &str {
        &self.account_id
    }
    pub fn list(&self, after: u64, limit: u32) -> Result<Vec<crate::recent::LocalChange>> {
        self.journal
            .list(after, limit)?
            .into_iter()
            .map(|record| {
                let name = match &record.intent {
                    crate::journal::UploadIntent::Create { name, .. } => name.clone(),
                    crate::journal::UploadIntent::Replace { item, .. } => record
                        .remote
                        .as_ref()
                        .map(|node| node.name.clone())
                        .unwrap_or_else(|| item.clone()),
                };
                let state = serde_json::to_value(record.state)?
                    .as_str()
                    .context("invalid save state")?
                    .to_owned();
                Ok(crate::recent::LocalChange {
                    operation: Some(record.id),
                    sequence: record.sequence,
                    name,
                    state,
                    size: record.size,
                    item: None,
                    saved_at: (record.saved_at > 0).then_some(record.saved_at),
                    transferred: record.transferred_bytes,
                    replacement_failure: record.replacement_failure,
                    creation_failure: record.creation_failure,
                })
            })
            .collect()
    }
    fn check_export_destination(&self, destination: &Path) -> Result<()> {
        if !destination.is_absolute()
            || destination.starts_with(&self.state)
            || self
                .mounts
                .iter()
                .any(|mount| destination.starts_with(mount))
        {
            bail!("choose a destination outside Cirrove mounts and local state");
        }
        Ok(())
    }
    pub fn working_list(
        &self,
        after: Option<uuid::Uuid>,
        limit: u32,
    ) -> Result<(Vec<crate::journal::WorkingRecovery>, Option<uuid::Uuid>)> {
        Ok(self.journal.working_list(after, limit)?)
    }
    pub fn export_working(
        &self,
        id: uuid::Uuid,
        generation: u64,
        destination: &Path,
        cancel: &CancellationToken,
        progress: impl FnMut(u64),
    ) -> Result<crate::journal::WorkingExportReceipt> {
        self.check_export_destination(destination)?;
        Ok(self
            .journal
            .export_working(id, generation, destination, cancel, progress)?)
    }
    pub fn export(
        &self,
        id: uuid::Uuid,
        destination: &Path,
        cancel: &CancellationToken,
        progress: impl FnMut(u64),
    ) -> Result<crate::journal::LocalExportReceipt> {
        self.check_export_destination(destination)?;
        Ok(self
            .journal
            .local_export_source(id)?
            .copy_to(destination, cancel, progress)?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const OLD_DAEMON: &[u8] = br#"{"version":"0.8.0","capabilities":{"dropbox-mounted-shares":1}}"#;

    fn mock_daemon(socket: &Path, reply: &'static [u8]) -> Result<tokio::task::JoinHandle<()>> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::UnixListener::bind(socket)?;
        let server = tokio::spawn(async move {
            loop {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut client)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                assert_eq!(line, "capabilities\n");
                client.write_all(reply).await.unwrap();
            }
        });
        Ok(server)
    }

    // Keep the host daemon and other tests out of default socket discovery.
    fn isolated_runtime(test: &str) -> Result<bool> {
        if std::env::var("CIRROVE_TEST_OLD_DAEMON").as_deref() == Ok(test) {
            return Ok(true);
        }
        let temp = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", &format!("accounts::tests::{test}")])
            .env("CIRROVE_TEST_OLD_DAEMON", test)
            .env("XDG_RUNTIME_DIR", temp.path().join("runtime"))
            .env("XDG_STATE_HOME", temp.path())
            .status()?;
        assert!(status.success());
        Ok(false)
    }

    #[tokio::test]
    async fn older_daemon_refuses_only_incompatible_account_settings() -> Result<()> {
        if !isolated_runtime("older_daemon_refuses_only_incompatible_account_settings")? {
            return Ok(());
        }
        let state = crate::state_dir()?;
        private_dir(&state)?;
        let socket = crate::socket_path()?;
        private_dir(socket.parent().unwrap())?;
        let server = mock_daemon(&socket, OLD_DAEMON)?;
        // An invalid label stops sign-in even if the early guard regresses.
        let enrollment = begin_connect_dropbox_shared_with_access(
            state.clone(),
            String::new(),
            "public-fixture-key".into(),
            state.join("unused"),
            AccessMode::ReadWrite,
        )
        .await
        .err()
        .expect("older service cannot enroll a writable share");
        assert!(enrollment.to_string().contains("current Cirrove service"));
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.registration = AppRegistration::Dropbox {
            client_id: "fixture".into(),
        };
        account.drive.drive_type = DROPBOX_MOUNTED_SHARE_TYPE.into();
        account
            .require_settings_support(&state, None, AccessMode::ReadOnly, "123")
            .await?;
        let upgrade = account
            .require_settings_support(&state, None, AccessMode::ReadWrite, "123")
            .await;
        account.registration = AppRegistration::Google {
            client_id: "fixture".into(),
        };
        account
            .require_settings_support(&state, None, AccessMode::ReadOnly, "")
            .await?;
        let workspace = account
            .require_settings_support(&state, None, AccessMode::ReadOnly, "company.example")
            .await;
        account.registration = AppRegistration::Plugin {
            provider_id: "ext.test.store".into(),
            display_name: "Store".into(),
            config: Default::default(),
        };
        let plugin = account
            .require_settings_support(&state, None, AccessMode::ReadOnly, "")
            .await;
        server.abort();
        assert_eq!([upgrade, workspace, plugin].map(|r| r.is_err()), [true; 3]);
        assert!(!state.join("accounts.json").exists());
        Ok(())
    }

    enum Endpoint {
        State,
        Explicit,
        Runtime,
    }

    #[tokio::test]
    async fn custom_state_daemon_refuses_incompatible_settings() -> Result<()> {
        check_custom_daemon(Endpoint::State).await
    }

    #[tokio::test]
    async fn custom_socket_daemon_refuses_incompatible_settings() -> Result<()> {
        check_custom_daemon(Endpoint::Explicit).await
    }

    #[tokio::test]
    async fn locked_custom_state_checks_runtime_daemon_before_saving() -> Result<()> {
        if !isolated_runtime("locked_custom_state_checks_runtime_daemon_before_saving")? {
            return Ok(());
        }
        check_custom_daemon(Endpoint::Runtime).await
    }

    #[tokio::test]
    async fn capability_peer() -> Result<()> {
        let Ok(state) = std::env::var("CIRROVE_TEST_PEER_STATE") else {
            return Ok(());
        };
        let state = PathBuf::from(state);
        let _owner = daemon_lock(&state)?;
        let listener = tokio::net::UnixListener::bind(std::env::var("CIRROVE_TEST_PEER_SOCKET")?)?;
        let reply = if std::env::var("CIRROVE_TEST_PEER_VERSION")? == "0.8.0" {
            serde_json::from_slice(OLD_DAEMON)?
        } else {
            crate::Capabilities::current()
        };
        loop {
            let (mut client, _) = listener.accept().await?;
            // A foreign peer can be rejected before the request is sent.
            if let Ok(verb) = crate::read_request_line(&mut client).await {
                assert_eq!(verb, "capabilities");
                crate::write_reply(&mut client, &reply).await?;
            }
        }
    }

    async fn spawn_capability_peer(
        state: &Path,
        socket: &Path,
        version: &str,
    ) -> Result<tokio::process::Child> {
        use tokio::time::{Duration, sleep, timeout};
        let mut child = tokio::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "accounts::tests::capability_peer"])
            .env("CIRROVE_TEST_PEER_STATE", state)
            .env("CIRROVE_TEST_PEER_SOCKET", socket)
            .env("CIRROVE_TEST_PEER_VERSION", version)
            .kill_on_drop(true)
            .spawn()?;
        timeout(Duration::from_secs(5), async {
            while crate::capabilities(socket).await.is_err() {
                assert!(child.try_wait()?.is_none(), "capability peer exited");
                sleep(Duration::from_millis(10)).await;
            }
            Ok(child)
        })
        .await?
    }

    #[tokio::test]
    async fn foreign_runtime_socket_cannot_authorize_locked_state() -> Result<()> {
        if isolated_runtime("foreign_runtime_socket_cannot_authorize_locked_state")? {
            check_two_daemons(false).await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn foreign_explicit_socket_cannot_authorize_locked_state() -> Result<()> {
        if isolated_runtime("foreign_explicit_socket_cannot_authorize_locked_state")? {
            check_two_daemons(true).await?;
        }
        Ok(())
    }

    async fn check_two_daemons(explicit: bool) -> Result<()> {
        let temp = tempfile::tempdir()?;
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        let runtime = crate::socket_path()?;
        private_dir(runtime.parent().unwrap())?;
        let custom = temp.path().join("custom.sock");
        let (sock_a, sock_b) = if explicit {
            (runtime, custom)
        } else {
            (custom, runtime)
        };
        let mut old = spawn_capability_peer(&a, &sock_a, "0.8.0").await?;
        let mut current = spawn_capability_peer(&b, &sock_b, "0.9.0").await?;
        let cap = crate::EXTERNAL_PROVIDER_PLUGINS_CAPABILITY;
        let upgrade = require_daemon_capability(&a, Some(&sock_a), cap)
            .await
            .unwrap_err();
        assert!(upgrade.to_string().contains("current Cirrove service"));
        require_daemon_capability(&b, Some(&sock_b), cap).await?;
        let foreign =
            require_daemon_capability(&a, explicit.then_some(sock_b.as_path()), cap).await;
        old.kill().await?;
        current.kill().await?;
        let error = foreign
            .expect_err("an unrelated daemon authorized enrollment")
            .to_string();
        if explicit {
            assert!(
                error.contains("different Cirrove state directory"),
                "{error}"
            );
        } else {
            assert!(
                error.contains("another control socket") && error.contains("--socket"),
                "{error}"
            );
        }
        Ok(())
    }

    async fn check_custom_daemon(endpoint: Endpoint) -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path().join("state");
        private_dir(&state)?;
        let _owner = daemon_lock(&state)?;
        let path = match endpoint {
            Endpoint::State => state.join("control.sock"),
            Endpoint::Explicit => temp.path().join("custom.sock"),
            Endpoint::Runtime => {
                let runtime = crate::socket_path()?;
                private_dir(runtime.parent().unwrap())?;
                runtime
            }
        };
        let socket = matches!(endpoint, Endpoint::Explicit).then_some(path.as_path());
        let server = mock_daemon(&path, OLD_DAEMON)?;
        let settings = state.join("accounts.json");
        let vault = ReauthVault::default();
        let credentials = serde_json::from_value(serde_json::json!({
            "access_token":"fixture", "refresh_token":"fixture", "expires_at":0
        }))?;
        let mut google = fixture_account(AccessMode::ReadOnly);
        google.registration = AppRegistration::Google {
            client_id: "123-fixture.apps.googleusercontent.com".into(),
        };
        google.identity.tenant_id = "company.example".into();
        google.drive.drive_type = "my_drive".into();
        google.drive.id.clone_from(&google.root_id);
        let mut share = fixture_account(AccessMode::ReadWrite);
        share.registration = AppRegistration::Dropbox {
            client_id: "public-fixture-key".into(),
        };
        share.identity.tenant_id = "123".into();
        share.identity.subject = "dbid:fixture".into();
        share
            .identity
            .graph_user_id
            .clone_from(&share.identity.subject);
        share.drive.id = "456".into();
        share.drive.drive_type = DROPBOX_MOUNTED_SHARE_TYPE.into();
        share.root_id = "id:mounted-fixture".into();

        if matches!(endpoint, Endpoint::Runtime) {
            // An unrelated runtime daemon must not block offline enrollment,
            // even if a previous owner left its lock file behind.
            let offline = temp.path().join("offline");
            let previous = daemon_lock(&offline)?;
            fs2::FileExt::unlock(&previous)?;
            let offline_vault = ReauthVault::default();
            save_oauth_connection(&offline, None, google.clone(), &credentials, &offline_vault)
                .await?;
            assert_eq!(Settings::load(&offline)?.accounts.len(), 1);
        }

        let refused = |error: Option<anyhow::Error>| {
            error.is_some_and(|e| e.to_string().contains("current Cirrove service"))
        };
        let mut failures = Vec::new();
        let result = begin_connect_dropbox_shared_with_socket(
            state.clone(),
            String::new(),
            "public-fixture-key".into(),
            temp.path().join("mount"),
            AccessMode::ReadWrite,
            socket,
        )
        .await;
        if !refused(result.err()) {
            failures.push("Dropbox share preflight".into());
        }
        for account in [&google, &share] {
            let result =
                save_oauth_connection(&state, socket, account.clone(), &credentials, &vault).await;
            if !refused(result.err()) {
                failures.push(format!("{} enrollment", account.registration.provider_id()));
            }
        }
        let input = plugin::Connection {
            provider_id: "ext.test.store".into(),
            label: "store".into(),
            mount_path: temp.path().join("mount"),
            access: AccessMode::ReadOnly,
            collection: None,
            fields: Default::default(),
        };
        let result = plugin::connect_with_socket(&state, input, &vault, socket).await;
        if !refused(result.err()) {
            failures.push("plugin enrollment".into());
        }
        let result = connect_nextcloud_with_socket(
            state.clone(),
            String::new(),
            String::new(),
            temp.path().join("mount"),
            AccessMode::ReadWrite,
            CancellationToken::new(),
            socket,
        )
        .await;
        if !refused(result.err()) {
            failures.push("Nextcloud enrollment".into());
        }
        if settings.exists() || !vault.0.lock().unwrap().is_empty() {
            failures.push("settings or credentials were published".into());
        }
        for mut account in [google, share] {
            let requested = account.access;
            account.access = AccessMode::ReadOnly;
            account.enabled = true;
            Settings {
                version: 2,
                accounts: vec![account.clone()],
            }
            .save(&state)?;
            let before = std::fs::read(&settings)?;
            // Stop a regressed guard at the operation lock, before any real sign-in.
            let _busy = account_operation(&state, &account.id)?;
            let result = reauthenticate_with_socket(
                state.clone(),
                account.label.clone(),
                Some(requested),
                socket,
            )
            .await;
            assert_eq!(std::fs::read(&settings)?, before);
            if !refused(result.err()) {
                failures.push(format!(
                    "{} reauthentication",
                    account.registration.provider_id()
                ));
            }
        }
        server.abort();
        assert!(
            failures.is_empty(),
            "missing capability refusal for {failures:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn custom_socket_must_be_compatible_alongside_the_state_socket() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let socket = state.join("custom.sock");
        let explicit = mock_daemon(&socket, OLD_DAEMON)?;
        let local = mock_daemon(&state.join("control.sock"), br#"{"capabilities":{}}"#)?;
        require_daemon_capability(
            state,
            Some(&socket),
            crate::DROPBOX_MOUNTED_SHARES_CAPABILITY,
        )
        .await
        .expect_err("the local daemon cannot read mounted shares");
        local.abort();
        explicit.abort();
        Ok(())
    }

    #[tokio::test]
    async fn active_owner_requires_a_reachable_socket() -> Result<()> {
        if !isolated_runtime("active_owner_requires_a_reachable_socket")? {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let missing = temp.path().join("missing.sock");
        let cap = crate::DROPBOX_MOUNTED_SHARES_CAPABILITY;
        for state in [crate::state_dir()?, temp.path().join("custom")] {
            require_daemon_capability(&state, None, cap).await?;
            assert!(!state.join("daemon.lock").exists());
            let owner = daemon_lock(&state)?;
            for socket in [None, Some(missing.as_path())] {
                let error = require_daemon_capability(&state, socket, cap)
                    .await
                    .unwrap_err();
                assert!(error.to_string().contains("--socket"));
            }
            let local = mock_daemon(&state.join("control.sock"), OLD_DAEMON)?;
            require_daemon_capability(&state, None, cap).await?;
            require_daemon_capability(&state, Some(&missing), cap)
                .await
                .unwrap_err();
            local.abort();
            let _ = local.await;
            fs2::FileExt::unlock(&owner)?;
            require_daemon_capability(&state, None, cap).await?;
            daemon_lock(&state)?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn custom_socket_only_missing_or_refused_endpoints_are_offline() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let socket = state.join("custom.sock");
        let check = || {
            require_daemon_capability(
                state,
                Some(&socket),
                crate::GOOGLE_WORKSPACE_DOMAIN_CAPABILITY,
            )
        };
        check().await?;
        drop(tokio::net::UnixListener::bind(&socket)?);
        check().await?;
        let server = mock_daemon(&state.join("control.sock"), b"invalid")?;
        assert!(check().await.is_err());
        server.abort();
        Ok(())
    }

    #[test]
    fn same_name_drive_choices_show_the_bound_ids_in_provider_order() {
        let drive = |id: &str, name: &str, url: &str| DriveInfo {
            id: id.into(),
            name: name.into(),
            drive_type: "documentLibrary".into(),
            web_url: url.into(),
        };
        let choices = [
            drive("b!second", "Documents", ""),
            drive("b!first", "Documents", ""),
            drive(
                "b!third",
                "Documents",
                "https://example.invalid/team?private=1#detail",
            ),
            drive("b!other", "Other", "https://example.invalid/other"),
            drive("b!only", "Only", ""),
        ];
        let details = drive_choice_subtitles(&choices);
        assert_ne!(details[0], details[1]);
        assert_eq!(
            details,
            [
                "documentLibrary · b!second",
                "documentLibrary · b!first",
                "documentLibrary · https://example.invalid/team · b!third",
                "documentLibrary · https://example.invalid/other",
                "documentLibrary · b!only",
            ]
        );
    }

    #[test]
    fn microsoft_drive_id_excludes_links_and_paths_before_sign_in() {
        for id in ["b!Abc_9-xyz", "0123456789ABCDEF"] {
            assert!(valid_microsoft_drive_id(id));
        }
        for id in [
            "",
            ".",
            "..",
            "a b",
            "a\nb",
            "a/b",
            "a\\b",
            "https://example.invalid",
            "id?query",
            "id#fragment",
        ] {
            assert!(!valid_microsoft_drive_id(id));
        }
    }

    const DRIVE_LISTING: &str = "  --drive-id b!abc   (Dokumente)";

    #[test]
    fn microsoft_reauthentication_leaves_a_reconfigured_library_untouched() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path().join("state");
        crate::private_dir(&state)?;
        let mut original = fixture_account(AccessMode::ReadOnly);
        original.enabled = true;
        let mut changed = original.clone();
        changed.drive.id = "different-library".into();
        changed.root_id = "different-root".into();
        Settings {
            version: 2,
            accounts: vec![changed],
        }
        .save(&state)?;
        let before = std::fs::read(state.join("accounts.json"))?;
        assert!(suspend_validated_account(&state, &original).is_err());
        assert_eq!(std::fs::read(state.join("accounts.json"))?, before);
        assert!(!restore_marker(&state, &original.id).exists());
        Ok(())
    }

    #[tokio::test]
    async fn microsoft_reauthentication_requires_the_saved_library_root() -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut original = fixture_account(AccessMode::ReadOnly);
        original.drive.id = "library".into();
        original.drive.drive_type = "documentLibrary".into();
        original.root_id = "saved-root".into();
        for (root, accepted) in [("saved-root", true), ("other-root", false)] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let endpoint = format!("http://{}/v1.0/", listener.local_addr()?);
            let graph = OneDrive::synthetic_loopback(original.id.clone(), &endpoint)?;
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    assert!(headers.len() < 8192);
                    headers.push(socket.read_u8().await.unwrap());
                }
                assert!(headers.starts_with(b"GET /v1.0/drives/library/root "));
                let body = serde_json::json!({
                    "id": root, "name": "Documents", "folder": {},
                    "parentReference": {"driveId": "library"}
                })
                .to_string();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
            });
            let result = verify_microsoft_connection(&graph, &original).await;
            server.await?;
            assert_eq!(result.is_ok(), accepted, "saved root identity must match");
        }
        Ok(())
    }

    #[test]
    fn no_terminal_names_the_flag_rather_than_blaming_a_parse() {
        // read_line returning zero is end of input: a sign-in driven from a
        // desktop, a script or a service reaches the question this way, after
        // the browser half has already succeeded.
        let error = format!("{:#}", drive_choice(0, "", DRIVE_LISTING).unwrap_err());
        assert!(
            error.contains("--drive-id b!abc"),
            "must name the flag and the id: {error}"
        );
        assert!(
            error.contains("sign-in itself succeeded"),
            "must say the sign-in was not wasted: {error}"
        );
        assert!(
            !error.contains("parse"),
            "must not blame an integer parse: {error}"
        );
    }

    #[test]
    fn pressing_enter_is_a_cancellation_and_not_an_absent_terminal() {
        let error = format!("{:#}", drive_choice(1, "\n", DRIVE_LISTING).unwrap_err());
        assert!(error.contains("cancelled"), "{error}");
        assert!(error.contains("--drive-id b!abc"), "{error}");
    }

    #[test]
    fn a_number_is_the_number() {
        assert_eq!(drive_choice(2, "2\n", DRIVE_LISTING).expect("a number"), 2);
    }

    #[test]
    fn a_word_is_reported_as_the_word_it_was() {
        let error = format!("{:#}", drive_choice(5, "two\n", DRIVE_LISTING).unwrap_err());
        assert!(
            error.contains("\"two\""),
            "must quote what was typed: {error}"
        );
    }
    #[test]
    fn a_pin_will_not_migrate_an_index_a_running_daemon_is_reading() {
        let temp = tempfile::tempdir().expect("fixture");
        let state = temp.path().join("state");
        private_dir(&state).expect("state");
        let account = fixture_account(AccessMode::ReadOnly);
        let id = account.id.clone();
        Settings {
            version: 2,
            accounts: vec![account],
        }
        .save(&state)
        .expect("seed");
        let directory = state.join("accounts").join(&id);
        private_dir(&directory).expect("account directory");
        // An index written by an older build.
        let db = directory.join("metadata.db");
        let old = rusqlite::Connection::open(&db).expect("db");
        old.pragma_update(None, "user_version", cirrove_store::SCHEMA_VERSION - 1)
            .expect("older schema");
        drop(old);

        // With no daemon holding the state, migrating on open is the normal path.
        super::refuse_to_migrate_under_a_running_daemon(&state, &db)
            .expect("no daemon, no refusal");

        // With one running, the refusal is the whole point: migrating here leaves
        // that daemon unable to read its own metadata while its mount stays up,
        // which reads as a network fault rather than as what it is.
        let held = daemon_lock(&state).expect("daemon lock");
        let refusal = super::refuse_to_migrate_under_a_running_daemon(&state, &db)
            .expect_err("a running daemon must block the migration");
        let message = format!("{refusal}");
        assert!(message.contains("Install the matching build"), "{message}");

        // An index that is there but cannot be read right now is not the same as
        // no index, and the guard must not treat it as one. SQLite fails this
        // read for reasons that pass -- a busy database, a hot journal, no
        // descriptors left -- and treating any of them as "nothing to migrate"
        // opens the gate at exactly the moment the guard cannot see.
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&db).expect("db metadata").permissions();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o000))
            .expect("make the index unreadable");
        let blind = super::refuse_to_migrate_under_a_running_daemon(&state, &db);
        std::fs::set_permissions(&db, mode).expect("restore");
        let blind = format!(
            "{}",
            blind.expect_err("an unreadable index under a running daemon must be refused")
        );
        assert!(blind.contains("could not be read"), "{blind}");

        // Absent really is nothing to migrate, and must stay allowed -- a guard
        // that refused a first run would make a new account unusable.
        std::fs::remove_file(&db).expect("remove the index");
        super::refuse_to_migrate_under_a_running_daemon(&state, &db)
            .expect("no index at all is nothing to migrate");
        drop(held);
    }
    #[test]
    fn config_writes_are_atomic_and_daemon_ownership_is_exclusive() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        private_dir(&state).unwrap();
        let lock = daemon_lock(&state).unwrap();
        assert!(daemon_lock(&state).is_err());
        drop(lock);
        // Parallel tests launch child processes. Between fork and exec a child
        // can retain the open description underlying flock, even with CLOEXEC.
        // Require prompt eventual release; do not mistake that short interval
        // for a leaked owner or ignore errors other than lock contention.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            match daemon_lock(&state) {
                Ok(reacquired) => {
                    drop(reacquired);
                    break;
                }
                Err(error) => {
                    assert!(
                        error
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock),
                        "{error:#}"
                    );
                    assert!(
                        std::time::Instant::now() < deadline,
                        "owner was not released: {error:#}"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
        Settings::default().save(&state).unwrap();
        assert!(Settings::load(&state).unwrap().accounts.is_empty());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(state.join("accounts.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    #[test]
    fn labels_cannot_escape_mount_names() {
        for label in ["../escape", "a/b", "", "spaces here"] {
            assert!(!valid_label(label));
        }
        assert!(valid_label("work-onedrive"));
    }

    #[test]
    fn open_beneath_no_xdev_falls_back_only_on_enosys() {
        use std::ffi::OsStr;
        use std::os::fd::AsFd;
        use std::os::unix::fs::{MetadataExt, symlink};

        let temp = tempfile::tempdir().unwrap();
        let child = temp.path().join("child");
        std::fs::create_dir(&child).unwrap();
        symlink(&child, temp.path().join("link")).unwrap();
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(temp.path())
            .unwrap();
        let dev = parent.metadata().unwrap().dev();

        // ENOSYS falls back to openat + O_NOFOLLOW + st_dev check.
        open_beneath_no_xdev_with(parent.as_fd(), OsStr::new("child"), dev, |_, _, _, _, _| {
            Err(rustix::io::Errno::NOSYS)
        })
        .expect("ENOSYS fallback must open real child directory on matching device");

        let wrong_dev = open_beneath_no_xdev_with(
            parent.as_fd(),
            OsStr::new("child"),
            dev.wrapping_add(1),
            |_, _, _, _, _| Err(rustix::io::Errno::NOSYS),
        )
        .unwrap_err();
        assert_eq!(wrong_dev.raw_os_error(), Some(libc::EXDEV));

        let sym_err =
            open_beneath_no_xdev_with(parent.as_fd(), OsStr::new("link"), dev, |_, _, _, _, _| {
                Err(rustix::io::Errno::NOSYS)
            })
            .unwrap_err();
        // Linux returns ENOTDIR (or ELOOP) when O_DIRECTORY | O_NOFOLLOW hits a symlink.
        assert!(
            matches!(sym_err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)),
            "unexpected symlink refusal errno: {sym_err:?}"
        );

        for bad in ["..", "child/sub", "/"] {
            let escape_err =
                open_beneath_no_xdev_with(parent.as_fd(), OsStr::new(bad), dev, |_, _, _, _, _| {
                    Err(rustix::io::Errno::NOSYS)
                })
                .unwrap_err();
            assert_eq!(escape_err.raw_os_error(), Some(libc::EXDEV));
        }

        // Non-ENOSYS errors (e.g. seccomp EPERM or VFS EXDEV) must fail closed without fallback.
        for errno in [rustix::io::Errno::PERM, rustix::io::Errno::XDEV] {
            let err = open_beneath_no_xdev_with(
                parent.as_fd(),
                OsStr::new("child"),
                dev,
                |_, _, _, _, _| Err(errno),
            )
            .unwrap_err();
            assert_eq!(err.raw_os_error(), Some(errno.raw_os_error()));
        }
    }
    /// A message that names the package, rather than the errno.
    ///
    /// "could not start the browser: No such file or directory (os error 2)" is
    /// what a person saw on a fresh Arch install, and it named neither the
    /// program nor the package. Every distribution Cirrove ships for calls it
    /// xdg-utils, so the message can say so.
    #[test]
    fn a_missing_xdg_open_names_the_package_and_not_the_errno() {
        let said = browser_failure(std::io::Error::from(std::io::ErrorKind::NotFound)).to_string();
        assert!(said.contains("xdg-open"), "{said}");
        assert!(said.contains("xdg-utils"), "{said}");
        assert!(
            !said.contains("os error"),
            "an errno is not something a person can act on: {said}"
        );
        // Anything else keeps the context it had; only the missing-program case
        // has a remedy worth naming.
        let other =
            browser_failure(std::io::Error::from(std::io::ErrorKind::PermissionDenied)).to_string();
        assert!(other.contains("could not start the browser"), "{other}");
    }

    #[tokio::test]
    async fn login_completion_does_not_wait_for_or_kill_the_browser_launcher() {
        let mut child = tokio::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            await_browser_login(&mut child, async { Ok(7) }),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result, 7);
        assert!(child.try_wait().unwrap().is_none());
        child.kill().await.unwrap();
    }

    /// A permission mode is recorded only when the sign-in that granted it worked.
    ///
    /// `Writeback::new` admits writes on the strength of this field, so recording
    /// a mode the credential does not have is worse than refusing the upgrade: an
    /// application's save would be accepted locally and then refused by the
    /// provider. Adopting `requested` unconditionally makes the read-only rows
    /// below fail.
    #[test]
    fn a_failed_sign_in_never_records_the_permission_it_asked_for() {
        for (had, granted, expected) in [
            (
                AccessMode::ReadOnly,
                Some(AccessMode::ReadWrite),
                AccessMode::ReadWrite,
            ),
            (AccessMode::ReadOnly, None, AccessMode::ReadOnly),
            (
                AccessMode::ReadWrite,
                Some(AccessMode::ReadOnly),
                AccessMode::ReadOnly,
            ),
            (AccessMode::ReadWrite, None, AccessMode::ReadWrite),
        ] {
            for enabled in [false, true] {
                let mut account = fixture_account(had);
                super::settle(&mut account, enabled, granted);
                assert_eq!(account.access, expected, "{had:?}->{granted:?}");
                // The mount's desired state is restored either way; a sign-in
                // attempt is not a way to disable an account by failing.
                assert_eq!(account.enabled, enabled);
            }
        }
    }

    /// An abandoned sign-in puts the account back where it found it.
    ///
    /// Disabling is durable, because it is how the daemon is asked to release the
    /// mount, and what follows is a person in a browser. Without this restore an
    /// interrupted run left the drive unmounted, across reboots, with nothing
    /// said and nothing to read. Deleting the `Drop` impl makes this fail.
    #[test]
    fn an_abandoned_sign_in_restores_the_account_it_disabled() {
        let temp = tempfile::tempdir().expect("fixture");
        let state = temp.path().join("state");
        crate::private_dir(&state).expect("state directory");
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.enabled = true;
        let id = account.id.clone();
        Settings {
            version: 2,
            accounts: vec![account],
        }
        .save(&state)
        .expect("seed");

        // Exactly what reauthenticate does before it waits on the browser.
        let mut disabled = Settings::load(&state).expect("load");
        disabled.accounts[0].enabled = false;
        disabled.save(&state).expect("disable");
        assert!(!Settings::load(&state).expect("load").accounts[0].enabled);

        // The sign-in never finishes: no granted access, guard dropped.
        drop(super::DesiredState {
            state: state.clone(),
            id,
            enabled: true,
            access: None,
            credential_id: None,
            completed: false,
        });

        let after = Settings::load(&state).expect("load");
        assert!(
            after.accounts[0].enabled,
            "an abandoned sign-in left the account disabled and the drive unmounted"
        );
        assert_eq!(
            after.accounts[0].access,
            AccessMode::ReadOnly,
            "and it must not have adopted a permission nobody granted"
        );
    }

    #[test]
    fn completion_reports_failed_persistence_and_rolls_back_the_original_mode() {
        for wrote_before_failure in [false, true] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let mut original = fixture_account(AccessMode::ReadOnly);
            original.enabled = false;
            Settings {
                version: 2,
                accounts: vec![original.clone()],
            }
            .save(&state)
            .expect("seed disabled");
            super::write_restore_marker(&state, &original.id, true).expect("marker");
            let desired = super::DesiredState {
                state: state.clone(),
                id: original.id.clone(),
                enabled: true,
                access: Some(original.access),
                credential_id: None,
                completed: false,
            };
            let result =
                desired.complete_with(Some(AccessMode::ReadWrite), |candidate, location| {
                    assert_eq!(candidate.accounts[0].access, AccessMode::ReadWrite);
                    assert!(candidate.accounts[0].enabled);
                    if wrote_before_failure {
                        // Model an error after atomic rename, e.g. directory fsync.
                        candidate.save(location)?;
                    }
                    anyhow::bail!("injected settings persistence failure")
                });
            assert!(
                result.is_err(),
                "a failed settings commit cannot report a successful sign-in"
            );
            let restored = Settings::load(&state).expect("load");
            assert_eq!(restored.accounts[0].access, AccessMode::ReadOnly);
            assert!(restored.accounts[0].enabled);
            assert!(
                !super::restore_marker(&state, &original.id).exists(),
                "successful rollback clears its marker"
            );
        }
    }

    #[test]
    fn ordinary_completion_preserves_access_without_a_second_settings_write() {
        use std::os::unix::fs::MetadataExt;
        for mode in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            for enabled in [false, true] {
                let temp = tempfile::tempdir().expect("fixture");
                let state = temp.path().join("state");
                crate::private_dir(&state).expect("state");
                let mut original = fixture_account(mode);
                original.enabled = false;
                Settings {
                    version: 2,
                    accounts: vec![original.clone()],
                }
                .save(&state)
                .expect("seed");
                super::write_restore_marker(&state, &original.id, enabled).expect("marker");
                let saved_file = std::cell::RefCell::new(None::<File>);
                super::DesiredState {
                    state: state.clone(),
                    id: original.id.clone(),
                    enabled,
                    access: Some(mode),
                    credential_id: None,
                    completed: false,
                }
                .complete_with(None, |candidate, location| {
                    assert_eq!(candidate.accounts[0].access, mode);
                    candidate.save(location)?;
                    // Hold the committed inode so a second settings rename cannot reuse it.
                    *saved_file.borrow_mut() = Some(File::open(location.join("accounts.json"))?);
                    Ok(())
                })
                .expect("completion");
                let held = saved_file
                    .borrow()
                    .as_ref()
                    .expect("committed file")
                    .metadata()
                    .expect("metadata");
                let current =
                    std::fs::metadata(state.join("accounts.json")).expect("current metadata");
                assert_eq!(
                    (held.dev(), held.ino()),
                    (current.dev(), current.ino()),
                    "Drop wrote settings after successful completion"
                );
                let restored = Settings::load(&state).expect("load");
                assert_eq!(restored.accounts[0].access, mode);
                assert_eq!(restored.accounts[0].enabled, enabled);
                assert!(!super::restore_marker(&state, &original.id).exists());
            }
        }
    }

    #[test]
    fn pending_icloud_access_captures_before_login_and_cancellation_keeps_settings() {
        for requested in [
            None,
            Some(AccessMode::ReadOnly),
            Some(AccessMode::ReadWrite),
        ] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let original = icloud_reauth_fixture();
            Settings {
                version: 2,
                accounts: vec![original.clone()],
            }
            .save(&state)
            .expect("seed");
            let before = std::fs::read(state.join("accounts.json")).expect("bytes");
            let pending = super::begin_reauthenticate_icloud(
                state.clone(),
                original.label.clone(),
                requested,
            )
            .expect("pending");
            assert_eq!(pending.access(), requested.unwrap_or(AccessMode::ReadOnly));
            assert_eq!(pending.apple_id(), original.identity.username);
            assert_eq!(pending.account_id(), original.id);
            drop(pending);
            assert_eq!(
                std::fs::read(state.join("accounts.json")).expect("bytes"),
                before
            );
            assert!(!super::restore_marker(&state, &original.id).exists());
        }
    }

    #[test]
    fn pending_icloud_access_refuses_settings_changed_while_password_is_entered() {
        let temp = tempfile::tempdir().expect("fixture");
        let state = temp.path().join("state");
        crate::private_dir(&state).expect("state");
        let original = icloud_reauth_fixture();
        let mut settings = Settings {
            version: 2,
            accounts: vec![original.clone()],
        };
        settings.save(&state).expect("seed");
        let pending = super::begin_reauthenticate_icloud(
            state.clone(),
            original.label.clone(),
            Some(AccessMode::ReadWrite),
        )
        .expect("pending");
        settings.accounts[0].cache_bytes += 4096;
        settings.save(&state).expect("changed during sign-in");
        let before = std::fs::read(state.join("accounts.json")).expect("bytes");
        assert!(super::suspend_validated_account(&pending.state, &pending.original).is_err());
        assert_eq!(
            std::fs::read(state.join("accounts.json")).expect("bytes"),
            before
        );
        assert!(!super::restore_marker(&state, &original.id).exists());
    }

    #[test]
    fn pending_icloud_access_rejects_foreign_session_identity_without_settings_changes() {
        let temp = tempfile::tempdir().expect("fixture");
        let state = temp.path().join("state");
        crate::private_dir(&state).expect("state");
        let original = icloud_reauth_fixture();
        Settings {
            version: 2,
            accounts: vec![original.clone()],
        }
        .save(&state)
        .expect("seed");
        let pending = super::begin_reauthenticate_icloud(
            state.clone(),
            original.label.clone(),
            Some(AccessMode::ReadWrite),
        )
        .expect("pending");
        let snapshot = |apple_id: &str| {
            let key = probe_session_key(apple_id).expect("synthetic account hash");
            SecretString::from(serde_json::json!({
                "version": 1, "account_hash": key.strip_prefix("icloud-probe-").expect("hash"),
                "headers": { "scnt":"", "session_id":"", "session_token":"synthetic-not-a-credential", "trust_token":"", "account_country":"", "auth_attributes":"" },
                "drive_endpoint":"https://synthetic.icloud.com/", "docs_endpoint":"https://synthetic.icloud.com/", "cookies":[]
            }).to_string())
        };
        assert!(
            pending
                .validate_snapshot(&snapshot(&original.identity.username))
                .is_ok()
        );
        assert!(
            pending
                .validate_snapshot(&snapshot("foreign@example.invalid"))
                .is_err()
        );
        assert!(Settings::load(&state).expect("settings").accounts[0].enabled);
        assert!(!super::restore_marker(&state, &original.id).exists());
    }

    #[test]
    fn pending_icloud_requested_mode_reaches_durable_completion_preserves_explicit_policy() {
        for initial_access in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            for enabled in [false, true] {
                for requested in [
                    None,
                    Some(AccessMode::ReadOnly),
                    Some(AccessMode::ReadWrite),
                ] {
                    for session_saved in [false, true] {
                        let temp = tempfile::tempdir().expect("fixture");
                        let state = temp.path().join("state");
                        crate::private_dir(&state).expect("state");
                        let mut original = icloud_reauth_fixture();
                        original.enabled = enabled;
                        original.access = initial_access;
                        Settings {
                            version: 2,
                            accounts: vec![original.clone()],
                        }
                        .save(&state)
                        .expect("seed");
                        // Retained journal bytes must not be touched by mode or session persistence.
                        let journal = state.join("accounts").join(&original.id).join("journal");
                        std::fs::create_dir_all(&journal).expect("fixture retained directory");
                        std::fs::write(journal.join("retained-fixture"), b"retained bytes")
                            .expect("fixture bytes");
                        let pending = super::begin_reauthenticate_icloud(
                            state.clone(),
                            original.label.clone(),
                            requested,
                        )
                        .expect("pending");
                        let (_operation, desired) =
                            super::suspend_validated_account(&pending.state, &pending.original)
                                .expect("suspend");
                        let saved = if session_saved {
                            Ok(())
                        } else {
                            Err(anyhow::anyhow!("synthetic session save failure"))
                        };
                        let result =
                            super::complete_icloud_session_save(desired, pending.requested, saved);
                        assert_eq!(result.is_ok(), session_saved);
                        let mut expected = original.clone();
                        if session_saved {
                            expected.access = requested.unwrap_or(initial_access);
                        }
                        let after = Settings::load(&state).expect("settings");
                        assert_eq!(
                            serde_json::to_value(&after.accounts[0]).expect("account"),
                            serde_json::to_value(&expected).expect("expected policy")
                        );
                        assert_eq!(
                            std::fs::read(journal.join("retained-fixture"))
                                .expect("retained bytes"),
                            b"retained bytes"
                        );
                        assert!(!super::restore_marker(&state, &original.id).exists());
                    }
                }
            }
        }
    }

    #[test]
    fn pending_icloud_policy_commit_failure_restores_original_mode_and_enabled_state() {
        for initial_access in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            for enabled in [false, true] {
                for published_before_error in [false, true] {
                    let temp = tempfile::tempdir().expect("fixture");
                    let state = temp.path().join("state");
                    crate::private_dir(&state).expect("state");
                    let mut original = icloud_reauth_fixture();
                    original.access = initial_access;
                    original.enabled = enabled;
                    Settings {
                        version: 2,
                        accounts: vec![original.clone()],
                    }
                    .save(&state)
                    .expect("seed");
                    let requested = match initial_access {
                        AccessMode::ReadOnly => AccessMode::ReadWrite,
                        AccessMode::ReadWrite => AccessMode::ReadOnly,
                    };
                    let pending = super::begin_reauthenticate_icloud(
                        state.clone(),
                        original.label.clone(),
                        Some(requested),
                    )
                    .expect("pending");
                    let (_operation, desired) =
                        super::suspend_validated_account(&pending.state, &pending.original)
                            .expect("suspend");
                    let result = desired.complete_with(Some(requested), |candidate, location| {
                        if published_before_error {
                            candidate.save(location)?;
                        }
                        anyhow::bail!("synthetic policy commit failure");
                    });
                    assert!(result.is_err());
                    let after = Settings::load(&state).expect("rollback");
                    assert_eq!(
                        serde_json::to_value(&after.accounts[0]).expect("after"),
                        serde_json::to_value(&original).expect("original")
                    );
                    assert!(!super::restore_marker(&state, &original.id).exists());
                }
            }
        }
    }

    #[derive(Default)]
    struct ReauthVault(std::sync::Mutex<std::collections::HashMap<String, SecretString>>);
    #[async_trait::async_trait]
    impl CredentialVault for ReauthVault {
        async fn load(&self, key: &str) -> Result<Option<SecretString>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        async fn save(&self, key: &str, value: SecretString) -> Result<()> {
            self.0.lock().unwrap().insert(key.into(), value);
            Ok(())
        }
        async fn remove(&self, key: &str) -> Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[tokio::test]
    async fn plugin_secret_map_round_trips_only_through_the_account_vault() -> Result<()> {
        use cirrove_plugin_protocol::SealedPluginSecrets;
        use secrecy::ExposeSecret;
        let temp = tempfile::tempdir()?;
        let state = temp.path().join("state");
        private_dir(&state)?;
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.registration = AppRegistration::Plugin {
            provider_id: "ext.test.store".into(),
            display_name: "Store".into(),
            config: [("region".into(), "eu".into())].into(),
        };
        let mut secrets = SealedPluginSecrets::default();
        secrets
            .0
            .insert("api_key".into(), "private-sentinel".into());
        let sealed = plugin::seal(&account, secrets)?;
        let vault = ReauthVault::default();
        save_native_connection_with(&state, &account, sealed, &vault, Settings::save).await?;
        let saved = std::fs::read_to_string(state.join("accounts.json"))?;
        assert!(!saved.contains("private-sentinel") && !saved.contains("api_key"));
        let loaded = Settings::load(&state)?;
        let key = &loaded.accounts[0].credential_id;
        let secret = cirrove_auth::load_raw_secret(&vault, key)
            .await?
            .expect("vault item");
        let decoded = SealedPluginSecrets::decode(secret.expose_secret().as_bytes())?;
        assert!(decoded.0["api_key"].expose_secret() == "private-sentinel");
        Ok(())
    }

    async fn check_reauth_switch(had: AccessMode, requested: AccessMode) {
        use secrecy::ExposeSecret;
        for fail in [Some(false), Some(true), None] {
            let temp = tempfile::tempdir().unwrap();
            let state = temp.path().join("state");
            private_dir(&state).unwrap();
            let mut original = fixture_account(had);
            original.enabled = true;
            Settings {
                version: 2,
                accounts: vec![original.clone()],
            }
            .save(&state)
            .unwrap();
            let vault = ReauthVault::default();
            vault
                .save(&original.credential_id, SecretString::from("old"))
                .await
                .unwrap();
            let (_operation, desired) = suspend_validated_account(&state, &original).unwrap();
            let result = complete_reauth(
                desired,
                &original,
                requested,
                &vault,
                async |key| vault.save(key, SecretString::from("new")).await,
                |candidate, location| {
                    assert_eq!(candidate.accounts[0].access, requested);
                    if fail != Some(false) {
                        candidate.save(location)?;
                    }
                    if fail.is_some() {
                        bail!("injected settings persistence failure");
                    }
                    Ok(())
                },
            )
            .await;
            assert_eq!(result.is_err(), fail.is_some());
            let account = Settings::load(&state).unwrap().accounts.remove(0);
            assert!(account.enabled);
            let restored = vault.load(&account.credential_id).await.unwrap().unwrap();
            if fail.is_some() {
                assert_eq!(account.access, had);
                assert_eq!(account.credential_id, original.credential_id);
                assert!(
                    restored.expose_secret() == "old",
                    "settings rollback left the original credential overwritten"
                );
            } else {
                assert_eq!(account.access, requested);
                assert_ne!(account.credential_id, original.credential_id);
                assert!(restored.expose_secret() == "new");
            }
            assert_eq!(vault.0.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn reauth_switch_upgrade_keeps_access_and_credential_together() {
        check_reauth_switch(AccessMode::ReadOnly, AccessMode::ReadWrite).await;
    }

    #[tokio::test]
    async fn reauth_switch_downgrade_keeps_access_and_credential_together() {
        check_reauth_switch(AccessMode::ReadWrite, AccessMode::ReadOnly).await;
    }

    #[tokio::test]
    async fn reauth_retains_both_credentials_when_both_forward_and_rollback_directory_syncs_fail() {
        use secrecy::ExposeSecret;

        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        private_dir(&state).unwrap();
        let mut original = fixture_account(AccessMode::ReadOnly);
        original.enabled = true;
        Settings {
            version: 2,
            accounts: vec![original.clone()],
        }
        .save(&state)
        .unwrap();
        let vault = ReauthVault::default();
        vault
            .save(&original.credential_id, SecretString::from("old"))
            .await
            .unwrap();
        let (_operation, desired) = suspend_validated_account(&state, &original).unwrap();
        let result = complete_reauth_with_rollback(
            desired,
            &original,
            AccessMode::ReadWrite,
            &vault,
            async |key| vault.save(key, SecretString::from("new")).await,
            |candidate, location| {
                // Forward rename succeeds, then its directory sync fails.
                candidate.save(location)?;
                bail!("injected forward directory sync failure after rename");
            },
            |rolled_back, location| {
                // Rollback rename also succeeds (writing original.credential_id),
                // then its directory sync fails so neither publication is durable.
                rolled_back.save(location)?;
                bail!("injected rollback directory sync failure after rename");
            },
        )
        .await;
        assert!(result.is_err());
        let stored = vault.0.lock().unwrap();
        assert_eq!(
            stored.len(),
            2,
            "both credentials must be retained when neither forward nor rollback durability succeeded"
        );
        assert_eq!(
            stored.get(&original.credential_id).unwrap().expose_secret(),
            "old"
        );
        assert!(
            stored
                .values()
                .any(|secret| secret.expose_secret() == "new")
        );
    }

    #[derive(Default)]
    struct ConnectionVault {
        saves: std::sync::atomic::AtomicUsize,
        removes: std::sync::atomic::AtomicUsize,
    }
    #[async_trait::async_trait]
    impl CredentialVault for ConnectionVault {
        async fn load(&self, _: &str) -> Result<Option<SecretString>> {
            panic!("connection persistence does not read credentials")
        }
        async fn save(&self, _: &str, _: SecretString) -> Result<()> {
            self.saves.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        async fn remove(&self, _: &str) -> Result<()> {
            self.removes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn icloud_connection_invalid_identity_refuses_before_any_credential_write() {
        use std::sync::atomic::Ordering;
        for access in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            let mut account = icloud_reauth_fixture();
            account.access = access;
            account.root_id = "foreign-root".into();
            let vault = ConnectionVault::default();
            assert!(
                super::save_native_connection_with(
                    &state,
                    &account,
                    SecretString::from("synthetic-session"),
                    &vault,
                    |_, _| panic!("identity must be rejected before settings persistence")
                )
                .await
                .is_err()
            );
            assert_eq!(vault.saves.load(Ordering::SeqCst), 0);
            assert_eq!(vault.removes.load(Ordering::SeqCst), 0);
            assert!(!state.exists());
        }
    }

    #[tokio::test]
    async fn icloud_connection_failed_commit_keeps_session_if_settings_were_published() {
        use std::sync::atomic::Ordering;
        for published_before_error in [false, true] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let account = icloud_reauth_fixture();
            let vault = ConnectionVault::default();
            assert!(
                super::save_native_connection_with(
                    &state,
                    &account,
                    SecretString::from("synthetic-session"),
                    &vault,
                    |candidate, location| {
                        if published_before_error {
                            candidate.save(location)?;
                        }
                        anyhow::bail!("synthetic error at settings commit")
                    }
                )
                .await
                .is_err()
            );
            assert_eq!(vault.saves.load(Ordering::SeqCst), 1);
            assert_eq!(
                vault.removes.load(Ordering::SeqCst),
                usize::from(!published_before_error)
            );
            let settings = Settings::load(&state).expect("published settings");
            assert_eq!(settings.accounts.len(), usize::from(published_before_error));
            if published_before_error {
                assert_eq!(settings.accounts[0].credential_id, account.credential_id);
                assert!(settings.accounts[0].enabled);
            }
        }
    }

    #[tokio::test]
    async fn icloud_connection_owned_save_reports_published_account() {
        use std::sync::atomic::Ordering;
        for access in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let mut account = icloud_reauth_fixture();
            account.access = access;
            let vault = Arc::new(ConnectionVault::default());
            super::save_native_connection_owned(
                state.clone(),
                account.clone(),
                SecretString::from("synthetic-session"),
                vault.clone(),
            )
            .await
            .expect("durable connection");
            let settings = Settings::load(&state).expect("settings");
            assert_eq!(settings.accounts.len(), 1);
            assert_eq!(settings.accounts[0].access, access);
            assert_eq!(settings.accounts[0].credential_id, account.credential_id);
            assert_eq!(vault.saves.load(Ordering::SeqCst), 1);
            assert_eq!(vault.removes.load(Ordering::SeqCst), 0);
        }
    }

    struct PausedConnectionVault {
        stored: std::sync::atomic::AtomicBool,
        started: tokio::sync::Notify,
        resume: tokio::sync::Notify,
        removed: tokio::sync::Notify,
        fail_readback: bool,
    }
    #[async_trait::async_trait]
    impl CredentialVault for PausedConnectionVault {
        async fn load(&self, _: &str) -> Result<Option<SecretString>> {
            unreachable!("not used by connection persistence")
        }
        async fn save(&self, _: &str, _: SecretString) -> Result<()> {
            self.stored.store(true, std::sync::atomic::Ordering::SeqCst);
            self.started.notify_one();
            self.resume.notified().await;
            if self.fail_readback {
                anyhow::bail!("synthetic credential readback failure");
            }
            Ok(())
        }
        async fn remove(&self, _: &str) -> Result<()> {
            self.stored
                .store(false, std::sync::atomic::Ordering::SeqCst);
            self.removed.notify_one();
            Ok(())
        }
    }

    #[tokio::test]
    async fn icloud_connection_cancelled_save_finishes_cleanup_without_publishing() {
        use std::sync::atomic::{AtomicBool, Ordering};
        for initial_access in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            for fail_readback in [false, true] {
                let temp = tempfile::tempdir().expect("fixture");
                let state = temp.path().join("state");
                crate::private_dir(&state).expect("state");
                let vault = Arc::new(PausedConnectionVault {
                    stored: AtomicBool::new(false),
                    started: tokio::sync::Notify::new(),
                    resume: tokio::sync::Notify::new(),
                    removed: tokio::sync::Notify::new(),
                    fail_readback,
                });
                let mut account = icloud_reauth_fixture();
                account.access = initial_access;
                let task = tokio::spawn(super::save_native_connection_owned(
                    state.clone(),
                    account,
                    SecretString::from("synthetic-session"),
                    vault.clone(),
                ));
                tokio::time::timeout(std::time::Duration::from_secs(2), vault.started.notified())
                    .await
                    .expect("credential save reached deterministic boundary");
                assert!(vault.stored.load(Ordering::SeqCst));
                task.abort();
                assert!(task.await.expect_err("caller cancelled").is_cancelled());
                vault.resume.notify_one();
                tokio::time::timeout(std::time::Duration::from_secs(2), vault.removed.notified())
                    .await
                    .expect("owned persistence must finish cancelled cleanup");
                assert!(!vault.stored.load(Ordering::SeqCst));
                assert!(
                    Settings::load(&state)
                        .expect("settings")
                        .accounts
                        .is_empty()
                );
            }
        }
    }

    fn icloud_reauth_fixture() -> Account {
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.registration = AppRegistration::ICloud;
        account.identity.tenant_id.clear();
        account.identity.graph_user_id.clear();
        account.drive.drive_type = "icloud_drive".into();
        account.root_id = "FOLDER::com.apple.CloudDocs::root".into();
        account.enabled = true;
        account
    }

    #[test]
    fn icloud_reauthentication_refuses_stale_account_before_disabling_or_marking() {
        for change in [
            "label",
            "identity",
            "credential",
            "enabled",
            "mount",
            "removed",
        ] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let original = icloud_reauth_fixture();
            let mut settings = Settings {
                version: 2,
                accounts: vec![original.clone()],
            };
            match change {
                "label" => settings.accounts[0].label = "renamed".into(),
                "identity" => {
                    settings.accounts[0].identity.username = "different@example.test".into()
                }
                "credential" => {
                    settings.accounts[0].credential_id = uuid::Uuid::new_v4().to_string()
                }
                "enabled" => settings.accounts[0].enabled = false,
                "mount" => settings.accounts[0].mount_path = temp.path().join("different-mount"),
                _ => settings.accounts.clear(),
            }
            settings.save(&state).expect("changed settings");
            let before = std::fs::read(state.join("accounts.json")).expect("settings bytes");
            assert!(
                super::suspend_validated_account(&state, &original).is_err(),
                "{change}"
            );
            assert_eq!(
                std::fs::read(state.join("accounts.json")).expect("settings bytes"),
                before
            );
            assert!(!super::restore_marker(&state, &original.id).exists());
        }
    }

    #[test]
    fn config_guard_drop_releases_inherited_description_and_allows_icloud_restore() {
        use std::{
            io::Read,
            os::fd::{AsFd, AsRawFd},
            process::{Child, Command, Stdio},
            sync::mpsc,
            time::Duration,
        };
        // The real pre-exec interval has this same flock lifetime. A controlled
        // CLOEXEC seam retains it after exec without unsafe code or global fork.
        // This is mechanism coverage, not proof of CI's unique cause.
        #[derive(Debug)]
        struct Inheritor(Child);
        impl Drop for Inheritor {
            fn drop(&mut self) {
                // Kill/reap only this exact synthetic child, never a pattern.
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        fn inherit(owner: &(impl AsFd + AsRawFd)) -> Inheritor {
            let identity = rustix::fs::fstat(owner).expect("owner identity");
            let flags = rustix::io::fcntl_getfd(owner).expect("owner flags");
            rustix::io::fcntl_setfd(owner, flags & !rustix::io::FdFlags::CLOEXEC)
                .expect("controlled descriptor inheritance");
            let child = Command::new("python3")
                .args([
                    "-I", "-S", "-c",
                    "import os,signal,sys; signal.alarm(10); held=os.fstat(int(sys.argv[1])); assert (held.st_dev,held.st_ino)==(int(sys.argv[2]),int(sys.argv[3])); sys.stdout.buffer.write(b'ready'); sys.stdout.buffer.flush(); sys.stdin.buffer.read(1)",
                ])
                .arg(owner.as_raw_fd().to_string())
                .arg(identity.st_dev.to_string())
                .arg(identity.st_ino.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map(Inheritor);
            // Install child cleanup before this fallible flag restoration.
            rustix::io::fcntl_setfd(owner, flags).expect("restore original descriptor flags");
            let mut child = child.expect("controlled descriptor holder");
            let mut stdout = child.0.stdout.take().expect("readiness pipe");
            let (send, receive) = mpsc::channel();
            let reader = std::thread::spawn(move || {
                let mut ready = [0; 5];
                let _ = send.send(stdout.read_exact(&mut ready).is_ok() && ready == *b"ready");
            });
            assert!(
                receive
                    .recv_timeout(Duration::from_secs(5))
                    .expect("bounded readiness")
            );
            reader.join().expect("readiness reader");
            child
        }
        for originally_enabled in [false, true] {
            let temp = tempfile::Builder::new()
                .prefix("cirrove-config-inheritance-")
                .tempdir_in("/var/tmp")
                .expect("private fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let mut original = icloud_reauth_fixture();
            original.enabled = originally_enabled;
            Settings {
                version: 2,
                accounts: vec![original.clone()],
            }
            .save(&state)
            .expect("seed");
            let held = super::config_lock(&state).expect("parent settings owner");
            let mut child = inherit(&held);
            assert!(
                super::config_lock(&state).is_err(),
                "live parent remains exclusive"
            );
            assert!(
                super::config_lock(&state).is_err(),
                "a failed contender must not unlock its owner"
            );
            drop(held);
            assert!(child.0.try_wait().expect("holder status").is_none());
            let next = super::config_lock(&state).expect(
                "dropping logical owner must release flock while inherited descriptor stays alive",
            );
            assert!(
                super::config_lock(&state).is_err(),
                "successor owner remains exclusive"
            );
            drop(next);
            let (_operation, desired) = super::suspend_validated_account(&state, &original)
                .expect("validated suspend after inherited description release");
            assert!(!Settings::load(&state).expect("suspended settings").accounts[0].enabled);
            desired
                .complete(None)
                .expect("completed desired-state restore");
            assert_eq!(
                serde_json::to_value(
                    Settings::load(&state).expect("restored settings").accounts[0].clone()
                )
                .expect("account"),
                serde_json::to_value(&original).expect("original")
            );
            assert!(!super::restore_marker(&state, &original.id).exists());
            assert!(child.0.try_wait().expect("holder still alive").is_none());
        }
    }

    #[test]
    fn icloud_reauthentication_keeps_validated_read_only_access_and_desired_state() {
        for originally_enabled in [false, true] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let mut original = icloud_reauth_fixture();
            original.enabled = originally_enabled;
            Settings {
                version: 2,
                accounts: vec![original.clone()],
            }
            .save(&state)
            .expect("seed");
            let (_operation, desired) =
                super::suspend_validated_account(&state, &original).expect("validated account");
            assert!(!Settings::load(&state).expect("load").accounts[0].enabled);
            desired.complete(None).expect("restore");
            let after = Settings::load(&state).expect("load");
            assert_eq!(
                serde_json::to_value(&after.accounts[0]).expect("account"),
                serde_json::to_value(original).expect("original")
            );
        }
    }

    #[test]
    fn explicit_mount_preference_supersedes_interrupted_sign_in() {
        for (old_wish, requested) in [(true, false), (false, true)] {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            crate::private_dir(&state).expect("state");
            let mut account = fixture_account(AccessMode::ReadWrite);
            account.enabled = false; // an interrupted sign-in's temporary disable
            Settings {
                version: 2,
                accounts: vec![account.clone()],
            }
            .save(&state)
            .expect("seed");
            super::write_restore_marker(&state, &account.id, old_wish).expect("old wish");

            super::set_enabled(&state, &account.label, requested).expect("explicit preference");
            super::heal_interrupted_sign_ins(&state).expect("heal");
            super::heal_interrupted_sign_ins(&state).expect("heal again");
            account.enabled = requested;
            assert_eq!(
                serde_json::to_value(&Settings::load(&state).expect("load").accounts[0])
                    .expect("actual account"),
                serde_json::to_value(&account).expect("expected account"),
                "an interrupted sign-in overrode the later explicit mount preference"
            );
            assert!(!super::restore_marker(&state, &account.id).exists());
        }
    }

    mod interrupted_preference_tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn seed(state: &Path, enabled: bool, marker: Option<bool>) -> Account {
            crate::private_dir(state).expect("state");
            let mut account = icloud_reauth_fixture();
            account.enabled = enabled;
            Settings {
                version: 2,
                accounts: vec![account.clone()],
            }
            .save(state)
            .expect("seed");
            if let Some(wish) = marker {
                super::super::write_restore_marker(state, &account.id, wish).expect("marker");
            }
            account
        }

        // Parallel process tests can inherit an operation's CLOEXEC open
        // description between fork and exec. Wait only for that bounded lock
        // contention after the logical owner has returned; never retry writes.
        fn wait_for_operation_release(state: &Path, id: &str) {
            wait_for_operation_release_with(state, id, || {});
        }
        fn wait_for_operation_release_with(state: &Path, id: &str, mut contended: impl FnMut()) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            loop {
                match super::super::account_operation(state, id) {
                    Ok(lease) => {
                        // ConfigLock::drop unlocks inherited copies of this probe's description too.
                        drop(lease);
                        assert!(
                            std::time::Instant::now() <= deadline,
                            "operation release exceeded its bound"
                        );
                        return;
                    }
                    Err(error) => {
                        assert!(
                            error
                                .downcast_ref::<std::io::Error>()
                                .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock),
                            "unexpected operation release error: {error:#}"
                        );
                        assert!(
                            std::time::Instant::now() < deadline,
                            "operation owner was not released: {error:#}"
                        );
                        contended();
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
            }
        }

        #[test]
        fn bounded_operation_release_wait_preserves_busy_until_owner_releases() {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            let account = seed(&state, false, Some(true));
            let before = std::fs::read(state.join("accounts.json")).expect("settings");
            let marker =
                std::fs::read(super::super::restore_marker(&state, &account.id)).expect("marker");
            let held =
                super::super::account_operation(&state, &account.id).expect("controlled owner");
            assert_eq!(
                set_enabled_by_id(&state, &account.id, true),
                Err(PreferenceRefusal::Busy)
            );
            assert_eq!(
                std::fs::read(state.join("accounts.json")).expect("settings"),
                before
            );
            assert_eq!(
                std::fs::read(super::super::restore_marker(&state, &account.id)).expect("marker"),
                marker
            );
            let (send, receive) = std::sync::mpsc::channel::<()>();
            let release = std::thread::spawn(move || {
                receive
                    .recv_timeout(std::time::Duration::from_secs(1))
                    .expect("bounded release signal");
                drop(held);
            });
            let mut send = Some(send);
            // CONTROL_WAIT_BEGIN: omission must expose the old immediate-success assumption.
            wait_for_operation_release_with(&state, &account.id, || {
                if let Some(send) = send.take() {
                    send.send(()).expect("release controlled owner");
                }
            });
            // CONTROL_WAIT_END
            set_enabled_by_id(&state, &account.id, true)
                .expect("preference after controlled owner release");
            assert!(send.is_none(), "the wait must observe actual contention");
            release.join().expect("controlled release thread closed");
            heal_interrupted_sign_ins(&state).expect("heal latest wish");
            assert!(Settings::load(&state).expect("load").accounts[0].enabled);
        }

        #[test]
        fn persistence_failure_retains_explicit_durable_intent() {
            for requested in [false, true] {
                for published_settings in [false, true] {
                    let temp = tempfile::tempdir().expect("fixture");
                    let state = temp.path().join("state");
                    let mut account = seed(&state, !requested, Some(!requested));
                    let result = super::super::update_enabled_with(
                        &state,
                        |a| a.id == account.id,
                        requested,
                        |candidate, directory| {
                            if published_settings {
                                candidate.save(directory)?;
                            }
                            bail!("injected settings persistence failure")
                        },
                    );
                    assert_eq!(result, Err(PreferenceRefusal::Unwritable));
                    assert_eq!(
                        super::super::interrupted_desired_state(&state, &account.id),
                        Some(requested),
                        "a reported persistence error must not revive the old wish"
                    );
                    wait_for_operation_release(&state, &account.id);
                    heal_interrupted_sign_ins(&state).expect("finish durable intent");
                    account.enabled = requested;
                    assert_eq!(
                        serde_json::to_value(&Settings::load(&state).expect("load").accounts[0])
                            .expect("actual"),
                        serde_json::to_value(&account).expect("expected")
                    );
                }
            }
        }

        #[test]
        fn cleanup_failure_retains_only_latest_wish() {
            for requested in [false, true] {
                let temp = tempfile::tempdir().expect("fixture");
                let state = temp.path().join("state");
                let account = seed(&state, !requested, Some(!requested));
                let result = super::super::update_enabled_with(
                    &state,
                    |a| a.id == account.id,
                    requested,
                    |candidate, directory| {
                        candidate.save(directory)?;
                        std::fs::set_permissions(
                            directory,
                            std::fs::Permissions::from_mode(0o500),
                        )?;
                        Ok(())
                    },
                );
                std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700))
                    .expect("restore directory mode");
                result.expect("settings durable despite failed marker unlink");
                assert_eq!(
                    super::super::interrupted_desired_state(&state, &account.id),
                    Some(requested),
                    "failed cleanup must leave the new complete marker"
                );
                wait_for_operation_release(&state, &account.id);
                assert!(!heal_interrupted_sign_ins(&state).expect("same wish"));
                wait_for_operation_release(&state, &account.id);
                set_enabled_by_id(&state, &account.id, !requested).expect("later preference");
                heal_interrupted_sign_ins(&state).expect("heal again");
                assert_eq!(
                    Settings::load(&state).expect("load").accounts[0].enabled,
                    !requested
                );
            }
        }

        #[test]
        fn live_sign_in_refuses_both_public_preference_routes() {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            let account = seed(&state, false, Some(true));
            let before = std::fs::read(state.join("accounts.json")).expect("settings");
            let marker =
                std::fs::read(super::super::restore_marker(&state, &account.id)).expect("marker");
            let _operation =
                account_operation(&state, &account.id).expect("sign-in owns operation");
            assert!(set_enabled(&state, &account.label, true).is_err());
            assert_eq!(
                set_enabled_by_id(&state, &account.id, true),
                Err(PreferenceRefusal::Busy)
            );
            assert_eq!(
                std::fs::read(state.join("accounts.json")).expect("settings"),
                before
            );
            assert_eq!(
                std::fs::read(super::super::restore_marker(&state, &account.id)).expect("marker"),
                marker
            );
        }

        #[test]
        fn marker_failure_before_rename_preserves_previous_file() {
            use std::os::unix::fs::MetadataExt;
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            let account = seed(&state, false, Some(true));
            let marker = super::super::restore_marker(&state, &account.id);
            let held = File::open(&marker).expect("held original marker");
            let bytes = std::fs::read(&marker).expect("marker");
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500))
                .expect("deny new temporary marker");
            let result = super::super::write_restore_marker(&state, &account.id, false);
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700))
                .expect("restore directory mode");
            assert!(result.is_err());
            assert_eq!(std::fs::read(&marker).expect("marker preserved"), bytes);
            assert_eq!(
                std::fs::metadata(&marker).expect("metadata").ino(),
                held.metadata().expect("held").ino()
            );
            assert_eq!(std::fs::read_dir(&state).expect("inventory").count(), 2);
        }

        #[test]
        fn healer_uses_current_account_not_initial_inventory() {
            let temp = tempfile::tempdir().expect("fixture");
            let state = temp.path().join("state");
            let account = seed(&state, true, None);
            let initial_inventory = Settings::load(&state).expect("initial inventory").accounts;
            // A sign-in starts and finishes abandoning its temporary disable
            // after the healer's inventory, but before ownership is acquired.
            let mut current = Settings::load(&state).expect("current");
            current.accounts[0].enabled = false;
            current.save(&state).expect("temporary disable");
            super::super::write_restore_marker(&state, &account.id, true).expect("new marker");
            assert!(
                super::super::heal_interrupted_accounts(&state, initial_inventory)
                    .expect("heal fresh state")
            );
            assert!(Settings::load(&state).expect("load").accounts[0].enabled);
        }

        #[test]
        fn id_preference_preserves_other_accounts_and_no_marker_behavior() {
            for marker in [None, Some(false), Some(true)] {
                for requested in [false, true] {
                    let temp = tempfile::tempdir().expect("fixture");
                    let state = temp.path().join("state");
                    let mut account = seed(&state, !requested, marker);
                    let mut other = fixture_account(AccessMode::ReadWrite);
                    other.id = "00000000-0000-4000-8000-000000000009".into();
                    other.label = "other".into();
                    other.mount_path = "/nonexistent/other-fixture".into();
                    let mut settings = Settings::load(&state).expect("load");
                    settings.accounts.push(other.clone());
                    settings.save(&state).expect("other account");
                    set_enabled_by_id(&state, &account.id, requested)
                        .expect("explicit ID preference");
                    heal_interrupted_sign_ins(&state).expect("heal");
                    account.enabled = requested;
                    let expected = Settings {
                        version: 2,
                        accounts: vec![account.clone(), other],
                    };
                    assert_eq!(
                        serde_json::to_value(Settings::load(&state).expect("load"))
                            .expect("actual"),
                        serde_json::to_value(expected).expect("expected")
                    );
                    assert!(!super::super::restore_marker(&state, &account.id).exists());
                }
            }
        }
    }

    /// A later sign-in must not inherit what an interrupted one left behind.
    ///
    /// This is the failure that actually happened. An earlier attempt disabled the
    /// account and died; a following attempt then read that file, believed
    /// `enabled: false` was the account's own wish, upgraded the permission and
    /// preserved the disable. Settings said `read_write` and the drive was not
    /// mounted at all, with nothing reported wrong. Only the durable marker can
    /// tell the two apart, because the disable itself has to be durable.
    #[test]
    fn a_later_sign_in_does_not_inherit_an_interrupted_ones_disable() {
        let temp = tempfile::tempdir().expect("fixture");
        let state = temp.path().join("state");
        crate::private_dir(&state).expect("state directory");
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.enabled = true;
        let id = account.id.clone();

        // An attempt records its intent, disables, and is killed.
        Settings {
            version: 2,
            accounts: vec![account],
        }
        .save(&state)
        .expect("seed");
        super::write_restore_marker(&state, &id, true).expect("marker");
        let mut settings = Settings::load(&state).expect("load");
        settings.accounts[0].enabled = false;
        settings.save(&state).expect("disable");

        // What the next run reads is the leftover, not the wish.
        assert!(!Settings::load(&state).expect("load").accounts[0].enabled);
        assert_eq!(
            super::interrupted_desired_state(&state, &id),
            Some(true),
            "the marker is what remembers the account was enabled"
        );

        // The daemon puts it back and clears the marker.
        assert!(super::heal_interrupted_sign_ins(&state).expect("heal"));
        assert!(
            Settings::load(&state).expect("load").accounts[0].enabled,
            "an interrupted sign-in kept the drive unmounted"
        );
        assert_eq!(super::interrupted_desired_state(&state, &id), None);
        assert!(
            !super::heal_interrupted_sign_ins(&state).expect("heal"),
            "healing twice must not report a second repair"
        );
    }

    /// A sign-in that is still running owns its own restore.
    #[test]
    fn healing_leaves_an_account_alone_while_its_sign_in_holds_the_operation_lock() {
        let temp = tempfile::tempdir().expect("fixture");
        let state = temp.path().join("state");
        crate::private_dir(&state).expect("state directory");
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.enabled = false;
        let id = account.id.clone();
        Settings {
            version: 2,
            accounts: vec![account],
        }
        .save(&state)
        .expect("seed");
        super::write_restore_marker(&state, &id, true).expect("marker");

        let held = super::account_operation(&state, &id).expect("operation lock");
        assert!(!super::heal_interrupted_sign_ins(&state).expect("heal"));
        assert!(
            !Settings::load(&state).expect("load").accounts[0].enabled,
            "re-enabling mid sign-in would fight the run that disabled it"
        );
        assert_eq!(super::interrupted_desired_state(&state, &id), Some(true));
        drop(held);
        // Parallel tests launch child processes. Between fork and exec a child can
        // retain the open description underlying flock, even with CLOEXEC, so the
        // operation lock this test just dropped can stay held for a short interval.
        // `heal_interrupted_sign_ins` reads that as a sign-in still running and
        // declines, which is correct of it and is what this assertion would
        // otherwise mistake for a failure to heal. Require prompt eventual healing
        // rather than instantaneous healing; the assertion above still proves that
        // a held lock suppresses it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if super::heal_interrupted_sign_ins(&state).expect("heal") {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "an account left disabled by an interrupted sign-in was never restored"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// An older package over a newer settings file must stop, not read what it
    /// does not understand: the version guard is what a rollback relies on.
    #[test]
    fn a_settings_file_from_a_newer_version_is_refused_rather_than_read() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        crate::private_dir(&state).unwrap();
        std::fs::write(
            state.join("accounts.json"),
            br#"{"version":99,"accounts":[]}"#,
        )
        .unwrap();
        let error = Settings::load(&state).unwrap_err().to_string();
        assert!(
            error.contains("unsupported account settings version"),
            "a newer settings file must be refused by name: {error}"
        );
    }

    #[test]
    fn a_google_write_grant_can_enable_a_my_drive_connection() {
        let mut account = fixture_account(AccessMode::ReadWrite);
        account.registration = AppRegistration::Google {
            client_id: "123-fixture.apps.googleusercontent.com".into(),
        };
        account.identity.tenant_id.clear();
        account.drive.id = "root-id".into();
        account.drive.drive_type = "my_drive".into();
        account.root_id = "root-id".into();
        let mut settings = Settings {
            version: 2,
            accounts: vec![account],
        };
        settings
            .validate()
            .expect("a disabled Google write grant is valid");
        settings.accounts[0].enabled = true;
        settings
            .validate()
            .expect("an enabled Google My Drive write connection is valid");
        settings.accounts[0].identity.tenant_id = "org.example".into();
        assert!(settings.validate().is_ok());
        settings.accounts[0].identity.tenant_id = "gmail.com".into();
        assert!(settings.validate().is_err());
    }

    #[test]
    fn dropbox_settings_allow_writes_only_for_the_verified_home() {
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.registration = AppRegistration::Dropbox {
            client_id: "public-fixture-key".into(),
        };
        account.identity.tenant_id = "123".into();
        account.identity.subject = "dbid:fixture".into();
        account.identity.graph_user_id = account.identity.subject.clone();
        account.drive.id = "123".into();
        account.drive.drive_type = DROPBOX_COLLECTION_TYPE.into();
        account.root_id = DROPBOX_ROOT_ID.into();
        let mut settings = Settings {
            version: 2,
            accounts: vec![account],
        };
        settings.validate().unwrap();
        assert!(write_provider(&settings.accounts[0]).is_err());
        settings.accounts[0].access = AccessMode::ReadWrite;
        assert!(settings.validate().is_ok());
        assert!(write_provider(&settings.accounts[0]).is_ok());
        settings.accounts[0].drive.id = "456".into();
        assert!(settings.validate().is_err());
    }

    #[test]
    fn dropbox_mounted_share_requires_its_own_namespace_in_both_modes() {
        let mut account = fixture_account(AccessMode::ReadOnly);
        account.registration = AppRegistration::Dropbox {
            client_id: "public-fixture-key".into(),
        };
        account.identity.tenant_id = "123".into();
        account.identity.subject = "dbid:fixture".into();
        account.identity.graph_user_id = account.identity.subject.clone();
        account.drive.id = "456".into();
        account.drive.drive_type = DROPBOX_MOUNTED_SHARE_TYPE.into();
        account.root_id = "id:mounted-fixture".into();
        let mut settings = Settings {
            version: 2,
            accounts: vec![account],
        };
        settings.validate().unwrap();
        assert!(dropbox_provider(&settings.accounts[0], AccessMode::ReadOnly).is_ok());
        assert!(write_provider(&settings.accounts[0]).is_err());

        settings.accounts[0].access = AccessMode::ReadWrite;
        assert!(settings.validate().is_ok());
        assert!(write_provider(&settings.accounts[0]).is_ok());

        settings.accounts[0].access = AccessMode::ReadOnly;
        settings.accounts[0].drive.id = "123".into();
        assert!(settings.validate().is_err());
    }

    #[test]
    fn a_shared_drive_write_grant_can_enable_a_scoped_connection() {
        let mut account = fixture_account(AccessMode::ReadWrite);
        account.registration = AppRegistration::Google {
            client_id: "123-fixture.apps.googleusercontent.com".into(),
        };
        account.identity.tenant_id.clear();
        account.drive.id = "shared-drive-id".into();
        account.drive.drive_type = "shared_drive".into();
        account.root_id = "shared-drive-id".into();
        let mut settings = Settings {
            version: 2,
            accounts: vec![account],
        };
        settings
            .validate()
            .expect("a disabled Shared Drive account may hold a write grant");
        settings.accounts[0].enabled = true;
        settings
            .validate()
            .expect("an enabled Shared Drive account may use its write grant");
        assert!(write_provider(&settings.accounts[0]).is_ok());
    }

    #[test]
    fn icloud_settings_preserve_identity_checks_for_explicit_read_and_write_modes() {
        for access in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            let mut account = icloud_reauth_fixture();
            account.access = access;
            let settings = Settings {
                version: 2,
                accounts: vec![account.clone()],
            };
            settings.validate().expect("explicit local access policy");
            assert!(
                write_provider(&account).is_err(),
                "context-free factory must still refuse"
            );
            for field in 0..6 {
                let mut invalid = settings.clone();
                let account = &mut invalid.accounts[0];
                match field {
                    0 => account.drive.id = "foreign-drive".into(),
                    1 => account.drive.drive_type = "foreign-type".into(),
                    2 => account.root_id = "foreign-root".into(),
                    3 => account.identity.username.clear(),
                    4 => account.identity.tenant_id = "foreign-tenant".into(),
                    5 => account.identity.graph_user_id = "foreign-subject".into(),
                    _ => unreachable!(),
                }
                assert!(
                    invalid.validate().is_err(),
                    "identity field {field} must remain checked"
                );
            }
            let mut encoded = serde_json::to_value(&settings).expect("settings");
            encoded["accounts"][0]
                .as_object_mut()
                .expect("account")
                .remove("access");
            let defaulted: Settings = serde_json::from_value(encoded).expect("older settings");
            assert_eq!(defaulted.accounts[0].access, AccessMode::ReadOnly);
            defaulted
                .validate()
                .expect("missing access retains safe default");
        }
    }

    fn assert_account_owner_released(directory: &Path) {
        // Parallel tests may fork while a CLOEXEC descriptor is still open.
        // Its inherited open description can outlive the last logical owner
        // until exec. Only lock contention gets this bounded release allowance.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            match account_lock(directory) {
                Ok(reacquired) => {
                    let _ = fs2::FileExt::unlock(&reacquired);
                    drop(reacquired);
                    assert!(
                        std::time::Instant::now() <= deadline,
                        "account release exceeded its bound"
                    );
                    return;
                }
                Err(error) => {
                    assert!(
                        error
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock),
                        "unexpected account release error: {error:#}"
                    );
                    assert!(
                        std::time::Instant::now() < deadline,
                        "last account owner was not released: {error:#}"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
    }

    #[tokio::test]
    async fn owned_poll_account_lease_outlives_stopped_engine_until_provider_drop() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let account = icloud_reauth_fixture();
        let directory = temp.path().join("accounts").join(&account.id);
        let owner = Arc::new(account_lock(&directory)?);
        let lifetime = Arc::downgrade(&owner);
        let provider = provider_with_owned_state(&account, temp.path(), owner.clone())?;
        let engine = crate::engine::Engine::new_with_owner(
            account,
            provider.clone(),
            temp.path().into(),
            owner,
        )
        .await?;
        engine.stop().await;
        drop(engine);
        assert!(
            account_lock(&directory).is_err(),
            "outliving owned provider must retain account lease"
        );
        drop(provider);
        assert!(
            lifetime.upgrade().is_none(),
            "last owned provider drop must release every logical account owner"
        );
        assert_account_owner_released(&directory);
        Ok(())
    }

    #[tokio::test]
    async fn owned_poll_failed_engine_construction_releases_last_account_lease() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let account = icloud_reauth_fixture();
        let directory = temp.path().join("accounts").join(&account.id);
        let owner = Arc::new(account_lock(&directory)?);
        let lifetime = Arc::downgrade(&owner);
        let provider = provider_with_owned_state(&account, temp.path(), owner.clone())?;
        std::fs::write(
            directory.join("metadata.db"),
            b"synthetic invalid SQLite header",
        )?;
        assert!(
            crate::engine::Engine::new_with_owner(account, provider, temp.path().into(), owner)
                .await
                .is_err()
        );
        assert!(
            lifetime.upgrade().is_none(),
            "failed Engine construction must release every logical account owner"
        );
        assert_account_owner_released(&directory);
        Ok(())
    }

    fn fixture_account(access: AccessMode) -> Account {
        Account {
            id: "00000000-0000-4000-8000-000000000007".into(),
            label: "fixture".into(),
            registration: cirrove_auth::AppRegistration::Microsoft {
                client_id: "00000000-0000-4000-8000-000000000001".into(),
                authority: "common".into(),
            },
            identity: cirrove_auth::Identity {
                tenant_id: "00000000-0000-4000-8000-000000000002".into(),
                subject: "fixture".into(),
                username: "fixture@example.invalid".into(),
                graph_user_id: "fixture".into(),
                display_name: "fixture".into(),
            },
            credential_id: "00000000-0000-4000-8000-000000000008".into(),
            access,
            drive: cirrove_onedrive::DriveInfo {
                id: "drive".into(),
                name: "fixture".into(),
                drive_type: "business".into(),
                web_url: "https://example.invalid".into(),
            },
            root_id: "root".into(),
            mount_path: "/nonexistent/reauth-fixture".into(),
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 8 * 1024 * 1024,
        }
    }
    #[test]
    fn forget_waits_for_the_read_only_owner() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = &temp.path().join("state");
        private_dir(state)?;
        let account = fixture_account(AccessMode::ReadOnly);
        Settings {
            version: 2,
            accounts: vec![account.clone()],
        }
        .save(state)?;
        let directory = state.join("accounts").join(&account.id);
        let owner = account_lock(&directory)?;
        assert!(
            forget(state, &account.label, true).is_err(),
            "forget moved a directory owned by a stopping engine"
        );
        assert!(directory.is_dir());
        fs2::FileExt::unlock(&owner)?;
        drop(owner);
        assert_account_owner_released(&directory);
        forget(state, &account.label, false)?;
        Ok(())
    }

    #[test]
    fn forget_refuses_failed_saves_and_unbounded_rows_beyond_one_thousand() -> Result<()> {
        use crate::journal::{UploadJournal, UploadState};
        use cirrove_core::{Scope, upload::UploadIntent};

        let temp = tempfile::tempdir()?;
        let state_buf = temp.path().join("state");
        let state = state_buf.as_path();
        private_dir(state)?;
        let account = fixture_account(AccessMode::ReadWrite);
        Settings {
            version: 2,
            accounts: vec![account.clone()],
        }
        .save(state)?;
        let journal_dir = state.join("accounts").join(&account.id).join("journal");
        let scope = Scope {
            account: account.id.clone(),
            provider: "onedrive".into(),
            collection: "drive".into(),
        };
        {
            let mut journal = UploadJournal::open(&journal_dir, &account.id, 16 * 1024 * 1024)?;
            journal.enqueue(
                scope,
                UploadIntent::Create {
                    parent: "root".into(),
                    name: "refused-save.txt".into(),
                },
                &b"only copy"[..],
            )?;
            let claimed = journal.claim_next()?.expect("claimed");
            journal.stop_attempt(
                claimed.id,
                claimed.attempt.expect("attempt"),
                UploadState::Failed,
            )?;
        }
        assert_eq!(
            unsent_changes(state, &account.label)?,
            1,
            "a failed save has never reached the cloud and must count as unsent"
        );
        assert!(
            forget(state, &account.label, false).is_err(),
            "forget without --discard-unsent must refuse when a failed save remains"
        );

        // Also check >1,000 delivered rows followed by 1 pending save at row 1,001.
        let temp2 = tempfile::tempdir()?;
        let state2_buf = temp2.path().join("state");
        let state2 = state2_buf.as_path();
        private_dir(state2)?;
        Settings {
            version: 2,
            accounts: vec![account.clone()],
        }
        .save(state2)?;
        let journal_dir2 = state2.join("accounts").join(&account.id).join("journal");
        {
            let mut journal = UploadJournal::open(&journal_dir2, &account.id, 32 * 1024 * 1024)?;
            let scope2 = Scope {
                account: account.id.clone(),
                provider: "onedrive".into(),
                collection: "drive".into(),
            };
            for i in 0..1000 {
                let rec = journal.enqueue(
                    scope2.clone(),
                    UploadIntent::Create {
                        parent: "root".into(),
                        name: format!("delivered-{i}.txt"),
                    },
                    &b"ok"[..],
                )?;
                let claimed = journal.claim_next()?.expect("claimed");
                assert_eq!(claimed.id, rec.id);
                let node: cirrove_core::Node = serde_json::from_value(serde_json::json!({
                    "id": format!("remote-{i}"),
                    "parent_id": "root",
                    "name": format!("delivered-{i}.txt"),
                    "kind": "file",
                    "size": 2,
                    "modified_unix": 1,
                    "etag": "e1",
                    "content_version": "c1"
                }))?;
                journal.acknowledge(claimed.id, claimed.attempt.expect("attempt"), node)?;
            }
            journal.enqueue(
                scope2,
                UploadIntent::Create {
                    parent: "root".into(),
                    name: "pending-1001.txt".into(),
                },
                &b"unsent after 1000"[..],
            )?;
        }
        assert_eq!(
            unsent_changes(state2, &account.label)?,
            1,
            "row 1,001 pending save must not be hidden by a 1,000-row page cap"
        );
        assert!(
            forget(state2, &account.label, false).is_err(),
            "forget must refuse when row 1,001 is still pending"
        );
        Ok(())
    }

    #[test]
    fn forget_allows_removal_after_keep_both_resolves_original_and_copy_uploads() -> Result<()> {
        use crate::journal::{UploadJournal, UploadState};
        use cirrove_core::{Scope, upload::UploadIntent};

        let temp = tempfile::tempdir()?;
        let state_buf = temp.path().join("state");
        let state = state_buf.as_path();
        private_dir(state)?;
        let account = fixture_account(AccessMode::ReadWrite);
        Settings {
            version: 2,
            accounts: vec![account.clone()],
        }
        .save(state)?;
        let journal_dir = state.join("accounts").join(&account.id).join("journal");
        {
            let mut journal = UploadJournal::open(&journal_dir, &account.id, 16 * 1024 * 1024)?;
            let scope = Scope {
                account: account.id.clone(),
                provider: "onedrive".into(),
                collection: "drive".into(),
            };
            journal.enqueue(
                scope,
                UploadIntent::Replace {
                    item: "item-1".into(),
                    expected_etag: "e0".into(),
                },
                &b"edited"[..],
            )?;
            let claimed = journal.claim_next()?.expect("claimed");
            journal.stop_attempt(
                claimed.id,
                claimed.attempt.expect("attempt"),
                UploadState::Conflict,
            )?;
            let queued =
                journal.keep_both(claimed.id, "root".into(), "report (local copy).txt".into())?;
            let copy = journal.claim_next()?.expect("queued copy");
            assert_eq!(copy.id, queued.id);
            let node: cirrove_core::Node = serde_json::from_value(serde_json::json!({
                "id": "remote-copy",
                "parent_id": "root",
                "name": "report (local copy).txt",
                "kind": "file",
                "size": 6,
                "modified_unix": 2,
                "etag": "e2",
                "content_version": "c2"
            }))?;
            journal.acknowledge(copy.id, copy.attempt.expect("attempt"), node)?;
        }
        assert_eq!(
            unsent_changes(state, &account.label)?,
            0,
            "a resolved original whose replacement copy uploaded must not block removal"
        );
        assert!(
            forget(state, &account.label, false).is_ok(),
            "forget must succeed cleanly once keep-both copy is uploaded"
        );
        Ok(())
    }

    #[test]
    fn account_operation_releases_immediately_even_when_open_description_is_retained() {
        use std::os::fd::AsFd;
        let temp = tempfile::tempdir().expect("fixture");
        let state = temp.path().join("state");
        private_dir(&state).expect("state");
        let held = account_operation(&state, "00000000-0000-4000-8000-000000000001")
            .expect("initial operation lock");
        let _inherited_before_exec = held
            .as_fd()
            .try_clone_to_owned()
            .expect("duplicate open file description");
        drop(held);
        account_operation(&state, "00000000-0000-4000-8000-000000000001")
            .expect("dropping the guard must unlock flock even before a forked child execs");
    }

    #[tokio::test]
    async fn reauth_icloud_session_save_heals_orphaned_pending_slot_preserving_journal_and_upload_checkpoints()
    -> Result<()> {
        use secrecy::ExposeSecret;
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        #[derive(Default)]
        struct MemoryKeys(std::sync::Mutex<std::collections::HashMap<String, SecretString>>);
        #[async_trait::async_trait]
        impl cirrove_auth::CredentialVault for MemoryKeys {
            async fn load(&self, key: &str) -> Result<Option<SecretString>> {
                Ok(self.0.lock().expect("keys").get(key).cloned())
            }
            async fn save(&self, key: &str, value: SecretString) -> Result<()> {
                self.0.lock().expect("keys").insert(key.into(), value);
                Ok(())
            }
            async fn remove(&self, key: &str) -> Result<()> {
                self.0.lock().expect("keys").remove(key);
                Ok(())
            }
        }

        let temp = tempfile::tempdir()?;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700))?;
        let state = temp.path().join("state");
        private_dir(&state)?;

        let id = uuid::Uuid::new_v4().to_string();
        let apple_id = format!("{id}@example.invalid");
        let credential_id = uuid::Uuid::new_v4().to_string();
        let keys = Arc::new(MemoryKeys::default());
        let _bound = cirrove_icloud::SyntheticAccount::bind(
            &state,
            &id,
            &apple_id,
            &credential_id,
            keys,
            reqwest::Client::new(),
        )
        .await?;

        let account = Account {
            id: id.clone(),
            label: "icloud-reauth".into(),
            registration: AppRegistration::ICloud,
            identity: Identity {
                tenant_id: String::new(),
                subject: "synthetic".into(),
                username: apple_id.clone(),
                graph_user_id: String::new(),
                display_name: "Synthetic".into(),
            },
            credential_id: credential_id.clone(),
            access: AccessMode::ReadWrite,
            drive: cirrove_core::CollectionInfo {
                id: "drive".into(),
                name: "iCloud Drive".into(),
                drive_type: "icloud_drive".into(),
                web_url: "https://www.icloud.com/iclouddrive/".into(),
            },
            root_id: ROOT_ID.into(),
            mount_path: temp.path().join("mount"),
            enabled: true,
            poll_seconds: 3600,
            cache_bytes: 64 * 1024 * 1024,
        };
        Settings {
            version: 2,
            accounts: vec![account.clone()],
        }
        .save(&state)?;

        let account_dir = state.join("accounts").join(&account.id);
        let journal_dir = account_dir.join("journal");
        let (sealed_obj_path, dirty_wf_path) = {
            let mut journal =
                crate::journal::UploadJournal::open(&journal_dir, &account.id, 16 * 1024 * 1024)?;
            let scope = Scope {
                account: account.id.clone(),
                provider: "icloud".into(),
                collection: "drive".into(),
            };
            let wf = journal.create_working(
                scope,
                cirrove_core::Node {
                    id: String::new(),
                    parent_id: Some(ROOT_ID.into()),
                    name: "Retained.txt".into(),
                    kind: cirrove_core::NodeKind::File,
                    size: 0,
                    modified_unix: 0,
                    etag: None,
                    content_version: None,
                    target: None,
                    package: false,
                },
                true,
                &b""[..],
            )?;
            journal.write_working(wf.id, 0, b"retained sealed bytes")?;
            let sealed = journal.seal_working(wf.id)?.expect("sealed");
            journal.write_working(wf.id, 0, b"retained dirty bytes")?;
            (
                journal_dir.join("objects").join(sealed.id.to_string()),
                journal_dir.join("working").join(wf.id.to_string()),
            )
        };
        let uploads_db_before = std::fs::read(journal_dir.join("uploads.db"))?;
        let sealed_obj_before = std::fs::read(&sealed_obj_path)?;
        let dirty_wf_before = std::fs::read(&dirty_wf_path)?;

        let checkpoint_op = uuid::Uuid::new_v4().to_string();
        let checkpoint_dir = account_dir.join("upload-checkpoints").join(&checkpoint_op);
        private_dir(&checkpoint_dir)?;
        let checkpoint_pending = checkpoint_dir.join(".checkpoint.pending");
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&checkpoint_pending)?;
            f.write_all(b"retained-upload-checkpoint-pending")?;
            f.sync_all()?;
        }

        let orphaned_session_pending = account_dir.join(".icloud-session.pending");
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&orphaned_session_pending)?;
            f.write_all(b"orphaned-session-pending")?;
            f.sync_all()?;
        }

        let key = probe_session_key(&apple_id)?;
        let snapshot = SecretString::from(
            serde_json::json!({
                "version": 1,
                "account_hash": key.strip_prefix("icloud-probe-").context("account hash")?,
                "headers": {
                    "scnt": "",
                    "session_id": "",
                    "session_token": "reauthenticated-synthetic-token",
                    "trust_token": "",
                    "account_country": "",
                    "auth_attributes": ""
                },
                "drive_endpoint": "https://synthetic.icloud.com/",
                "docs_endpoint": "https://synthetic.icloud.com/",
                "cookies": []
            })
            .to_string(),
        );

        let (_op_lock, desired) = suspend_validated_account(&state, &account)?;
        let save_result =
            save_reauthenticated_icloud_session(&state, &account, snapshot.clone()).await;
        complete_icloud_session_save(desired, Some(AccessMode::ReadWrite), save_result)?;

        assert!(!orphaned_session_pending.exists());
        assert_eq!(
            std::fs::read(account_dir.join(".icloud-session.pending.quarantined"))?,
            b"orphaned-session-pending"
        );
        let reloaded = SealedSessionVault::new(&state, &account.id)?
            .load(&credential_id)
            .await?
            .context("reloaded session")?;
        assert_eq!(reloaded.expose_secret(), snapshot.expose_secret());
        assert_eq!(
            std::fs::read(&checkpoint_pending)?,
            b"retained-upload-checkpoint-pending"
        );
        assert_eq!(
            std::fs::read(journal_dir.join("uploads.db"))?,
            uploads_db_before
        );
        assert_eq!(std::fs::read(&sealed_obj_path)?, sealed_obj_before);
        assert_eq!(std::fs::read(&dirty_wf_path)?, dirty_wf_before);
        assert!(Settings::load(&state)?.accounts[0].enabled);
        Ok(())
    }

    mod reauth_manager_retained_coupling {
        include!("accounts/reauth_manager_retained_coupling.rs");
    }
}
