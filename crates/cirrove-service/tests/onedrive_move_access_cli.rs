//! The inquiry never dispatches a move, even with two direct write roles.
#![allow(clippy::unwrap_used)]
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

const INSTANCE: &str = "10101010-1010-4010-8010-101010101010";

#[tokio::test]
async fn identical_write_roles_do_not_enable_moves_across_shortcuts_or_read_only_mounts() {
    let first = Some(uuid::Uuid::new_v4());
    let other = Some(uuid::Uuid::new_v4());
    let nil = Some(uuid::Uuid::nil());
    for (same_alias, writable, source_instance, destination_instance) in [
        (true, true, first, other),
        (true, true, nil, nil),
        (true, true, None, first),
        (true, true, first, None),
        (true, true, None, None),
        (false, true, first, first),
        (true, true, first, first),
        (true, false, first, first),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            for path in ["report", "team"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                assert!(line.starts_with("item-access "));
                let alias = if path == "report" || same_alias {
                    "private-first"
                } else {
                    "private-second"
                };
                let scope = json!({"account":"private-user","provider":"onedrive","collection":"private-drive"});
                let mut reply = json!({"writable_mount":writable,"direct_role":"write",
                    "shortcut_path":[["private-root",alias],["private-drive","private-common"]]});
                if !writable {
                    reply["item_rights"] = json!({"add":true,"edit":true,"delete":false});
                }
                let instance = if path == "report" {
                    source_instance
                } else {
                    destination_instance
                };
                if let Some(id) = instance {
                    reply["engine_instance"] = json!(id);
                    reply["permission_pages"] = if path == "report" {
                        json!({"initial":2,"repeat":1,"site_groups":true})
                    } else {
                        json!({"initial":1})
                    };
                }
                if path == "report" {
                    reply["versioned_file"] = json!(true);
                    reply["target"] = json!({"engine_instance":instance.unwrap_or_default(),"path":path,"scope":scope,"item":"private-id","version":"v1"});
                } else {
                    reply["folder_scope"] = scope;
                }
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--path",
                "report",
                "--destination-folder",
                "team",
                "--socket",
            ])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        let error = String::from_utf8_lossy(&result.stderr);
        for id in [first, other].into_iter().flatten() {
            assert!(!output.contains(&id.to_string()) && !error.contains(&id.to_string()));
        }
        if source_instance != destination_instance || source_instance == nil {
            assert!(
                !result.status.success(),
                "combined roles from different service instances"
            );
            assert!(output.is_empty());
            assert!(error.contains("account or mount changed"));
            continue;
        }
        assert!(result.status.success());
        assert_eq!(
            output.contains("Item: SharePoint lists site groups"),
            source_instance.is_some()
        );
        assert!(!output.contains("Destination folder: SharePoint lists site groups"));
        if source_instance.is_some() {
            assert!(
                output
                    .lines()
                    .any(|line| line == "Item permission pages: 2 (recheck: 1)")
            );
            assert!(
                output
                    .lines()
                    .any(|line| line == "Destination folder permission pages: 1")
            );
        } else {
            assert!(!output.contains("permission pages"));
        }
        assert!(output.contains("could not confirm both requested paths"));
        assert!(!output.contains("Proposed move:"));
        assert_eq!(
            output.contains("Connection continuity unknown"),
            source_instance.is_none()
        );
        assert_eq!(
            output.contains("Cirrove cannot move items between different shortcut paths"),
            !same_alias
        );
        assert_eq!(
            output.contains("Cirrove cannot move items on a read-only mount"),
            !writable
        );
        assert_eq!(
            output.contains("Permanent deletion confirmation: Local file checks passed"),
            writable && source_instance.is_some()
        );
        assert_eq!(
            output.contains("Permanent deletion confirmation: Unavailable"),
            !writable || source_instance.is_none()
        );
        assert_eq!(
            output.contains("SharePoint reports for item: Edit yes, Delete no"),
            !writable
        );
        assert_eq!(
            output.contains("SharePoint reports for destination folder: Add yes, Delete no"),
            !writable
        );
        if !writable {
            assert!(output.contains("Replacement: Read-only mount"));
            assert!(output.contains("Create in destination folder: Read-only mount"));
        }
        assert!(!output.contains("different drives"));
        assert!(!output.contains("private-"));
        assert!(result.stderr.is_empty());
    }
}

