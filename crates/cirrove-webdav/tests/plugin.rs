#![allow(clippy::unwrap_used)]
mod common;
use cirrove_core::upload::{UploadIntent, UploadRequest};
use cirrove_plugin_sdk::protocol::{
    RpcRequest as Q, RpcResponse as R, WireErrorCode as Code, WireUploadStep as Step,
};
use common::*;
use sha2::{Digest, Sha256};

fn error(reply: R, code: Code) {
    let R::Error { error } = reply else {
        panic!("expected {code:?} error")
    };
    assert_eq!(error.code, code);
}
fn upload(tag: Option<&str>, data: &[u8]) -> UploadRequest {
    let intent = match tag {
        None => UploadIntent::Create {
            parent: "root".into(),
            name: "a".into(),
        },
        Some(tag) => UploadIntent::Replace {
            item: "file:a".into(),
            expected_etag: tag.into(),
        },
    };
    UploadRequest {
        scope: scope(),
        intent,
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(data)),
        representation: Default::default(),
    }
}
fn stage(p: &mut Plugin, r: &UploadRequest, data: &[u8]) -> String {
    let mut reply = p.rpc(Q::BeginUpload { request: r.clone() });
    while let R::UploadStepOk {
        step:
            Step::Continue {
                checkpoint,
                next_offset,
                chunk_length,
            },
    } = reply
    {
        let start = next_offset as usize;
        reply = p
            .call(
                Q::UploadChunk {
                    request: r.clone(),
                    checkpoint,
                    offset: next_offset,
                },
                &data[start..start + chunk_length as usize],
            )
            .0;
    }
    let R::UploadStepOk {
        step: Step::ReadyToCommit { checkpoint },
    } = reply
    else {
        panic!("expected staged upload")
    };
    checkpoint
}
fn commit(p: &mut Plugin, r: &UploadRequest, checkpoint: &str) -> R {
    p.rpc(Q::CommitUpload {
        request: r.clone(),
        checkpoint: checkpoint.into(),
    })
}
fn children() -> Q {
    Q::Children {
        scope: scope(),
        parent: "root".into(),
        cursor: None,
    }
}

#[test]
fn regression_out_of_scope_href() {
    let s = Server::new(|_, _| multi(folder("") + &entry("/dav/Other/a", false, "\"old\"")));
    let mut p = Plugin::new(&s, false);
    error(p.rpc(children()), Code::Protocol);
    p.finish();
    assert_eq!(s.count(), 1);
}

#[test]
fn regression_weak_revision_cannot_begin_replacement() {
    let s = Server::new(|_, _| panic!("unexpected HTTP"));
    let mut p = Plugin::new(&s, true);
    for tag in [
        "W/\"old\"",
        "*",
        "\"a b\"",
        "\"a\tb\"",
        "\"a\x7f\"",
        "\"a\", \"b\"",
    ] {
        error(
            p.rpc(Q::BeginUpload {
                request: upload(Some(tag), b"new"),
            }),
            Code::Invalid,
        );
    }
    p.finish();
    assert_eq!(s.count(), 0);
}

#[test]
fn regression_lost_put_and_restored_revision_never_resume() {
    let s = Server::new(|i, r| {
        if i == 0 {
            r.expect("PUT", "a");
            assert!(r.headers["if-match"] == "\"old\"" && r.body == b"new");
            return status(0);
        }
        // A competing writer restores the original bytes and validator.
        r.expect("PROPFIND", "a");
        multi(file("a"))
    });
    let mut p = Plugin::new(&s, true);
    let r = upload(Some("\"old\""), b"new");
    let checkpoint = stage(&mut p, &r, b"new");
    error(commit(&mut p, &r, &checkpoint), Code::Uncertain);
    for _ in 0..2 {
        error(
            p.rpc(Q::InspectUpload {
                request: r.clone(),
                checkpoint: checkpoint.clone(),
            }),
            Code::Uncertain,
        );
        error(
            p.rpc(Q::ReconcileUpload {
                request: r.clone(),
                checkpoint: Some(checkpoint.clone()),
            }),
            Code::Uncertain,
        );
        error(commit(&mut p, &r, &checkpoint), Code::Uncertain);
        p.finish();
        p = Plugin::new(&s, true);
    }
    p.finish();
    assert_eq!(s.count(), 1);
}

use cirrove_plugin_host::{Isolation, SandboxPolicy, TrustedPlugin, VerifyOptions};
use cirrove_plugin_sdk::protocol::{PluginManifest, SealedPluginSecrets};
use cirrove_webdav::MANIFEST;
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

#[test]
fn manifest_and_truncated_frames() {
    let output = Command::new(BIN).arg("--manifest").output().unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty() && output.stdout == MANIFEST.as_bytes()
    );
    let m: PluginManifest = serde_json::from_slice(&output.stdout).unwrap();
    m.validate().unwrap();
    assert!(m.allow_configured_https_origin && m.allowed_url_origins.is_empty());
    assert!(
        !m.capabilities.file_relocate
            && !m.capabilities.folder_move
            && !m.capabilities.folder_rename
            && !m.capabilities.empty_folder_remove
    );
    for frame in [
        &b"\0\0"[..],
        b"\0\0\0\x20abc",
        b"\0\0\0\x24{\"id\":1,\"request\":{\"op\":\"shutdown\"}}\0\0\0\x03x",
    ] {
        let mut p = Command::new(BIN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        p.stdin.take().unwrap().write_all(frame).unwrap();
        let out = p.wait_with_output().unwrap();
        assert!(out.status.code() == Some(0) && out.stdout.is_empty() && out.stderr.is_empty());
    }
}

