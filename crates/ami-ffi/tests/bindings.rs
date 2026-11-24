//! The bindings as Kotlin sees them (ADR 0006), called from plain threads
//! with no Tokio runtime. Futures are polled by a few lines of executor, as
//! Kotlin's coroutines poll them.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use ami_ffi::{
    AmiBluetoothLink, AmiDelivery, AmiError, AmiNode, AmiOptions, AmiPriority, AmiReceipt,
    AmiSendError,
};

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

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

/// A fresh directory with `mode`, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(mode: u32) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "ami-ffi-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const DEFAULTS: AmiOptions = AmiOptions {
    transport: false,
    prove_deliveries: true,
    proof_wait_ms: 10_000,
    inbound_capacity: None,
    open_links: true,
    ami_mode: false,
};

fn start(dir: &Dir) -> Arc<AmiNode> {
    AmiNode::start(dir.path(), DEFAULTS).unwrap()
}

/// Sends `payload` once `to` has a path, for at most ten seconds.
fn send_when_reachable(from: &AmiNode, to: &[u8], payload: &[u8]) -> Arc<AmiReceipt> {
    let network = from.network();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        let sending = network.send(to.to_vec(), AmiPriority::Payment, payload.to_vec());
        match block_on(sending) {
            Err(AmiSendError::NoPath) => thread::sleep(Duration::from_millis(10)),
            result => return result.unwrap(),
        }
    }
    panic!("no path within ten seconds");
}

#[test]
fn two_nodes_talk_through_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    let at_a = a.network().subscribe("kizuna.zone").unwrap();
    let to_a = a.register("kizuna.zone").unwrap();
    assert_eq!(to_a.len(), 16);
    let addr = block_on(a.listen("127.0.0.1:0")).unwrap();
    b.dial(&addr).unwrap();

    let receipt = send_when_reachable(&b, &to_a, b"hello");
    assert_eq!(block_on(receipt.delivered()), AmiDelivery::Delivered);
    assert_eq!(receipt.delivery(), AmiDelivery::Delivered);
    let message = block_on(at_a.recv()).unwrap();
    assert_eq!(message.payload, b"hello");
    assert_eq!(message.priority, AmiPriority::Payment);
    assert_eq!((at_a.queued(), at_a.dropped()), (0, 0));
    assert!(at_a.try_recv().is_none());
}

#[test]
fn the_keys_stay_in_the_data_directory_across_starts() {
    let dir = Dir::new(0o700);
    let first = start(&dir).network().local_identity();
    assert_eq!(first.len(), 16);
    // Dropping the last reference stops the node, so it can start again.
    assert_eq!(start(&dir).network().local_identity(), first);
}

#[test]
fn a_data_directory_others_can_write_is_refused() {
    let dir = Dir::new(0o777);
    let refused = AmiNode::start(dir.path(), DEFAULTS).err().unwrap();
    assert!(matches!(refused, AmiError::DataDirectory { .. }));
}

#[test]
fn malformed_arguments_are_refused_on_the_way_in() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let network = node.network();
    let invalid =
        |result: Result<_, AmiError>| matches!(result, Err(AmiError::InvalidInput { .. }));
    assert!(invalid(node.register("").map(|_| ())));
    assert!(invalid(network.subscribe("no..dots").map(|_| ())));
    assert!(invalid(network.max_payload(vec![0; 15]).map(|_| ())));
    assert!(invalid(network.link_quality(vec![0; 17]).map(|_| ())));
    assert!(invalid(node.dial("not an address")));
    assert!(invalid(block_on(node.listen("127.0.0.1")).map(|_| ())));
    assert!(invalid(block_on(node.open_udp("127.0.0.1:0", "nowhere"))));
    let sending = network.send(vec![0; 15], AmiPriority::Bulk, b"x".to_vec());
    assert_eq!(
        block_on(sending).err(),
        Some(AmiSendError::InvalidDestination)
    );
}

