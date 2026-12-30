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
    let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
    install(dir.path(), true)?;
    let options = || VerifyOptions {
        policy: SandboxPolicy::AutoPreferBubblewrap,
        ..Default::default()
    };
    let report = verify_plugin(dir.path(), options()).await?;
    assert!(report.checks.len() >= 20);
    assert!(report.checks.contains(&"truncated header length"));
    assert!(report.checks.contains(&"truncated header"));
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

#[tokio::test]
async fn verifies_long_feed_and_reports_exhausted_budget() -> anyhow::Result<()> {
    let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
    install(dir.path(), true)?;
    let options = || VerifyOptions {
        policy: SandboxPolicy::AutoPreferBubblewrap,
        config: [("long_feed".into(), "yes".into())].into(),
        ..Default::default()
    };
    verify_plugin(dir.path(), options()).await?;
    let err = verify_plugin(
        dir.path(),
        VerifyOptions {
            max_change_pages: 128,
            ..options()
        },
    )
    .await
    .expect_err("limited budget");
    assert!(err.to_string().contains("page budget exhausted"));
    Ok(())
}

#[tokio::test]
async fn rejects_writable_or_symlinked_ancestors() -> anyhow::Result<()> {
    let root = tempfile::tempdir_in(std::env::current_dir()?)?;
    let parent = root.path().join("parent");
    let dir = parent.join(ID);
    fs::create_dir_all(&dir)?;
    install(&dir, true)?;
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&parent, &link)?;
    let options = || VerifyOptions {
        policy: SandboxPolicy::AutoPreferBubblewrap,
        ..Default::default()
    };
    assert!(verify_plugin(&link.join(ID), options()).await.is_err());
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o775))?;
    assert!(verify_plugin(&dir, options()).await.is_err());
    Ok(())
}

#[tokio::test]
async fn shutdown_drains_sixteen_stalled_reads() -> anyhow::Result<()> {
    use std::time::Duration;
    use tokio::time::timeout;

    let dir = tempfile::tempdir()?;
    let account = account("test", false);
    let scope = account.scope.clone();
    let p = RemotePluginProvider::connect(
        install(dir.path(), true)?,
        account,
        SandboxPolicy::AutoPreferBubblewrap,
    )
    .await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let mut node = p.node(&scope, "initial", &CancellationToken::new()).await?;
    node.id = format!("stall:{}", listener.local_addr()?.port());
    let mut reads = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let (p, scope, node) = (p.clone(), scope.clone(), node.clone());
        reads.spawn(async move {
            p.read_range(&scope, &node, 0, 1, &CancellationToken::new())
                .await
        });
    }
    timeout(Duration::from_secs(5), async {
        for _ in 0..16 {
            listener.accept().await.expect("read dispatched");
        }
    })
    .await?;
    timeout(Duration::from_secs(2), async {
        p.shutdown().await;
        while let Some(read) = reads.join_next().await {
            assert!(matches!(
                read.expect("read task"),
                Err(ProviderError::Cancelled)
            ));
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn validates_names_through_the_plugin() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let p = RemotePluginProvider::connect(
        install(dir.path(), true)?,
        account("test", true),
        SandboxPolicy::AutoPreferBubblewrap,
    )
    .await?;
    let c = &CancellationToken::new();
    assert_eq!(
        p.validate_name_async(&"x".repeat(256), c).await?,
        Some(NameProblem::TooLong)
    );
    assert!(matches!(
        p.validate_name_async("reserved", c).await?,
        Some(NameProblem::Invalid(_))
    ));
    assert_eq!(p.validate_name_async("file", c).await?, None);
    p.shutdown().await;
    Ok(())
}

async fn raw_provider() -> anyhow::Result<(tempfile::TempDir, RemotePluginProvider, Scope)> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("raw"), [])?;
    let trusted = install(dir.path(), true)?;
    let a = account("test", true);
    let s = a.scope.clone();
    let p = RemotePluginProvider::connect(trusted, a, SandboxPolicy::AutoPreferBubblewrap).await?;
    Ok((dir, p, s))
}

#[tokio::test]
async fn host_rejects_short_range_even_without_sdk() -> anyhow::Result<()> {
    let (_dir, p, s) = raw_provider().await?;
    let c = &CancellationToken::new();
    let mut n = p.node(&s, "file", c).await?;
    n.size = 3;
    assert!(matches!(
        p.read_range(&s, &n, 1, 3, c).await,
        Err(ProviderError::Protocol(_))
    ));
    assert_eq!(p.read_range(&s, &n, 2, 3, c).await?, vec![42]);
    p.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn unsupported_relocations_send_no_frames() -> anyhow::Result<()> {
    let (_dir, p, s) = raw_provider().await?;
    let c = &CancellationToken::new();
    let mut before = p.node(&s, "file", c).await?;
    for (kind, parent) in [
        (NodeKind::File, "root"),
        (NodeKind::Folder, "root"),
        (NodeKind::Folder, "other"),
    ] {
        before.kind = kind;
        let r = mutation::MutationRequest {
            scope: s.clone(),
            intent: mutation::MutationIntent::Relocate {
                before: before.clone(),
                parent: parent.into(),
                name: "new".into(),
            },
        };
        assert!(matches!(
            p.mutate(&r, c).await,
            Err(MutationError::Unsupported(_))
        ));
        assert!(matches!(
            p.reconcile_mutation(&r, c).await,
            Err(MutationError::Unsupported(_))
        ));
    }
    assert_eq!(p.node(&s, "file", c).await?.size, 2);
    assert!(!p.supports_file_relocate());
    p.shutdown().await;
    Ok(())
}
