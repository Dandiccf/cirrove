//! S3-compatible reference provider. The adapter owns one endpoint, account and
//! bucket prefix. It never follows redirects or retains a provider error body.
mod model;
mod mutation;
mod read;
mod sigv4;
mod transport;
mod upload;

use cirrove_core::{ProviderError, Scope};
use cirrove_plugin_protocol::{PluginCollectionChoice, SealedPluginSecrets, VerifiedPluginAccount};
pub use model::name_problem;
use secrecy::ExposeSecret;
use std::collections::BTreeMap;
use url::Url;

pub const PLUGIN_PROVIDER_ID: &str = "ext.cirrove.s3";
pub const ROOT_ID: &str = "s3-root";
pub const MANIFEST: &str = include_str!("../manifest.json");
type Result<T> = std::result::Result<T, ProviderError>;
const INVALID: ProviderError = ProviderError::Protocol("invalid S3 configuration or identity");
const BAD_RESPONSE: ProviderError = ProviderError::Protocol("invalid S3 response");

pub struct S3 {
    client: reqwest::Client,
    origin: Url,
    base: Url,
    signer: sigv4::Signer,
    scope: Scope,
    prefix: String,
    write_enabled: bool,
}

impl S3 {
    pub fn new(
        account: &str,
        config: &BTreeMap<String, String>,
        payload: &[u8],
        write_enabled: bool,
    ) -> Result<Self> {
        Self::connect(account, config, payload, write_enabled, false)
    }
    /// Only for synthetic loopback fixtures. No DNS or proxy for plaintext traffic.
    pub fn test_loopback(
        account: &str,
        config: &BTreeMap<String, String>,
        payload: &[u8],
        write_enabled: bool,
    ) -> Result<Self> {
        Self::connect(account, config, payload, write_enabled, true)
    }
    fn connect(
        account: &str,
        cfg: &BTreeMap<String, String>,
        payload: &[u8],
        write_enabled: bool,
        loopback: bool,
    ) -> Result<Self> {
        let field = |k| {
            cfg.get(k)
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .ok_or(INVALID)
        };
        let region = field("region")?;
        let bucket = field("bucket")?;
        let access = field("access_key_id")?;
        let label = |s: &str| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        if account.is_empty()
            || !label(region)
            || bucket.len() > 63
            || !bucket.split('.').all(label)
            || !access
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(INVALID);
        }
        let endpoint = field("endpoint")?;
        let origin = Url::parse(endpoint).map_err(|_| INVALID)?;
        if origin.host().is_none()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.path() != "/"
            || !origin.username().is_empty()
            || origin.password().is_some()
            || endpoint.contains(['\\', '@'])
            || endpoint.chars().any(char::is_control)
        {
            return Err(INVALID);
        }
        if loopback {
            if origin.scheme() != "http"
                || !matches!(origin.host_str(), Some("127.0.0.1" | "[::1]"))
                || origin.port().is_none()
            {
                return Err(INVALID);
            }
        } else if origin.scheme() != "https" {
            return Err(INVALID);
        }
        let mut base = origin.clone();
        match cfg.get("path_style").map(String::as_str).unwrap_or("true") {
            "true" => base.set_path(&format!("/{bucket}/")),
            "false" => {
                let host = origin.domain().ok_or(INVALID)?;
                base.set_host(Some(&format!("{bucket}.{host}")))
                    .map_err(|_| INVALID)?;
            }
            _ => return Err(INVALID),
        }
        let prefix = match cfg.get("prefix").map(String::as_str) {
            None | Some("") => String::new(),
            Some(value) => format!(
                "{}/",
                model::validate(value.strip_suffix('/').unwrap_or(value))?
            ),
        };
        if prefix.len() >= 1024 {
            return Err(INVALID);
        }
        let SealedPluginSecrets(mut secrets) =
            SealedPluginSecrets::decode(payload).map_err(|_| ProviderError::Authentication)?;
        // The host inserts its diagnostic canary alongside the real fields.
        // Never send it to S3 or accept other undeclared credential keys.
        secrets.remove("cirrove_canary");
        let secret = secrets
            .remove("secret_access_key")
            .ok_or(ProviderError::Authentication)?;
        let token = secrets
            .remove("session_token")
            .filter(|s| !s.expose_secret().is_empty());
        if !secrets.is_empty()
            || secret.expose_secret().is_empty()
            || token
                .as_ref()
                .is_some_and(|s| !s.expose_secret().bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(ProviderError::Authentication);
        }
        let signer = sigv4::Signer {
            access: access.into(),
            secret,
            token,
            region: region.into(),
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|_| ProviderError::Unavailable)?;
        let scope = Scope {
            account: account.into(),
            provider: PLUGIN_PROVIDER_ID.into(),
            collection: bucket.into(),
        };
        Ok(Self {
            client,
            origin,
            base,
            signer,
            scope,
            prefix,
            write_enabled,
        })
    }
    fn check(&self, scope: &Scope, write: bool) -> Result<()> {
        if *scope != self.scope || (write && !self.write_enabled) {
            Err(ProviderError::Permission)
        } else {
            Ok(())
        }
    }
    fn subject(&self) -> String {
        sigv4::sha256(format!(
            "{}\n{}\n{}\n{}\n{}",
            self.base, self.signer.region, self.signer.access, self.scope.collection, self.prefix
        ))
    }
    pub async fn verify(
        &self,
        cancel: &cirrove_core::CancellationToken,
    ) -> Result<VerifiedPluginAccount> {
        self.list("", None, false, 1, cancel).await?;
        let bucket = &self.scope.collection;
        let name = format!("{bucket}/{}", self.prefix);
        Ok(VerifiedPluginAccount {
            account_subject: self.subject(),
            display_account: name.clone(),
            tenant_id: String::new(),
            collections: vec![PluginCollectionChoice {
                collection: cirrove_core::CollectionInfo {
                    id: bucket.clone(),
                    name,
                    drive_type: "s3".into(),
                    web_url: String::new(),
                },
                root_id: ROOT_ID.into(),
            }],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addressing_and_prefix_validation() {
        let mut cfg = BTreeMap::from([
            ("endpoint".into(), "https://s3.example.test:8443".into()),
            ("region".into(), "auto".into()),
            ("access_key_id".into(), "test".into()),
            ("bucket".into(), "bucket".into()),
            ("prefix".into(), "safe/".into()),
        ]);
        let connect = |cfg: &BTreeMap<_, _>| {
            S3::new("account", cfg, br#"{"secret_access_key":"fixture"}"#, false)
        };
        let client = connect(&cfg).expect("path style");
        assert_eq!(client.base.as_str(), "https://s3.example.test:8443/bucket/");
        assert_eq!(client.prefix, "safe/");
        cfg.insert("path_style".into(), "false".into());
        let client = connect(&cfg).expect("virtual style");
        assert_eq!(client.base.as_str(), "https://bucket.s3.example.test:8443/");
        for invalid in [
            "/", "../", "base//", "a/../b", "a//b", "a/./b", "/base", "a\0b",
        ] {
            cfg.insert("prefix".into(), invalid.into());
            assert!(connect(&cfg).is_err());
        }
    }
}
