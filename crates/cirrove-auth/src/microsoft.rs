//! Microsoft Entra public desktop registration defaults for OneDrive and SharePoint.

const CIRROVE_CLIENT_ID: &str = "801c6e3b-330d-4798-bf3d-2cd04f7c683e";
pub const DEFAULT_AUTHORITY: &str = "common";

/// The public Cirrove Microsoft registration, optionally replaced at build time.
pub fn default_client_id() -> &'static str {
    option_env!("CIRROVE_MICROSOFT_CLIENT_ID")
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(CIRROVE_CLIENT_ID)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{AppRegistration, PendingLogin};
    use std::collections::HashMap;

    #[tokio::test]
    async fn builtin_microsoft_registration_validates_and_targets_common_authority() {
        assert_eq!(CIRROVE_CLIENT_ID, "801c6e3b-330d-4798-bf3d-2cd04f7c683e");
        assert_eq!(DEFAULT_AUTHORITY, "common");
        let app = AppRegistration::Microsoft {
            client_id: default_client_id().into(),
            authority: DEFAULT_AUTHORITY.into(),
        };
        assert!(app.validate().is_ok());

        let pending = PendingLogin::new(app).await.unwrap();
        assert_eq!(
            pending.authorization_url().host_str(),
            Some("login.microsoftonline.com")
        );
        assert_eq!(
            pending.authorization_url().path(),
            "/common/oauth2/v2.0/authorize"
        );
        let query: HashMap<_, _> = pending.authorization_url().query_pairs().collect();
        assert_eq!(query.get("client_id").unwrap(), default_client_id());
    }
}
