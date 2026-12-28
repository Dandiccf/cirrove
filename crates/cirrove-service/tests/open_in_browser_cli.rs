//! The command a person types, against a private socket and a browser that only
//! records what it was started with.
#![allow(clippy::unwrap_used)]
use cirrove_service::manager::AccountStatus;
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

const PAGE: &str = "https://contoso.sharepoint.com/sites/a/Report%201.docx";

struct Desk {
    dir: tempfile::TempDir,
    accounts: Vec<Value>,
    capable: bool,
    reply: Value,
}
struct Outcome {
    output: std::process::Output,
    calls: Vec<(String, Value)>,
    opened: String,
}
impl Outcome {
    fn stdout(&self) -> &str {
        std::str::from_utf8(&self.output.stdout).unwrap()
    }
    fn stderr(&self) -> &str {
        std::str::from_utf8(&self.output.stderr).unwrap()
    }
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().join("drive");
        std::fs::create_dir_all(mount.join("team")).unwrap();
        std::fs::write(mount.join("team/Report 1.docx"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        let mut desk = Self {
            dir,
            accounts: vec![],
            capable: true,
            reply: json!({"url": PAGE}),
        };
        desk.accounts = vec![desk.account("work", "drive")];
        desk.launcher("gio", 0);
        desk
    }
    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(relative)
    }
    fn account(&self, label: &str, mount: &str) -> Value {
        json!(AccountStatus {
            account_id: format!("id-{label}"),
            label: label.into(),
            provider: "onedrive".into(),
            drive_id: "primary".into(),
            root_id: "root".into(),
            mount_path: self.path(mount),
            mounted: true,
            ..Default::default()
        })
    }
    fn launcher(&self, name: &str, exit: u8) {
        let program = self.path("bin").join(name);
        let log = self.path("opened");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' {name} \"$@\" >> '{}'\nexit {exit}\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn request(&self, label: &str, mount: &str, path: &str) -> Value {
        json!({"selection":{"label":label, "account":format!("id-{label}"), "provider":"onedrive",
            "drive":"primary", "root":"root", "mount":self.path(mount)}, "path":path})
    }
    async fn run(&self, cwd: &Path, args: &[&str]) -> Outcome {
        let socket = self.path("control");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .arg("open-in-browser")
            .args(args)
            .arg("--socket")
            .arg(&socket)
            .current_dir(cwd)
            // Only the recording launchers are reachable, never a real browser.
            .env("PATH", self.path("bin"))
            .output();
        tokio::pin!(output);
        let mut calls = Vec::new();
        loop {
            tokio::select! {
                result = &mut output => return Outcome {
                    output: result.unwrap(),
                    calls,
                    opened: std::fs::read_to_string(self.path("opened")).unwrap_or_default(),
                },
                accepted = listener.accept() => {
                    let (mut stream, _) = accepted.unwrap();
                    let mut line = String::new();
                    BufReader::new(&mut stream).read_line(&mut line).await.unwrap();
                    let (verb, body) = line.trim().split_once(' ').unwrap_or((line.trim(), "null"));
                    calls.push((verb.into(), serde_json::from_str(body).unwrap()));
                    let reply = match verb {
                        "status" => json!({"version":"test", "milestone":"", "indexed_feeds":1,
                            "indexed_items":2, "active_mounts":1, "accounts":self.accounts}),
                        "capabilities" if self.capable => json!({"capabilities":{"item-web-url":1}}),
                        "capabilities" => json!({"capabilities":{}}),
                        "item-web-url" => self.reply.clone(),
                        _ => panic!("unexpected verb {verb}"),
                    };
                    stream.write_all(reply.to_string().as_bytes()).await.unwrap();
                }
            }
        }
    }
    fn asked(outcome: &Outcome) -> Vec<&Value> {
        let mut asked = vec![];
        for (verb, body) in &outcome.calls {
            if verb == "item-web-url" {
                asked.push(body);
            }
        }
        asked
    }
}