#[tokio::test]
async fn selected_file_shortcut_reports_target_role_and_refuses_move_or_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        for expected in ["item-access", "item-access", "status", "item-access"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            assert_eq!(line.split_whitespace().next(), Some(expected));
            let reply = if expected == "status" {
                json!({"version":"test","milestone":"","indexed_feeds":1,"indexed_items":1,"active_mounts":1,
                    "accounts":[cirrove_service::manager::AccountStatus{account_id:"a".into(),label:"work".into(),provider:"onedrive".into(),mounted:true,drive_id:"primary".into(),root_id:"root".into(),mount_path:"/mnt/work".into(),..Default::default()}]})
            } else {
                let body: Value =
                    serde_json::from_str(line.strip_prefix("item-access ").unwrap()).unwrap();
                json!({"inquiry":body.get("selection").map(|_| &body),"writable_mount":true,"direct_role":"write","versioned_file":true,
                       "selected_shortcut":true,"shortcut_path":[["private-root","private-link"]]})
            };
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
        }
    });
    for (args, succeeds, expected) in [
        (
            vec!["item-access", "work", "--path", "report"],
            true,
            "role applies to the shortcut target",
        ),
        (
            vec![
                "item-access",
                "work",
                "--path",
                "report",
                "--destination-folder",
                "team",
            ],
            false,
            "cannot move a file shortcut",
        ),
        (
            vec!["delete-permanently", "--yes", "--label", "work", "report"],
            false,
            "cannot permanently delete a file shortcut",
        ),
    ] {
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(&args)
            .arg("--socket")
            .arg(&socket)
            .output()
            .await
            .unwrap();
        assert_eq!(result.status.success(), succeeds);
        let message = if result.status.success() {
            result.stdout
        } else {
            result.stderr
        };
        let text = String::from_utf8_lossy(&message);
        assert!(text.contains(expected), "{text}");
        if succeeds {
            assert!(text.contains("Permanent deletion confirmation: Unavailable"));
        }
        assert!(!text.contains("private-"));
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn move_inquiry_checks_both_ends_and_rejects_reassigned_accounts() {
    let read = Some("Destination folder role: Read");
    let write = Some("Destination folder role: Write");
    let across = Some("different drives");
    for (account, drive, role, folder, destination, trash, expected) in [
        ("a", "primary", "read", true, ".", false, read),
        ("a", "primary", "write", true, "team", false, write),
        ("a", "primary", "write", true, ".Trash", true, write),
        (
            "a",
            "primary",
            "write",
            true,
            ".Trash-1000/files",
            true,
            write,
        ),
        (
            "a",
            "primary",
            "write",
            true,
            "docs/.Trash-1000",
            false,
            write,
        ),
        (
            "a",
            "primary",
            "write",
            true,
            ".Trash-letters",
            false,
            write,
        ),
        ("a", "shared", "owner", true, "team", false, across),
        ("b", "primary", "write", true, "team", false, None),
        ("a", "primary", "write", false, "team", false, None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            for path in ["report", destination] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let (verb, body) = line.trim().split_once(' ').unwrap();
                assert_eq!(verb, "item-access");
                assert_eq!(
                    serde_json::from_str::<Value>(body).unwrap(),
                    json!({"label":"work","path":path})
                );
                let reply = if path == "report" {
                    json!({"writable_mount":true,"direct_role":"write","versioned_file":true,
                        "target":{"scope":{"account":"a","provider":"onedrive","collection":"primary"},
                        "path":path,"item":"id","version":"v1"}})
                } else {
                    json!({"writable_mount":true,"direct_role":role,"inheritance_reported":role=="read","folder_scope":folder.then(||json!({
                        "account":account,"provider":"onedrive","collection":drive}))})
                };
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--path",
                "report",
                "--destination-folder",
                destination,
                "--socket",
            ])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        assert_eq!(
            result.status.success(),
            expected.is_some(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        if let Some(message) = expected {
            assert!(output.contains(message) && output.contains("does not confirm permission"));
            assert_eq!(
                output.contains("Cirrove cannot move items into the mount's trash directory"),
                trash,
                "destination {destination}"
            );
            let creation = if role == "read" {
                "No direct write grant reported"
            } else {
                "Permission unverified"
            };
            assert!(
                output.contains(&format!("Create in destination folder: {creation}")),
                "{output}"
            );
            assert!(output.contains("Destination folder: Add right unknown"));
            assert!(!output.contains("Create files or folders:"));
            assert!(output.contains("Direct OneDrive role: Write (inheritance unknown)"));
            assert!(!output.contains("group role:"));
            assert!(output.contains("Retention policy for deletion: Unknown"));
            assert!(output.contains("Retention policy for metadata updates: Unknown"));
            assert!(output.contains("Retention record lock: Unknown"));
            assert!(output.contains("Publication status: Unknown"));
            assert!(output.contains("Retention policy for content updates: Unknown"));
            assert!(!output.contains("retention policy check failed"));
            assert_eq!(
                output.contains("Graph cannot move items between drives"),
                drive == "shared"
            );
            assert_eq!(
                output.contains("(inherited grant reported)"),
                role == "read"
            );
        } else {
            assert!(output.is_empty());
        }
    }
}

#[tokio::test]
async fn checkout_is_reported_without_inferring_rights_and_blocks_permanent_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        for expected in [
            "item-access",
            "item-access",
            "item-access",
            "item-access",
            "item-access",
            "item-access",
            "item-access",
            "item-access",
            "status",
            "item-access",
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            assert_eq!(line.split_whitespace().next(), Some(expected));
            let reply = if expected == "status" {
                json!({"version":"test","milestone":"","indexed_feeds":1,"indexed_items":3,"active_mounts":1,
                    "accounts":[cirrove_service::manager::AccountStatus{account_id:"a".into(),label:"work".into(),provider:"onedrive".into(),mounted:true,drive_id:"primary".into(),root_id:"root".into(),mount_path:"/mnt/work".into(),..Default::default()}]})
            } else {
                let (_, body) = line.trim().split_once(' ').unwrap();
                let body: Value = serde_json::from_str(body).unwrap();
                let path = body["path"].as_str().unwrap();
                let checked_out = match path {
                    "draft" | "mine" | "held" => Some(true),
                    "published" => Some(false),
                    _ => None,
                };
                let mut reply = json!({"inquiry":body.get("selection").map(|_| &body),"engine_instance":INSTANCE,"writable_mount":true,"direct_role":"owner","versioned_file":true,
                       "checked_out":checked_out,"retention":{"delete_allowed":true},
                       "target":(checked_out != Some(true)).then(||json!({"engine_instance":INSTANCE,"scope":{"account":"a","provider":"onedrive","collection":"drive"},
                       "path":path,"item":"id","version":"v1"}))});
                if path == "restricted" {
                    reply["direct_role"] = json!("read");
                } else if path == "readonly" {
                    reply["writable_mount"] = json!(false);
                }
                if matches!(path, "mine" | "held") {
                    reply["checkout_blocks_replacement"] = json!(path == "held");
                }
                reply
            };
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
        }
    });
    for (path, status) in [
        ("restricted", "Unknown"),
        ("readonly", "Unknown"),
        ("mine", "Checked out"),
        ("held", "Checked out"),
        ("draft", "Checked out"),
        ("published", "Published"),
        ("unknown", "Unknown"),
    ] {
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["item-access", "work", "--path", path, "--socket"])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        assert!(result.status.success());
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(output.contains(&format!("Publication status: {status}")));
        for action in ["Rename or move", "Recycle bin"] {
            assert_eq!(
                output.contains(&format!("{action}: Held by checkout")),
                path == "held"
            );
        }
        assert!(output.contains("Retention record lock: Unknown"));
        let replacement = match path {
            "restricted" => "No direct write grant reported",
            "readonly" => "Read-only mount",
            "held" => "Held by checkout",
            "draft" => "Checkout ownership unknown",
            _ => "Write permission unverified",
        };
        assert!(
            output.contains(&format!("Replacement: {replacement}")),
            "{path}"
        );
        assert_eq!(
            output.contains("Permanent deletion confirmation: Unavailable"),
            status == "Checked out" || matches!(path, "restricted" | "readonly")
        );
        assert_eq!(
            output.contains("Other people may be unable to edit"),
            status == "Checked out"
        );
        assert_eq!(
            output.contains("Cirrove refuses permanent deletion"),
            status == "Checked out"
        );
        match path {
            "mine" => assert!(output.contains("Checkout matches your account")),
            "held" => assert!(output.contains("Cirrove holds replacement uploads")),
            "draft" => assert!(output.contains("Checkout ownership unknown")),
            _ => assert!(!output.contains("Checkout for replacement:")),
        }
        assert!(output.contains("does not confirm permission"));
    }
    let inquiry = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args([
            "item-access",
            "work",
            "--path",
            "draft",
            "--destination-folder",
            "team",
            "--socket",
        ])
        .arg(&socket)
        .output()
        .await
        .unwrap();
    assert!(!inquiry.status.success());
    assert!(
        String::from_utf8_lossy(&inquiry.stderr).contains("The source document is checked out")
    );
    let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["delete-permanently", "--yes", "--label", "work", "--socket"])
        .arg(&socket)
        .arg("draft")
        .output()
        .await
        .unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("Cirrove refuses permanent deletion of checked-out documents")
    );
    tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn retention_separates_deletion_from_updates_and_explains_a_block() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        for expected in ["item-access", "item-access", "status", "item-access"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            let verb = line.split_whitespace().next().unwrap();
            assert_eq!(verb, expected);
            let reply = if verb == "status" {
                json!({"version":"test","milestone":"","indexed_feeds":1,"indexed_items":2,"active_mounts":1,
                "accounts":[cirrove_service::manager::AccountStatus{account_id:"a".into(),label:"work".into(),provider:"onedrive".into(),mounted:true,drive_id:"primary".into(),root_id:"root".into(),mount_path:"/mnt/work".into(),..Default::default()}]})
            } else {
                let (_, body) = line.trim().split_once(' ').unwrap();
                let body: Value = serde_json::from_str(body).unwrap();
                let path = body["path"].as_str().unwrap();
                let blocked = path == "record";
                json!({"inquiry":body.get("selection").map(|_| &body),"engine_instance":INSTANCE,"writable_mount":true,"direct_role":"owner","versioned_file":true,
                       "retention":{"delete_allowed":!blocked,"content_update_allowed":blocked,"metadata_update_allowed":false,"record_locked":blocked},
                       "target":{"engine_instance":INSTANCE,"scope":{"account":"a","provider":"onedrive","collection":"drive"},
                       "path":path,"item":"id","version":"v1"}})
            };
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
        }
    });
    for (path, deletion, update) in [
        ("record", "Blocked", "No restriction reported"),
        ("locked", "No restriction reported", "Blocked"),
    ] {
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["item-access", "work", "--path", path, "--socket"])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        assert!(result.status.success());
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(output.contains(&format!("Retention policy for deletion: {deletion}")));
        assert!(output.contains(&format!("Retention policy for content updates: {update}")));
        let replacement = if path == "record" {
            "Write permission unverified"
        } else {
            "Blocked by retention"
        };
        assert!(
            output.contains(&format!("Replacement: {replacement}")),
            "{path}"
        );
        assert!(output.contains(if path == "record" {
            "Recycle bin: Blocked by retention"
        } else {
            "Recycle bin: Permission unverified"
        }));
        assert!(output.contains("Retention policy for metadata updates: Blocked"));
        assert!(output.contains("Rename or move: Blocked by retention"));
        let lock = if path == "record" {
            "Locked"
        } else {
            "Unlocked"
        };
        assert!(output.contains(&format!("Retention record lock: {lock}")));
        assert_eq!(
            output.contains("Permanent deletion confirmation: Unavailable"),
            path == "record"
        );
        assert!(output.contains("does not confirm permission"));
    }
    let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["delete-permanently", "--yes", "--label", "work", "--socket"])
        .arg(&socket)
        .arg("record")
        .output()
        .await
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("retention policy blocks deletion"));
    tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn group_inquiry_is_opt_in_for_each_endpoint_and_preserves_unknown() {
    for (source, destination, source_text, destination_text, expiry) in [
        (Some("read"), "write", "Read", "Write", None),
        (
            Some("read"),
            "write",
            "Read",
            "Write",
            Some("direct_role_expires_ms"),
        ),
        (
            Some("read"),
            "write",
            "Read",
            "Write",
            Some("group_role_expires_ms"),
        ),
        (Some("write"), "read", "Write", "Read", None),
        (None, "unknown", "Unknown", "Unknown", None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let scope = json!({"account":"private-account","provider":"onedrive","collection":"private-drive"});
            for path in ["report", "team"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let (verb, body) = line.trim().split_once(' ').unwrap();
                assert_eq!(verb, "item-access");
                assert_eq!(
                    serde_json::from_str::<Value>(body).unwrap(),
                    json!({"label":"work","path":path,"groups":true})
                );
                let mut reply = json!({"writable_mount":true,"direct_role":"read"});
                if source != Some("write") || path == "team" {
                    reply["group_inheritance_reported"] = json!(true);
                }
                if path == "report" {
                    if let Some(field) = expiry {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_millis();
                        reply[field] = json!(now + 400);
                    }
                    reply["versioned_file"] = json!(true);
                    reply["retention_check_failed"] = json!(source.is_none());
                    reply["target"] = json!({"path":path,"scope":scope,"item":"private-item","version":"private-tag"});
                    if let Some(role) = source {
                        reply["group_role"] = json!(role);
                    }
                } else {
                    if expiry.is_some() {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                    reply["folder_scope"] = scope.clone();
                    reply["group_role"] = json!(destination);
                }
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--groups",
                "--path",
                "report",
                "--destination-folder",
                "team",
                "--socket",
            ])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        if expiry.is_some() {
            server.await.unwrap();
            assert!(!result.status.success(), "expired {expiry:?} was displayed");
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8_lossy(&result.stderr).contains("expired"));
            continue;
        }
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(output.contains("Direct OneDrive role: Read"));
        assert!(output.contains("Permanent deletion confirmation: Unavailable"));
        assert_eq!(
            output.contains("retention policy check failed"),
            source.is_none()
        );
        assert!(output.contains(if source.is_none() {
            "Rename or move: Retention policy unknown"
        } else {
            "Rename or move: Permission unverified"
        }));
        assert!(output.contains(&format!("OneDrive group role: {source_text}")));
        assert!(output.contains(&format!(
            "Destination folder group role: {destination_text}"
        )));
        assert_eq!(
            output.contains("OneDrive group role: Read (inherited grant reported)"),
            source == Some("read")
        );
        assert_eq!(
            output.contains(&format!(
                "Destination folder group role: {destination_text} (inherited grant reported)"
            )),
            destination != "unknown"
        );
        assert_eq!(
            output.matches("inherited grant reported").count(),
            usize::from(source == Some("read")) + usize::from(destination != "unknown")
        );
        assert!(output.contains("does not confirm permission"));
        assert!(!output.contains("private-"));
        assert!(result.stderr.is_empty());
    }
}

