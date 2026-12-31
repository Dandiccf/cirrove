//! Exercise real CLI processes and the host's sandboxed, synthetic SDK provider.
#[path = "../../cirrove-plugin-host/tests/support/mod.rs"]
mod support;

use anyhow::Result;
use cirrove_service::accounts::Settings;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn cli(state: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cirrove"));
    cmd.env("XDG_STATE_HOME", state)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent/cirrove-test",
        )
        .stdin(Stdio::null());
    cmd
}

fn plugin(state: &Path, action: &str) -> Command {
    let mut cmd = cli(state);
    cmd.args(["plugin", action, "--state-dir"]).arg(state);
    cmd
}

fn fixture(dir: &Path) -> Result<()> {
    support::install(dir, true)?;
    let path = dir.join("manifest.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path)?)?;
    m["auth"]["fields"] = json!([
        {"id":"region","label":"Region","default_value":"eu"},
        {"id":"key","label":"Key","secret":true,"required":true},
        {"id":"leak","label":"Simulate a faulty plugin"}
    ]);
    fs::write(path, serde_json::to_vec(&m)?)?;
    Ok(())
}

fn with_input(cmd: &mut Command) -> Result<Output> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(b"private-sentinel\n")?;
    let result = child.wait_with_output()?;
    for bytes in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("private-sentinel"));
    }
    Ok(result)
}

#[test]
fn cli_enrolment_checks_the_pin_and_remove_does_not_delete_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let state = dir.join("state");
    fixture(dir)?;
    assert!(
        plugin(&state, "install")
            .arg(dir)
            .output()?
            .status
            .success()
    );
    let list = || plugin(&state, "list").arg("--json").output();
    let output = list()?;
    assert!(output.status.success());
    let entries: Vec<Value> = serde_json::from_slice(&output.stdout)?;
    assert!(
        entries
            .iter()
            .any(|entry| entry["provider_id"] == support::ID)
    );
    fs::write(dir.join("run"), "#!/bin/sh\nexit 1\n")?;
    assert!(!list()?.status.success());
    let failed = cli(&state)
        .args([
            "connect-plugin",
            support::ID,
            "--label",
            "test",
            "--mount-path",
        ])
        .arg(dir.join("mount"))
        .arg("--state-dir")
        .arg(&state)
        .args(["--secret-env", "key=FIXTURE_KEY"])
        .env("FIXTURE_KEY", "private-sentinel")
        .output()?;
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("integrity"));
    assert!(!state.join("accounts.json").exists());
    assert!(
        plugin(&state, "remove")
            .arg(support::ID)
            .output()?
            .status
            .success()
    );
    assert!(dir.join("run").is_file());
    assert!(cirrove_plugin_host::registry::load_registry(&state)?.is_empty());
    Ok(())
}

#[test]
fn cli_verify_runs_conformance_and_returns_failure_on_a_fault() -> Result<()> {
    let tmp = tempfile::tempdir_in(std::env::current_dir()?)?;
    fixture(tmp.path())?;
    let verify = || {
        let mut cmd = cli(tmp.path());
        cmd.args(["plugin", "verify"])
            .arg(tmp.path())
            .args(["--secret-stdin", "key", "--json"]);
        cmd
    };
    let output = with_input(&mut verify())?;
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["provider_id"], support::ID);
    assert!(report["checks"].as_array().is_some_and(|c| c.len() >= 20));
    assert!(
        !with_input(verify().args(["--field", "leak=yes"]))?
            .status
            .success()
    );
    Ok(())
}

#[test]
fn settings_v2_preserve_external_identity_and_pin_in_use_plugins() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    cirrove_service::private_dir(&state)?;
    let trusted = support::install(tmp.path(), true)?;
    cirrove_plugin_host::registry::save_registry(&state, std::slice::from_ref(trusted.entry()))?;
    let saved = json!({"version":2,"accounts":[{
        "id":uuid::Uuid::new_v4().to_string(), "credential_id":uuid::Uuid::new_v4().to_string(),
        "label":"test","registration":{"provider":"plugin","provider_id":support::ID,
        "display_name":"Memory","config":{"region":"eu"}},
        "identity":{"tenant_id":"","subject":"fixture","username":"Fixture","graph_user_id":"","display_name":"Fixture"},
        "drive":{"id":"drive","name":"Drive","driveType":"test","webUrl":""},
        "root_id":"root","enabled":false,"mount_path":tmp.path().join("mount"),
        "poll_seconds":60,"cache_bytes":8388608
    }]});
    fs::write(state.join("accounts.json"), serde_json::to_vec(&saved)?)?;
    let settings = Settings::load(&state)?;
    assert_eq!(settings.accounts[0].registration.provider_id(), support::ID);
    let refused = plugin(&state, "remove").arg(support::ID).output()?;
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("in use"));
    assert_eq!(
        cirrove_plugin_host::registry::load_registry(&state)?.len(),
        1
    );
    Ok(())
}

#[derive(Default)]
struct Vault {
    pause_load: std::sync::atomic::AtomicBool,
    read_grant: tokio::sync::Notify,
    resume_load: tokio::sync::Notify,
    entries: std::sync::Mutex<std::collections::BTreeMap<String, secrecy::SecretString>>,
    after_save: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[async_trait::async_trait]
impl cirrove_auth::CredentialVault for Vault {
    async fn save(&self, key: &str, value: secrecy::SecretString) -> Result<()> {
        self.entries
            .lock()
            .expect("vault")
            .insert(key.into(), value);
        if let Some(after_save) = self.after_save.lock().expect("vault").take() {
            after_save();
        }
        Ok(())
    }
    async fn load(&self, key: &str) -> Result<Option<secrecy::SecretString>> {
        let captured = self.entries.lock().expect("vault").get(key).cloned();
        if self
            .pause_load
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            self.read_grant.notify_one();
            self.resume_load.notified().await;
        }
        Ok(captured)
    }
    async fn remove(&self, key: &str) -> Result<()> {
        self.entries.lock().expect("vault").remove(key);
        Ok(())
    }
}

