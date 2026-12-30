//! Real kernel mounts backed only by the synthetic, out-of-process SDK fixture.
#![allow(clippy::unwrap_used)]
#[path = "../../cirrove-plugin-host/tests/support/mod.rs"]
mod support;
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::*;
use cirrove_plugin_host::*;
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    filesystem::CloudFs,
    journal::{UploadJournal, UploadState},
    writable::WritableSession,
};
use secrecy::SecretString;
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
struct Vault(Mutex<HashMap<String, SecretString>>);
#[async_trait]
impl CredentialVault for Vault {
    async fn load(&self, k: &str) -> anyhow::Result<Option<SecretString>> {
        Ok(self.0.lock().unwrap().get(k).cloned())
    }
    async fn save(&self, k: &str, v: SecretString) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(k.into(), v);
        Ok(())
    }
    async fn remove(&self, k: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(k);
        Ok(())
    }
}
fn account(mount: &Path) -> Account {
    Account {
        id: "00000000-0000-4000-8000-000000000005".into(),
        label: "writable fixture".into(),
        registration: AppRegistration::Microsoft {
            client_id: "00000000-0000-4000-8000-000000000002".into(),
            authority: "common".into(),
        },
        identity: Identity {
            tenant_id: "00000000-0000-4000-8000-000000000003".into(),
            subject: "fixture".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "fixture".into(),
            display_name: "fixture".into(),
        },
        credential_id: "00000000-0000-4000-8000-000000000004".into(),
        access: AccessMode::ReadWrite,
        drive: CollectionInfo {
            id: "drive".into(),
            name: "fixture".into(),
            drive_type: "business".into(),
            web_url: "https://example.invalid".into(),
        },
        root_id: "root".into(),
        mount_path: mount.into(),
        enabled: false,
        poll_seconds: 3600,
        cache_bytes: 64 * 1024 * 1024,
    }
}

async fn ready(engine: &Engine) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if engine.health().await.iter().any(|f| f.state == "ready") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_external_plugin_mount() -> anyhow::Result<()> {
    let state = tempfile::tempdir()?;
    let plugins = tempfile::tempdir_in(std::env::current_dir()?)?;
    let plugin = support::install(plugins.path(), true)?;
    let policy = SandboxPolicy::AutoPreferBubblewrap;
    let report = verify_plugin(
        plugins.path(),
        VerifyOptions {
            policy,
            ..Default::default()
        },
    )
    .await?;
    assert!(report.checks.contains(&"stderr and error canary"));
    // The mount itself is never part of a recursive TempDir cleanup.
    let path = tempfile::tempdir()?.keep();
    let mut config = account(&path);
    config.access = AccessMode::ReadOnly;
    let provider = Arc::new(
        RemotePluginProvider::connect(plugin.clone(), support::account(&config.id, false), policy)
            .await?,
    );
    let engine = Engine::new(config.clone(), provider.clone(), state.path().join("read")).await?;
    engine.start().await?;
    ready(&engine).await?;
    let scope = engine.scope("drive");
    let cancel = &CancellationToken::new();
    let mount = CloudFs::new(engine.clone())?.mount(&path)?;
    let file = provider.node(&scope, "initial", cancel).await?;
    assert_eq!(
        provider.read_range(&scope, &file, 3, 4, cancel).await?,
        b"3456"
    );
    assert!(
        engine
            .pin(scope.clone(), file.id.clone(), false, file.size)
            .await?
            .is_ok()
    );
    assert_eq!(engine.materialise_pin(&scope, &file).await?, 1);
    provider.node(&scope, "offline", cancel).await?;
    assert!(
        provider
            .read_range(&scope, &file, 0, 1, cancel)
            .await
            .is_err()
    );
    let p = path.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        assert!(fs::read_dir(&p)?.any(|v| v.unwrap().file_name() == "file.txt"));
        assert_eq!(fs::read(p.join("file.txt"))?, b"0123456789");
        assert_eq!(
            fs::write(p.join("no.txt"), "denied")
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EROFS)
        );
        Ok(())
    })
    .await??;
    assert!(provider.node(&scope, "crash", cancel).await.is_err());
    let after = provider.node(&scope, "initial", cancel).await?;
    assert_eq!(
        provider.read_range(&scope, &after, 2, 3, cancel).await?,
        b"234"
    );
    assert_eq!(tokio::fs::read(path.join("file.txt")).await?, b"0123456789");
    tokio::task::spawn_blocking(move || mount.umount_and_join()).await??;
    engine.stop().await;
    provider.shutdown().await;

    config.access = AccessMode::ReadWrite;
    let provider = Arc::new(
        RemotePluginProvider::connect(plugin, support::account(&config.id, true), policy).await?,
    );
    let journal = Arc::new(Mutex::new(UploadJournal::open(
        &state.path().join("journal"),
        &config.id,
        1024 * 1024,
    )?));
    let engine = Engine::new(config, provider.clone(), state.path().join("write")).await?;
    let session = WritableSession::mount(
        engine.clone(),
        journal.clone(),
        provider.clone(),
        Arc::new(Vault::default()),
    )
    .await?;
    ready(&engine).await?;
    tokio::fs::write(path.join("new.txt"), b"created").await?;
    wait_for(&session, 1, UploadState::Uploaded).await?;
    tokio::fs::write(path.join("file.txt"), b"edited").await?;
    wait_for(&session, 2, UploadState::Uploaded).await?;
    let updated = provider.node(&scope, "initial", cancel).await?;
    assert_eq!(
        provider.read_range(&scope, &updated, 0, 6, cancel).await?,
        b"edited"
    );
    provider.node(&scope, "compete", cancel).await?;
    tokio::fs::write(path.join("file.txt"), b"local").await?;
    let conflict = wait_for(&session, 1, UploadState::Conflict).await?;
    let export = state.path().join("export-save");
    let source = journal.lock().unwrap().local_export_source(conflict)?;
    source.copy_to(&export, cancel, |_| {})?;
    assert_eq!(fs::read(export)?, b"local");
    cirrove_service::refresh(
        provider.as_ref(),
        &scope,
        &engine.db,
        false,
        &engine.cancel,
        None,
    )
    .await?;
    engine.changed.metadata();
    assert_eq!(
        session
            .keep_both(vec![(conflict, "root".into(), "rescued.txt".into())])
            .await?,
        1
    );
    assert_eq!(tokio::fs::read(path.join("rescued.txt")).await?, b"local");
    assert_eq!(tokio::fs::read(path.join("file.txt")).await?, b"remote");
    session.shutdown().await?;
    provider.shutdown().await;
    fs::remove_dir(path)?;
    Ok(())
}

async fn wait_for(
    session: &WritableSession,
    count: usize,
    state: UploadState,
) -> anyhow::Result<uuid::Uuid> {
    Ok(tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let rows = session.uploads(0, 100).await.unwrap();
            assert!(!rows.iter().any(|r| r.state == UploadState::Failed));
            if let Some(row) = rows.iter().filter(|r| r.state == state).nth(count - 1) {
                return row.id;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?)
}
