//! Confirmed sharing and writable Dropbox namespaces against loopback only. No installed account or vault.
#![allow(clippy::unwrap_used)]
use async_trait::async_trait;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::{
    CancellationToken, ProviderError, ReadProvider, Scope,
    mutation::{MutationError, MutationIntent, MutationProvider, MutationRequest},
    sharing::{
        ShareAccess, ShareAudience, ShareError, ShareLinkParams, ShareRestrictionCode,
        ShareTargetKind,
    },
};
use cirrove_dropbox::DropboxProvider;
use cirrove_onedrive::DriveInfo;
use cirrove_service::{
    accounts::Account,
    engine::Engine,
    journal::{MutationState, UploadJournal, UploadState},
    writable::WritableSession,
};
use secrecy::SecretString;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

const ACCOUNT: &str = "00000000-0000-4000-8000-000000000005";
const DATA: &[u8] = b"nested report";

#[derive(Default)]
struct Vault(Mutex<HashMap<String, SecretString>>);
#[async_trait]
impl CredentialVault for Vault {
    async fn load(&self, key: &str) -> anyhow::Result<Option<SecretString>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn save(&self, key: &str, value: SecretString) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(key.into(), value);
        Ok(())
    }
    async fn remove(&self, key: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

const MOUNT: &str = "id:carrier";
const SHARE: &str = "63";
const HOME: &str = "31";
const FILE: &str = "id:file";
const REV: &str = "0102030405060708";
const NEXT: &str = "0202030405060708";
const CREATE: &str = "sharing/create_shared_link_with_settings";

#[derive(Default)]
struct State {
    namespace: &'static str,
    team: bool,
    viewer: bool,
    deny: bool,
    items: HashMap<String, (String, String)>,
    bytes: Vec<u8>,
    staging: Vec<u8>,
    moves: Vec<(String, String)>,
    commits: Vec<Value>,
    rev: &'static str,
    conflict: bool,
    posts: Vec<Value>,
    reply: Option<(u16, Value)>,
    missing_read: bool,
    probes: usize,
}

impl State {
    fn path(&self, id: &str) -> String {
        if id.is_empty() {
            return String::new();
        }
        let (parent, name) = &self.items[id];
        format!("{}/{}", self.path(parent), name.to_lowercase())
    }

    fn metadata(&self, id: &str) -> Value {
        let mut item =
            json!({".tag":"folder","id":id,"name":self.items[id].1,"path_lower":self.path(id)});
        if id == FILE {
            item[".tag"] = json!("file");
            item["rev"] = json!(self.rev);
            item["size"] = json!(self.bytes.len());
            item["content_hash"] = json!(hex::encode(Sha256::digest(Sha256::digest(&self.bytes))));
        }
        if self.namespace == SHARE {
            item["sharing_info"] =
                json!({"parent_shared_folder_id":SHARE, "read_only": self.viewer});
        }
        item
    }

    fn lookup(&self, path: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|(id, (parent, name))| {
                path == **id
                    || path.eq_ignore_ascii_case(&format!("{parent}/{name}"))
                    || path.eq_ignore_ascii_case(&self.path(id))
            })
            .map(|(id, _)| id.as_str())
    }

    fn rpc(&mut self, endpoint: &str, root: Value, args: Value, body: &[u8]) -> (u16, Value) {
        let path = args["path"].as_str().unwrap_or_default();
        let carrier = endpoint == "files/get_metadata" && path == MOUNT;
        if endpoint != "files/list_folder/longpoll" {
            let ns = if carrier { HOME } else { self.namespace };
            assert!(
                root == json!({".tag":"namespace_id","namespace_id":ns}),
                "wrong namespace for {endpoint}"
            );
        }
        let response = match endpoint {
            "files/get_metadata" if carrier => {
                json!({".tag":"folder","id":MOUNT,"name":"Shared","path_lower":"/shared","sharing_info":{"shared_folder_id":SHARE,"read_only":self.viewer}})
            }
            "files/get_metadata" => match self.lookup(path) {
                Some(id) => self.metadata(id),
                None => return (404, Value::Null),
            },
            "users/get_current_account" => {
                let mut user = json!({"root_info":{"home_namespace_id":HOME}});
                if self.team {
                    user["team"] = json!({"id":"dbtid:fixture"});
                }
                user
            }
            "sharing/list_shared_links" => {
                assert!(self.items.contains_key(path) && args["direct_only"] == true);
                self.probes += 1;
                if self.missing_read {
                    return missing_scope("sharing.read");
                }
                json!({"links":[],"has_more":false})
            }
            CREATE => {
                self.posts.push(args);
                return self.reply.clone().unwrap();
            }
            "files/list_folder/get_latest_cursor" => json!({"cursor":"start"}),
            "files/list_folder/longpoll" => json!({"changes":false,"backoff":60}),
            "files/list_folder" => {
                let entries: Vec<_> = self
                    .items
                    .iter()
                    .filter(|(_, (parent, _))| parent == path)
                    .map(|(id, _)| self.metadata(id))
                    .collect();
                json!({"entries":entries,"cursor":"end","has_more":false})
            }
            _ if self.deny => {
                return (
                    409,
                    json!({"error":{".tag":"access_error","access_error":{".tag":"no_permission"}}}),
                );
            }
            "files/create_folder_v2" => {
                let name = path.strip_prefix('/').unwrap();
                assert!(!name.contains('/') && self.lookup(path).is_none());
                assert_eq!(args["autorename"], false);
                let id = format!("id:{}", self.items.len() + 1);
                self.items.insert(id.clone(), (String::new(), name.into()));
                json!({"metadata":self.metadata(&id)})
            }
            "files/move_v2" => {
                let id = args["from_path"].as_str().unwrap();
                let dest = args["to_path"].as_str().unwrap();
                let (parent, name) = dest.split_once('/').unwrap();
                assert_eq!(args["autorename"], false);
                assert_eq!(args["allow_ownership_transfer"], false);
                assert!(self.lookup(dest).is_none());
                assert!(parent.is_empty() || self.items.contains_key(parent));
                *self.items.get_mut(id).unwrap() = (parent.into(), name.into());
                self.moves.push((id.into(), dest.into()));
                json!({"metadata":self.metadata(id)})
            }
            "files/upload_session/start" => {
                self.staging.clear();
                json!({"session_id":"fixture"})
            }
            "files/upload_session/append_v2" => {
                self.staging.extend_from_slice(body);
                Value::Null
            }
            "files/upload_session/finish" => {
                let commit = &args["commit"];
                assert!(commit["strict_conflict"] == true && commit["autorename"] == false);
                self.commits.push(commit.clone());
                if commit["mode"] == "add" {
                    let (parent, name) = commit["path"].as_str().unwrap().split_once('/').unwrap();
                    assert!(parent.is_empty() || self.items.contains_key(parent));
                    assert!(
                        self.items
                            .insert(FILE.into(), (parent.into(), name.into()))
                            .is_none()
                    );
                } else {
                    assert!(
                        commit["path"] == FILE
                            && commit["mode"] == json!({".tag":"update","update":self.rev})
                    );
                    if self.conflict {
                        self.bytes = b"concurrent edit".to_vec();
                        self.rev = "0302030405060708";
                        return (
                            409,
                            json!({"error":{".tag":"path","path":{".tag":"conflict"}}}),
                        );
                    }
                    self.rev = NEXT;
                }
                self.bytes = std::mem::take(&mut self.staging);
                self.metadata(FILE)
            }
            "files/delete_v2" => {
                assert!(path == FILE && args["parent_rev"] == self.rev);
                let item = self.metadata(FILE);
                self.items.remove(FILE);
                json!({"metadata":item})
            }
            _ => panic!("unexpected Dropbox endpoint"),
        };
        (200, response)
    }
}

