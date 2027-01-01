//! Keep subprocess launch separate from immediate lock-release assertions in
//! local_export: fork/exec may briefly retain other threads' lock descriptors.
//! The observed transient Busy has not been conclusively attributed to that race.
#![allow(clippy::unwrap_used)]
use cirrove_core::{CancellationToken, Scope};
use cirrove_service::journal::{UploadIntent, UploadJournal};
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn disabled_account_recovery_cli_preserves_state_and_refuses_active_owners() {
    use cirrove_service::accounts::{OfflineRecovery, Settings, account_lock};
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let mut settings: Settings =
        serde_json::from_str(include_str!("../../cirrove-desktop/fixtures/accounts.json")).unwrap();
    settings.accounts.truncate(1);
    let account = &mut settings.accounts[0];
    account.enabled = false;
    account.mount_path = temp.path().join("mount");
    let id = account.id.clone();
    let directory = state.join("accounts").join(&id);
    let mut journal = UploadJournal::open(&directory.join("journal"), &id, 4096).unwrap();
    let row = journal
        .enqueue(
            Scope {
                account: id.clone(),
                provider: "icloud".into(),
                collection: "drive".into(),
            },
            UploadIntent::Create {
                parent: "root".into(),
                name: "odd ' file\n.txt".into(),
            },
            &b"offline bytes"[..],
        )
        .unwrap();
    drop(journal);
    fs::write(
        state.join("accounts.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    fs::set_permissions(
        state.join("accounts.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let before = fs::read(state.join("accounts.json")).unwrap();
    let held = account_lock(&directory).unwrap();
    assert!(OfflineRecovery::open(&state, "work").is_err());
    drop(held);
    let recovery = OfflineRecovery::open(&state, "work").unwrap();
    assert!(account_lock(&directory).is_err());
    assert!(
        recovery
            .export(
                row.id,
                &state.join("forbidden"),
                &CancellationToken::new(),
                |_| {}
            )
            .is_err()
    );
    assert!(
        recovery
            .export(
                row.id,
                &temp.path().join("mount/forbidden"),
                &CancellationToken::new(),
                |_| {}
            )
            .is_err()
    );
    let rows = recovery.list(0, 200).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].operation, Some(row.id));
    assert_eq!(rows[0].name, "odd ' file\n.txt");
    assert!(recovery.list(rows[0].sequence, 200).unwrap().is_empty());
    drop(recovery);
    let listed = std::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .env_remove("HOME")
        .env_remove("XDG_STATE_HOME")
        .args(["recovery-saves", "--label", "work", "--state"])
        .arg(&state)
        .output()
        .unwrap();
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let listed: Vec<cirrove_service::recent::LocalChange> =
        serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed[0].operation, Some(row.id));
    let destination = temp.path().join("rescued.txt");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .env_remove("HOME")
        .env_remove("XDG_STATE_HOME")
        .args(["export-save", "--offline", "--label", "work", "--state"])
        .arg(&state)
        .arg("--operation")
        .arg(row.id.to_string())
        .arg("--destination")
        .arg(&destination)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read(destination).unwrap(), b"offline bytes");
    assert_eq!(fs::read(state.join("accounts.json")).unwrap(), before);
    settings.accounts[0].enabled = true;
    fs::write(
        state.join("accounts.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    fs::set_permissions(
        state.join("accounts.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(OfflineRecovery::open(&state, "work").is_err());
}

#[tokio::test]
async fn recent_cli_identifies_refused_saves_and_accepts_legacy_rows() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let temp = tempfile::tempdir().unwrap();
    let socket = temp.path().join("control");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let id = uuid::Uuid::new_v4();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut line = String::new();
        BufReader::new(&mut stream)
            .read_line(&mut line)
            .await
            .unwrap();
        assert!(line.starts_with("recent "));
        let reply = serde_json::json!({"local":[
            {"state":"failed","sequence":6,"name":"blocked.txt","creation_failure":"missing_add_right"},
            {"state":"failed","sequence":5,"name":"unsent.txt","creation_failure":"permission_before_dispatch"},
            {"state":"uploaded","sequence":4,"name":"old-copy.txt","creation_failure":"missing_add_right"},
            {"state":"failed","sequence":3,"name":"held.txt","size":8,
             "replacement_failure":{"stage":"begin","reason":"permission","missing_edit_right":true}},
            {"state":"failed","sequence":2,"name":"upload.txt","size":9,
             "replacement_failure":{"stage":"commit","reason":"permission"}},
            {"state":"failed","sequence":1,"name":"old.txt","size":1}
        ],"failed":[
            {"state":"failed","what":"save new file","name":"rescued.txt","operation":id,"size":6,"creation_failure":"permission"},
            {"state":"failed","what":"save","name":"older.txt",
             "replacement_failure":{"stage":"range","reason":"retention_unavailable"}},
            {"state":"conflict","what":"save","name":"legacy.txt"}
        ]});
        stream
            .write_all(reply.to_string().as_bytes())
            .await
            .unwrap();
    });
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["recent", "work", "--socket"])
        .arg(&socket)
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    server.await.unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(&format!("rescued.txt  6 bytes  [save {id}]")));
    assert!(stdout.lines().any(|line| line.ends_with("  legacy.txt")));
    assert_eq!(stdout.matches("OneDrive creation").count(), 3);
    assert!(
        stdout
            .contains("OneDrive creation stopped locally because SharePoint reported no Add right")
    );
    assert!(stdout.contains("OneDrive creation permission check failed before dispatch"));
    assert!(stdout.contains("OneDrive creation failed with a permission error"));
    assert_eq!(stdout.matches("OneDrive replacement").count(), 3);
    assert!(stdout.contains("OneDrive replacement denied during commit"));
    assert!(stdout.contains("OneDrive replacement stopped locally during begin because SharePoint reported no Edit right"));
    assert!(stdout.contains("OneDrive replacement retention check unavailable during range"));
    assert_eq!(stdout.matches("[save ").count(), 1);
}

