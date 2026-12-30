#![allow(clippy::unwrap_used)]
use super::*;
use crate::accounts::Account;
use crate::{
    filesystem::{CloudFs, WriteControl},
    journal::UploadJournal,
    manager::Manager,
};
use cirrove_auth::AppRegistration;
use cirrove_core::{
    CancellationToken, ChangePage, Cursor, DirectoryPage, MetadataProvider, ReadProvider,
    sharing::{
        CreatedShareLink, PreparedShareLink, ProviderSharingInquiry, ShareError, ShareLinkParams,
    },
};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SERVER: &str = "https://cloud.example.test/nextcloud/";
const WORK_TENANT: &str = "11111111-1111-4111-8111-111111111111";

type Key = (String, String);

#[derive(Default)]
struct FakeSharing {
    provider: &'static str,
    inquiries: Mutex<std::collections::HashMap<Key, ProviderSharingInquiry>>,
    created_urls: Arc<Mutex<std::collections::HashMap<Key, String>>>,
    urls: Mutex<std::collections::HashMap<Key, String>>,
    nodes: Mutex<std::collections::HashMap<Key, Node>>,
    inquired: Mutex<Vec<(Key, String)>>,
    created: Arc<Mutex<Vec<(Key, ShareLinkParams)>>>,
    children_calls: std::sync::atomic::AtomicUsize,
    refresh_packages: std::sync::atomic::AtomicBool,
    share_error: Arc<Mutex<Option<ShareError>>>,
    fail_next_dispatch_auth: Arc<std::sync::atomic::AtomicBool>,
    entered: tokio::sync::Notify,
    release: Mutex<Option<Arc<tokio::sync::Notify>>>,
    prepare_entered: tokio::sync::Notify,
    prepare_release: Mutex<Option<Arc<tokio::sync::Notify>>>,
    dispatch_entered: Arc<tokio::sync::Notify>,
    dispatch_release: Arc<Mutex<Option<Arc<tokio::sync::Notify>>>>,
    access_entered: tokio::sync::Notify,
    access_release: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

struct FakePreparedLink {
    created_urls: Arc<Mutex<std::collections::HashMap<Key, String>>>,
    created: Arc<Mutex<Vec<(Key, ShareLinkParams)>>>,
    share_error: Arc<Mutex<Option<ShareError>>>,
    fail_next_dispatch_auth: Arc<std::sync::atomic::AtomicBool>,
    dispatch_entered: Arc<tokio::sync::Notify>,
    dispatch_release: Arc<Mutex<Option<Arc<tokio::sync::Notify>>>>,
    key: Key,
    params: ShareLinkParams,
}

#[async_trait::async_trait]
impl PreparedShareLink for FakePreparedLink {
    async fn dispatch(
        self: Box<Self>,
        _: &CancellationToken,
    ) -> Result<CreatedShareLink, ShareError> {
        self.dispatch_entered.notify_one();
        let release = self.dispatch_release.lock().unwrap().clone();
        if let Some(release) = release {
            release.notified().await;
        }
        if self
            .fail_next_dispatch_auth
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(ShareError::Provider(ProviderError::Authentication));
        }
        if let Some(err) = self.share_error.lock().unwrap().clone() {
            return Err(err);
        }
        self.created
            .lock()
            .unwrap()
            .push((self.key.clone(), self.params));
        let url = self
            .created_urls
            .lock()
            .unwrap()
            .get(&self.key)
            .cloned()
            .ok_or(ShareError::UntrustedUrl)?;
        Ok(CreatedShareLink { url })
    }
}

#[async_trait::async_trait]
impl MetadataProvider for FakeSharing {
    fn provider_id(&self) -> &'static str {
        self.provider
    }
    async fn changes(
        &self,
        _: &Scope,
        _: Option<&Cursor>,
        _: &CancellationToken,
    ) -> Result<ChangePage, ProviderError> {
        Err(ProviderError::Unavailable)
    }
}

#[async_trait::async_trait]
impl ReadProvider for FakeSharing {
    fn unknown_directories_require_fetch(&self) -> bool {
        matches!(self.provider, "icloud" | "nextcloud")
    }
    fn refresh_cached_packages_on_first_open(&self) -> bool {
        self.refresh_packages
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn item_web_url(
        &self,
        scope: &Scope,
        id: &str,
        _: &CancellationToken,
    ) -> Result<Option<String>, ProviderError> {
        Ok(self
            .urls
            .lock()
            .unwrap()
            .get(&(scope.collection.clone(), id.to_owned()))
            .cloned())
    }
    async fn item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        tenant: &str,
        _: &CancellationToken,
    ) -> Result<ProviderSharingInquiry, ShareError> {
        let key = (scope.collection.clone(), id.to_owned());
        self.inquired
            .lock()
            .unwrap()
            .push((key.clone(), tenant.to_owned()));
        self.entered.notify_one();
        let release = self.release.lock().unwrap().clone();
        if let Some(release) = release {
            release.notified().await;
        }
        if let Some(err) = self.share_error.lock().unwrap().clone() {
            return Err(err);
        }
        self.inquiries
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or(ShareError::Provider(ProviderError::NotFound))
    }
    async fn prepare_share_link(
        &self,
        scope: &Scope,
        _tenant: &str,
        params: &ShareLinkParams,
        _: &CancellationToken,
    ) -> Result<Box<dyn PreparedShareLink>, ShareError> {
        let key = (
            scope.collection.clone(),
            params.confirmation.item_id.clone(),
        );
        self.entered.notify_one();
        let release = self.release.lock().unwrap().clone();
        if let Some(release) = release {
            release.notified().await;
        }
        let inquiry = self
            .inquiries
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or(ShareError::Provider(ProviderError::NotFound))?;
        let native = inquiry.native.ok_or(ShareError::PolicyRestricted)?;
        if native.confirmation != params.confirmation {
            return Err(ShareError::ItemChanged);
        }
        validate_expiration(
            params.expires_on.as_deref(),
            native.supports_expiration,
            native.expiration_required,
            native.max_expiration_days,
            SystemTime::now(),
        )?;
        if !native.audiences.contains(&params.audience)
            || !native.access_levels.contains(&params.access)
        {
            return Err(ShareError::InvalidRequest);
        }
        self.prepare_entered.notify_one();
        let prep_release = self.prepare_release.lock().unwrap().clone();
        if let Some(prep_release) = prep_release {
            prep_release.notified().await;
        }
        Ok(Box::new(FakePreparedLink {
            created_urls: self.created_urls.clone(),
            created: self.created.clone(),
            share_error: self.share_error.clone(),
            fail_next_dispatch_auth: self.fail_next_dispatch_auth.clone(),
            dispatch_entered: self.dispatch_entered.clone(),
            dispatch_release: self.dispatch_release.clone(),
            key,
            params: params.clone(),
        }))
    }
    async fn node(
        &self,
        scope: &Scope,
        id: &str,
        _: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        self.nodes
            .lock()
            .unwrap()
            .get(&(scope.collection.clone(), id.to_owned()))
            .cloned()
            .ok_or(ProviderError::NotFound)
    }
    async fn access_metadata(
        &self,
        scope: &Scope,
        id: &str,
        _tenant: &str,
        _: &CancellationToken,
    ) -> Result<(Node, cirrove_core::ItemAccessState), ProviderError> {
        self.access_entered.notify_one();
        let release = self.access_release.lock().unwrap().clone();
        if let Some(release) = release {
            release.notified().await;
        }
        let node = self
            .nodes
            .lock()
            .unwrap()
            .get(&(scope.collection.clone(), id.to_owned()))
            .cloned()
            .ok_or(ProviderError::NotFound)?;
        Ok((
            node,
            cirrove_core::ItemAccessState {
                list_without_item: false,
                item_rights: None,
                checkout: cirrove_core::CheckoutState::Published,
                pending_content_update: false,
            },
        ))
    }
    async fn children(
        &self,
        _: &Scope,
        _: &str,
        _: Option<&Cursor>,
        _: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.children_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(ProviderError::Permission)
    }
    async fn read_range(
        &self,
        _: &Scope,
        _: &Node,
        _: u64,
        _: u32,
        _: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        Err(ProviderError::Unavailable)
    }
}

fn node(id: &str, parent: Option<&str>, name: &str, kind: NodeKind) -> Node {
    Node {
        id: id.into(),
        parent_id: parent.map(str::to_owned),
        name: name.into(),
        size: if kind == NodeKind::File { 5 } else { 0 },
        kind,
        modified_unix: 1,
        etag: Some(format!("etag-{id}")),
        content_version: None,
        target: None,
        package: false,
    }
}
fn file(id: &str, parent: &str, name: &str) -> Node {
    node(id, Some(parent), name, NodeKind::File)
}
fn folder(id: &str, parent: &str, name: &str) -> Node {
    node(id, Some(parent), name, NodeKind::Folder)
}

struct SharingFixture {
    temp: tempfile::TempDir,
    engine: Arc<Engine>,
    provider: Arc<FakeSharing>,
    manager: Option<Arc<Manager>>,
    journal: Option<Arc<Mutex<UploadJournal>>>,
    writer: Option<WriteControl>,
    _fs: Option<CloudFs>,
}