async fn serve(stream: TcpStream, state: &Mutex<State>) {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    let endpoint = line
        .strip_prefix("POST /2/")
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    let mut length = 0;
    let mut args = None;
    let mut root = Value::Null;
    loop {
        line.clear();
        assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        match key.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap(),
            "dropbox-api-arg" => args = Some(serde_json::from_str(value).unwrap()),
            "dropbox-api-path-root" => root = serde_json::from_str(value).unwrap(),
            _ => {}
        }
    }
    assert!(length < 65536);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
    let args = args.unwrap_or_else(|| serde_json::from_slice(&body).unwrap());
    let (status, reply) = state.lock().unwrap().rpc(&endpoint, root, args, &body);
    let data = reply.to_string();
    let response = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
}

struct Fixture {
    provider: DropboxProvider,
    scope: Scope,
    state: Arc<Mutex<State>>,
}

async fn fixture(namespace: &'static str, writable: bool) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let provider = if namespace == SHARE {
        DropboxProvider::loopback_mounted_share_fixture(
            ACCOUNT.into(),
            port,
            SHARE.into(),
            MOUNT.into(),
        )
    } else {
        DropboxProvider::loopback_fixture(ACCOUNT.into(), port)
    }
    .unwrap()
    .with_write_access(writable)
    .with_native_sharing(true);
    let state = Arc::new(Mutex::new(State {
        namespace,
        rev: REV,
        ..Default::default()
    }));
    let server = state.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            serve(stream, &server).await;
        }
    });
    let scope = Scope {
        account: ACCOUNT.into(),
        provider: "dropbox".into(),
        collection: namespace.into(),
    };
    Fixture {
        provider,
        state,
        scope,
    }
}

