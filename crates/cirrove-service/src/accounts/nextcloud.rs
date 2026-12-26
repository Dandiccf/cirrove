//! Nextcloud enrollment, app-password storage, and provider routing.
use super::*;
use cirrove_core::{ProviderError, TokenSource};
use cirrove_nextcloud::{Instance, NextcloudProvider, PROVIDER_ID, ROOT_ID, login};
use secrecy::ExposeSecret;
use std::time::Duration;
use tokio::sync::OnceCell;

const COLLECTION_TYPE: &str = "nextcloud_home";

pub(super) fn validate(account: &Account) -> Result<()> {
    let AppRegistration::Nextcloud { server } = &account.registration else {
        bail!("this operation requires a Nextcloud connection");
    };
    let instance = Instance::parse(server)?;
    if server != instance.as_str()
        || account.root_id != ROOT_ID
        || account.drive.drive_type != COLLECTION_TYPE
        || account.drive.id != account.identity.subject
        || account.identity.subject != account.identity.graph_user_id
        || account.identity.subject.is_empty()
        || account.identity.username.is_empty()
        || !account.identity.tenant_id.is_empty()
    {
        bail!("invalid Nextcloud home collection");
    }
    Ok(())
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Binding {
    server: String,
    user_id: String,
    login_name: String,
}

impl Binding {
    fn for_account(account: &Account) -> Result<Self> {
        validate(account)?;
        let AppRegistration::Nextcloud { server } = &account.registration else {
            bail!("this operation requires a Nextcloud connection");
        };
        Ok(Self {
            server: server.clone(),
            user_id: account.identity.subject.clone(),
            login_name: account.identity.username.clone(),
        })
    }

    fn matches_profile(&self, profile: &login::Profile) -> bool {
        self.user_id == profile.user_id && self.login_name == profile.login_name
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    nextcloud: Binding,
    app_password: String,
}

fn encode(binding: Binding, password: &SecretString) -> Result<SecretString> {
    Ok(SecretString::from(serde_json::to_string(&Credential {
        nextcloud: binding,
        app_password: password.expose_secret().to_owned(),
    })?))
}

fn decode(stored: &SecretString, binding: &Binding) -> Result<SecretString, ProviderError> {
    let credential: Credential =
        serde_json::from_str(stored.expose_secret()).map_err(|_| ProviderError::Authentication)?;
    if credential.nextcloud != *binding || credential.app_password.is_empty() {
        return Err(ProviderError::Authentication);
    }
    Ok(SecretString::from(credential.app_password))
}

struct KeyringPassword {
    id: String,
    binding: Binding,
    password: OnceCell<SecretString>,
}

#[async_trait::async_trait]
impl TokenSource for KeyringPassword {
    async fn access_token(&self) -> Result<SecretString, ProviderError> {
        self.password
            .get_or_try_init(|| async {
                let stored =
                    tokio::time::timeout(Duration::from_secs(30), DesktopVault.load(&self.id))
                        .await
                        .map_err(|_| ProviderError::Unavailable)?
                        .map_err(|_| ProviderError::Unavailable)?
                        .ok_or(ProviderError::Authentication)?;
                decode(&stored, &self.binding)
            })
            .await
            .cloned()
    }
}

pub(super) fn provider(account: &Account) -> Result<Arc<NextcloudProvider>> {
    let binding = Binding::for_account(account)?;
    let instance = Instance::parse(&binding.server)?;
    let login_name = binding.login_name.clone();
    let user_id = binding.user_id.clone();
    let tokens = Arc::new(KeyringPassword {
        id: account.credential_id.clone(),
        binding,
        password: OnceCell::new(),
    });
    Ok(Arc::new(NextcloudProvider::new(
        account.id.clone(),
        account.drive.id.clone(),
        instance,
        login_name,
        user_id,
        tokens,
    )?))
}

async fn sign_in(
    instance: Instance,
    cancel: &CancellationToken,
) -> Result<(login::Profile, SecretString)> {
    DesktopVault::reachable().await?;
    let pending = tokio::select! {
        result = login::PendingLogin::new(instance) => result.context("could not start sign-in at the configured Nextcloud server")?,
        _ = cancel.cancelled() => return Err(ProviderError::Cancelled.into()),
    };
    println!("Opening Nextcloud sign-in in your browser. Grant access to connect your home files.");
    let mut child = open_signin_browser(pending.authorization_url().as_str())?;
    await_browser_login(&mut child, async { Ok(pending.finish(cancel).await?) }).await
}

async fn check_home(
    account: &Account,
    binding: &Binding,
    password: &SecretString,
    cancel: &CancellationToken,
) -> Result<()> {
    let scope = Scope {
        account: account.id.clone(),
        provider: PROVIDER_ID.into(),
        collection: account.drive.id.clone(),
    };
    let provider = NextcloudProvider::new(
        scope.account.clone(),
        scope.collection.clone(),
        Instance::parse(&binding.server)?,
        binding.login_name.clone(),
        binding.user_id.clone(),
        Arc::new(cirrove_core::StaticToken(password.clone())),
    )?;
    provider.children(&scope, ROOT_ID, None, cancel).await?;
    Ok(())
}

pub async fn connect_nextcloud(
    state: PathBuf,
    label: String,
    server: String,
    mount_path: PathBuf,
    access: AccessMode,
    cancel: CancellationToken,
) -> Result<Account> {
    if access == AccessMode::ReadWrite {
        require_default_daemon_capability(&state, crate::NEXTCLOUD_WRITES_CAPABILITY).await?;
    }
    let instance = Instance::parse(&server)?;
    if !valid_label(&label) {
        bail!("use a label of 1–48 letters, digits, hyphens or underscores");
    }
    if !mount_path.is_absolute() {
        bail!("mount path must be absolute");
    }
    super::ensure_mount_outside_state(&state, &mount_path)?;
    crate::manager::validate_mount_directory(&mount_path)?;
    let mount_path = std::fs::canonicalize(mount_path)?;
    {
        let _lock = config_lock(&state)?;
        if Settings::load(&state)?
            .accounts
            .iter()
            .any(|account| account.label == label || account.mount_path == mount_path)
        {
            bail!("this label or mount path is already configured");
        }
    }
    let server = instance.as_str().to_owned();
    let (profile, password) = sign_in(instance, &cancel).await?;
    let account = Account {
        id: uuid::Uuid::new_v4().to_string(),
        label,
        registration: AppRegistration::Nextcloud {
            server: server.clone(),
        },
        identity: Identity {
            tenant_id: String::new(),
            subject: profile.user_id.clone(),
            username: profile.login_name,
            graph_user_id: profile.user_id.clone(),
            display_name: profile.display_name,
        },
        credential_id: uuid::Uuid::new_v4().to_string(),
        access,
        drive: DriveInfo {
            id: profile.user_id,
            name: "Nextcloud".into(),
            drive_type: COLLECTION_TYPE.into(),
            web_url: server,
        },
        root_id: ROOT_ID.into(),
        mount_path,
        enabled: true,
        poll_seconds: 60,
        cache_bytes: 5 * 1024 * 1024 * 1024,
    };
    let binding = Binding::for_account(&account)?;
    check_home(&account, &binding, &password, &cancel).await?;
    let encoded = encode(binding, &password)?;
    tokio::select! {
        _ = cancel.cancelled() => Err(ProviderError::Cancelled.into()),
        result = save_native_connection_owned(state, account.clone(), encoded, Arc::new(DesktopVault)) => {
            result?;
            Ok(account)
        }
    }
}

pub(super) async fn reauthenticate(
    state: &Path,
    original: &Account,
    access: AccessMode,
) -> Result<()> {
    let binding = Binding::for_account(original)?;
    let cancel = CancellationToken::new();
    let (profile, password) = sign_in(Instance::parse(&binding.server)?, &cancel).await?;
    if !binding.matches_profile(&profile) {
        bail!("a different Nextcloud account signed in");
    }
    check_home(original, &binding, &password, &cancel).await?;
    let (_operation, desired) = suspend_validated_account(state, original)?;
    let directory = state.join("accounts").join(&original.id);
    let _owner = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(owner) = account_lock(&directory) {
                break owner;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .context("account did not stop; close files in this mount and try again")?;
    tokio::time::timeout(Duration::from_secs(30), async {
        if let Some(stored) = DesktopVault.load(&original.credential_id).await? {
            decode(&stored, &binding)?;
        }
        DesktopVault
            .save(&original.credential_id, encode(binding, &password)?)
            .await
    })
    .await
    .context("desktop keyring operation timed out")??;
    // Nextcloud issues an app password bound to the same account. The mount
    // access mode is enforced by Cirrove and never widens server permissions.
    desired.complete(Some(access))?;
    println!(
        "{} is signed in to Nextcloud again; access is now {access:?}.",
        original.label
    );
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn nextcloud_password_is_bound_to_instance_and_account() {
        let binding = || Binding {
            server: "https://nextcloud.example.test/".into(),
            user_id: "fixture".into(),
            login_name: "fixture@example.test".into(),
        };
        let password = SecretString::from("fixture-app-password");
        let encoded = encode(binding(), &password).unwrap();
        assert_eq!(
            decode(&encoded, &binding()).unwrap().expose_secret(),
            password.expose_secret()
        );
        let mut other = binding();
        other.server = "https://other.example.test/".into();
        assert!(decode(&encoded, &other).is_err());
        let mut other = binding();
        other.user_id = "other".into();
        assert!(decode(&encoded, &other).is_err());
        assert!(decode(&SecretString::from("unbound-token"), &binding()).is_err());
    }
}
