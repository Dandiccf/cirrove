//! `cirrove share` CLI integration tests against a private socket and recording
//! browser / desktop launchers.
#![allow(clippy::unwrap_used)]
use cirrove_service::{manager::AccountStatus, sharing::utc_date_after_days};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

const PAGE: &str = "https://contoso.sharepoint.com/sites/a/Report%201.docx";
const CREATED_LINK: &str = "https://1drv.ms/w/s!CreatedLink123";

struct ShareDesk {
    dir: tempfile::TempDir,
    accounts: Vec<Value>,
    capable: bool,
    sharing_reply: Value,
    create_reply: Value,
}

struct Outcome {
    output: std::process::Output,
    calls: Vec<(String, Value)>,
    launched: String,
}

impl Outcome {
    fn stdout(&self) -> &str {
        std::str::from_utf8(&self.output.stdout).unwrap()
    }
    fn stderr(&self) -> &str {
        std::str::from_utf8(&self.output.stderr).unwrap()
    }
}

impl ShareDesk {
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
            sharing_reply: json!({
                "item_name": "Report 1.docx",
                "url": PAGE,
                "native": {
                    "confirmation": {
                        "collection": "primary",
                        "item_id": "item-1",
                        "revision": "\"etag-1\"",
                        "kind": "file"
                    },
                    "audiences": ["organization", "anyone"],
                    "access_levels": ["view", "edit"],
                    "supports_expiration": true,
                    "expiration_required": false
                }
            }),
            create_reply: json!({"url": CREATED_LINK}),
        };
        desk.accounts = vec![desk.account("work", "drive")];
        desk.launcher("gio", 0);
        desk.launcher("cirrove-desktop", 0);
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
        let log = self.path("launched");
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

    async fn run(&self, cwd: &Path, args: &[&str]) -> Outcome {
        let _ = std::fs::remove_file(self.path("launched"));
        let socket = self.path("control");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .arg("share")
            .args(args)
            .arg("--socket")
            .arg(&socket)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .env("PATH", self.path("bin"))
            .output();
        tokio::pin!(output);
        let mut calls = Vec::new();
        loop {
            tokio::select! {
                result = &mut output => return Outcome {
                    output: result.unwrap(),
                    calls,
                    launched: std::fs::read_to_string(self.path("launched")).unwrap_or_default(),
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
                        "capabilities" if self.capable => json!({"capabilities":{
                            "item-sharing": 1,
                            "create-share-link": 1
                        }}),
                        "capabilities" => json!({"capabilities":{}}),
                        "item-sharing" => self.sharing_reply.clone(),
                        "create-share-link" => {
                            if self.create_reply.get("__drop_without_reply") == Some(&json!(true)) {
                                continue;
                            }
                            self.create_reply.clone()
                        }
                        _ => panic!("unexpected verb {verb}"),
                    };
                    stream.write_all(reply.to_string().as_bytes()).await.unwrap();
                }
            }
        }
    }

    async fn run_on_pty(&self, cwd: &Path, args: &[&str], input: &str) -> Outcome {
        let _ = std::fs::remove_file(self.path("launched"));
        let socket = self.path("control");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let py = r#"
import os, pty, select, subprocess, sys
answer = sys.argv[1].encode()
cmd = sys.argv[2:]
master, slave = pty.openpty()
proc = subprocess.Popen(cmd, stdin=slave, stdout=subprocess.PIPE, stderr=slave, close_fds=True)
os.close(slave)
err_chunks = []
sent = False
while True:
    r, _, _ = select.select([master], [], [], 0.05)
    if r:
        try:
            data = os.read(master, 4096)
        except OSError:
            data = b""
        if not data:
            break
        err_chunks.append(data)
        if not sent and b"[y/N]" in b"".join(err_chunks):
            os.write(master, answer)
            sent = True
    elif proc.poll() is not None:
        break
out = proc.stdout.read()
proc.wait()
os.close(master)
sys.stdout.buffer.write(out)
sys.stderr.buffer.write(b"".join(err_chunks))
sys.exit(proc.returncode)
"#;
        let mut command = tokio::process::Command::new("/usr/bin/python3");
        command
            .arg("-c")
            .arg(py)
            .arg(input)
            .arg(env!("CARGO_BIN_EXE_cirrove"))
            .arg("share")
            .args(args)
            .arg("--socket")
            .arg(&socket)
            .current_dir(cwd)
            .env("PATH", self.path("bin"));
        let output = command.output();
        tokio::pin!(output);
        let mut calls = Vec::new();
        loop {
            tokio::select! {
                result = &mut output => return Outcome {
                    output: result.unwrap(),
                    calls,
                    launched: std::fs::read_to_string(self.path("launched")).unwrap_or_default(),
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
                        "capabilities" => json!({"capabilities":{
                            "item-sharing": 1,
                            "create-share-link": 1
                        }}),
                        "item-sharing" => self.sharing_reply.clone(),
                        "create-share-link" => {
                            if self.create_reply.get("__drop_without_reply") == Some(&json!(true)) {
                                continue;
                            }
                            self.create_reply.clone()
                        }
                        _ => panic!("unexpected verb {verb}"),
                    };
                    stream.write_all(reply.to_string().as_bytes()).await.unwrap();
                }
            }
        }
    }
}

