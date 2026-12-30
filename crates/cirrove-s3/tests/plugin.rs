use cirrove_plugin_protocol::{
    MAX_HEADER_BYTES, MAX_PAYLOAD_BYTES, PluginManifest, RequestEnvelope, ResponseEnvelope,
    RpcRequest, RpcResponse,
};
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
};
const BIN: &str = env!("CARGO_BIN_EXE_cirrove-provider-s3");
const CANARY: &str = "DO-NOT-PRINT-TEST-KEY";

#[test]
fn embedded_manifest() {
    let out = Command::new(BIN)
        .arg("--manifest")
        .output()
        .expect("manifest");
    let manifest: PluginManifest = serde_json::from_slice(&out.stdout).expect("plugin manifest");
    assert_eq!(manifest.provider_id, "ext.cirrove.s3");
    assert_eq!(manifest.protocol_version, 1);
    assert!(!manifest.capabilities.folder_move && !manifest.capabilities.folder_rename);
    assert!(!manifest.capabilities.file_relocate);
    assert!(manifest.allow_configured_https_origin);
}

struct Plugin(Child);
impl Plugin {
    fn start(loopback: bool) -> Self {
        let mut cmd = Command::new(BIN);
        if loopback {
            cmd.arg("--test-loopback");
        }
        Self(
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn"),
        )
    }
    fn call(&mut self, request: RpcRequest, data: &[u8]) -> (RpcResponse, Vec<u8>) {
        let input = self.0.stdin.as_mut().expect("stdin");
        let json = serde_json::to_vec(&RequestEnvelope { id: 42, request }).expect("encode");
        for bytes in [&json[..], data] {
            input
                .write_all(&(bytes.len() as u32).to_be_bytes())
                .expect("length");
            input.write_all(bytes).expect("frame");
        }
        input.flush().expect("flush");
        let stdout = self.0.stdout.as_mut().expect("stdout");
        let mut read = |limit| {
            let mut len = [0; 4];
            stdout.read_exact(&mut len).expect("response length");
            let len = u32::from_be_bytes(len) as usize;
            assert!(len <= limit);
            let mut bytes = vec![0; len];
            stdout.read_exact(&mut bytes).expect("response");
            assert!(!String::from_utf8_lossy(&bytes).contains(CANARY));
            bytes
        };
        let response: ResponseEnvelope =
            serde_json::from_slice(&read(MAX_HEADER_BYTES)).expect("decode");
        assert_eq!(response.id, 42);
        let bytes = read(MAX_PAYLOAD_BYTES);
        if !matches!(response.response, RpcResponse::ReadRangeOk) {
            assert!(bytes.is_empty());
        }
        (response.response, bytes)
    }
    fn rpc(&mut self, r: RpcRequest, data: &[u8]) -> RpcResponse {
        self.call(r, data).0
    }
    fn finish(mut self) {
        assert!(matches!(
            self.rpc(RpcRequest::Shutdown, &[]),
            RpcResponse::Ack
        ));
        let output = self.0.wait_with_output().expect("exit");
        assert!(output.status.success() && output.stderr.is_empty());
    }
}

#[test]
fn framed_roundtrip_and_redacted_errors() {
    let mut p = Plugin::start(false);
    assert!(matches!(
        p.rpc(handshake("https://s3.example.test", false), &secrets()),
        R::HandshakeOk { .. }
    ));
    let reply = p.rpc(
        RpcRequest::VerifyAccount {
            config: Default::default(),
            write_enabled: false,
        },
        CANARY.as_bytes(),
    );
    assert!(matches!(reply, RpcResponse::Error { .. }));
    assert!(matches!(
        p.rpc(RpcRequest::ValidateName { name: "..".into() }, &[]),
        RpcResponse::NameValidation {
            invalid_reason: Some(_),
            ..
        }
    ));
    p.finish();
}

