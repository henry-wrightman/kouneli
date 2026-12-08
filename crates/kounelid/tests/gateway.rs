//! `kounelid run --gateway` end to end (spec §7, ADR 0014, D116): a raw TCP
//! client as the browser connects through the gateway, joins the node and
//! hears its announces, and is let go when the node stops; a page from an
//! origin not listed is refused; and an address in use stops the daemon
//! before it starts.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use kounelid::cli::{Command, RunConfig, parse};
use kounelid::daemon::{RunError, start};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(10);

/// A fresh, private data directory, removed when dropped.
struct Data(PathBuf);

impl Data {
    fn new(name: &str) -> Self {
        let name = format!("kounelid-gateway-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The tests here pick ports, so they run one at a time: another's bind
/// can't take a port between [`free_port`] and the daemon's.
static PORTS: Mutex<()> = Mutex::new(());

fn run<F: Future>(future: F) -> F::Output {
    let _one = PORTS.lock().unwrap_or_else(PoisonError::into_inner);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn config(data: &Data, flags: &str) -> RunConfig {
    let line = format!("run --data {} --transport {flags}", data.0.display());
    match parse(line.split_whitespace().map(str::to_owned)) {
        Ok(Command::Run(config)) => config,
        other => panic!("{other:?}"),
    }
}

/// A port nothing listens on, a moment ago.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Connects as a page of `origin` and returns the response's head.
async fn connect(port: u16, origin: &str) -> (TcpStream, String) {
    let mut browser = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
         Origin: {origin}\r\n\r\n"
    );
    browser.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        timeout(WAIT, browser.read_exact(&mut byte))
            .await
            .unwrap()
            .unwrap();
        head.push(byte[0]);
    }
    (browser, String::from_utf8(head).unwrap())
}

#[test]
fn a_browser_joins_the_node_through_the_gateway() {
    run(async {
        let data = Data::new("joins");
        let port = free_port();
        let flags = format!("--aspect ithrane.zone --gateway 127.0.0.1:{port}");
        let node = start(&config(&data, &flags)).await.unwrap();
        let (mut browser, head) = connect(port, "http://localhost:3000").await;
        assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
        for _ in 0..500 {
            if node.interfaces() == 1 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(node.interfaces(), 1);
        let mut first = [0; 2];
        timeout(WAIT, browser.read_exact(&mut first))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first[0], 0x82, "the node's announce, as a binary message");
        node.shutdown();
        let mut rest = Vec::new();
        let closed = timeout(WAIT, browser.read_to_end(&mut rest)).await;
        assert!(closed.is_ok(), "its connection closes with the node");
        let mut freed = false;
        for _ in 0..200 {
            freed = std::net::TcpListener::bind(("127.0.0.1", port)).is_ok();
            if freed {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(freed, "the gateway lets go of its port");
    });
}

#[test]
fn a_page_from_an_origin_not_listed_is_refused() {
    run(async {
        let data = Data::new("refused");
        let port = free_port();
        let flags = format!("--gateway 127.0.0.1:{port} --gateway-origin https://zone.example");
        let _node = start(&config(&data, &flags)).await.unwrap();
        let (_, head) = connect(port, "http://localhost:3000").await;
        assert!(head.starts_with("HTTP/1.1 403 "), "{head}");
        let (_, head) = connect(port, "https://zone.example").await;
        assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
    });
}

#[test]
fn a_gateway_address_in_use_stops_the_daemon() {
    run(async {
        let data = Data::new("in-use");
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = taken.local_addr().unwrap();
        let started = start(&config(&data, &format!("--gateway {addr}"))).await;
        match started {
            Err(RunError::Interface(at, error)) => {
                assert_eq!(at, addr);
                assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
            }
            other => panic!("{:?}", other.map(|_| ())),
        }
    });
}
