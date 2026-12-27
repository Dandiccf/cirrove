//! Loopback binding for downstream tests, compiled only with `test-support`.
//!
//! Ordinary sealed-session constructors take no transport and read their
//! wrapping keys from the desktop Secret Service. A test binding replaces only
//! those two edges for one random synthetic account, so the adapters, sealed
//! files, checkpoints and snapshot validation remain the production ones.
use crate::{ICloudReadSession, SealedSessionVault, account_hash};
use anyhow::{Context, Result, bail};
use cirrove_auth::CredentialVault;
use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

/// Host named by the repository's synthetic loopback certificate.
const ORIGIN: &str = "https://fixture.icloud-content.com/";

struct Binding {
    account: String,
    apple: String,
    keys: Arc<dyn CredentialVault>,
    client: reqwest::Client,
}
static BINDINGS: Mutex<Vec<Binding>> = Mutex::new(Vec::new());

fn bindings() -> MutexGuard<'static, Vec<Binding>> {
    BINDINGS.lock().unwrap_or_else(|error| error.into_inner())
}

/// Releases the binding when the fixture ends.
pub struct SyntheticAccount {
    account: String,
}
impl SyntheticAccount {
    /// Save a synthetic session through the normal sealed vault, with `keys`
    /// standing in for the Secret Service and `client` for Apple's network.
    pub async fn bind(
        state: &Path,
        account: &str,
        apple_id: &str,
        credential: &str,
        keys: Arc<dyn CredentialVault>,
        client: reqwest::Client,
    ) -> Result<Self> {
        if !apple_id.ends_with(".invalid") {
            bail!("a synthetic Apple account must use a reserved .invalid name");
        }
        let apple = account_hash(apple_id)?;
        {
            let mut bound = bindings();
            if bound
                .iter()
                .any(|b| b.account == account || b.apple == apple)
            {
                bail!("synthetic iCloud account is already bound");
            }
            bound.push(Binding {
                account: account.into(),
                apple: apple.clone(),
                keys,
                client,
            });
        }
        let guard = Self {
            account: account.into(),
        };
        let mut session = ICloudReadSession::new()?;
        session.account_hash = Some(apple);
        session.headers.session_token = "synthetic-session-token".into();
        // The stored snapshot satisfies the production endpoint policy. The
        // binding substitutes the loopback origin only after that check.
        let endpoint: url::Url = "https://synthetic.icloud.com/".parse()?;
        session.drive_endpoint = Some(endpoint.clone());
        session.docs_endpoint = Some(endpoint);
        SealedSessionVault::new(state, account)?
            .save(credential, session.session_snapshot()?)
            .await
            .context("cannot seal the synthetic iCloud session")?;
        Ok(guard)
    }
}
impl Drop for SyntheticAccount {
    fn drop(&mut self) {
        bindings().retain(|b| b.account != self.account);
    }
}

pub(crate) fn keys(account: &str) -> Option<Arc<dyn CredentialVault>> {
    bindings()
        .iter()
        .find(|b| b.account == account)
        .map(|b| b.keys.clone())
}

pub(crate) fn attach(session: &mut ICloudReadSession) -> Result<()> {
    let client = bindings()
        .iter()
        .find(|b| session.account_hash.as_ref() == Some(&b.apple))
        .map(|b| b.client.clone());
    if let Some(client) = client {
        session.http = client;
        session.drive_endpoint = Some(ORIGIN.parse()?);
        session.docs_endpoint = Some(ORIGIN.parse()?);
    }
    Ok(())
}
