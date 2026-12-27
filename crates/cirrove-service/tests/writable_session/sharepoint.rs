//! Synthetic counterparts of the 26 December SharePoint move and root trials.
use super::*;
use cirrove_service::{
    accounts::{Settings, set_enabled},
    journal::{CreationFailure, MutationState},
};
use graph_http::{read_http_request, write_http_response};
use serde_json::{Value, json};
use tokio::{net::TcpListener, process::Command, time::timeout};

const LABEL: &str = "library";
const SAVE: &[u8] = b"\0private document\xff\nlast line\0";
const WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Observations {
    checks: Vec<String>,
    patches: usize,
    refused: usize,
}

struct Library {
    config: Account,
    endpoint: String,
    observed: Arc<Mutex<Observations>>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Library {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn library_items(tenant: &str) -> Vec<Value> {
    let mut items = vec![json!({
        "id":"root", "name":"Documents", "folder":{},
        "parentReference":{"driveId":"drive"},
        "sharepointIds":{"tenantId":tenant,"listId":"aaaaaaaa-0000-4000-8000-000000000001"}
    })];
    // View only, Add only, Edit + Delete, and Delete only, respectively.
    for (id, list_id, name, parent, mask) in [
        ("read", "1", "Read", "root", "0x1"),
        ("inbox", "2", "Inbox", "root", "0x3"),
        ("direct", "3", "direct.txt", "read", "0xd"),
        ("delete", "4", "delete.txt", "read", "0x9"),
    ] {
        let mut item = json!({
            "id":id, "name":name, "eTag":"v1",
            "parentReference":{"id":parent,"driveId":"drive"},
            "sharepointIds":{"tenantId":tenant,"listItemId":list_id},
            "listItem":{"id":list_id,"fields":{"FileLeafRef":name,"PermMask":mask}}
        });
        if parent == "root" {
            item["folder"] = json!({});
        } else {
            item["file"] = json!({});
            item["size"] = json!(17);
            item["cTag"] = json!("c1");
        }
        items.push(item);
    }
    items
}

impl Library {
    async fn new(dir: &Path) -> Self {
        let mount = dir.join("mount");
        std::fs::create_dir(&mount).unwrap();
        let state = dir.join("st");
        cirrove_service::private_dir(&state).unwrap();
        let mut config = account(&mount);
        config.label = LABEL.into();
        config.enabled = true;
        config.drive.drive_type = "documentLibrary".into();
        std::fs::write(
            state.join("accounts.json"),
            serde_json::to_vec(&Settings {
                version: 2,
                accounts: vec![config.clone()],
            })
            .unwrap(),
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let delta = format!("{endpoint}drives/drive/root/delta?token=settled");
        let observed = Arc::new(Mutex::new(Observations::default()));
        let requests = observed.clone();
        let tenant = config.identity.tenant_id.clone();
        let server = tokio::spawn(async move {
            let mut items = library_items(&tenant);
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let Some((method, target, headers, body)) = read_http_request(&mut socket).await
                else {
                    continue;
                };
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let path = path.strip_prefix("/v1.0/drives/drive/").unwrap();
                let mut status = 200;
                let reply = match (method.as_str(), path) {
                    ("GET", "root/delta") => json!({"value":items,"@odata.deltaLink":delta}),
                    ("GET", "root/subscriptions/socketIo") => {
                        status = 404;
                        json!({})
                    }
                    ("GET", p) if p.ends_with("/retentionLabel") => {
                        status = 404;
                        json!({})
                    }
                    // Site group grants do not establish this user's Add right.
                    ("GET", p) if p.ends_with("/permissions") => json!({"value":[
                        {"roles":["owner"],"grantedToV2":{"siteGroup":{"id":"7"}}},
                        {"roles":["write"],"grantedToV2":{"siteGroup":{"id":"8"}}}
                    ]}),
                    ("GET", p) if p.ends_with("/children") => {
                        let parent = p
                            .strip_prefix("items/")
                            .unwrap()
                            .strip_suffix("/children")
                            .unwrap();
                        let children: Vec<_> = items
                            .iter()
                            .filter(|v| v["parentReference"]["id"] == parent)
                            .collect();
                        json!({"value":children})
                    }
                    ("GET", p) if p.starts_with("items/") => {
                        let id = &p[6..];
                        let mut item = items.iter().find(|v| v["id"] == id).unwrap().clone();
                        if query.contains("PermMask") {
                            requests.lock().unwrap().checks.push(id.to_owned());
                        } else {
                            item.as_object_mut().unwrap().remove("listItem");
                        }
                        item
                    }
                    ("PATCH", "items/direct") => {
                        let patch: Value = serde_json::from_slice(&body).unwrap();
                        assert_eq!(headers["if-match"], "v1");
                        assert_eq!(patch["parentReference"]["id"], "inbox");
                        assert!(patch.get("name").is_none_or(|name| name == "direct.txt"));
                        let item = items
                            .iter_mut()
                            .find(|item| item["id"] == "direct")
                            .unwrap();
                        item["parentReference"]["id"] = json!("inbox");
                        item["eTag"] = json!("v2");
                        requests.lock().unwrap().patches += 1;
                        item.clone()
                    }
                    ("POST", "items/root:/report.bin:/createUploadSession") => {
                        requests.lock().unwrap().refused += 1;
                        status = 403;
                        json!({"error":{"code":"accessDenied"}})
                    }
                    _ => panic!("unexpected library request: {method} {path}"),
                };
                write_http_response(
                    &mut socket,
                    status,
                    "Fixture",
                    "",
                    &serde_json::to_vec(&reply).unwrap(),
                )
                .await;
            }
        });
        Self {
            config,
            endpoint,
            observed,
            server,
        }
    }

    async fn start(&self, state: &Path) -> GraphDaemon {
        GraphDaemon::start(state, || {
            Arc::new(
                cirrove_onedrive::OneDrive::synthetic_loopback(
                    self.config.id.clone(),
                    &self.endpoint,
                )
                .unwrap()
                .with_mounted_drive(&self.config.drive.id)
                .with_checkout_identity(
                    &self.config.identity.graph_user_id,
                    &self.config.identity.tenant_id,
                ),
            )
        })
        .await
    }
}

async fn cli(command: &mut Command) -> String {
    let output = timeout(WAIT, command.kill_on_drop(true).output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

async fn inquiry(socket: &Path, path: &str, destination: Option<&str>) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cirrove"));
    command
        .args(["item-access", LABEL, "--path", path, "--socket"])
        .arg(socket);
    if let Some(folder) = destination {
        command.args(["--destination-folder", folder]);
    }
    cli(&mut command).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback Graph"]
async fn real_sharepoint_move_out_of_read_only_parent_checks_file_and_destination() {
    let temp = tempfile::Builder::new().prefix("sp-").tempdir().unwrap();
    let library = Library::new(temp.path()).await;
    let daemon = library.start(&temp.path().join("st")).await;
    for (source, destination, expected) in [
        ("Read/direct.txt", "Read", "No Add right reported here"),
        ("Read/delete.txt", "Inbox", "no edit right on the source"),
        (
            "Read/direct.txt",
            "Inbox",
            "source edit and delete rights and destination add rights",
        ),
    ] {
        let output = inquiry(&daemon.socket, source, Some(destination)).await;
        assert!(
            output
                .lines()
                .any(|line| line.starts_with("Proposed move:") && line.contains(expected)),
            "{output}"
        );
    }
    library.observed.lock().unwrap().checks.clear();
    application(
        &library.config.mount_path,
        r#"
import errno, os, sys
os.chdir(sys.argv[1])
for source, dest in [("Read/direct.txt","Read/other.txt"), ("Read/delete.txt","Inbox/delete.txt")]:
    try: os.rename(source, dest)
    except OSError as e: assert e.errno == errno.EACCES, e
    else: raise AssertionError(dest)
assert sorted(os.listdir("Read")) == ["delete.txt","direct.txt"]
assert not os.listdir("Inbox")
"#,
    )
    .await;
    assert!(
        daemon
            .journal
            .lock()
            .unwrap()
            .list_mutations(0, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        library.observed.lock().unwrap().checks,
        ["direct", "read", "delete"]
    );
    library.observed.lock().unwrap().checks.clear();
    application(
        &library.config.mount_path,
        r#"
import os, sys
os.chdir(sys.argv[1])
os.rename("Read/direct.txt", "Inbox/direct.txt")
assert os.listdir("Read") == ["delete.txt"]
assert os.listdir("Inbox") == ["direct.txt"]
"#,
    )
    .await;
    timeout(WAIT, async {
        loop {
            let rows = daemon
                .journal
                .lock()
                .unwrap()
                .list_mutations(0, 10)
                .unwrap();
            assert_eq!(rows.len(), 1);
            if rows[0].state == MutationState::Applied {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    daemon.shutdown().await;
    assert!(!library.server.is_finished());
    let observed = library.observed.lock().unwrap();
    assert_eq!(observed.patches, 1);
    // FUSE and the worker independently check the source file and destination.
    assert_eq!(observed.checks, ["direct", "inbox", "direct", "inbox"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires synthetic kernel FUSE and loopback Graph"]
async fn real_sharepoint_maskless_root_keeps_refused_create_exportable_across_restart() {
    let temp = tempfile::Builder::new().prefix("sp-").tempdir().unwrap();
    let state = temp.path().join("st");
    let library = Library::new(temp.path()).await;
    let daemon = library.start(&state).await;
    let output = inquiry(&daemon.socket, ".", None).await;
    assert!(
        output.contains("SharePoint returned no list item for this root"),
        "{output}"
    );
    assert!(output.contains("Folder: Add right unknown"), "{output}");
    assert!(
        output.contains("Create files or folders: No direct write grant reported"),
        "{output}"
    );
    library.observed.lock().unwrap().checks.clear();

    let path = library.config.mount_path.join("report.bin");
    tokio::task::spawn_blocking(move || std::fs::write(path, SAVE))
        .await
        .unwrap()
        .unwrap();
    let operation = timeout(WAIT, async {
        loop {
            let rows = daemon.journal.lock().unwrap().list(0, 10).unwrap();
            if let Some(row) = rows.first()
                && row.state == UploadState::Failed
            {
                assert_eq!(rows.len(), 1);
                assert_eq!(row.creation_failure, Some(CreationFailure::Permission));
                assert_eq!(row.size, SAVE.len() as u64);
                assert_eq!(row.sha256, hex::encode(Sha256::digest(SAVE)));
                break row.id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(library.observed.lock().unwrap().checks, ["root", "root"]);
    assert_eq!(library.observed.lock().unwrap().refused, 1);

    let export = |name: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cirrove"));
        command
            .args([
                "export-save",
                "--label",
                LABEL,
                "--operation",
                &operation.to_string(),
                "--destination",
            ])
            .arg(temp.path().join(name));
        command
    };
    cli(export("active").arg("--socket").arg(&daemon.socket)).await;
    assert_eq!(std::fs::read(temp.path().join("active")).unwrap(), SAVE);
    daemon.shutdown().await;

    let restarted = library.start(&state).await;
    let after = inquiry(&restarted.socket, ".", None).await;
    assert!(after.contains("Folder: Add right unknown"), "{after}");
    assert!(after.contains("failed with a permission error"), "{after}");
    let report = cli(Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .args(["keep-both", "--check", "--label", LABEL, "--socket"])
        .arg(&restarted.socket))
    .await;
    assert!(
        report.contains("Permission to add files unknown: 1"),
        "{report}"
    );
    assert!(report.contains("Passed preliminary checks: 0"), "{report}");
    cli(export("restarted").arg("--socket").arg(&restarted.socket)).await;
    assert_eq!(std::fs::read(temp.path().join("restarted")).unwrap(), SAVE);
    restarted.shutdown().await;
    assert_eq!(library.observed.lock().unwrap().refused, 1);
    assert!(!library.server.is_finished());
    set_enabled(&state, LABEL, false).unwrap();
    cli(export("offline").args(["--offline", "--state"]).arg(&state)).await;
    assert_eq!(std::fs::read(temp.path().join("offline")).unwrap(), SAVE);
}