#[tokio::test]
async fn absolute_relative_linked_and_root_paths_name_the_mounted_item() {
    let desk = Desk::new();
    std::os::unix::fs::symlink(desk.path("drive/team/Report 1.docx"), desk.path("shortcut"))
        .unwrap();
    let absolute = desk.path("drive/team/Report 1.docx");
    for (cwd, path, relative) in [
        ("", absolute.to_str().unwrap(), "team/Report 1.docx"),
        ("drive/team", "Report 1.docx", "team/Report 1.docx"),
        (
            "drive/team",
            "../team/./Report 1.docx",
            "team/Report 1.docx",
        ),
        ("", "shortcut", "team/Report 1.docx"),
        ("drive/team", "..", ""),
        ("drive/team", "not indexed", "team/not indexed"),
    ] {
        for flag in ["--print-only", "--no-open"] {
            let ran = desk.run(&desk.path(cwd), &[path, flag]).await;
            assert!(ran.output.status.success(), "{path}: {}", ran.stderr());
            assert_eq!(ran.stdout(), format!("{PAGE}\n"));
            assert_eq!(
                Desk::asked(&ran),
                [&desk.request("work", "drive", relative)]
            );
            assert_eq!(ran.opened, "", "--print-only must not start a browser");
        }
    }
}

#[tokio::test]
async fn the_verified_address_is_one_argument_to_the_desktop_launcher() {
    let desk = Desk::new();
    let cwd = desk.path("drive");
    let ran = desk.run(&cwd, &["team"]).await;
    assert!(ran.output.status.success(), "{}", ran.stderr());
    assert_eq!(ran.opened, format!("gio\nopen\n{PAGE}\n"));
    assert_eq!(ran.stdout(), "opened in the browser\n");

    let desk = Desk::new();
    desk.launcher("gio", 1);
    desk.launcher("xdg-open", 0);
    let ran = desk.run(&desk.path("drive"), &["team"]).await;
    assert!(ran.output.status.success(), "{}", ran.stderr());
    assert_eq!(ran.opened, format!("gio\nopen\n{PAGE}\nxdg-open\n{PAGE}\n"));

    let desk = Desk::new();
    desk.launcher("gio", 1);
    let ran = desk.run(&desk.path("drive"), &["team"]).await;
    assert!(!ran.output.status.success());
    assert!(ran.stderr().contains("--print-only"), "{}", ran.stderr());
}

#[tokio::test]
async fn an_address_the_client_cannot_verify_is_neither_opened_nor_shown() {
    let mut desk = Desk::new();
    for url in [
        "https://attacker.example.test/secret-page",
        "http://contoso.sharepoint.com/secret-page",
        "https://me:pw@contoso.sharepoint.com/secret-page",
        "--secret-page",
        "file:///secret-page",
    ] {
        desk.reply = json!({"url":url, "server":"https://attacker.example.test/"});
        for args in [&["team"][..], &["team", "--print-only"]] {
            let ran = desk.run(&desk.path("drive"), args).await;
            assert!(!ran.output.status.success(), "accepted {url}");
            assert_eq!((ran.stdout(), ran.opened.as_str()), ("", ""), "{url}");
            assert!(!ran.stderr().contains("secret-page"), "{}", ran.stderr());
        }
    }
}

#[tokio::test]
async fn refusals_old_services_and_foreign_paths_explain_themselves() {
    let mut desk = Desk::new();
    desk.reply = json!({"code":"pending_upload",
        "refusal":"item has not been uploaded to the cloud yet"});
    let ran = desk.run(&desk.path("drive"), &["team"]).await;
    assert!(!ran.output.status.success());
    assert!(
        ran.stderr()
            .contains("has not been uploaded to the cloud yet")
    );

    desk.capable = false;
    let ran = desk.run(&desk.path("drive"), &["team"]).await;
    assert!(ran.stderr().contains("update it first"), "{}", ran.stderr());
    assert!(Desk::asked(&ran).is_empty());

    desk.capable = true;
    let ran = desk.run(&desk.path(""), &["bin"]).await;
    assert!(
        ran.stderr().contains("not inside a mounted"),
        "{}",
        ran.stderr()
    );
    assert!(Desk::asked(&ran).is_empty());

    // A drive mounted inside another owns its paths, even when it cannot help.
    let mut child = desk.account("inner", "drive/team");
    child["recovery_only"] = true.into();
    desk.accounts.push(child);
    let ran = desk.run(&desk.path("drive"), &["team/Report 1.docx"]).await;
    assert!(ran.stderr().contains("recovery only"), "{}", ran.stderr());
    assert!(Desk::asked(&ran).is_empty());
    desk.accounts[1]["recovery_only"] = false.into();
    let ran = desk
        .run(&desk.path("drive"), &["team/Report 1.docx", "--print-only"])
        .await;
    assert_eq!(
        Desk::asked(&ran),
        [&desk.request("inner", "drive/team", "Report 1.docx")]
    );
}