#[tokio::test]
async fn checked_out_source_can_compare_roles_without_a_deletion_target() {
    for (source_path, destination_account, valid, reason) in [
        ("draft", "a", true, "checkout"),
        ("draft", "a", true, "policy"),
        ("draft", "a", true, "failed"),
        ("draft", "a", true, "pending"),
        ("draft", "a", true, "remote"),
        ("draft", "reassigned", false, "checkout"),
        ("stale", "a", false, "checkout"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            for path in ["draft", "team"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let (verb, body) = line.trim().split_once(' ').unwrap();
                assert_eq!(verb, "item-access");
                assert_eq!(
                    serde_json::from_str::<Value>(body).unwrap(),
                    json!({"label":"work","path":path,"groups":true})
                );
                let reply = if path == "draft" {
                    json!({"writable_mount":true,"direct_role":"write","versioned_file":true,
                        "checked_out":reason=="checkout","target":null,"pending_local_changes":reason=="pending",
                        "pending_content_update":reason=="remote",
                        "retention":{"delete_allowed":reason!="policy"},
                        "retention_check_failed":reason=="failed","group_role":"read",
                        "move_source":{"path":source_path,"scope":{"account":"a","provider":"onedrive","collection":"primary"}}})
                } else {
                    json!({"writable_mount":true,"direct_role":"read","group_role":"write",
                        "folder_scope":{"account":destination_account,"provider":"onedrive","collection":"shared"}})
                };
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
                if source_path != "draft" {
                    break;
                }
            }
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--groups",
                "--path",
                "draft",
                "--destination-folder",
                "team",
                "--socket",
            ])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        assert_eq!(
            result.status.success(),
            valid,
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        if valid {
            assert!(output.contains("Permanent deletion confirmation: Unavailable"));
            if reason == "checkout" {
                assert!(output.contains("Cirrove refuses permanent deletion"));
            }
            for message in [
                match reason {
                    "policy" => "Retention policy for deletion: Blocked",
                    "failed" => "retention policy check failed",
                    "pending" => "local changes",
                    "remote" => "pending content update",
                    _ => "Publication status: Checked out",
                },
                "Direct OneDrive role: Write",
                "Destination folder role: Read",
                "Destination folder group role: Write",
                "different drives",
                "does not confirm permission",
            ] {
                assert!(output.contains(message), "{output}");
            }
        } else {
            assert!(output.is_empty());
        }
    }
}