#[tokio::test]
async fn connection_validates_collection_and_keeps_secret_fields_out_of_settings() -> Result<()> {
    use cirrove_auth::AccessMode;
    use cirrove_core::{
        ReadProvider,
        upload::{UploadIntent, UploadProvider, UploadRepresentation, UploadRequest},
    };
    use cirrove_service::accounts::plugin::{self, Connection, Fields};
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    fixture(tmp.path())?;
    plugin::install(&state, tmp.path())?;
    let vault = Vault::default();
    let input = |collection: &str| Connection {
        provider_id: support::ID.into(),
        label: "memory".into(),
        mount_path: tmp.path().join("mount"),
        collection: Some(collection.into()),
        access: AccessMode::ReadWrite,
        fields: Fields {
            secrets: support::account("fixture", true).secrets,
            ..Default::default()
        },
    };
    let mut bad = input("drive");
    bad.fields
        .config
        .insert("key".into(), "private-sentinel".into());
    assert!(plugin::connect(&state, bad, &vault).await.is_err());
    assert!(
        plugin::connect(&state, input("absent"), &vault)
            .await
            .is_err()
    );
    assert!(vault.entries.lock().expect("vault").is_empty());
    assert!(!state.join("accounts.json").exists());
    plugin::connect(&state, input("drive"), &vault).await?;
    let text = fs::read_to_string(state.join("accounts.json"))?;
    for sensitive in [
        "synthetic",
        "private-sentinel",
        "\"key\"",
        "_cirrove_binding",
    ] {
        assert!(!text.contains(sensitive));
    }
    let settings = Settings::load(&state)?;
    assert_eq!(settings.version, 2);
    let account = &settings.accounts[0];
    assert!(
        vault
            .entries
            .lock()
            .expect("vault")
            .contains_key(&account.credential_id)
    );
    assert_eq!(account.access, AccessMode::ReadWrite);
    assert_eq!(account.root_id, "root");
    assert_eq!(account.drive.id, "drive");
    assert_eq!(
        serde_json::to_value(&account.registration)?["config"],
        json!({"region":"eu"})
    );
    let provider = plugin::provider(&state, account, &vault, false).await?;
    let scope = support::account(&account.id, true).scope;
    let root = provider
        .node(&scope, "root", &cirrove_core::CancellationToken::new())
        .await?;
    assert_eq!(root.kind, cirrove_core::NodeKind::Folder);
    let request = UploadRequest {
        scope,
        representation: UploadRepresentation::FileBytes,
        intent: UploadIntent::Create {
            parent: "root".into(),
            name: "preview.txt".into(),
        },
        size: 1,
        sha256: "0".repeat(64),
    };
    let cancel = cirrove_core::CancellationToken::new();
    assert!(provider.begin_upload(&request, &cancel).await.is_ok());
    provider.shutdown().await;
    let recovery = plugin::provider(&state, account, &vault, true).await?;
    assert!(matches!(
        recovery.begin_upload(&request, &cancel).await,
        Err(cirrove_core::upload::UploadError::Provider(
            cirrove_core::ProviderError::Permission
        ))
    ));
    recovery.shutdown().await;
    let mut changed = account.clone();
    changed.drive.id = "different".into();
    assert!(
        plugin::provider(&state, &changed, &vault, false)
            .await
            .is_err()
    );
    Ok(())
}

#[test]
fn connect_cli_rejects_misclassified_inputs_and_unoffered_collections() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    fixture(tmp.path())?;
    assert!(
        plugin(&state, "install")
            .arg(tmp.path())
            .output()?
            .status
            .success()
    );
    for (flag, value, reason) in [
        ("--field", "key=private-sentinel", "secret flag"),
        ("--secret", "key=private-sentinel", "selected collection"),
        ("--secret-env", "key=FIXTURE_KEY", "selected collection"),
        ("--secret-stdin", "key", "selected collection"),
    ] {
        let mut cmd = cli(&state);
        cmd.args(["connect-plugin", support::ID, "--state-dir"])
            .arg(&state)
            .args(["--label", "fixture", "--mount-path"])
            .arg(tmp.path().join("mount"))
            .args(["--write-access", "--collection", "absent", flag, value])
            .env("FIXTURE_KEY", "private-sentinel");
        let output = with_input(&mut cmd)?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
    }
    assert!(!state.join("accounts.json").exists());
    Ok(())
}

#[test]
fn cli_verifies_system_bundle_without_allowing_user_enrolment() -> Result<()> {
    // Simulate package ownership without elevated privileges. /proc/self/status
    // still reports the ordinary effective uid used by the registry.
    if !Path::new("/usr/bin/fakeroot").exists()
        || std::os::unix::fs::MetadataExt::uid(&fs::metadata("/proc/self/status")?) == 0
    {
        return Ok(());
    }
    let tmp = tempfile::tempdir_in(std::env::current_dir()?)?;
    let bundle = tmp.path().join(support::ID);
    fs::create_dir(&bundle)?;
    fixture(&bundle)?;
    let mut cmd = Command::new("/usr/bin/fakeroot");
    cmd.args([
        "-u",
        "--",
        "sh",
        "-ec",
        r#"
        chmod 755 "$1" "$1/run"
        chmod 644 "$1/manifest.json"
        chown 0:0 "$1" "$1/run" "$1/manifest.json"
        test "$(stat -c %u "$1")" = 0
        if "$2" plugin install "$1" --state-dir "$3"; then exit 1; fi
        exec "$2" plugin verify "$1" --secret-stdin key --json
    "#,
        "fixture",
    ])
    .arg(&bundle)
    .arg(env!("CARGO_BIN_EXE_cirrove"))
    .arg(tmp.path().join("state"));
    let out = with_input(&mut cmd)?;
    assert!(out.status.success(), "system verification failed");
    let report: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["provider_id"], support::ID);
    Ok(())
}

mod management {
    use super::*;
    use cirrove_auth::AccessMode::{ReadOnly, ReadWrite};
    use cirrove_core::{CancellationToken, CollectionInfo, Node, NodeKind, ProviderError};
    use cirrove_plugin_protocol::{
        PluginCollectionChoice, RequestEnvelope, ResponseEnvelope, RpcRequest as Q,
        RpcResponse as R, SealedPluginSecrets, VerifiedPluginAccount, read_frame_sync,
        write_frame_sync,
    };
    use cirrove_service::accounts::{
        Account,
        plugin::{self, Connection, Fields},
    };
    use secrecy::ExposeSecret;

