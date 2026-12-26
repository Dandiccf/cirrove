//! Recorded pins can outlive a shortcut and share item IDs across drives.
#![allow(clippy::unwrap_used)]
use cirrove_service::manager::AccountStatus;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

fn account(label: &str, id: &str, drives: &[&str]) -> Value {
    let mut account = json!(AccountStatus {
        account_id: id.into(),
        label: label.into(),
        provider: "onedrive".into(),
        drive_id: "primary".into(),
        mounted: true,
        ..Default::default()
    });
    account["pins"] = Value::Array(
        drives
            .iter()
            .map(|drive| {
                let mut pin = json!({"item":"same","path":"report","recursive":false,
            "reserved":3,"resident":3,"blocks":1});
                if !drive.is_empty() {
                    pin["collection"] = json!(drive);
                }
                pin
            })
            .collect(),
    );
    account
}

async fn run(args: &[&str], accounts: Vec<Value>) -> (std::process::Output, Vec<(String, Value)>) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut calls = Vec::new();
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"));
    command.args(args).arg("--socket").arg(&socket);
    let output = command.output();
    tokio::pin!(output);
    loop {
        tokio::select! {
            result = &mut output => return (result.unwrap(), calls),
            accepted = listener.accept() => {
                let (mut stream, _) = accepted.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream).read_line(&mut line).await.unwrap();
                let (verb, payload) = line.trim().split_once(' ').unwrap_or((line.trim(), "null"));
                calls.push((verb.into(), serde_json::from_str(payload).unwrap()));
                let reply = match verb {
                    "status" => json!({"version":"test","milestone":"","indexed_feeds":1,
                        "indexed_items":2,"active_mounts":1,"accounts":accounts}),
                    "unpin-recorded" | "unpin" => json!({"accepted":true,"complete":true,"item":"same"}),
                    _ => panic!("unexpected verb"),
                };
                stream.write_all(reply.to_string().as_bytes()).await.unwrap();
            }
        }
    }
}

#[tokio::test]
async fn listed_pins_disambiguate_drives_and_unpin_binds_the_selected_account() {
    let both = account("work", "a", &["primary", "shared"]);
    let other = account("home", "b", &["shared"]);
    let (result, _) = run(&["pins", "work"], vec![both.clone(), other.clone()]).await;
    assert!(result.status.success());
    let text = String::from_utf8_lossy(&result.stdout);
    for drive in ["primary", "shared"] {
        assert!(text.contains(&format!("--item same --drive-id {drive}")));
    }
    for (selected, explicit) in [(both, true), (account("work", "a", &["shared"]), false)] {
        let mut args = vec!["unpin", "work", "--item", "same"];
        if explicit {
            args.extend(["--drive-id", "shared"]);
        }
        let (result, calls) = run(&args, vec![other.clone(), selected]).await;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            calls,
            vec![
                ("status".into(), Value::Null),
                (
                    "unpin-recorded".into(),
                    json!({"label":"work","account":"a","collection":"shared","item":"same"})
                ),
            ]
        );
    }
}

#[tokio::test]
async fn ambiguous_or_missing_pin_identity_never_falls_back_to_unscoped_unpin() {
    let shared = account("work", "a", &["shared"]);
    for (accounts, explicit) in [
        (vec![account("work", "a", &["primary", "shared"])], false),
        (vec![account("work", "a", &[""])], false),
        (vec![account("work", "", &["shared"])], true),
        (vec![account("work", "a", &["shared", "shared"])], true),
        (
            vec![
                account("home", "b", &["shared"]),
                account("work", "a", &["primary"]),
            ],
            true,
        ),
        (vec![shared, account("work", "b", &["shared"])], true),
    ] {
        let mut args = vec!["unpin", "work", "--item", "same"];
        if explicit {
            args.extend(["--drive-id", "shared"]);
        }
        let (result, calls) = run(&args, accounts).await;
        assert!(!result.status.success());
        assert_eq!(calls, vec![("status".into(), Value::Null)]);
    }
    let (result, calls) = run(&["unpin", "work", "--path", "report"], vec![]).await;
    assert!(result.status.success());
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "unpin");
    assert_eq!(calls[0].1["path"], "report");
}
