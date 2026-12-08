//! The bindings as Kotlin sees them (ADR 0006), called from plain threads
//! with no Tokio runtime. Futures are polled by a few lines of executor, as
//! Kotlin's coroutines poll them.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use kouneli_ffi::{
    KouneliAnnounceDataError, KouneliBluetoothLink, KouneliDelivery, KouneliError, KouneliNode,
    KouneliOptions, KouneliPriority, KouneliSendError,
};
use support::{DEFAULTS, Dir, block_on, send_when_reachable, start};

#[test]
fn two_nodes_talk_through_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    let at_a = a.network().subscribe("ithrane.zone").unwrap();
    let to_a = a.register("ithrane.zone").unwrap();
    assert_eq!(to_a.len(), 16);
    let addr = block_on(a.listen("127.0.0.1:0")).unwrap();
    b.dial(&addr).unwrap();

    let receipt = send_when_reachable(&b, &to_a, b"hello");
    assert_eq!(block_on(receipt.delivered()), KouneliDelivery::Delivered);
    assert_eq!(receipt.delivery(), KouneliDelivery::Delivered);
    let message = block_on(at_a.recv()).unwrap();
    assert_eq!(message.payload, b"hello");
    assert_eq!(message.priority, KouneliPriority::Payment);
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
    let refused = KouneliNode::start(dir.path(), DEFAULTS).err().unwrap();
    assert!(matches!(refused, KouneliError::DataDirectory { .. }));
}

#[test]
fn malformed_arguments_are_refused_on_the_way_in() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let network = node.network();
    let invalid =
        |result: Result<_, KouneliError>| matches!(result, Err(KouneliError::InvalidInput { .. }));
    assert!(invalid(node.register("").map(|_| ())));
    assert!(invalid(network.subscribe("no..dots").map(|_| ())));
    assert!(invalid(network.max_payload(vec![0; 15]).map(|_| ())));
    assert!(invalid(network.link_quality(vec![0; 17]).map(|_| ())));
    assert!(invalid(node.dial("not an address")));
    assert!(invalid(block_on(node.listen("127.0.0.1")).map(|_| ())));
    assert!(invalid(block_on(node.open_udp("127.0.0.1:0", "nowhere"))));
    let sending = network.send(vec![0; 15], KouneliPriority::Bulk, b"x".to_vec());
    assert_eq!(
        block_on(sending).err(),
        Some(KouneliSendError::InvalidDestination)
    );
}

#[test]
fn a_group_send_crosses_the_bindings_with_each_members_result() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    let at_b = b.network().subscribe("ithrane.zone").unwrap();
    let to_b = b.register("ithrane.zone").unwrap();
    let own = a.register("ithrane.zone").unwrap();
    a.dial(&block_on(b.listen("127.0.0.1:0")).unwrap()).unwrap();
    send_when_reachable(&a, &to_b, b"first");
    let nowhere = vec![9; 16];
    let network = a.network();
    let group = network
        .define_group(vec![own, to_b.clone(), nowhere.clone()])
        .unwrap();
    let sending = network.send_group(group.clone(), KouneliPriority::Consensus, b"p".to_vec());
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
    assert_eq!(missed.error, Some(KouneliSendError::NoPath));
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
    let after = network.send_group(group, KouneliPriority::Consensus, b"p".to_vec());
    assert_eq!(block_on(after).err(), Some(KouneliSendError::UnknownGroup));
}

#[test]
fn send_with_crosses_the_bindings_and_a_held_send_is_delivered() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    // A node proves only what it hands to a stream.
    let _at_b = b.network().subscribe("ithrane.zone").unwrap();
    let to_b = b.register("ithrane.zone").unwrap();
    a.dial(&block_on(b.listen("127.0.0.1:0")).unwrap()).unwrap();
    send_when_reachable(&a, &to_b, b"first");
    let network = a.network();
    let plain = network.send_with(to_b.clone(), KouneliPriority::Payment, b"x".to_vec(), 0);
    assert!(block_on(plain).is_ok(), "no hold is a plain send");
    let held = network.send_with(to_b, KouneliPriority::Payment, b"x".to_vec(), 60_000);
    let receipt = block_on(held).unwrap();
    assert_eq!(block_on(receipt.delivered()), KouneliDelivery::Delivered);
    let short = network.send_with(vec![1; 3], KouneliPriority::Payment, vec![], 0);
    assert_eq!(
        block_on(short).err(),
        Some(KouneliSendError::InvalidDestination)
    );
}