impl SharingFixture {
    async fn new(provider: &'static str, access: AccessMode) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let registration = match provider {
            "googledrive" => AppRegistration::Google {
                client_id: "fixture".into(),
            },
            "dropbox" => AppRegistration::Dropbox {
                client_id: "fixture".into(),
            },
            "nextcloud" => AppRegistration::Nextcloud {
                server: SERVER.trim_end_matches('/').into(),
            },
            "icloud" => AppRegistration::ICloud,
            _ => AppRegistration::Microsoft {
                client_id: "fixture".into(),
                authority: "common".into(),
            },
        };
        let account = Account {
            id: "sharing-fixture".into(),
            label: "work".into(),
            registration,
            identity: cirrove_auth::Identity {
                tenant_id: WORK_TENANT.into(),
                subject: "synthetic".into(),
                username: "test@example.invalid".into(),
                graph_user_id: "synthetic".into(),
                display_name: "Fixture".into(),
            },
            credential_id: "fixture".into(),
            access,
            drive: cirrove_core::CollectionInfo {
                id: "drive".into(),
                name: "Work Drive".into(),
                drive_type: "business".into(),
                web_url: match provider {
                    "googledrive" => "https://drive.google.com/drive/my-drive".into(),
                    _ => String::new(),
                },
            },
            root_id: "root".into(),
            mount_path: temp.path().join("mount"),
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 8 * 1024 * 1024,
        };
        let fake = Arc::new(FakeSharing {
            provider,
            ..Default::default()
        });
        let engine = Engine::new(account, fake.clone(), temp.path().join("state"))
            .await
            .unwrap();
        let fixture = Self {
            temp,
            engine,
            provider: fake,
            manager: None,
            journal: None,
            writer: None,
            _fs: None,
        };
        let mut root = node("root", None, "root", NodeKind::Folder);
        root.name = "Work Drive".into();
        fixture
            .store()
            .observe_node(&fixture.scope(), &root)
            .unwrap();
        fixture.list("drive", "root", &[]);
        fixture
    }

    fn store(&self) -> cirrove_store::Store {
        cirrove_store::Store::open(&self.engine.db).unwrap()
    }

    fn scope(&self) -> Scope {
        self.engine.scope("drive")
    }

    fn list(&self, collection: &str, parent: &str, nodes: &[Node]) {
        let scope = self.engine.scope(collection);
        for item in nodes {
            self.provider
                .nodes
                .lock()
                .unwrap()
                .insert((collection.into(), item.id.clone()), item.clone());
        }
        self.store()
            .observe_directory(&scope, parent, nodes)
            .unwrap();
    }

    fn set_sharing(
        &self,
        collection: &str,
        item: &str,
        inquiry: ProviderSharingInquiry,
        created_url: Option<&str>,
    ) {
        let key = (collection.into(), item.into());
        self.provider
            .inquiries
            .lock()
            .unwrap()
            .insert(key.clone(), inquiry);
        if let Some(url) = created_url {
            self.provider
                .created_urls
                .lock()
                .unwrap()
                .insert(key, url.into());
        }
    }

    async fn mounted_read_only(mut self) -> Self {
        self.manager = Some(Arc::new(
            Manager::with_test_mount(self.engine.clone(), None).await,
        ));
        self
    }

    async fn mounted_writable(mut self, edit: impl FnOnce(&mut UploadJournal, Scope)) -> Self {
        let mut journal =
            UploadJournal::open(&self.temp.path().join("journal"), "sharing-fixture", 4096)
                .unwrap();
        edit(&mut journal, self.scope());
        let journal = Arc::new(Mutex::new(journal));
        let fs = CloudFs::new_experimental_writable(self.engine.clone(), journal.clone())
            .await
            .unwrap();
        *self.engine.mounted.lock().unwrap() = Arc::downgrade(&fs.test_inner());
        let writer = fs.write_control().unwrap();
        self.journal = Some(journal);
        self.writer = Some(writer.clone());
        self._fs = Some(fs);
        self.manager = Some(Arc::new(
            Manager::with_test_mount(self.engine.clone(), Some(writer)).await,
        ));
        self
    }

    fn selection(&self) -> SelectedMountRequest {
        let account = &self.engine.account;
        SelectedMountRequest {
            label: account.label.clone(),
            account: account.id.clone(),
            provider: self.provider.provider.into(),
            drive: account.drive.id.clone(),
            root: account.root_id.clone(),
            mount: account.mount_path.clone(),
        }
    }

    async fn ask_sharing(&self, path: &str) -> ItemSharingReply {
        let req = ItemSharingRequest {
            selection: self.selection(),
            path: path.into(),
        };
        handle_item_sharing(
            &serde_json::to_string(&req).unwrap(),
            self.manager.as_deref(),
        )
        .await
    }

    async fn create_link(&self, req: &CreateShareLinkRequest) -> CreateShareLinkReply {
        handle_create_share_link(
            &serde_json::to_string(req).unwrap(),
            self.manager.as_deref(),
        )
        .await
    }
}

#[test]
fn sharing_reply_debug_redacts_urls_and_validates_1drv_ms_and_nextcloud() {
    let secret = "https://1drv.ms/w/s!SecretShareToken999";
    let reply = ItemSharingReply {
        item_name: Some("Doc.docx".into()),
        url: Some(secret.into()),
        ..Default::default()
    };
    let created = CreateShareLinkReply {
        url: Some(secret.into()),
        ..Default::default()
    };
    assert!(!format!("{reply:?}").contains("SecretShareToken999"));
    assert!(!format!("{created:?}").contains("SecretShareToken999"));

    assert_eq!(
        validate_sharing_url("onedrive", None, secret).map(String::from),
        Some(secret.to_owned())
    );
    assert_eq!(
        validate_sharing_url(
            "nextcloud",
            Some(SERVER),
            "https://cloud.example.test/nextcloud/s/AbCd123"
        )
        .map(String::from),
        Some("https://cloud.example.test/nextcloud/s/AbCd123".into())
    );
    assert!(
        validate_sharing_url(
            "nextcloud",
            Some(SERVER),
            "https://cloud.example.test/nextcloud/%2e%2e/s/AbCd123"
        )
        .is_none()
    );
}

#[tokio::test]
async fn unsupported_icloud_and_invalid_paths_are_refused_before_resolving_packages() {
    let f = SharingFixture::new("icloud", AccessMode::ReadWrite).await;
    let mut pkg = folder("pkg-1", "root", "Deck.key");
    pkg.package = true;
    f.list("drive", "root", &[pkg]);
    let f = f.mounted_writable(|_, _| {}).await;

    let reply = f.ask_sharing("Deck.key/Index.zip").await;
    assert_eq!(reply.code, Some(Refusal::UnsupportedProvider));
    assert_eq!(
        f.provider
            .children_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );

    let bad = f.ask_sharing("../escape").await;
    assert_eq!(bad.code, Some(Refusal::InvalidRequest));
}

#[tokio::test]
async fn root_and_read_only_mounts_explain_restrictions_and_refuse_link_creation() {
    let f = SharingFixture::new("onedrive", AccessMode::ReadOnly).await;
    f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
    f.provider.urls.lock().unwrap().insert(
        ("drive".into(), "root".into()),
        "https://contoso-my.sharepoint.com/".into(),
    );
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "item-1".into(),
                    revision: Some("etag-item-1".into()),
                    kind: ShareTargetKind::File,
                },
                audiences: vec![ShareAudience::Organization, ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View, ShareAccess::Edit],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!Created"),
    );
    let f = f.mounted_read_only().await;

    let root = f.ask_sharing("").await;
    assert_eq!(
        root.url.as_deref(),
        Some("https://contoso-my.sharepoint.com/")
    );
    assert!(root.native.is_none());
    assert!(
        root.restriction
            .unwrap()
            .contains("specific file or folder")
    );

    let ro = f.ask_sharing("Report.docx").await;
    assert_eq!(
        ro.url.as_deref(),
        Some("https://contoso.sharepoint.com/sites/a/Report.docx")
    );
    assert!(ro.native.is_none());
    assert!(ro.restriction.unwrap().contains("Allow changes"));

    let create = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: ShareConfirmation {
                collection: "drive".into(),
                item_id: "item-1".into(),
                revision: Some("etag-item-1".into()),
                kind: ShareTargetKind::File,
            },
            audience: ShareAudience::Organization,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(create.code, Some(Refusal::WriteAccessRequired));
    assert!(f.provider.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn socket_advertises_sharing_verbs_and_enforces_confirmation_and_toctou_guards() {
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "item-1".into(),
                    revision: Some("etag-item-1".into()),
                    kind: ShareTargetKind::File,
                },
                audiences: vec![ShareAudience::Organization, ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View, ShareAccess::Edit],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!Created123"),
    );
    let f = f
        .mounted_writable(|journal, scope| {
            let mut pending = file(&uuid::Uuid::new_v4().to_string(), "root", "Draft.docx");
            pending.size = 0;
            pending.etag = None;
            journal
                .create_working(scope, pending, true, &b""[..])
                .unwrap();
        })
        .await;

    let socket = f.temp.path().join("run/control.sock");
    let stop = CancellationToken::new();
    let server = tokio::spawn(crate::serve_managed(
        f.temp.path().join("control.db"),
        socket.clone(),
        stop.clone(),
        f.manager.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(3), async {
        while !socket.exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let caps = crate::capabilities(&socket).await.unwrap();
    assert_eq!(caps.capabilities.get("item-sharing"), Some(&1));
    assert_eq!(caps.capabilities.get("create-share-link"), Some(&1));

    let inquiry = item_sharing(
        &socket,
        &ItemSharingRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
        },
    )
    .await
    .unwrap();
    let native = inquiry.native.unwrap();
    let expires = utc_date_after_days(SystemTime::now(), 7).unwrap();

    let pinned_server = inquiry.server.clone();
    let created = create_share_link(
        &socket,
        &CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: native.confirmation.clone(),
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: Some(expires),
        },
        pinned_server.as_deref(),
    )
    .await
    .unwrap();
    assert_eq!(created.as_str(), "https://1drv.ms/w/s!Created123");

    // Pending upload is refused before reaching the provider.
    assert_eq!(
        f.ask_sharing("Draft.docx").await.code,
        Some(Refusal::PendingUpload)
    );

    // Past date is refused with InvalidRequest.
    let bad_date = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: native.confirmation.clone(),
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: Some("2020-01-01".into()),
        })
        .await;
    assert_eq!(bad_date.code, Some(Refusal::InvalidRequest));

    // Local store metadata revision diverging before create-share-link -> ItemChanged!
    let mut newer = file("item-1", "root", "Report.docx");
    newer.etag = Some("etag-item-2".into());
    f.list("drive", "root", &[newer]);
    let diverged = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: native.confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(diverged.code, Some(Refusal::ItemChanged));

    // Unknown extra field rejected by deny_unknown_fields.
    let mut stream = tokio::net::UnixStream::connect(&socket).await.unwrap();
    stream
        .write_all(b"item-sharing {\"selection\":{},\"path\":\"a\",\"extra\":1}\n")
        .await
        .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();
    let parsed: ItemSharingReply = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed.code, Some(Refusal::InvalidRequest));

    stop.cancel();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn google_generated_export_paths_share_the_source_document_without_cold_exports() {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(b"doc_1-A"));
    let export = format!("cirrove_export_docx_{digest}");
    let format = "cirrove_format_docx_doc_1-A";

    let f = SharingFixture::new("googledrive", AccessMode::ReadWrite).await;
    f.provider
        .refresh_packages
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut doc = folder("doc_1-A", "root", "Plan.gdoc");
    doc.package = true;
    doc.etag = Some("google-version:9".into());
    doc.content_version = Some("google-native-document:9".into());
    let mut docx = folder(format, "doc_1-A", "DOCX");
    docx.package = true;
    docx.etag = None;
    docx.content_version = Some("google-format-docx:9".into());
    let mut exported = file(&export, format, "Document.docx");
    exported.etag = None;
    let body_digest = hex::encode(Sha256::digest(b"exported-docx-v9"));
    exported.content_version = Some(format!("google-export-docx:9:{body_digest}"));
    f.list("drive", "root", &[doc]);
    f.list("drive", "doc_1-A", &[docx]);
    f.list("drive", format, &[exported]);
    f.set_sharing(
        "drive",
        "doc_1-A",
        ProviderSharingInquiry {
            item_name: "Plan".into(),
            url: Some("https://docs.google.com/document/d/doc_1-A/edit".into()),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "doc_1-A".into(),
                    revision: Some("9".into()),
                    kind: ShareTargetKind::Package,
                },
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View, ShareAccess::Edit],
                supports_expiration: false,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://docs.google.com/document/d/doc_1-A/edit"),
    );
    let f = f.mounted_writable(|_, _| {}).await;

    let inquiry = f.ask_sharing("Plan.gdoc/DOCX/Document.docx").await;
    let native = inquiry.native.unwrap();
    assert_eq!(native.confirmation.item_id, "doc_1-A");
    assert_eq!(native.confirmation.kind, ShareTargetKind::Package);

    let created = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Plan.gdoc/DOCX/Document.docx".into(),
            confirmation: native.confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::Edit,
            expires_on: None,
        })
        .await;
    assert_eq!(
        created.url.as_deref(),
        Some("https://docs.google.com/document/d/doc_1-A/edit")
    );
    assert_eq!(
        f.provider
            .children_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "sharing must never trigger cold package export"
    );
}