#[tokio::test]
async fn proposed_move_reports_missing_direct_grants_without_treating_roles_as_permission() {
    for (source, destination, policy, expected) in [
        (
            "write",
            "unknown",
            "none",
            "No direct write grant reported for the destination folder",
        ),
        (
            "unknown",
            "write",
            "none",
            "No direct write grant reported for the source file",
        ),
        (
            "read",
            "read",
            "none",
            "No direct write grant reported for either the source file or the destination folder",
        ),
        (
            "write",
            "read",
            "same-root",
            "Already in this folder. No Add right reported here. Cirrove blocks the file rename.",
        ),
        (
            "write",
            "read",
            "same-unknown",
            "Already in this folder. No Add right reported here. Cirrove blocks the file rename.",
        ),
        (
            "write",
            "read",
            "same-nested",
            "Already in this folder. No Add right reported here. Cirrove blocks the file rename.",
        ),
        (
            "write",
            "write",
            "same-no-delete",
            "Already in this folder. SharePoint reports no delete right on the file",
        ),
        (
            "write",
            "write",
            "same-writable",
            "Already in this folder. Rename unverified",
        ),
        (
            "write",
            "write",
            "edit-only",
            "SharePoint reports no delete right on the source",
        ),
        (
            "read",
            "write",
            "delete-only",
            "SharePoint reports no edit right on the source",
        ),
        (
            "unknown",
            "unknown",
            "empty",
            "No direct write grant reported for either the source file or the destination folder",
        ),
        ("owner", "write", "none", "Permission unverified"),
        ("write", "write", "none", "Permission unverified"),
        (
            "unknown",
            "unknown",
            "blocked",
            "Blocked by source retention",
        ),
        (
            "owner",
            "write",
            "failed-source",
            "SharePoint reports no delete right on the source",
        ),
        (
            "owner",
            "write",
            "failed-dest",
            "SharePoint reports no add right on the destination",
        ),
        (
            "owner",
            "write",
            "failed-positive",
            "Source retention policy unknown",
        ),
        ("read", "write", "failed", "Source retention policy unknown"),
        (
            "write",
            "write",
            "deny-source",
            "SharePoint reports no delete right on the source",
        ),
        (
            "write",
            "write",
            "deny-dest",
            "SharePoint reports no add right on the destination",
        ),
        (
            "read",
            "read",
            "indirect",
            "SharePoint reports source edit and delete rights and destination add rights. Move unverified",
        ),
    ] {
        let file_path = if matches!(
            policy,
            "same-unknown" | "same-nested" | "same-writable" | "same-no-delete"
        ) {
            "team/report"
        } else {
            "report"
        };
        let folder_path = if policy == "same-root" { "." } else { "team" };
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            for (path, role) in [(file_path, source), (folder_path, destination)] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let inquiry: Value =
                    serde_json::from_str(line.strip_prefix("item-access ").unwrap()).unwrap();
                assert_eq!(inquiry["path"], path);
                let scope = json!({"provider":"onedrive","account":"private-user","collection":"private-drive"});
                let mut reply = json!({"engine_instance":INSTANCE,"inquiry":inquiry,
                    "writable_mount":true,"direct_role":role,"group_role":"write",
                    "shortcut_path":[["private-root","private-link"]]});
                if policy.starts_with("same-") {
                    reply["folder_identity"] = json!("d".repeat(64));
                }
                if policy == "empty" {
                    reply["permission_pages"] = json!({"initial":1,"empty":true});
                    reply["group_role"] = json!("unknown");
                }
                if matches!(policy, "deny-source" | "deny-dest" | "indirect") {
                    reply["item_rights"] = json!({"add":path=="team"&&policy!="deny-dest","edit":policy!="deny-source","delete":path=="report"&&policy!="deny-source"});
                }
                if policy.starts_with("failed-") {
                    let source = policy != "failed-source";
                    reply["item_rights"] =
                        json!({"add":policy!="failed-dest","edit":source,"delete":source});
                }
                if policy == "same-unknown" && path == folder_path {
                    reply["item_rights"] = json!({"add":false,"edit":true,"delete":true});
                }
                if policy == "same-root" {
                    reply["shortcut_path"] = json!([]);
                }
                if matches!(
                    policy,
                    "edit-only"
                        | "delete-only"
                        | "same-root"
                        | "same-nested"
                        | "same-writable"
                        | "same-no-delete"
                ) {
                    reply["item_rights"] = json!({"add":path==folder_path && !matches!(policy,"same-root"|"same-nested"),"edit":policy!="delete-only","delete":matches!(policy,"delete-only"|"same-writable")});
                }
                if path == file_path {
                    reply["versioned_file"] = json!(true);
                    if policy == "blocked" {
                        reply["retention"] = json!({"metadata_update_allowed":false});
                    } else if policy.starts_with("failed") {
                        reply["retention_check_failed"] = json!(true);
                    }
                    if policy.starts_with("failed-")
                        || matches!(
                            policy,
                            "deny-source"
                                | "edit-only"
                                | "same-root"
                                | "same-nested"
                                | "same-no-delete"
                        )
                    {
                        reply["move_source"] = json!({"path":path,"scope":scope});
                    } else {
                        reply["target"] = json!({"engine_instance":INSTANCE,"path":path,"scope":scope,
                        "item":"private-item","version":"v1"});
                    }
                } else {
                    reply["folder_scope"] = scope;
                }
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--groups",
                "--path",
                file_path,
                "--destination-folder",
                folder_path,
                "--socket",
            ])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        assert!(result.status.success());
        let output = String::from_utf8_lossy(&result.stdout);
        let summaries: Vec<_> = output
            .lines()
            .filter_map(|line| line.strip_prefix("Proposed move: "))
            .collect();
        for label in ["Item", "Destination folder"] {
            assert_eq!(
                output.contains(&format!(
                    "{label}: OneDrive returned no sharing entries. You may still have access."
                )),
                policy == "empty"
            );
        }
        assert_eq!(summaries, [expected]);
        if policy.starts_with("failed-") {
            assert!(output.contains("Permanent deletion confirmation: Unavailable"));
            assert!(output.contains("OneDrive retention policy check failed"));
            if policy == "failed-source" {
                assert!(output.contains("Rename: SharePoint reports no edit right"));
                assert!(output.contains("Recycle bin: SharePoint reports no delete right"));
                assert!(output.contains("Replacement: SharePoint reports no edit right"));
            } else {
                assert!(output.contains("Replacement: Retention policy unknown"));
                assert!(output.contains("Rename or move: Retention policy unknown"));
                assert!(output.contains("Recycle bin: Retention policy unknown"));
            }
        }
        if policy == "deny-source" {
            assert!(output.contains("Replacement: SharePoint reports no edit right"));
            assert!(output.contains("Permanent deletion confirmation: Unavailable"));
        }
        if matches!(policy, "edit-only" | "delete-only") {
            assert!(
                output.contains(if policy == "edit-only" {
                    "Rename: SharePoint reports no delete right on the file"
                } else {
                    "Rename: SharePoint reports no edit right"
                }),
                "{output}"
            );
            assert!(output.contains(if policy == "edit-only" {
                "Move to another folder: SharePoint reports no delete right on the source"
            } else {
                "Move to another folder: SharePoint reports no edit right on the source"
            }));
            assert!(!output.contains("Rename or move:"));
        }
        if policy == "deny-dest" {
            assert!(
                output.contains("Create in destination folder: SharePoint reports no add right")
            );
        }
        if policy == "indirect" {
            assert!(
                output.contains("Replacement: SharePoint reports edit rights. Upload unverified")
            );
        }

        if policy == "empty" {
            assert!(output.contains("OneDrive group role: Unknown"));
            assert!(output.contains("Destination folder group role: Unknown"));
        } else {
            assert!(output.contains("Destination folder group role: Write"));
        }
        assert!(!output.contains("private-"));
    }
}

