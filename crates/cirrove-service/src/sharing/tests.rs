#![allow(clippy::unwrap_used)]
use super::*;
use crate::{
    filesystem::{CloudFs, WriteControl},
    journal::UploadJournal,
    manager::Manager,
};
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
    entered: tokio::sync::Notify,
    release: Mutex<Option<Arc<tokio::sync::Notify>>>,
    prepare_entered: tokio::sync::Notify,
    prepare_release: Mutex<Option<Arc<tokio::sync::Notify>>>,
    dispatch_entered: Arc<tokio::sync::Notify>,
    dispatch_release: Arc<Mutex<Option<Arc<tokio::sync::Notify>>>>,
}

struct FakePreparedLink {
    created_urls: Arc<Mutex<std::collections::HashMap<Key, String>>>,
    created: Arc<Mutex<Vec<(Key, ShareLinkParams)>>>,
    share_error: Arc<Mutex<Option<ShareError>>>,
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
        let writer = fs.write_control().unwrap();
        self.journal = Some(journal);
        self.writer = Some(writer.clone());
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
    assert_eq!(bad_created.code, Some(Refusal::UntrustedUrl));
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
    exported.content_version = Some("google-export-docx:7:deadbeef".into());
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
        swapped_err.to_string().contains("could not be verified"),
        "swapped server origin must be rejected, got: {swapped_err}"
    );
    server_task.await.unwrap();
}
