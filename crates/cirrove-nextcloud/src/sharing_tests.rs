#![allow(clippy::unwrap_used)]
use super::*;
use cirrove_core::{
    StaticToken,
    sharing::{
        ShareAccess, ShareAudience, ShareConfirmation, ShareError, ShareLinkParams, ShareTargetKind,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn dav_entry(href: &str, id: &str, etag: &str, collection: bool) -> String {
    let kind = if collection { "<d:collection/>" } else { "" };
    let length = if collection {
        ""
    } else {
        "<d:getcontentlength>12</d:getcontentlength>"
    };
    format!(
        r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns">
  <d:response>
    <d:href>{href}</d:href>
    <d:propstat>
      <d:prop>
        <oc:fileid>{id}</oc:fileid>
        <d:resourcetype>{kind}</d:resourcetype>
        <d:getetag>{etag}</d:getetag>
        {length}
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#
    )
}

async fn read_http(stream: &mut TcpStream) -> (String, String) {
    let mut buffer = Vec::new();
    let header_end = loop {
        let mut chunk = [0u8; 1024];
        let count = stream.read(&mut chunk).await.unwrap();
        assert!(count > 0);
        buffer.extend_from_slice(&chunk[..count]);
        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8(buffer[..header_end].to_vec()).unwrap();
    let length: usize = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(k, v)| k.eq_ignore_ascii_case("content-length").then_some(v.trim()))
        .unwrap_or("0")
        .parse()
        .unwrap();
    let mut body = buffer.split_off(header_end);
    while body.len() < length {
        let mut chunk = [0u8; 1024];
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        body.extend_from_slice(&chunk[..n]);
    }
    (headers, String::from_utf8(body).unwrap())
}

#[tokio::test]
async fn nextcloud_disables_path_based_ocs_link_creation_and_returns_fileid_browser_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let base = format!("{origin}/cloud");
    let instance = Instance::parse_loopback(&base).unwrap();
    let provider = NextcloudProvider::new(
        "acc".into(),
        "nc".into(),
        instance,
        "login".into(),
        "alice".into(),
        Arc::new(StaticToken(secrecy::SecretString::from("secret"))),
    )
    .unwrap();
    let scope = Scope {
        account: "acc".into(),
        provider: PROVIDER_ID.into(),
        collection: "nc".into(),
    };
    let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let posts_seen = posts.clone();
    let server = tokio::spawn(async move {
        let root_entry = dav_entry("/cloud/remote.php/dav/files/alice/", "1", "\"root\"", true);
        let file_entry = dav_entry(
            "/cloud/remote.php/dav/files/alice/Report.pdf",
            "42",
            "\"etag-1\"",
            false,
        );
        for expected in [
            (
                "PROPFIND",
                "/cloud/remote.php/dav/files/alice/",
                &root_entry,
            ),
            ("SEARCH", "/cloud/remote.php/dav/", &file_entry),
            (
                "PROPFIND",
                "/cloud/remote.php/dav/files/alice/Report.pdf",
                &file_entry,
            ),
        ] {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let (headers, _) = read_http(&mut stream).await;
            let first = headers.lines().next().unwrap();
            if first.starts_with("POST ") {
                posts_seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            assert_eq!(first, format!("{} {} HTTP/1.1", expected.0, expected.1));
            if expected.0 == "PROPFIND" {
                let depth = headers
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find_map(|(k, v)| k.eq_ignore_ascii_case("depth").then_some(v.trim()));
                assert_eq!(depth, Some("0"));
            }
            let payload = expected.2;
            let wire = format!(
                "HTTP/1.1 207 Multi-Status\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            stream.write_all(wire.as_bytes()).await.unwrap();
        }
    });

    let cancel = CancellationToken::new();
    let root_inquiry = provider
        .item_sharing(&scope, ROOT_ID, "", &cancel)
        .await
        .unwrap();
    assert_eq!(
        root_inquiry.url.as_deref(),
        Some(format!("{origin}/cloud/apps/files/").as_str())
    );
    assert!(root_inquiry.native.is_none());

    let inquiry = provider
        .item_sharing(&scope, "42", "", &cancel)
        .await
        .unwrap();
    assert_eq!(inquiry.item_name, "Report.pdf");
    assert_eq!(
        inquiry.url.as_deref(),
        Some(format!("{origin}/cloud/f/42").as_str())
    );
    assert!(
        inquiry.native.is_none(),
        "Nextcloud OCS shares by mutable path and must not advertise native link creation"
    );
    let restriction = inquiry.restriction.expect("Nextcloud restriction");
    assert!(
        restriction.contains("path") && restriction.contains("ID"),
        "unexpected Nextcloud restriction: {restriction}"
    );

    let refused = provider
        .create_share_link(
            &scope,
            "",
            &ShareLinkParams {
                confirmation: ShareConfirmation {
                    collection: "nc".into(),
                    item_id: "42".into(),
                    revision: Some("\"etag-1\"".into()),
                    kind: ShareTargetKind::File,
                },
                audience: ShareAudience::Anyone,
                access: ShareAccess::View,
                expires_on: None,
            },
            &cancel,
        )
        .await;
    assert!(matches!(refused, Err(ShareError::PolicyRestricted)));
    assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 0);
    server.await.unwrap();
}
