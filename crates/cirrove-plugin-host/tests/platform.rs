mod support;
use cirrove_core::{
    mutation::{MutationError, MutationProvider},
    sharing::ShareError,
    upload::{UploadError, UploadProvider},
    *,
};
use cirrove_plugin_host::*;
use std::{fs, os::unix::fs::PermissionsExt};
use support::*;

#[tokio::test]
async fn verifies_real_subprocess_and_detects_partial_leak() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    install(dir.path(), true)?;
    let options = || VerifyOptions {
        policy: SandboxPolicy::AutoPreferBubblewrap,
        ..Default::default()
    };
    let report = verify_plugin(dir.path(), options()).await?;
    assert!(report.checks.len() >= 20);
    let mut leak = options();
    leak.config.insert("leak".into(), "yes".into());
    let err = verify_plugin(dir.path(), leak)
        .await
        .expect_err("partial leak");
    assert!(err.to_string().contains("canary check"));
    Ok(())
}
#[test]
fn rejects_tampered_disabled_writable_and_escaped_plugins() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join(ID);
    fs::create_dir(&dir)?;
    let plugin = install(&dir, true)?;
    assert_eq!(registry::discover_for_test(root.path())?.len(), 1);
    registry::save_registry(root.path(), std::slice::from_ref(plugin.entry()))?;
    assert_eq!(
        fs::metadata(root.path().join("plugins.json"))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let mut entry = registry::load_registry(root.path())?.remove(0);
    entry.enabled = false;
    assert!(TrustedPlugin::from_entry(entry.clone()).is_err());
    entry.enabled = true;
    let path = dir.join("run");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o777))?;
    assert!(TrustedPlugin::from_entry(entry.clone()).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    fs::write(&path, b"tamper")?;
    assert!(TrustedPlugin::from_entry(entry.clone()).is_err());
    fs::remove_file(&path)?;
    std::os::unix::fs::symlink("/usr/bin/true", &path)?;
    assert!(TrustedPlugin::from_entry(entry).is_err());
    Ok(())
}

#[tokio::test]
async fn distrusts_replies_and_rechecks_on_respawn() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let plugin = install(dir.path(), false)?;
    let a = account("test", true);
    let s = &a.scope.clone();
    let p = RemotePluginProvider::connect(plugin, a, SandboxPolicy::AutoPreferBubblewrap).await?;
    let c = &CancellationToken::new();
    assert!(p.verify_account(c).await?.1.is_some());
    for id in ["wrong", "panic"] {
        assert!(matches!(
            p.node(s, id, c).await,
            Err(ProviderError::Protocol(_))
        ))
    }
    assert!(
        p.node(
            &Scope {
                account: "other".into(),
                ..s.clone()
            },
            "root",
            c
        )
        .await
        .is_err()
    );
    assert!(p.item_web_url(s, "initial", c).await.is_err());
    assert!(matches!(
        p.item_sharing(s, "initial", "", c).await,
        Err(ShareError::UntrustedUrl)
    ));
    let r = upload::UploadRequest {
        scope: s.clone(),
        representation: upload::UploadRepresentation::FileBytes,
        intent: upload::UploadIntent::Replace {
            item: "item".into(),
            expected_etag: "tag".into(),
        },
        size: 1,
        sha256: "0".repeat(64),
    };
    assert!(matches!(
        p.begin_upload(&r, c).await,
        Err(UploadError::Unsupported("plugin lacks conditional replace"))
    ));
    let request = mutation::MutationRequest {
        scope: s.clone(),
        intent: mutation::MutationIntent::CreateFolder {
            parent: "root".into(),
            name: "test".into(),
        },
    };
    assert!(matches!(
        p.mutate(&request, c).await,
        Err(MutationError::Uncertain)
    ));
    let cancel = CancellationToken::new();
    let (result, other) = tokio::join!(p.node(s, "hang", &cancel), async {
        let result = p.node(s, "root", c).await;
        cancel.cancel();
        result
    });
    assert!(matches!(result, Err(ProviderError::Cancelled)));
    other?;
    assert!(p.node(s, "crash", c).await.is_err());
    fs::write(dir.path().join("run"), b"tamper")?;
    assert!(p.node(s, "root", c).await.is_err());
    Ok(())
}

#[test]
fn configured_origin_requires_opt_in_and_exact_authority() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let plugin = install(dir.path(), true)?;
    let mut m = plugin.manifest().clone();
    let config = std::collections::BTreeMap::from([(
        "endpoint".to_owned(),
        "https://bucket.invalid:8443".to_owned(),
    )]);
    let url = "https://bucket.invalid:8443/share";
    assert!(!provider::trusted_url(&m, &config, url));
    m.allow_configured_https_origin = true;
    assert!(provider::trusted_url(&m, &config, url));
    for raw in [
        "https://bucket.invalid/share",
        "https://bucket.invalid:8443.evil.invalid",
        "http://bucket.invalid:8443",
        "https://@bucket.invalid:8443",
        "https://bucket.invalid:8443\\@evil.invalid",
        &format!("{url}{}", "x".repeat(2048)),
    ] {
        assert!(!provider::trusted_url(&m, &config, raw));
    }
    Ok(())
}