#[test]
fn defining_groups_checks_their_members_and_the_bounds() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let network = node.network();
    let empty = network.define_group(vec![]);
    assert!(matches!(empty, Err(KouneliError::InvalidInput { .. })));
    let short = network.define_group(vec![vec![1; 3]]);
    assert!(matches!(short, Err(KouneliError::InvalidInput { .. })));
    let bad_id = network.forget_group(vec![1; 3]);
    assert!(matches!(bad_id, Err(KouneliError::InvalidInput { .. })));
    let crowd: Vec<Vec<u8>> = (0..65).map(|i| vec![i; 16]).collect();
    let too_many = network.define_group(crowd).err();
    assert!(matches!(
        too_many,
        Some(KouneliError::TooManyMembers { max: 64 })
    ));
    for i in 0..16 {
        network.define_group(vec![vec![i; 16]]).unwrap();
    }
    let full = network.define_group(vec![vec![0xF0; 16]]).err();
    assert!(matches!(
        full,
        Some(KouneliError::TooManyGroups { max: 16 })
    ));
    let short_id = network.send_group(vec![0; 3], KouneliPriority::Sync, b"x".to_vec());
    assert_eq!(
        block_on(short_id).err(),
        Some(KouneliSendError::InvalidDestination)
    );
    node.shutdown();
    let closed = network.define_group(vec![vec![0xF1; 16]]).err();
    assert!(matches!(closed, Some(KouneliError::Closed)));
}

#[test]
fn a_node_shut_down_refuses_sends_and_ends_its_streams() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let network = node.network();
    let inbound = network.subscribe("ithrane.zone").unwrap();
    let to = node.register("ithrane.zone").unwrap();

    node.shutdown();
    assert!(node.is_stopped());
    let sending = network.send(to, KouneliPriority::Control, b"x".to_vec());
    assert_eq!(block_on(sending).err(), Some(KouneliSendError::Closed));
    assert!(block_on(inbound.recv()).is_none());
    assert!(matches!(
        block_on(node.listen("127.0.0.1:0")),
        Err(KouneliError::Io { .. })
    ));
}

/// Moves `from`'s chunks into `to` on a thread of its own, as Kotlin's GATT
/// code does, until either link closes.
fn pump(from: &Arc<KouneliBluetoothLink>, to: &Arc<KouneliBluetoothLink>) {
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
    let at_a = a.network().subscribe("ithrane.zone").unwrap();
    let to_a = a.register("ithrane.zone").unwrap();

    let receipt = send_when_reachable(&b, &to_a, b"over gatt");
    assert_eq!(block_on(receipt.delivered()), KouneliDelivery::Delivered);
    assert_eq!(block_on(at_a.recv()).unwrap().payload, b"over gatt");
}