    fn bundle(dir: &Path, writable: bool) -> Result<()> {
        support::install(dir, true)?;
        let run = dir.join("run");
        fs::write(
            &run,
            fs::read_to_string(&run)?.replace(
                "support::reference_process --ignored",
                "management::collection_picker",
            ),
        )?;
        let path = dir.join("manifest.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&path)?)?;
        m["auth"]["fields"] = json!([
            {"id":"endpoint","label":"Endpoint","required":true},
            {"id":"key","label":"Key","secret":true,"required":true},
            {"id":"prefix","label":"Prefix","default_value":"photos"},
            {"id":"stall","label":"Stall verification"}
        ]);
        if !writable {
            m["capabilities"] = json!({"feed_mode":"full_snapshot"});
        }
        fs::write(path, serde_json::to_vec(&m)?)?;
        Ok(())
    }

    fn choice(id: &str) -> PluginCollectionChoice {
        PluginCollectionChoice {
            collection: CollectionInfo {
                id: id.into(),
                name: id.into(),
                drive_type: "test".into(),
                web_url: String::new(),
            },
            root_id: format!("{id}-root"),
        }
    }

    // Reuse the sandbox launcher, with a second wire fixture for selection,
    // secret rotation and an observable shutdown during VerifyAccount.
    fn fixture_process() -> Result<()> {
        let mut input = fs::File::open("/proc/self/fd/0")?;
        let mut output = fs::OpenOptions::new().write(true).open("/proc/self/fd/3")?;
        let mut signal = None;
        loop {
            let (RequestEnvelope { id, request }, payload) = read_frame_sync(&mut input)?;
            let mut reply = Vec::new();
            let response = match request {
                Q::Handshake {
                    protocol_version,
                    provider_id,
                    ..
                } => R::HandshakeOk {
                    protocol_version,
                    provider_id,
                    deletion: Default::default(),
                },
                Q::VerifyAccount {
                    config,
                    write_enabled,
                } => {
                    if let Some(port) = config.get("stall") {
                        signal = Some(std::net::TcpStream::connect(("127.0.0.1", port.parse()?))?);
                        continue;
                    }
                    let secrets = SealedPluginSecrets::decode(&payload)?;
                    let key = secrets.0["key"].expose_secret();
                    let mut collections = vec![choice("first"), choice("second")];
                    match key {
                        "invalid-name" => collections[1].collection.name.push('\0'),
                        "single" => collections.truncate(1),
                        "wrong-root" => collections[1].root_id = "other".into(),
                        "wrong-drive" => collections[1].collection.id = "other".into(),
                        "initial" => reply = br#"{"key":"read"}"#.to_vec(),
                        "new" => reply = br#"{"key":"rotated"}"#.to_vec(),
                        "read" if write_enabled => reply = br#"{"key":"write"}"#.to_vec(),
                        _ => (),
                    }
                    R::VerifiedAccount {
                        account: VerifiedPluginAccount {
                            account_subject: if key == "wrong-user" { "other" } else { "user" }
                                .into(),
                            display_account: "Fixture".into(),
                            tenant_id: if key == "wrong-tenant" {
                                "other"
                            } else {
                                "tenant"
                            }
                            .into(),
                            collections,
                        },
                        has_updated_secret_payload: !reply.is_empty(),
                    }
                }
                Q::Node { scope, id } if id == format!("{}-root", scope.collection) => R::NodeOk {
                    node: Node {
                        id,
                        name: "root".into(),
                        parent_id: None,
                        kind: NodeKind::Folder,
                        size: 0,
                        etag: None,
                        content_version: None,
                        modified_unix: 1,
                        target: None,
                        package: false,
                    },
                },
                Q::Shutdown => {
                    if let Some(mut stream) = signal {
                        stream.write_all(b"shutdown")?;
                    }
                    write_frame_sync(
                        &mut output,
                        &ResponseEnvelope {
                            id,
                            response: R::Ack,
                        },
                        &[],
                    )?;
                    return Ok(());
                }
                Q::Cancel { .. } => R::Ack,
                _ => anyhow::bail!("unexpected fixture request"),
            };
            write_frame_sync(&mut output, &ResponseEnvelope { id, response }, &reply)?;
        }
    }

    fn fields(key: &str) -> Fields {
        Fields {
            secrets: SealedPluginSecrets([("key".into(), key.to_owned().into())].into()),
            ..Default::default()
        }
    }

    fn input(dir: &Path) -> Connection {
        let mut fields = fields("initial");
        fields
            .config
            .insert("endpoint".into(), "https://example.invalid".into());
        Connection {
            provider_id: support::ID.into(),
            label: "memory".into(),
            mount_path: dir.join("mount"),
            collection: None,
            access: ReadOnly,
            fields,
        }
    }

    fn setup(dir: &Path, writable: bool) -> Result<std::path::PathBuf> {
        bundle(dir, writable)?;
        let state = dir.join("state");
        plugin::install(&state, dir)?;
        Ok(state)
    }

    fn assert_saved(state: &Path, vault: &Vault, account: &Account, expected: &str) -> Result<()> {
        let saved = Settings::load(state)?;
        assert_eq!(saved.accounts.len(), 1);
        assert_eq!(saved.accounts[0].credential_id, account.credential_id);
        assert_eq!(saved.accounts[0].access, account.access);
        let entries = vault.entries.lock().expect("vault");
        assert_eq!(entries.len(), 1);
        let secrets = SealedPluginSecrets::decode(
            entries[&account.credential_id].expose_secret().as_bytes(),
        )?;
        assert!(secrets.0["key"].expose_secret() == expected);
        Ok(())
    }

    #[tokio::test]
    async fn collection_picker() -> Result<()> {
        // The sandbox launcher re-execs this test under the name "fixture".
        if std::env::current_exe()?.file_name().expect("fixture name") == "fixture" {
            return fixture_process();
        }
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let state = setup(dir, true)?;
        let vault = Vault::default();
        let cancel = CancellationToken::new();
        let begin = || plugin::begin_connect_with_socket(&state, input(dir), None, &cancel);
        let pending = begin().await?;
        assert_eq!(pending.display_account(), "Fixture");
        assert_eq!(pending.collections().len(), 2);
        let error = pending
            .finish(None, &vault, &cancel)
            .await
            .expect_err("ambiguous collection");
        assert!(error.to_string().contains("multiple collections available"));
        assert!(
            begin()
                .await?
                .finish(Some("unknown"), &vault, &cancel)
                .await
                .is_err()
        );
        assert!(vault.entries.lock().expect("vault").is_empty());
        assert!(!state.join("accounts.json").exists());
        let stale = begin().await?;
        let account = begin()
            .await?
            .finish(Some("second"), &vault, &cancel)
            .await?;
        assert_eq!(account.drive.id, "second");
        assert_eq!(account.root_id, "second-root");
        assert!(stale.finish(Some("first"), &vault, &cancel).await.is_err());
        assert_saved(&state, &vault, &account, "read")
    }

    #[tokio::test]
    async fn system_discovery_and_single_collection_use_the_same_pin() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join(support::ID);
        fs::create_dir(&dir)?;
        bundle(&dir, false)?;
        let state = tmp.path().join("state");
        let system = Some(tmp.path());
        let list = plugin::installed_with_system_dir(&state, system)?;
        assert_eq!(list.len(), 1);
        let trusted = plugin::resolve_with_system_dir(&state, support::ID, system)?;
        assert_eq!(list[0].entry().sha256, trusted.entry().sha256);
        assert!(plugin::supports_fields_auth(trusted.manifest()));
        assert!(!plugin::supports_writes(trusted.manifest()));
        let mut request = input(tmp.path());
        request.fields.secrets = fields("single").secrets;
        let cancel = CancellationToken::new();
        let pending =
            plugin::begin_connect_with_system_dir(&state, request, None, &cancel, system).await?;
        let saved = pending.finish(None, &Vault::default(), &cancel).await?;
        assert_eq!(saved.drive.id, "first");
        Ok(())
    }