#[tokio::test]
async fn untrusted_urls_dirty_files_and_mount_swaps_are_caught_safely() {
    // 1. Untrusted URL never leaks to client on either verb.
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://evil.example.test/secret-token".into()),
            native: None,
            restriction: None,
            restriction_code: None,
        },
        None,
    );
    let f = f.mounted_writable(|_, _| {}).await;
    let bad = f.ask_sharing("Report.docx").await;
    assert_eq!(bad.code, Some(Refusal::UntrustedUrl));
    assert!(
        !serde_json::to_string(&bad)
            .unwrap()
            .contains("secret-token")
    );

    // 2. Valid inquiry, untrusted created link -> UntrustedUrl without leaking.
    let confirmation = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("etag-item-1".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://evil.example.test/secret-share-link"),
    );
    let bad_created = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: confirmation.clone(),
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(bad_created.code, Some(Refusal::Uncertain));
    assert!(
        !serde_json::to_string(&bad_created)
            .unwrap()
            .contains("secret-share-link")
    );

    // 3. Unsealed dirty working bytes on an existing remote file -> PendingUpload!
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!Valid"),
    );
    {
        let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
        let wf = journal
            .create_working(
                f.scope(),
                file("item-1", "root", "Report.docx"),
                false,
                &b"hello"[..],
            )
            .unwrap();
        journal.write_working(wf.id, 0, b"edited").unwrap();
    }
    let dirty_refusal = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(dirty_refusal.code, Some(Refusal::PendingUpload));
}

#[tokio::test]
async fn pre_post_fence_blocks_post_on_mount_swap_dirty_or_open_write_rename_and_mode_withdrawal() {
    let make_fixture = || async {
        let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
        f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
        let confirmation = ShareConfirmation {
            collection: "drive".into(),
            item_id: "item-1".into(),
            revision: Some("etag-item-1".into()),
            kind: ShareTargetKind::File,
        };
        f.set_sharing(
            "drive",
            "item-1",
            ProviderSharingInquiry {
                item_name: "Report.docx".into(),
                url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
                native: Some(NativeSharingOptions {
                    confirmation: confirmation.clone(),
                    audiences: vec![ShareAudience::Anyone],
                    access_levels: vec![ShareAccess::View],
                    supports_expiration: true,
                    expiration_required: false,
                    max_expiration_days: None,
                }),
                restriction: None,
                restriction_code: None,
            },
            Some("https://1drv.ms/w/s!ShouldNeverDispatch"),
        );
        let f = f.mounted_writable(|_, _| {}).await;
        (f, confirmation)
    };

    // (a) Real mount/engine swap during Phase 1 prepare_share_link -> MountChanged, 0 POSTs!
    {
        let (f, confirmation) = make_fixture().await;
        let gate = Arc::new(tokio::sync::Notify::new());
        *f.provider.prepare_release.lock().unwrap() = Some(gate.clone());
        let manager = f.manager.clone().unwrap();
        let req = CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        let task = tokio::spawn({
            let manager = manager.clone();
            async move {
                handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager))
                    .await
            }
        });
        f.provider.prepare_entered.notified().await;
        let replacement_engine = Engine::new(
            f.engine.account.clone(),
            f.provider.clone(),
            f.temp.path().join("state-swapped"),
        )
        .await
        .unwrap();
        manager.replace_test_mount(replacement_engine, None).await;
        gate.notify_one();
        let reply = task.await.unwrap();
        assert_eq!(reply.code, Some(Refusal::MountChanged));
        assert!(
            f.provider.created.lock().unwrap().is_empty(),
            "mount swap during prepare_share_link must dispatch zero POSTs"
        );
    }

    // (b1) Dirty local edit during Phase 1 prepare_share_link -> PendingUpload, 0 POSTs!
    {
        let (f, confirmation) = make_fixture().await;
        let gate = Arc::new(tokio::sync::Notify::new());
        *f.provider.prepare_release.lock().unwrap() = Some(gate.clone());
        let manager = f.manager.clone().unwrap();
        let req = CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        let task = tokio::spawn({
            let manager = manager.clone();
            async move {
                handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager))
                    .await
            }
        });
        f.provider.prepare_entered.notified().await;
        {
            let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
            let wf = journal
                .create_working(
                    f.scope(),
                    file("item-1", "root", "Report.docx"),
                    false,
                    &b"hello"[..],
                )
                .unwrap();
            journal.write_working(wf.id, 0, b"dirty-race").unwrap();
        }
        gate.notify_one();
        let reply = task.await.unwrap();
        assert_eq!(reply.code, Some(Refusal::PendingUpload));
        assert!(
            f.provider.created.lock().unwrap().is_empty(),
            "dirty local edit during prepare_share_link must dispatch zero POSTs"
        );
    }

    // (b2) Open writable file handle (before any bytes written) during Phase 1 -> PendingUpload, 0 POSTs!
    {
        let (f, confirmation) = make_fixture().await;
        let gate = Arc::new(tokio::sync::Notify::new());
        *f.provider.prepare_release.lock().unwrap() = Some(gate.clone());
        let manager = f.manager.clone().unwrap();
        let req = CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        let task = tokio::spawn({
            let manager = manager.clone();
            async move {
                handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager))
                    .await
            }
        });
        f.provider.prepare_entered.notified().await;
        let _open_writable = f
            .writer
            .as_ref()
            .unwrap()
            .register_test_open_handle(file("item-1", "root", "Report.docx"), libc::O_RDWR)
            .await;
        gate.notify_one();
        let reply = task.await.unwrap();
        assert_eq!(reply.code, Some(Refusal::PendingUpload));
        assert!(
            f.provider.created.lock().unwrap().is_empty(),
            "open writable handle during prepare_share_link must dispatch zero POSTs"
        );
    }

    // (c) Path reassignment / replacement during Phase 1 -> ItemChanged, 0 POSTs!
    {
        let (f, confirmation) = make_fixture().await;
        let gate = Arc::new(tokio::sync::Notify::new());
        *f.provider.prepare_release.lock().unwrap() = Some(gate.clone());
        let manager = f.manager.clone().unwrap();
        let req = CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        let task = tokio::spawn({
            let manager = manager.clone();
            async move {
                handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager))
                    .await
            }
        });
        f.provider.prepare_entered.notified().await;
        f.list("drive", "root", &[file("item-2", "root", "Report.docx")]);
        gate.notify_one();
        let reply = task.await.unwrap();
        assert_eq!(reply.code, Some(Refusal::ItemChanged));
        assert!(
            f.provider.created.lock().unwrap().is_empty(),
            "path reassignment during prepare_share_link must dispatch zero POSTs"
        );
    }

    // (d) Write-mode withdrawal during Phase 1 -> WriteAccessRequired, 0 POSTs!
    {
        let (f, confirmation) = make_fixture().await;
        let gate = Arc::new(tokio::sync::Notify::new());
        *f.provider.prepare_release.lock().unwrap() = Some(gate.clone());
        let manager = f.manager.clone().unwrap();
        let req = CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        let task = tokio::spawn({
            let manager = manager.clone();
            async move {
                handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager))
                    .await
            }
        });
        f.provider.prepare_entered.notified().await;
        manager.replace_test_mount(f.engine.clone(), None).await;
        gate.notify_one();
        let reply = task.await.unwrap();
        assert_eq!(reply.code, Some(Refusal::WriteAccessRequired));
        assert!(
            f.provider.created.lock().unwrap().is_empty(),
            "write-mode withdrawal during prepare_share_link must dispatch zero POSTs"
        );
    }
}