#[test]
fn a_closed_bluetooth_link_refuses_chunks() {
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let link = node.open_bluetooth().unwrap();
    assert!(matches!(
        link.push(vec![0; 513]),
        Err(KouneliError::InvalidInput { .. })
    ));
    link.disconnect();
    assert!(matches!(link.push(vec![0x7E]), Err(KouneliError::Closed)));
    assert_eq!(block_on(link.pull()), None);
    node.shutdown();
    assert!(matches!(
        node.open_bluetooth(),
        Err(KouneliError::Io { .. })
    ));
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
    let small = KouneliOptions {
        inbound_capacity: Some(2),
        ..DEFAULTS
    };
    let a = KouneliNode::start(dir_a.path(), small).unwrap();
    let b = start(&dir_b);
    assert_eq!(a.status().interfaces, 0);
    let at_a = a.network().subscribe("ithrane.zone").unwrap();
    let to_a = a.register("ithrane.zone").unwrap();
    assert!(!b.knows_path(to_a.clone()).unwrap());
    assert!(matches!(
        b.knows_path(vec![0; 3]),
        Err(KouneliError::InvalidInput { .. })
    ));
    b.dial(&block_on(a.listen("127.0.0.1:0")).unwrap()).unwrap();
    send_when_reachable(&b, &to_a, b"first");
    assert!(b.knows_path(to_a.clone()).unwrap());
    let network = b.network();
    let mut proven = 0_u64;
    for byte in [2, 3] {
        let sending = network.send(to_a.clone(), KouneliPriority::Bulk, vec![byte]);
        if block_on(block_on(sending).unwrap().delivered()) == KouneliDelivery::Delivered {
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
    let no_links = KouneliOptions {
        open_links: false,
        ..DEFAULTS
    };
    let b = KouneliNode::start(dir_b.path(), no_links).unwrap();
    let _at_a = a.network().subscribe("ithrane.zone").unwrap();
    let to_a = a.register("ithrane.zone").unwrap();
    b.dial(&block_on(a.listen("127.0.0.1:0")).unwrap()).unwrap();
    let receipt = send_when_reachable(&b, &to_a, b"single");
    assert_eq!(block_on(receipt.delivered()), KouneliDelivery::Delivered);
    assert_eq!(b.status().links, 0);
}

#[test]
fn kouneli_mode_is_off_by_default_and_can_be_turned_on_through_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    assert!(!start(&dir_a).status().kouneli_mode);
    let on = KouneliOptions {
        kouneli_mode: true,
        ..DEFAULTS
    };
    assert!(
        KouneliNode::start(dir_b.path(), on)
            .unwrap()
            .status()
            .kouneli_mode
    );
}

#[test]
fn announce_data_and_its_changes_reach_a_listener_through_the_bindings() {
    let (dir_a, dir_b) = (Dir::new(0o700), Dir::new(0o700));
    let (a, b) = (start(&dir_a), start(&dir_b));
    let (heard, at_b) = (a.network().announces("ithrane.peers").unwrap(), b.network());
    at_b.set_announce_data("ithrane.peers", vec![7; 121])
        .unwrap();
    let to_b = b.register("ithrane.peers").unwrap();
    b.dial(&block_on(a.listen("127.0.0.1:0")).unwrap()).unwrap();

    let first = block_on(heard.recv()).unwrap();
    assert_eq!((first.destination, first.data), (to_b, vec![7; 121]));
    assert_eq!(first.identity, at_b.local_identity());
    at_b.set_announce_data("ithrane.peers", vec![8]).unwrap();
    let started = Instant::now();
    while heard.queued() == 0 && started.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        heard.queued(),
        1,
        "the change arrives without waiting for a timer"
    );
    let changed = heard.try_recv().unwrap();
    assert_eq!(changed.data, vec![8]);
    assert!(changed.emission_time > first.emission_time);
    assert_eq!((heard.queued(), heard.dropped()), (0, 0));
    assert!(heard.try_recv().is_none());
}

#[test]
fn announce_data_refusals_cross_the_bindings() {
    use KouneliAnnounceDataError::{
        Closed, InvalidAspect, Reserved, ReservedAspect, TooLarge, TooManyAspects, TooManyStreams,
    };
    let dir = Dir::new(0o700);
    let node = start(&dir);
    let network = node.network();
    let set = |aspect: &str, data: &[u8]| network.set_announce_data(aspect, data.to_vec()).err();
    let open = |aspect: &str| network.announces(aspect).err();
    assert_eq!(set("app.a", &[0; 257]), Some(TooLarge { max: 256 }));
    assert_eq!(TooLarge { max: 256 }.to_string(), "TooLarge { max: 256 }");
    assert_eq!(set("app.a", b"\0ami\x01"), Some(Reserved));
    assert_eq!(set("ami.node", b"x"), Some(ReservedAspect));
    assert_eq!(open("ami.node"), Some(ReservedAspect));
    assert_eq!(set("no..dots", b"x"), Some(InvalidAspect));
    assert_eq!(open("no..dots"), Some(InvalidAspect));
    let streams: Vec<_> = (0..16)
        .map(|n| {
            assert_eq!(set(&format!("app.a{n}"), b"x"), None);
            network.announces(&format!("app.a{n}")).unwrap()
        })
        .collect();
    assert_eq!(set("app.a16", b"x"), Some(TooManyAspects));
    assert_eq!(open("app.a16"), Some(TooManyStreams));

    node.shutdown();
    assert_eq!(
        (set("app.a0", b"y"), open("app.a0")),
        (Some(Closed), Some(Closed))
    );
    assert!(block_on(streams[0].recv()).is_none());
}