#[tokio::test]
async fn destination_inquiry_uses_the_source_connection_and_checks_both_paths() {
    for case in [
        "stale_target",
        "mixed_kind",
        "other_folder",
        "missing",
        "groups",
        "other_source",
        "valid",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for path in ["report", "."] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let body: Value =
                    serde_json::from_str(line.strip_prefix("item-access ").unwrap()).unwrap();
                requests.push(body.clone());
                let scope = json!({"provider":"onedrive","account":"private-user","collection":"private-drive"});
                let mut reply = json!({"engine_instance":INSTANCE,"inquiry":body,
                    "writable_mount":true,"direct_role":"read","group_role":"write"});
                if path == "report" {
                    reply["versioned_file"] = json!(true);
                    reply["target"] = json!({"engine_instance":INSTANCE,"path":path,"scope":scope,
                        "item":"private-item","version":"v1"});
                    if case == "other_source" {
                        reply["inquiry"]["path"] = json!("private-other");
                    } else if case == "stale_target" {
                        reply["target"]["engine_instance"] =
                            json!("20202020-2020-4020-8020-202020202020");
                    }
                } else {
                    reply["folder_scope"] = scope;
                    match case {
                        "mixed_kind" => reply["versioned_file"] = json!(true),
                        "other_folder" => reply["inquiry"]["path"] = json!("private-other"),
                        "missing" => reply["inquiry"] = Value::Null,
                        "groups" => reply["inquiry"]["groups"] = json!(false),
                        _ => {}
                    }
                }
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
                if matches!(case, "other_source" | "stale_target") {
                    break;
                }
            }
            requests
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--groups",
                "--path",
                "report",
                "--destination-folder",
                ".",
                "--socket",
            ])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        let requests = tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), case == "valid", "{case}");
        assert_eq!(
            output.contains("Destination folder group role: Write"),
            case == "valid"
        );
        assert!(case == "valid" || output.is_empty());
        if matches!(case, "mixed_kind" | "stale_target") {
            assert!(error.contains("inconsistent OneDrive item"));
        } else if case != "valid" {
            assert!(error.contains("selection could not be verified"));
        } else {
            assert!(!output.contains("could not confirm both requested paths"));
        }
        for text in [output, error] {
            assert!(!text.contains("private-") && !text.contains(INSTANCE));
        }
        assert_eq!(
            requests[0],
            json!({"label":"work","path":"report","groups":true})
        );
        if !matches!(case, "other_source" | "stale_target") {
            assert_eq!(
                requests[1],
                json!({"label":"work","path":".","groups":true,"expected_engine":INSTANCE})
            );
        }
    }
}