#[tokio::test]
async fn share_opens_browser_prints_status_and_launches_dialog() {
    let desk = ShareDesk::new();
    std::os::unix::fs::symlink(
        desk.path("drive/team/Report 1.docx"),
        desk.path("link.docx"),
    )
    .unwrap();

    // Default opens verified sharing page in browser.
    let opened = desk.run(&desk.path(""), &["link.docx"]).await;
    assert!(opened.output.status.success(), "{}", opened.stderr());
    assert_eq!(opened.launched, format!("gio\nopen\n{PAGE}\n"));

    // --print-only prints the verified page without starting a browser.
    let printed = desk
        .run(&desk.path("drive"), &["team/Report 1.docx", "--print-only"])
        .await;
    assert!(printed.output.status.success(), "{}", printed.stderr());
    assert_eq!(printed.stdout(), format!("{PAGE}\n"));
    assert_eq!(printed.launched, "");

    // --status and --status --json inspect capabilities without mutating grants.
    let status_out = desk
        .run(&desk.path("drive"), &["team/Report 1.docx", "--status"])
        .await;
    assert!(
        status_out.output.status.success(),
        "{}",
        status_out.stderr()
    );
    assert!(status_out.stdout().contains("Report 1.docx"));
    assert!(status_out.stdout().contains("organization"));
    assert!(status_out.stdout().contains("anyone"));
    assert_eq!(status_out.launched, "");

    let json_out = desk
        .run(
            &desk.path("drive"),
            &["team/Report 1.docx", "--status", "--json"],
        )
        .await;
    assert!(json_out.output.status.success(), "{}", json_out.stderr());
    let parsed: Value = serde_json::from_str(json_out.stdout()).unwrap();
    assert_eq!(parsed["item_name"], "Report 1.docx");
    assert_eq!(parsed["url"], PAGE);

    // --dialog spawns cirrove-desktop --socket <SOCKET> --share <PATH>.
    let dlg = desk.run(&desk.path(""), &["link.docx", "--dialog"]).await;
    assert!(dlg.output.status.success(), "{}", dlg.stderr());
    assert_eq!(
        dlg.launched,
        format!(
            "cirrove-desktop\n--socket\n{}\n--share\n{}\n",
            desk.path("control").display(),
            desk.path("drive/team/Report 1.docx").display()
        )
    );
}

#[tokio::test]
async fn create_link_requires_tty_confirmation_or_yes_and_revalidates_url() {
    let mut desk = ShareDesk::new();
    let expires = utc_date_after_days(SystemTime::now(), 14).unwrap();

    // Non-TTY stdin without --yes refuses before calling create-share-link.
    let non_tty = desk
        .run(
            &desk.path("drive"),
            &["team/Report 1.docx", "--create-link"],
        )
        .await;
    assert!(!non_tty.output.status.success());
    assert!(non_tty.stderr().contains("--yes"), "{}", non_tty.stderr());
    assert!(
        !non_tty
            .calls
            .iter()
            .any(|(verb, _)| verb == "create-share-link")
    );

    // Interactive TTY prompt declined ("n\n") aborts without calling create-share-link.
    let declined = desk
        .run_on_pty(
            &desk.path("drive"),
            &[
                "team/Report 1.docx",
                "--create-link",
                "--audience",
                "anyone",
            ],
            "n\n",
        )
        .await;
    assert!(!declined.output.status.success());
    assert!(
        !declined
            .calls
            .iter()
            .any(|(verb, _)| verb == "create-share-link")
    );

    // Interactive TTY prompt accepted ("y\n") dispatches create-share-link and prints URL.
    let accepted = desk
        .run_on_pty(
            &desk.path("drive"),
            &[
                "team/Report 1.docx",
                "--create-link",
                "--audience",
                "anyone",
                "--access",
                "edit",
                "--expires",
                &expires,
            ],
            "y\n",
        )
        .await;
    assert!(accepted.output.status.success(), "{}", accepted.stderr());
    assert_eq!(accepted.stdout(), format!("{CREATED_LINK}\n"));
    let (_, create_body) = accepted
        .calls
        .iter()
        .find(|(verb, _)| verb == "create-share-link")
        .unwrap();
    assert_eq!(create_body["audience"], "anyone");
    assert_eq!(create_body["access"], "edit");
    assert_eq!(create_body["expires_on"], expires);
    assert_eq!(create_body["confirmation"]["item_id"], "item-1");
    assert_eq!(create_body["confirmation"]["revision"], "\"etag-1\"");

    // --yes works non-interactively, and untrusted returned URL or dropped socket reply surfaces uncertainty.
    desk.create_reply = json!({"url": "https://attacker.example.test/steal"});
    let untrusted = desk
        .run(
            &desk.path("drive"),
            &["team/Report 1.docx", "--create-link", "--yes"],
        )
        .await;
    assert!(!untrusted.output.status.success());
    assert_eq!(untrusted.stdout(), "");
    assert!(!untrusted.stderr().contains("steal"));
    assert!(
        untrusted
            .stderr()
            .contains("could not confirm whether the sharing link was created"),
        "{}",
        untrusted.stderr()
    );

    desk.create_reply = json!({"__drop_without_reply": true});
    let dropped = desk
        .run(
            &desk.path("drive"),
            &["team/Report 1.docx", "--create-link", "--yes"],
        )
        .await;
    assert!(!dropped.output.status.success());
    assert_eq!(dropped.stdout(), "");
    assert!(
        dropped
            .stderr()
            .contains("could not confirm whether the sharing link was created"),
        "{}",
        dropped.stderr()
    );
}