fn missing_scope(scope: &str) -> (u16, Value) {
    (
        401,
        json!({"error":{".tag":"missing_scope","required_scope":scope}}),
    )
}

fn receipt() -> Value {
    json!({".tag":"file","id":FILE,"rev":REV,"url":"https://www.dropbox.com/scl/fi/fixture/report.txt",
        "link_permissions":{"resolved_visibility":{".tag":"public"},"effective_audience":{".tag":"public"},"link_access_level":{".tag":"viewer"}}})
}

impl Fixture {
    async fn inquiry(&self, id: &str) -> cirrove_core::sharing::ProviderSharingInquiry {
        self.provider
            .item_sharing(&self.scope, id, HOME, &CancellationToken::new())
            .await
            .unwrap()
    }
    async fn file_params(&self) -> ShareLinkParams {
        self.state
            .lock()
            .unwrap()
            .items
            .insert(FILE.into(), ("".into(), "report.txt".into()));
        let native = self
            .inquiry(FILE)
            .await
            .native
            .expect("native file options");
        assert_eq!(native.audiences, [ShareAudience::Anyone]);
        assert_eq!(native.access_levels, [ShareAccess::View]);
        assert!(native.supports_expiration && !native.expiration_required);
        assert_eq!(native.confirmation.revision.as_deref(), Some(REV));
        ShareLinkParams {
            confirmation: native.confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        }
    }

    async fn create(
        &self,
        params: &ShareLinkParams,
        reply: (u16, Value),
    ) -> Result<(), ShareError> {
        self.state.lock().unwrap().reply = Some(reply);
        self.provider
            .create_share_link(&self.scope, HOME, params, &CancellationToken::new())
            .await
            .map(|_| ())
    }
}

#[tokio::test]
async fn confirmed_public_file_single_post_and_exact_expiry() {
    let f = fixture(HOME, true).await;
    let mut params = f.file_params().await;
    params.expires_on = Some("2099-03-05".into());
    let cancel = CancellationToken::new();
    let prepared = f
        .provider
        .prepare_share_link(&f.scope, HOME, &params, &cancel)
        .await
        .unwrap();
    assert!(f.state.lock().unwrap().posts.is_empty());
    let mut reply = receipt();
    reply["expires"] = json!("2099-03-05T23:59:59Z");
    f.state.lock().unwrap().reply = Some((200, reply.clone()));
    let result = prepared.dispatch(&cancel).await.unwrap();
    assert!(reply["url"] == result.url);
    assert!(
        f.state.lock().unwrap().posts
            == [
                json!({"path":FILE,"settings":{"access":"viewer","requested_visibility":"public","expires":"2099-03-05T23:59:59Z"}})
            ]
    );
    assert!(matches!(
        f.create(&params, (200, receipt())).await,
        Err(ShareError::Uncertain)
    ));
}