#[tokio::test]
async fn keep_both_reports_only_confirmed_folder_reasons_for_local_saves() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    for (reply, details) in [
        (
            r#"{"kept":1,"considered":5,"add_denied":2,"add_unknown":1}"#,
            true,
        ),
        (r#"{"kept":1,"considered":5}"#, false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let socket = temp.path().join("control");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            assert!(line.starts_with("keep-both "));
            stream
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["keep-both", "--label", "work", "--socket"])
            .arg(socket)
            .output()
            .await
            .unwrap();
        assert!(result.status.success());
        server.await.unwrap();
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(text.contains("4 could not be queued"));
        assert_eq!(text.contains("Folder disallows new files: 2"), details);
        assert_eq!(text.contains("Permission to add files unknown: 1"), details);
        assert_eq!(text.contains("Export"), details);
    }
}

#[tokio::test]
async fn keep_both_check_never_dispatches_a_recovery_even_with_an_old_daemon() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    for (response, valid) in [
        (
            r#"{"considered":6,"passed":2,"owner_fallback":1,"add_denied":2,"add_unknown":1}"#,
            true,
        ),
        (
            r#"{"considered":7,"passed":2,"owner_fallback":1,"add_denied":2,"add_unknown":1,"location_mismatch":1}"#,
            true,
        ),
        (
            r#"{"considered":1,"passed":1,"owner_fallback":0,"add_denied":0,"add_unknown":0,"location_mismatch":1}"#,
            false,
        ),
        (r#"{"kept":1,"considered":1}"#, false),
        (
            r#"{"considered":1,"passed":2,"owner_fallback":0,"add_denied":0,"add_unknown":0}"#,
            false,
        ),
        (
            r#"{"considered":1,"passed":0,"owner_fallback":1,"add_denied":0,"add_unknown":0}"#,
            false,
        ),
        (r#"{"refusal":"unsupported"}"#, false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let socket = temp.path().join("control");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            assert_eq!(line.trim(), r#"keep-both-check {"label":"work"}"#);
            stream
                .write_all(format!("{response}\n").as_bytes())
                .await
                .unwrap();
            drop(stream);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept())
                    .await
                    .is_err()
            );
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["keep-both", "--check", "--label", "work", "--socket"])
            .arg(socket)
            .output()
            .await
            .unwrap();
        assert_eq!(result.status.success(), valid);
        let text = String::from_utf8(result.stdout).unwrap();
        if valid {
            assert_eq!(
                text.contains("Name or folder differs from the index: 1"),
                response.contains("location_mismatch"),
                "{text}"
            );
            for message in [
                "No copies queued",
                "Passed preliminary checks: 2",
                "Direct owner without reported Add rights: 1",
                "Folder disallows new files: 2",
                "Permission to add files unknown: 1",
                "Other or incomplete checks: 1",
            ] {
                assert!(text.contains(message), "{text}");
            }
        } else {
            let error = String::from_utf8(result.stderr).unwrap();
            if !response.contains("passed") {
                assert!(error.contains("update the service"), "{error}");
                assert!(error.contains("No copies were requested"));
                assert!(!error.contains("missing field"));
            }
            assert!(text.is_empty());
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn icloud_keep_both_cli_advertises_icloud_check_and_runs_against_icloud_label() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let help = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["keep-both", "--help"])
        .output()
        .await
        .unwrap();
    assert!(help.status.success());
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(
        help_text.contains(
            "Check up to 1000 refused OneDrive or iCloud Drive saves without queuing copies"
        ),
        "unexpected keep-both --help: {help_text}"
    );

    let temp = tempfile::tempdir().unwrap();
    let socket = temp.path().join("control");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut line = String::new();
        BufReader::new(&mut stream)
            .read_line(&mut line)
            .await
            .unwrap();
        assert_eq!(line.trim(), r#"keep-both-check {"label":"icloud"}"#);
        stream
            .write_all(
                br#"{"considered":4,"passed":2,"owner_fallback":0,"add_denied":0,"add_unknown":0,"location_mismatch":1}"#,
            )
            .await
            .unwrap();
        drop(stream);

        let (mut stream, _) = listener.accept().await.unwrap();
        let mut line = String::new();
        BufReader::new(&mut stream)
            .read_line(&mut line)
            .await
            .unwrap();
        assert_eq!(line.trim(), r#"keep-both {"label":"icloud"}"#);
        stream
            .write_all(br#"{"kept":2,"considered":4}"#)
            .await
            .unwrap();
    });

    let check = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["keep-both", "--check", "--label", "icloud", "--socket"])
        .arg(&socket)
        .output()
        .await
        .unwrap();
    assert!(check.status.success());
    let check_text = String::from_utf8(check.stdout).unwrap();
    assert!(
        check_text.contains("Refused saves examined: 4"),
        "{check_text}"
    );
    assert!(
        check_text.contains("Passed preliminary checks: 2"),
        "{check_text}"
    );
    assert!(
        check_text.contains("Name or folder differs from the index: 1"),
        "{check_text}"
    );

    let queue = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["keep-both", "--label", "icloud", "--socket"])
        .arg(&socket)
        .output()
        .await
        .unwrap();
    assert!(queue.status.success());
    let queue_text = String::from_utf8(queue.stdout).unwrap();
    assert!(
        queue_text.contains(
            "2 refused save(s) now have a copy queued beside the cloud's version; 2 could not be queued"
        ),
        "{queue_text}"
    );

    tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
}
