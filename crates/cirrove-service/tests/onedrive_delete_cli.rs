//! Exercise the real CLI against a private socket without touching a provider.
#![allow(clippy::unwrap_used)]
use cirrove_service::manager::AccountStatus;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

const INSTANCE: &str = "10101010-1010-4010-8010-101010101010";

#[tokio::test]
async fn checked_files_are_sent_in_order_and_only_confirmed_removals_count() {
    for removed in [false, true] {
        check_selection(removed, false).await;
    }
}

#[tokio::test]
async fn expiry_between_files_stops_the_remaining_selection_even_with_yes() {
    check_selection(true, true).await;
}

fn inquiry(path: &str) -> Value {
    json!({"label":"work","path":path,"selection":{
        "account":"a","drive":"original","root":"root","mount":"/mnt/work"
    }})
}

async fn check_selection(removed: bool, expire_second: bool) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let mut sent = vec![];
        let mut first_removed = false;
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            let (verb, body) = line.trim().split_once(' ').unwrap_or((line.trim(), "null"));
            let body: Value = serde_json::from_str(body).unwrap();
            let target = |path: &str| {
                let mut file = json!({"engine_instance":INSTANCE,"scope":{"account":"a","provider":"onedrive","collection":"drive"},
                    "item":format!("id-{path}"),"version":"v1","path":path});
                if path == "first" {
                    file["require_delete_right"] = json!(true);
                }
                file
            };
            let reply = match verb {
                "status" => {
                    if expire_second && first_removed {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                    mount_status(mounted_account())
                }
                "item-access" => {
                    let path = body["path"].as_str().unwrap();
                    assert_eq!(body, inquiry(path));
                    sent.push(format!("check {path}"));
                    let mut reply = json!({"inquiry":inquiry(path),"engine_instance":INSTANCE,"writable_mount":true,"direct_role":"write","versioned_file":true,"target":target(path)});
                    if path == "first" {
                        reply["item_rights"] = json!({"add":false,"edit":false,"delete":true});
                    }
                    if expire_second && path == "second" {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap();
                        reply["direct_role_expires_ms"] = json!(now.as_millis() + 400);
                    }
                    reply
                }
                "delete-checked" => {
                    let path = body["target"]["path"].as_str().unwrap();
                    assert_eq!(
                        body,
                        json!({"label":"work","confirmed":true,"target":target(path)})
                    );
                    first_removed = true;
                    sent.push(format!("delete {path}"));
                    json!({"deletions":[{"path":path,"removed":removed}]})
                }
                _ => panic!("unexpected command"),
            };
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
            if expire_second && first_removed && verb == "status" {
                break;
            }
            if verb == "delete-checked" && (!removed || sent.len() == 4) {
                break;
            }
        }
        (sent, listener)
    });
    let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["delete-permanently", "--yes", "--label", "work", "--socket"])
        .arg(&socket)
        .args(if removed {
            vec!["first", "second"]
        } else {
            vec!["first"]
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut expected = vec!["check first", "delete first"];
    if removed {
        expected.insert(1, "check second");
        if !expire_second {
            expected.push("delete second");
        }
    }
    let (sent, listener) = tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent, expected);
    let result = tokio::select! {
        result = child.wait_with_output() => result.unwrap(),
        _ = listener.accept() => panic!("unexpected dispatch after selection stopped"),
    };
    assert_eq!(result.status.success(), removed && !expire_second);
    if expire_second {
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            error.contains("expired") && error.contains("after 1 file"),
            "{error}"
        );
        assert!(!error.contains("Nothing was deleted"));
    }
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).contains("removed permanently"),
        removed
    );
    if !removed {
        assert!(String::from_utf8_lossy(&result.stderr).contains("unconfirmed"));
    }
}

