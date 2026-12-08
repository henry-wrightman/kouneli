//! A node on a thread of its own (ADR 0006): started, driven and stopped
//! from a caller with no Tokio runtime, the way the Android bindings use it.
//! The futures here are polled by a few lines of executor below, as a
//! foreign one such as Kotlin's coroutines would poll them (ADR 0003 rule 5).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::future::Future;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use bytes::Bytes;
use kouneli_core::{Aspect, Delivery, Destination, InboundConfig, Network, Priority, SendError};
use kouneli_iface::BluetoothLink;
use kouneli_iface::TcpConfig;
use kouneli_node::IdentityKeys;
use kouneli_runner::emission::EmissionStore;
use kouneli_runner::{NodeOptions, NodeThread};

/// Wakes the thread polling a future.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Polls `future` on this thread until it's ready, parking in between.
fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        thread::park_timeout(Duration::from_millis(50));
    }
}

/// A fresh directory with mode 0700, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "kouneli-thread-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn start(dir: &Dir) -> NodeThread {
    start_with(dir, NodeOptions::default())
}

fn start_with(dir: &Dir, options: NodeOptions) -> NodeThread {
    let store = EmissionStore::open(&dir.0).unwrap();
    let keys = IdentityKeys::generate().unwrap();
    NodeThread::start(keys, InboundConfig::default(), options, store).unwrap()
}

fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
}

fn any_port() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

/// Sends `payload` once `to` has a path, for at most ten seconds.
fn send_when_reachable(from: &NodeThread, to: &Destination, payload: &'static [u8]) -> Delivery {
    let network = from.network();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        let sending = network.send(to, Priority::Consensus, Bytes::from_static(payload));
        match block_on(sending) {
            Err(SendError::NoPath) => thread::sleep(Duration::from_millis(10)),
            result => return block_on(result.unwrap().delivered()),
        }
    }
    panic!("no path within ten seconds");
}

#[test]
fn two_nodes_on_their_own_threads_talk_without_a_runtime_of_the_callers() {
    let (dir_a, dir_b) = (Dir::new(), Dir::new());
    let (a, b) = (start(&dir_a), start(&dir_b));
    let at_a = a.network().subscribe(&aspect());
    let to_a = a.register(&aspect());
    let addr = block_on(a.listen(any_port(), TcpConfig::default())).unwrap();
    b.dial(addr, TcpConfig::default());

    assert_eq!(
        send_when_reachable(&b, &to_a, b"hello"),
        Delivery::Delivered
    );
    let message = block_on(at_a.recv()).unwrap();
    assert_eq!(&message.payload[..], b"hello");
}

/// A UDP port on the loopback address that was free a moment ago.
fn free_udp_port() -> SocketAddr {
    UdpSocket::bind(any_port()).unwrap().local_addr().unwrap()
}

#[test]
fn two_nodes_on_their_own_threads_talk_over_udp() {
    let (dir_a, dir_b) = (Dir::new(), Dir::new());
    let (a, b) = (start(&dir_a), start(&dir_b));
    let (a_addr, b_addr) = (free_udp_port(), free_udp_port());
    block_on(a.open_udp(a_addr, b_addr)).unwrap();
    block_on(b.open_udp(b_addr, a_addr)).unwrap();
    let at_a = a.network().subscribe(&aspect());
    let to_a = a.register(&aspect());

    send_when_reachable(&b, &to_a, b"over udp");
    assert_eq!(&block_on(at_a.recv()).unwrap().payload[..], b"over udp");
}

/// Moves `from`'s chunks into `to` on a thread of its own, as Kotlin does
/// over GATT, until either link closes.
fn pump(from: &Arc<BluetoothLink>, to: &Arc<BluetoothLink>) {
    let (from, to) = (Arc::clone(from), Arc::clone(to));
    thread::spawn(move || {
        while let Some(chunk) = block_on(from.pull()) {
            if to.push(&chunk).is_err() {
                return;
            }
        }
    });
}

#[test]
fn two_nodes_on_their_own_threads_talk_over_bluetooth_links() {
    let (dir_a, dir_b) = (Dir::new(), Dir::new());
    let (a, b) = (start(&dir_a), start(&dir_b));
    let (on_a, on_b) = (
        Arc::new(a.open_bluetooth().unwrap()),
        Arc::new(b.open_bluetooth().unwrap()),
    );
    on_b.set_chunk_size(185);
    pump(&on_a, &on_b);
    pump(&on_b, &on_a);
    let at_a = a.network().subscribe(&aspect());
    let to_a = a.register(&aspect());

    assert_eq!(
        send_when_reachable(&b, &to_a, b"over gatt"),
        Delivery::Delivered
    );
    assert_eq!(&block_on(at_a.recv()).unwrap().payload[..], b"over gatt");
}

#[test]
fn dropping_the_node_stops_its_thread_and_closes_what_it_listened_on() {
    let dir = Dir::new();
    let node = start(&dir);
    let addr = block_on(node.listen(any_port(), TcpConfig::default())).unwrap();
    assert!(TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok());
    let watch = node.watch();

    drop(node);
    assert!(watch.is_stopped());
    assert!(TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err());
}

#[test]
fn a_node_shut_down_refuses_to_listen_and_its_streams_end() {
    let dir = Dir::new();
    let node = start(&dir);
    let inbound = node.network().subscribe(&aspect());

    node.shutdown();
    assert!(node.is_stopped());
    assert!(block_on(node.listen(any_port(), TcpConfig::default())).is_err());
    assert!(block_on(node.open_udp(free_udp_port(), free_udp_port())).is_err());
    assert!(node.open_bluetooth().is_err());
    assert!(block_on(inbound.recv()).is_none());
}

#[test]
fn links_are_on_by_default_and_a_node_can_turn_them_off() {
    // Off, a node sends single packets only, as on LoRa where each
    // handshake's airtime counts (D85).
    assert!(NodeOptions::default().open_links);
    for (open, links) in [(true, 1), (false, 0)] {
        let (dir_a, dir_b) = (Dir::new(), Dir::new());
        let a = start(&dir_a);
        let b = start_with(&dir_b, NodeOptions::default().open_links(open));
        let _at_a = a.network().subscribe(&aspect());
        let to_a = a.register(&aspect());
        let addr = block_on(a.listen(any_port(), TcpConfig::default())).unwrap();
        b.dial(addr, TcpConfig::default());
        assert_eq!(
            send_when_reachable(&b, &to_a, b"hello"),
            Delivery::Delivered
        );
        assert_eq!(b.links(), links, "links {open}");
    }
}
