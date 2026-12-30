use super::CANARY;
use ring::hmac;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
};

pub struct Mock {
    pub endpoint: String,
    worker: thread::JoinHandle<()>,
}
pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}
pub struct Reply {
    pub status: u16,
    pub headers: String,
    pub body: Vec<u8>,
}
impl Reply {
    pub fn ok(text: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: String::new(),
            body: text.into(),
        }
    }
    pub fn status(code: u16) -> Self {
        Self {
            status: code,
            headers: "Retry-After: 7\r\n".into(),
            body: format!("<Error><Message>{CANARY}</Message></Error>").into_bytes(),
        }
    }
    pub fn head(size: usize, tag: &str) -> Self {
        Self {
            status: 200,
            headers: format!(
                "ETag: \"{tag}\"\r\nContent-Length: {size}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n"
            ),
            body: vec![],
        }
    }
    pub fn tag(tag: &str) -> Self {
        Self {
            headers: format!("ETag: \"{tag}\"\r\n"),
            ..Self::ok("")
        }
    }
    pub fn list(entries: &str) -> Self {
        Self::ok(format!(
            "<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><IsTruncated>false</IsTruncated>{entries}</ListBucketResult>"
        ))
    }
}
pub fn entry(key: &str, size: usize, tag: &str) -> String {
    format!(
        "<Contents><Key>base/{key}</Key><Size>{size}</Size><ETag>&quot;{tag}&quot;</ETag><LastModified>2020-01-02T03:04:05.000Z</LastModified></Contents>"
    )
}
pub fn hash(body: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(body))
}
impl Request {
    fn read(stream: &mut TcpStream) -> Self {
        let mut reader = BufReader::new(stream);
        let mut first = String::new();
        reader.read_line(&mut first).expect("request line");
        let mut words = first.split_whitespace();
        let method = words.next().expect("method").into();
        let target = words.next().expect("target").into();
        let mut headers = BTreeMap::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("header");
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.trim().split_once(':').expect("field");
            assert!(
                headers
                    .insert(name.to_ascii_lowercase(), value.trim().to_owned())
                    .is_none()
            );
        }
        let mut body = vec![
            0;
            headers
                .get("content-length")
                .map(|v| v.parse().expect("size"))
                .unwrap_or(0)
        ];
        reader.read_exact(&mut body).expect("body");
        Self {
            method,
            target,
            headers,
            body,
        }
    }
    fn verify(&self, host: &str) {
        let h = &self.headers;
        assert_eq!(h["host"], host);
        assert!(h["x-amz-security-token"] == CANARY);
        let auth = &h["authorization"];
        let timestamp = &h["x-amz-date"];
        let day = &timestamp[..8];
        let scope = format!("{day}/auto/s3/aws4_request");
        let mut fields = auth.split(',').map(str::trim);
        assert!(fields.next() == Some(&format!("AWS4-HMAC-SHA256 Credential=test/{scope}")));
        let names = fields
            .next()
            .and_then(|v| v.strip_prefix("SignedHeaders="))
            .expect("signed names");
        let signature = fields
            .next()
            .and_then(|v| v.strip_prefix("Signature="))
            .expect("signature");
        let expected = h
            .keys()
            .filter(|s| {
                s.starts_with("x-amz-")
                    || s.starts_with("if-")
                    || matches!(s.as_str(), "range" | "host" | "content-type")
            })
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(";");
        assert_eq!(names, expected);
        let (path, query) = self.target.split_once('?').unwrap_or((&self.target, ""));
        assert!(query.split('&').is_sorted());
        let headers: String = names
            .split(';')
            .map(|key| format!("{key}:{}\n", h[key]))
            .collect();
        let digest = hash(&self.body);
        assert!(digest == h["x-amz-content-sha256"]);
        let canonical = [self.method.as_str(), path, query, &headers, names, &digest].join("\n");
        let message = ["AWS4-HMAC-SHA256", timestamp, &scope, &hash(canonical)].join("\n");
        let mut key = format!("AWS4{CANARY}").into_bytes();
        for value in [day, "auto", "s3", "aws4_request"] {
            key = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &key), value.as_bytes())
                .as_ref()
                .to_vec();
        }
        let result = hmac::verify(
            &hmac::Key::new(hmac::HMAC_SHA256, &key),
            message.as_bytes(),
            &hex::decode(signature).expect("hex"),
        );
        assert!(result.is_ok());
    }
    pub fn expect(&self, method: &str, target: &str) {
        assert_eq!(self.method, method);
        assert!(self.target == target, "unexpected S3 target");
    }
}

impl Mock {
    pub fn new(
        count: usize,
        mut handler: impl FnMut(usize, Request) -> Reply + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let host = listener.local_addr().expect("address").to_string();
        let endpoint = format!("http://{host}");
        let worker = thread::spawn(move || {
            for i in 0..count {
                let (mut stream, _) = listener.accept().expect("accept");
                let req = Request::read(&mut stream);
                req.verify(&host);
                let head = req.method == "HEAD";
                let res = handler(i, req);
                write!(
                    stream,
                    "HTTP/1.1 {} Test\r\nConnection: close\r\n{}",
                    res.status, res.headers
                )
                .expect("reply");
                if !res.headers.contains("Content-Length:") {
                    write!(stream, "Content-Length: {}\r\n", res.body.len()).expect("length");
                }
                stream.write_all(b"\r\n").expect("headers");
                if !head {
                    let _ = stream.write_all(&res.body);
                }
            }
        });
        Self { endpoint, worker }
    }
    pub fn done(self) {
        // Wake the listener if a required request was skipped.
        if !self.worker.is_finished() {
            drop(TcpStream::connect(&self.endpoint[7..]));
        }
        self.worker.join().expect("mock expectations");
    }
}