fn tree(_: usize, r: Request) -> Reply {
    assert!(r.method == "PROPFIND" && !r.body.is_empty());
    let mut entries = entry(&r.path, true, "\"folder\"");
    if r.headers["depth"] == "1" {
        if r.path == ROOT {
            entries += &folder("sub/");
            entries += &file("a");
        } else {
            r.expect("PROPFIND", "sub/");
            entries += &file("sub/report%20%23.pdf");
        }
    } else {
        assert_eq!(r.headers["depth"], "0");
    }
    multi(entries)
}

#[tokio::test]
async fn sandbox_conformance() -> anyhow::Result<()> {
    const CHILD: &str = "CIRROVE_DAV_FIXTURE_ENDPOINT";
    let Ok(endpoint) = std::env::var(CHILD) else {
        let s = Server::new(tree);
        // Only this test's subprocess inherits the synthetic CA. The host
        // mounts the verified bundle read-only at /plugin inside Bubblewrap.
        let result = Command::new(std::env::current_exe()?)
            .args(["--exact", "sandbox_conformance", "--nocapture"])
            .env(CHILD, &s.config()["endpoint"])
            .env("SSL_CERT_FILE", s.tls.path().join("cert.pem"))
            .env("SSL_CERT_DIR", "/plugin/ca")
            .status()?;
        assert!(result.success() && s.count() >= 5);
        return Ok(());
    };
    let address = endpoint
        .strip_prefix("https://127.0.0.1:")
        .and_then(|s| s.strip_suffix("/dav/"));
    assert!(address.is_some_and(|s| s.parse::<u16>().is_ok()));
    let bundle = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::current_dir()?)?;
    let dir = bundle.path();
    fs::create_dir(dir.join("ca"))?;
    fs::copy(
        std::env::var_os("SSL_CERT_FILE").unwrap(),
        dir.join("ca/root.pem"),
    )?;
    fs::write(dir.join("manifest.json"), MANIFEST)?;
    let binary = dir.join("cirrove-provider-webdav");
    fs::copy(BIN, &binary)?;
    fs::set_permissions(binary, fs::Permissions::from_mode(0o755))?;
    let report = TrustedPlugin::for_verification(dir)?
        .verify_conformance(VerifyOptions {
            policy: SandboxPolicy::AutoPreferBubblewrap,
            config: [
                ("endpoint".into(), endpoint),
                ("username".into(), "user".into()),
                ("root_path".into(), "My Docs".into()),
            ]
            .into(),
            secrets: SealedPluginSecrets::decode(br#"{"password":"fixture"}"#)?,
            ..Default::default()
        })
        .await?;
    println!(
        "{} checks under {:?}",
        report.checks.len(),
        report.isolation
    );
    assert_eq!(
        report.checks,
        [
            "manifest schema",
            "protocol version",
            "external provider identity",
            "executable containment",
            "owner and mode",
            "SHA-256 pin",
            match report.isolation {
                Isolation::Bubblewrap => "bubblewrap startup",
                Isolation::EnvironmentOnly => "environment-only startup",
            },
            "pre-handshake rejection",
            "version mismatch rejection",
            "handshake identity",
            "negotiated version",
            "malformed credential rejection",
            "verified account",
            "unique collection identities",
            "collection URL origins",
            "root identity",
            "missing item error",
            "change identity",
            "bounded changes pagination",
            "child identity",
            "parent binding",
            "bounded directory pagination",
            "browser origin",
            "origin allowlist",
            "response correlation",
            "bounded cancellation",
            "clean shutdown",
            "stderr and error canary",
            "oversized header",
            "oversized payload",
            "malformed JSON",
            "truncated header length",
            "truncated header",
        ]
    );
    Ok(())
}

use cirrove_core::{
    Change, Node, NodeKind,
    mutation::{MutationIntent as Intent, MutationReceipt, MutationRequest},
};
fn node(folder: bool) -> Node {
    let tag = if folder { "\"folder\"" } else { "\"old\"" };
    Node {
        id: if folder { "dir:sub" } else { "file:a" }.into(),
        name: if folder { "sub" } else { "a" }.into(),
        parent_id: Some("root".into()),
        kind: if folder {
            NodeKind::Folder
        } else {
            NodeKind::File
        },
        size: if folder { 0 } else { 3 },
        modified_unix: 0,
        etag: Some(tag.into()),
        content_version: Some(tag.into()),
        target: None,
        package: false,
    }
}
fn mutation(intent: Intent) -> MutationRequest {
    MutationRequest {
        scope: scope(),
        intent,
    }
}
fn apply(intent: Intent) -> Q {
    Q::ApplyMutation {
        request: mutation(intent),
    }
}
fn mkdir() -> Intent {
    Intent::CreateFolder {
        parent: "root".into(),
        name: "sub".into(),
    }
}
fn remove(folder: bool) -> Intent {
    if folder {
        Intent::RemoveFolder { before: node(true) }
    } else {
        Intent::RemoveFile {
            before: node(false),
        }
    }
}
fn read(offset: u64, length: u32) -> Q {
    Q::ReadRange {
        scope: scope(),
        node: node(false),
        offset,
        length,
    }
}