#[test]
fn truncated_frames_exit_cleanly_without_reply() {
    for frame in [
        &b"\0\0"[..],
        b"\0\0\0\x20abcde",
        b"\0\0\0\x24{\"id\":1,\"request\":{\"op\":\"shutdown\"}}\0\0\0\x03x",
    ] {
        let mut p = Plugin::start(false);
        p.0.stdin
            .take()
            .expect("stdin")
            .write_all(frame)
            .expect("write");
        let output = p.0.wait_with_output().expect("exit");
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
}

#[test]
fn whitespace_only_names_fail_validation() {
    let mut p = Plugin::start(false);
    assert!(matches!(
        p.rpc(handshake("https://s3.example.test", true), &secrets()),
        R::HandshakeOk { .. }
    ));
    for name in [" ", "\t", "\u{2003}"] {
        assert!(matches!(
            p.rpc(Q::ValidateName { name: name.into() }, &[]),
            R::NameValidation {
                invalid_reason: Some(_),
                ..
            }
        ));
    }
    assert!(matches!(
        p.rpc(
            Q::ValidateName {
                name: " file ".into()
            },
            &[]
        ),
        R::NameValidation {
            invalid_reason: None,
            ..
        }
    ));
    p.finish();
}

#[test]
fn oversized_frames_rejected_before_body() {
    for header in [true, false] {
        let mut p = Plugin::start(false);
        let input = p.0.stdin.as_mut().expect("stdin");
        if header {
            input
                .write_all(&(MAX_HEADER_BYTES as u32 + 1).to_be_bytes())
                .expect("len");
        } else {
            let header = br#"{"id":1,"request":{"op":"shutdown"}}"#;
            input
                .write_all(&(header.len() as u32).to_be_bytes())
                .expect("len");
            input.write_all(header).expect("header");
            input
                .write_all(&(MAX_PAYLOAD_BYTES as u32 + 1).to_be_bytes())
                .expect("len");
        }
        let output = p.0.wait_with_output().expect("exit");
        assert!(output.status.success() && output.stdout.is_empty() && output.stderr.is_empty());
    }
}

mod common;
use RpcRequest as Q;
use RpcResponse as R;
use cirrove_core::{
    Change, Node, Scope,
    mutation::{MutationIntent as Intent, MutationReceipt, MutationRequest},
    upload::{UploadIntent, UploadRequest},
};
use cirrove_plugin_protocol::{
    WireErrorCode as Code, WireUploadReconciliation as Reconciled, WireUploadStep as Step,
};
use common::{Mock, Reply, entry, hash};
use std::collections::BTreeMap;

fn scope() -> Scope {
    Scope {
        account: "account".into(),
        provider: "ext.cirrove.s3".into(),
        collection: "bucket".into(),
    }
}
fn config(endpoint: &str) -> BTreeMap<String, String> {
    [
        ("bucket", "bucket"),
        ("region", "auto"),
        ("endpoint", endpoint),
        ("prefix", "base"),
        ("access_key_id", "test"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect()
}
fn secrets() -> Vec<u8> {
    format!(r#"{{"secret_access_key":"{CANARY}","session_token":"{CANARY}"}}"#).into_bytes()
}
fn handshake(endpoint: &str, write_enabled: bool) -> Q {
    Q::Handshake {
        protocol_version: 1,
        provider_id: scope().provider,
        account_id: scope().account,
        config: config(endpoint),
        write_enabled,
    }
}
fn expect_error(reply: R, code: Code) {
    let R::Error { error } = reply else {
        panic!("expected wire error")
    };
    assert_eq!(error.code, code);
    if code == Code::Throttled {
        assert_eq!(error.retry_after_ms, Some(7000))
    }
}
fn create(data: &[u8]) -> UploadRequest {
    UploadRequest {
        scope: scope(),
        intent: UploadIntent::Create {
            parent: "s3-root".into(),
            name: "file".into(),
        },
        representation: Default::default(),
        sha256: hash(data),
        size: data.len() as u64,
    }
}
impl Plugin {
    fn connected(mock: &Mock, write: bool) -> Self {
        let mut p = Self::start(true);
        assert!(matches!(
            p.rpc(handshake(&mock.endpoint, write), &secrets()),
            R::HandshakeOk { .. }
        ));
        p
    }
    fn node(&mut self, id: &str) -> Node {
        let R::NodeOk { node } = self.rpc(
            Q::Node {
                scope: scope(),
                id: id.into(),
            },
            &[],
        ) else {
            panic!("node")
        };
        node
    }
    fn begin(&mut self, r: &UploadRequest) -> String {
        let R::UploadStepOk {
            step:
                Step::Continue {
                    checkpoint,
                    next_offset: 0,
                    chunk_length,
                },
        } = self.rpc(Q::BeginUpload { request: r.clone() }, &[])
        else {
            panic!("begin")
        };
        assert_eq!(chunk_length as u64, r.size.min(8 << 20));
        checkpoint
    }
    fn chunk(&mut self, r: &UploadRequest, checkpoint: String, offset: u64, data: &[u8]) -> R {
        self.rpc(
            Q::UploadChunk {
                request: r.clone(),
                checkpoint,
                offset,
            },
            data,
        )
    }
    fn reconcile(&mut self, intent: Intent) -> R {
        self.rpc(
            Q::ReconcileMutation {
                request: MutationRequest {
                    scope: scope(),
                    intent,
                },
            },
            &[],
        )
    }
    fn apply(&mut self, intent: Intent) -> R {
        self.rpc(
            Q::ApplyMutation {
                request: MutationRequest {
                    scope: scope(),
                    intent,
                },
            },
            &[],
        )
    }
}
#[test]
fn verify_snapshot_pagination_and_version_bound_reads() {
    let server = Mock::new(8, |i, r| match i {
        0 => {
            r.expect("GET", "/bucket/?list-type=2&max-keys=1&prefix=base%2F");
            Reply::list("")
        }
        1 => {
            r.expect("GET", "/bucket/?list-type=2&max-keys=100&prefix=base%2F");
            Reply::ok(format!(
                "<ListBucketResult>{}{}<IsTruncated>true</IsTruncated><NextContinuationToken>a+/=</NextContinuationToken></ListBucketResult>",
                entry("dir/", 0, "marker"),
                entry("dir/nested/a", 3, "a")
            ))
        }
        2 => {
            r.expect(
                "GET",
                "/bucket/?continuation-token=a%2B%2F%3D&list-type=2&max-keys=100&prefix=base%2F",
            );
            Reply::list(&entry("dir/nested/b", 3, "b"))
        }
        3 => {
            r.expect(
                "GET",
                "/bucket/?delimiter=%2F&list-type=2&max-keys=100&prefix=base%2Fdir%2F",
            );
            Reply::list(&format!(
                "{}<CommonPrefixes><Prefix>base/dir/nested/</Prefix></CommonPrefixes>{}",
                entry("dir/", 0, "marker"),
                entry("dir/z", 0, "z")
            ))
        }
        4 => {
            r.expect("HEAD", "/bucket/base/a%20b%2B%25%3F");
            Reply::head(4, "v1")
        }
        5..=7 => {
            r.expect("GET", "/bucket/base/a%20b%2B%25%3F");
            assert_eq!(r.headers["range"], "bytes=1-3");
            assert_eq!(r.headers["if-match"], "\"v1\"");
            if i == 6 {
                return Reply::status(412);
            }
            Reply {
                status: 206,
                headers: format!(
                    "ETag: \"v1\"\r\nContent-Range: bytes {}-3/4\r\n",
                    if i == 5 { 1 } else { 0 }
                ),
                body: vec![0, 255, 1],
            }
        }
        _ => unreachable!(),
    });
    let mut p = Plugin::connected(&server, false);
    let R::VerifiedAccount { account, .. } = p.rpc(
        Q::VerifyAccount {
            config: config(&server.endpoint),
            write_enabled: false,
        },
        &secrets(),
    ) else {
        panic!("verify")
    };
    assert_eq!(account.collections[0].root_id, "s3-root");
    let R::ChangesPage {
        changes,
        cursor,
        complete: false,
    } = p.rpc(
        Q::Changes {
            scope: scope(),
            cursor: None,
        },
        &[],
    )
    else {
        panic!("snapshot")
    };
    assert_eq!(changes.len(), 4);
    assert!(
        matches!(&changes[1],Change::Upsert(n) if n.id=="dir:dir" && n.etag.as_deref()==Some("\"marker\""))
    );
    assert!(
        matches!(&changes[3],Change::Upsert(n) if n.id=="obj:dir/nested/a" && n.modified_unix==1577934245 && n.parent_id.as_deref()==Some("dir:dir/nested"))
    );
    let R::ChangesPage {
        changes,
        complete: true,
        ..
    } = p.rpc(
        Q::Changes {
            scope: scope(),
            cursor: Some(cursor),
        },
        &[],
    )
    else {
        panic!("next")
    };
    assert_eq!(changes.len(), 1);
    let R::ChildrenPage { nodes, .. } = p.rpc(
        Q::Children {
            scope: scope(),
            parent: "dir:dir".into(),
            cursor: None,
        },
        &[],
    ) else {
        panic!("children")
    };
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].id, "dir:dir/nested");
    let range = |node: Node, offset| Q::ReadRange {
        scope: scope(),
        node,
        offset,
        length: 9,
    };
    assert!(p.call(range(nodes[1].clone(), 0), &[]).1.is_empty());
    let node = p.node("obj:a b+%?");
    assert_eq!(node.content_version.as_deref(), Some("\"v1\""));
    let (ok, data) = p.call(range(node.clone(), 1), &[]);
    assert!(matches!(ok, R::ReadRangeOk));
    assert_eq!(data, [0, 255, 1]);
    expect_error(p.rpc(range(node.clone(), 1), &[]), Code::VersionChanged);
    expect_error(p.rpc(range(node, 1), &[]), Code::Protocol);
    p.finish();
    server.done();
}

#[test]
fn failures_scope_and_write_policy() {
    let mock = Mock::new(6, |i, _| match i {
        0..=4 => Reply::status([403, 404, 429, 503, 302][i]),
        _ => Reply::list(&entry("outside", 0, "a").replace("base/", "else/")),
    });
    let mut p = Plugin::connected(&mock, false);
    for code in [
        Code::Permission,
        Code::NotFound,
        Code::Throttled,
        Code::Throttled,
        Code::Protocol,
    ] {
        expect_error(
            p.rpc(
                Q::Node {
                    scope: scope(),
                    id: "obj:a".into(),
                },
                &[],
            ),
            code,
        );
    }
    expect_error(
        p.rpc(
            Q::Changes {
                scope: scope(),
                cursor: None,
            },
            &[],
        ),
        Code::Protocol,
    );
    expect_error(
        p.rpc(
            Q::BeginUpload {
                request: create(b"x"),
            },
            &[],
        ),
        Code::Permission,
    );
    expect_error(
        p.rpc(
            Q::Node {
                scope: Scope {
                    account: "other".into(),
                    ..scope()
                },
                id: "obj:x".into(),
            },
            &[],
        ),
        Code::Permission,
    );
    expect_error(
        p.rpc(
            Q::Node {
                scope: scope(),
                id: "obj:../x".into(),
            },
            &[],
        ),
        Code::Protocol,
    );
    p.finish();
    mock.done();
}
#[test]
fn endpoints_are_confined_and_browser_urls_unsigned() {
    let mut p = Plugin::start(false);
    for origin in [
        "http://127.0.0.1:8123",
        "https://user@domain.test",
        "https://domain.test?key=x",
        "https://example.test/other",
    ] {
        expect_error(p.rpc(handshake(origin, false), &secrets()), Code::Protocol);
    }
    let mut req = handshake("https://s3.amazonaws.com", false);
    let Q::Handshake { ref mut config, .. } = req else {
        unreachable!()
    };
    config.insert("region".into(), "us-east-1".into());
    assert!(matches!(p.rpc(req, &secrets()), R::HandshakeOk { .. }));
    let R::WebUrlOk { url: Some(url) } = p.rpc(
        Q::ItemWebUrl {
            scope: scope(),
            id: "obj:x?y".into(),
        },
        &[],
    ) else {
        panic!("url")
    };
    assert_eq!(
        url,
        "https://us-east-1.console.aws.amazon.com/s3/object/bucket?prefix=base%2Fx%3Fy"
    );
    p.finish();
    let mut p = Plugin::start(true);
    expect_error(
        p.rpc(handshake("http://example.test:1234", false), &secrets()),
        Code::Protocol,
    );
    p.finish();
}

#[test]
fn conditional_small_writes_and_uncertain_reconciliation() {
    let mut marker = String::new();
    let mock = Mock::new(10, move |i, r| match i {
        0 | 4 | 6 => {
            r.expect(
                "GET",
                "/bucket/?delimiter=%2F&list-type=2&max-keys=1&prefix=base%2Ffile%2F",
            );
            Reply::list("")
        }
        1 | 5 | 7 => {
            r.expect("PUT", "/bucket/base/file");
            assert_eq!(r.headers["if-none-match"], "*");
            marker.clone_from(&r.headers["x-amz-meta-cirrove-upload"]);
            if i == 7 {
                assert!(r.body.is_empty());
                return Reply::tag("empty");
            }
            assert_eq!(r.body, b"abc");
            Reply::status(if i == 1 { 500 } else { 409 })
        }
        2 => {
            r.expect("HEAD", "/bucket/base/file");
            let mut res = Reply::head(3, "v1");
            res.headers
                .push_str(&format!("x-amz-meta-cirrove-upload: {marker}\r\n"));
            res
        }
        3 => {
            r.expect("GET", "/bucket/base/file");
            assert_eq!(r.headers["if-match"], "\"v1\"");
            Reply {
                body: b"abc".to_vec(),
                ..Reply::tag("v1")
            }
        }
        _ => {
            r.expect("PUT", "/bucket/base/file");
            assert_eq!(r.headers["if-match"], "\"v1\"");
            if i == 8 {
                Reply::tag("v2")
            } else {
                Reply::status(412)
            }
        }
    });
    let mut p = Plugin::connected(&mock, true);
    let mut r = create(b"abc");
    let c = p.begin(&r);
    expect_error(p.chunk(&r, c.clone(), 0, b"abc"), Code::Uncertain);
    assert!(matches!(
        p.rpc(
            Q::ReconcileUpload {
                request: r.clone(),
                checkpoint: Some(c)
            },
            &[]
        ),
        R::UploadReconciled {
            reconciliation: Reconciled::Committed { .. }
        }
    ));
    let c = p.begin(&r);
    expect_error(p.chunk(&r, c.clone(), 1, b"abc"), Code::Invalid);
    expect_error(p.chunk(&r, c, 0, b"abc"), Code::Conflict);
    let empty = create(b"");
    let R::UploadStepOk {
        step: Step::ReadyToCommit { checkpoint },
    } = p.rpc(
        Q::BeginUpload {
            request: empty.clone(),
        },
        &[],
    )
    else {
        panic!("empty")
    };
    assert!(matches!(
        p.rpc(
            Q::CommitUpload {
                request: empty,
                checkpoint
            },
            &[]
        ),
        R::UploadStepOk {
            step: Step::Complete { .. }
        }
    ));
    r.intent = UploadIntent::Replace {
        item: "obj:file".into(),
        expected_etag: "\"v1\"".into(),
    };
    let c = p.begin(&r);
    assert!(
        matches!(p.chunk(&r,c,0,b"abc"),R::UploadStepOk{step:Step::Complete{node}} if node.etag.as_deref()==Some("\"v2\""))
    );
    let c = p.begin(&r);
    expect_error(p.chunk(&r, c, 0, b"abc"), Code::Conflict);
    p.finish();
    mock.done();
}

fn lost_replacement_after_restore(recover: impl FnOnce(UploadRequest, String) -> Q) -> R {
    // The original bytes "abc" have this single-PUT MD5 ETag.
    const ORIGINAL: &str = "900150983cd24fb0d6963f7d28e17f72";
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = listener.local_addr().expect("address");
    let host = address.to_string();
    let endpoint = format!("http://{host}");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept PUT");
        let put = common::Request::read(&mut stream);
        put.verify(&host);
        put.expect("PUT", "/bucket/base/file");
        assert_eq!(put.headers["if-match"], format!("\"{ORIGINAL}\""));
        assert!(put.headers.contains_key("x-amz-meta-cirrove-upload"));
        assert_eq!(put.body, b"xyz");
        // Accept the edit but lose the success response. An external PUT then
        // restores "abc" and its ETag without copying our marker.
        drop(stream);
        let (mut stream, _) = listener.accept().expect("accept HEAD");
        let probe = common::Request::read(&mut stream);
        probe.verify(&host);
        probe.expect("HEAD", "/bucket/base/file");
        Reply::head(3, ORIGINAL).send(&mut stream, true);
    });
    let mut p = Plugin::start(true);
    assert!(matches!(
        p.rpc(handshake(&endpoint, true), &secrets()),
        R::HandshakeOk { .. }
    ));
    let mut request = create(b"xyz");
    request.intent = UploadIntent::Replace {
        item: "obj:file".into(),
        expected_etag: format!("\"{ORIGINAL}\""),
    };
    let checkpoint = p.begin(&request);
    expect_error(
        p.chunk(&request, checkpoint.clone(), 0, b"xyz"),
        Code::Uncertain,
    );
    let result = p.rpc(recover(request, checkpoint), &[]);
    p.finish();
    if !server.is_finished() {
        drop(std::net::TcpStream::connect(address));
    }
    server.join().expect("replacement recovery");
    result
}