#[test]
fn a_group_send_crosses_the_bindings_with_each_members_result() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    let at_b = b.network().subscribe("kizuna.zone").unwrap();
    let to_b = b.register("kizuna.zone").unwrap();
    let own = a.register("kizuna.zone").unwrap();
    a.dial(&block_on(b.listen("127.0.0.1:0")).unwrap()).unwrap();
    send_when_reachable(&a, &to_b, b"first");
    let nowhere = vec![9; 16];
    let network = a.network();
    let group = network
        .define_group(vec![own, to_b.clone(), nowhere.clone()])
        .unwrap();
    let sending = network.send_group(group.clone(), AmiPriority::Consensus, b"p".to_vec());
    let receipt = block_on(sending).unwrap();
    let members = receipt.members();
    let tried: Vec<&Vec<u8>> = members.iter().map(|m| &m.destination).collect();
    assert_eq!(tried.len(), 2, "a's own destination is left out");
    let reached = members.iter().find(|m| m.destination == to_b).unwrap();
    assert!(reached.error.is_none());
    assert!(
        reached.receipt.is_some(),
        "a sent member carries its receipt"
    );
    let missed = members.iter().find(|m| m.destination == nowhere).unwrap();
    assert_eq!(missed.error, Some(AmiSendError::NoPath));
    assert!(missed.receipt.is_none());
    let settled = block_on(receipt.delivered());
    assert_eq!((settled.delivered, settled.not_sent), (1, 1));
    assert_eq!(receipt.delivery(), settled);
    let mut got: Vec<Vec<u8>> = (0..2)
        .map(|_| block_on(at_b.recv()).unwrap().payload)
        .collect();
    got.sort();
    assert_eq!(got, [b"first".to_vec(), b"p".to_vec()]);
    network.forget_group(group.clone()).unwrap();
    let after = network.send_group(group, AmiPriority::Consensus, b"p".to_vec());
    assert_eq!(block_on(after).err(), Some(AmiSendError::UnknownGroup));
}

#[test]
fn send_with_crosses_the_bindings_and_a_held_send_is_delivered() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    // A node proves only what it hands to a stream.
    let _at_b = b.network().subscribe("kizuna.zone").unwrap();
    let to_b = b.register("kizuna.zone").unwrap();
    a.dial(&block_on(b.listen("127.0.0.1:0")).unwrap()).unwrap();
    send_when_reachable(&a, &to_b, b"first");
    let network = a.network();
    let plain = network.send_with(to_b.clone(), AmiPriority::Payment, b"x".to_vec(), 0);
    assert!(block_on(plain).is_ok(), "no hold is a plain send");
    let held = network.send_with(to_b, AmiPriority::Payment, b"x".to_vec(), 60_000);
    let receipt = block_on(held).unwrap();
    assert_eq!(block_on(receipt.delivered()), AmiDelivery::Delivered);
    let short = network.send_with(vec![1; 3], AmiPriority::Payment, vec![], 0);
    assert_eq!(
        block_on(short).err(),
        Some(AmiSendError::InvalidDestination)
    );
}

#[test]
fn defining_groups_checks_their_members_and_the_bounds() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let network = node.network();
    let empty = network.define_group(vec![]);
    assert!(matches!(empty, Err(AmiError::InvalidInput { .. })));
    let short = network.define_group(vec![vec![1; 3]]);
    assert!(matches!(short, Err(AmiError::InvalidInput { .. })));
    let bad_id = network.forget_group(vec![1; 3]);
    assert!(matches!(bad_id, Err(AmiError::InvalidInput { .. })));
    let crowd: Vec<Vec<u8>> = (0..65).map(|i| vec![i; 16]).collect();
    let too_many = network.define_group(crowd).err();
    assert!(matches!(
        too_many,
        Some(AmiError::TooManyMembers { max: 64 })
    ));
    for i in 0..16 {
        network.define_group(vec![vec![i; 16]]).unwrap();
    }
    let full = network.define_group(vec![vec![0xF0; 16]]).err();
    assert!(matches!(full, Some(AmiError::TooManyGroups { max: 16 })));
    let short_id = network.send_group(vec![0; 3], AmiPriority::Sync, b"x".to_vec());
    assert_eq!(
        block_on(short_id).err(),
        Some(AmiSendError::InvalidDestination)
    );
    node.shutdown();
    let closed = network.define_group(vec![vec![0xF1; 16]]).err();
    assert!(matches!(closed, Some(AmiError::Closed)));
}

#[test]
fn a_node_shut_down_refuses_sends_and_ends_its_streams() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let network = node.network();
    let inbound = network.subscribe("kizuna.zone").unwrap();
    let to = node.register("kizuna.zone").unwrap();

    node.shutdown();
    assert!(node.is_stopped());
    let sending = network.send(to, AmiPriority::Control, b"x".to_vec());
    assert_eq!(block_on(sending).err(), Some(AmiSendError::Closed));
    assert!(block_on(inbound.recv()).is_none());
    assert!(matches!(
        block_on(node.listen("127.0.0.1:0")),
        Err(AmiError::Io { .. })
    ));
}

/// Moves `from`'s chunks into `to` on a thread of its own, as Kotlin's GATT
/// code does, until either link closes.
fn pump(from: &Arc<AmiBluetoothLink>, to: &Arc<AmiBluetoothLink>) {
    let (from, to) = (Arc::clone(from), Arc::clone(to));
    thread::spawn(move || {
        while let Some(chunk) = block_on(from.pull()) {
            if to.push(chunk).is_err() {
                return;
            }
        }
    });
}