#[test]
fn verify_status_and_account_binding() {
    let s = Server::new(|i, r| {
        r.expect("PROPFIND", "");
        assert_eq!(r.headers["depth"], "0");
        match i {
            0 => multi(folder("")),
            1 => status(401),
            2 => status(403),
            3 => status(404),
            4 => multi(file("")),
            5 => Reply(429, "Retry-After: 3\r\n".into(), vec![]),
            _ => panic!("extra request"),
        }
    });
    let mut p = Plugin::new(&s, false);
    let verify = || Q::VerifyAccount {
        config: s.config(),
        write_enabled: false,
    };
    let R::VerifiedAccount { account, .. } = p.call(verify(), SECRET).0 else {
        panic!("account")
    };
    assert_eq!(account.collections[0].root_id, "root");
    assert_eq!(account.collections[0].collection.id, scope().collection);
    assert_eq!(account.display_account, "user@127.0.0.1");
    assert_eq!(account.account_subject.len(), 64);
    for code in [
        Code::Authentication,
        Code::Permission,
        Code::NotFound,
        Code::Protocol,
    ] {
        error(p.call(verify(), SECRET).0, code);
    }
    let R::Error { error: e } = p.call(verify(), SECRET).0 else {
        panic!("retry")
    };
    assert_eq!((e.code, e.retry_after_ms), (Code::Throttled, Some(3000)));
    let mut config = s.config();
    config.insert("username".into(), "other".into());
    error(
        p.call(
            Q::VerifyAccount {
                config,
                write_enabled: false,
            },
            SECRET,
        )
        .0,
        Code::Permission,
    );
    p.finish();
    assert_eq!(s.count(), 6);
}

#[test]
fn nested_snapshot_and_browser_url() {
    let s = Server::new(tree);
    let mut p = Plugin::new(&s, false);
    let R::ChangesPage {
        changes,
        cursor,
        complete,
    } = p.rpc(Q::Changes {
        scope: scope(),
        cursor: None,
    })
    else {
        panic!("snapshot")
    };
    assert!(complete && cursor.starts_with("snap:"));
    assert_eq!(changes.len(), 4);
    assert!(matches!(&changes[0],Change::Upsert(n) if n.id=="root" && n.parent_id.is_none()));
    let Change::Upsert(n) = &changes[3] else {
        panic!("nested file")
    };
    assert_eq!(n.id, "file:sub/report #.pdf");
    assert_eq!(n.parent_id.as_deref(), Some("dir:sub"));
    assert!(n.size == 3 && n.modified_unix > 0 && n.etag.as_deref() == Some("\"old\""));
    let R::WebUrlOk { url: Some(url) } = p.rpc(Q::ItemWebUrl {
        scope: scope(),
        id: n.id.clone(),
    }) else {
        panic!("URL")
    };
    assert!(url == format!("{}My%20Docs/sub/report%20%23.pdf", s.config()["endpoint"]));
    error(
        p.rpc(Q::Changes {
            scope: scope(),
            cursor: Some("unknown".into()),
        }),
        Code::CursorExpired,
    );
    p.finish();
    assert_eq!(s.count(), 2);
}

#[test]
fn invalid_hrefs_duplicates_and_incomplete_directories_are_rejected() {
    let bad = [
        "%2f", "%2F", "%5C", "%00", "%2e", "%2e%2e", "..", "a/b", "a?b", "a#b", "%20a", "a%20",
        "%FF", "%zz",
    ];
    let s = Server::new(move |i, _| {
        let extra = match i {
            i if i < bad.len() => file(bad[i]),
            i if i == bad.len() => file("a") + &file("%61"),
            i if i == bad.len() + 1 => entry(
                "https://elsewhere.invalid/dav/My%20Docs/a",
                false,
                "\"old\"",
            ),
            _ => file("a").replace("200 OK", "403 Forbidden"),
        };
        multi(folder("") + &extra)
    });
    let mut p = Plugin::new(&s, false);
    for _ in 0..bad.len() + 3 {
        error(p.rpc(children()), Code::Protocol)
    }
    p.finish();
}

#[test]
fn exact_ranges_and_revision_fences() {
    let s = Server::new(|i, r| {
        if i >= 7 {
            r.expect("PROPFIND", "a");
            return multi(if i == 7 {
                file("a")
            } else {
                file("a").replace("\"old\"", "\"new\"")
            });
        }
        r.expect("GET", "a");
        assert_eq!(r.headers["if-match"], "\"old\"");
        if i == 6 {
            assert_eq!(r.headers["range"], "bytes=0-2");
            return Reply(200, "ETag: \"old\"\r\n".into(), b"abc".to_vec());
        }
        assert_eq!(r.headers["range"], "bytes=1-2");
        let headers = "ETag: \"old\"\r\nContent-Range: bytes 1-2/3\r\n";
        match i {
            0 => Reply(206, headers.into(), vec![0, 255]),
            1 => Reply(206, headers.replace("old", "new"), vec![1, 2]),
            2 => status(412),
            3 => Reply(206, headers.replace("/3", "/4"), vec![1, 2]),
            4 => Reply(206, headers.into(), vec![1]),
            _ => Reply(206, headers.into(), vec![1, 2, 3]),
        }
    });
    let mut p = Plugin::new(&s, false);
    let (reply, bytes) = p.call(read(1, 9), &[]);
    assert!(matches!(reply, R::ReadRangeOk) && bytes == [0, 255]);
    for code in [
        Code::VersionChanged,
        Code::VersionChanged,
        Code::Protocol,
        Code::Protocol,
        Code::Protocol,
    ] {
        error(p.rpc(read(1, 2)), code);
    }
    assert!(p.call(read(0, 3), &[]).1 == b"abc");
    assert!(matches!(p.rpc(read(1, 0)), R::ReadRangeOk));
    error(p.rpc(read(3, 5)), Code::VersionChanged);
    p.finish();
    assert_eq!(s.count(), 9);
}