#[tokio::test]
async fn cached_google_export_child_rejects_stale_source_version() {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(b"doc_1-A"));
    let export = format!("cirrove_export_docx_{digest}");
    let format = "cirrove_format_docx_doc_1-A";

    let f = SharingFixture::new("googledrive", AccessMode::ReadWrite).await;
    let mut doc = folder("doc_1-A", "root", "Plan.gdoc");
    doc.package = true;
    doc.etag = Some("google-version:7".into());
    doc.content_version = Some("google-native-document:7".into());
    let mut docx = folder(format, "doc_1-A", "DOCX");
    docx.package = true;
    docx.etag = None;
    docx.content_version = Some("google-format-docx:7".into());
    let mut exported = file(&export, format, "Document.docx");
    exported.etag = None;
    let body_digest = hex::encode(Sha256::digest(b"exported-docx-v7"));
    exported.content_version = Some(format!("google-export-docx:7:{body_digest}"));
    f.list("drive", "root", &[doc]);
    f.list("drive", "doc_1-A", &[docx]);
    f.list("drive", format, &[exported]);
    f.set_sharing(
        "drive",
        "doc_1-A",
        ProviderSharingInquiry {
            item_name: "Plan".into(),
            url: Some("https://docs.google.com/document/d/doc_1-A/edit".into()),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "doc_1-A".into(),
                    revision: Some("8".into()),
                    kind: ShareTargetKind::Package,
                },
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View, ShareAccess::Edit],
                supports_expiration: false,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://docs.google.com/document/d/doc_1-A/edit"),
    );
    let f = f.mounted_writable(|_, _| {}).await;

    let reply = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Plan.gdoc/DOCX/Document.docx".into(),
            confirmation: ShareConfirmation {
                collection: "drive".into(),
                item_id: "doc_1-A".into(),
                revision: Some("8".into()),
                kind: ShareTargetKind::Package,
            },
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(reply.code, Some(Refusal::ItemChanged));
    assert!(f.provider.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn post_dispatch_timeout_returns_uncertain_instead_of_unavailable() {
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
    let confirmation = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("etag-item-1".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!TimedOut"),
    );
    let f = f.mounted_writable(|_, _| {}).await;
    let hold_post = Arc::new(tokio::sync::Notify::new());
    *f.provider.dispatch_release.lock().unwrap() = Some(hold_post.clone());

    let reply = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    hold_post.notify_waiters();
    assert_eq!(reply.code, Some(Refusal::Uncertain));
}

#[tokio::test]
async fn client_refuses_oversized_requests_and_swapped_create_server_origins() {
    let temp = tempfile::tempdir().unwrap();
    let socket = temp.path().join("control.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();

    // 1. Oversized request (> 8192 bytes) must be rejected client-side before hitting socket EOF!
    let huge_path = "a".repeat(8200);
    let oversized_err = item_sharing(
        &socket,
        &ItemSharingRequest {
            selection: SelectedMountRequest {
                label: "work".into(),
                account: "acc".into(),
                provider: "onedrive".into(),
                drive: "d".into(),
                root: "r".into(),
                mount: PathBuf::from("/m"),
            },
            path: huge_path,
        },
    )
    .await
    .unwrap_err();
    assert!(
        oversized_err.to_string().contains("too long"),
        "expected oversized request error, got: {oversized_err}"
    );

    // 2. Swapped server origin in create-share-link reply must be rejected!
    let server_task = tokio::spawn(async move {
        for expected_verb in ["capabilities", "create-share-link"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).await.unwrap();
            let line = std::str::from_utf8(&buf[..n]).unwrap();
            assert!(line.starts_with(expected_verb), "got {line}");
            let reply = if expected_verb == "capabilities" {
                serde_json::json!({"capabilities": {"item-sharing": 1, "create-share-link": 1}})
            } else {
                serde_json::json!({
                    "url": "https://evil.example.test/nextcloud/s/AbCd123",
                    "server": "https://evil.example.test/nextcloud/"
                })
            };
            stream
                .write_all(reply.to_string().as_bytes())
                .await
                .unwrap();
        }
    });

    let swapped_err = create_share_link(
        &socket,
        &CreateShareLinkRequest {
            selection: SelectedMountRequest {
                label: "nc".into(),
                account: "acc".into(),
                provider: "nextcloud".into(),
                drive: "nc".into(),
                root: "root".into(),
                mount: PathBuf::from("/m"),
            },
            path: "Report.pdf".into(),
            confirmation: ShareConfirmation {
                collection: "nc".into(),
                item_id: "42".into(),
                revision: Some("\"etag\"".into()),
                kind: ShareTargetKind::File,
            },
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        },
        Some(SERVER),
    )
    .await
    .unwrap_err();
    assert!(
        swapped_err
            .to_string()
            .contains("could not confirm whether the sharing link was created"),
        "swapped server origin on create-share-link must warn of uncertainty, got: {swapped_err}"
    );
    server_task.await.unwrap();
}

#[tokio::test]
async fn auth_401_on_post_re_runs_pre_post_fence_before_single_retry() {
    let confirmation = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("etag-item-1".into()),
        kind: ShareTargetKind::File,
    };

    // Case A: First POST returns Authentication (401); during retry's Phase 1, a local dirty write
    // occurs -> fence blocks the retry so ZERO successful POSTs occur and PendingUpload is returned!
    {
        let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
        f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
        f.set_sharing(
            "drive",
            "item-1",
            ProviderSharingInquiry {
                item_name: "Report.docx".into(),
                url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
                native: Some(NativeSharingOptions {
                    confirmation: confirmation.clone(),
                    audiences: vec![ShareAudience::Anyone],
                    access_levels: vec![ShareAccess::View],
                    supports_expiration: true,
                    expiration_required: false,
                    max_expiration_days: None,
                }),
                restriction: None,
                restriction_code: None,
            },
            Some("https://1drv.ms/w/s!AfterRefresh"),
        );
        let f = f.mounted_writable(|_, _| {}).await;
        f.provider
            .fail_next_dispatch_auth
            .store(true, std::sync::atomic::Ordering::SeqCst);

        let hold_dispatch = Arc::new(tokio::sync::Notify::new());
        *f.provider.dispatch_release.lock().unwrap() = Some(hold_dispatch.clone());
        let manager = f.manager.clone().unwrap();
        let req = CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: confirmation.clone(),
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        let task = tokio::spawn({
            let manager = manager.clone();
            async move {
                handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager))
                    .await
            }
        });
        // Consume attempt 0's Phase 1 notification, wait for attempt 0's Phase 2 dispatch,
        // then arm a pause for attempt 1's Phase 1!
        f.provider.prepare_entered.notified().await;
        f.provider.dispatch_entered.notified().await;
        let retry_prepare_gate = Arc::new(tokio::sync::Notify::new());
        *f.provider.prepare_release.lock().unwrap() = Some(retry_prepare_gate.clone());
        *f.provider.dispatch_release.lock().unwrap() = None;
        hold_dispatch.notify_one();

        // Wait for attempt 1 to enter Phase 1 (credential refresh + remote recheck):
        tokio::time::timeout(
            Duration::from_secs(2),
            f.provider.prepare_entered.notified(),
        )
        .await
        .expect("Manager::create_share_link must retry Phase 1 after Phase 2 401");
        {
            let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
            let wf = journal
                .create_working(
                    f.scope(),
                    file("item-1", "root", "Report.docx"),
                    false,
                    &b"hello"[..],
                )
                .unwrap();
            journal
                .write_working(wf.id, 0, b"edited-during-401-refresh")
                .unwrap();
        }
        retry_prepare_gate.notify_one();
        let reply = task.await.unwrap();
        assert_eq!(reply.code, Some(Refusal::PendingUpload));
        assert!(
            f.provider.created.lock().unwrap().is_empty(),
            "dirty write during 401 refresh must block the retry POST"
        );
    }

    // Case B: Unmodified item recovers cleanly on the single re-fenced retry after 401.
    {
        let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
        f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
        f.set_sharing(
            "drive",
            "item-1",
            ProviderSharingInquiry {
                item_name: "Report.docx".into(),
                url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
                native: Some(NativeSharingOptions {
                    confirmation: confirmation.clone(),
                    audiences: vec![ShareAudience::Anyone],
                    access_levels: vec![ShareAccess::View],
                    supports_expiration: true,
                    expiration_required: false,
                    max_expiration_days: None,
                }),
                restriction: None,
                restriction_code: None,
            },
            Some("https://1drv.ms/w/s!RecoveredAfter401"),
        );
        let f = f.mounted_writable(|_, _| {}).await;
        f.provider
            .fail_next_dispatch_auth
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let hold_dispatch = Arc::new(tokio::sync::Notify::new());
        *f.provider.dispatch_release.lock().unwrap() = Some(hold_dispatch.clone());
        let manager = f.manager.clone().unwrap();
        let req = CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        };
        let task = tokio::spawn({
            let manager = manager.clone();
            async move {
                handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager))
                    .await
            }
        });
        f.provider.prepare_entered.notified().await;
        f.provider.dispatch_entered.notified().await;
        let retry_prepare_gate = Arc::new(tokio::sync::Notify::new());
        *f.provider.prepare_release.lock().unwrap() = Some(retry_prepare_gate.clone());
        *f.provider.dispatch_release.lock().unwrap() = None;
        hold_dispatch.notify_one();

        tokio::time::timeout(
            Duration::from_secs(2),
            f.provider.prepare_entered.notified(),
        )
        .await
        .expect("Manager::create_share_link must retry Phase 1 after Phase 2 401");
        retry_prepare_gate.notify_one();
        let reply = task.await.unwrap();
        assert_eq!(reply.code, None);
        assert_eq!(
            reply.url.as_deref(),
            Some("https://1drv.ms/w/s!RecoveredAfter401")
        );
        assert_eq!(f.provider.created.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn edit_lease_blocks_before_stream_registration_while_readonly_lease_allows_sharing() {
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    let item_node = file("item-1", "root", "Report.docx");
    f.list("drive", "root", std::slice::from_ref(&item_node));
    let confirmation = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("etag-item-1".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!ReadOnlyViewerOk"),
    );
    let f = f.mounted_writable(|_, _| {}).await;
    let writer = f.writer.as_ref().unwrap();
    let req = CreateShareLinkRequest {
        selection: f.selection(),
        path: "Report.docx".into(),
        confirmation,
        audience: ShareAudience::Anyone,
        access: ShareAccess::View,
        expires_on: None,
    };

    // 1. Clean file held open O_RDONLY with a real handoff FileLease MUST succeed!
    let ro_handle = writer
        .register_test_open_handle(item_node.clone(), libc::O_RDONLY)
        .await;
    let ok_reply = f.create_link(&req).await;
    assert_eq!(
        ok_reply.code, None,
        "clean file held open O_RDONLY must not be rejected as PendingUpload: {ok_reply:?}"
    );
    assert_eq!(f.provider.created.lock().unwrap().len(), 1);
    drop(ro_handle);
    f.provider.created.lock().unwrap().clear();

    // 2a. Writable OPEN / pathname truncate paused INSIDE edit_lease (while check_right awaits
    // access_metadata, before lease() or register_open!) MUST block with PendingUpload!
    let access_gate = Arc::new(tokio::sync::Notify::new());
    *f.provider.access_release.lock().unwrap() = Some(access_gate.clone());
    let pending_edit_lease = tokio::spawn({
        let writer = writer.clone();
        let item_node = item_node.clone();
        async move { writer.acquire_test_edit_lease(item_node).await }
    });
    f.provider.access_entered.notified().await;
    let blocked_during_check_right = f.create_link(&req).await;
    assert_eq!(
        blocked_during_check_right.code,
        Some(Refusal::PendingUpload),
        "in-flight edit_lease awaiting check_right must return PendingUpload"
    );
    assert!(f.provider.created.lock().unwrap().is_empty());
    *f.provider.access_release.lock().unwrap() = None;
    access_gate.notify_one();

    // 2b. Standalone edit_lease (after edit_lease returns, before OpenFile stream registration /
    // during pathname truncate) MUST block create_share_link with PendingUpload and zero POSTs!
    let edit_lease = pending_edit_lease.await.unwrap();
    let blocked_pre_stream = f.create_link(&req).await;
    assert_eq!(
        blocked_pre_stream.code,
        Some(Refusal::PendingUpload),
        "in-flight edit_lease before stream registration must return PendingUpload"
    );
    assert!(f.provider.created.lock().unwrap().is_empty());
    drop(edit_lease);

    // 3. O_WRONLY and O_RDWR registered handles MUST block with PendingUpload and zero POSTs!
    for flags in [libc::O_WRONLY, libc::O_RDWR] {
        let wr_handle = writer
            .register_test_open_handle(item_node.clone(), flags)
            .await;
        let blocked = f.create_link(&req).await;
        assert_eq!(blocked.code, Some(Refusal::PendingUpload));
        assert!(f.provider.created.lock().unwrap().is_empty());
        drop(wr_handle);
    }
}

#[tokio::test]
async fn post_dispatch_mount_swap_and_oversized_url_return_uncertain() {
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
    let confirmation = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("etag-item-1".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!CreatedBeforeSwap"),
    );
    let f = f.mounted_writable(|_, _| {}).await;
    let hold_dispatch = Arc::new(tokio::sync::Notify::new());
    *f.provider.dispatch_release.lock().unwrap() = Some(hold_dispatch.clone());

    let manager = f.manager.clone().unwrap();
    let req = CreateShareLinkRequest {
        selection: f.selection(),
        path: "Report.docx".into(),
        confirmation,
        audience: ShareAudience::Anyone,
        access: ShareAccess::View,
        expires_on: None,
    };
    let task = tokio::spawn({
        let manager = manager.clone();
        async move {
            handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager)).await
        }
    });
    f.provider.dispatch_entered.notified().await;
    let replacement_engine = Engine::new(
        f.engine.account.clone(),
        f.provider.clone(),
        f.temp.path().join("state-after-post"),
    )
    .await
    .unwrap();
    manager.replace_test_mount(replacement_engine, None).await;
    hold_dispatch.notify_one();

    let reply = task.await.unwrap();
    assert_eq!(
        reply.code,
        Some(Refusal::Uncertain),
        "post-POST mount swap must return Uncertain because the remote grant was already created"
    );
    assert!(reply.url.is_none());
}

