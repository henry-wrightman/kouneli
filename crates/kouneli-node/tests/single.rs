//! The node engine's first part (decision register D29, D30): announces,
//! single packets carrying the class byte, duplicate suppression and
//! outbound priority, between two engines wired to each other.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_core::{Kouneli, Backend, InboundConfig, Inboxes, Network};
use kouneli_link::seal_single;
use kouneli_node::{ANNOUNCE_INTERVAL, Engine, NodeBackend, SINGLE_PAYLOAD_MAX};
use kouneli_route::{Millis, RouterConfig};
use kouneli_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use kouneli_types::{InterfaceId, Priority, SendError};
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};
use bytes::Bytes;

mod common;

use common::{LINK, NOW, aspect, engine, keys, pump};

#[test]
fn a_single_packet_arrives_with_its_class() {
    let (mut a, _) = engine(1);
    a.set_open_links(false);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    assert_eq!(
        a.send(&to, Priority::Payment, b"spend", NOW).err(),
        Some(SendError::NoPath),
    );
    assert_eq!(pump(&mut a, &mut b), 1, "a path request (D44)");
    assert_eq!(pump(&mut b, &mut a), 2, "the announce and the answer");
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    assert_eq!(pump(&mut a, &mut b), 1);
    let got = stream.try_recv().unwrap();
    assert_eq!(got.class, Priority::Payment);
    assert_eq!(got.payload, Bytes::from_static(b"spend"));
    assert_eq!(got.from, None);
}

#[test]
fn api_1_the_largest_payload_fits_and_one_more_byte_is_refused() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    assert_eq!(SINGLE_PAYLOAD_MAX, 382);
    assert_eq!(a.max_payload(), 382);
    a.send(&to, Priority::Bulk, &[7; SINGLE_PAYLOAD_MAX], NOW)
        .unwrap();
    assert_eq!(
        a.send(&to, Priority::Bulk, &[7; SINGLE_PAYLOAD_MAX + 1], NOW)
            .err(),
        Some(SendError::PayloadTooLarge {
            max: SINGLE_PAYLOAD_MAX
        })
    );
    pump(&mut a, &mut b);
    assert_eq!(stream.try_recv().unwrap().payload.len(), SINGLE_PAYLOAD_MAX);
}

#[test]
fn a_repeated_packet_is_delivered_once() {
    let (mut a, _) = engine(1);
    a.set_open_links(false);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"once", NOW).unwrap();
    let (_, frame) = a.next_frame(NOW).unwrap();
    b.receive(LINK, &frame, NOW);
    b.receive(LINK, &frame, NOW);
    assert_eq!(stream.len(), 1);
    assert_eq!(b.seen(), 1);
}

#[test]
fn prio_1_higher_classes_leave_first() {
    let (mut a, _) = engine(1);
    a.set_open_links(false);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    while a.next_frame(NOW).is_some() {}
    // Each class's payload seals to a different number of blocks, so the
    // frame lengths show the order frames leave in.
    a.send(&to, Priority::Bulk, &[1; 1], NOW).unwrap();
    a.send(&to, Priority::Control, &[2; 20], NOW).unwrap();
    a.send(&to, Priority::Sync, &[3; 40], NOW).unwrap();
    let lengths: Vec<usize> = std::iter::from_fn(|| a.next_frame(NOW))
        .map(|(_, bytes)| bytes.len())
        .collect();
    assert_eq!(lengths.len(), 3);
    let (control, sync, bulk) = (lengths[0], lengths[1], lengths[2]);
    assert!(bulk < control && control < sync, "{lengths:?}");
}

