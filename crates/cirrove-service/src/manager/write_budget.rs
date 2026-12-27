//! The manager must honor the account budget named in save-refusal messages.
use super::*;
use crate::journal::JournalError;
use cirrove_core::upload::UploadIntent;
use std::io::Read;

fn account(mount_path: PathBuf, budget: u64) -> Account {
    Account {
        id: uuid::Uuid::new_v4().to_string(),
        label: "write-budget-fixture".into(),
        registration: cirrove_auth::AppRegistration::Microsoft {
            client_id: uuid::Uuid::new_v4().to_string(),
            authority: "common".into(),
        },
        identity: cirrove_auth::Identity {
            tenant_id: String::new(),
            subject: "synthetic".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "fixture".into(),
            display_name: "Fixture".into(),
        },
        credential_id: uuid::Uuid::new_v4().to_string(),
        access: cirrove_auth::AccessMode::ReadWrite,
        drive: cirrove_core::CollectionInfo {
            id: "fixture".into(),
            name: "Fixture".into(),
            drive_type: "business".into(),
            web_url: "https://example.invalid".into(),
        },
        root_id: "root".into(),
        mount_path,
        enabled: false,
        poll_seconds: 3600,
        cache_bytes: budget,
    }
}
async fn open(account: &Account, state: &Path) -> Result<(Arc<Engine>, WriteContext)> {
    // Construction needs no network; loopback prevents reaching a real service.
    let read = Arc::new(cirrove_onedrive::OneDrive::synthetic_loopback(
        account.id.clone(),
        "http://127.0.0.1:9/",
    )?);
    let engine = Engine::new(account.clone(), read, state.to_owned()).await?;
    let context = WriteContext::open(&engine, state).await?;
    Ok((engine, context))
}
#[tokio::test]
async fn account_write_budget_allows_large_reservations_and_preserves_pending_bytes_when_reduced()
-> Result<()> {
    const MIB: u64 = 1024 * 1024;
    let temp = tempfile::tempdir()?;
    let mut account = account(temp.path().join("mount"), 96 * MIB);
    let (engine, context) = open(&account, temp.path()).await?;
    let scope = engine.scope("fixture");
    let pending = {
        let mut journal = context.journal.lock().expect("journal");
        let reservation = journal
            .reserve_working(80 * MIB)
            .expect("account budget exceeds former fixed limit");
        assert!(matches!(
            journal.reserve_working(17 * MIB),
            Err(JournalError::Quota)
        ));
        drop(reservation);
        journal.enqueue(
            scope.clone(),
            UploadIntent::Create {
                parent: "root".into(),
                name: "Retained.bin".into(),
            },
            std::io::repeat(0x35).take(9 * MIB),
        )?
    };
    drop(context);
    drop(engine);
    // Lowering a budget must refuse growth, never evict unsent bytes or prevent recovery.
    account.cache_bytes = 8 * MIB;
    let (engine, context) = open(&account, temp.path()).await?;
    {
        let mut journal = context.journal.lock().expect("journal");
        assert!(matches!(
            journal.reserve_working(1),
            Err(JournalError::Quota)
        ));
        assert_eq!(journal.get(pending.id)?.size, 9 * MIB);
        let mut payload = journal.payload(pending.id)?;
        assert_eq!(payload.metadata()?.len(), 9 * MIB);
        let mut first = [0; 4096];
        payload.read_exact(&mut first)?;
        assert!(first.iter().all(|byte| *byte == 0x35));
    }
    drop(context);
    drop(engine);
    account.cache_bytes = 96 * MIB;
    let (_engine, context) = open(&account, temp.path()).await?;
    let mut journal = context.journal.lock().expect("journal");
    let _reservation = journal.reserve_working(80 * MIB)?;
    assert!(matches!(
        journal.reserve_working(8 * MIB),
        Err(JournalError::Quota)
    ));
    assert_eq!(journal.get(pending.id)?.sha256, pending.sha256);
    Ok(())
}