#[tokio::test]
async fn incomplete_or_ambiguous_file_identity_never_reaches_the_question() {
    let valid = json!({"engine_instance":INSTANCE,"scope":{"account":"a","provider":"onedrive","collection":"library"},
        "item":"private-id","version":"\"revision,1\"","path":"team/report"});
    for (field, value, allowed) in [
        ("/item", "private-id", true),
        ("/item", "pending", false),
        ("/item", "remote", false),
        ("/item", "no-delete", false),
        ("/item", "unbound-delete", false),
        ("/item", "missing-mask", false),
        ("/item", "", false),
        ("/inquiry", "absent", false),
        ("/inquiry/selection/drive", "other", false),
        ("/inquiry/path", "other", false),
        (
            "/engine_instance",
            "00000000-0000-0000-0000-000000000000",
            false,
        ),
        (
            "/engine_instance",
            "20202020-2020-4020-8020-202020202020",
            false,
        ),
        ("/engine_instance", "missing", false),
        ("/engine_instance", "legacy", false),
        ("/engine_instance", "refused", false),
        ("/scope/provider", "other", false),
        ("/scope/collection", "", false),
        ("/version", "*", false),
        ("/version", "\"one\",\"two\"", false),
        ("/version", "", false),
    ] {
        let mut target = valid.clone();
        if matches!(value, "missing" | "legacy" | "refused") {
            target.as_object_mut().unwrap().remove("engine_instance");
        } else if !field.starts_with("/inquiry") {
            *target.pointer_mut(field).unwrap() = json!(value);
        }
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let mut access = json!({"inquiry":inquiry("team/report"),"engine_instance":INSTANCE,"writable_mount":true,
                "direct_role":"owner","versioned_file":true,"target":target});
            if value == "pending" {
                access["pending_local_changes"] = json!(true);
            } else if value == "remote" {
                access["pending_content_update"] = json!(true);
            } else if value == "unbound-delete" {
                access["item_rights"] = json!({"add":true,"edit":true,"delete":true});
            } else if value == "missing-mask" {
                access["target"]["require_delete_right"] = json!(true);
            } else if value == "no-delete" {
                access["target"] = Value::Null;
                access["item_rights"] = json!({"add":true,"edit":true,"delete":false});
            } else if value == "absent" {
                access.as_object_mut().unwrap().remove("inquiry");
            } else if field.starts_with("/inquiry/") {
                *access.pointer_mut(field).unwrap() = json!(value);
            } else if value == "legacy" {
                access.as_object_mut().unwrap().remove("engine_instance");
            } else if value == "refused" {
                access = json!({"refusal":"Could not verify the direct OneDrive role."});
            }
            let mut replies = vec![
                ("status", mount_status(mounted_account())),
                ("item-access", access),
            ];
            if allowed {
                replies.push(("status", mount_status(mounted_account())));
            }
            for (verb, reply) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                assert_eq!(line.split_whitespace().next(), Some(verb));
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["delete-permanently", "--label", "work", "--socket"])
            .arg(&socket)
            .arg("team/report")
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        if field.starts_with("/inquiry") {
            assert!(
                String::from_utf8_lossy(&result.stderr).contains("selection could not be verified"),
                "{field}"
            );
        }
        if value == "remote" {
            assert!(String::from_utf8_lossy(&result.stderr).contains("pending content update"));
        }
        if value == "no-delete" {
            assert!(String::from_utf8_lossy(&result.stderr).contains("no delete right"));
        }
        if value == "pending" {
            assert!(String::from_utf8_lossy(&result.stderr).contains("local changes"));
        }
        assert_eq!(output.contains("Type yes"), allowed, "{field}");
        assert_eq!(result.status.success(), allowed);
        assert_eq!(
            String::from_utf8_lossy(&result.stderr).contains("Update the service"),
            value == "legacy"
        );
        assert!(!output.contains("private-id"));
    }
}

#[tokio::test]
async fn aliases_of_one_file_stop_the_whole_selection_before_confirmation() {
    for (second_drive, second_version, yes, restarted) in [
        ("other", "v1", false, false),
        ("other", "v1", false, true),
        ("other", "v1", true, true),
        ("shared", "v1", false, false),
        ("shared", "v2", true, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let mut paths = vec!["", "unique", "First/report", "Second/report"];
            if second_drive != "shared" && !restarted {
                paths.push("");
            }
            for path in paths {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let reply = if path.is_empty() {
                    assert_eq!(line.trim(), "status");
                    mount_status(mounted_account())
                } else {
                    let body: Value =
                        serde_json::from_str(line.strip_prefix("item-access ").unwrap()).unwrap();
                    assert_eq!(body["path"], path);
                    let (drive, item, version) = match path {
                        "unique" => ("shared", "private-unique", "v1"),
                        "First/report" => ("shared", "private-report", "v1"),
                        _ => (second_drive, "private-report", second_version),
                    };
                    let instance = if restarted && path == "Second/report" {
                        "20202020-2020-4020-8020-202020202020"
                    } else {
                        INSTANCE
                    };
                    json!({"inquiry":inquiry(path),"engine_instance":instance,"writable_mount":true,"direct_role":"write","versioned_file":true,
                        "target":{"engine_instance":instance,"scope":{"account":"a","provider":"onedrive","collection":drive},"item":item,"version":version,"path":path}})
                };
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
            listener
        });
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"));
        command
            .args(["delete-permanently", "--label", "work", "--socket"])
            .arg(&socket);
        if yes {
            command.arg("--yes");
        }
        let result = command
            .args(["unique", "First/report", "Second/report"])
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .unwrap();
        let listener = tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let duplicate = second_drive == "shared";
        let stdout = String::from_utf8_lossy(&result.stdout);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(stdout.contains("Type yes"), !duplicate && !restarted);
        assert_eq!(stderr.contains("same OneDrive file"), duplicate);
        assert_eq!(stderr.contains("connection restarted"), restarted);
        assert_eq!(result.status.success(), !duplicate && !restarted);
        assert!(!stdout.contains("private-") && !stderr.contains("private-"));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn read_only_mount_stops_before_item_access_even_with_yes() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["delete-permanently", "--yes", "--label", "work", "--socket"])
        .arg(&socket)
        .arg("report")
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (mut stream, _) = listener.accept().await.unwrap();
    drop(listener);
    let mut line = String::new();
    BufReader::new(&mut stream)
        .read_line(&mut line)
        .await
        .unwrap();
    assert_eq!(line.trim(), "status");
    let mut reply = mount_status(mounted_account());
    reply["accounts"][0]["writable_mount"] = json!(false);
    stream
        .write_all(reply.to_string().as_bytes())
        .await
        .unwrap();
    drop(stream);
    let output = child.wait_with_output().await.unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires a writable OneDrive mount"));
}