#[tokio::test]
async fn mounted_team_folder_and_root_restriction() {
    let f = fixture(SHARE, true).await;
    {
        let mut state = f.state.lock().unwrap();
        state.team = true;
        state
            .items
            .insert("id:folder".into(), ("".into(), "Docs".into()));
    }
    let inquiry = f.inquiry("id:folder").await;
    assert!(inquiry.url.as_deref() == Some("https://www.dropbox.com/home/shared/Docs"));
    let native = inquiry.native.expect("native mounted folder options");
    assert!(native.audiences.contains(&ShareAudience::Organization));
    assert_eq!(native.confirmation.kind, ShareTargetKind::Folder);
    assert!(
        native
            .confirmation
            .revision
            .as_ref()
            .is_some_and(|s| !s.is_empty())
    );
    let params = ShareLinkParams {
        confirmation: native.confirmation,
        audience: ShareAudience::Organization,
        access: ShareAccess::View,
        expires_on: None,
    };
    let reply = json!({".tag":"folder","id":"id:folder","url":"https://www.dropbox.com/sh/fixture",
        "link_permissions":{"resolved_visibility":{".tag":"team_only"},"effective_audience":{".tag":"team"},"link_access_level":{".tag":"viewer"}}});
    f.create(&params, (200, reply.clone())).await.unwrap();
    assert!(
        f.state.lock().unwrap().posts
            == [
                json!({"path":"id:folder","settings":{"requested_visibility":"team_only","access":"viewer"}})
            ]
    );
    f.state
        .lock()
        .unwrap()
        .items
        .get_mut("id:folder")
        .unwrap()
        .1 = "Renamed".into();
    assert!(matches!(
        f.create(&params, (200, reply)).await,
        Err(ShareError::ItemChanged)
    ));
    assert_eq!(
        f.inquiry(MOUNT).await.restriction_code,
        Some(ShareRestrictionCode::MountRoot)
    );
    assert_eq!(f.state.lock().unwrap().posts.len(), 1);
}

#[tokio::test]
async fn invalid_options_and_changed_confirmation_never_post() {
    let f = fixture(HOME, true).await;
    let params = f.file_params().await;
    for date in ["2001-01-01", "2099-02-29", "2099-1-01", "2099-01-01 "] {
        let mut bad = params.clone();
        bad.expires_on = Some(date.into());
        assert!(matches!(
            f.create(&bad, (200, receipt())).await,
            Err(ShareError::InvalidRequest)
        ));
    }
    let mut bad = params.clone();
    bad.access = ShareAccess::Edit;
    assert!(f.create(&bad, (200, receipt())).await.is_err());
    bad = params.clone();
    bad.audience = ShareAudience::Organization;
    assert!(matches!(
        f.create(&bad, (200, receipt())).await,
        Err(ShareError::PolicyRestricted)
    ));
    bad = params.clone();
    bad.confirmation.revision = None;
    assert!(f.create(&bad, (200, receipt())).await.is_err());
    bad = params.clone();
    bad.confirmation.collection = SHARE.into();
    assert!(matches!(
        f.create(&bad, (200, receipt())).await,
        Err(ShareError::ItemChanged)
    ));
    bad = params.clone();
    bad.confirmation.kind = ShareTargetKind::Folder;
    assert!(matches!(
        f.create(&bad, (200, receipt())).await,
        Err(ShareError::ItemChanged)
    ));
    f.state.lock().unwrap().rev = NEXT;
    assert!(matches!(
        f.create(&params, (200, receipt())).await,
        Err(ShareError::ItemChanged)
    ));
    assert!(f.state.lock().unwrap().posts.is_empty());
}

#[tokio::test]
async fn ambiguous_receipts_and_untrusted_origins_never_return_a_link() {
    let f = fixture(SHARE, true).await;
    let params = f.file_params().await;
    for (field, value) in [
        ("/id", "id:other"),
        ("/.tag", "folder"),
        ("/rev", NEXT),
        ("/link_permissions/resolved_visibility/.tag", "team_only"),
        ("/link_permissions/effective_audience/.tag", "team"),
        ("/link_permissions/link_access_level/.tag", "editor"),
    ] {
        let mut reply = receipt();
        *reply.pointer_mut(field).unwrap() = json!(value);
        assert!(
            matches!(
                f.create(&params, (200, reply)).await,
                Err(ShareError::Uncertain)
            ),
            "{field}"
        );
    }
    for raw in [
        "https://dl.dropboxusercontent.com/s/fixture",
        "https://www.dropbox.com/home",
        "https://www.dropbox.com.evil.invalid/s/test",
        "https://www.dropbox.com/s/../home",
    ] {
        let mut reply = receipt();
        reply["url"] = json!(raw);
        assert!(matches!(
            f.create(&params, (200, reply)).await,
            Err(ShareError::UntrustedUrl)
        ));
    }
}

