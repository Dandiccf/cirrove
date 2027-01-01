#![allow(clippy::unwrap_used)]
use super::*;
use crate::{
    filesystem::{CloudFs, WriteControl},
    journal::UploadJournal,
    manager::Manager,
};
use cirrove_core::{
    CancellationToken, ChangePage, Cursor, DirectoryPage, MetadataProvider, ReadProvider,
    RemoteRef, mutation::MutationReceipt,
};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SERVER: &str = "https://cloud.example.test/nextcloud/";

type Key = (String, String);

/// A provider that only knows what a test tells it, and records what it was asked.
#[derive(Default)]
struct Fake {
    provider: &'static str,
    /// What the adapter hook answers, keyed by collection and item.
    urls: Mutex<std::collections::HashMap<Key, String>>,
    /// What an exact lookup finds.
    nodes: Mutex<std::collections::HashMap<Key, Node>>,
    asked: Mutex<Vec<Key>>,
    looked_up: Mutex<Vec<Key>>,
    children_calls: std::sync::atomic::AtomicUsize,
    refresh_packages: std::sync::atomic::AtomicBool,
    hang: std::sync::atomic::AtomicBool,
    failure: Mutex<Option<ProviderError>>,
    entered: tokio::sync::Notify,
    release: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

#[async_trait::async_trait]
impl MetadataProvider for Fake {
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
impl ReadProvider for Fake {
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
        let key = (scope.collection.clone(), id.to_owned());
        self.asked.lock().unwrap().push(key.clone());
        self.entered.notify_one();
        if self.hang.load(std::sync::atomic::Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let release = self.release.lock().unwrap().clone();
        if let Some(release) = release {
            release.notified().await;
        }
        if let Some(error) = self.failure.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self.urls.lock().unwrap().get(&key).cloned())
    }
    async fn node(
        &self,
        scope: &Scope,
        id: &str,
        _: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        let key = (scope.collection.clone(), id.to_owned());
        self.looked_up.lock().unwrap().push(key.clone());
        self.nodes
            .lock()
            .unwrap()
            .get(&key)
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
        size: if kind == NodeKind::File { 3 } else { 0 },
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

struct Fixture {
    temp: tempfile::TempDir,
    engine: Arc<Engine>,
    provider: Arc<Fake>,
    manager: Option<Arc<Manager>>,
    journal: Option<Arc<Mutex<UploadJournal>>>,
    writer: Option<WriteControl>,
}

impl Fixture {
    async fn new(provider: &'static str) -> Self {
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
            id: "browser-fixture".into(),
            label: "work".into(),
            registration,
            identity: cirrove_auth::Identity {
                tenant_id: String::new(),
                subject: "synthetic".into(),
                username: "test@example.invalid".into(),
                graph_user_id: "synthetic".into(),
                display_name: "Fixture".into(),
            },
            credential_id: "fixture".into(),
            access: cirrove_auth::AccessMode::ReadWrite,
            drive: cirrove_core::CollectionInfo {
                id: "drive".into(),
                name: "Fixture".into(),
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
        let fake = Arc::new(Fake {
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
        root.name = "Fixture".into();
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
    fn remote(&self, collection: &str, node: Node) {
        self.provider
            .nodes
            .lock()
            .unwrap()
            .insert((collection.into(), node.id.clone()), node);
    }
    fn page(&self, collection: &str, item: &str, url: &str) {
        self.provider
            .urls
            .lock()
            .unwrap()
            .insert((collection.into(), item.into()), url.into());
    }
    async fn mounted(mut self) -> Self {
        self.manager = Some(Arc::new(
            Manager::with_test_mount(self.engine.clone(), None).await,
        ));
        self
    }
    async fn writable(mut self, edit: impl FnOnce(&mut UploadJournal, Scope)) -> Self {
        let mut journal =
            UploadJournal::open(&self.temp.path().join("journal"), "browser-fixture", 4096)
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
    fn request(&self, path: &str) -> ItemWebUrlRequest {
        let account = &self.engine.account;
        ItemWebUrlRequest {
            selection: SelectedMountRequest {
                label: account.label.clone(),
                account: account.id.clone(),
                provider: self.provider.provider.into(),
                drive: account.drive.id.clone(),
                root: account.root_id.clone(),
                mount: account.mount_path.clone(),
            },
            path: path.into(),
        }
    }
    async fn send(&self, request: &ItemWebUrlRequest) -> ItemWebUrlReply {
        let reply = handle(
            &serde_json::to_string(request).unwrap(),
            self.manager.as_deref(),
        )
        .await;
        assert!(
            reply.url.is_some() != reply.refusal.is_some()
                && reply.refusal.is_some() == reply.code.is_some(),
            "a reply is either an address or a refusal"
        );
        reply
    }
    async fn ask(&self, path: &str) -> ItemWebUrlReply {
        self.send(&self.request(path)).await
    }
    async fn url(&self, path: &str) -> String {
        let reply = self.ask(path).await;
        reply
            .url
            .unwrap_or_else(|| panic!("{path:?} refused: {:?}", reply.code))
    }
    fn asked(&self) -> Vec<Key> {
        std::mem::take(&mut *self.provider.asked.lock().unwrap())
    }
}
fn key(collection: &str, item: &str) -> Key {
    (collection.into(), item.into())
}

#[test]
fn only_provider_pages_pass_validation() {
    let accepted = [
        ("onedrive", "https://contoso.sharepoint.com/sites/a/b.docx"),
        ("onedrive", "https://contoso.sharepoint-df.com/a"),
        ("onedrive", "https://onedrive.live.com/?cid=1"),
        ("onedrive", "https://photos.onedrive.live.com/a"),
        ("onedrive", "https://1drv.ms/f/c/1"),
        ("googledrive", "https://drive.google.com/open?id=abc"),
        ("googledrive", "https://docs.google.com/document/d/abc/edit"),
        ("dropbox", "https://www.dropbox.com/home/a?preview=b"),
        ("icloud", "https://www.icloud.com/iclouddrive"),
        ("nextcloud", "https://cloud.example.test/nextcloud/f/12"),
        (
            "nextcloud",
            "https://cloud.example.test/nextcloud/apps/files/",
        ),
    ];
    for (provider, url) in accepted {
        assert_eq!(
            validate_browser_url(provider, Some(SERVER), url).map(String::from),
            Some(url.to_owned()),
            "{provider} {url}"
        );
    }
    let long = format!("https://drive.google.com/open?id={}", "a".repeat(2048));
    let refused = [
        ("googledrive", ""),
        ("googledrive", "http://drive.google.com/open?id=a"),
        ("googledrive", "HTTPS://drive.google.com/open?id=a"),
        ("googledrive", "file:///etc/passwd"),
        ("googledrive", "javascript:alert(1)"),
        ("googledrive", "--help"),
        ("googledrive", " https://drive.google.com/a"),
        ("googledrive", "https://drive.google.com/a b"),
        ("googledrive", "https://drive.google.com/a\nb"),
        ("googledrive", "https://drive.google.com\\@evil.test/"),
        ("googledrive", "https://me@drive.google.com/a"),
        ("googledrive", "https://@drive.google.com/a"),
        ("googledrive", "https://me:pw@drive.google.com/a"),
        ("googledrive", "https://drive.google.com:8443/a"),
        ("googledrive", "https://drive.google.com.evil.test/a"),
        ("googledrive", "https://evil.test/drive.google.com"),
        ("googledrive", "https://doc-0.googleusercontent.com/a"),
        ("googledrive", "https://contoso.sharepoint.com/a"),
        ("googledrive", &long),
        ("onedrive", "https://drive.google.com/open?id=a"),
        ("onedrive", "https://sharepoint.com/a"),
        ("onedrive", "https://evilsharepoint.com/a"),
        ("onedrive", "https://contoso.sharepoint.com.evil.test/a"),
        (
            "onedrive",
            "https://contoso.sharepoint.com/_layouts/15/download.aspx?UniqueId=1",
        ),
        ("onedrive", "https://contoso.sharepoint.com/a?tempauth=x"),
        ("dropbox", "https://dl.dropboxusercontent.com/a"),
        ("dropbox", "https://dropbox.com/a"),
        ("icloud", "https://www.icloud.com/iclouddrive?token=x"),
        ("nextcloud", "https://cloud.example.test/f/12"),
        ("nextcloud", "https://cloud.example.test/nextcloud"),
        (
            "nextcloud",
            "https://cloud.example.test/nextcloud-other/f/12",
        ),
        ("nextcloud", "https://cloud.example.test/nextcloud/../f/12"),
        (
            "nextcloud",
            "https://cloud.example.test/nextcloud/%2e%2e/f/12",
        ),
        (
            "nextcloud",
            "https://cloud.example.test:8443/nextcloud/f/12",
        ),
        ("nextcloud", "https://other.example.test/nextcloud/f/12"),
        ("nextcloud", "http://cloud.example.test/nextcloud/f/12"),
    ];
    for (provider, url) in refused {
        assert!(
            validate_browser_url(provider, Some(SERVER), url).is_none(),
            "{provider} accepted {url}"
        );
    }
    let page = "https://cloud.example.test/nextcloud/f/12";
    assert!(validate_browser_url("nextcloud", None, page).is_none());
    assert!(
        validate_browser_url(
            "nextcloud",
            Some("http://cloud.example.test/nextcloud"),
            page
        )
        .is_none()
    );
}

#[tokio::test]
async fn a_linked_library_item_uses_the_target_drive_and_item() {
    let f = Fixture::new("onedrive").await;
    let mut link = node("alias", Some("root"), "Team", NodeKind::Shortcut);
    link.target = Some(Box::new(RemoteRef {
        collection: "library".into(),
        item: "team".into(),
        kind: Some(NodeKind::Folder),
    }));
    f.list("drive", "root", &[link]);
    f.store()
        .observe_node(
            &f.engine.scope("library"),
            &node("team", None, "Documents", NodeKind::Folder),
        )
        .unwrap();
    f.list("library", "team", &[file("report", "team", "Q1 ü%20.docx")]);
    f.page("library", "report", "https://contoso.sharepoint.com/r");
    f.page("library", "team", "https://contoso.sharepoint.com/t");
    f.page("drive", "root", "https://contoso-my.sharepoint.com/");
    let f = f.mounted().await;
    for (path, url, item) in [
        (
            "Team/Q1 ü%20.docx",
            "https://contoso.sharepoint.com/r",
            key("library", "report"),
        ),
        (
            "Team",
            "https://contoso.sharepoint.com/t",
            key("library", "team"),
        ),
        (
            "",
            "https://contoso-my.sharepoint.com/",
            key("drive", "root"),
        ),
    ] {
        assert_eq!(f.url(path).await, url);
        assert_eq!(f.asked(), [item], "{path:?}");
    }
    assert_eq!(f.ask("Team/gone").await.code, Some(Refusal::NotFound));
    assert_eq!(f.asked(), []);
}

#[tokio::test]
async fn a_locally_moved_file_opens_its_unchanged_cloud_item() {
    let f = Fixture::new("onedrive").await;
    let report = file("report", "root", "Report.txt");
    f.list(
        "drive",
        "root",
        &[folder("done", "root", "Done"), report.clone()],
    );
    f.list("drive", "done", &[]);
    f.page("drive", "report", "https://contoso.sharepoint.com/r");
    let f = f
        .writable(|journal, scope| {
            let object = journal.observe_namespace_file(scope, report).unwrap();
            journal
                .relocate_namespace_item(
                    object.id,
                    object.revision,
                    "done".into(),
                    "Final.txt".into(),
                )
                .unwrap();
        })
        .await;
    assert_eq!(
        f.url("Done/Final.txt").await,
        "https://contoso.sharepoint.com/r"
    );
    assert_eq!(f.asked(), [key("drive", "report")]);
    assert_eq!(f.ask("Report.txt").await.code, Some(Refusal::NotFound));
}

#[tokio::test]
async fn an_item_without_a_cloud_id_is_refused_until_its_receipt() {
    let f = Fixture::new("onedrive")
        .await
        .writable(|journal, scope| {
            let object = journal
                .create_namespace_directory(scope.clone(), "root".into(), "Drafts".into())
                .unwrap();
            for (parent, name) in [("root", "New.txt"), (object.node.id.as_str(), "Inner.txt")] {
                let mut new = file(&uuid::Uuid::new_v4().to_string(), parent, name);
                new.size = 0;
                new.etag = None;
                journal
                    .create_working(scope.clone(), new, true, &b""[..])
                    .unwrap();
            }
        })
        .await;
    for path in ["New.txt", "Drafts", "Drafts/Inner.txt"] {
        let reply = f.ask(path).await;
        assert_eq!(reply.code, Some(Refusal::PendingUpload), "{path}");
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({"code":"pending_upload",
                "refusal":"item has not been uploaded to the cloud yet"})
        );
    }
    assert_eq!(f.asked(), [], "a local ID must never reach the provider");

    // The provider assigns an ID. The same visible path now has a page.
    let created = folder("cloud-drafts", "root", "Drafts");
    let operation = {
        let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
        let record = journal.claim_mutation().unwrap().unwrap();
        journal
            .acknowledge_mutation(
                record.id,
                record.attempt.unwrap(),
                MutationReceipt::Upsert(created.clone()),
            )
            .unwrap();
        record.id
    };
    f.writer
        .as_ref()
        .unwrap()
        .refresh_operation(operation)
        .await
        .unwrap();
    f.remote("drive", created);
    f.list("drive", "cloud-drafts", &[]);
    f.page("drive", "cloud-drafts", "https://contoso.sharepoint.com/d");
    assert_eq!(f.url("Drafts").await, "https://contoso.sharepoint.com/d");
    assert_eq!(f.asked(), [key("drive", "cloud-drafts")]);
    assert_eq!(
        f.ask("Drafts/Inner.txt").await.code,
        Some(Refusal::PendingUpload)
    );
}

#[tokio::test]
async fn google_names_and_generated_entries_lead_to_the_source_item() {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(b"doc_1-A"));
    let export = format!("cirrove_export_docx_{digest}");
    let link = format!("cirrove_native_link_{digest}");
    let format = "cirrove_format_docx_doc_1-A";
    let slide_digest = hex::encode(Sha256::digest(b"slide_3-B"));
    let slide_export = format!("cirrove_export_pptx_{slide_digest}");
    let slide_link = format!("cirrove_native_link_{slide_digest}");
    let slide_format = "cirrove_format_pptx_slide_3-B";
    let slide_pdf_format = "cirrove_format_presentation_pdf_slide_3-B";
    let slide_odp_format = "cirrove_format_odp_slide_3-B";

    let f = Fixture::new("googledrive").await;
    let mut doc = folder("doc_1-A", "root", "Plan.gdoc");
    doc.package = true;
    let mut docx = folder(format, "doc_1-A", "DOCX");
    docx.package = true;
    let mut deck = folder("slide_3-B", "root", "Deck.gslides");
    deck.package = true;
    let mut pptx = folder(slide_format, "slide_3-B", "PPTX");
    pptx.package = true;
    let mut slide_pdf = folder(slide_pdf_format, "slide_3-B", "PDF");
    slide_pdf.package = true;
    let mut odp = folder(slide_odp_format, "slide_3-B", "ODP");
    odp.package = true;
    let pdf = file("pdf-2", "root", "Report [pdf-2].pdf");
    let photos = folder("photos", "root", "Photos");
    f.list(
        "drive",
        "root",
        &[doc.clone(), deck.clone(), pdf.clone(), photos.clone()],
    );
    f.list(
        "drive",
        "doc_1-A",
        &[docx, file(&link, "doc_1-A", "Open in Google.url")],
    );
    f.list("drive", format, &[file(&export, format, "Document.docx")]);
    f.list(
        "drive",
        "slide_3-B",
        &[
            pptx,
            slide_pdf,
            odp,
            file(&slide_link, "slide_3-B", "Open in Google.url"),
        ],
    );
    f.list(
        "drive",
        slide_format,
        &[file(&slide_export, slide_format, "Presentation.pptx")],
    );
    // Exact lookups know real items only, as the Drive API does.
    for real in [
        doc,
        deck,
        pdf,
        photos,
        node("root", None, "My Drive", NodeKind::Folder),
    ] {
        f.remote("drive", real);
    }
    let f = f.mounted().await;
    let document = "https://drive.google.com/open?id=doc_1-A";
    let presentation = "https://drive.google.com/open?id=slide_3-B";
    for (path, url, item) in [
        (
            "Report [pdf-2].pdf",
            "https://drive.google.com/open?id=pdf-2",
            "pdf-2",
        ),
        (
            "Photos",
            "https://drive.google.com/drive/folders/photos",
            "photos",
        ),
        ("Plan.gdoc", document, "doc_1-A"),
        ("Plan.gdoc/DOCX", document, "doc_1-A"),
        ("Plan.gdoc/DOCX/Document.docx", document, "doc_1-A"),
        ("Plan.gdoc/Open in Google.url", document, "doc_1-A"),
        ("Deck.gslides", presentation, "slide_3-B"),
        ("Deck.gslides/PPTX", presentation, "slide_3-B"),
        (
            "Deck.gslides/PPTX/Presentation.pptx",
            presentation,
            "slide_3-B",
        ),
        ("Deck.gslides/PDF", presentation, "slide_3-B"),
        ("Deck.gslides/ODP", presentation, "slide_3-B"),
        ("Deck.gslides/Open in Google.url", presentation, "slide_3-B"),
    ] {
        assert_eq!(f.url(path).await, url, "{path:?}");
        assert_eq!(
            std::mem::take(&mut *f.provider.looked_up.lock().unwrap()),
            [key("drive", item)],
            "{path:?} must be confirmed by its real ID"
        );
    }
    assert_eq!(f.url("").await, "https://drive.google.com/drive/my-drive");
    // Deleted in the cloud while the index still lists it.
    f.provider.nodes.lock().unwrap().clear();
    assert_eq!(f.ask("Photos").await.code, Some(Refusal::NotFound));
}

#[tokio::test]
async fn nextcloud_pages_stay_on_the_configured_instance() {
    let f = Fixture::new("nextcloud").await;
    let report = file("4711", "root", "Bericht ä.odt");
    let odd = file("not-a-number", "root", "odd");
    f.list("drive", "root", &[report.clone(), odd.clone()]);
    f.remote("drive", report);
    f.remote("drive", odd);
    let f = f.mounted().await;
    let reply = f.ask("Bericht ä.odt").await;
    assert_eq!(
        reply.url.as_deref(),
        Some("https://cloud.example.test/nextcloud/f/4711")
    );
    assert_eq!(reply.server.as_deref(), Some(SERVER));
    assert_eq!(
        f.url("").await,
        "https://cloud.example.test/nextcloud/apps/files/"
    );
    assert_eq!(f.ask("odd").await.code, Some(Refusal::Unavailable));

    // The same check covers an adapter that answers for itself.
    for foreign in [
        "https://other.example.test/nextcloud/f/4711",
        "https://cloud.example.test/f/4711",
    ] {
        f.page("drive", "4711", foreign);
        assert_eq!(
            f.ask("Bericht ä.odt").await.code,
            Some(Refusal::UntrustedUrl)
        );
    }
}

#[tokio::test]
async fn an_untrusted_provider_address_never_reaches_a_client() {
    for (provider, url) in [
        ("onedrive", "https://attacker.example.test/secret-page"),
        (
            "onedrive",
            "https://me:secret-page@contoso.sharepoint.com/a",
        ),
        ("googledrive", "https://x.googleusercontent.com/secret-page"),
        ("dropbox", "https://dl.dropboxusercontent.com/secret-page"),
        ("nextcloud", "https://evil.example.test/secret-page"),
        ("icloud", "https://www.icloud.com/secret-page"),
    ] {
        let f = Fixture::new(provider).await;
        f.list("drive", "root", &[file("item", "root", "a")]);
        f.page("drive", "item", url);
        let f = f.mounted().await;
        let reply = f.ask("a").await;
        assert_eq!(reply.code, Some(Refusal::UntrustedUrl), "{provider}");
        assert!(
            !serde_json::to_string(&reply)
                .unwrap()
                .contains("secret-page")
        );
    }
    // Unsupported providers are refused at mount validation before resolution,
    // and `item_url` independently refuses their addresses as untrusted.
    let f = Fixture::new("ext.invalid").await;
    f.list("drive", "root", &[file("item", "root", "a")]);
    f.page("drive", "item", "https://www.icloud.com/secret-page");
    let f = f.mounted().await;
    let reply = f.ask("a").await;
    assert_eq!(reply.code, Some(Refusal::UnsupportedProvider));
    assert!(
        !serde_json::to_string(&reply)
            .unwrap()
            .contains("secret-page")
    );
    assert!(f.asked().is_empty());
    assert!(matches!(
        item_url(&f.engine, &f.scope(), &file("item", "root", "a")).await,
        Err(Refusal::UntrustedUrl)
    ));
}

#[tokio::test]
async fn providers_without_an_address_and_failed_checks_have_typed_refusals() {
    for provider in ["icloud", "dropbox"] {
        let f = Fixture::new(provider).await;
        f.list("drive", "root", &[file("item", "root", "a")]);
        let f = f.mounted().await;
        let reply = f.ask("a").await;
        assert_eq!(
            serde_json::to_value(reply).unwrap()["code"],
            "unsupported_provider"
        );
    }
    let f = Fixture::new("dropbox").await;
    f.list("drive", "root", &[file("item", "root", "a")]);
    f.page("drive", "item", "https://www.dropbox.com/home?preview=a");
    let f = f.mounted().await;
    assert_eq!(f.url("a").await, "https://www.dropbox.com/home?preview=a");
    for (error, code) in [
        (ProviderError::Authentication, Refusal::SignInRequired),
        (ProviderError::Permission, Refusal::PermissionDenied),
        (ProviderError::NotFound, Refusal::NotFound),
        (
            ProviderError::Protocol("secret detail"),
            Refusal::Unavailable,
        ),
    ] {
        *f.provider.failure.lock().unwrap() = Some(error);
        let reply = f.ask("a").await;
        assert_eq!(reply.code, Some(code));
        assert!(!reply.refusal.unwrap().contains("secret"));
    }
}

#[tokio::test]
async fn a_stalled_provider_is_given_up_after_a_bounded_wait() {
    let f = Fixture::new("onedrive").await;
    f.provider
        .hang
        .store(true, std::sync::atomic::Ordering::SeqCst);
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let result = item_url(&f.engine, &f.scope(), &file("item", "root", "a")).await;
    assert!(matches!(result, Err(Refusal::Unavailable)));
    assert_eq!(started.elapsed().as_secs(), PROVIDER_DEADLINE.as_secs());
}

#[tokio::test]
async fn a_stale_malformed_or_recovery_selection_is_refused_before_any_lookup() {
    let f = Fixture::new("onedrive").await;
    f.list("drive", "root", &[file("item", "root", "a")]);
    f.page("drive", "item", "https://contoso.sharepoint.com/a");
    let f = f.mounted().await;
    let manager = f.manager.as_ref().unwrap();
    let valid = serde_json::to_value(f.request("a")).unwrap();
    for field in ["label", "account", "provider", "drive", "root", "mount"] {
        let mut stale = valid.clone();
        stale["selection"][field] = "changed".into();
        let reply = handle(&stale.to_string(), Some(manager)).await;
        assert_eq!(reply.code, Some(Refusal::MountChanged), "{field}");
    }
    let deep = vec!["a"; 129].join("/");
    let oversized = "a".repeat(16385);
    for path in [
        "/a",
        "../a",
        "a//b",
        "./a",
        "a/",
        "a\0",
        deep.as_str(),
        oversized.as_str(),
    ] {
        assert_eq!(
            f.ask(path).await.code,
            Some(Refusal::InvalidRequest),
            "{path:?}"
        );
    }
    for body in ["", "{}", r#"{"path":"a"}"#] {
        assert_eq!(
            handle(body, Some(manager)).await.code,
            Some(Refusal::InvalidRequest)
        );
    }
    let body = valid.to_string();
    assert_eq!(handle(&body, None).await.code, Some(Refusal::NoAccounts));

    let original = manager.status.read().await[0].clone();
    for (change, code) in [
        ("unmounted", Refusal::MountChanged),
        ("recovery", Refusal::RecoveryOnly),
        ("child", Refusal::MountChanged),
    ] {
        {
            let mut status = manager.status.write().await;
            match change {
                "unmounted" => status[0].mounted = false,
                "recovery" => status[0].recovery_only = true,
                _ => {
                    let mut child = original.clone();
                    child.account_id = "second".into();
                    child.label = "second".into();
                    child.mount_path = original.mount_path.join("a");
                    status.push(child);
                }
            }
        }
        assert_eq!(f.ask("a").await.code, Some(code), "{change}");
        *manager.status.write().await = vec![original.clone()];
    }
    assert_eq!(f.asked(), []);
    assert_eq!(f.url("a").await, "https://contoso.sharepoint.com/a");
}

#[tokio::test]
async fn a_mount_or_name_reassigned_during_the_lookup_withdraws_the_answer() {
    for change in ["mount", "name", "sibling"] {
        let f = Fixture::new("onedrive").await;
        let (a, b) = (file("item", "root", "a"), file("other", "root", "b"));
        f.list("drive", "root", &[a.clone(), b.clone()]);
        f.page("drive", "item", "https://contoso.sharepoint.com/a");
        let release = Arc::new(tokio::sync::Notify::new());
        *f.provider.release.lock().unwrap() = Some(release.clone());
        let f = Arc::new(f.writable(|_, _| ()).await);
        let asking = tokio::spawn({
            let f = f.clone();
            async move { f.ask("a").await }
        });
        f.provider.entered.notified().await;
        if change == "mount" {
            f.manager.as_ref().unwrap().status.write().await[0].drive_id = "new".into();
        } else {
            let (target, name) = if change == "name" {
                (a, "moved")
            } else {
                (b, "c")
            };
            let operation = {
                let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
                let object = journal.observe_namespace_file(f.scope(), target).unwrap();
                journal
                    .relocate_namespace_item(object.id, object.revision, "root".into(), name.into())
                    .unwrap()
                    .id
            };
            f.writer
                .as_ref()
                .unwrap()
                .refresh_operation(operation)
                .await
                .unwrap();
        }
        release.notify_one();
        let reply = asking.await.unwrap();
        match change {
            "mount" => assert_eq!(reply.code, Some(Refusal::MountChanged)),
            "name" => assert_eq!(reply.code, Some(Refusal::NotFound)),
            // Unrelated work in the same folder must not spoil the answer.
            _ => assert_eq!(
                reply.url.as_deref(),
                Some("https://contoso.sharepoint.com/a")
            ),
        }
    }
}

#[tokio::test]
async fn the_socket_advertises_and_answers_the_verb() {
    let f = Fixture::new("onedrive").await;
    f.list("drive", "root", &[file("item", "root", "a b")]);
    f.page("drive", "item", "https://contoso.sharepoint.com/a%20b");
    let f = f
        .writable(|journal, scope| {
            let mut new = file(&uuid::Uuid::new_v4().to_string(), "root", "new");
            new.size = 0;
            new.etag = None;
            journal.create_working(scope, new, true, &b""[..]).unwrap();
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
    let capabilities = crate::capabilities(&socket).await.unwrap();
    assert_eq!(capabilities.capabilities.get("item-web-url"), Some(&1));
    let mut stream = tokio::net::UnixStream::connect(&socket).await.unwrap();
    let line = format!(
        "item-web-url {}\n",
        serde_json::to_string(&f.request("a b")).unwrap()
    );
    stream.write_all(line.as_bytes()).await.unwrap();
    let mut wire = String::new();
    stream.read_to_string(&mut wire).await.unwrap();
    assert_eq!(wire, r#"{"url":"https://contoso.sharepoint.com/a%20b"}"#);

    let url = item_web_url(&socket, &f.request("a b")).await.unwrap();
    assert_eq!(url.as_str(), "https://contoso.sharepoint.com/a%20b");
    let refused = item_web_url(&socket, &f.request("new")).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "item has not been uploaded to the cloud yet"
    );
    stop.cancel();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn restarted_mounts_resolve_cached_google_exports_without_refreshing_or_exporting_packages() {
    use sha2::{Digest, Sha256};
    for writable in [false, true] {
        let digest = hex::encode(Sha256::digest(b"doc_1-A"));
        let export = format!("cirrove_export_docx_{digest}");
        let format = "cirrove_format_docx_doc_1-A";

        let f = Fixture::new("googledrive").await;
        f.provider
            .refresh_packages
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut doc = folder("doc_1-A", "root", "Plan.gdoc");
        doc.package = true;
        let mut docx = folder(format, "doc_1-A", "DOCX");
        docx.package = true;
        f.list("drive", "root", std::slice::from_ref(&doc));
        f.list("drive", "doc_1-A", std::slice::from_ref(&docx));
        f.list("drive", format, &[file(&export, format, "Document.docx")]);
        f.remote("drive", doc);
        f.remote("drive", node("root", None, "My Drive", NodeKind::Folder));
        let f = if writable {
            f.writable(|_, _| {}).await
        } else {
            f.mounted().await
        };
        assert_eq!(
            f.url("Plan.gdoc/DOCX/Document.docx").await,
            "https://drive.google.com/open?id=doc_1-A",
            "writable={writable}"
        );
        assert_eq!(
            f.provider
                .children_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "browser resolution triggered package directory fetch/export (writable={writable})"
        );
        let scheduled = f.engine.active_directory_parents();
        assert!(
            !scheduled
                .iter()
                .any(|p| p == "doc_1-A" || p.starts_with("cirrove_format_")),
            "browser resolution registered package/format directory for background export: {scheduled:?} (writable={writable})"
        );
    }
}

#[tokio::test]
async fn pending_atomic_editor_replacement_refuses_temporary_id_until_confirmed() {
    let temp = file("temp-cloud-id", "root", ".report.swp");
    let victim = file("report-cloud-id", "root", "Report.txt");
    let mut shortcut = node(
        "report-link",
        Some("root"),
        "ReportLink",
        NodeKind::Shortcut,
    );
    shortcut.target = Some(Box::new(RemoteRef {
        collection: "drive".into(),
        item: "report-cloud-id".into(),
        kind: Some(NodeKind::File),
    }));
    let f = Fixture::new("onedrive").await;
    f.list("drive", "root", &[temp.clone(), victim.clone(), shortcut]);
    f.remote("drive", victim.clone());
    f.page(
        "drive",
        "temp-cloud-id",
        "https://contoso.sharepoint.com/temp",
    );
    f.page(
        "drive",
        "report-cloud-id",
        "https://contoso.sharepoint.com/report",
    );
    let f = f
        .writable(|journal, scope| {
            journal
                .create_working(scope.clone(), temp, false, &b"abc"[..])
                .unwrap();
            let source = journal
                .namespace_by_remote(&scope, "temp-cloud-id")
                .unwrap()
                .unwrap();
            let target = journal.observe_namespace_file(scope, victim).unwrap();
            journal
                .replace_namespace_file(
                    source.id,
                    source.revision,
                    target.id,
                    target.revision,
                    false,
                )
                .unwrap();
        })
        .await;
    let reply = f.ask("Report.txt").await;
    assert_eq!(
        reply.code,
        Some(Refusal::PendingUpload),
        "pending editor replacement exposed temporary cloud ID"
    );
    assert_eq!(f.ask("ReportLink").await.code, Some(Refusal::PendingUpload));
    assert_eq!(f.asked(), [], "temporary cloud ID must not be queried");

    let operation = {
        let mut journal = f.journal.as_ref().unwrap().lock().unwrap();
        let record = journal.claim_next().unwrap().unwrap();
        let mut confirmed = file("report-cloud-id", "root", "Report.txt");
        confirmed.etag = Some("etag-report-v2".into());
        journal
            .acknowledge(record.id, record.attempt.unwrap(), confirmed)
            .unwrap();
        record.id
    };
    // Before `TransferWorker` finishes checkpoint cleanup and calls
    // `refresh_operation`, the in-memory projection still lags behind the
    // journal receipt. Browser resolution must never query `temp-cloud-id`.
    let before_refresh = f.ask("Report.txt").await;
    assert_ne!(
        before_refresh.url.as_deref(),
        Some("https://contoso.sharepoint.com/temp"),
        "acknowledged replacement queried obsolete temporary cloud ID before projection refresh"
    );
    assert_eq!(
        before_refresh.url.as_deref(),
        Some("https://contoso.sharepoint.com/report")
    );
    assert_eq!(f.asked(), [key("drive", "report-cloud-id")]);
    assert_eq!(
        f.url("ReportLink").await,
        "https://contoso.sharepoint.com/report"
    );
    assert_eq!(f.asked(), [key("drive", "report-cloud-id")]);

    f.writer
        .as_ref()
        .unwrap()
        .refresh_operation(operation)
        .await
        .unwrap();
    assert_eq!(
        f.url("Report.txt").await,
        "https://contoso.sharepoint.com/report"
    );
    assert_eq!(f.asked(), [key("drive", "report-cloud-id")]);
}

#[tokio::test]
async fn provider_metadata_refresh_reassigning_name_during_lookup_withdraws_the_answer() {
    for writable in [false, true] {
        let f = Fixture::new("onedrive").await;
        f.list("drive", "root", &[file("item-a", "root", "Report.txt")]);
        f.page("drive", "item-a", "https://contoso.sharepoint.com/a");
        f.page("drive", "item-b", "https://contoso.sharepoint.com/b");
        let release = Arc::new(tokio::sync::Notify::new());
        *f.provider.release.lock().unwrap() = Some(release.clone());
        let f = if writable {
            f.writable(|_, _| {}).await
        } else {
            f.mounted().await
        };
        let request = serde_json::to_string(&f.request("Report.txt")).unwrap();
        let manager = f.manager.clone();
        let asking = tokio::spawn(async move { handle(&request, manager.as_deref()).await });
        f.provider.entered.notified().await;
        // Independent metadata refresh replaces Report.txt with item-b without
        // advancing the UploadJournal frontier.
        f.list("drive", "root", &[file("item-b", "root", "Report.txt")]);
        release.notify_one();
        let reply = asking.await.unwrap();
        assert_eq!(
            reply.code,
            Some(Refusal::MountChanged),
            "metadata refresh during lookup returned stale item-a page (writable={writable})"
        );
    }
}

#[tokio::test]
async fn provider_metadata_refresh_removing_name_during_lookup_reports_not_found() {
    for writable in [false, true] {
        let f = Fixture::new("onedrive").await;
        f.list("drive", "root", &[file("item-a", "root", "Report.txt")]);
        f.page("drive", "item-a", "https://contoso.sharepoint.com/a");
        let release = Arc::new(tokio::sync::Notify::new());
        *f.provider.release.lock().unwrap() = Some(release.clone());
        let f = if writable {
            f.writable(|_, _| {}).await
        } else {
            f.mounted().await
        };
        let request = serde_json::to_string(&f.request("Report.txt")).unwrap();
        let manager = f.manager.clone();
        let asking = tokio::spawn(async move { handle(&request, manager.as_deref()).await });
        f.provider.entered.notified().await;
        f.list("drive", "root", &[]);
        release.notify_one();
        let reply = asking.await.unwrap();
        assert_eq!(
            reply.code,
            Some(Refusal::NotFound),
            "disappearing selection during lookup must report NotFound (writable={writable})"
        );
    }
}

#[tokio::test]
async fn writable_oversized_directory_supports_browser_lookup_and_detects_reassignment() {
    let mut entries: Vec<Node> = (0..10_000)
        .map(|i| file(&format!("item-{i:05}"), "root", &format!("file-{i:05}.txt")))
        .collect();
    let hidden = entries[0].clone();
    entries.push(file("report-a", "root", "Report.txt"));

    let f = Fixture::new("onedrive").await;
    f.list("drive", "root", &entries);
    f.page(
        "drive",
        "report-a",
        "https://contoso.sharepoint.com/report-a",
    );
    f.page(
        "drive",
        "report-b",
        "https://contoso.sharepoint.com/report-b",
    );
    f.page(
        "drive",
        "item-00000",
        "https://contoso.sharepoint.com/renamed",
    );
    let f = f
        .writable(move |journal, scope| {
            let observed = journal.observe_namespace_file(scope, hidden).unwrap();
            journal
                .relocate_namespace_item(
                    observed.id,
                    observed.revision,
                    "root".into(),
                    "Renamed.txt".into(),
                )
                .unwrap();
        })
        .await;

    assert_eq!(
        f.url("Report.txt").await,
        "https://contoso.sharepoint.com/report-a"
    );
    assert_eq!(f.asked(), [key("drive", "report-a")]);
    assert_eq!(
        f.url("Renamed.txt").await,
        "https://contoso.sharepoint.com/renamed"
    );
    assert_eq!(f.asked(), [key("drive", "item-00000")]);
    assert_eq!(f.ask("file-00000.txt").await.code, Some(Refusal::NotFound));

    // Concurrent reassignment inside the 10,001-entry directory must still be caught.
    let _ = tokio::time::timeout(Duration::ZERO, f.provider.entered.notified()).await;
    let release = Arc::new(tokio::sync::Notify::new());
    *f.provider.release.lock().unwrap() = Some(release.clone());
    let request = serde_json::to_string(&f.request("Report.txt")).unwrap();
    let manager = f.manager.clone();
    let asking = tokio::spawn(async move { handle(&request, manager.as_deref()).await });
    f.provider.entered.notified().await;
    let mut reassigned = entries;
    *reassigned.last_mut().unwrap() = file("report-b", "root", "Report.txt");
    f.list("drive", "root", &reassigned);
    release.notify_one();
    let reply = asking.await.unwrap();
    assert_eq!(reply.code, Some(Refusal::MountChanged));
}

#[tokio::test]
async fn intermediate_folder_shortcut_preserves_writable_local_overlay() {
    let f = Fixture::new("onedrive").await;
    let remote_folder = folder("remote-folder", "root", "Projects");
    let original_child = file("child-cloud-id", "remote-folder", "Original.txt");
    let mut shortcut = node(
        "folder-link",
        Some("root"),
        "ProjectsLink",
        NodeKind::Shortcut,
    );
    shortcut.target = Some(Box::new(RemoteRef {
        collection: "drive".into(),
        item: "remote-folder".into(),
        kind: Some(NodeKind::Folder),
    }));
    f.list("drive", "root", &[remote_folder.clone(), shortcut]);
    f.list(
        "drive",
        "remote-folder",
        std::slice::from_ref(&original_child),
    );
    f.remote("drive", remote_folder);
    f.page(
        "drive",
        "child-cloud-id",
        "https://contoso.sharepoint.com/child",
    );
    let f = f
        .writable(move |journal, scope| {
            // Locally created folder acknowledged with provider ID `remote-folder`
            // keeps its stable local identity `local-...` while local edits remain inside it.
            let created = journal
                .create_namespace_directory(scope.clone(), "root".into(), "Projects".into())
                .unwrap();
            let dir_op = journal.claim_mutation().unwrap().unwrap();
            journal
                .acknowledge_mutation(
                    dir_op.id,
                    dir_op.attempt.unwrap(),
                    MutationReceipt::Upsert(folder("remote-folder", "root", "Projects")),
                )
                .unwrap();

            let mut child_in_local = original_child;
            child_in_local.parent_id = Some(created.node.id.clone());
            let observed = journal
                .observe_namespace_file(scope.clone(), child_in_local)
                .unwrap();
            journal
                .relocate_namespace_item(
                    observed.id,
                    observed.revision,
                    created.node.id.clone(),
                    "Renamed.txt".into(),
                )
                .unwrap();

            let mut pending = file("unused", &created.node.id, "Pending.txt");
            pending.size = 0;
            pending.etag = None;
            journal
                .create_working(scope, pending, true, &b""[..])
                .unwrap();
        })
        .await;

    assert_eq!(
        f.url("ProjectsLink/Renamed.txt").await,
        "https://contoso.sharepoint.com/child"
    );
    assert_eq!(f.asked(), [key("drive", "child-cloud-id")]);
    assert_eq!(
        f.ask("ProjectsLink/Original.txt").await.code,
        Some(Refusal::NotFound)
    );
    assert_eq!(
        f.ask("ProjectsLink/Pending.txt").await.code,
        Some(Refusal::PendingUpload)
    );
}

#[tokio::test]
async fn nextcloud_uncached_directory_during_recheck_reports_unavailable_not_absent() {
    use cirrove_core::{Change, Checkpoint};
    for writable in [false, true] {
        let f = Fixture::new("nextcloud").await;
        let mut root = node("root", None, "Fixture", NodeKind::Folder);
        root.etag = Some("etag-1".into());
        let sub = folder("10", "root", "Docs");
        let report = file("42", "10", "Report.txt");
        f.list("drive", "root", std::slice::from_ref(&sub));
        f.list("drive", "10", std::slice::from_ref(&report));
        f.remote("drive", report);
        let release = Arc::new(tokio::sync::Notify::new());
        *f.provider.release.lock().unwrap() = Some(release.clone());
        let f = if writable {
            f.writable(|_, _| {}).await
        } else {
            f.mounted().await
        };
        // Pause inside `confirm` (`node` lookup for Nextcloud). Let's pause via `nodes` or wrap `item_web_url`:
        // `Fake::item_web_url` pauses on `release` before returning `Ok(None)`, then `nextcloud_url` calls `confirm`.
        let request = serde_json::to_string(&f.request("Docs/Report.txt")).unwrap();
        let manager = f.manager.clone();
        let asking = tokio::spawn(async move { handle(&request, manager.as_deref()).await });
        f.provider.entered.notified().await;
        // Simulate a root-only Nextcloud poll resetting cached directory snapshots
        // while keeping a completed root feed cursor.
        let mut store = f.store();
        store.begin_snapshot(&f.scope()).unwrap();
        store
            .stage(
                &f.scope(),
                None,
                &ChangePage {
                    changes: vec![Change::Upsert(root), Change::Upsert(sub)],
                    checkpoint: Checkpoint::Complete(Cursor("etag-2".into())),
                },
            )
            .unwrap();
        release.notify_one();
        let reply = asking.await.unwrap();
        assert_eq!(
            reply.code,
            Some(Refusal::Unavailable),
            "root-only cursor with invalidated directory snapshot falsely reported absence (writable={writable})"
        );
    }
}

#[tokio::test]
async fn icloud_browser_requests_only_open_drive_without_fetching_cold_package_contents() {
    for writable in [false, true] {
        let f = Fixture::new("icloud").await;
        let mut deck = folder("pkg-1", "root", "Deck.key");
        deck.package = true;
        f.list("drive", "root", std::slice::from_ref(&deck));
        let f = if writable {
            f.writable(|_, _| {}).await
        } else {
            f.mounted().await
        };
        f.page("drive", "pkg-1", "https://www.icloud.com/iclouddrive");
        assert_eq!(
            f.url("Deck.key").await,
            "https://www.icloud.com/iclouddrive"
        );
        assert_eq!(f.asked(), [key("drive", "pkg-1")]);
        let reply = f.ask("Deck.key/Index.zip").await;
        assert_eq!(
            reply.code,
            Some(Refusal::NotFound),
            "uncached iCloud package descendant (writable={writable})"
        );
        assert_eq!(
            f.provider
                .children_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "iCloud browser request triggered package children fetch (writable={writable})"
        );
        assert!(f.provider.looked_up.lock().unwrap().is_empty());
        assert!(f.asked().is_empty());
    }
}

#[tokio::test]
async fn icloud_browser_opens_drive_for_already_cached_package_artifact_without_fetching_cold_packages()
 {
    for writable in [false, true] {
        let f = Fixture::new("icloud").await;
        let source_id = "FILE::com.apple.CloudDocs::pkg-1";
        let cold_id = "FILE::com.apple.CloudDocs::pkg-2";
        let mut deck = folder(source_id, "root", "Deck.key");
        deck.package = true;
        let mut cold = folder(cold_id, "root", "Unopened.pages");
        cold.package = true;
        let cached_artifact = file(
            &format!("icloud-artifact:{source_id}"),
            source_id,
            "Deck.key",
        );
        f.list("drive", "root", &[deck, cold]);
        f.list("drive", source_id, std::slice::from_ref(&cached_artifact));
        let f = if writable {
            f.writable(|_, _| {}).await
        } else {
            f.mounted().await
        };
        f.page("drive", source_id, "https://www.icloud.com/iclouddrive/");
        assert_eq!(
            f.url("Deck.key/Deck.key").await,
            "https://www.icloud.com/iclouddrive/"
        );
        assert_eq!(
            f.asked(),
            [key("drive", source_id)],
            "cached iCloud package artifact must unwrap to source FILE ID (writable={writable})"
        );
        let cold_reply = f.ask("Unopened.pages/Unopened.pages").await;
        assert_eq!(
            cold_reply.code,
            Some(Refusal::NotFound),
            "cold sibling package must stay uncached (writable={writable})"
        );
        assert_eq!(
            f.provider
                .children_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "browser lookup must never trigger cold package children fetch (writable={writable})"
        );
        assert!(f.asked().is_empty());
    }
}

#[tokio::test]
async fn plugin_browser_pages_require_the_exact_verified_origin() {
    let provider = "ext.vendor.storage";
    let origin = "https://cloud.example.test:8443";
    let page = format!("{origin}/item?q=private");
    let f = Fixture::new(provider).await;
    f.list("drive", "root", &[file("item", "root", "a")]);
    f.page("drive", "item", &page);
    let f = f.mounted().await;
    let reply = f.ask("a").await;
    assert_eq!(reply.server.as_deref(), Some(origin));
    assert_eq!(reply.url.as_deref(), Some(page.as_str()));
    assert!(validate_browser_url(provider, Some(origin), &page).is_some());
    for server in [
        None,
        Some("https://cloud.example.test"),
        Some("https://cloud.example.test:8443/item"),
    ] {
        assert!(validate_browser_url(provider, server, &page).is_none());
    }
    for raw in [
        "http://cloud.example.test/a",
        "https://@cloud.example.test/a",
        "https://user:pw@cloud.example.test/a",
        "https:///bad",
        "https://host:0/",
        &format!("{origin}/{}", "x".repeat(2048)),
        &format!("{origin}/{}", "é".repeat(400)),
    ] {
        f.page("drive", "item", raw);
        assert_eq!(f.ask("a").await.code, Some(Refusal::UntrustedUrl));
    }
}

#[tokio::test]
async fn drawings_formats_and_cached_exports_open_only_the_source() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new("googledrive").await;
    let mut drawing = folder("draw1", "root", "Map.gdraw");
    drawing.package = true;
    f.list("drive", "root", &[drawing]);
    let mut formats = vec![];
    for (name, kind) in [("SVG", "svg"), ("PNG", "png"), ("PDF", "drawing_pdf")] {
        let id = format!("cirrove_format_{kind}_draw1");
        let mut format = folder(&id, "draw1", name);
        format.package = true;
        formats.push(format);
        let export = format!(
            "cirrove_export_{kind}_{}",
            hex::encode(Sha256::digest(b"draw1"))
        );
        f.list("drive", &id, &[file(&export, &id, "export")]);
    }
    f.list("drive", "draw1", &formats);
    let page = "https://docs.google.com/drawings/d/draw1/edit";
    f.page("drive", "draw1", page);
    let f = f.mounted().await;
    for format in formats {
        let path = format!("Map.gdraw/{}", format.name);
        assert_eq!(f.url(&path).await, page);
        assert_eq!(f.url(&format!("{path}/export")).await, page);
    }
    assert_eq!(f.asked(), vec![key("drive", "draw1"); 6]);
    assert_eq!(
        f.provider
            .children_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert!(
        !f.engine
            .active_directory_parents()
            .iter()
            .any(|id| id == "draw1" || id.starts_with("cirrove_format_"))
    );
}