    #[tokio::test]
    async fn cancellation_before_launch_and_during_verification_leaves_no_account() -> Result<()> {
        use tokio::io::AsyncReadExt;
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let state = setup(dir, true)?;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = plugin::begin_connect_with_socket(&state, input(dir), None, &cancel).await;
        assert!(matches!(
            result
                .err()
                .expect("cancelled")
                .downcast_ref::<ProviderError>(),
            Some(ProviderError::Cancelled)
        ));
        assert!(!dir.join("mount").exists());

        let cancel = CancellationToken::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let mut request = input(dir);
        request
            .fields
            .config
            .insert("stall".into(), listener.local_addr()?.port().to_string());
        let watch = async {
            let (mut stream, _) = listener.accept().await?;
            cancel.cancel();
            let mut marker = Vec::new();
            stream.read_to_end(&mut marker).await?;
            assert_eq!(marker, b"shutdown");
            Ok::<_, anyhow::Error>(())
        };
        let begin = plugin::begin_connect_with_socket(&state, request, None, &cancel);
        let (result, observed) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(begin, watch)
        })
        .await?;
        observed?;
        assert!(matches!(
            result
                .err()
                .expect("cancelled")
                .downcast_ref::<ProviderError>(),
            Some(ProviderError::Cancelled)
        ));
        assert!(!state.join("accounts.json").exists());
        Ok(())
    }

    async fn connected(dir: &Path, state: &Path, vault: &Vault) -> Result<Account> {
        let mut request = input(dir);
        request.collection = Some("second".into());
        plugin::connect(state, request, vault).await
    }

    #[tokio::test]
    async fn reauth_rotates_only_for_the_original_identity_collection_and_endpoint() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let old = connected(tmp.path(), &state, &vault).await?;
        let cancel = CancellationToken::new();
        let reauth = |fields| {
            plugin::reauthenticate_with_socket(&state, &old.id, fields, &vault, None, &cancel)
        };
        for key in ["wrong-user", "wrong-tenant", "wrong-drive", "wrong-root"] {
            assert!(reauth(fields(key)).await.is_err());
            assert_saved(&state, &vault, &old, "read")?;
        }
        let mut changed = fields("new");
        changed
            .config
            .insert("endpoint".into(), "https://other.invalid".into());
        assert!(
            reauth(changed)
                .await
                .expect_err("changed endpoint")
                .to_string()
                .contains("cannot change plugin endpoint")
        );
        assert_saved(&state, &vault, &old, "read")?;
        let updated = reauth(fields("new")).await?;
        assert_eq!(updated.id, old.id);
        assert_eq!(updated.drive.id, old.drive.id);
        assert_eq!(updated.root_id, old.root_id);
        assert_ne!(updated.credential_id, old.credential_id);
        assert_saved(&state, &vault, &updated, "rotated")?;
        plugin::provider(&state, &updated, &vault, false)
            .await?
            .shutdown()
            .await;
        Ok(())
    }

    #[tokio::test]
    async fn access_reseals_each_grant_and_verifies_write_credentials() -> Result<()> {
        for writable in [false, true] {
            let tmp = tempfile::tempdir()?;
            let state = setup(tmp.path(), writable)?;
            let vault = Vault::default();
            let old = connected(tmp.path(), &state, &vault).await?;
            let change = |mode| plugin::set_access_with_socket(&state, &old.id, mode, &vault, None);
            let result = change(ReadWrite).await;
            if !writable {
                assert!(
                    result
                        .expect_err("read-only plugin")
                        .to_string()
                        .contains("no writable operations")
                );
                assert_saved(&state, &vault, &old, "read")?;
                continue;
            }
            let write = result?;
            assert_eq!(write.access, ReadWrite);
            assert_ne!(write.credential_id, old.credential_id);
            assert_saved(&state, &vault, &write, "write")?;
            plugin::provider(&state, &write, &vault, false)
                .await?
                .shutdown()
                .await;
            let read = change(ReadOnly).await?;
            assert_eq!(read.access, ReadOnly);
            assert_ne!(read.credential_id, write.credential_id);
            assert_saved(&state, &vault, &read, "write")?;
            plugin::provider(&state, &read, &vault, false)
                .await?
                .shutdown()
                .await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn staged_grants_do_not_overwrite_concurrent_changes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let old = connected(tmp.path(), &state, &vault).await?;
        let cancel = CancellationToken::new();
        let reauth = || {
            plugin::reauthenticate_with_socket(
                &state,
                &old.id,
                fields("new"),
                &vault,
                None,
                &cancel,
            )
        };

        let cancelled = cancel.clone();
        *vault.after_save.lock().expect("vault") = Some(Box::new(move || cancelled.cancel()));
        assert!(matches!(
            reauth()
                .await
                .expect_err("cancelled")
                .downcast_ref::<ProviderError>(),
            Some(ProviderError::Cancelled)
        ));
        assert_saved(&state, &vault, &old, "read")?;

        // Simulate another rotation between the new vault write and the locked commit.
        let mut winner = old.clone();
        winner.credential_id = uuid::Uuid::new_v4().to_string();
        let mut next = Settings::load(&state)?;
        next.accounts[0] = winner.clone();
        let path = state.join("accounts.json");
        *vault.after_save.lock().expect("vault") = Some(Box::new(move || {
            fs::write(path, serde_json::to_vec(&next).expect("encode")).expect("publish winner");
        }));
        let upgrade = || plugin::set_access_with_socket(&state, &old.id, ReadWrite, &vault, None);
        assert!(
            upgrade()
                .await
                .expect_err("stale credential")
                .to_string()
                .contains("account changed")
        );
        assert_eq!(
            Settings::load(&state)?.accounts[0].credential_id,
            winner.credential_id
        );
        {
            let mut entries = vault.entries.lock().expect("vault");
            assert_eq!(entries.len(), 1);
            let original = entries.remove(&old.credential_id).expect("original key");
            entries.insert(winner.credential_id.clone(), original);
        }

        let manifest = tmp.path().join("manifest.json");
        *vault.after_save.lock().expect("vault") = Some(Box::new(move || {
            let mut changed: Value =
                serde_json::from_slice(&fs::read(&manifest).expect("manifest")).expect("decode");
            changed["plugin_version"] = "2".into();
            fs::write(manifest, serde_json::to_vec(&changed).expect("encode"))
                .expect("update manifest");
        }));
        assert!(
            upgrade()
                .await
                .expect_err("changed manifest")
                .to_string()
                .contains("plugin changed")
        );
        assert_saved(&state, &vault, &winner, "read")
    }

    #[tokio::test]
    async fn failed_settings_save_keeps_the_previous_grant() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let original = connected(tmp.path(), &state, &vault).await?;
        // A compact document at the read limit exceeds the write limit once
        // pretty-printed. Force Settings::save to fail before the rename.
        let mut settings = Settings::load(&state)?;
        let padding = 1024 * 1024 - serde_json::to_vec(&settings)?.len();
        settings.accounts[0].identity.graph_user_id = "x".repeat(padding);
        fs::write(state.join("accounts.json"), serde_json::to_vec(&settings)?)?;
        let error = plugin::set_access_with_socket(&state, &original.id, ReadWrite, &vault, None)
            .await
            .expect_err("settings limit");
        assert!(error.to_string().contains("settings exceed limit"));
        assert_saved(&state, &vault, &original, "read")?;
        plugin::provider(&state, &original, &vault, false)
            .await?
            .shutdown()
            .await;
        Ok(())
    }

    #[tokio::test]
    async fn malformed_collection_never_reaches_the_picker() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let mut request = input(tmp.path());
        request.fields.secrets = fields("invalid-name").secrets;
        let error =
            plugin::begin_connect_with_socket(&state, request, None, &CancellationToken::new())
                .await
                .err()
                .expect("invalid name");
        assert!(matches!(
            error.downcast_ref::<ProviderError>(),
            Some(ProviderError::Protocol("invalid plugin response"))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn recheck_same_inode_connect() -> Result<()> {
        same_inode_restart(Change::Connect).await
    }

    #[tokio::test]
    async fn recheck_same_inode_access() -> Result<()> {
        same_inode_restart(Change::Access).await
    }

    #[tokio::test]
    async fn recheck_same_inode_reauth() -> Result<()> {
        same_inode_restart(Change::Reauth).await
    }

    #[tokio::test]
    async fn online_boundary_offline_guard() -> Result<()> {
        use cirrove_service::accounts::{before_verified_rename_for_test, daemon_lock};

        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let path = state.clone();
        let (send, mut receive) = tokio::sync::oneshot::channel();
        before_verified_rename_for_test(move || {
            assert!(!path.join("accounts.json").exists());
            let error = daemon_lock(&path).expect_err("offline publication must exclude startup");
            assert_eq!(
                error
                    .downcast_ref::<std::io::Error>()
                    .expect("lock error")
                    .kind(),
                std::io::ErrorKind::WouldBlock
            );
            send.send(()).expect("signal guard checked");
        });
        let saved = connected(tmp.path(), &state, &vault).await?;
        receive.try_recv()?;
        daemon_lock(&state)?;
        assert_saved(&state, &vault, &saved, "read")
    }

    #[tokio::test]
    async fn online_boundary_control() -> Result<()> {
        check_publication(Change::Connect, Restart::Never).await
    }

    #[tokio::test]
    async fn online_boundary_connect() -> Result<()> {
        check_publication(Change::Connect, Restart::BeforeRename).await
    }

    #[tokio::test]
    async fn online_boundary_access() -> Result<()> {
        check_publication(Change::Access, Restart::BeforeRename).await
    }

    #[tokio::test]
    async fn online_boundary_reauth() -> Result<()> {
        check_publication(Change::Reauth, Restart::BeforeRename).await
    }

    #[derive(Clone, Copy)]
    enum Restart {
        AfterReply,
        BeforeRename,
        Never,
    }

    async fn same_inode_restart(change: Change) -> Result<()> {
        check_publication(change, Restart::AfterReply).await
    }

    async fn check_publication(change: Change, restart: Restart) -> Result<()> {
        use cirrove_service::accounts::{before_verified_rename_for_test, daemon_lock};
        use std::os::unix::fs::MetadataExt;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let path = state.clone();
        let old = if matches!(change, Change::Connect) {
            None
        } else {
            Some(connected(tmp.path(), &state, &vault).await?)
        };
        if matches!(restart, Restart::Never) {
            // Exercise cleanup of an unused rollback copy on success.
            fs::write(
                state.join("accounts.json"),
                serde_json::to_vec(&Settings::default())?,
            )?;
        }
        let (send, mut receive) = tokio::sync::oneshot::channel();
        *vault.after_save.lock().expect("vault") = Some(Box::new(move || {
            let addr = path.join("control.sock");
            let listener = tokio::net::UnixListener::bind(&addr).expect("initial socket");
            let lock = daemon_lock(&path).expect("initial daemon");
            let inode = lock.metadata().expect("lock metadata").ino();
            tokio::spawn(async move {
                // Existing accounts also probe before suspension.
                let probes = if matches!(change, Change::Connect) {
                    1
                } else {
                    2
                };
                let reply = serde_json::to_vec(&cirrove_service::Capabilities::current())
                    .expect("capability reply");
                for _ in 0..probes {
                    let (mut stream, _) = listener.accept().await.expect("accept probe");
                    let mut buf = [0; 13];
                    stream.read_exact(&mut buf).await.expect("read probe");
                    assert_eq!(&buf, b"capabilities\n");
                    stream.write_all(&reply).await.expect("reply to probe");
                }
                let switch = move || {
                    let settings = path.join("accounts.json");
                    let before = fs::read(&settings).ok();
                    if matches!(restart, Restart::Never) {
                        send.send((Some((listener, lock)), None))
                            .expect("retain verified daemon");
                        return;
                    }
                    drop(listener);
                    fs2::FileExt::unlock(&lock).expect("release initial daemon lock");
                    drop(lock);
                    let new_server = start_replacement_daemon(&path);
                    assert_eq!(
                        inode,
                        fs::metadata(path.join("daemon.lock"))
                            .expect("replacement lock metadata")
                            .ino()
                    );
                    assert!(daemon_lock(&path).is_err());
                    assert_eq!(before, fs::read(settings).ok());
                    send.send((None, Some(new_server)))
                        .expect("return replacement daemon");
                };
                match restart {
                    Restart::AfterReply => switch(),
                    Restart::BeforeRename | Restart::Never => {
                        before_verified_rename_for_test(switch)
                    }
                }
            });
        }));
        let result = publish_change(tmp.path(), &state, &vault, change, old.as_ref()).await;
        let (_held, child) = receive.try_recv()?;
        assert!(!fs::read_dir(&state)?.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".accounts-")
        }));
        let Some(mut new_server) = child else {
            return assert_saved(&state, &vault, &result?, "read");
        };
        let current = cirrove_service::capabilities(&state.join("control.sock")).await?;
        drop(new_server.stdin.take());
        assert!(new_server.wait()?.success());
        assert!(current.capabilities.is_empty());
        assert_rejected(&state, &vault, old, result)
    }

    fn start_replacement_daemon(path: &Path) -> std::process::Child {
        use std::io::Read;
        let mut new_server = Command::new("python3")
            .arg("-c")
            .arg(
                r#"
import fcntl, os, select, socket, sys
with open('daemon.lock', 'r+') as lock:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    os.unlink('control.sock')
    s = socket.socket(socket.AF_UNIX)
    s.bind('control.sock')
    s.listen()
    sys.stdout.write('y')
    sys.stdout.flush()
    while True:
        ready, _, _ = select.select([s, sys.stdin], [], [], 8)
        if s not in ready:
            break
        with s.accept()[0] as c:
            c.recv(64)
            c.sendall(b'{"version":"0.8.0","capabilities":{}}')
"#,
            )
            .current_dir(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start replacement daemon");
        let mut signal = [0];
        new_server
            .stdout
            .take()
            .expect("ready pipe")
            .read_exact(&mut signal)
            .expect("replacement daemon ready");
        assert_eq!(signal, [b'y']);
        new_server
    }

    #[tokio::test]
    async fn recheck_stale_launch() -> Result<()> {
        stale_startup(false).await
    }

    #[tokio::test]
    async fn recheck_stale_rotation() -> Result<()> {
        stale_startup(true).await
    }

    async fn stale_startup(rotate: bool) -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let initial = connected(tmp.path(), &state, &vault).await?;
        let old = if rotate {
            initial
        } else {
            plugin::set_access_with_socket(&state, &initial.id, ReadWrite, &vault, None).await?
        };

        // Hold the old secret in the keyring response while publication completes.
        vault
            .pause_load
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let launch = plugin::provider(&state, &old, &vault, false);
        tokio::pin!(launch);
        tokio::select! {
            _ = &mut launch => panic!("provider should be waiting for grant"),
            _ = vault.read_grant.notified() => {}
        }
        let updated = if rotate {
            plugin::reauthenticate_with_socket(
                &state,
                &old.id,
                fields("new"),
                &vault,
                None,
                &CancellationToken::new(),
            )
            .await?
        } else {
            plugin::set_access_with_socket(&state, &old.id, ReadOnly, &vault, None).await?
        };
        assert_eq!(updated.access, ReadOnly);
        assert_ne!(old.credential_id, updated.credential_id);
        assert_saved(
            &state,
            &vault,
            &updated,
            if rotate { "rotated" } else { "write" },
        )?;
        vault.resume_load.notify_one();
        assert!(launch.await.is_err(), "startup accepted a retired grant");
        Ok(())
    }

    #[tokio::test]
    async fn recheck_startup_owner_blocks_downgrade_until_release() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let old = connected(tmp.path(), &state, &vault).await?;
        let write =
            plugin::set_access_with_socket(&state, &old.id, ReadWrite, &vault, None).await?;
        let (provider, owner) = plugin::provider_with_owner(&state, &write, &vault, false).await?;

        tokio::time::pause();
        let downgrade = plugin::set_access_with_socket(&state, &old.id, ReadOnly, &vault, None);
        tokio::pin!(downgrade);
        tokio::select! {
            _ = &mut downgrade => panic!("downgrade completed before startup released ownership"),
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
        }
        let suspended = &Settings::load(&state)?.accounts[0];
        assert!(!suspended.enabled);
        assert_eq!(suspended.credential_id, write.credential_id);
        tokio::time::resume();
        drop(owner);
        let read = downgrade.await?;
        assert_eq!(read.access, ReadOnly);
        assert!(read.enabled);
        provider.shutdown().await;
        assert_saved(&state, &vault, &read, "write")
    }

    #[tokio::test]
    async fn extra_same_number() -> Result<()> {
        daemon_during_save(Change::Connect, Some(Replacement::SameNumber)).await
    }

    #[tokio::test]
    async fn extra_missing_settings() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let initial = connected(tmp.path(), &state, &vault).await?;
        let old =
            plugin::set_access_with_socket(&state, &initial.id, ReadWrite, &vault, None).await?;
        vault
            .pause_load
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let launch = plugin::provider_with_owner(&state, &old, &vault, false);
        tokio::pin!(launch);
        tokio::select! {
            _ = &mut launch => panic!("expected paused startup"),
            _ = vault.read_grant.notified() => {}
        }
        let _updated =
            plugin::set_access_with_socket(&state, &old.id, ReadOnly, &vault, None).await?;
        fs::rename(state.join("accounts.json"), state.join("settings.saved"))?;
        vault.resume_load.notify_one();
        let (provider, _lease) = match launch.await {
            Err(error) => {
                assert!(
                    error
                        .to_string()
                        .contains("account settings changed during plugin startup")
                );
                return Ok(());
            }
            Ok(started) => started,
        };
        provider.shutdown().await;
        panic!("started retired writable provider with absent settings after downgrade");
    }

    #[tokio::test]
    async fn extra_during_publication() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let path = state.clone();
        let (send, receive) = std::sync::mpsc::channel();
        *vault.after_save.lock().expect("vault") = Some(Box::new(move || {
            // The save is synchronous. Watch from another thread and serve the
            // retry on the test runtime before waiting for connect to return.
            let runtime = tokio::runtime::Handle::current();
            let (started, ready) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _enter = runtime.enter();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                started.send(()).expect("start watcher");
                while std::time::Instant::now() < deadline {
                    if fs::read_dir(&path).expect("state").flatten().any(|entry| {
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".accounts-")
                    }) {
                        incompatible_daemon(&path, None).expect("start daemon while staging");
                        send.send(!path.join("accounts.json").exists())
                            .expect("publication status");
                        return;
                    }
                    std::thread::yield_now();
                }
            });
            ready.recv().expect("watcher ready");
        }));
        let result = connected(tmp.path(), &state, &vault).await;
        assert!(
            receive.recv_timeout(std::time::Duration::from_secs(6))?,
            "missed test window"
        );
        assert!(cirrove_service::accounts::daemon_lock(&state).is_err());
        if let Ok(account) = &result {
            assert_saved(&state, &vault, account, "read")?;
            panic!(
                "published after incompatible daemon acquired lock and bound socket before rename"
            );
        }
        assert!(!fs::read_dir(&state)?.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".accounts-")
        }));
        assert_rejected(&state, &vault, None, result)
    }

    #[tokio::test]
    async fn extra_retired_upload() -> Result<()> {
        use cirrove_core::upload::{
            UploadIntent, UploadProvider, UploadRepresentation, UploadRequest,
        };
        let tmp = tempfile::tempdir()?;
        let state = tmp.path().join("state");
        fixture(tmp.path())?;
        plugin::install(&state, tmp.path())?;
        let vault = Vault::default();
        let initial = plugin::connect(
            &state,
            Connection {
                provider_id: support::ID.into(),
                label: "memory".into(),
                mount_path: tmp.path().join("mount"),
                collection: Some("drive".into()),
                access: ReadWrite,
                fields: Fields {
                    secrets: support::account("fixture", true).secrets,
                    ..Default::default()
                },
            },
            &vault,
        )
        .await?;
        vault
            .pause_load
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let launch = plugin::provider_with_owner(&state, &initial, &vault, false);
        tokio::pin!(launch);
        tokio::select! {
            _ = &mut launch => panic!("expected paused startup"),
            _ = vault.read_grant.notified() => {}
        }
        let updated =
            plugin::set_access_with_socket(&state, &initial.id, ReadOnly, &vault, None).await?;
        assert_eq!(updated.access, ReadOnly);
        assert_ne!(updated.credential_id, initial.credential_id);
        assert!(
            !vault
                .entries
                .lock()
                .expect("vault")
                .contains_key(&initial.credential_id)
        );
        fs::rename(state.join("accounts.json"), state.join("settings.saved"))?;
        vault.resume_load.notify_one();
        let (provider, _lease) = match launch.await {
            Err(error) => {
                assert!(
                    error
                        .to_string()
                        .contains("account settings changed during plugin startup")
                );
                return Ok(());
            }
            Ok(started) => started,
        };
        let request = UploadRequest {
            scope: support::account(&initial.id, true).scope,
            representation: UploadRepresentation::FileBytes,
            intent: UploadIntent::Create {
                parent: "root".into(),
                name: "preview.txt".into(),
            },
            size: 1,
            sha256: "0".repeat(64),
        };
        let allowed = provider
            .begin_upload(&request, &CancellationToken::new())
            .await
            .is_ok();
        provider.shutdown().await;
        panic!(
            "started retired provider after downgrade and settings loss, synthetic upload accepted = {allowed}"
        );
    }

    #[tokio::test]
    async fn extra_same_number_access() -> Result<()> {
        daemon_during_save(Change::Access, Some(Replacement::SameNumberSecond)).await
    }

    #[tokio::test]
    async fn extra_same_number_reauth() -> Result<()> {
        daemon_during_save(Change::Reauth, Some(Replacement::SameNumberSecond)).await
    }

    enum Replacement {
        SameNumberSecond,
        SameNumber,
        LockFile,
        LockDescriptor,
        Socket,
    }

    fn incompatible_daemon(state: &Path, mut switch: Option<Replacement>) -> Result<()> {
        use cirrove_service::accounts::daemon_lock;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let state = state.to_owned();
        let mut listener = tokio::net::UnixListener::bind(state.join("control.sock"))?;
        let mut lock = daemon_lock(&state)?;
        tokio::spawn(async move {
            let mut _unlocked = None;
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 13];
                stream.read_exact(&mut request).await.expect("request");
                assert_eq!(&request, b"capabilities\n");
                let reply = if let Some(replacement) = switch.take() {
                    match replacement {
                        Replacement::SameNumberSecond => {
                            switch = Some(Replacement::SameNumber);
                        }
                        Replacement::SameNumber => {
                            use rustix::io::{DupFlags, dup3};
                            // Reserve the number across close and reopen so parallel
                            // tests cannot take it. The listener is just a placeholder.
                            let mut slot = lock.into();
                            dup3(&listener, &mut slot, DupFlags::CLOEXEC).expect("close old lock");
                            let replacement = daemon_lock(&state).expect("replacement");
                            dup3(&replacement, &mut slot, DupFlags::CLOEXEC)
                                .expect("reuse lock fd");
                            lock = slot.into();
                        }
                        Replacement::LockFile => {
                            fs::rename(state.join("daemon.lock"), state.join("previous.lock"))
                                .expect("replace");
                            lock = daemon_lock(&state).expect("replacement daemon");
                        }
                        Replacement::LockDescriptor => {
                            // Leave the original descriptor open on the same inode.
                            fs2::FileExt::unlock(&lock).expect("release flock");
                            _unlocked = Some(lock);
                            lock = daemon_lock(&state).expect("new owner");
                        }
                        Replacement::Socket => {
                            let socket = state.join("control.sock");
                            fs::remove_file(&socket).expect("unlink listener");
                            listener = tokio::net::UnixListener::bind(socket).expect("rebind");
                        }
                    }
                    serde_json::to_vec(&cirrove_service::Capabilities::current()).expect("reply")
                } else {
                    br#"{"version":"0.8.0","capabilities":{}}"#.to_vec()
                };
                stream.write_all(&reply).await.expect("reply");
            }
            drop(lock);
        });
        Ok(())
    }

    #[tokio::test]
    async fn picker_pause_rechecks_daemon_before_root_launch() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let cancel = CancellationToken::new();
        let pending =
            plugin::begin_connect_with_socket(&state, input(tmp.path()), None, &cancel).await?;
        incompatible_daemon(&state, None)?;
        // A root launch would encounter a changed executable first.
        fs::write(tmp.path().join("run"), "changed")?;
        let vault = Vault::default();
        let error = pending
            .finish(Some("first"), &vault, &cancel)
            .await
            .expect_err("old service");
        assert!(error.to_string().contains("current Cirrove service"));
        assert!(vault.entries.lock().expect("vault").is_empty());
        Ok(())
    }

    #[derive(Clone, Copy)]
    enum Change {
        Connect,
        Reauth,
        Access,
    }

    async fn daemon_during_save(change: Change, switch: Option<Replacement>) -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let original = match change {
            Change::Connect => None,
            _ => Some(connected(tmp.path(), &state, &vault).await?),
        };
        let path = state.clone();
        *vault.after_save.lock().expect("vault") = Some(Box::new(move || {
            let _available =
                cirrove_service::accounts::config_lock(&path).expect("vault outside lock");
            incompatible_daemon(&path, switch).expect("start service");
        }));
        let result = publish_change(tmp.path(), &state, &vault, change, original.as_ref()).await;
        assert_rejected(&state, &vault, original, result)
    }

    async fn publish_change(
        dir: &Path,
        state: &Path,
        vault: &Vault,
        change: Change,
        original: Option<&Account>,
    ) -> Result<Account> {
        let cancel = CancellationToken::new();
        match change {
            Change::Connect => connected(dir, state, vault).await,
            Change::Reauth => {
                plugin::reauthenticate_with_socket(
                    state,
                    &original.expect("account").id,
                    fields("new"),
                    vault,
                    None,
                    &cancel,
                )
                .await
            }
            Change::Access => {
                plugin::set_access_with_socket(
                    state,
                    &original.expect("account").id,
                    ReadWrite,
                    vault,
                    None,
                )
                .await
            }
        }
    }

    fn assert_rejected(
        state: &Path,
        vault: &Vault,
        original: Option<Account>,
        result: Result<Account>,
    ) -> Result<()> {
        if let Ok(saved) = &result {
            assert_eq!(
                Settings::load(state)?.accounts[0].credential_id,
                saved.credential_id
            );
            assert!(
                vault
                    .entries
                    .lock()
                    .expect("vault")
                    .contains_key(&saved.credential_id)
            );
            panic!("published grant despite incompatible daemon replacement before rename");
        }
        assert!(result.is_err_and(|e| e.to_string().contains("current Cirrove service")));
        assert!(vault.after_save.lock().expect("vault").is_none());
        if let Some(old) = original {
            assert_saved(state, vault, &old, "read")?;
            assert!(Settings::load(state)?.accounts[0].enabled);
        } else {
            assert!(!state.join("accounts.json").exists());
            assert!(vault.entries.lock().expect("vault").is_empty());
        }
        Ok(())
    }

    #[tokio::test]
    async fn connect_rechecks_daemon_after_staging() -> Result<()> {
        daemon_during_save(Change::Connect, None).await
    }

    #[tokio::test]
    async fn reauth_rechecks_daemon_after_staging() -> Result<()> {
        daemon_during_save(Change::Reauth, None).await
    }

    #[tokio::test]
    async fn access_rechecks_daemon_after_staging() -> Result<()> {
        daemon_during_save(Change::Access, None).await
    }

    #[tokio::test]
    async fn replacement_daemon_invalidates_in_flight_response() -> Result<()> {
        daemon_during_save(Change::Connect, Some(Replacement::LockFile)).await
    }

    #[tokio::test]
    async fn recheck_same_process_new_flock() -> Result<()> {
        daemon_during_save(Change::Connect, Some(Replacement::LockDescriptor)).await
    }

    #[tokio::test]
    async fn recheck_same_process_rebound_socket() -> Result<()> {
        daemon_during_save(Change::Connect, Some(Replacement::Socket)).await
    }

    #[tokio::test]
    async fn downgrade_waits_for_writable_engine_and_rolls_back_on_timeout() -> Result<()> {
        use std::time::Duration;
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let old = connected(tmp.path(), &state, &vault).await?;
        let change = |mode| plugin::set_access_with_socket(&state, &old.id, mode, &vault, None);
        let write = change(ReadWrite).await?;
        let owner = cirrove_service::accounts::account_lock(&state.join("accounts").join(&old.id))?;
        tokio::time::pause();
        let error = change(ReadOnly)
            .await
            .expect_err("writable engine still held");
        assert!(error.to_string().contains("account did not stop"));
        assert_saved(&state, &vault, &write, "write")?;
        assert!(Settings::load(&state)?.accounts[0].enabled);

        let downgrade = change(ReadOnly);
        tokio::pin!(downgrade);
        tokio::select! {
            _ = &mut downgrade => panic!("released before engine stopped"),
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        let suspended = &Settings::load(&state)?.accounts[0];
        assert!(!suspended.enabled);
        assert_eq!(suspended.credential_id, write.credential_id);
        // A parallel fork can retain this descriptor until exec. Give it
        // real time to close instead of advancing the whole timeout at once.
        tokio::time::resume();
        drop(owner);
        let read = downgrade.await?;
        assert_eq!(read.access, ReadOnly);
        assert!(read.enabled);
        assert_saved(&state, &vault, &read, "write")
    }

    #[tokio::test]
    async fn cancelling_rotation_while_engine_stops_restores_the_original_grant() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let old = connected(tmp.path(), &state, &vault).await?;
        let _owner =
            cirrove_service::accounts::account_lock(&state.join("accounts").join(&old.id))?;
        let cancel = CancellationToken::new();
        let rotate = plugin::reauthenticate_with_socket(
            &state,
            &old.id,
            fields("new"),
            &vault,
            None,
            &cancel,
        );
        let observe = async {
            while Settings::load(&state)?.accounts[0].enabled {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            cancel.cancel();
            Ok::<_, anyhow::Error>(())
        };
        tokio::pin!(rotate);
        tokio::select! {
            _ = &mut rotate => panic!("rotation completed before engine release"),
            result = observe => result?,
        }
        let error = rotate.await.expect_err("cancelled");
        assert!(matches!(
            error.downcast_ref::<ProviderError>(),
            Some(ProviderError::Cancelled)
        ));
        assert!(Settings::load(&state)?.accounts[0].enabled);
        assert_saved(&state, &vault, &old, "read")
    }

    #[tokio::test]
    async fn oauth_manifest_allows_downgrade_but_no_upgrade() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let old = connected(tmp.path(), &state, &vault).await?;
        let change = |mode| plugin::set_access_with_socket(&state, &old.id, mode, &vault, None);
        change(ReadWrite).await?;
        let path = tmp.path().join("manifest.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
        manifest["auth"] = json!({"kind":"oauth2_pkce",
            "authorization_endpoint":"https://example.invalid/auth",
            "token_endpoint":"https://example.invalid/token", "read_scopes":["read"]});
        fs::write(&path, manifest.to_string())?;
        let read = change(ReadOnly).await?;
        assert_eq!(read.access, ReadOnly);
        assert!(change(ReadWrite).await.is_err());
        assert_saved(&state, &vault, &read, "write")
    }

    #[tokio::test]
    async fn rotation_cannot_change_clear_or_add_public_fields() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let state = setup(tmp.path(), true)?;
        let vault = Vault::default();
        let old = connected(tmp.path(), &state, &vault).await?;
        let cancel = CancellationToken::new();
        for (key, value) in [("prefix", "other"), ("prefix", ""), ("stall", "")] {
            let mut supplied = fields("new");
            supplied.config.insert(key.into(), value.into());
            let err = plugin::reauthenticate_with_socket(
                &state, &old.id, supplied, &vault, None, &cancel,
            )
            .await
            .expect_err("immutable configuration");
            assert!(err.to_string().contains("cannot change plugin"));
            assert_saved(&state, &vault, &old, "read")?;
        }
        let updated = plugin::reauthenticate_with_socket(
            &state,
            &old.id,
            fields("new"),
            &vault,
            None,
            &cancel,
        )
        .await?;
        assert_eq!(
            serde_json::to_value(updated.registration)?,
            serde_json::to_value(old.registration)?
        );
        Ok(())
    }
}