#[tokio::test]
async fn folder_creation_is_unverified_even_for_owners_and_group_writers() {
    for (path, role, writable, expected) in [
        (".", "owner", true, "Permission unverified"),
        (".", "unknown", false, "Read-only mount"),
        ("Team", "write", true, "Permission unverified"),
        ("ordinary", "owner", true, "Permission unverified"),
        ("Team", "read", true, "No direct write grant reported"),
        ("Team", "unknown", true, "No direct write grant reported"),
        ("Team", "owner", false, "Read-only mount"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            let (verb, body) = line.trim().split_once(' ').unwrap();
            assert_eq!(verb, "item-access");
            let inquiry: Value = serde_json::from_str(body).unwrap();
            assert_eq!(inquiry, json!({"label":"work","path":path,"groups":true}));
            let reply = json!({"inquiry":inquiry,"engine_instance":INSTANCE,
                "failed_creation_permission":path=="." && writable,
                "root_without_list_item":writable,"selected_shortcut":path=="Team","retention":{"delete_allowed":false},"writable_mount":writable,"direct_role":role,"group_role":"write",
                "folder_scope":{"account":"private-user","provider":"onedrive","collection":"private-drive"}});
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
            listener
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--path",
                path,
                "--groups",
                "--socket",
            ])
            .arg(socket)
            .output()
            .await
            .unwrap();
        assert!(result.status.success());
        let listener = server.await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept())
                .await
                .is_err()
        );
        let output = String::from_utf8_lossy(&result.stdout);
        assert_eq!(
            output.contains("OneDrive can omit your role even when you have access."),
            role == "unknown"
        );
        assert!(
            output.contains(&format!("Create files or folders: {expected}")),
            "{output}"
        );
        assert!(output.contains("Folder: Add right unknown"));
        assert_eq!(
            output.contains("A previous attempt to create a file"),
            path == "." && writable
        );
        assert_eq!(
            output.contains("no list item for this root"),
            path == "." && writable
        );
        assert_eq!(
            output.contains("Recycle bin: Blocked by retention"),
            path == "ordinary"
        );
        assert_eq!(output.contains("Rename or move:"), path == "ordinary");
        if path == "ordinary" {
            assert!(output.contains(
                "Rename or move: Cirrove does not support moving or renaming OneDrive folders"
            ));
        }
        assert!(output.contains("OneDrive group role: Write"));
        assert!(
            !output.contains("Replacement:")
                && !output.contains("Permanent deletion confirmation:")
        );
        assert!(!output.contains("private-"));
    }
}