#[tokio::test]
async fn client_surfaces_uncertainty_on_dropped_create_reply_but_not_pre_connect_failure() {
    let temp = tempfile::tempdir().unwrap();
    let req = CreateShareLinkRequest {
        selection: SelectedMountRequest {
            label: "work".into(),
            account: "acc".into(),
            provider: "onedrive".into(),
            drive: "d".into(),
            root: "r".into(),
            mount: PathBuf::from("/m"),
        },
        path: "Report.docx".into(),
        confirmation: ShareConfirmation {
            collection: "d".into(),
            item_id: "item-1".into(),
            revision: Some("\"etag\"".into()),
            kind: ShareTargetKind::File,
        },
        audience: ShareAudience::Anyone,
        access: ShareAccess::View,
        expires_on: None,
    };

    // 1. Pre-connect failure (missing socket): zero bytes sent -> NOT uncertain.
    let missing_err = create_share_link(&temp.path().join("missing.sock"), &req, None)
        .await
        .unwrap_err();
    assert!(
        missing_err.to_string().contains("not reachable"),
        "pre-connect failure must report unreachable, got: {missing_err}"
    );
    assert!(
        !missing_err
            .to_string()
            .contains("could not confirm whether the sharing link was created")
    );

    // 2. Socket accepts capabilities, then reads create-share-link and closes without replying -> Uncertain!
    let socket = temp.path().join("drop.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        for expected in ["capabilities", "create-share-link"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).await.unwrap();
            let line = std::str::from_utf8(&buf[..n]).unwrap();
            assert!(line.starts_with(expected), "got {line}");
            if expected == "capabilities" {
                stream
                    .write_all(br#"{"capabilities":{"item-sharing":1,"create-share-link":1}}"#)
                    .await
                    .unwrap();
            }
            // For create-share-link, drop stream without writing any reply!
        }
    });
    let dropped_err = create_share_link(&socket, &req, None).await.unwrap_err();
    assert!(
        dropped_err
            .to_string()
            .contains("could not confirm whether the sharing link was created"),
        "post-send EOF on create-share-link must surface uncertainty, got: {dropped_err}"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn create_share_link_and_restart_quiescence_are_mutually_exclusive() {
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
    let confirmation = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("etag-item-1".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!Quiesced"),
    );
    let f = f.mounted_writable(|_, _| {}).await;
    let manager = f.manager.clone().unwrap();
    let req = CreateShareLinkRequest {
        selection: f.selection(),
        path: "Report.docx".into(),
        confirmation,
        audience: ShareAudience::Anyone,
        access: ShareAccess::View,
        expires_on: None,
    };

    // (a) While create_share_link is in flight, quiesce_for_restart must refuse to quiesce!
    let prep_gate = Arc::new(tokio::sync::Notify::new());
    *f.provider.prepare_release.lock().unwrap() = Some(prep_gate.clone());
    let inflight = tokio::spawn({
        let manager = manager.clone();
        let req = req.clone();
        async move {
            handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager)).await
        }
    });
    f.provider.prepare_entered.notified().await;
    let during_share = manager.quiesce_for_restart(Duration::from_secs(30)).await;
    assert!(
        !during_share.quiesced,
        "quiesce_for_restart must not quiesce while create_share_link is in flight"
    );
    *f.provider.prepare_release.lock().unwrap() = None;
    prep_gate.notify_one();
    let completed = inflight.await.unwrap();
    assert_eq!(completed.code, None);
    assert_eq!(f.provider.created.lock().unwrap().len(), 1);

    // (b) Once quiesce_for_restart holds an active restart lease, create_share_link must be
    // rejected immediately with Refusal::Unavailable and dispatch zero POSTs!
    let fenced = manager.quiesce_for_restart(Duration::from_secs(30)).await;
    assert!(fenced.quiesced);
    let blocked =
        handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager)).await;
    assert_eq!(
        blocked.code,
        Some(Refusal::Unavailable),
        "active restart lease must reject create_share_link with Unavailable"
    );
    assert_eq!(f.provider.created.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn cached_google_export_and_format_nodes_require_present_matching_versions() {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(b"doc_1-A"));
    let body_digest = hex::encode(Sha256::digest(b"exported-docx-body"));
    let export = format!("cirrove_export_docx_{digest}");
    let format = "cirrove_format_docx_doc_1-A";
    let link_id = format!("cirrove_native_link_{digest}");
    let valid_exp_cv = format!("google-export-docx:9:{body_digest}");
    let stale_exp_cv = format!("google-export-docx:8:{body_digest}");

    // Case 1: Missing content_version on cached export child must be rejected with ItemChanged!
    // Case 2: Stale export child ("8") while format & package are "9" -> ItemChanged!
    // Case 3: Stale format folder ("8") while export & package are "9" -> ItemChanged!
    // Case 4: Native .url browser link ("google-native-link:v1") checks enclosing package version!
    for (label, pkg_ver, fmt_ver, exp_cv, path, expected_code) in [
        (
            "missing-export-version",
            "9",
            "9",
            None,
            "Plan.gdoc/DOCX/Document.docx",
            Some(Refusal::ItemChanged),
        ),
        (
            "stale-export-version",
            "9",
            "9",
            Some(stale_exp_cv.as_str()),
            "Plan.gdoc/DOCX/Document.docx",
            Some(Refusal::ItemChanged),
        ),
        (
            "stale-format-version",
            "9",
            "8",
            Some(valid_exp_cv.as_str()),
            "Plan.gdoc/DOCX/Document.docx",
            Some(Refusal::ItemChanged),
        ),
        (
            "stale-package-on-url-link",
            "8",
            "9",
            Some(valid_exp_cv.as_str()),
            "Plan.gdoc/Open in Google Docs.url",
            Some(Refusal::ItemChanged),
        ),
        (
            "valid-url-link",
            "9",
            "9",
            Some(valid_exp_cv.as_str()),
            "Plan.gdoc/Open in Google Docs.url",
            None,
        ),
    ] {
        let f = SharingFixture::new("googledrive", AccessMode::ReadWrite).await;
        let mut doc = folder("doc_1-A", "root", "Plan.gdoc");
        doc.package = true;
        doc.etag = Some(format!("google-version:{pkg_ver}"));
        doc.content_version = Some(format!("google-native-document:{pkg_ver}"));
        let mut docx = folder(format, "doc_1-A", "DOCX");
        docx.package = true;
        docx.etag = None;
        docx.content_version = Some(format!("google-format-docx:{fmt_ver}"));
        let mut exported = file(&export, format, "Document.docx");
        exported.etag = None;
        exported.content_version = exp_cv.map(str::to_owned);
        let mut url_link = file(&link_id, "doc_1-A", "Open in Google Docs.url");
        url_link.etag = None;
        url_link.content_version = Some("google-native-link:v1".into());
        f.list("drive", "root", &[doc]);
        f.list("drive", "doc_1-A", &[docx, url_link]);
        f.list("drive", format, &[exported]);
        f.set_sharing(
            "drive",
            "doc_1-A",
            ProviderSharingInquiry {
                item_name: "Plan".into(),
                url: Some("https://docs.google.com/document/d/doc_1-A/edit".into()),
                native: Some(NativeSharingOptions {
                    confirmation: ShareConfirmation {
                        collection: "drive".into(),
                        item_id: "doc_1-A".into(),
                        revision: Some("9".into()),
                        kind: ShareTargetKind::Package,
                    },
                    audiences: vec![ShareAudience::Anyone],
                    access_levels: vec![ShareAccess::View],
                    supports_expiration: false,
                    expiration_required: false,
                    max_expiration_days: None,
                }),
                restriction: None,
                restriction_code: None,
            },
            Some("https://docs.google.com/document/d/doc_1-A/edit"),
        );
        let f = f.mounted_writable(|_, _| {}).await;
        let reply = f
            .create_link(&CreateShareLinkRequest {
                selection: f.selection(),
                path: path.into(),
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "doc_1-A".into(),
                    revision: Some("9".into()),
                    kind: ShareTargetKind::Package,
                },
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            })
            .await;
        assert_eq!(reply.code, expected_code, "case {label} failed: {reply:?}");
    }
}

