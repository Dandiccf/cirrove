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
async fn disabled_trash_fails_before_deletion() {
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

#[tokio::test]
async fn non_create_preflight_errors_defer_before_the_worker_dispatches() {
    for remove in [false, true] {
        let (step, intent) = if remove {
            let mut probe = dav("PROPFIND", TRASH, Some("0"), String::new());
            probe.status = 503;
            (
                probe,
                MutationIntent::RemoveFile {
                    before: before_file(),
                },
            )
        } else {
            (
                exchange("SEARCH", DAV_ROOT, 429, "", ""),
                MutationIntent::Relocate {
                    before: before_file(),
                    parent: ROOT_ID.into(),
                    name: "New Report.txt".into(),
                },
            )
        };
        let (provider, scope, task) = fixture(vec![step]).await;
        let result = provider
            .prepare_mutation_for_operation(
                "op",
                &request(scope, intent),
                &CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(
                (remove, result),
                (
                    false,
                    Err(MutationError::Provider(ProviderError::Throttled(_)))
                ) | (
                    true,
                    Err(MutationError::Provider(ProviderError::Unavailable))
                )
            ),
            "MOVE and DELETE lookup errors must defer in preparation"
        );
        task.await.unwrap();
    }
}

#[tokio::test]
async fn mkcol_marks_parent_errors_unsent_but_lost_writes_uncertain() {
    use cirrove_core::upload::CreateDispatch;
    for status in [503, 429] {
        let (provider, scope, task) =
            fixture(vec![exchange("SEARCH", DAV_ROOT, status, "", "")]).await;
        let request = request(
            scope,
            MutationIntent::CreateFolder {
                parent: "75".into(),
                name: "New folder".into(),
            },
        );
        let mut dispatch = CreateDispatch::Unknown;
        let result = provider
            .mutate_tracking_create(
                "op",
                &request,
                None,
                &CancellationToken::new(),
                &mut dispatch,
            )
            .await;
        assert!(
            matches!(
                (status, result),
                (
                    503,
                    Err(MutationError::CreateNotSent(ProviderError::Unavailable))
                ) | (
                    429,
                    Err(MutationError::CreateNotSent(ProviderError::Throttled(_)))
                )
            ),
            "parent lookup must leave MKCOL unsent"
        );
        assert!(dispatch == CreateDispatch::Checking);
        task.await.unwrap();
    }
    let (provider, scope, task) = fixture(vec![exchange("MKCOL", MKCOL, 503, "", "")]).await;
    let request = request(
        scope,
        MutationIntent::CreateFolder {
            parent: ROOT_ID.into(),
            name: "New folder".into(),
        },
    );
    let mut dispatch = CreateDispatch::Checking;
    let result = provider
        .mutate_tracking_create(
            "op",
            &request,
            None,
            &CancellationToken::new(),
            &mut dispatch,
        )
        .await;
    assert!(matches!(result, Err(MutationError::Uncertain)));
    assert!(dispatch == CreateDispatch::Unknown);
    task.await.unwrap();
}

#[tokio::test]
async fn occupied_rename_checks_both_files_without_blocking_ordinary_shared_saves() {
    use cirrove_core::upload::{UploadIntent, UploadProvider, UploadRepresentation, UploadRequest};
    for (source_kind, target_kind, allowed) in [
        (Some("shared"), "", false),
        (Some(""), "external", false),
        (None, "shared", false),
        (Some(""), "", true),
    ] {
        let source = mount(file(OLD, "75"), source_kind, Some(false));
        let target = mount(file(NEW, "76"), Some(target_kind), Some(false));
        let mut steps = vec![dav(
            "PROPFIND",
            HOME,
            Some("1"),
            multistatus(&[root(), source.clone(), target.clone()]),
        )];
        if source_kind.is_some() {
            steps.push(dav("PROPFIND", OLD, Some("0"), multistatus(&[source])));
        }
        if source_kind != Some("shared") {
            steps.push(dav(
                "PROPFIND",
                NEW,
                Some("0"),
                multistatus(std::slice::from_ref(&target)),
            ));
        }
        steps.push(dav("PROPFIND", NEW, Some("0"), multistatus(&[target])));
        steps.push(
            exchange("PUT", NEW, 412, "", "")
                .expect_request(&[("if-match", r#""rev1""#)], Some("")),
        );
        let (provider, scope, task) = fixture(steps).await;
        let files = provider.list(ROOT_ID).await.unwrap();
        let cancel = CancellationToken::new();
        let outcome = validate_replacement(
            &provider,
            &scope,
            source_kind.map(|_| &files[0]),
            &files[1],
            &cancel,
        )
        .await;
        if allowed {
            outcome.unwrap();
        } else {
            assert!(
                matches!(outcome, Err(MutationError::Unsupported(_))),
                "non-personal replacement passed admission"
            );
        }
        let save = UploadRequest {
            scope,
            representation: UploadRepresentation::FileBytes,
            intent: UploadIntent::Replace {
                item: "76".into(),
                expected_etag: "\"rev1\"".into(),
            },
            size: 0,
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
        };
        let cirrove_core::upload::UploadStep::Stream(checkpoint) =
            provider.begin_upload(&save, &cancel).await.unwrap()
        else {
            panic!("expected in-place upload");
        };
        let file = std::fs::File::open("/dev/null").unwrap();
        // Even a shared destination reaches its own conditional PUT. The
        // synthetic 412 proves that it was the server that refused this save.
        assert!(matches!(
            provider
                .upload_stream(&save, &checkpoint, file, &cancel)
                .await,
            Err(cirrove_core::upload::UploadError::Conflict)
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn prepared_move_and_delete_do_not_repeat_checks_or_retry_a_lost_write() {
    use cirrove_core::upload::CreateDispatch;
    for remove in [false, true] {
        let local = mount(file(OLD, "75"), Some(""), Some(false));
        let mut steps = Vec::new();
        if remove {
            steps.push(dav("PROPFIND", TRASH, Some("0"), trash_status(None)));
        }
        steps.push(dav(
            "SEARCH",
            DAV_ROOT,
            None,
            multistatus(&[file(OLD, "75")]),
        ));
        steps.push(dav("PROPFIND", OLD, Some("0"), multistatus(&[local])));
        let intent = if remove {
            steps.push(exchange("DELETE", OLD, 503, "", ""));
            MutationIntent::RemoveFile {
                before: before_file(),
            }
        } else {
            steps.push(dav(
                "PROPFIND",
                HOME,
                Some("0"),
                multistatus(&[mount(root(), Some(""), Some(true))]),
            ));
            steps.push(exchange("MOVE", OLD, 503, "", ""));
            MutationIntent::Relocate {
                before: before_file(),
                parent: ROOT_ID.into(),
                name: "New Report.txt".into(),
            }
        };
        let (provider, scope, task) = fixture(steps).await;
        let request = request(scope, intent);
        let cancel = CancellationToken::new();
        let mut dispatch = CreateDispatch::Unknown;
        provider
            .prepare_mutation_for_operation("op", &request, &cancel)
            .await
            .unwrap();
        let result = provider
            .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
            .await;
        assert!(
            matches!(result, Err(MutationError::Uncertain)),
            "a lost MOVE or DELETE must require verification"
        );
        assert!(dispatch == CreateDispatch::Unknown);
        task.await.unwrap();
    }
}

#[tokio::test]
async fn unsent_move_and_delete_return_create_not_sent_before_dispatch() {
    use cirrove_core::upload::CreateDispatch;
    for remove in [false, true] {
        let local = mount(file(OLD, "75"), Some(""), Some(false));
        let mut steps = Vec::new();
        if remove {
            steps.push(dav("PROPFIND", TRASH, Some("0"), trash_status(None)));
        }
        steps.push(dav(
            "SEARCH",
            DAV_ROOT,
            None,
            multistatus(&[file(OLD, "75")]),
        ));
        steps.push(dav("PROPFIND", OLD, Some("0"), multistatus(&[local])));
        let intent = if remove {
            MutationIntent::RemoveFile {
                before: before_file(),
            }
        } else {
            steps.push(dav(
                "PROPFIND",
                HOME,
                Some("0"),
                multistatus(&[mount(root(), Some(""), Some(true))]),
            ));
            MutationIntent::Relocate {
                before: before_file(),
                parent: ROOT_ID.into(),
                name: "New Report.txt".into(),
            }
        };
        let (provider, scope, task) = fixture(steps).await;
        let request = request(scope, intent);
        let cancel = CancellationToken::new();
        provider
            .prepare_mutation_for_operation("op", &request, &cancel)
            .await
            .unwrap();
        *provider.cooldown.lock().await =
            Some(tokio::time::Instant::now() + std::time::Duration::from_secs(30));
        let mut dispatch = CreateDispatch::Unknown;
        let result = provider
            .mutate_tracking_create("op", &request, None, &cancel, &mut dispatch)
            .await;
        assert!(
            matches!(
                result,
                Err(MutationError::CreateNotSent(
                    cirrove_core::ProviderError::Throttled(_)
                ))
            ),
            "unsent Nextcloud MOVE/DELETE under cooldown did not return CreateNotSent"
        );
        assert!(dispatch == CreateDispatch::Checking);
        task.await.unwrap();
    }
}

fn before_folder() -> Node {
    Node {
        kind: NodeKind::Folder,
        name: "Folder".into(),
        size: 0,
        ..before_file()
    }
}

const DIR: &str = "/cloud/remote.php/dav/files/canonical/Folder/";

fn directory(path: &str, id: &str) -> String {
    mount(
        row(path, id, "<d:collection/>", "rev1", 0),
        Some(""),
        Some(false),
    )
}

#[tokio::test]
async fn rmdir_refuses_children_and_recycled_or_incomplete_listings_before_delete() {
    let dir = directory(DIR, "75");
    for rows in [
        vec![dir.clone(), file(&format!("{DIR}child"), "90")],
        vec![directory(DIR, "91")],
        vec![dir.clone(), dir.clone()],
        vec![],
        vec![dir.replace("rev1", "rev2")],
    ] {
        let stat = multistatus(std::slice::from_ref(&dir));
        let (provider, scope, task) = fixture(vec![
            dav("PROPFIND", TRASH, Some("0"), trash_status(None)),
            dav("SEARCH", DAV_ROOT, None, stat.clone()),
            dav("PROPFIND", DIR, Some("0"), stat),
            dav("PROPFIND", DIR, Some("1"), multistatus(&rows)),
        ])
        .await;
        let req = request(
            scope,
            MutationIntent::RemoveFolder {
                before: before_folder(),
            },
        );
        let mut dispatch = CreateDispatch::Unknown;
        let result = provider
            .mutate_tracking_create("op", &req, None, &CancellationToken::new(), &mut dispatch)
            .await;
        assert!(
            matches!(result, Err(MutationError::Conflict)),
            "unsafe listing must conflict"
        );
        assert!(dispatch == CreateDispatch::Checking);
        task.await.unwrap();
    }
}

#[tokio::test]
async fn rmdir_requires_folder_trash_proof_and_ignores_aggregate_size() {
    for folder in [true, false] {
        let stat = multistatus(&[directory(DIR, "75")]);
        let mut trash = trash_status(Some("75"))
            .replace("Report.txt", "Folder")
            .replace(">4<", ">999<");
        if folder {
            trash = trash.replace(
                "<d:resourcetype/>",
                "<d:resourcetype><d:collection/></d:resourcetype>",
            );
        }
        let (provider, scope, task) = fixture(vec![
            dav("PROPFIND", TRASH, Some("0"), trash_status(None)),
            dav("SEARCH", DAV_ROOT, None, stat.clone()),
            dav("PROPFIND", DIR, Some("0"), stat.clone()),
            dav("PROPFIND", DIR, Some("1"), stat),
            exchange("DELETE", DIR, 204, "", "").expect_request(
                &[("If-Match", "\"rev1\""), ("X-NC-Skip-Trashbin", "false")],
                None,
            ),
            dav("PROPFIND", TRASH, Some("1"), trash),
        ])
        .await;
        let req = request(
            scope,
            MutationIntent::RemoveFolder {
                before: before_folder(),
            },
        );
        let cancel = CancellationToken::new();
        let result = provider.mutate(&req, &cancel).await;
        if folder {
            assert!(
                matches!(result, Ok(MutationReceipt::Removed{item}) if item=="75"),
                "missing folder receipt"
            );
        } else {
            assert!(matches!(result, Err(MutationError::Uncertain)));
        }
        assert!(matches!(
            provider.reconcile_mutation(&req, &cancel).await,
            Ok(MutationReconciliation::Indeterminate)
        ));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn folder_move_rejects_a_descendant_by_resolved_path() {
    let sub = "/cloud/remote.php/dav/files/canonical/Folder/Sub/";
    let (provider, scope, task) = fixture(vec![
        dav(
            "PROPFIND",
            HOME,
            Some("1"),
            multistatus(&[root(), directory(DIR, "75")]),
        ),
        dav(
            "PROPFIND",
            DIR,
            Some("0"),
            multistatus(&[directory(DIR, "75")]),
        ),
        dav(
            "PROPFIND",
            DIR,
            Some("1"),
            multistatus(&[directory(DIR, "75"), directory(sub, "76")]),
        ),
        dav(
            "PROPFIND",
            DIR,
            Some("0"),
            multistatus(&[directory(DIR, "75")]),
        ),
        dav(
            "PROPFIND",
            sub,
            Some("0"),
            multistatus(&[directory(sub, "76")]),
        ),
    ])
    .await;
    let cancel = CancellationToken::new();
    for parent in [ROOT_ID, "75"] {
        provider
            .children(&scope, parent, None, &cancel)
            .await
            .unwrap();
    }
    let req = request(
        scope,
        MutationIntent::Relocate {
            before: before_folder(),
            parent: "76".into(),
            name: "moved".into(),
        },
    );
    assert!(
        matches!(
            provider.mutate(&req, &cancel).await,
            Err(MutationError::Invalid)
        ),
        "descendant MOVE must be invalid"
    );
    task.await.unwrap();
}

#[tokio::test]
async fn lost_folder_move_requires_exact_identity_and_destination() {
    let stat = multistatus(&[directory(MKCOL_COLLECTION, "75").replace("rev1", "rev2")]);
    let (provider, scope, task) = fixture(vec![
        dav("SEARCH", DAV_ROOT, None, stat.clone()),
        dav("PROPFIND", MKCOL_COLLECTION, Some("0"), stat),
    ])
    .await;
    let req = request(
        scope,
        MutationIntent::Relocate {
            before: before_folder(),
            parent: ROOT_ID.into(),
            name: "New folder".into(),
        },
    );
    let result = provider
        .reconcile_mutation(&req, &CancellationToken::new())
        .await;
    assert!(
        matches!(result,Ok(MutationReconciliation::Applied(MutationReceipt::Upsert(node))) if node.id=="75" && node.kind==NodeKind::Folder),
        "lost folder MOVE was not reconciled"
    );
    task.await.unwrap();
}
