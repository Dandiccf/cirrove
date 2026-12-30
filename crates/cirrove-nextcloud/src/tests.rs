#![allow(clippy::unwrap_used)]

use super::*;
use cirrove_core::StaticToken;
use secrecy::SecretString;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

pub(super) const HOME: &str = "/cloud/remote.php/dav/files/canonical/";
pub(super) const OLD: &str = "/cloud/remote.php/dav/files/canonical/Report.txt";
pub(super) const NEW: &str = "/cloud/remote.php/dav/files/canonical/New%20Report.txt";

pub(super) struct Step {
    method: &'static str,
    path: &'static str,
    depth: Option<&'static str>,
    pub(super) status: u16,
    response_headers: &'static str,
    response: String,
    expected_headers: Vec<(&'static str, &'static str)>,
    expected_body: Option<&'static str>,
    destination: Option<&'static str>,
}

impl Step {
    pub(super) fn expect_request(
        mut self,
        headers: &[(&'static str, &'static str)],
        body: Option<&'static str>,
    ) -> Self {
        self.expected_headers = headers.to_vec();
        self.expected_body = body;
        self
    }

    pub(super) fn expect_destination(mut self, path: &'static str) -> Self {
        self.destination = Some(path);
        self
    }
}

pub(super) fn exchange(
    method: &'static str,
    path: &'static str,
    status: u16,
    response_headers: &'static str,
    response: impl Into<String>,
) -> Step {
    Step {
        method,
        path,
        status,
        response_headers,
        response: response.into(),
        depth: None,
        expected_headers: Vec::new(),
        expected_body: None,
        destination: None,
    }
}

pub(super) fn dav(
    method: &'static str,
    path: &'static str,
    depth: Option<&'static str>,
    body: String,
) -> Step {
    Step {
        depth,
        ..exchange(method, path, 207, "", body)
    }
}

pub(super) fn multistatus(rows: &[String]) -> String {
    format!(
        r#"<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">{}</d:multistatus>"#,
        rows.join("")
    )
}