#[tokio::test]
async fn acknowledged_save_with_readonly_viewer_lease_uses_confirmed_remote_revision() {
    for (provider, old_etag, old_cv, new_etag, new_cv, old_rev, new_rev, page_url, share_url) in [
        (
            "onedrive",
            Some("etag-A"),
            None,
            Some("etag-B"),
            None,
            "etag-A",
            "etag-B",
            "https://contoso.sharepoint.com/sites/a/Report.docx",
            "https://1drv.ms/w/s!AckViewerOk",
        ),
        (
            "googledrive",
            Some("google-version:10"),
            Some("google-revision:rev-10"),
            Some("google-version:11"),
            Some("google-revision:rev-11"),
            "10",
            "11",
            "https://drive.google.com/file/d/item-1/view",
            "https://drive.google.com/file/d/item-1/view",
        ),
    ] {
        let f = SharingFixture::new(provider, AccessMode::ReadWrite).await;
        let mut initial = file("item-1", "root", "Report.docx");
        initial.etag = old_etag.map(str::to_owned);
        initial.content_version = old_cv.map(str::to_owned);
        f.list("drive", "root", std::slice::from_ref(&initial));

        let confirmed_b = ShareConfirmation {
            collection: "drive".into(),
            item_id: "item-1".into(),
            revision: Some(new_rev.into()),
            kind: ShareTargetKind::File,
        };
        f.set_sharing(
            "drive",
            "item-1",
            ProviderSharingInquiry {
                item_name: "Report.docx".into(),
                url: Some(page_url.into()),
                native: Some(NativeSharingOptions {
                    confirmation: confirmed_b.clone(),
                    audiences: vec![ShareAudience::Anyone],
                    access_levels: vec![ShareAccess::View],
                    supports_expiration: false,
                    expiration_required: false,
                    max_expiration_days: None,
                }),
                restriction: None,
                restriction_code: None,
            },
            Some(share_url),
        );
        let f = f.mounted_writable(|_, _| {}).await;
        let writer = f.writer.as_ref().unwrap();

        // Hold a read-only O_RDONLY viewer handle with a real handoff FileLease so
        // handoff retirement of the working file is deferred after upload acknowledgement.
        let _ro_viewer = writer
            .register_test_open_handle(initial.clone(), libc::O_RDONLY)
            .await;

        {
            let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
            let wf = journal
                .create_working(f.scope(), initial.clone(), false, &b"hello"[..])
                .unwrap();
            journal.write_working(wf.id, 0, b"updated-bytes").unwrap();
            let sealed = journal.seal_working(wf.id).unwrap().unwrap();
            let claimed = journal.claim_next().unwrap().unwrap();
            assert_eq!(claimed.id, sealed.id);
            let mut remote_b = initial.clone();
            remote_b.size = 13;
            remote_b.etag = new_etag.map(str::to_owned);
            remote_b.content_version = new_cv.map(str::to_owned);
            journal
                .acknowledge(claimed.id, claimed.attempt.unwrap(), remote_b)
                .unwrap();
        }

        let inquiry = f.ask_sharing("Report.docx").await;
        assert_eq!(
            inquiry.code, None,
            "{provider}: item_sharing failed: {inquiry:?}"
        );
        assert_eq!(
            inquiry
                .native
                .as_ref()
                .and_then(|n| n.confirmation.revision.as_deref()),
            Some(new_rev)
        );

        // Stale revision A must be rejected before reaching Phase 2 POST.
        let stale = f
            .create_link(&CreateShareLinkRequest {
                selection: f.selection(),
                path: "Report.docx".into(),
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "item-1".into(),
                    revision: Some(old_rev.into()),
                    kind: ShareTargetKind::File,
                },
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            })
            .await;
        assert_eq!(
            stale.code,
            Some(Refusal::ItemChanged),
            "{provider}: stale revision {old_rev} must be rejected: {stale:?}"
        );
        assert!(f.provider.created.lock().unwrap().is_empty());

        // Confirmed remote revision B must succeed even while O_RDONLY viewer holds handoff lease!
        let created = f
            .create_link(&CreateShareLinkRequest {
                selection: f.selection(),
                path: "Report.docx".into(),
                confirmation: confirmed_b,
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            })
            .await;
        assert_eq!(
            created.code, None,
            "{provider}: clean acknowledged revision {new_rev} with O_RDONLY viewer must succeed: {created:?}"
        );
        assert_eq!(created.url.as_deref(), Some(share_url));
    }
}

