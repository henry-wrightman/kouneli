//! The node engine's first part (decision register D29, D30): announces,
//! single packets carrying the class byte, duplicate suppression and
//! outbound priority, between two engines wired to each other.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_core::{Ami, Backend, InboundConfig, Inboxes, Network};
use ami_crypto::{Ed25519Secret, X25519Secret};
use ami_link::seal_single;
use ami_node::{ANNOUNCE_INTERVAL, Engine, NodeBackend, SINGLE_PAYLOAD_MAX};
use ami_route::{Millis, RouterConfig};
use ami_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use ami_types::{Aspect, InterfaceId, Priority, SendError};
use ami_wire::{DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation};
use bytes::Bytes;

const LINK: InterfaceId = InterfaceId::new(1);
const NOW: Millis = Millis(1_000);

fn keys(seed: u8) -> IdentityKeys {
    IdentityKeys::from_secrets(
        X25519Secret::from_bytes([seed; 32]),
        Ed25519Secret::from_bytes(&[seed.wrapping_add(1); 32]),
    )
}

fn engine(seed: u8) -> (Engine, Inboxes) {
    let inboxes = Inboxes::new(InboundConfig::default());
    let mut engine = Engine::new(keys(seed), RouterConfig::default(), inboxes.clone()).unwrap();
    assert!(engine.open_interface(LINK, 10_000_000, false, NOW));
    (engine, inboxes)
}

/// Delivers every frame `from` has waiting to `to`, and returns how many.
fn pump(from: &mut Engine, to: &mut Engine) -> usize {
    std::iter::from_fn(|| from.next_frame(NOW))
        .map(|(interface, bytes)| {
            assert_eq!(interface, LINK);
            to.receive(LINK, &bytes, NOW);
        })
        .count()
}

fn aspect() -> Aspect {
    Aspect::new("kizuna.zone").unwrap()
}

#[test]
fn a_single_packet_arrives_with_its_class() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect());
    let stream = b_inboxes.stream(to, &aspect());
    assert_eq!(
        a.send(&to, Priority::Payment, b"spend", NOW),
        Err(SendError::NoPath)
    );
    assert_eq!(pump(&mut b, &mut a), 1);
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
    let to = b.register(&aspect());
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    assert_eq!(SINGLE_PAYLOAD_MAX, 382);
    assert_eq!(a.max_payload(), 382);
    a.send(&to, Priority::Bulk, &[7; SINGLE_PAYLOAD_MAX], NOW)
        .unwrap();
    assert_eq!(
        a.send(&to, Priority::Bulk, &[7; SINGLE_PAYLOAD_MAX + 1], NOW),
        Err(SendError::PayloadTooLarge {
            max: SINGLE_PAYLOAD_MAX
        })
    );
    pump(&mut a, &mut b);
    assert_eq!(stream.try_recv().unwrap().payload.len(), SINGLE_PAYLOAD_MAX);
}

#[test]
fn a_repeated_packet_is_delivered_once() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect());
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
fn a_node_remembers_what_it_sent_so_hearing_it_back_does_nothing() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"mine", NOW).unwrap();
    assert_eq!(a.seen(), 1);
    let (_, frame) = a.next_frame(NOW).unwrap();
    a.receive(LINK, &frame, NOW);
    assert_eq!(a.seen(), 1);
}

#[test]
fn prio_1_higher_classes_leave_first() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect());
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
    let (mut b, _) = engine(10);
    let to = b.register(&aspect());
    pump(&mut b, &mut a);
    for _ in 0..OUTBOUND_QUEUE_PER_CLASS {
        a.send(&to, Priority::Sync, b"m", NOW).unwrap();
    }
    assert_eq!(
        a.send(&to, Priority::Sync, b"m", NOW),
        Err(SendError::QueueFull {
            class: Priority::Sync
        })
    );
    assert!(a.send(&to, Priority::Control, b"m", NOW).is_ok());
    assert_eq!(a.queued(), OUTBOUND_QUEUE_PER_CLASS + 1);
}

#[test]
fn an_unknown_class_byte_or_a_stranger_is_dropped() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect());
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
        destination: ami_types::Destination::from_bytes([3; 16]),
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
    let to = b.register(&aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    a.close_interface(LINK);
    assert_eq!(a.queued(), 0);
    assert_eq!(
        a.send(&to, Priority::Bulk, b"m", NOW),
        Err(SendError::NoPath)
    );
}

#[test]
fn destinations_are_announced_again_after_the_interval() {
    let (mut b, _) = engine(10);
    b.register(&aspect());
    while b.next_frame(NOW).is_some() {}
    b.tick(NOW);
    let first = std::iter::from_fn(|| b.next_frame(NOW)).count();
    assert_eq!(first, 1);
    assert_eq!(b.next_wake(), NOW.saturating_add(ANNOUNCE_INTERVAL));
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
    let a = Ami::new(NodeBackend::new(a_engine, clock), a_inboxes);
    let b_inboxes = Inboxes::new(InboundConfig::default());
    let b_engine = Engine::new(keys(10), RouterConfig::default(), b_inboxes.clone()).unwrap();
    let b = Ami::new(NodeBackend::new(b_engine, clock), b_inboxes);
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