pub(super) fn row(path: &str, id: &str, kind: &str, etag: &str, size: usize) -> String {
    format!(
        "<d:response><d:href>{path}</d:href><d:propstat><d:prop>\
        <oc:fileid>{id}</oc:fileid><d:resourcetype>{kind}</d:resourcetype>\
        <d:getetag>&quot;{etag}&quot;</d:getetag><d:getcontentlength>{size}</d:getcontentlength>\
        <d:getlastmodified>Fri, 02 Jan 2026 03:04:05 GMT</d:getlastmodified>\
        </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

pub(super) fn root() -> String {
    row(HOME, "3", "<d:collection/>", "home", 0)
}
pub(super) fn file(path: &str, id: &str) -> String {
    row(path, id, "", "rev1", 4)
}

async fn request(stream: &mut TcpStream) -> (String, String) {
    let mut buffer = Vec::new();
    let header_end = loop {
        let mut bytes = [0; 1024];
        let count = stream.read(&mut bytes).await.unwrap();
        assert!(count > 0);
        buffer.extend_from_slice(&bytes[..count]);
        assert!(buffer.len() <= 65_536);
        if let Some(position) = buffer.windows(4).position(|line| line == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let headers = String::from_utf8(buffer[..header_end].to_vec()).unwrap();
    let length: usize = header(&headers, "content-length")
        .unwrap_or("0")
        .parse()
        .unwrap();
    let mut body = buffer.split_off(header_end);
    let received = body.len();
    assert!(length <= 65536 && received <= length);
    body.resize(length, 0);
    stream.read_exact(&mut body[received..]).await.unwrap();
    (headers, String::from_utf8(body).unwrap())
}

fn header<'a>(headers: &'a str, key: &str) -> Option<&'a str> {
    headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(name, value)| name.eq_ignore_ascii_case(key).then_some(value.trim()))
}

pub(super) async fn fixture(steps: Vec<Step>) -> (NextcloudProvider, Scope, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let instance =
        Instance::parse_loopback(&format!("http://{}/cloud", listener.local_addr().unwrap()))
            .unwrap();
    let task = tokio::spawn(async move {
        for step in steps {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let (headers, body) = request(&mut stream).await;
            assert_eq!(
                headers.lines().next().unwrap(),
                format!("{} {} HTTP/1.1", step.method, step.path)
            );
            assert_eq!(
                header(&headers, "authorization"),
                Some("Basic bG9naW46c2VjcmV0")
            );
            assert_eq!(header(&headers, "depth"), step.depth);
            for (name, value) in &step.expected_headers {
                assert_eq!(header(&headers, name), Some(*value), "{name}");
            }
            if let Some(expected) = step.expected_body {
                assert_eq!(body, expected);
            }
            if let Some(path) = step.destination {
                let authority = header(&headers, "host").unwrap();
                assert_eq!(
                    header(&headers, "destination"),
                    Some(format!("http://{authority}{path}").as_str())
                );
            }
            if step.method == "SEARCH" && step.expected_body.is_none() {
                assert!(body.contains("<d:href>/files/canonical</d:href>"));
                assert!(body.contains("<d:literal>75</d:literal>"));
            }
            if step.method == "GET" && step.expected_headers.is_empty() {
                assert_eq!(header(&headers, "if-match"), Some("\"rev1\""));
                assert_eq!(header(&headers, "range"), Some("bytes=1-3"));
            }
            let reply = format!(
                "HTTP/1.1 {} Synthetic\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
                step.status,
                step.response.len(),
                step.response_headers
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
            stream.write_all(step.response.as_bytes()).await.unwrap();
        }
    });
    let provider = NextcloudProvider::new(
        "account".into(),
        "home".into(),
        instance,
        "login".into(),
        "canonical".into(),
        Arc::new(StaticToken(SecretString::from("secret"))),
    )
    .unwrap();
    let scope = provider.scope.clone();
    (provider, scope, task)
}

#[test]
fn instance_paths_preserve_subdir_and_reject_mismatched_home_or_encoded_traversal() {
    let instance = Instance::parse("https://cloud.example.test/next%20cloud").unwrap();
    assert_eq!(
        instance.as_str(),
        "https://cloud.example.test/next%20cloud/"
    );
    let home = instance
        .endpoint(&["remote.php", "dav", "files", "a@example.test", ""])
        .unwrap();
    let href = format!("{}%E2%98%85%20%25.txt", home.as_str());
    assert_eq!(instance.href_path(&href, &home).unwrap(), ["★ %.txt"]);
    assert!(
        instance
            .href_path(
                &href.replace("cloud.example.test", "different.example.test"),
                &home
            )
            .is_err()
    );
    let foreign_home = instance
        .endpoint(&["remote.php", "dav", "files", "unrelated", "★ %.txt"])
        .unwrap();
    assert!(instance.href_path(foreign_home.as_str(), &home).is_err());
    assert!(
        instance
            .href_path(&format!("{}%2E%2E/other", home.as_str()), &home)
            .is_err()
    );
    assert!(
        instance
            .href_path(&format!("{}sub%2ffile", home.as_str()), &home)
            .is_err()
    );
    assert!(Instance::parse("http://127.0.0.1/nextcloud").is_err());
    assert!(Instance::parse("https://cloud.example.test/some/%2e%2e/site").is_err());
    assert!(Instance::parse("https://name:password@cloud.example.test").is_err());
    assert!(Instance::parse_loopback("http://192.0.2.1/nextcloud").is_err());
}

#[tokio::test]
async fn root_feed_checks_credentials_and_leaves_listing_on_demand() {
    let (provider, scope, task) = fixture(vec![
        dav("PROPFIND", HOME, Some("0"), multistatus(&[root()])),
        dav("PROPFIND", HOME, Some("0"), multistatus(&[root()])),
        dav(
            "PROPFIND",
            HOME,
            Some("1"),
            multistatus(&[root(), file(OLD, "75")]),
        ),
    ])
    .await;
    let cancel = CancellationToken::new();
    let initial = provider.changes(&scope, None, &cancel).await.unwrap();
    assert!(matches!(&initial.changes[..], [Change::Upsert(root)] if root.id == ROOT_ID));
    assert!(
        provider
            .changes(&scope, Some(initial.checkpoint.cursor()), &cancel)
            .await
            .unwrap()
            .changes
            .is_empty()
    );
    assert!(provider.unknown_directories_require_fetch());
    let listing = provider
        .children(&scope, ROOT_ID, None, &cancel)
        .await
        .unwrap();
    assert_eq!(listing.nodes[0].id, "75");
    assert_eq!(listing.nodes[0].name, "Report.txt");
    assert_eq!(listing.nodes[0].parent_id.as_deref(), Some(ROOT_ID));
    assert!(listing.next.is_none());
    task.await.unwrap();
}

#[tokio::test]
async fn moved_file_uses_its_id_and_reads_only_verified_ranges() {
    let (provider, scope, task) = fixture(vec![
        dav(
            "PROPFIND",
            HOME,
            Some("1"),
            multistatus(&[root(), file(OLD, "75")]),
        ),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[file(OLD, "76")])),
        dav(
            "SEARCH",
            "/cloud/remote.php/dav/",
            None,
            multistatus(&[file(NEW, "75")]),
        ),
        dav("PROPFIND", NEW, Some("0"), multistatus(&[file(NEW, "75")])),
        Step {
            method: "GET",
            path: NEW,
            depth: None,
            status: 206,
            response_headers: "ETag: \"rev1\"\r\nContent-Range: bytes 1-3/4\r\n",
            response: "bcd".into(),
            expected_headers: Vec::new(),
            expected_body: None,
            destination: None,
        },
        dav("PROPFIND", NEW, Some("0"), multistatus(&[file(NEW, "75")])),
        dav("PROPFIND", NEW, Some("0"), multistatus(&[file(NEW, "75")])),
        Step {
            method: "GET",
            path: NEW,
            depth: None,
            status: 206,
            response_headers: "ETag: \"rev1\"\r\nContent-Range: bytes 1-3/4\r\n",
            response: "BAD".into(),
            expected_headers: Vec::new(),
            expected_body: None,
            destination: None,
        },
        dav("PROPFIND", NEW, Some("0"), multistatus(&[file(NEW, "77")])),
    ])
    .await;
    let cancel = CancellationToken::new();
    let listing = provider
        .children(&scope, ROOT_ID, None, &cancel)
        .await
        .unwrap();
    let old_node = &listing.nodes[0];
    assert_eq!(
        provider
            .read_range(&scope, old_node, 1, 20, &cancel)
            .await
            .unwrap(),
        b"bcd"
    );
    assert!(matches!(
        provider.read_range(&scope, old_node, 1, 3, &cancel).await,
        Err(ProviderError::VersionChanged)
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn fresh_adapter_recovers_stable_ids_and_rejects_bad_range() {
    let (provider, scope, task) = fixture(vec![
        dav(
            "SEARCH",
            "/cloud/remote.php/dav/",
            None,
            multistatus(&[file(OLD, "75")]),
        ),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[file(OLD, "75")])),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[file(OLD, "75")])),
        Step {
            method: "GET",
            path: OLD,
            depth: None,
            status: 206,
            response_headers: "ETag: \"rev1\"\r\nContent-Range: bytes 0-2/4\r\n",
            response: "abc".into(),
            expected_headers: Vec::new(),
            expected_body: None,
            destination: None,
        },
    ])
    .await;
    let cancel = CancellationToken::new();
    let node = provider.node(&scope, "75", &cancel).await.unwrap();
    assert_eq!(node.id, "75");
    assert!(matches!(
        provider.read_range(&scope, &node, 1, 3, &cancel).await,
        Err(ProviderError::Protocol(_))
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn home_verification_requires_a_single_owned_collection_at_depth_zero() {
    for (owner, collection, accepted) in [
        ("canonical", true, true),
        ("another", true, false),
        ("", true, false),
        ("canonical", false, false),
    ] {
        let entry = if collection { root() } else { file(HOME, "3") };
        let owned = entry.replace(
            "<d:prop>",
            &format!("<d:prop><oc:owner-id>{owner}</oc:owner-id>"),
        );
        let (provider, scope, task) = fixture(vec![dav(
            "PROPFIND",
            HOME,
            Some("0"),
            multistatus(&[owned]),
        )])
        .await;
        let result = provider.check_home(&scope, &CancellationToken::new()).await;
        assert_eq!(
            result.is_ok(),
            accepted,
            "home verification must use the exact owned root"
        );
        task.await.unwrap();
    }
}

#[tokio::test]
async fn watch_ignores_empty_and_repeated_tags_and_propagates_throttling() {
    use cirrove_core::notifications::{ChangeHintSender, NotificationState};
    let mut steps = Vec::new();
    for tag in ["", "one", "one", "", "two", "two", "three"] {
        let home = row(HOME, "3", "<d:collection/>", tag, 0);
        steps.push(dav("PROPFIND", HOME, Some("0"), multistatus(&[home])));
    }
    let mut throttle = dav("PROPFIND", HOME, Some("0"), String::new());
    throttle.status = 429;
    throttle.response_headers = "Retry-After: 7\r\n";
    steps.push(throttle);
    let (provider, scope, server) = fixture(steps).await;
    let (hints, receiver) = ChangeHintSender::channel();
    let result = provider
        .with_watch_interval(Duration::from_millis(10))
        .watch_changes(&scope, hints, &CancellationToken::new())
        .await;
    assert!(
        matches!(result,Err(ProviderError::Throttled(wait)) if wait==Duration::from_secs(7)),
        "watch did not propagate Retry-After"
    );
    server.await.unwrap();
    let hint = *receiver.borrow();
    assert_eq!(hint.state, NotificationState::Connected);
    assert_eq!(hint.generation, 3);
}

#[tokio::test]
async fn watch_cancels_during_long_sleep_and_releases_background_slot() {
    use cirrove_core::notifications::ChangeHintSender;
    let home = root().replace(
        "<d:getetag>&quot;home&quot;</d:getetag>",
        "<oc:etag>home</oc:etag>",
    );
    let (provider, scope, server) =
        fixture(vec![dav("PROPFIND", HOME, Some("0"), multistatus(&[home]))]).await;
    let (hints, mut receiver) = ChangeHintSender::channel();
    let cancel = CancellationToken::new();
    let watch = provider.watch_changes(&scope, hints, &cancel);
    let stop = async {
        assert!(
            receiver.changed().await.is_ok(),
            "watch ended before baseline"
        );
        assert_eq!(receiver.borrow().generation, 1);
        let _slot = provider
            .budget
            .acquire(Priority::Background, &cancel)
            .await
            .unwrap();
        cancel.cancel();
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(2), async { tokio::join!(watch, stop) })
            .await
            .unwrap();
    assert!(matches!(result, Err(ProviderError::Cancelled)));
    server.await.unwrap();
}

#[tokio::test]
async fn access_reports_only_successful_permissions_including_empty_masks() {
    use cirrove_core::ItemRights;
    let mask = |row: String, flags: &str| {
        row.replace(
            "<d:prop>",
            &format!("<d:prop><oc:permissions>{flags}</oc:permissions>"),
        )
    };
    let (provider, scope, task) = fixture(vec![
        dav(
            "PROPFIND",
            HOME,
            Some("0"),
            multistatus(&[mask(root(), "RGCKM")]),
        ),
        dav(
            "SEARCH",
            "/cloud/remote.php/dav/",
            None,
            multistatus(&[file(OLD, "75")]),
        ),
        dav(
            "PROPFIND",
            OLD,
            Some("0"),
            multistatus(&[mask(file(OLD, "75"), "RNDCSK")]),
        ),
        dav(
            "PROPFIND",
            OLD,
            Some("0"),
            multistatus(&[mask(file(OLD, "75"), "")]),
        ),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[file(OLD, "75")])),
    ])
    .await;
    for (id, rights) in [
        (
            ROOT_ID,
            Some(ItemRights {
                add: true,
                edit: false,
                delete: false,
            }),
        ),
        (
            "75",
            Some(ItemRights {
                add: false,
                edit: true,
                delete: true,
            }),
        ),
        (
            "75",
            Some(ItemRights {
                add: false,
                edit: false,
                delete: false,
            }),
        ),
        ("75", None),
    ] {
        let (node, state) = provider
            .access_metadata(&scope, id, "", &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(node.id, id);
        assert_eq!(state.item_rights, rights);
    }
    task.await.unwrap();
}

#[tokio::test]
async fn configured_front_controller_is_used_for_verified_web_and_sharing_pages() {
    let entry = || multistatus(&[file(OLD, "75")]);
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", "/cloud/remote.php/dav/", None, entry()),
        dav("PROPFIND", OLD, Some("0"), entry()),
        dav("PROPFIND", OLD, Some("0"), entry()),
    ])
    .await;
    let provider = provider.with_index_php_urls(true);
    let cancel = CancellationToken::new();
    let web = provider.item_web_url(&scope, "75", &cancel).await.unwrap();
    assert!(
        web.as_deref()
            .is_some_and(|url| url.ends_with("/cloud/index.php/f/75")),
        "configured browser page missing"
    );
    let sharing = provider
        .item_sharing(&scope, "75", "", &cancel)
        .await
        .unwrap();
    assert!(sharing.url == web);
    task.await.unwrap();
}

