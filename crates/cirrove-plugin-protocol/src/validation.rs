use super::*;
use anyhow::{Result, ensure};
use url::Url;

pub fn https_origin(raw: &str) -> Option<String> {
    if !cirrove_core::sharing::valid_raw_https_url(raw) {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    (parsed.has_host() && parsed.port() != Some(0)).then(|| parsed.origin().ascii_serialization())
}

fn canonical_https_authority(raw: &str) -> bool {
    // URL parsing normalizes hosts and drops explicit :443. Compare the
    // serialized origin with the whole raw authority, leaving the path alone.
    https_origin(raw).is_some_and(|origin| {
        raw.strip_prefix(&origin)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
    })
}

impl PluginManifest {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.protocol_version == PROTOCOL_VERSION,
            "unsupported protocol"
        );
        ensure!(
            is_valid_plugin_id(&self.provider_id),
            "invalid plugin identity"
        );
        ensure!(
            [&self.display_name, &self.vendor, &self.plugin_version]
                .iter()
                .all(|value| !value.trim().is_empty()),
            "missing plugin metadata"
        );
        let name = &self.executable;
        ensure!(
            name.len() <= 128
                && name
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                && !name.contains(".."),
            "unsafe executable"
        );
        if let Some(homepage) = &self.homepage_url {
            ensure!(
                canonical_https_authority(homepage),
                "invalid plugin homepage"
            );
        }
        for origin in &self.allowed_url_origins {
            ensure!(
                https_origin(origin).as_ref() == Some(origin),
                "invalid HTTPS origin"
            );
        }
        let fields = match &self.auth {
            PluginAuthSpec::Fields { fields } => fields,
            PluginAuthSpec::Oauth2Pkce {
                authorization_endpoint,
                token_endpoint,
                extra_fields,
                read_scopes,
                write_scopes,
            } => {
                ensure!(
                    read_scopes
                        .iter()
                        .chain(write_scopes)
                        .all(|s| !s.trim().is_empty()),
                    "empty OAuth scope"
                );
                for url in [authorization_endpoint, token_endpoint] {
                    ensure!(
                        canonical_https_authority(url) && !url.contains('#'),
                        "invalid OAuth endpoint"
                    );
                }
                extra_fields
            }
        };
        let mut seen = std::collections::HashSet::new();
        for field in fields {
            let id = &field.id;
            ensure!(
                seen.insert(id)
                    && id.len() <= 32
                    && id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    && !field.label.trim().is_empty(),
                "invalid authentication field"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> PluginManifest {
        serde_json::from_value(serde_json::json!({
            "protocol_version":1, "provider_id":"ext.acme.test", "display_name":"Test",
            "vendor":"Acme", "plugin_version":"1", "executable":"test",
            "auth":{"kind":"fields","fields":[{"id":"api_key","label":"Key","secret":true}]},
            "capabilities":{"feed_mode":"incremental"},
            "allowed_url_origins":["https://example.org:8443"]
        }))
        .expect("manifest")
    }

    #[test]
    fn manifest_text_and_oauth_scopes_must_be_nonblank() {
        for blank in ["", "  ", "\t"] {
            for field in ["display_name", "vendor", "plugin_version"] {
                let mut value = serde_json::to_value(fixture()).expect("manifest");
                value[field] = blank.into();
                assert!(
                    serde_json::from_value::<PluginManifest>(value)
                        .expect("manifest")
                        .validate()
                        .is_err(),
                    "{field}"
                );
            }
            for write in [false, true] {
                let mut m = fixture();
                let mut scopes = [vec!["read".into()], vec!["write".into()]];
                scopes[usize::from(write)].push(blank.into());
                let [read_scopes, write_scopes] = scopes;
                m.auth = PluginAuthSpec::Oauth2Pkce {
                    authorization_endpoint: "https://example.org/auth".into(),
                    token_endpoint: "https://example.org/token".into(),
                    read_scopes,
                    write_scopes,
                    extra_fields: vec![],
                };
                assert!(m.validate().is_err());
            }
        }
    }

    #[test]
    fn homepage_requires_https() {
        let mut m = fixture();
        for url in [
            "",
            "http://example.org",
            "https://",
            "https://user@example.org",
        ] {
            m.homepage_url = Some(url.into());
            assert!(m.validate().is_err());
        }
        m.homepage_url = Some("https://example.org/home".into());
        m.validate().expect("https homepage");
    }

    #[test]
    fn homepage_and_oauth_require_canonical_https_authorities() {
        for (url, valid) in [
            ("https://example.org/path?port=:443", true),
            ("https://example.org:8443/path", true),
            ("https://[2001:db8::1]:65535/auth", true),
            ("https://example.org:443/path", false),
            ("https://EXAMPLE.org/path", false),
            ("https://[::1]:443/path", false),
            ("https://example.org:0443", false),
            ("https://example.org:0", false),
            ("https://example.org:65536", false),
            ("https://example.org:", false),
            ("https://%65xample.org", false),
            ("https://@example.org", false),
            ("https://user:pass@example.org", false),
            ("https://example.org/path\\more", false),
            ("https:///missing", false),
            ("http://example.org", false),
        ] {
            let mut m = fixture();
            m.homepage_url = Some(url.into());
            let homepage = m.validate().is_ok();
            m.homepage_url = None;
            let good = "https://example.org/endpoint";
            let mut oauth = |auth: &str, token: &str| {
                m.auth = PluginAuthSpec::Oauth2Pkce {
                    authorization_endpoint: auth.into(),
                    token_endpoint: token.into(),
                    read_scopes: vec![],
                    write_scopes: vec![],
                    extra_fields: vec![],
                };
                m.validate().is_ok()
            };
            assert_eq!(
                [homepage, oauth(url, good), oauth(good, url)],
                [valid; 3],
                "{url}"
            );
        }
    }

    #[test]
    fn executable_is_an_ascii_basename() {
        let mut m = fixture();
        for name in ["_run", "-run", "run me", "a+b", "é", &"x".repeat(129)] {
            m.executable = name.into();
            assert!(m.validate().is_err(), "{name}");
        }
        m.executable = "0X.-_".to_owned() + &"x".repeat(123);
        m.validate().expect("128 bytes");
    }

    #[test]
    fn rejects_unsafe_manifest() {
        let manifest = fixture();
        manifest.validate().expect("valid");
        let mut m = manifest.clone();
        for name in ["", "../exec", ".hidden", "a/b", "a\\b", "a..b", "ab\0c"] {
            m.executable = name.into();
            assert!(m.validate().is_err());
        }
        m = manifest.clone();
        for url in [
            "https://example.org/",
            "https://u@example.org",
            "https://example.org?x",
            "http://example.org",
            "https://EXAMPLE.org",
            "https://example.org:443",
        ] {
            m.allowed_url_origins = vec![url.into()];
            assert!(m.validate().is_err());
        }
        m = manifest.clone();
        if let PluginAuthSpec::Fields { fields } = &mut m.auth {
            fields.push(fields[0].clone());
        }
        assert!(m.validate().is_err());
        m = manifest.clone();
        m.protocol_version = 2;
        assert!(m.validate().is_err());
        m = manifest;
        m.provider_id = "onedrive".into();
        assert!(m.validate().is_err());
    }
}