#[test]
fn two_nodes_talk_over_bluetooth_links_through_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    let (on_a, on_b) = (a.open_bluetooth().unwrap(), b.open_bluetooth().unwrap());
    on_a.set_chunk_size(244);
    assert_eq!(on_a.chunk_size(), 244);
    pump(&on_a, &on_b);
    pump(&on_b, &on_a);
    let at_a = a.network().subscribe("kizuna.zone").unwrap();
    let to_a = a.register("kizuna.zone").unwrap();

    let receipt = send_when_reachable(&b, &to_a, b"over gatt");
    assert_eq!(block_on(receipt.delivered()), AmiDelivery::Delivered);
    assert_eq!(block_on(at_a.recv()).unwrap().payload, b"over gatt");
}

#[test]
fn a_closed_bluetooth_link_refuses_chunks() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let link = node.open_bluetooth().unwrap();
    assert!(matches!(
        link.push(vec![0; 513]),
        Err(AmiError::InvalidInput { .. })
    ));
    link.disconnect();
    assert!(matches!(link.push(vec![0x7E]), Err(AmiError::Closed)));
    assert_eq!(block_on(link.pull()), None);
    node.shutdown();
    assert!(matches!(node.open_bluetooth(), Err(AmiError::Io { .. })));
}

#[test]
fn relaying_follows_what_the_app_says() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    assert!(!node.is_relaying());
    node.set_relaying(true);
    assert!(node.is_relaying());
    node.set_relaying(false);
    assert!(!node.is_relaying());
}

#[test]
fn status_paths_and_stream_capacity_cross_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let small = AmiOptions {
        inbound_capacity: Some(2),
        ..DEFAULTS
    };
    let a = AmiNode::start(dir_a.path(), small).unwrap();
    let b = start(&dir_b);
    assert_eq!(a.status().interfaces, 0);
    let at_a = a.network().subscribe("kizuna.zone").unwrap();
    let to_a = a.register("kizuna.zone").unwrap();
    assert!(!b.knows_path(to_a.clone()).unwrap());
    assert!(matches!(
        b.knows_path(vec![0; 3]),
        Err(AmiError::InvalidInput { .. })
    ));
    b.dial(&block_on(a.listen("127.0.0.1:0")).unwrap()).unwrap();
    send_when_reachable(&b, &to_a, b"first");
    assert!(b.knows_path(to_a.clone()).unwrap());
    let network = b.network();
    let mut proven = 0_u64;
    for byte in [2, 3] {
        let sending = network.send(to_a.clone(), AmiPriority::Bulk, vec![byte]);
        if block_on(block_on(sending).unwrap().delivered()) == AmiDelivery::Delivered {
            proven += 1;
        }
    }
    assert_eq!((at_a.queued(), at_a.dropped()), (2, 1), "a stream of two");
    let started = Instant::now();
    while !(a.status().idle && b.status().idle) && started.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(10));
    }
    let (status_a, status_b) = (a.status(), b.status());
    assert_eq!((status_a.interfaces, status_b.interfaces), (1, 1));
    assert!(status_b.links <= 1, "at most the link b's sends opened");
    assert!(status_a.idle && status_b.idle);
    assert!(status_b.frames_sent > 0 && status_a.frames_received > 0);
    assert!(proven > 0, "a proves deliveries");
    assert!(
        status_b.deliveries_proven >= proven,
        "{}",
        status_b.deliveries_proven
    );
}

#[test]
fn links_can_be_turned_off_through_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let a = start(&dir_a);
    let no_links = AmiOptions {
        open_links: false,
        ..DEFAULTS
    };
    let b = AmiNode::start(dir_b.path(), no_links).unwrap();
    let _at_a = a.network().subscribe("kizuna.zone").unwrap();
    let to_a = a.register("kizuna.zone").unwrap();
    b.dial(&block_on(a.listen("127.0.0.1:0")).unwrap()).unwrap();
    let receipt = send_when_reachable(&b, &to_a, b"single");
    assert_eq!(block_on(receipt.delivered()), AmiDelivery::Delivered);
    assert_eq!(b.status().links, 0);
}

#[test]
fn ami_mode_is_off_by_default_and_can_be_turned_on_through_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    assert!(!start(&dir_a).status().ami_mode);
    let on = AmiOptions {
        ami_mode: true,
        ..DEFAULTS
    };
    assert!(AmiNode::start(dir_b.path(), on).unwrap().status().ami_mode);
}