#[tokio::test]
async fn watch_returns_transport_errors_to_the_supervisor() {
    use cirrove_core::notifications::ChangeHintSender;
    for status in [401, 503] {
        let mut step = dav("PROPFIND", HOME, Some("0"), String::new());
        step.status = status;
        let (provider, scope, server) = fixture(vec![step]).await;
        let (hints, receiver) = ChangeHintSender::channel();
        let result = provider
            .watch_changes(&scope, hints, &CancellationToken::new())
            .await;
        assert!(
            matches!(
                (status, result),
                (401, Err(ProviderError::Authentication)) | (503, Err(ProviderError::Unavailable))
            ),
            "watch lost transport failure"
        );
        assert_eq!(receiver.borrow().generation, 0);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn write_admission_requires_the_requested_operation_on_the_current_file() {
    use cirrove_core::WriteTargetOperation::*;
    let cases = [
        ("RDN", EditContent, false),
        ("RDN", Rename, true),
        ("RDN", Move, false),
        ("RDN", Remove, true),
        ("RW", EditContent, true),
        ("RW", Rename, false),
        ("RV", Move, true),
        ("RW", Remove, false),
        ("RSD", Remove, false),
        ("RMD", Remove, false),
    ];
    let mut steps = vec![
        dav(
            "SEARCH",
            "/cloud/remote.php/dav/",
            None,
            multistatus(&[file(OLD, "75")]),
        ),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[file(OLD, "75")])),
    ];
    for (flags, _, _) in cases {
        let row = file(OLD, "75").replace("<d:prop>", &format!(
            r#"<d:prop xmlns:nc="http://nextcloud.org/ns"><oc:permissions>{flags}</oc:permissions><nc:mount-type/><nc:is-mount-root>false</nc:is-mount-root>"#
        ));
        steps.push(dav("PROPFIND", OLD, Some("0"), multistatus(&[row])));
    }
    let (provider, scope, task) = fixture(steps).await;
    let cancel = CancellationToken::new();
    let node = provider.node(&scope, "75", &cancel).await.unwrap();
    for (flags, operation, allowed) in cases {
        let result = provider
            .validate_write_target_for(&scope, &node, operation, &cancel)
            .await;
        assert!(
            matches!(
                (allowed, result),
                (true, Ok(())) | (false, Err(ProviderError::Permission))
            ),
            "{flags} {operation:?}"
        );
    }
    task.await.unwrap();
}