#[tokio::test]
async fn configured_onedrive_shares_one_adapter_per_engine_across_writer_reopens() -> Result<()> {
    // Construct the normal adapters without starting an engine, opening a
    // mount, consulting the keyring or scheduling any provider request.
    let temp = tempfile::tempdir()?;
    let state = temp.path();
    let configured = ProviderSelection::ConfiguredOwned;
    let writes: WriteFactory = Arc::new(crate::accounts::write_provider_with_context);
    let mut previous = None;
    for label in ["first", "second"] {
        let account = account(state.join(label), 96 << 20);
        let (read, factory) = configured.mount_providers(&account, state, Some(writes.clone()))?;
        if let Some(other) = &previous {
            assert!(!Arc::ptr_eq(&read, other));
        }
        let engine = Engine::new(account, read.clone(), state.to_owned()).await?;
        for _ in 0..2 {
            let (writer, _context) = prepare_write(&engine, state, factory.as_ref())
                .await?
                .expect("writer");
            assert!(
                std::ptr::addr_eq(Arc::as_ptr(&read), Arc::as_ptr(&writer)),
                "writer has a separate account budget and cooldown"
            );
        }
        previous = Some(read);
        engine.stop().await;
    }
    Ok(())
}

#[tokio::test]
async fn onedrive_sharing_does_not_create_writers_for_read_only_or_injected_mounts() -> Result<()> {
    for mode in ["read-only", "no factory", "injected"] {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let mut account = account(state.join("mount"), 96 << 20);
        let mut providers = ProviderSelection::ConfiguredOwned;
        let mut writes: Option<WriteFactory> = Some(Arc::new(|_, _| {
            panic!("must not open a write context for a read-only mount")
        }));
        match mode {
            "read-only" => account.access = cirrove_auth::AccessMode::ReadOnly,
            "no factory" => writes = None,
            _ => {
                providers = ProviderSelection::Injected(Arc::new(|a| {
                    Ok(Arc::new(cirrove_onedrive::OneDrive::synthetic_loopback(
                        a.id.clone(),
                        "http://127.0.0.1:9/",
                    )?))
                }));
                writes = Some(Arc::new(|_, _| anyhow::bail!("injected writer")));
            }
        }
        let (read, factory) = providers.mount_providers(&account, state, writes)?;
        let engine = Engine::new(account, read, state.to_owned()).await?;
        let prepared = prepare_write(&engine, state, factory.as_ref()).await;
        if mode == "injected" {
            assert!(prepared.is_err_and(|e| e.to_string() == "injected writer"));
        } else {
            assert!(prepared?.is_none());
        }
        engine.stop().await;
    }
    Ok(())
}

#[tokio::test]
async fn configured_writers_share_google_dropbox_and_nextcloud_read_adapters() -> Result<()> {
    use cirrove_auth::AppRegistration;
    let temp = tempfile::tempdir()?;
    let state = temp.path();
    let mut separate = Vec::new();
    for provider in ["google", "dropbox", "nextcloud"] {
        let mut a = account(state.join(provider), 96 << 20);
        a.registration = match provider {
            "google" => {
                a.drive.drive_type = "my_drive".into();
                a.drive.id = a.root_id.clone();
                AppRegistration::Google {
                    client_id: "123-fixture.apps.googleusercontent.com".into(),
                }
            }
            "dropbox" => {
                a.identity.tenant_id = "123".into();
                a.identity.subject = "dbid:fixture".into();
                a.identity.graph_user_id = a.identity.subject.clone();
                a.drive.id = "123".into();
                a.drive.drive_type = "dropbox_home".into();
                a.root_id = cirrove_dropbox::ROOT_ID.into();
                AppRegistration::Dropbox {
                    client_id: "public-fixture-key".into(),
                }
            }
            _ => {
                a.drive.drive_type = "nextcloud_home".into();
                a.drive.id = a.identity.subject.clone();
                a.identity.graph_user_id = a.identity.subject.clone();
                a.root_id = cirrove_nextcloud::ROOT_ID.into();
                AppRegistration::Nextcloud {
                    server: cirrove_nextcloud::Instance::parse("https://example.invalid")?
                        .as_str()
                        .into(),
                }
            }
        };
        let (read, factory) = ProviderSelection::ConfiguredOwned.mount_providers(
            &a,
            state,
            Some(Arc::new(crate::accounts::write_provider_with_context)),
        )?;
        let engine = Engine::new(a, read.clone(), state.to_owned()).await?;
        let (writer, _context) = prepare_write(&engine, state, factory.as_ref())
            .await?
            .expect("writer");
        if !std::ptr::addr_eq(Arc::as_ptr(&read), Arc::as_ptr(&writer)) {
            separate.push(provider);
        }
        engine.stop().await;
    }
    assert!(
        separate.is_empty(),
        "separate read/write adapters: {separate:?}"
    );
    Ok(())
}
