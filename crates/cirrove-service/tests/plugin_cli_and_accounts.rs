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
struct Vault(std::sync::Mutex<std::collections::BTreeMap<String, secrecy::SecretString>>);

#[async_trait::async_trait]
impl cirrove_auth::CredentialVault for Vault {
    async fn save(&self, key: &str, value: secrecy::SecretString) -> Result<()> {
        self.0.lock().expect("vault").insert(key.into(), value);
        Ok(())
    }
    async fn load(&self, key: &str) -> Result<Option<secrecy::SecretString>> {
        Ok(self.0.lock().expect("vault").get(key).cloned())
    }
    async fn remove(&self, key: &str) -> Result<()> {
        self.0.lock().expect("vault").remove(key);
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
    assert!(vault.0.lock().expect("vault").is_empty());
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
            .0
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