#[tokio::test]
async fn contradictory_folder_observations_print_no_roles() {
    for (path, invalid) in [
        (".", json!({"selected_shortcut":true})),
        (".", json!({"shortcut_path":[["primary","link"]]})),
        (".", json!({"folder_scope":null})),
        ("team", json!({"versioned_file":true})),
        (
            "team",
            json!({"folder_scope":{"provider":"onedrive","account":"a","collection":""}}),
        ),
        (
            "team",
            json!({"folder_scope":{"provider":"other","account":"a","collection":"shared"}}),
        ),
        (
            "team",
            json!({"move_source":{"path":"team","scope":{"provider":"onedrive","account":"a","collection":"shared"}}}),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            assert!(line.starts_with("item-access "));
            let mut reply = json!({"writable_mount":true,"direct_role":"write",
                "folder_scope":{"account":"a","provider":"onedrive","collection":"shared"}});
            reply
                .as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args(["item-access", "work", "--path", path, "--socket"])
            .arg(socket)
            .output()
            .await
            .unwrap();
        server.await.unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("inconsistent OneDrive item in folder reply")
        );
    }
}

#[test]
fn confirmation_requires_one_unambiguous_file_target() {
    let scope = json!({"provider":"onedrive","account":"a","collection":"shared"});
    let mut reply = json!({"writable_mount":true,"direct_role":"write","versioned_file":true,
        "engine_instance":INSTANCE,"target":{"engine_instance":INSTANCE,"scope":scope,
        "item":"report","path":"report","version":"v1"}});
    let eligible = |body: &Value| {
        serde_json::from_value::<cirrove_service::item_access::ItemAccessReply>(body.clone())
            .unwrap()
            .can_ask_to_destroy()
    };
    assert!(eligible(&reply));
    reply["folder_scope"] = scope.clone();
    assert!(!eligible(&reply));
    reply["folder_scope"] = Value::Null;
    reply["move_source"] = json!({"scope":scope,"path":"report"});
    assert!(!eligible(&reply));
}