#[test]
fn res_1_a_full_class_queue_refuses_more() {
    let (mut a, _) = engine(1);
    a.set_open_links(false);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    for _ in 0..OUTBOUND_QUEUE_PER_CLASS {
        a.send(&to, Priority::Sync, b"m", NOW).unwrap();
    }
    assert_eq!(
        a.send(&to, Priority::Sync, b"m", NOW).err(),
        Some(SendError::QueueFull {
            class: Priority::Sync
        }),
    );
    assert!(a.send(&to, Priority::Control, b"m", NOW).is_ok());
    assert_eq!(a.queued(), OUTBOUND_QUEUE_PER_CLASS + 1);
}

#[test]
fn an_unknown_class_byte_or_a_stranger_is_dropped() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    let sealed = seal_single(&keys(10).public(), &[9, 1, 2, 3]).unwrap();
    let packet = Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: to,
        context: 0,
        payload: sealed.as_bytes(),
    };
    b.receive(LINK, &packet.encode(500).unwrap(), NOW);
    assert!(stream.is_empty());
    let elsewhere = Packet {
        destination: kouneli_types::Destination::from_bytes([3; 16]),
        ..packet
    };
    b.receive(LINK, &elsewhere.encode(500).unwrap(), NOW);
    b.receive(LINK, &[1, 2, 3], NOW);
    assert!(stream.is_empty());
}

#[test]
fn closing_an_interface_drops_what_is_queued_for_it() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    a.close_interface(LINK);
    assert_eq!(a.queued(), 0);
    assert_eq!(
        a.send(&to, Priority::Bulk, b"m", NOW).err(),
        Some(SendError::NoPath),
    );
}

#[test]
fn destinations_are_announced_again_after_the_interval_not_before() {
    let (mut b, _) = engine(10);
    b.register(&aspect(), NOW);
    assert_eq!(std::iter::from_fn(|| b.next_frame(NOW)).count(), 1);
    assert_eq!(b.next_wake(), NOW.saturating_add(ANNOUNCE_INTERVAL));
    b.tick(Millis(NOW.0 + 1));
    assert_eq!(
        b.next_frame(NOW),
        None,
        "nothing is announced twice at once"
    );
    b.tick(Millis(NOW.0 + ANNOUNCE_INTERVAL.0 - 1));
    assert_eq!(b.next_frame(NOW), None);
    b.tick(NOW.saturating_add(ANNOUNCE_INTERVAL));
    assert_eq!(std::iter::from_fn(|| b.next_frame(NOW)).count(), 1);
}

#[test]
fn two_nodes_talk_through_the_section_12_api() {
    let clock = || NOW;
    let a_inboxes = Inboxes::new(InboundConfig::default());
    let a_engine = Engine::new(keys(1), RouterConfig::default(), a_inboxes.clone()).unwrap();
    let a = Kouneli::new(NodeBackend::new(a_engine, clock), a_inboxes);
    let b_inboxes = Inboxes::new(InboundConfig::default());
    let b_engine = Engine::new(keys(10), RouterConfig::default(), b_inboxes.clone()).unwrap();
    let b = Kouneli::new(NodeBackend::new(b_engine, clock), b_inboxes);
    for node in [&a, &b] {
        node.backend()
            .engine()
            .open_interface(LINK, 10_000_000, false, NOW);
    }
    let inbound = b.subscribe(&aspect());
    let to = b.backend().register(&aspect());
    pump(&mut b.backend().engine(), &mut a.backend().engine());
    assert_eq!(a.max_payload(&to), SINGLE_PAYLOAD_MAX);
    let sent = a.send(&to, Priority::Consensus, Bytes::from_static(b"vote"));
    assert!(poll_now(sent).is_ok());
    pump(&mut a.backend().engine(), &mut b.backend().engine());
    let got = inbound.try_recv().unwrap();
    assert_eq!(
        (got.class, got.payload),
        (Priority::Consensus, Bytes::from_static(b"vote"))
    );
    assert_eq!(a.local_identity(), keys(1).public().hash());
    // The first send also opened a link, whose quality shows once it is up.
    let peer = keys(10).public().hash();
    assert_eq!(a.link_quality(&peer), None);
    pump(&mut b.backend().engine(), &mut a.backend().engine());
    assert!(a.link_quality(&peer).is_some());
}

