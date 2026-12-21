#![allow(clippy::unwrap_used)]

use super::*;
use crate::tests::{HOME, NEW, OLD, dav, exchange, file, fixture, multistatus, root, row};
use cirrove_core::Scope;

const DAV_ROOT: &str = "/cloud/remote.php/dav/";
const TRASH: &str = "/cloud/remote.php/dav/trashbin/canonical/trash/";
const MKCOL: &str = "/cloud/remote.php/dav/files/canonical/New%20folder";
const MKCOL_COLLECTION: &str = "/cloud/remote.php/dav/files/canonical/New%20folder/";

fn before_file() -> Node {
    Node {
        id: "75".into(),
        parent_id: Some(ROOT_ID.into()),
        name: "Report.txt".into(),
        kind: NodeKind::File,
        size: 4,
        modified_unix: 0,
        etag: Some("\"rev1\"".into()),
        content_version: None,
        target: None,
        package: false,
    }
}

fn request(scope: Scope, intent: MutationIntent) -> MutationRequest {
    MutationRequest { scope, intent }
}

fn dav_id(row: String, id: &str) -> String {
    row.replace("<d:prop>", &format!("<d:prop><oc:id>{id}</oc:id>"))
}

fn mount(row: String, mount_type: Option<&str>, mount_root: Option<bool>) -> String {
    let property = |name, value| {
        format!(r#"<nc:{name} xmlns:nc="http://nextcloud.org/ns">{value}</nc:{name}>"#)
    };
    let mut metadata = "<d:prop>".to_owned();
    if let Some(value) = mount_type {
        metadata.push_str(&property("mount-type", value));
    }
    if let Some(value) = mount_root {
        metadata.push_str(&property(
            "is-mount-root",
            if value { "true" } else { "false" },
        ));
    }
    row.replace("<d:prop>", &metadata)
}

fn trash_row(path: &str, body: &str) -> String {
    format!(
        r#"<d:response><d:href>{path}</d:href><d:propstat><d:prop>{body}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
    )
}

fn trash_status(id: Option<&str>) -> String {
    let mut rows = vec![trash_row(
        TRASH,
        "<d:resourcetype><d:collection/></d:resourcetype>",
    )];
    if let Some(id) = id {
        rows.push(trash_row(
            "/cloud/remote.php/dav/trashbin/canonical/trash/Report.txt.d12345",
            &format!(
                r#"<d:resourcetype/><oc:fileid>{id}</oc:fileid><oc:size>4</oc:size><nc:trashbin-original-location xmlns:nc="http://nextcloud.org/ns">Report.txt</nc:trashbin-original-location>"#
            ),
        ));
    }
    multistatus(&rows)
}

#[tokio::test]
async fn mkdir_requires_response_id_from_the_created_collection() {
    for matches in [true, false] {
        let (provider, scope, task) = fixture(vec![
            exchange(
                "MKCOL",
                MKCOL,
                201,
                if matches {
                    "OC-FileId: 00000092abc\r\n"
                } else {
                    "OC-FileId: 00000093abc\r\n"
                },
                "",
            )
            .expect_request(&[("If-None-Match", "*")], Some("")),
            dav(
                "PROPFIND",
                MKCOL_COLLECTION,
                Some("0"),
                multistatus(&[dav_id(
                    row(MKCOL_COLLECTION, "92", "<d:collection/>", "rev2", 0),
                    "00000092abc",
                )]),
            ),
        ])
        .await;
        let request = request(
            scope,
            MutationIntent::CreateFolder {
                parent: ROOT_ID.into(),
                name: "New folder".into(),
            },
        );
        let result = provider.mutate(&request, &CancellationToken::new()).await;
        if matches {
            assert!(matches!(result, Ok(MutationReceipt::Upsert(node)) if node.id == "92"));
        } else {
            assert!(matches!(result, Err(MutationError::Uncertain)));
        }
        assert!(matches!(
            provider
                .reconcile_mutation(&request, &CancellationToken::new())
                .await,
            Ok(MutationReconciliation::Indeterminate)
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn move_uses_exact_etag_encoded_destination_and_overwrite_false() {
    let local_file = mount(file(OLD, "75"), Some(""), Some(false));
    let local_root = mount(root(), Some(""), Some(true));
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", DAV_ROOT, None, multistatus(&[file(OLD, "75")])),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[local_file])),
        dav("PROPFIND", HOME, Some("0"), multistatus(&[local_root])),
        exchange("MOVE", OLD, 201, "OC-FileId: 00000075abc\r\n", "")
            .expect_request(&[("If-Match", "\"rev1\""), ("Overwrite", "F")], None)
            .expect_destination(NEW),
        dav(
            "PROPFIND",
            NEW,
            Some("0"),
            multistatus(&[dav_id(file(NEW, "75"), "00000075abc")]),
        ),
    ])
    .await;
    let request = request(
        scope,
        MutationIntent::Relocate {
            before: before_file(),
            parent: ROOT_ID.into(),
            name: "New Report.txt".into(),
        },
    );
    let result = provider.mutate(&request, &CancellationToken::new()).await;
    assert!(matches!(
        result, Ok(MutationReceipt::Upsert(node)) if node.id == "75" && node.name == "New Report.txt"
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn remove_requires_conditional_delete_and_exact_trash_identity() {
    for (trash_id, matches) in [("75", true), ("76", false)] {
        let local_file = mount(file(OLD, "75"), Some(""), Some(false));
        let (provider, scope, task) = fixture(vec![
            dav("PROPFIND", TRASH, Some("0"), trash_status(None)),
            dav("SEARCH", DAV_ROOT, None, multistatus(&[file(OLD, "75")])),
            dav("PROPFIND", OLD, Some("0"), multistatus(&[local_file])),
            exchange("DELETE", OLD, 204, "", "").expect_request(
                &[("If-Match", "\"rev1\""), ("X-NC-Skip-Trashbin", "false")],
                None,
            ),
            dav("PROPFIND", TRASH, Some("1"), trash_status(Some(trash_id))),
        ])
        .await;
        let request = request(
            scope,
            MutationIntent::RemoveFile {
                before: before_file(),
            },
        );
        let result = provider.mutate(&request, &CancellationToken::new()).await;
        if matches {
            assert!(matches!(result, Ok(MutationReceipt::Removed { item }) if item == "75"));
        } else {
            assert!(matches!(result, Err(MutationError::Uncertain)));
        }
        assert!(matches!(
            provider
                .reconcile_mutation(&request, &CancellationToken::new())
                .await,
            Ok(MutationReconciliation::Indeterminate)
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn disabled_trash_fails_before_deletion_and_directory_writes_are_refused() {
    let (provider, scope, task) =
        fixture(vec![dav("PROPFIND", TRASH, Some("0"), multistatus(&[]))]).await;
    let cancel = CancellationToken::new();
    let removal = request(
        scope.clone(),
        MutationIntent::RemoveFile {
            before: before_file(),
        },
    );
    assert!(provider.mutate(&removal, &cancel).await.is_err());
    assert!(!provider.supports_empty_folder_removal());
    let mut folder = before_file();
    folder.kind = NodeKind::Folder;
    folder.name = "Folder".into();
    for intent in [
        MutationIntent::RemoveFolder {
            before: folder.clone(),
        },
        MutationIntent::Relocate {
            before: folder,
            parent: ROOT_ID.into(),
            name: "New folder".into(),
        },
    ] {
        assert!(matches!(
            provider
                .mutate(&request(scope.clone(), intent), &cancel)
                .await,
            Err(MutationError::Unsupported(_))
        ));
    }
    task.await.unwrap();
}

#[tokio::test]
async fn file_removal_refuses_shared_mount_roots_and_unverified_mounts_before_dispatch() {
    for (mount_type, mount_root) in [
        (Some("shared"), Some(false)),
        (Some(""), Some(true)),
        (None, Some(false)),
        (Some(""), None),
    ] {
        let file = mount(file(OLD, "75"), mount_type, mount_root);
        let (provider, scope, task) = fixture(vec![
            dav("PROPFIND", TRASH, Some("0"), trash_status(None)),
            dav(
                "SEARCH",
                DAV_ROOT,
                None,
                multistatus(std::slice::from_ref(&file)),
            ),
            dav("PROPFIND", OLD, Some("0"), multistatus(&[file])),
        ])
        .await;
        let request = request(
            scope,
            MutationIntent::RemoveFile {
                before: before_file(),
            },
        );
        assert!(matches!(
            provider.mutate(&request, &CancellationToken::new()).await,
            Err(MutationError::Unsupported(_))
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn move_into_an_external_mount_is_refused_before_dispatch() {
    const EXTERNAL: &str = "/cloud/remote.php/dav/files/canonical/External/";
    let personal = mount(file(OLD, "75"), Some(""), Some(false));
    let external = mount(
        row(EXTERNAL, "90", "<d:collection/>", "external", 0),
        Some("external"),
        Some(true),
    );
    let (provider, scope, task) = fixture(vec![
        dav(
            "PROPFIND",
            HOME,
            Some("1"),
            multistatus(&[root(), personal.clone(), external.clone()]),
        ),
        dav("PROPFIND", OLD, Some("0"), multistatus(&[personal])),
        dav("PROPFIND", EXTERNAL, Some("0"), multistatus(&[external])),
    ])
    .await;
    provider.list(ROOT_ID).await.unwrap();
    let request = request(
        scope,
        MutationIntent::Relocate {
            before: before_file(),
            parent: "90".into(),
            name: "New Report.txt".into(),
        },
    );
    assert!(matches!(
        provider.mutate(&request, &CancellationToken::new()).await,
        Err(MutationError::Unsupported(_))
    ));
    task.await.unwrap();
}