#[test]
fn broken_siblings_and_duplicate_claims_only_quarantine_their_own_ids() -> Result<()> {
    use cirrove_plugin_host::registry;
    use cirrove_service::accounts::plugin;
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let system = tmp.path().join("system");
    let healthy = system.join(support::ID);
    fs::create_dir_all(&healthy)?;
    let system_entry = support::install(&healthy, true)?.entry().clone();
    fs::create_dir(system.join("ext.test.broken"))?;
    let user = tmp.path().join("user");
    fs::create_dir(&user)?;
    fixture(&user)?;
    let manifest = user.join("manifest.json");
    let user_id = "ext.test.user";
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)?.replace(support::ID, user_id),
    )?;
    let entry = plugin::install(&state, &user)?;
    let discover = || {
        plugin::discover_healthy_with_system_dir(&state, Some(&system))
            .into_iter()
            .map(|p| p.entry().provider_id.clone())
            .collect::<Vec<_>>()
    };
    let resolve = |id| plugin::resolve_with_system_dir(&state, id, Some(&system));
    assert_eq!(discover(), [support::ID, user_id]);
    assert!(resolve(support::ID).is_ok());
    assert!(resolve(user_id).is_ok());
    registry::save_registry(&state, &[entry.clone(), entry.clone()])?;
    assert!(resolve(user_id).is_err());
    assert!(resolve(support::ID).is_ok());
    assert_eq!(discover(), [support::ID]);
    let mut conflicting = system_entry;
    conflicting.sha256 = "0".repeat(64);
    registry::save_registry(&state, &[entry, conflicting])?;
    assert!(resolve(support::ID).is_err());
    assert!(resolve(user_id).is_ok());
    assert_eq!(discover(), [user_id]);
    Ok(())
}
