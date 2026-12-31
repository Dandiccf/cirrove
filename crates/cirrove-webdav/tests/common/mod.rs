use cirrove_core::Scope;
use cirrove_plugin_sdk::{Config, protocol::*};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use tokio_rustls::rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};

pub const BIN: &str = env!("CARGO_BIN_EXE_cirrove-provider-webdav");
pub const ROOT: &str = "/dav/My%20Docs/";
pub const SECRET: &[u8] = br#"{"password":"fixture","cirrove_canary":"never-forward-this"}"#;

pub fn scope() -> Scope {
    Scope {
        account: "account".into(),
        provider: "ext.cirrove.webdav".into(),
        collection: "webdav".into(),
    }
}

pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}
impl Request {
    fn read(stream: &mut impl Read) -> Self {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap().into();
        let path = parts.next().unwrap().into();
        let mut headers = BTreeMap::new();
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            let (key, value) = line.trim().split_once(':').unwrap();
            assert!(
                headers
                    .insert(key.to_ascii_lowercase(), value.trim().to_owned())
                    .is_none()
            );
        }
        let mut body = vec![
            0;
            headers
                .get("content-length")
                .map_or(0, |v| v.parse().unwrap())
        ];
        reader.read_exact(&mut body).unwrap();
        // Check the exact credentials, including absence of the verifier's extra field.
        assert!(
            headers
                .get("authorization")
                .is_some_and(|v| v == "Basic dXNlcjpmaXh0dXJl")
        );
        Self {
            method,
            path,
            headers,
            body,
        }
    }
    pub fn expect(&self, method: &str, rel: &str) {
        assert!(
            self.method == method && self.path == format!("{ROOT}{rel}"),
            "unexpected DAV request"
        );
    }
}
pub struct Reply(pub u16, pub String, pub Vec<u8>);
pub fn status(code: u16) -> Reply {
    Reply(code, String::new(), b"never-forward-this".to_vec())
}
pub fn entry(href: &str, folder: bool, tag: &str) -> String {
    let kind = if folder { "<x:collection/>" } else { "" };
    format!(
        r#"<x:response><x:href>{href}</x:href><x:propstat><x:prop>
    <x:resourcetype>{kind}</x:resourcetype><x:getetag>{tag}</x:getetag>
    <x:getcontentlength>3</x:getcontentlength><x:getlastmodified>Wed, 21 Oct 2015 07:28:00 GMT</x:getlastmodified>
    </x:prop><x:status>HTTP/1.1 200 OK</x:status></x:propstat></x:response>"#
    )
}
pub fn multi(entries: String) -> Reply {
    Reply(
        207,
        String::new(),
        format!(r#"<x:multistatus xmlns:x="DAV:">{entries}</x:multistatus>"#).into_bytes(),
    )
}
pub fn folder(path: &str) -> String {
    entry(&format!("{ROOT}{path}"), true, "\"folder\"")
}
pub fn file(path: &str) -> String {
    entry(&format!("{ROOT}{path}"), false, "\"old\"")
}

pub struct Server {
    pub tls: tempfile::TempDir,
    address: SocketAddr,
    count: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    pub fn new(mut respond: impl FnMut(usize, Request) -> Reply + Send + 'static) -> Self {
        let tls = tempfile::tempdir().unwrap();
        assert!(
            Command::new("openssl")
                .current_dir(tls.path())
                .args([
                    "req",
                    "-x509",
                    "-newkey",
                    "ec",
                    "-pkeyopt",
                    "ec_paramgen_curve:prime256v1",
                    "-nodes",
                    "-subj",
                    "/CN=loopback",
                    "-addext",
                    "subjectAltName=IP:127.0.0.1",
                    "-addext",
                    "basicConstraints=critical,CA:FALSE",
                    "-keyout",
                    "key.pem",
                    "-out",
                    "cert.pem",
                ])
                .output()
                .unwrap()
                .status
                .success()
        );
        let config = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from_pem_file(tls.path().join("cert.pem")).unwrap()],
                    PrivateKeyDer::from_pem_file(tls.path().join("key.pem")).unwrap(),
                )
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = thread::spawn({
            let count = count.clone();
            let stop = stop.clone();
            move || loop {
                let (socket, _) = listener.accept().unwrap();
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut stream =
                    StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), socket);
                let request = Request::read(&mut stream);
                let Reply(code, headers, body) =
                    respond(count.fetch_add(1, Ordering::SeqCst), request);
                if code == 0 {
                    continue;
                } // lost response
                write!(stream,"HTTP/1.1 {code} Test\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n",body.len()).unwrap();
                let _ = stream.write_all(&body);
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        });
        Self {
            tls,
            address,
            count,
            stop,
            worker: Some(worker),
        }
    }
    pub fn config(&self) -> Config {
        Config::from([
            ("endpoint".into(), format!("https://{}/dav/", self.address)),
            ("username".into(), "user".into()),
            ("root_path".into(), "My Docs".into()),
        ])
    }
    pub fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if self.worker.take().unwrap().join().is_err() && !thread::panicking() {
            panic!("fixture failed")
        }
    }
}

pub struct Plugin(pub Child);
impl Plugin {
    pub fn new(s: &Server, write_enabled: bool) -> Self {
        let mut p = Self(
            Command::new(BIN)
                .env("SSL_CERT_FILE", s.tls.path().join("cert.pem"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let request = RpcRequest::Handshake {
            protocol_version: 1,
            provider_id: scope().provider,
            account_id: scope().account,
            config: s.config(),
            write_enabled,
        };
        assert!(matches!(
            p.call(request, SECRET).0,
            RpcResponse::HandshakeOk { .. }
        ));
        p
    }
    pub fn call(&mut self, request: RpcRequest, bytes: &[u8]) -> (RpcResponse, Vec<u8>) {
        write_frame_sync(
            self.0.stdin.as_mut().unwrap(),
            &RequestEnvelope { id: 1, request },
            bytes,
        )
        .unwrap();
        let (reply, payload) =
            read_frame_sync::<ResponseEnvelope>(self.0.stdout.as_mut().unwrap()).unwrap();
        assert_eq!(reply.id, 1);
        assert!(
            !serde_json::to_string(&reply)
                .unwrap()
                .contains("never-forward-this")
        );
        assert!(payload.is_empty() || matches!(reply.response, RpcResponse::ReadRangeOk));
        (reply.response, payload)
    }
    pub fn rpc(&mut self, request: RpcRequest) -> RpcResponse {
        self.call(request, &[]).0
    }
    pub fn finish(mut self) {
        assert!(matches!(self.rpc(RpcRequest::Shutdown), RpcResponse::Ack));
        let out = self.0.wait_with_output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty() && out.stdout.is_empty());
    }
}