#[tokio::test]
async fn authentication_and_existing_link_are_never_replayed_or_reused() {
    let f = fixture(HOME, true).await;
    let params = f.file_params().await;
    assert!(matches!(
        f.create(
            &params,
            (401, json!({"error":{".tag":"expired_access_token"}}))
        )
        .await,
        Err(ShareError::Provider(ProviderError::Authentication))
    ));
    assert_eq!(f.state.lock().unwrap().posts.len(), 1);
    let exists = json!({"error":{".tag":"shared_link_already_exists","shared_link_already_exists":{"metadata":receipt()}}});
    assert!(matches!(
        f.create(&params, (409, exists)).await,
        Err(ShareError::PolicyRestricted)
    ));
    assert_eq!(f.state.lock().unwrap().posts.len(), 2);
}

#[tokio::test]
async fn missing_read_or_write_scope_keeps_verified_browser_page() {
    for read in [true, false] {
        let f = fixture(HOME, true).await;
        {
            let mut state = f.state.lock().unwrap();
            state
                .items
                .insert(FILE.into(), ("".into(), "report.txt".into()));
            state.missing_read = read;
        }
        if !read {
            let params = f.file_params().await;
            assert!(matches!(
                f.create(&params, missing_scope("sharing.write")).await,
                Err(ShareError::PolicyRestricted)
            ));
        }
        let status = f.inquiry(FILE).await;
        assert!(status.url.as_deref() == Some("https://www.dropbox.com/home?preview=report.txt"));
        assert!(status.native.is_none());
        assert_eq!(
            status.restriction_code,
            Some(ShareRestrictionCode::DropboxOauthScope)
        );
        let state = f.state.lock().unwrap();
        assert!(state.probes > 0, "missing sharing.read probe");
        assert_eq!(state.posts.len(), usize::from(!read));
    }
}

#[tokio::test]
async fn read_only_and_viewer_denials_preserve_read_access() {
    let f = fixture(SHARE, false).await;
    let cancel = CancellationToken::new();
    let mkdir = MutationRequest {
        scope: f.scope.clone(),
        intent: MutationIntent::CreateFolder {
            parent: MOUNT.into(),
            name: "docs".into(),
        },
    };
    assert!(
        !f.provider.supports_same_parent_folder_rename()
            && !f.provider.supports_cross_parent_folder_move()
    );
    assert!(matches!(
        f.provider.mutate(&mkdir, &cancel).await,
        Err(MutationError::Provider(ProviderError::Permission))
    ));
    let f = fixture(SHARE, true).await;
    f.state.lock().unwrap().deny = true;
    assert!(matches!(
        f.provider.mutate(&mkdir, &cancel).await,
        Err(MutationError::Provider(ProviderError::Permission))
    ));
    {
        let mut state = f.state.lock().unwrap();
        state.deny = false;
        state.viewer = true;
        state
            .items
            .insert(FILE.into(), ("".into(), "report.txt".into()));
    }
    let node = f.provider.node(&f.scope, FILE, &cancel).await.unwrap();
    assert!(
        matches!(
            f.provider
                .validate_write_target(&f.scope, &node, &cancel)
                .await,
            Err(ProviderError::Permission)
        ),
        "viewer write admission must fail"
    );
    assert!(f.provider.mutate(&mkdir, &cancel).await.is_err());
    assert_eq!(f.state.lock().unwrap().items.len(), 1);
}

async fn settled(session: &WritableSession, mutations: usize, expected: &[UploadState]) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let rows = session.mutations(0, 20).await.unwrap();
            let uploads = session.uploads(0, 20).await.unwrap();
            assert!(
                rows.iter().all(|row| !matches!(
                    row.state,
                    MutationState::Failed | MutationState::Conflict | MutationState::NeedsReview
                )),
                "namespace operation failed"
            );
            if rows.len() == mutations
                && rows.iter().all(|row| row.state == MutationState::Applied)
                && uploads.iter().map(|u| u.state).eq(expected.iter().copied())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("journal did not settle");
}

