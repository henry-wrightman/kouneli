//! What the gateway's tests share: a raw TCP client playing the browser.

use std::future::Future;
use std::time::Duration;

use kouneli_iface::Interface;
use kouneli_types::InterfaceId;
use kouneli_ws::{Origins, WsAcceptor, WsConfig, listen_ws};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

pub const WAIT: Duration = Duration::from_secs(5);

pub fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

pub fn packet(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| i.to_le_bytes()[0] ^ seed).collect()
}

pub fn request(origin: &str) -> Vec<u8> {
    format!(
        "GET /kouneli HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\nOrigin: {origin}\r\n\r\n"
    )
    .into_bytes()
}

/// A browser's frame: `first` byte, then a masked payload.
pub fn masked(first: u8, payload: &[u8]) -> Vec<u8> {
    let mask = [0x11, 0x22, 0x33, 0x44];
    let mut out = vec![first];
    match u8::try_from(payload.len()) {
        Ok(len) if len < 126 => out.push(0x80 | len),
        _ => {
            out.push(0x80 | 126);
            out.extend(u16::try_from(payload.len()).unwrap().to_be_bytes());
        }
    }
    out.extend(mask);
    out.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

/// The response's status line and headers, read up to its blank line.
pub async fn head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        timeout(WAIT, stream.read_exact(&mut byte))
            .await
            .unwrap()
            .unwrap();
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap()
}

/// The gateway's next frame: its first byte and its (unmasked) data.
pub async fn frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut start = [0; 2];
    timeout(WAIT, stream.read_exact(&mut start))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(start[1] & 0x80, 0, "the gateway doesn't mask");
    let mut len = usize::from(start[1]);
    if len == 126 {
        let mut long = [0; 2];
        stream.read_exact(&mut long).await.unwrap();
        len = usize::from(u16::from_be_bytes(long));
    }
    let mut data = vec![0; len];
    stream.read_exact(&mut data).await.unwrap();
    (start[0], data)
}

/// Whether the gateway closes the connection within [`WAIT`].
pub async fn closes<R: AsyncRead + Unpin>(stream: &mut R) -> bool {
    let mut rest = Vec::new();
    timeout(WAIT, stream.read_to_end(&mut rest)).await.is_ok()
}

pub async fn recv(interface: &mut Interface) -> Option<Vec<u8>> {
    timeout(WAIT, interface.recv()).await.unwrap()
}

pub async fn gateway(config: WsConfig) -> WsAcceptor {
    let addr = "127.0.0.1:0".parse().unwrap();
    listen_ws(addr, Origins::loopback(), config).await.unwrap()
}

/// A browser's connection, accepted and upgraded.
pub async fn open(acceptor: &WsAcceptor, id: u32) -> (Interface, TcpStream) {
    let mut stream = TcpStream::connect(acceptor.local_addr().unwrap())
        .await
        .unwrap();
    let interface = acceptor.accept(InterfaceId::new(id)).await.unwrap();
    stream
        .write_all(&request("http://localhost:8080"))
        .await
        .unwrap();
    let head = head(&mut stream).await;
    assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
    assert!(head.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), "{head}");
    (interface, stream)
}