#[test]
fn conditional_puts_and_missing_tag_receipt() {
    let s = Server::new(|i, r| {
        if i == 1 {
            r.expect("PROPFIND", "a");
            assert_eq!(r.headers["depth"], "0");
            return multi(file("a").replace("old", "created"));
        }
        if i == 2 {
            r.expect("GET", "a");
            assert_eq!(r.headers["if-match"], "\"created\"");
            assert!(!r.headers.contains_key("range"));
            return Reply(200, String::new(), b"new".to_vec());
        }
        r.expect("PUT", "a");
        assert!(r.body == b"new");
        if i <= 3 {
            assert_eq!(r.headers["if-none-match"], "*")
        } else {
            assert_eq!(r.headers["if-match"], "\"old\"")
        }
        match i {
            0 => Reply(201, String::new(), vec![]),
            4 => Reply(204, "ETag: \"saved\"\r\n".into(), vec![]),
            _ => status(412),
        }
    });
    let mut p = Plugin::new(&s, true);
    for (tag, expected) in [(None, "\"created\""), (Some("\"old\""), "\"saved\"")] {
        let r = upload(tag, b"new");
        let key = stage(&mut p, &r, b"new");
        assert!(
            matches!(commit(&mut p,&r,&key),R::UploadStepOk{step:Step::Complete{node}} if node.id=="file:a" && node.etag.as_deref()==Some(expected) && node.size==3)
        );
        let key = stage(&mut p, &r, b"new");
        error(commit(&mut p, &r, &key), Code::Conflict);
    }
    p.finish();
    assert_eq!(s.count(), 6);
}

#[test]
fn staged_offsets_digest_inspection_and_abort() {
    let s = Server::new(|i, r| {
        if i < 2 {
            r.expect("PROPFIND", "a");
            return if i == 0 {
                status(404)
            } else {
                multi(file("a"))
            };
        }
        r.expect("PUT", "a");
        assert!(r.body.is_empty());
        Reply(201, "ETag: \"empty\"\r\n".into(), vec![])
    });
    let mut p = Plugin::new(&s, true);
    let r = upload(None, b"new");
    let R::UploadStepOk {
        step: Step::Continue { checkpoint, .. },
    } = p.rpc(Q::BeginUpload { request: r.clone() })
    else {
        panic!("stage")
    };
    let inspect = || Q::InspectUpload {
        request: r.clone(),
        checkpoint: checkpoint.clone(),
    };
    assert!(matches!(
        p.rpc(inspect()),
        R::UploadStepOk {
            step: Step::Continue { next_offset: 0, .. }
        }
    ));
    let chunk = |offset| Q::UploadChunk {
        request: r.clone(),
        checkpoint: checkpoint.clone(),
        offset,
    };
    error(p.call(chunk(1), b"new").0, Code::Invalid);
    error(p.call(chunk(0), b"ne").0, Code::Invalid);
    assert!(matches!(
        p.rpc(Q::AbortUpload {
            request: r.clone(),
            checkpoint: checkpoint.clone()
        }),
        R::AbortedOk
    ));
    error(p.rpc(inspect()), Code::Uncertain);
    let checkpoint = stage(&mut p, &r, b"new");
    let inspect = || Q::InspectUpload {
        request: r.clone(),
        checkpoint: checkpoint.clone(),
    };
    error(p.rpc(inspect()), Code::Conflict);
    error(p.rpc(inspect()), Code::Uncertain);
    let key = stage(&mut p, &r, b"bad");
    error(commit(&mut p, &r, &key), Code::Invalid);
    let empty = upload(None, b"");
    let key = stage(&mut p, &empty, b"");
    assert!(matches!(
        commit(&mut p, &empty, &key),
        R::UploadStepOk {
            step: Step::Complete { .. }
        }
    ));
    p.finish();
    assert_eq!(s.count(), 3);
}

fn staging_files(p: &Plugin) -> usize {
    use std::os::unix::fs::MetadataExt;
    // The plugin stages bytes in anonymous regular files.
    fs::read_dir(format!("/proc/{}/fd", p.0.id()))
        .unwrap()
        .filter_map(|fd| fs::metadata(fd.unwrap().path()).ok())
        .filter(|m| m.is_file() && m.nlink() == 0)
        .count()
}

#[test]
fn terminal_inspect_errors_retire_staging() {
    let observed = [
        multi(folder("a/")),
        status(401),
        status(403),
        status(412),
        multi(String::new()),
    ]
    .map(|reply| {
        let mut first = Some(reply);
        let s = Server::new(move |_, r| {
            r.expect("PROPFIND", "a");
            first.take().unwrap_or_else(|| status(403))
        });
        let mut p = Plugin::new(&s, true);
        let request = upload(None, b"new");
        let checkpoint = stage(&mut p, &request, b"new");
        let inspect = || Q::InspectUpload {
            request: request.clone(),
            checkpoint: checkpoint.clone(),
        };
        assert_eq!(staging_files(&p), 1);
        let R::Error { error: first } = p.rpc(inspect()) else {
            panic!("expected terminal inspection failure")
        };
        let remaining = staging_files(&p);
        let R::Error { error: second } = p.rpc(inspect()) else {
            panic!("retired checkpoint resumed")
        };
        p.finish();
        (first.code, remaining, second.code, s.count())
    });
    assert_eq!(
        observed,
        [
            Code::Conflict,
            Code::Authentication,
            Code::Permission,
            Code::Conflict,
            Code::Protocol,
        ]
        .map(|code| (code, 0, Code::Uncertain, 1))
    );
}

