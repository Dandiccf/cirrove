//! Dropbox desktop authorization and binding to its account and home namespace.
use super::*;

pub const SCOPES: &str = "account_info.read files.metadata.read files.content.read";
pub const REDIRECT_PORT: u16 = 53683;
pub(super) const ACCOUNT_URL: &str = "https://api.dropboxapi.com/2/users/get_current_account";

pub(super) fn validate_grant(grant: Option<&str>) -> Result<()> {
    if grant.is_some_and(|grant| {
        !SCOPES
            .split_ascii_whitespace()
            .all(|scope| grant.split_ascii_whitespace().any(|entry| entry == scope))
    }) {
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
    fn permits_read_scope_only_for_the_local_mount() {
        let app = AppRegistration::Dropbox {
            client_id: "fixture-public-key".into(),
        };
        assert_eq!(app.scopes(AccessMode::ReadOnly).unwrap(), SCOPES);
        assert!(app.scopes(AccessMode::ReadWrite).is_err());
        assert!(validate_grant(Some(SCOPES)).is_ok());
        assert!(validate_grant(Some("account_info.read files.metadata.read")).is_err());
    }
}
