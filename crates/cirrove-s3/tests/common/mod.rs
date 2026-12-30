use super::CANARY;
use ring::hmac;
use std::{
    net::{TcpListener, TcpStream},
    thread,
};

mod http;
pub use http::*;

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
        .as_ref()
        .to_vec()
}

pub struct Mock {
    pub endpoint: String,
    worker: thread::JoinHandle<()>,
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
                res.send(&mut stream, head);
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