#[test]
fn retryable_inspect_errors_preserve_staged_bytes() {
    for (http, code) in [
        (503, Code::Throttled),
        (429, Code::Throttled),
        (500, Code::Unavailable),
    ] {
        let s = Server::new(move |i, r| {
            if i < 2 {
                r.expect("PROPFIND", "a");
                return if i == 0 {
                    status(http)
                } else {
                    multi(file("a"))
                };
            }
            r.expect("PUT", "a");
            assert!(r.body == b"new" && r.headers["if-match"] == "\"old\"");
            Reply(204, "ETag: \"saved\"\r\n".into(), vec![])
        });
        let mut p = Plugin::new(&s, true);
        let request = upload(Some("\"old\""), b"new");
        let checkpoint = stage(&mut p, &request, b"new");
        let inspect = || Q::InspectUpload {
            request: request.clone(),
            checkpoint: checkpoint.clone(),
        };
        assert_eq!(staging_files(&p), 1);
        error(p.rpc(inspect()), code);
        assert_eq!(staging_files(&p), 1);
        assert!(matches!(
            p.rpc(inspect()),
            R::UploadStepOk {
                step: Step::ReadyToCommit { checkpoint: key }
            } if key == checkpoint
        ));
        assert!(matches!(
            commit(&mut p, &request, &checkpoint),
            R::UploadStepOk {
                step: Step::Complete { .. }
            }
        ));
        p.finish();
        assert_eq!(s.count(), 3);
    }
}

#[test]
fn conditional_mkdir_and_file_removal() {
    let s = Server::new(|i, r| match i {
        0 => {
            r.expect("PROPFIND", "sub/");
            status(404)
        }
        1 => {
            r.expect("MKCOL", "sub/");
            assert_eq!(r.headers["if-none-match"], "*");
            Reply(201, "ETag: \"folder\"\r\n".into(), vec![])
        }
        2 => multi(folder("sub/")),
        3 | 5 => {
            r.expect("PROPFIND", "a");
            multi(file("a"))
        }
        _ => {
            r.expect("DELETE", "a");
            assert_eq!(r.headers["if-match"], "\"old\"");
            status(if i == 4 { 412 } else { 204 })
        }
    });
    let mut p = Plugin::new(&s, true);
    assert!(
        matches!(p.rpc(apply(mkdir())),R::MutationApplied{receipt:MutationReceipt::Upsert(n)} if n.id=="dir:sub")
    );
    error(p.rpc(apply(mkdir())), Code::Conflict);
    error(p.rpc(apply(remove(false))), Code::Conflict);
    assert!(matches!(
        p.rpc(apply(remove(false))),
        R::MutationApplied {
            receipt: MutationReceipt::Removed { .. }
        }
    ));
    for intent in [mkdir(), remove(false)] {
        error(
            p.rpc(Q::ReconcileMutation {
                request: mutation(intent),
            }),
            Code::Uncertain,
        );
    }
    p.finish();
    assert_eq!(s.count(), 7);
}

#[test]
fn rejected_operations_make_no_requests() {
    let s = Server::new(|_, _| panic!("unexpected HTTP"));
    let mut p = Plugin::new(&s, false);
    error(p.rpc(apply(mkdir())), Code::Permission);
    error(
        p.rpc(Q::BeginUpload {
            request: upload(None, b""),
        }),
        Code::Permission,
    );
    error(
        p.rpc(Q::InspectUpload {
            request: upload(None, b""),
            checkpoint: "missing".into(),
        }),
        Code::Permission,
    );
    error(
        p.rpc(Q::Node {
            scope: cirrove_core::Scope {
                collection: "other".into(),
                ..scope()
            },
            id: "root".into(),
        }),
        Code::Permission,
    );
    p.finish();
    let mut p = Plugin::new(&s, true);
    for name in [
        "", " ", " x", "x ", "a/b", "a\\b", ".", "..", "a\0", "\t", "\u{2003}",
    ] {
        assert!(matches!(
            p.rpc(Q::ValidateName { name: name.into() }),
            R::NameValidation {
                invalid_reason: Some(_),
                ..
            }
        ));
        error(
            p.rpc(apply(Intent::CreateFolder {
                parent: "root".into(),
                name: name.into(),
            })),
            Code::Invalid,
        );
    }
    assert!(matches!(
        p.rpc(Q::ValidateName {
            name: "é".repeat(128)
        }),
        R::NameValidation {
            too_long: Some(true),
            ..
        }
    ));
    for folder in [true, false] {
        error(
            p.rpc(apply(Intent::Relocate {
                before: node(folder),
                parent: "root".into(),
                name: "other".into(),
            })),
            Code::Unsupported,
        );
        let mut before = node(folder);
        before.etag = Some("W/\"weak\"".into());
        error(
            p.rpc(apply(if folder {
                Intent::RemoveFolder { before }
            } else {
                Intent::RemoveFile { before }
            })),
            if folder {
                Code::Unsupported
            } else {
                Code::Invalid
            },
        );
    }
    p.finish();
    assert_eq!(s.count(), 0);
}