#[tokio::test]
async fn source_revision_and_rights_are_rechecked_after_the_folder() {
    for case in [
        "replaced",
        "revoked",
        "rerouted",
        "withheld",
        "other_parent",
        "moved_parent",
        "missing_parent",
        "same",
    ] {
        let folder = if matches!(case, "other_parent" | "missing_parent" | "same") {
            "."
        } else {
            "team"
        };
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            for (step, path) in ["report", folder, "report"].into_iter().enumerate() {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let body: Value =
                    serde_json::from_str(line.strip_prefix("item-access ").unwrap()).unwrap();
                assert_eq!(body["path"], path);
                if step != 0 {
                    assert_eq!(body["expected_engine"], INSTANCE);
                }
                let scope = json!({"provider":"onedrive","account":"private-user","collection":"private-drive"});
                let mut reply = json!({"engine_instance":INSTANCE,"inquiry":body,"writable_mount":true,
                    "direct_role":"write","shortcut_path":[],
                    "item_rights":{"add":true,"edit":step!=2 || case!="revoked","delete":true}});
                if case != "missing_parent" || step != 1 {
                    reply["folder_identity"] = json!(if (step == 1 && case != "same")
                        || (step == 2 && case == "moved_parent")
                    {
                        "c".repeat(64)
                    } else {
                        "d".repeat(64)
                    });
                }
                if step == 1 {
                    reply["folder_scope"] = scope;
                } else {
                    reply["versioned_file"] = json!(true);
                    reply["source_revision"] =
                        json!(if step == 2 && matches!(case, "replaced" | "withheld") {
                            "b".repeat(64)
                        } else {
                            "a".repeat(64)
                        });
                    if case == "withheld" {
                        reply["retention_check_failed"] = json!(true);
                        reply["move_source"] = json!({"path":path,"scope":scope});
                    } else {
                        reply["target"] = json!({"engine_instance":INSTANCE,"path":path,"scope":scope,
                            "item":if step==2 && case=="replaced" {"other"} else {"private-item"},"version":"v1"});
                    }
                    if step == 2 && case == "rerouted" {
                        reply["shortcut_path"] = json!([["private-drive", "private-link"]]);
                    }
                }
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .args([
                "item-access",
                "work",
                "--path",
                "report",
                "--destination-folder",
                folder,
                "--socket",
            ])
            .arg(&socket)
            .output()
            .await
            .unwrap();
        assert_eq!(
            result.status.success(),
            matches!(case, "revoked" | "same"),
            "{case}"
        );
        let output = String::from_utf8_lossy(&result.stdout);
        if case == "same" {
            assert!(output.contains("Already in this folder"));
        } else if case == "revoked" {
            assert!(
                output.contains("Proposed move: SharePoint reports no edit right on the source")
            );
        } else {
            assert!(output.is_empty());
        }
        for text in [output, String::from_utf8_lossy(&result.stderr)] {
            assert!(!text.contains("private-") && !text.contains(&"a".repeat(64)));
        }
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn destination_is_rechecked_after_source_refresh() {
    for case in [
        "revoked", "replaced", "rerouted", "missing", "root", "stable",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let dest = if case == "root" { "." } else { "team" };
        let groups = matches!(case, "stable" | "replaced");
        let server = tokio::spawn(async move {
            for (step, path) in ["sub/report", dest, "sub/report", dest]
                .into_iter()
                .enumerate()
            {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let body: Value =
                    serde_json::from_str(line.strip_prefix("item-access ").unwrap()).unwrap();
                assert_eq!(body["path"], path);
                assert_eq!(body["groups"] == true, groups);
                if step != 0 {
                    assert_eq!(body["expected_engine"], INSTANCE);
                }
                if step == 3 && groups {
                    assert_eq!(body["expected_item"], "b".repeat(64));
                }
                let scope = json!({"provider":"onedrive","account":"private-user","collection":"private-drive"});
                let mut reply = json!({"engine_instance":INSTANCE,"inquiry":body,"writable_mount":true,
                    "direct_role":"write","shortcut_path":[],
                    "item_rights":{"add":true,"edit":true,"delete":true}});
                if path == dest {
                    reply["folder_scope"] = scope;
                    reply["folder_identity"] = json!("c".repeat(64));
                    reply["item_identity"] = json!("b".repeat(64));
                    if step == 3 {
                        match case {
                            "revoked" => {
                                reply["direct_role"] = json!("read");
                                reply["item_rights"]["add"] = json!(false);
                            }
                            "replaced" => reply["item_identity"] = json!("e".repeat(64)),
                            "missing" => reply["item_identity"] = Value::Null,
                            "rerouted" => {
                                reply["shortcut_path"] = json!([["private-drive", "private-link"]])
                            }
                            "root" => {
                                reply["item_rights"] = Value::Null;
                                reply["root_without_list_item"] = json!(true);
                                reply["failed_creation_permission"] = json!(true);
                            }
                            _ => {}
                        }
                    }
                } else {
                    reply["folder_identity"] = json!("d".repeat(64));
                    reply["source_revision"] = json!("a".repeat(64));
                    reply["versioned_file"] = json!(true);
                    reply["target"] = json!({"engine_instance":INSTANCE,"path":path,"scope":scope,
                        "item":"private-item","version":"v1"});
                }
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"));
        if groups {
            command.args(["item-access", "work", "--groups"]);
        } else {
            command.args(["item-access", "work"]);
        }
        let result = command
            .args([
                "--path",
                "sub/report",
                "--destination-folder",
                dest,
                "--socket",
            ])
            .arg(socket)
            .output()
            .await
            .unwrap();
        let out = String::from_utf8_lossy(&result.stdout);
        let valid = matches!(case, "revoked" | "root" | "stable");
        assert_eq!(result.status.success(), valid, "{case}");
        assert_eq!(out.is_empty(), !valid);
        assert_eq!(
            out.contains("destination add rights. Move unverified"),
            case == "stable"
        );
        if case == "revoked" {
            assert!(out.contains("Destination folder role: Read"));
            assert!(out.contains("no add right on the destination"));
        }
        if case == "root" {
            assert!(out.contains("no list item for this root"));
            assert!(out.contains("Destination folder: A previous attempt to create a file"));
            assert!(out.contains("Destination folder: Add right unknown"));
        }
        for text in [out, String::from_utf8_lossy(&result.stderr)] {
            assert!(!text.contains("private-") && !text.contains(&"b".repeat(64)));
        }
        tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
    }
}