fn mounted_account() -> AccountStatus {
    AccountStatus {
        account_id: "a".into(),
        account: "user@example.test".into(),
        tenant: "original-tenant".into(),
        label: "work".into(),
        provider: "onedrive".into(),
        mounted: true,
        drive_id: "original".into(),
        root_id: "root".into(),
        mount_path: "/mnt/work".into(),
        ..Default::default()
    }
}

fn mount_status(account: AccountStatus) -> Value {
    json!({"version":"test","milestone":"","indexed_feeds":1,"indexed_items":1,"active_mounts":1,
        "accounts":[account]})
}

#[tokio::test]
async fn changed_user_stops_a_linked_file_before_confirmation_or_dispatch() {
    check_reassigned_mount(&[("account", false, false), ("account", false, true)]).await;
}

#[tokio::test]
async fn changed_tenant_stops_a_linked_file_before_confirmation_or_dispatch() {
    check_reassigned_mount(&[("tenant", true, false), ("tenant", false, true)]).await;
}

#[tokio::test]
async fn reassigned_mount_stops_a_linked_file_before_confirmation_or_dispatch() {
    check_reassigned_mount(&[
        ("drive_id", false, false),
        ("root_id", true, false),
        ("mount_path", false, false),
        ("account_id", true, false),
        ("mounted", false, false),
        ("writable_mount", true, false),
        ("writable_mount", false, true),
        ("recovery_only", true, false),
        ("drive_id", false, true),
    ])
    .await;
}

async fn check_reassigned_mount(cases: &[(&str, bool, bool)]) {
    for &(field, yes, during_prompt) in cases {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"));
        command
            .args(["delete-permanently", "--label", "work", "--socket"])
            .arg(&socket)
            .arg("link/report")
            .stdin(std::process::Stdio::null());
        if yes {
            command.arg("--yes");
        }
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"yes\n")
            .await
            .unwrap();
        let result = child.wait_with_output();
        tokio::pin!(result);
        let mut verbs = Vec::new();
        let output = loop {
            let (mut stream, _) = tokio::select! {
                result = &mut result => break result.unwrap(),
                connection = listener.accept() => connection.unwrap(),
            };
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            let verb = line.split_whitespace().next().unwrap();
            let mut reply = match verb {
                "status" => mount_status(mounted_account()),
                "item-access" => {
                    json!({"inquiry":inquiry("link/report"),"engine_instance":INSTANCE,"writable_mount":true,"direct_role":"write","versioned_file":true,
                    "target":{"engine_instance":INSTANCE,"scope":{"account":"a","provider":"onedrive","collection":"shared"},"item":"id","version":"v1","path":"link/report"}})
                }
                _ => panic!("unexpected {verb} after change to {field}"),
            };
            if verbs.len() == 2 + usize::from(during_prompt) {
                reply["accounts"][0][field] = match field {
                    "mounted" | "writable_mount" => json!(false),
                    "recovery_only" => json!(true),
                    _ => json!("changed"),
                };
            }
            verbs.push(verb.to_owned());
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
        };
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).contains("Type yes"),
            during_prompt,
            "{field}"
        );
        assert!(!output.status.success());
        let mut expected = vec!["status", "item-access", "status"];
        if during_prompt {
            expected.push("status");
        }
        assert_eq!(verbs, expected);
    }
}

#[tokio::test]
async fn role_expiring_during_final_mount_check_cannot_reach_the_question() {
    expiry_during_mount_check(false).await;
}

#[tokio::test]
async fn role_expiring_after_confirmation_stops_dispatch() {
    expiry_during_mount_check(true).await;
}

async fn expiry_during_mount_check(confirm: bool) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let last = if confirm { 3 } else { 2 };
        for step in 0..=last {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            let reply = if step == 1 {
                assert!(line.starts_with("item-access "));
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis();
                json!({"inquiry":inquiry("report"),"engine_instance":INSTANCE,"writable_mount":true,"direct_role":"write",
                    "direct_role_expires_ms":now + 400,"versioned_file":true,
                    "target":{"engine_instance":INSTANCE,"path":"report","item":"file","version":"v1",
                    "scope":{"account":"a","provider":"onedrive","collection":"drive"}}})
            } else {
                assert_eq!(line.trim(), "status");
                if step == last {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                mount_status(mounted_account())
            };
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
        }
        listener
    });
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["delete-permanently", "--label", "work", "--socket"])
        .arg(&socket)
        .arg("report")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    if confirm {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"yes\n")
            .await
            .unwrap();
    }
    let listener = tokio::time::timeout(std::time::Duration::from_secs(4), server)
        .await
        .unwrap()
        .unwrap();
    let result = tokio::select! {
        result = child.wait_with_output() => result.unwrap(),
        _ = listener.accept() => panic!("expired confirmation dispatched"),
    };
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).contains("Type yes"),
        confirm
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("expired"));
}