#[test]
fn restored_etag_after_lost_replacement_cannot_reconcile_as_uncommitted() {
    let result = lost_replacement_after_restore(|request, checkpoint| Q::ReconcileUpload {
        request,
        checkpoint: Some(checkpoint),
    });
    assert!(!matches!(
        result,
        R::UploadReconciled {
            reconciliation: Reconciled::Uncommitted
        }
    ));
    expect_error(result, Code::Uncertain);
}

#[test]
fn restored_etag_after_lost_replacement_cannot_resume_on_inspection() {
    let result = lost_replacement_after_restore(|request, checkpoint| Q::InspectUpload {
        request,
        checkpoint,
    });
    assert!(!matches!(
        result,
        R::UploadStepOk {
            step: Step::Continue { .. }
        }
    ));
    expect_error(result, Code::Uncertain);
}

#[test]
fn multipart_restart_list_parts_complete_and_abort() {
    const PART: usize = 8 << 20;
    for replace in [false, true] {
        let mock = Mock::new(if replace { 9 } else { 10 }, move |i, r| {
            let i = if replace { i + 1 } else { i };
            match i {
                0 => Reply::list(""),
                1 | 8 => {
                    r.expect("POST", "/bucket/base/file?uploads=");
                    assert!(r.headers.contains_key("x-amz-meta-cirrove-upload"));
                    Reply::ok(
                        "<InitiateMultipartUploadResult><Bucket>bucket</Bucket><Key>base/file</Key><UploadId>id+/</UploadId></InitiateMultipartUploadResult>",
                    )
                }
                2 => {
                    r.expect("PUT", "/bucket/base/file?partNumber=1&uploadId=id%2B%2F");
                    assert_eq!(r.body.len(), PART);
                    Reply::tag("p1")
                }
                3 => {
                    r.expect("GET", "/bucket/base/file?uploadId=id%2B%2F");
                    Reply::ok(format!(
                        "<ListPartsResult><Bucket>bucket</Bucket><Key>base/file</Key><UploadId>id+/</UploadId><IsTruncated>false</IsTruncated><Part><PartNumber>1</PartNumber><Size>{PART}</Size><ETag>\"p1\"</ETag></Part></ListPartsResult>"
                    ))
                }
                4 => {
                    r.expect("HEAD", "/bucket/base/file");
                    if replace {
                        Reply::head(3, "expected")
                    } else {
                        Reply::status(404)
                    }
                }
                5 => {
                    r.expect("PUT", "/bucket/base/file?partNumber=2&uploadId=id%2B%2F");
                    assert_eq!(r.body, [42]);
                    Reply::tag("p2")
                }
                6 => {
                    r.expect("POST", "/bucket/base/file?uploadId=id%2B%2F");
                    assert!(r.body==br#"<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>"p1"</ETag></Part><Part><PartNumber>2</PartNumber><ETag>"p2"</ETag></Part></CompleteMultipartUpload>"#);
                    if replace {
                        assert_eq!(r.headers["if-match"], "\"expected\"");
                        Reply::status(412)
                    } else {
                        assert_eq!(r.headers["if-none-match"], "*");
                        Reply::ok(
                            "<CompleteMultipartUploadResult><Bucket>bucket</Bucket><Key>base/file</Key><ETag>\"done-2\"</ETag></CompleteMultipartUploadResult>",
                        )
                    }
                }
                7 if !replace => Reply::list(""),
                7 | 9 => {
                    r.expect("DELETE", "/bucket/base/file?uploadId=id%2B%2F");
                    Reply::status(204)
                }
                _ => unreachable!(),
            }
        });
        let data = vec![42; PART + 1];
        let mut request = create(&data);
        if replace {
            request.intent = UploadIntent::Replace {
                item: "obj:file".into(),
                expected_etag: "\"expected\"".into(),
            }
        }
        let mut p = Plugin::connected(&mock, true);
        let checkpoint = p.begin(&request);
        let R::UploadStepOk {
            step: Step::Continue { checkpoint, .. },
        } = p.chunk(&request, checkpoint, 0, &data[..PART])
        else {
            panic!("part one")
        };
        p.finish();
        let mut p = Plugin::connected(&mock, true);
        let R::UploadStepOk {
            step:
                Step::Continue {
                    checkpoint,
                    next_offset,
                    chunk_length: 1,
                },
        } = p.rpc(
            Q::InspectUpload {
                request: request.clone(),
                checkpoint,
            },
            &[],
        )
        else {
            panic!("resume")
        };
        assert_eq!(next_offset, PART as u64);
        let R::UploadStepOk {
            step: Step::ReadyToCommit { checkpoint },
        } = p.chunk(&request, checkpoint, next_offset, &[42])
        else {
            panic!("part two")
        };
        let result = p.rpc(
            Q::CommitUpload {
                request: request.clone(),
                checkpoint,
            },
            &[],
        );
        if replace {
            expect_error(result, Code::Conflict)
        } else {
            assert!(
                matches!(result,R::UploadStepOk{step:Step::Complete{node}} if node.etag.as_deref()==Some("\"done-2\""))
            )
        }
        let checkpoint = p.begin(&request);
        assert!(matches!(
            p.rpc(
                Q::AbortUpload {
                    request,
                    checkpoint
                },
                &[]
            ),
            R::AbortedOk
        ));
        p.finish();
        mock.done();
    }
}

#[test]
fn multipart_recovery_requires_open_session_and_current_precondition_or_verified_receipt() {
    const SIZE: usize = (8 << 20) + 1;
    let mut marker = String::new();
    let mock = Mock::new(10, move |i, r| match i {
        0 => {
            r.expect("POST", "/bucket/base/file?uploads=");
            marker.clone_from(&r.headers["x-amz-meta-cirrove-upload"]);
            Reply::ok(
                "<InitiateMultipartUploadResult><Bucket>bucket</Bucket><Key>base/file</Key><UploadId>id</UploadId></InitiateMultipartUploadResult>",
            )
        }
        1 | 3 | 5 | 7 => {
            r.expect("GET", "/bucket/base/file?uploadId=id");
            if i == 1 {
                Reply::ok(
                    "<ListPartsResult><Bucket>bucket</Bucket><Key>base/file</Key><UploadId>id</UploadId><IsTruncated>false</IsTruncated></ListPartsResult>",
                )
            } else {
                Reply::status(404)
            }
        }
        2 | 4 | 6 => {
            r.expect("HEAD", "/bucket/base/file");
            Reply::head(3, if i == 2 { "changed" } else { "original" })
        }
        8 => {
            r.expect("HEAD", "/bucket/base/file");
            let mut reply = Reply::head(SIZE, "done-2");
            reply
                .headers
                .push_str(&format!("x-amz-meta-cirrove-upload: {marker}\r\n"));
            reply
        }
        _ => {
            r.expect("GET", "/bucket/base/file");
            assert_eq!(r.headers["if-match"], "\"done-2\"");
            Reply {
                body: vec![42; SIZE],
                ..Reply::tag("done-2")
            }
        }
    });
    let mut request = create(&vec![42; SIZE]);
    request.intent = UploadIntent::Replace {
        item: "obj:file".into(),
        expected_etag: "\"original\"".into(),
    };
    let mut p = Plugin::connected(&mock, true);
    let checkpoint = p.begin(&request);
    let inspect = Q::InspectUpload {
        request: request.clone(),
        checkpoint: checkpoint.clone(),
    };
    // An open upload cannot resume over a different destination revision.
    expect_error(p.rpc(inspect.clone(), &[]), Code::Conflict);
    // Once the session is gone, even the original ETag proves nothing.
    expect_error(p.rpc(inspect.clone(), &[]), Code::Uncertain);
    expect_error(
        p.rpc(
            Q::ReconcileUpload {
                request,
                checkpoint: Some(checkpoint),
            },
            &[],
        ),
        Code::Uncertain,
    );
    assert!(matches!(
        p.rpc(inspect, &[]),
        R::UploadStepOk {
            step: Step::Complete { .. }
        }
    ));
    p.finish();
    mock.done();
}

#[test]
fn conditional_folder_mutations() {
    let mock = Mock::new(6, |i, r| match i {
        0 => {
            r.expect("HEAD", "/bucket/base/dir");
            Reply::status(404)
        }
        1 => Reply::list(""),
        2 => {
            r.expect("PUT", "/bucket/base/dir/");
            assert!(r.body.is_empty());
            assert_eq!(r.headers["if-none-match"], "*");
            Reply::tag("marker")
        }
        3 => {
            r.expect(
                "GET",
                "/bucket/?delimiter=%2F&list-type=2&max-keys=2&prefix=base%2Fdir%2F",
            );
            Reply::list(&(entry("dir/", 0, "marker") + &entry("dir/a", 1, "a")))
        }
        4 => Reply::list(&entry("dir/", 0, "marker")),
        5 => {
            r.expect("DELETE", "/bucket/base/dir/");
            assert_eq!(r.headers["if-match"], "\"marker\"");
            Reply::status(204)
        }
        _ => unreachable!(),
    });
    let mut p = Plugin::connected(&mock, true);
    let R::MutationApplied {
        receipt: MutationReceipt::Upsert(dir),
    } = p.apply(Intent::CreateFolder {
        parent: "s3-root".into(),
        name: "dir".into(),
    })
    else {
        panic!("mkdir")
    };
    let remove = Intent::RemoveFolder {
        before: dir.clone(),
    };
    expect_error(p.apply(remove.clone()), Code::Conflict);
    expect_error(
        p.apply(Intent::Relocate {
            before: dir.clone(),
            parent: "s3-root".into(),
            name: "bad".into(),
        }),
        Code::Unsupported,
    );
    assert!(matches!(
        p.apply(remove),
        R::MutationApplied {
            receipt: MutationReceipt::Removed { .. }
        }
    ));
    p.finish();
    mock.done();
}

#[test]
fn missing_marker_after_lost_mkdir_cannot_authorize_replay() {
    let mock = Mock::new(5, |i, r| match i {
        0 | 3 => {
            r.expect("HEAD", "/bucket/base/dir");
            Reply::status(404)
        }
        2 => {
            r.expect("PUT", "/bucket/base/dir/");
            Reply::status(500)
        }
        _ => Reply::list(""),
    });
    let mut p = Plugin::connected(&mock, true);
    let intent = Intent::CreateFolder {
        parent: "s3-root".into(),
        name: "dir".into(),
    };
    expect_error(p.apply(intent.clone()), Code::Uncertain);
    expect_error(p.reconcile(intent), Code::Uncertain);
    // A third party could have removed the marker after a successful PUT.
    expect_error(
        p.rpc(
            Q::Node {
                scope: scope(),
                id: "dir:dir".into(),
            },
            &[],
        ),
        Code::NotFound,
    );
    p.finish();
    mock.done();
}

#[test]
fn identical_file_after_lost_delete_cannot_authorize_replay() {
    let mock = Mock::new(3, |i, r| {
        if i == 1 {
            r.expect("DELETE", "/bucket/base/file");
            Reply::status(500)
        } else {
            r.expect("HEAD", "/bucket/base/file");
            Reply::head(3, "v1")
        }
    });
    let mut p = Plugin::connected(&mock, true);
    let before = file_node();
    let intent = Intent::RemoveFile {
        before: before.clone(),
    };
    expect_error(p.apply(intent.clone()), Code::Uncertain);
    expect_error(p.reconcile(intent), Code::Uncertain);
    let recreated = p.node(&before.id);
    assert_eq!((recreated.etag, recreated.size), (before.etag, before.size));
    p.finish();
    mock.done();
}

#[test]
fn identical_marker_after_lost_delete_cannot_authorize_replay() {
    let mock = Mock::new(4, |i, r| match i {
        2 => {
            r.expect("DELETE", "/bucket/base/dir/");
            Reply::status(500)
        }
        _ if r.method == "HEAD" => Reply::head(0, "marker"),
        _ => Reply::list(&entry("dir/", 0, "marker")),
    });
    let mut p = Plugin::connected(&mock, true);
    let before = p.node("dir:dir");
    let intent = Intent::RemoveFolder {
        before: before.clone(),
    };
    expect_error(p.apply(intent.clone()), Code::Uncertain);
    expect_error(p.reconcile(intent), Code::Uncertain);
    let recreated = p.node(&before.id);
    assert_eq!((recreated.etag, recreated.size), (before.etag, before.size));
    p.finish();
    mock.done();
}

#[test]
fn fenced_file_remove() {
    let mock = Mock::new(4, |i, r| match i {
        0 | 2 => {
            r.expect("HEAD", "/bucket/base/file");
            Reply::head(3, "v1")
        }
        1 => {
            r.expect("HEAD", "/bucket/base/file");
            Reply::head(3, "changed")
        }
        3 => {
            r.expect("DELETE", "/bucket/base/file");
            assert_eq!(r.headers["if-match"], "\"v1\"");
            Reply::status(204)
        }
        _ => unreachable!(),
    });
    let mut p = Plugin::connected(&mock, true);
    let before = p.node("obj:file");
    expect_error(
        p.apply(Intent::RemoveFile {
            before: before.clone(),
        }),
        Code::Conflict,
    );
    assert!(matches!(
        p.apply(Intent::RemoveFile { before }),
        R::MutationApplied {
            receipt: MutationReceipt::Removed { .. }
        }
    ));
    p.finish();
    mock.done();
}

#[test]
fn altered_checkpoint_cannot_authorize_upload() {
    let mock = Mock::new(1, |_, _| Reply::list(""));
    let mut p = Plugin::connected(&mock, true);
    let r = create(b"abc");
    let checkpoint = p.begin(&r);
    let mut value: serde_json::Value = serde_json::from_str(&checkpoint).expect("checkpoint json");
    value["nonce"] = serde_json::Value::String("00000000-0000-0000-0000-000000000001".into());
    expect_error(
        p.chunk(&r, value.to_string(), 0, b"abc"),
        Code::CheckpointInvalid,
    );
    let mut other = r.clone();
    other.sha256 = hash(b"xyz");
    expect_error(
        p.chunk(&other, checkpoint, 0, b"xyz"),
        Code::CheckpointInvalid,
    );
    p.finish();
    mock.done();
}
#[test]
fn custom_https_origin_and_path_style_options() {
    let mut p = Plugin::start(false);
    let mut req = handshake("https://s3.example.test:8443", false);
    let Q::Handshake { ref mut config, .. } = req else {
        unreachable!()
    };
    config.insert("path_style".into(), "false".into());
    assert!(matches!(p.rpc(req, &secrets()), R::HandshakeOk { .. }));
    let R::WebUrlOk { url: Some(url) } = p.rpc(
        Q::ItemWebUrl {
            scope: scope(),
            id: "obj:a/%2e%2e/?#".into(),
        },
        &[],
    ) else {
        panic!("url")
    };
    assert_eq!(
        url,
        "https://s3.example.test:8443/bucket/base/a/%252e%252e/%3F%23"
    );
    p.finish();
}

#[test]
fn same_size_without_upload_marker_is_not_a_receipt() {
    let mock = Mock::new(2, |i, r| {
        if i == 0 {
            Reply::list("")
        } else {
            r.expect("HEAD", "/bucket/base/file");
            Reply::head(3, "v2")
        }
    });
    let mut p = Plugin::connected(&mock, true);
    let request = create(b"abc");
    let checkpoint = p.begin(&request);
    expect_error(
        p.chunk(&request, checkpoint.clone(), 0, b"xyz"),
        Code::Invalid,
    );
    expect_error(
        p.rpc(
            Q::ReconcileUpload {
                request,
                checkpoint: Some(checkpoint),
            },
            &[],
        ),
        Code::Uncertain,
    );
    p.finish();
    mock.done();
}

#[test]
fn unsupported_payload_and_wrong_handshake_version_are_rejected() {
    let mut p = Plugin::start(false);
    let mut q = handshake("https://s3.example.test", true);
    let Q::Handshake {
        ref mut protocol_version,
        ..
    } = q
    else {
        unreachable!()
    };
    *protocol_version = 2;
    expect_error(p.rpc(q, &secrets()), Code::Protocol);
    expect_error(
        p.rpc(
            Q::Node {
                scope: scope(),
                id: "s3-root".into(),
            },
            &[],
        ),
        Code::Authentication,
    );
    expect_error(
        p.rpc(Q::ValidateName { name: "ok".into() }, &secrets()),
        Code::Invalid,
    );
    p.finish();
}

#[test]
fn deeply_nested_snapshot_stays_inside_frame_limit() {
    let a = format!("a/{}leaf", "d/".repeat(490));
    let b = format!("b/{}leaf", "d/".repeat(490));
    let first = entry(&a, 2, "a");
    let second = entry(&b, 2, "b");
    let mock = Mock::new(2, move |i, r| {
        if i == 0 {
            return Reply::list(&format!("{first}{second}"));
        }
        assert!(
            r.target
                .ends_with(&format!("start-after=base%2F{}", a.replace('/', "%2F")))
        );
        Reply::list(&second)
    });
    let mut p = Plugin::connected(&mock, false);
    let R::ChangesPage {
        cursor,
        complete: false,
        changes,
    } = p.rpc(
        Q::Changes {
            scope: scope(),
            cursor: None,
        },
        &[],
    )
    else {
        panic!("first deep page")
    };
    assert_eq!(changes.len(), 493);
    let R::ChangesPage {
        complete: true,
        changes,
        ..
    } = p.rpc(
        Q::Changes {
            scope: scope(),
            cursor: Some(cursor),
        },
        &[],
    )
    else {
        panic!("second deep page")
    };
    assert_eq!(changes.len(), 492);
    p.finish();
    mock.done();
}

#[test]
fn handshake_precedes_account_verification_and_name_checks() {
    let mock = Mock::new(1, |_, _| Reply::list(""));
    let mut p = Plugin::start(true);
    let verify = || Q::VerifyAccount {
        config: config(&mock.endpoint),
        write_enabled: false,
    };
    expect_error(p.rpc(verify(), &secrets()), Code::Authentication);
    expect_error(
        p.rpc(Q::ValidateName { name: "ok".into() }, &[]),
        Code::Authentication,
    );
    assert!(matches!(
        p.rpc(handshake(&mock.endpoint, false), &secrets()),
        R::HandshakeOk { .. }
    ));
    assert!(matches!(
        p.rpc(verify(), &secrets()),
        R::VerifiedAccount { .. }
    ));
    p.finish();
    mock.done();
}

#[test]
fn verifier_canary_does_not_relax_credential_schema() {
    let mut p = Plugin::start(false);
    for invalid in [
        br#"{"cirrove_canary":"unused"}"#.as_slice(),
        br#"{"secret_access_key":"a","cirrove_canary":"unused","other":"extra"}"#,
        br#"{"secret_access_key":"a","cirrove_canary":"a","cirrove_canary":"b"}"#,
        br#"["a","b"]"#,
    ] {
        expect_error(
            p.rpc(handshake("https://s3.example.test", false), invalid),
            Code::Authentication,
        );
    }
    p.finish();
}

fn file_node() -> Node {
    Node {
        id: "obj:file".into(),
        name: "file".into(),
        parent_id: Some("s3-root".into()),
        kind: cirrove_core::NodeKind::File,
        size: 3,
        etag: Some("\"v1\"".into()),
        content_version: None,
        modified_unix: 0,
        target: None,
        package: false,
    }
}

#[tokio::test]
async fn relocation_never_contacts_s3() -> anyhow::Result<()> {
    use cirrove_core::{
        CancellationToken, ReadProvider,
        mutation::{MutationError, MutationProvider},
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let s3 = cirrove_s3::S3::test_loopback(
        "account",
        &config(&format!("http://{}", listener.local_addr()?)),
        &secrets(),
        true,
    )?;
    let request = MutationRequest {
        scope: scope(),
        intent: Intent::Relocate {
            before: file_node(),
            parent: "s3-root".into(),
            name: "dest".into(),
        },
    };
    let cancel = CancellationToken::new();
    tokio::select! {
        _ = listener.accept() => panic!("relocation contacted S3"),
        _ = async {
            assert!(matches!(s3.mutate(&request,&cancel).await, Err(MutationError::Unsupported(_))));
            assert!(matches!(s3.reconcile_mutation(&request,&cancel).await, Err(MutationError::Unsupported(_))));
            assert!(!s3.supports_file_relocate());
        } => {}
    }
    Ok(())
}

#[test]
fn full_length_key_skips_impossible_folder_probe() {
    let mock = Mock::new(1, |_, r| {
        assert_eq!(r.method, "PUT");
        assert_eq!(r.target.strip_prefix("/bucket/").expect("key").len(), 1024);
        assert_eq!(r.headers["if-none-match"], "*");
        Reply::tag("new")
    });
    let mut p = Plugin::connected(&mock, true);
    let mut r = create(b"x");
    r.intent = UploadIntent::Create {
        parent: format!("dir:{}", "a".repeat(1017)),
        name: "x".into(),
    };
    let c = p.begin(&r);
    assert!(matches!(
        p.chunk(&r, c, 0, b"x"),
        R::UploadStepOk {
            step: Step::Complete { .. }
        }
    ));
    p.finish();
    mock.done();
}

#[test]
fn prior_create_disappearing_after_lost_reply_is_uncertain() {
    let mock = Mock::new(3, |i, r| match i {
        0 => Reply::list(""),
        1 => {
            r.expect("PUT", "/bucket/base/file");
            Reply::status(500)
        }
        _ => {
            r.expect("HEAD", "/bucket/base/file");
            Reply::status(404)
        }
    });
    let mut p = Plugin::connected(&mock, true);
    let request = create(b"abc");
    let checkpoint = p.begin(&request);
    expect_error(
        p.chunk(&request, checkpoint.clone(), 0, b"abc"),
        Code::Uncertain,
    );
    expect_error(
        p.rpc(
            Q::ReconcileUpload {
                request,
                checkpoint: Some(checkpoint),
            },
            &[],
        ),
        Code::Uncertain,
    );
    p.finish();
    mock.done();
}

#[test]
fn matching_marker_and_size_require_verified_content() {
    for case in ["altered", "changed", "truncated", "oversized", "wrong-etag"] {
        let mut marker = String::new();
        let mock = Mock::new(4, move |i, r| match i {
            0 => Reply::list(""),
            1 => {
                r.expect("PUT", "/bucket/base/file");
                marker.clone_from(&r.headers["x-amz-meta-cirrove-upload"]);
                Reply::status(500)
            }
            2 => {
                r.expect("HEAD", "/bucket/base/file");
                let mut reply = Reply::head(3, "v2");
                reply
                    .headers
                    .push_str(&format!("x-amz-meta-cirrove-upload: {marker}\r\n"));
                reply
            }
            _ => {
                r.expect("GET", "/bucket/base/file");
                assert_eq!(r.headers["if-match"], "\"v2\"");
                let mut reply = Reply::tag("v2");
                reply.body = match case {
                    "altered" => b"xyz".to_vec(),
                    "changed" => return Reply::status(412),
                    "truncated" => b"ab".to_vec(),
                    "oversized" => b"abcd".to_vec(),
                    _ => {
                        reply = Reply::tag("v3");
                        b"abc".to_vec()
                    }
                };
                reply
            }
        });
        let mut p = Plugin::connected(&mock, true);
        let request = create(b"abc");
        let checkpoint = p.begin(&request);
        expect_error(
            p.chunk(&request, checkpoint.clone(), 0, b"abc"),
            Code::Uncertain,
        );
        expect_error(
            p.rpc(
                Q::ReconcileUpload {
                    request,
                    checkpoint: Some(checkpoint),
                },
                &[],
            ),
            Code::Uncertain,
        );
        p.finish();
        mock.done();
    }
}

#[tokio::test]
async fn control_frames_reach_active_read_behind_another_request() -> anyhow::Result<()> {
    use cirrove_plugin_protocol::{read_frame, write_frame};
    use tokio::{
        io::AsyncReadExt,
        time::{Duration, timeout},
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let mut child = tokio::process::Command::new(BIN)
        .arg("--test-loopback")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let input = child.stdin.as_mut().expect("stdin");
    let output = child.stdout.as_mut().expect("stdout");
    let request = handshake(&format!("http://{}", listener.local_addr()?), false);
    write_frame(input, &RequestEnvelope { id: 1, request }, &secrets()).await?;
    assert!(matches!(
        read_frame::<ResponseEnvelope>(output).await?.0.response,
        R::HandshakeOk { .. }
    ));
    for (id, control) in [
        (
            2,
            Q::Cancel {
                target_request_id: 2,
            },
        ),
        (5, Q::Shutdown),
    ] {
        let request = Q::ReadRange {
            scope: scope(),
            node: file_node(),
            offset: 0,
            length: 3,
        };
        write_frame(input, &RequestEnvelope { id, request }, &[]).await?;
        let (mut stalled, _) = timeout(Duration::from_secs(3), listener.accept()).await??;
        let mut first = [0; 3];
        stalled.read_exact(&mut first).await?;
        assert_eq!(&first, b"GET");
        if id == 2 {
            write_frame(
                input,
                &RequestEnvelope {
                    id: 3,
                    request: Q::ValidateName { name: "ok".into() },
                },
                &[],
            )
            .await?;
        }
        write_frame(
            input,
            &RequestEnvelope {
                id: id + 2,
                request: control,
            },
            &[],
        )
        .await?;
        timeout(Duration::from_millis(500), async {
            let mut seen = std::collections::HashSet::new();
            for _ in 0..if id == 2 { 3 } else { 2 } {
                let (reply, bytes) = read_frame::<ResponseEnvelope>(output).await?;
                assert!(bytes.is_empty() && seen.insert(reply.id));
                match reply.id {
                    n if n == id => expect_error(reply.response, Code::Cancelled),
                    3 if id == 2 => assert!(matches!(reply.response, R::NameValidation { .. })),
                    n if n == id + 2 => {
                        assert!(matches!(reply.response, R::Ack));
                        if id == 5 {
                            assert!(seen.contains(&id));
                        }
                    }
                    _ => panic!("unexpected response"),
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
    }
    assert!(
        timeout(Duration::from_secs(3), child.wait())
            .await??
            .success()
    );
    Ok(())
}
