//! Dropbox desktop authorization and binding to its account and home namespace.
use super::*;

pub const SCOPES: &str = "account_info.read files.metadata.read files.content.read";
pub const WRITE_SCOPES: &str =
    "account_info.read files.metadata.read files.content.read files.content.write";
pub const REDIRECT_PORT: u16 = 53683;
pub(super) const ACCOUNT_URL: &str = "https://api.dropboxapi.com/2/users/get_current_account";
const CIRROVE_CLIENT_ID: &str = "x9d5ivjnk2ab8ec";

/// The public Cirrove registration, optionally replaced by the distributor.
pub fn default_client_id() -> &'static str {
    option_env!("CIRROVE_DROPBOX_APP_KEY")
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .unwrap_or(CIRROVE_CLIENT_ID)
}

pub(super) fn validate_grant(access: AccessMode, grant: Option<&str>) -> Result<()> {
    let required = match access {
        AccessMode::ReadOnly => SCOPES,
        AccessMode::ReadWrite => WRITE_SCOPES,
    };
    // A write grant needs an explicit scope reply. Older read-only refreshes
    // can omit it when the request did not ask for a scope.
    let valid = grant.map_or(access == AccessMode::ReadOnly, |grant| {
        required
            .split_ascii_whitespace()
            .all(|scope| grant.split_ascii_whitespace().any(|entry| entry == scope))
    });
    if !valid {
        return Err(ProviderError::Authentication.into());
    }
    Ok(())
}

pub fn valid_home_namespace(value: &str) -> bool {
    !value.is_empty() && value.len() <= 32 && value.bytes().all(|b| b.is_ascii_digit())
}

pub(super) async fn identity_at(client: &Client, token: &str, endpoint: &str) -> Result<Identity> {
    let response = client
        .post(endpoint)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| anyhow::Error::from(ProviderError::Unavailable))?;
    let account: CurrentAccount = bounded_json(response).await?;
    account.identity()
}

#[derive(Deserialize)]
struct CurrentAccount {
    account_id: String,
    email: String,
    name: AccountName,
    root_info: RootInfo,
}
#[derive(Deserialize)]
struct AccountName {
    display_name: String,
}
#[derive(Deserialize)]
struct RootInfo {
    home_namespace_id: String,
}

impl CurrentAccount {
    fn identity(self) -> Result<Identity> {
        if !self.account_id.starts_with("dbid:")
            || self.account_id.len() <= "dbid:".len()
            || self.account_id.len() > 128
            || !self.account_id.bytes().all(|b| b.is_ascii_graphic())
            || !valid_home_namespace(&self.root_info.home_namespace_id)
            || self.email.is_empty()
        {
            bail!("Dropbox returned an incomplete account identity");
        }
        Ok(Identity {
            tenant_id: self.root_info.home_namespace_id,
            subject: self.account_id.clone(),
            username: self.email,
            graph_user_id: self.account_id,
            display_name: self.name.display_name,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::tests::MemoryVault;

    #[test]
    fn identity_uses_home_namespace_and_immutable_account_id() {
        let account: CurrentAccount = serde_json::from_value(serde_json::json!({
            "account_id": "dbid:test-user",
            "email": "fixture@example.test",
            "name": {"display_name": "Fixture"},
            "root_info": {".tag": "team", "home_namespace_id": "123", "root_namespace_id": "456"}
        }))
        .unwrap();
        let identity = account.identity().unwrap();
        assert_eq!(identity.tenant_id, "123");
        assert_eq!(identity.subject, "dbid:test-user");
        assert_eq!(identity.graph_user_id, "dbid:test-user");
        assert!(!valid_home_namespace("../123"));
    }

    #[test]
    fn scopes_require_explicit_permission_for_write_access() {
        let app = AppRegistration::Dropbox {
            client_id: "fixture-public-key".into(),
        };
        assert_eq!(app.scopes(AccessMode::ReadOnly).unwrap(), SCOPES);
        assert_eq!(app.scopes(AccessMode::ReadWrite).unwrap(), WRITE_SCOPES);
        assert!(validate_grant(AccessMode::ReadOnly, None).is_ok());
        assert!(validate_grant(AccessMode::ReadOnly, Some(SCOPES)).is_ok());
        assert!(validate_grant(AccessMode::ReadOnly, Some(WRITE_SCOPES)).is_ok());
        assert!(
            validate_grant(
                AccessMode::ReadOnly,
                Some("account_info.read files.metadata.read")
            )
            .is_err()
        );
        assert!(validate_grant(AccessMode::ReadWrite, Some(WRITE_SCOPES)).is_ok());
        assert!(validate_grant(AccessMode::ReadWrite, Some(SCOPES)).is_err());
        assert!(validate_grant(AccessMode::ReadWrite, None).is_err());
    }

    #[tokio::test]
    async fn writable_broker_rejects_a_read_only_grant_before_returning_a_token() {
        let vault = Arc::new(MemoryVault::default());
        let access = AccessMode::ReadOnly;
        let app = AppRegistration::Dropbox {
            client_id: "fixture-public-key".into(),
        };
        let credentials = Credentials {
            access_token: "fixture-access".into(),
            refresh_token: "fixture-refresh".into(),
            expires_at: now() + 300,
            access,
            provider: Some("dropbox".into()),
            client_secret: None,
        };
        save_credentials(vault.as_ref(), "fixture", &credentials)
            .await
            .unwrap();
        let identity = Identity {
            tenant_id: "123".into(),
            subject: "dbid:fixture".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "dbid:fixture".into(),
            display_name: "Fixture".into(),
        };
        let reader = TokenBroker::new(
            app.clone(),
            identity.clone(),
            "fixture".into(),
            vault.clone(),
        )
        .unwrap();
        assert!(reader.access_token().await.is_ok());
        let writer = TokenBroker::new(app, identity, "fixture".into(), vault)
            .unwrap()
            .require_write_access();
        assert!(matches!(
            writer.access_token().await,
            Err(ProviderError::Authentication)
        ));
    }
}