async fn mounted(
    f: Fixture,
    temp: &tempfile::TempDir,
) -> (WritableSession, Arc<Mutex<UploadJournal>>) {
    let provider = Arc::new(f.provider);
    assert!(
        provider.supports_same_parent_folder_rename()
            && provider.supports_cross_parent_folder_move(),
        "writable share must allow folder relocation"
    );
    let mount = temp.path().join("mount");
    fs::create_dir(&mount).unwrap();
    let account = Account {
        id: ACCOUNT.into(),
        label: "Dropbox fixture".into(),
        registration: AppRegistration::Dropbox {
            client_id: "fixture".into(),
        },
        identity: Identity {
            tenant_id: "31".into(),
            subject: "dbid:fixture".into(),
            username: "fixture@example.invalid".into(),
            graph_user_id: "dbid:fixture".into(),
            display_name: "Fixture".into(),
        },
        credential_id: "00000000-0000-4000-8000-000000000004".into(),
        access: AccessMode::ReadWrite,
        drive: DriveInfo {
            id: SHARE.into(),
            name: "Shared".into(),
            drive_type: "dropbox_shared_folder".into(),
            web_url: "https://example.invalid".into(),
        },
        root_id: MOUNT.into(),
        mount_path: mount.clone(),
        enabled: false,
        poll_seconds: 3600,
        cache_bytes: 8 * 1024 * 1024,
    };
    let journal = UploadJournal::open(&temp.path().join("journal"), ACCOUNT, 1024 * 1024).unwrap();
    let engine = Engine::new(account, provider.clone(), temp.path().join("state"))
        .await
        .unwrap();
    let journal = Arc::new(Mutex::new(journal));
    let session = WritableSession::mount(
        engine,
        journal.clone(),
        provider,
        Arc::new(Vault::default()),
    )
    .await
    .unwrap();
    (session, journal)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_share_nested_creation_case_relocation_conditional_update_and_delete() {
    use UploadState::Uploaded;
    let temp = tempfile::tempdir().unwrap();
    let f = fixture(SHARE, true).await;
    let state = f.state.clone();
    let (session, _) = mounted(f, &temp).await;
    let root = temp.path().join("mount");
    let nested = root.join("a/b/c");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("report.txt"), DATA).unwrap();
    settled(&session, 3, &[Uploaded]).await;
    fs::write(nested.join("report.txt"), b"second").unwrap();
    settled(&session, 3, &[Uploaded, Uploaded]).await;
    fs::rename(nested.join("report.txt"), nested.join("Report.txt")).unwrap();
    settled(&session, 4, &[Uploaded, Uploaded]).await;
    fs::rename(nested, root.join("a/b/C")).unwrap();
    settled(&session, 5, &[Uploaded, Uploaded]).await;
    fs::rename(root.join("a/b/C"), root.join("a/Docs")).unwrap();
    settled(&session, 6, &[Uploaded, Uploaded]).await;
    assert_eq!(
        fs::remove_dir(root.join("a/b")).unwrap_err().raw_os_error(),
        Some(libc::EOPNOTSUPP)
    );
    fs::remove_file(root.join("a/Docs/Report.txt")).unwrap();
    settled(&session, 7, &[Uploaded, Uploaded]).await;
    session.shutdown().await.unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.moves.len(), 7);
    assert!(
        state.moves[2].1.starts_with("id:3/.cirrove-case-")
            && state.moves[4].1.starts_with("id:2/.cirrove-case-")
    );
    assert_eq!(state.path("id:3"), "/a/docs");
    assert!(!state.items.contains_key(FILE));
    assert!(state.commits.len() == 2 && state.commits[0]["path"] == "id:3/report.txt");
    assert_eq!(state.rev, NEXT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires /dev/fuse and fusermount3"]
async fn real_share_conflict_and_access_loss_keep_sealed_bytes() {
    use UploadState::{Conflict, Failed, Uploaded};
    for denied in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let f = fixture(SHARE, true).await;
        let state = f.state.clone();
        let (session, journal) = mounted(f, &temp).await;
        let path = temp.path().join("mount/report.txt");
        fs::write(&path, DATA).unwrap();
        settled(&session, 0, &[Uploaded]).await;
        {
            let mut state = state.lock().unwrap();
            state.conflict = !denied;
            state.deny = denied;
        }
        fs::write(&path, b"retained").unwrap();
        settled(
            &session,
            0,
            &[Uploaded, if denied { Failed } else { Conflict }],
        )
        .await;
        let record = session.uploads(0, 20).await.unwrap().pop().unwrap();
        session.shutdown().await.unwrap();
        let mut bytes = vec![];
        journal
            .lock()
            .unwrap()
            .payload(record.id)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"retained");
        let state = state.lock().unwrap();
        assert_eq!(state.bytes, if denied { DATA } else { b"concurrent edit" });
        assert!(state.commits[0]["path"] == "/report.txt");
    }
}