/// Polls a future that is ready at once, as the node's sends are.
fn poll_now<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("a send should be ready at once"),
    }
}

#[test]
fn the_interval_and_the_backend_are_what_they_say() {
    assert_eq!(ANNOUNCE_INTERVAL, Millis(600_000));
    let inboxes = Inboxes::new(InboundConfig::default());
    let engine = Engine::new(keys(1), RouterConfig::default(), inboxes).unwrap();
    let backend = NodeBackend::new(engine, || NOW);
    assert_eq!(format!("{backend:?}"), "NodeBackend");
}

#[test]
fn only_the_nodes_registered_destinations_are_its_own() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(2);
    let own = a.register(&aspect(), NOW);
    let other = b.register(&aspect(), NOW);
    assert!(a.is_local(&own));
    assert!(!a.is_local(&other));
    let backend = NodeBackend::new(a, || NOW);
    assert!(backend.is_local(&own));
    assert!(!backend.is_local(&other));
}

#[test]
fn frames_for_an_interface_not_ready_wait_while_others_go() {
    let (mut a, _) = engine(1);
    let other = InterfaceId::new(2);
    assert!(a.open_interface(other, 10_000_000, false, NOW));
    a.register(&aspect(), NOW);
    let first = a.next_frame_where(NOW, |interface| interface == other);
    assert_eq!(first.map(|(interface, _)| interface), Some(other));
    assert_eq!(
        a.next_frame_where(NOW, |interface| interface == other),
        None
    );
    assert_eq!(a.queued(), 1);
    assert_eq!(
        a.next_frame(NOW).map(|(interface, _)| interface),
        Some(LINK)
    );
    assert_eq!(a.queued(), 0);
}

#[test]
fn the_backend_says_when_it_queued_something() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let (b, _) = engine(10);
    let backend = NodeBackend::new(b, || NOW).with_notify(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let to = backend.register(&aspect());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        backend
            .send(&to, Priority::Bulk, Bytes::from_static(b"m"))
            .err(),
        Some(SendError::NoPath),
    );
    // Its own destination: no path, and no path request either (D44).
    assert_eq!(calls.load(Ordering::Relaxed), 1, "nothing was queued");
    let (mut a, _) = engine(1);
    pump(&mut backend.engine(), &mut a);
    let to_a = a.register(&aspect(), NOW);
    pump(&mut a, &mut backend.engine());
    backend
        .send(&to_a, Priority::Bulk, Bytes::from_static(b"m"))
        .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
fn opening_an_interface_never_puts_off_the_periodic_announce() {
    let (mut b, _) = engine(10);
    b.register(&aspect(), NOW);
    while b.next_frame(NOW).is_some() {}
    let later = Millis(NOW.0 + 1_000);
    assert!(b.open_interface(InterfaceId::new(2), 10_000_000, false, later));
    assert_eq!(std::iter::from_fn(|| b.next_frame(later)).count(), 1);
    assert_eq!(b.next_wake(), NOW.saturating_add(ANNOUNCE_INTERVAL));
    b.tick(NOW.saturating_add(ANNOUNCE_INTERVAL));
    assert_eq!(std::iter::from_fn(|| b.next_frame(NOW)).count(), 2);
}

#[test]
fn with_nothing_registered_no_announce_is_due() {
    let (a, _) = engine(1);
    assert_eq!(a.next_wake(), Millis(u64::MAX));
}

#[test]
fn a_path_is_known_once_announced_and_while_its_interface_is_open() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    assert!(!a.knows_path(&to, NOW));
    pump(&mut b, &mut a);
    assert!(a.knows_path(&to, NOW));
    a.close_interface(LINK);
    assert!(
        !a.knows_path(&to, NOW),
        "routing keeps it, but its interface closed"
    );
}