#[tokio::test]
async fn google_representation_syntax_requires_exact_format_and_etag_content_version_agreement() {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(b"doc_1-A"));
    let wrong_source_digest = hex::encode(Sha256::digest(b"other_doc"));
    let body_digest = hex::encode(Sha256::digest(b"exported-docx-v9"));
    let export = format!("cirrove_export_docx_{digest}");
    let wrong_export = format!("cirrove_export_docx_{wrong_source_digest}");
    let format = "cirrove_format_docx_doc_1-A";
    let valid_link = format!("cirrove_native_link_{digest}");
    let wrong_link = format!("cirrove_native_link_{wrong_source_digest}");
    let valid_exp_cv = format!("google-export-docx:9:{body_digest}");
    let wrong_fmt_exp_cv = format!("google-export-xlsx:9:{body_digest}");
    let stale_exp_cv = format!("google-export-docx:8:{body_digest}");

    for (label, pkg_etag, pkg_cv, fmt_etag, fmt_cv, exp_id, exp_etag, exp_cv, lnk_id, path) in [
        (
            "package-conflicting-etag-vs-content-version",
            Some("google-version:9"),
            Some("google-native-document:8"),
            None,
            Some("google-format-docx:9"),
            export.as_str(),
            None,
            Some(valid_exp_cv.as_str()),
            valid_link.as_str(),
            "Plan.gdoc",
        ),
        (
            "package-malformed-native-prefix",
            Some("google-version:9"),
            Some("google-native-bogus:9"),
            None,
            Some("google-format-docx:9"),
            export.as_str(),
            None,
            Some(valid_exp_cv.as_str()),
            valid_link.as_str(),
            "Plan.gdoc",
        ),
        (
            "export-wrong-format-prefix",
            Some("google-version:9"),
            Some("google-native-document:9"),
            None,
            Some("google-format-docx:9"),
            export.as_str(),
            None,
            Some(wrong_fmt_exp_cv.as_str()),
            valid_link.as_str(),
            "Plan.gdoc/DOCX/Document.docx",
        ),
        (
            "export-short-non-sha256-digest",
            Some("google-version:9"),
            Some("google-native-document:9"),
            None,
            Some("google-format-docx:9"),
            export.as_str(),
            None,
            Some("google-export-docx:9:deadbeef"),
            valid_link.as_str(),
            "Plan.gdoc/DOCX/Document.docx",
        ),
        (
            "export-mismatched-source-sha256",
            Some("google-version:9"),
            Some("google-native-document:9"),
            None,
            Some("google-format-docx:9"),
            wrong_export.as_str(),
            None,
            Some(valid_exp_cv.as_str()),
            valid_link.as_str(),
            "Plan.gdoc/DOCX/Document.docx",
        ),
        (
            "export-unexpected-etag-masking-bad-cv",
            Some("google-version:9"),
            Some("google-native-document:9"),
            None,
            Some("google-format-docx:9"),
            export.as_str(),
            Some("google-version:9"),
            Some(stale_exp_cv.as_str()),
            valid_link.as_str(),
            "Plan.gdoc/DOCX/Document.docx",
        ),
        (
            "format-wrong-format-prefix",
            Some("google-version:9"),
            Some("google-native-document:9"),
            None,
            Some("google-format-xlsx:9"),
            export.as_str(),
            None,
            Some(valid_exp_cv.as_str()),
            valid_link.as_str(),
            "Plan.gdoc/DOCX",
        ),
        (
            "native-link-unhashed-id",
            Some("google-version:9"),
            Some("google-native-document:9"),
            None,
            Some("google-format-docx:9"),
            export.as_str(),
            None,
            Some(valid_exp_cv.as_str()),
            "cirrove_native_link_doc_1-A",
            "Plan.gdoc/Open in Google Docs.url",
        ),
        (
            "native-link-mismatched-source-sha256",
            Some("google-version:9"),
            Some("google-native-document:9"),
            None,
            Some("google-format-docx:9"),
            export.as_str(),
            None,
            Some(valid_exp_cv.as_str()),
            wrong_link.as_str(),
            "Plan.gdoc/Open in Google Docs.url",
        ),
    ] {
        let f = SharingFixture::new("googledrive", AccessMode::ReadWrite).await;
        let mut doc = folder("doc_1-A", "root", "Plan.gdoc");
        doc.package = true;
        doc.etag = pkg_etag.map(str::to_owned);
        doc.content_version = pkg_cv.map(str::to_owned);
        let mut docx = folder(format, "doc_1-A", "DOCX");
        docx.package = true;
        docx.etag = fmt_etag.map(str::to_owned);
        docx.content_version = fmt_cv.map(str::to_owned);
        let mut exported = file(exp_id, format, "Document.docx");
        exported.etag = exp_etag.map(str::to_owned);
        exported.content_version = exp_cv.map(str::to_owned);
        let mut url_link = file(lnk_id, "doc_1-A", "Open in Google Docs.url");
        url_link.etag = None;
        url_link.content_version = Some("google-native-link:v1".into());
        f.list("drive", "root", &[doc]);
        f.list("drive", "doc_1-A", &[docx, url_link]);
        f.list("drive", format, &[exported]);
        f.set_sharing(
            "drive",
            "doc_1-A",
            ProviderSharingInquiry {
                item_name: "Plan".into(),
                url: Some("https://docs.google.com/document/d/doc_1-A/edit".into()),
                native: Some(NativeSharingOptions {
                    confirmation: ShareConfirmation {
                        collection: "drive".into(),
                        item_id: "doc_1-A".into(),
                        revision: Some("9".into()),
                        kind: ShareTargetKind::Package,
                    },
                    audiences: vec![ShareAudience::Anyone],
                    access_levels: vec![ShareAccess::View],
                    supports_expiration: false,
                    expiration_required: false,
                    max_expiration_days: None,
                }),
                restriction: None,
                restriction_code: None,
            },
            Some("https://docs.google.com/document/d/doc_1-A/edit"),
        );
        let f = f.mounted_writable(|_, _| {}).await;
        let reply = f
            .create_link(&CreateShareLinkRequest {
                selection: f.selection(),
                path: path.into(),
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "doc_1-A".into(),
                    revision: Some("9".into()),
                    kind: ShareTargetKind::Package,
                },
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            })
            .await;
        assert_eq!(
            reply.code,
            Some(Refusal::ItemChanged),
            "Google representation syntax case {label} must return ItemChanged, got {reply:?}"
        );
        assert!(f.provider.created.lock().unwrap().is_empty());
    }

    // Ordinary Google binary/folder node with conflicting etag vs content_version must also fail!
    let f = SharingFixture::new("googledrive", AccessMode::ReadWrite).await;
    let mut bin = file("bin-1", "root", "Report.pdf");
    bin.etag = Some("google-version:9".into());
    bin.content_version = Some("google-version:8".into());
    f.list("drive", "root", &[bin]);
    f.set_sharing(
        "drive",
        "bin-1",
        ProviderSharingInquiry {
            item_name: "Report.pdf".into(),
            url: Some("https://drive.google.com/file/d/bin-1/view".into()),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "bin-1".into(),
                    revision: Some("9".into()),
                    kind: ShareTargetKind::File,
                },
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: false,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://drive.google.com/file/d/bin-1/view"),
    );
    let f = f.mounted_writable(|_, _| {}).await;
    let reply = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.pdf".into(),
            confirmation: ShareConfirmation {
                collection: "drive".into(),
                item_id: "bin-1".into(),
                revision: Some("9".into()),
                kind: ShareTargetKind::File,
            },
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(
        reply.code,
        Some(Refusal::ItemChanged),
        "conflicting Google ordinary etag vs content_version must return ItemChanged, got {reply:?}"
    );
    assert!(f.provider.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_projection_publication_aborts_sharing_fence_with_unavailable_and_zero_posts() {
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    f.list("drive", "root", &[file("item-1", "root", "Report.docx")]);
    let confirmation = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("etag-item-1".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!ShouldNeverDispatch"),
    );
    let f = f.mounted_writable(|_, _| {}).await;
    let prep_gate = Arc::new(tokio::sync::Notify::new());
    *f.provider.prepare_release.lock().unwrap() = Some(prep_gate.clone());
    let manager = f.manager.clone().unwrap();
    let req = CreateShareLinkRequest {
        selection: f.selection(),
        path: "Report.docx".into(),
        confirmation,
        audience: ShareAudience::Anyone,
        access: ShareAccess::View,
        expires_on: None,
    };
    let task = tokio::spawn({
        let manager = manager.clone();
        async move {
            handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager)).await
        }
    });
    f.provider.prepare_entered.notified().await;

    // Corrupt journal publication state so publish_locked fails when catching up the projection.
    {
        let conn = rusqlite::Connection::open(f.temp.path().join("journal/uploads.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO namespace_changes(object, sequence) VALUES ('corrupt-missing-object', 999);
             UPDATE namespace_clock SET value = 999 WHERE singleton = 1;",
        )
        .unwrap();
    }

    let fence_probe = f
        .writer
        .as_ref()
        .unwrap()
        .active_or_pending_write(f.scope(), "item-1".into(), "item-1".into())
        .await;
    assert!(
        fence_probe.is_err(),
        "active_or_pending_write must propagate publish_locked failures instead of discarding them"
    );

    *f.provider.prepare_release.lock().unwrap() = None;
    prep_gate.notify_one();
    let reply = task.await.unwrap();
    assert_eq!(
        reply.code,
        Some(Refusal::Unavailable),
        "failed projection catch-up at pre-POST fence must abort with Unavailable: {reply:?}"
    );
    assert!(f.provider.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn retired_follows_remote_alias_uses_fresh_indexed_revision_after_external_cloud_edit() {
    for (provider, etag_a, cv_a, etag_b, cv_b, rev_b, etag_c, cv_c, rev_c, page_url, share_url) in [
        (
            "onedrive",
            Some("etag-A"),
            None,
            Some("etag-B"),
            None,
            "etag-B",
            Some("etag-C"),
            None,
            "etag-C",
            "https://contoso.sharepoint.com/sites/a/Report.docx",
            "https://1drv.ms/w/s!RetiredThenEditedC",
        ),
        (
            "googledrive",
            Some("google-version:10"),
            Some("google-revision:rev-10"),
            Some("google-version:11"),
            Some("google-revision:rev-11"),
            "11",
            Some("google-version:12"),
            Some("google-revision:rev-12"),
            "12",
            "https://drive.google.com/file/d/item-1/view",
            "https://drive.google.com/file/d/item-1/view",
        ),
    ] {
        let f = SharingFixture::new(provider, AccessMode::ReadWrite).await;
        let mut node_a = file("item-1", "root", "Report.docx");
        node_a.etag = etag_a.map(str::to_owned);
        node_a.content_version = cv_a.map(str::to_owned);
        f.list("drive", "root", std::slice::from_ref(&node_a));

        let f = f.mounted_writable(|_, _| {}).await;
        let mut remote_b = node_a.clone();
        remote_b.size = 13;
        remote_b.etag = etag_b.map(str::to_owned);
        remote_b.content_version = cv_b.map(str::to_owned);

        // 1. Save A -> acknowledge B -> retire working copy (follows_remote = true).
        {
            let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
            let wf = journal
                .create_working(f.scope(), node_a.clone(), false, &b"hello"[..])
                .unwrap();
            journal.write_working(wf.id, 0, b"updated-bytes").unwrap();
            let sealed = journal.seal_working(wf.id).unwrap().unwrap();
            let claimed = journal.claim_next().unwrap().unwrap();
            assert_eq!(claimed.id, sealed.id);
            journal
                .acknowledge(claimed.id, claimed.attempt.unwrap(), remote_b.clone())
                .unwrap();
            let obj = journal
                .namespace_by_local(&f.scope(), "item-1")
                .unwrap()
                .unwrap();
            assert!(!obj.follows_remote && obj.working_file.is_some());
            let retired = journal
                .handoff_namespace(obj.id, obj.revision, remote_b)
                .unwrap();
            assert!(retired.follows_remote && retired.working_file.is_none());
        }

        // 2. External cloud edit advances index and remote metadata from B -> C.
        let mut node_c = node_a.clone();
        node_c.size = 21;
        node_c.etag = etag_c.map(str::to_owned);
        node_c.content_version = cv_c.map(str::to_owned);
        f.list("drive", "root", std::slice::from_ref(&node_c));

        let confirmed_c = ShareConfirmation {
            collection: "drive".into(),
            item_id: "item-1".into(),
            revision: Some(rev_c.into()),
            kind: ShareTargetKind::File,
        };
        f.set_sharing(
            "drive",
            "item-1",
            ProviderSharingInquiry {
                item_name: "Report.docx".into(),
                url: Some(page_url.into()),
                native: Some(NativeSharingOptions {
                    confirmation: confirmed_c.clone(),
                    audiences: vec![ShareAudience::Anyone],
                    access_levels: vec![ShareAccess::View],
                    supports_expiration: false,
                    expiration_required: false,
                    max_expiration_days: None,
                }),
                restriction: None,
                restriction_code: None,
            },
            Some(share_url),
        );

        // Stale retired revision B must be rejected with ItemChanged!
        let stale_b = f
            .create_link(&CreateShareLinkRequest {
                selection: f.selection(),
                path: "Report.docx".into(),
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "item-1".into(),
                    revision: Some(rev_b.into()),
                    kind: ShareTargetKind::File,
                },
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            })
            .await;
        assert_eq!(
            stale_b.code,
            Some(Refusal::ItemChanged),
            "{provider}: stale retired revision {rev_b} must be rejected: {stale_b:?}"
        );
        assert!(f.provider.created.lock().unwrap().is_empty());

        // Fresh indexed revision C must succeed and never be shadowed by retired alias B!
        let fresh_c = f
            .create_link(&CreateShareLinkRequest {
                selection: f.selection(),
                path: "Report.docx".into(),
                confirmation: confirmed_c,
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            })
            .await;
        assert_eq!(
            fresh_c.code, None,
            "{provider}: retired follows_remote alias must not shadow fresh indexed revision {rev_c}: {fresh_c:?}"
        );
        assert_eq!(fresh_c.url.as_deref(), Some(share_url));
    }
}

#[tokio::test]
async fn onedrive_ctag_fallback_and_missing_local_revision_enforce_pre_post_fence() {
    // 1. cTag-only OneDrive item confirmed at ctag-A whose local index updates to ctag-B
    // during prepare_share_link must be caught by the pre-POST fence with zero POSTs!
    let f = SharingFixture::new("onedrive", AccessMode::ReadWrite).await;
    let mut ctag_a = file("item-1", "root", "Report.docx");
    ctag_a.etag = None;
    ctag_a.content_version = Some("ctag-A".into());
    f.list("drive", "root", std::slice::from_ref(&ctag_a));

    let confirmation_a = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("ctag-A".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation_a.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!CtagFence"),
    );
    let f = f.mounted_writable(|_, _| {}).await;

    let prep_gate = Arc::new(tokio::sync::Notify::new());
    *f.provider.prepare_release.lock().unwrap() = Some(prep_gate.clone());
    let manager = f.manager.clone().unwrap();
    let req = CreateShareLinkRequest {
        selection: f.selection(),
        path: "Report.docx".into(),
        confirmation: confirmation_a.clone(),
        audience: ShareAudience::Anyone,
        access: ShareAccess::View,
        expires_on: None,
    };
    let task = tokio::spawn({
        let manager = manager.clone();
        async move {
            handle_create_share_link(&serde_json::to_string(&req).unwrap(), Some(&manager)).await
        }
    });
    f.provider.prepare_entered.notified().await;

    let mut ctag_b = ctag_a.clone();
    ctag_b.content_version = Some("ctag-B".into());
    f.list("drive", "root", std::slice::from_ref(&ctag_b));

    *f.provider.prepare_release.lock().unwrap() = None;
    prep_gate.notify_one();
    let raced_reply = task.await.unwrap();
    assert_eq!(
        raced_reply.code,
        Some(Refusal::ItemChanged),
        "cTag-only OneDrive item diverging during prepare_share_link must fail pre-POST fence: {raced_reply:?}"
    );
    assert!(
        f.provider.created.lock().unwrap().is_empty(),
        "cTag divergence at pre-POST fence must dispatch zero POSTs"
    );

    // 2. Missing local revision metadata (etag: None, content_version: None) must be rejected!
    let mut no_rev = ctag_a.clone();
    no_rev.content_version = None;
    f.list("drive", "root", std::slice::from_ref(&no_rev));
    let missing_rev_reply = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: confirmation_a,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(
        missing_rev_reply.code,
        Some(Refusal::ItemChanged),
        "OneDrive node lacking both eTag and cTag must be rejected as ItemChanged"
    );
    assert!(f.provider.created.lock().unwrap().is_empty());

    // 3. Matching cTag-only revision succeeds cleanly.
    f.list("drive", "root", std::slice::from_ref(&ctag_b));
    let confirmation_b = ShareConfirmation {
        collection: "drive".into(),
        item_id: "item-1".into(),
        revision: Some("ctag-B".into()),
        kind: ShareTargetKind::File,
    };
    f.set_sharing(
        "drive",
        "item-1",
        ProviderSharingInquiry {
            item_name: "Report.docx".into(),
            url: Some("https://contoso.sharepoint.com/sites/a/Report.docx".into()),
            native: Some(NativeSharingOptions {
                confirmation: confirmation_b.clone(),
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            restriction: None,
            restriction_code: None,
        },
        Some("https://1drv.ms/w/s!CtagMatched"),
    );
    let ok_ctag = f
        .create_link(&CreateShareLinkRequest {
            selection: f.selection(),
            path: "Report.docx".into(),
            confirmation: confirmation_b,
            audience: ShareAudience::Anyone,
            access: ShareAccess::View,
            expires_on: None,
        })
        .await;
    assert_eq!(ok_ctag.code, None);
    assert_eq!(
        ok_ctag.url.as_deref(),
        Some("https://1drv.ms/w/s!CtagMatched")
    );
}

#[tokio::test]
async fn mount_root_inquire_sharing_preserves_untrusted_url_refusal_on_onedrive_and_dropbox() {
    // 1. Real OneDrive adapter mounted at root returning untrusted/malformed Graph webUrl -> UntrustedUrl!
    {
        let temp = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1.0/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for bad_url in [
                "https://evil.example.test/drive-root",
                " https://contoso-my.sharepoint.com/ ",
            ] {
                let (mut stream, _) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await.unwrap();
                let payload = serde_json::json!({
                    "id": "root",
                    "webUrl": bad_url,
                })
                .to_string();
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                stream.write_all(wire.as_bytes()).await.unwrap();
            }
        });

        let graph = Arc::new(
            cirrove_onedrive::OneDrive::synthetic_loopback("od-root-acc".into(), &base).unwrap(),
        );
        let account = Account {
            id: "od-root-acc".into(),
            label: "work".into(),
            registration: AppRegistration::Microsoft {
                client_id: "fixture".into(),
                authority: "common".into(),
            },
            identity: cirrove_auth::Identity {
                tenant_id: WORK_TENANT.into(),
                subject: "synthetic".into(),
                username: "test@example.invalid".into(),
                graph_user_id: "synthetic".into(),
                display_name: "Fixture".into(),
            },
            credential_id: "fixture".into(),
            access: AccessMode::ReadOnly,
            drive: cirrove_core::CollectionInfo {
                id: "drive".into(),
                name: "Work Drive".into(),
                drive_type: "business".into(),
                web_url: String::new(),
            },
            root_id: "root".into(),
            mount_path: temp.path().join("mount"),
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 8 * 1024 * 1024,
        };
        let engine = Engine::new(account, graph, temp.path().join("state"))
            .await
            .unwrap();
        let mut root = node("root", None, "Work Drive", NodeKind::Folder);
        root.etag = Some("etag-root".into());
        cirrove_store::Store::open(&engine.db)
            .unwrap()
            .observe_node(&engine.scope("drive"), &root)
            .unwrap();
        let selection = SelectedMountRequest {
            label: engine.account.label.clone(),
            account: engine.account.id.clone(),
            provider: "onedrive".into(),
            drive: "drive".into(),
            root: "root".into(),
            mount: engine.account.mount_path.clone(),
        };
        let manager = Manager::with_test_mount(engine, None).await;
        for _ in 0..2 {
            let req = ItemSharingRequest {
                selection: selection.clone(),
                path: String::new(),
            };
            let reply =
                handle_item_sharing(&serde_json::to_string(&req).unwrap(), Some(&manager)).await;
            assert_eq!(
                reply.code,
                Some(Refusal::UntrustedUrl),
                "OneDrive mount-root untrusted/malformed webUrl must return UntrustedUrl, got {reply:?}"
            );
            assert!(reply.url.is_none());
        }
        server.await.unwrap();
    }

    // 2. Real mounted Dropbox shared-folder adapter whose root URL exceeds 2,048 bytes -> UntrustedUrl!
    {
        let temp = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let long_lower = format!("/{}", "a".repeat(2040));
            let long_display = format!("/{}", "A".repeat(2040));
            for reply_body in [
                serde_json::json!({
                    ".tag": "folder",
                    "id": "id:mount",
                    "name": "Huge Share",
                    "path_lower": long_lower,
                    "path_display": long_display,
                    "shared_folder_id": "99",
                    "sharing_info": {"shared_folder_id": "99", "read_only": true}
                }),
                serde_json::json!({
                    "entries": [],
                    "cursor": "c1",
                    "has_more": false
                }),
            ] {
                let (mut stream, _) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await.unwrap();
                let payload = reply_body.to_string();
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                stream.write_all(wire.as_bytes()).await.unwrap();
            }
        });

        let dropbox = Arc::new(
            cirrove_dropbox::DropboxProvider::loopback_mounted_share_fixture(
                "dbx-root-acc".into(),
                port,
                "99".into(),
                "id:mount".into(),
            )
            .unwrap(),
        );
        let account = Account {
            id: "dbx-root-acc".into(),
            label: "team-dbx".into(),
            registration: AppRegistration::Dropbox {
                client_id: "fixture".into(),
            },
            identity: cirrove_auth::Identity {
                tenant_id: String::new(),
                subject: "synthetic".into(),
                username: "test@example.invalid".into(),
                graph_user_id: "synthetic".into(),
                display_name: "Fixture".into(),
            },
            credential_id: "fixture".into(),
            access: AccessMode::ReadOnly,
            drive: cirrove_core::CollectionInfo {
                id: "99".into(),
                name: "Huge Share".into(),
                drive_type: "shared".into(),
                web_url: String::new(),
            },
            root_id: "id:mount".into(),
            mount_path: temp.path().join("mount"),
            enabled: false,
            poll_seconds: 3600,
            cache_bytes: 8 * 1024 * 1024,
        };
        let engine = Engine::new(account, dropbox, temp.path().join("state"))
            .await
            .unwrap();
        let mut root = node("id:mount", None, "Huge Share", NodeKind::Folder);
        root.etag = None;
        cirrove_store::Store::open(&engine.db)
            .unwrap()
            .observe_node(&engine.scope("99"), &root)
            .unwrap();
        let selection = SelectedMountRequest {
            label: engine.account.label.clone(),
            account: engine.account.id.clone(),
            provider: "dropbox".into(),
            drive: "99".into(),
            root: "id:mount".into(),
            mount: engine.account.mount_path.clone(),
        };
        let manager = Manager::with_test_mount(engine, None).await;
        let req = ItemSharingRequest {
            selection,
            path: String::new(),
        };
        let reply =
            handle_item_sharing(&serde_json::to_string(&req).unwrap(), Some(&manager)).await;
        assert_eq!(
            reply.code,
            Some(Refusal::UntrustedUrl),
            "oversized mounted Dropbox share root URL must return UntrustedUrl, got {reply:?}"
        );
        assert!(reply.url.is_none());
        server.await.unwrap();
    }
}