fn cancel_stalled_request(p: &mut Plugin, request: Q, waiting: std::sync::mpsc::Receiver<()>) {
    use cirrove_plugin_sdk::protocol::{
        RequestEnvelope, ResponseEnvelope, read_frame_sync, write_frame_sync,
    };
    use std::time::{Duration, Instant};
    let mut send = |id, request| {
        write_frame_sync(
            p.0.stdin.as_mut().unwrap(),
            &RequestEnvelope { id, request },
            &[],
        )
        .unwrap()
    };
    send(2, request);
    waiting.recv_timeout(Duration::from_secs(3)).unwrap();
    let start = Instant::now();
    send(3, Q::ValidateName { name: "ok".into() });
    send(
        4,
        Q::Cancel {
            target_request_id: 2,
        },
    );
    let mut seen = std::collections::HashSet::new();
    for _ in 0..3 {
        let (reply, bytes) =
            read_frame_sync::<ResponseEnvelope>(p.0.stdout.as_mut().unwrap()).unwrap();
        assert!(bytes.is_empty() && seen.insert(reply.id));
        match reply.id {
            2 => error(reply.response, Code::Cancelled),
            3 => assert!(matches!(reply.response, R::NameValidation { .. })),
            4 => assert!(matches!(reply.response, R::Ack)),
            _ => panic!("wrong id"),
        }
    }
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn cancel_interrupts_a_stalled_https_read() {
    use std::{sync::mpsc, time::Duration};
    let (started, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let s = Server::new(move |_, r| {
        r.expect("GET", "a");
        started.send(()).unwrap();
        let _ = gate.recv_timeout(Duration::from_secs(5));
        status(0)
    });
    let mut p = Plugin::new(&s, false);
    cancel_stalled_request(&mut p, read(0, 3), waiting);
    release.send(()).unwrap();
    p.finish();
}

#[test]
fn cancelled_inspect_preserves_staging() {
    use std::{sync::mpsc, time::Duration};
    let (started, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let s = Server::new(move |i, r| {
        r.expect("PROPFIND", "a");
        if i == 0 {
            started.send(()).unwrap();
            let _ = gate.recv_timeout(Duration::from_secs(5));
            return status(0);
        }
        status(404)
    });
    let mut p = Plugin::new(&s, true);
    let request = upload(None, b"new");
    let checkpoint = stage(&mut p, &request, b"new");
    let inspect = || Q::InspectUpload {
        request: request.clone(),
        checkpoint: checkpoint.clone(),
    };
    assert_eq!(staging_files(&p), 1);
    cancel_stalled_request(&mut p, inspect(), waiting);
    assert_eq!(staging_files(&p), 1);
    release.send(()).unwrap();
    assert!(matches!(
        p.rpc(inspect()),
        R::UploadStepOk {
            step: Step::ReadyToCommit { checkpoint: key }
        } if key == checkpoint
    ));
    p.finish();
    assert_eq!(s.count(), 2);
}

#[test]
fn pages_stay_within_the_wire_limit_and_cannot_be_replayed() {
    let s = Server::new(|_, _| {
        let mut entries = folder("");
        for i in 0..3000 {
            entries += &file(&format!("{i}{}", "a".repeat(150)))
        }
        multi(entries)
    });
    let mut p = Plugin::new(&s, false);
    let mut cursor = None;
    let mut ids = std::collections::HashSet::new();
    let mut pages = 0;
    loop {
        let q = || Q::Children {
            scope: scope(),
            parent: "root".into(),
            cursor: cursor.clone(),
        };
        let R::ChildrenPage { nodes, next_cursor } = p.rpc(q()) else {
            panic!("missing page")
        };
        if cursor.is_some() {
            error(p.rpc(q()), Code::CursorExpired)
        }
        pages += 1;
        for node in nodes {
            assert!(ids.insert(node.id));
        }
        cursor = next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(pages > 1 && ids.len() == 3000 && s.count() == 1);
    p.finish();
}

#[test]
fn malformed_endpoints_and_basic_auth_usernames_fail_before_http() {
    use cirrove_plugin_sdk::protocol::{
        RequestEnvelope, ResponseEnvelope, read_frame_sync, write_frame_sync,
    };
    let mut p = Command::new(BIN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut handshake = |endpoint: &str, user: &str| {
        let config = [
            ("endpoint".into(), endpoint.into()),
            ("username".into(), user.into()),
        ]
        .into();
        let request = Q::Handshake {
            account_id: "account".into(),
            provider_id: scope().provider,
            protocol_version: 1,
            write_enabled: false,
            config,
        };
        write_frame_sync(
            p.stdin.as_mut().unwrap(),
            &RequestEnvelope { id: 1, request },
            SECRET,
        )
        .unwrap();
        read_frame_sync::<ResponseEnvelope>(p.stdout.as_mut().unwrap())
            .unwrap()
            .0
            .response
    };
    for endpoint in [
        "http://localhost",
        "https://",
        "https://user@example.test",
        "https://user:pass@example.test",
        "https://example.test?",
        "https://example.test#frag",
        "https://EXAMPLE.test",
        "https://example.test:443",
        "https://example.test:0",
        "https://example.test/a/%2e%2e/b",
        "https://example.test/%2f",
    ] {
        error(handshake(endpoint, "user"), Code::Invalid);
    }
    for user in ["", "a:b", "a\0", "a\nb"] {
        error(handshake("https://example.test", user), Code::Invalid);
    }
    assert!(matches!(
        handshake("https://example.test", "user"),
        R::HandshakeOk { .. }
    ));
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty());
}

#[test]
fn metadata_without_strong_etags_never_authorizes_conditional_io() {
    let s = Server::new(|_, r| {
        let href = format!("https://{}{ROOT}", r.headers["host"]);
        multi(
            folder("")
                + &entry(&(href.clone() + "weak"), false, "W/\"weak\"")
                + &entry(&(href + "none"), false, ""),
        )
    });
    let mut p = Plugin::new(&s, true);
    let R::ChildrenPage { nodes, .. } = p.rpc(children()) else {
        panic!("missing metadata")
    };
    assert_eq!(nodes.len(), 2);
    for n in nodes {
        assert!(n.etag.is_none());
        error(
            p.rpc(Q::ReadRange {
                scope: scope(),
                node: n.clone(),
                offset: 0,
                length: 1,
            }),
            Code::VersionChanged,
        );
        error(
            p.rpc(apply(Intent::RemoveFile { before: n })),
            Code::Invalid,
        );
    }
    p.finish();
    assert_eq!(s.count(), 1);
}

#[test]
fn multiple_chunks_are_bound_to_the_original_request() {
    let data = vec![37; 4 * 1024 * 1024 + 19];
    let s = Server::new(|i, r| {
        if i == 0 {
            r.expect("PROPFIND", "a");
            return multi(file("a"));
        }
        r.expect("PUT", "a");
        assert!(r.body.len() == 4 * 1024 * 1024 + 19 && r.body.iter().all(|b| *b == 37));
        Reply(204, "ETag: \"saved\"\r\n".into(), vec![])
    });
    let mut p = Plugin::new(&s, true);
    let r = upload(Some("\"old\""), &data);
    let checkpoint = stage(&mut p, &r, &data);
    let mut changed = r.clone();
    changed.intent = UploadIntent::Create {
        parent: "root".into(),
        name: "other".into(),
    };
    error(
        commit(&mut p, &changed, &checkpoint),
        Code::CheckpointInvalid,
    );
    assert!(matches!(
        p.rpc(Q::InspectUpload {
            request: r.clone(),
            checkpoint: checkpoint.clone()
        }),
        R::UploadStepOk {
            step: Step::ReadyToCommit { .. }
        }
    ));
    assert!(matches!(
        commit(&mut p, &r, &checkpoint),
        R::UploadStepOk {
            step: Step::Complete { .. }
        }
    ));
    p.finish();
    assert_eq!(s.count(), 2);
}

#[test]
fn redirects_and_interrupted_snapshots_fail_closed() {
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    other.set_nonblocking(true).unwrap();
    let address = other.local_addr().unwrap();
    let s = Server::new(move |i, r| match i {
        0 => Reply(
            307,
            format!("Location: https://{address}/never-forward-this\r\n"),
            vec![],
        ),
        1 => tree(i, r),
        2 => {
            r.expect("PROPFIND", "sub/");
            status(0)
        }
        _ => tree(i, r),
    });
    let mut p = Plugin::new(&s, false);
    error(p.rpc(children()), Code::Protocol);
    assert!(matches!(other.accept(), Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    let changes = || Q::Changes {
        scope: scope(),
        cursor: None,
    };
    error(p.rpc(changes()), Code::Unavailable);
    assert!(matches!(
        p.rpc(changes()),
        R::ChangesPage { complete: true, .. }
    ));
    p.finish();
    assert_eq!(s.count(), 5);
}

#[test]
fn abandoned_listings_cannot_exhaust_continuations() {
    let s = Server::new(|_, _| {
        let mut entries = folder("");
        for i in 0..600 {
            entries += &entry(
                &format!("{ROOT}{i}"),
                false,
                &format!("\"{}\"", "v".repeat(900)),
            );
        }
        multi(entries)
    });
    let mut p = Plugin::new(&s, false);
    let mut first = None;
    for _ in 0..9 {
        let R::ChildrenPage {
            next_cursor: Some(next),
            ..
        } = p.rpc(children())
        else {
            panic!("fresh listing blocked by abandoned cursors")
        };
        first.get_or_insert(next);
    }
    error(
        p.rpc(Q::Children {
            scope: scope(),
            parent: "root".into(),
            cursor: first,
        }),
        Code::CursorExpired,
    );
    p.finish();
}

#[test]
fn folder_removal_is_refused_before_http() {
    let s = Server::new(|_, r| match r.method.as_str() {
        "PROPFIND" => multi(folder("sub/")),
        "DELETE" => status(204),
        _ => panic!("unexpected method"),
    });
    let mut p = Plugin::new(&s, true);
    let result = p.rpc(apply(remove(true)));
    assert_eq!(s.count(), 0);
    error(result, Code::Unsupported);
    error(
        p.rpc(Q::ReconcileMutation {
            request: mutation(remove(true)),
        }),
        Code::Unsupported,
    );
    p.finish();
    assert_eq!(s.count(), 0);
}

#[test]
fn foreign_xml_cannot_supply_a_revision_or_resource_type() {
    let s = Server::new(|_, _| {
        let spoof = file("a")
            .replace(
                r#"<x:getetag>"old""#,
                r#"<x:getetag xmlns:x="urn:foreign">"fake""#,
            )
            .replace(
                "<x:resourcetype>",
                r#"<x:resourcetype><x:collection xmlns:x="urn:foreign"/>"#,
            );
        multi(folder("") + &spoof)
    });
    let mut p = Plugin::new(&s, false);
    let R::ChildrenPage { nodes, .. } = p.rpc(children()) else {
        panic!("missing listing")
    };
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].etag, None);
    assert_eq!(nodes[0].kind, NodeKind::File);
    p.finish();
}

#[test]
fn strong_tags_preserve_quoted_punctuation_empty_and_utf8() {
    let tags = [r#""""#, r#""a,*:é""#];
    let s = Server::new(move |i, r| {
        let tag = tags[i / 2];
        let headers = format!("ETag: {tag}\r\n");
        if i.is_multiple_of(2) {
            r.expect("PUT", "a");
            Reply(201, headers, vec![])
        } else {
            r.expect("GET", "a");
            assert_eq!(r.headers["if-match"], tag);
            Reply(200, headers, b"new".to_vec())
        }
    });
    let mut p = Plugin::new(&s, true);
    for tag in tags {
        let r = upload(None, b"new");
        let key = stage(&mut p, &r, b"new");
        let R::UploadStepOk {
            step: Step::Complete { node },
        } = commit(&mut p, &r, &key)
        else {
            panic!("missing receipt")
        };
        assert_eq!(node.etag.as_deref(), Some(tag));
        assert!(
            p.call(
                Q::ReadRange {
                    scope: scope(),
                    node,
                    offset: 0,
                    length: 3
                },
                &[]
            )
            .1 == b"new"
        );
    }
    p.finish();
    assert_eq!(s.count(), 2 * tags.len());
}

#[test]
fn missing_put_tag_never_acknowledges_competing_or_unverifiable_bytes() {
    let s = Server::new(|i, r| match i % 3 {
        0 => {
            r.expect("PUT", "a");
            assert!(r.body == b"new");
            Reply(204, String::new(), vec![])
        }
        1 => {
            r.expect("PROPFIND", "a");
            assert_eq!(r.headers["depth"], "0");
            multi(file("a").replace("old", "candidate"))
        }
        _ => {
            r.expect("GET", "a");
            assert_eq!(r.headers["if-match"], "\"candidate\"");
            let headers = "ETag: \"candidate\"\r\n";
            match i / 3 {
                0 => Reply(200, headers.into(), b"xyz".to_vec()),
                1 => status(412),
                2 => status(404),
                3 => Reply(
                    200,
                    headers.replace("candidate", "changed"),
                    b"new".to_vec(),
                ),
                4 => Reply(200, headers.into(), b"ne".to_vec()),
                5 => Reply(200, headers.into(), b"new!".to_vec()),
                6 => Reply(200, headers.repeat(2), b"new".to_vec()),
                _ => panic!("extra read"),
            }
        }
    });
    let mut p = Plugin::new(&s, true);
    let r = upload(Some("\"old\""), b"new");
    for _ in 0..7 {
        let key = stage(&mut p, &r, b"new");
        let reply = commit(&mut p, &r, &key);
        assert!(
            !matches!(
                reply,
                R::UploadStepOk {
                    step: Step::Complete { .. }
                }
            ),
            "acknowledged unverified revision"
        );
        error(reply, Code::Uncertain);
        error(
            p.rpc(Q::InspectUpload {
                request: r.clone(),
                checkpoint: key,
            }),
            Code::Uncertain,
        );
    }
    p.finish();
    assert_eq!(s.count(), 21);
}

fn exercise_session_capacity(conflict: bool) {
    let s = Server::new(|_, r| {
        if r.method == "PROPFIND" {
            return multi(file("a"));
        }
        r.expect("PUT", "a");
        Reply(201, "ETag: \"fresh\"\r\n".into(), vec![])
    });
    let mut p = Plugin::new(&s, true);
    let r = upload(None, b"");
    let mut keys = Vec::new();
    for index in 1..=40 {
        let reply = p.rpc(Q::BeginUpload { request: r.clone() });
        if let R::Error { error } = &reply {
            panic!("begin #{index} failed with {:?}", error.code);
        }
        let R::UploadStepOk {
            step: Step::ReadyToCommit { checkpoint },
        } = reply
        else {
            panic!("missing checkpoint")
        };
        if conflict {
            error(
                p.rpc(Q::InspectUpload {
                    request: r.clone(),
                    checkpoint: checkpoint.clone(),
                }),
                Code::Conflict,
            );
        }
        keys.push(checkpoint);
    }
    let fresh = stage(&mut p, &r, b"");
    assert!(matches!(
        commit(&mut p, &r, &fresh),
        R::UploadStepOk {
            step: Step::Complete { .. }
        }
    ));
    let inspect = |index: usize| Q::InspectUpload {
        request: r.clone(),
        checkpoint: keys[index].clone(),
    };
    error(p.rpc(inspect(0)), Code::Uncertain);
    if conflict {
        error(p.rpc(inspect(39)), Code::Uncertain);
    } else {
        error(p.rpc(inspect(39)), Code::Conflict);
    }
    p.finish();
    assert_eq!(s.count(), if conflict { 41 } else { 2 });
}

#[test]
fn inspect_conflicts_release_upload_slots() {
    exercise_session_capacity(true);
}

#[test]
fn abandoned_uploads_cannot_exhaust_staging() {
    exercise_session_capacity(false);
}

#[test]
fn weak_put_tag_requires_full_readback_of_a_strong_candidate() {
    let s = Server::new(|i, r| match i {
        0 | 2 | 4 => {
            r.expect("PUT", "a");
            Reply(200, "ETag: W/\"weak\"\r\n".into(), vec![])
        }
        1 => multi(file("a").replace("\"old\"", "W/\"weak\"")),
        3 => multi(file("a").replace(">3<", ">4<")),
        5 => multi(file("a")),
        6 => {
            r.expect("GET", "a");
            assert_eq!(r.headers["if-match"], "\"old\"");
            Reply(200, "ETag: \"old\"\r\n".into(), b"new".to_vec())
        }
        _ => panic!("unexpected request"),
    });
    let mut p = Plugin::new(&s, true);
    let r = upload(None, b"new");
    for _ in 0..2 {
        let key = stage(&mut p, &r, b"new");
        error(commit(&mut p, &r, &key), Code::Uncertain);
    }
    let key = stage(&mut p, &r, b"new");
    assert!(
        matches!(commit(&mut p, &r, &key), R::UploadStepOk {step: Step::Complete {node}} if node.etag.as_deref()==Some("\"old\""))
    );
    p.finish();
    assert_eq!(s.count(), 7);
}