#[tokio::test]
async fn plugin_sharing_pins_the_browser_origin_through_creation() {
    let provider = "ext.vendor.storage";
    let origin = "https://cloud.example.test:8443";
    let f = SharingFixture::new(provider, AccessMode::ReadWrite).await;
    f.provider
        .urls
        .lock()
        .unwrap()
        .insert(("drive".into(), "root".into()), format!("{origin}/"));
    let f = native_fixture(f, &format!("{origin}/file"), &format!("{origin}/s/token")).await;
    assert_eq!(f.ask_sharing("").await.server.as_deref(), Some(origin));
    let inquiry = f.ask_sharing("a").await;
    assert_eq!(inquiry.server.as_deref(), Some(origin));
    assert_eq!(
        normalize_pinned_server(provider, Some(origin)),
        Some(Some(origin.into()))
    );
    assert!(normalize_pinned_server(provider, None).is_none());
    assert!(normalize_pinned_server(provider, Some(&format!("{origin}/path"))).is_none());
    let req = native_request(&f, inquiry);
    let link = f.create_link(&req).await;
    assert_eq!(link.server.as_deref(), Some(origin));
    assert_eq!(
        link.url.as_deref(),
        Some("https://cloud.example.test:8443/s/token")
    );
    for url in [
        "https://cloud.example.test/s/token",
        "https://user@cloud.example.test:8443/s/token",
        "http://cloud.example.test:8443/s/token",
    ] {
        assert!(validate_sharing_url(provider, Some(origin), url).is_none());
    }
    assert!(!supports_provider("ext.vendor."));
    assert!(!supports_provider("icloud"));
}

async fn native_fixture(f: SharingFixture, page: &str, link: &str) -> SharingFixture {
    f.list("drive", "root", &[file("item", "root", "a")]);
    f.set_sharing(
        "drive",
        "item",
        ProviderSharingInquiry {
            url: Some(page.into()),
            native: Some(NativeSharingOptions {
                confirmation: ShareConfirmation {
                    collection: "drive".into(),
                    item_id: "item".into(),
                    revision: Some("etag-item".into()),
                    kind: ShareTargetKind::File,
                },
                audiences: vec![ShareAudience::Anyone],
                access_levels: vec![ShareAccess::View],
                supports_expiration: true,
                expiration_required: false,
                max_expiration_days: None,
            }),
            ..Default::default()
        },
        Some(link),
    );
    f.mounted_writable(|_, _| {}).await
}

fn native_request(f: &SharingFixture, inquiry: ItemSharingReply) -> CreateShareLinkRequest {
    CreateShareLinkRequest {
        selection: f.selection(),
        path: "a".into(),
        confirmation: inquiry.native.unwrap().confirmation,
        audience: ShareAudience::Anyone,
        access: ShareAccess::View,
        expires_on: None,
    }
}

#[tokio::test]
async fn dropbox_allows_home_for_inquiry_but_only_link_routes_after_dispatch() {
    let page = "https://www.dropbox.com/home?preview=a";
    let url = "https://www.dropbox.com/scl/fi/key/a";
    let f = native_fixture(
        SharingFixture::new("dropbox", AccessMode::ReadWrite).await,
        page,
        url,
    )
    .await;
    let inquiry = f.ask_sharing("a").await;
    assert_eq!(inquiry.url.as_deref(), Some(page));
    let req = native_request(&f, inquiry);
    assert_eq!(f.create_link(&req).await.url.as_deref(), Some(url));
    f.provider
        .created_urls
        .lock()
        .unwrap()
        .insert(("drive".into(), "item".into()), page.into());
    assert_eq!(f.create_link(&req).await.code, Some(Refusal::Uncertain));
}

#[tokio::test]
async fn dropbox_and_plugin_file_confirmations_require_a_matching_local_revision() {
    for provider in ["dropbox", "ext.vendor.storage"] {
        let f = SharingFixture::new(provider, AccessMode::ReadWrite).await;
        let mut item = file("item", "root", "a");
        for (etag, version, matches) in [
            (Some("v1"), None, true),
            (None, Some("v1"), true),
            (Some("v2"), Some("v2"), false),
            (Some(""), None, false),
            (None, None, false),
            (Some("working:1"), Some("v1"), false),
        ] {
            item.etag = etag.map(str::to_owned);
            item.content_version = version.map(str::to_owned);
            assert_eq!(
                check_local_revision(&f.engine, &f.scope(), &item, "item", Some("v1")).await,
                matches,
                "{provider}"
            );
        }
    }
}

#[tokio::test]
async fn dropbox_folder_local_location_is_checked_independently_of_the_remote_path_hash() {
    use sha2::{Digest, Sha256};
    let f = SharingFixture::new("dropbox", AccessMode::ReadWrite).await;
    let mut dir = folder("id:abc", "id:parent", "Plans");
    dir.etag = Some(format!(
        "dropbox-folder-{}",
        hex::encode(Sha256::digest(b"id:parent\0Plans"))
    ));
    let remote = format!(
        "dropbox-folder-{}",
        hex::encode(Sha256::digest(b"/work/plans\0Plans"))
    );
    assert!(check_local_revision(&f.engine, &f.scope(), &dir, &dir.id, Some(&remote)).await);
    assert!(!check_local_revision(&f.engine, &f.scope(), &dir, &dir.id, Some("bad")).await);
    dir.name = "Moved".into();
    assert!(!check_local_revision(&f.engine, &f.scope(), &dir, &dir.id, Some(&remote)).await);
}

#[test]
fn sharing_selection_refuses_icloud_before_dialog_launch() {
    let dir = tempfile::tempdir().unwrap();
    let mut status: crate::Status = serde_json::from_value(serde_json::json!({
        "version": "fixture", "milestone": "", "indexed_feeds": 0, "indexed_items": 0, "active_mounts": 1
    })).unwrap();
    status.accounts.push(crate::manager::AccountStatus {
        provider: "icloud".into(),
        mount_path: dir.path().to_owned(),
        mounted: true,
        ..Default::default()
    });
    let path = dir.path().join("item");
    assert!(browser_url::supports_provider("icloud"));
    assert_eq!(
        select_mounted_path(&status, &path).unwrap_err().to_string(),
        Refusal::UnsupportedProvider.to_string()
    );
    status.accounts[0].provider = "googledrive".into();
    assert!(select_mounted_path(&status, &path).is_ok());
}
