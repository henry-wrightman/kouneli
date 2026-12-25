//! The engine against hostile input (decision register D30): replays under
//! another context byte, junk that would flush the duplicate cache, floods
//! past an interface's budget, bad announces, strangers and unopened
//! interfaces.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, keys, pump};
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_link::seal_single;
use kouneli_node::{Engine, INBOUND_PACKETS_PER_SECOND, INBOUND_PACKETS_PER_SECOND_FAST};
use kouneli_route::Millis;
use kouneli_route::RouterConfig;
use kouneli_types::{Aspect, InterfaceId, Priority, SendError};
use kouneli_wire::{
    Announce, DestinationType, Flags, Packet, PacketType, Propagation, packet_hash,
};

fn data(destination: kouneli_types::Destination, payload: &[u8]) -> Vec<u8> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination,
        context: 0,
        payload,
    }
    .encode(500)
    .unwrap()
}

#[test]
fn a_copy_under_another_context_byte_is_not_delivered_again() {
    let (mut a, _) = engine(1);
    // Single packets only: a link request would take a frame and a budget slot.
    a.set_open_links(false);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    let (_, frame) = a.next_frame(NOW).unwrap();
    b.receive(LINK, &frame, NOW);
    for context in [1_u8, 7, 0xFE] {
        let parsed = Packet::parse(&frame, 500).unwrap();
        let copy = Packet { context, ..parsed }.encode(500).unwrap();
        assert_ne!(
            packet_hash(&Packet::parse(&copy, 500).unwrap()),
            packet_hash(&parsed)
        );
        b.receive(LINK, &copy, NOW);
    }
    assert_eq!(stream.len(), 1);
}

#[test]
fn junk_never_enters_the_duplicate_cache() {
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    for i in 0..50_u8 {
        b.receive(LINK, &data(to, &[i; 96]), NOW);
    }
    assert_eq!(b.seen(), 0);
}

/// Sends `budget + 10` single packets from A to B over an interface of
/// `bitrate_bps` in one second, then again in the next, and checks what B
/// delivers.
fn flood(bitrate_bps: u64, budget: u32) {
    let make = |seed| {
        let inboxes = Inboxes::new(InboundConfig::default());
        let mut engine = Engine::new(keys(seed), RouterConfig::default(), inboxes.clone()).unwrap();
        assert!(engine.open_interface(LINK, bitrate_bps, false, NOW));
        (engine, inboxes)
    };
    let (mut a, _) = make(1);
    // Single packets only: a link request would take a frame and a budget slot.
    a.set_open_links(false);
    let (mut b, b_inboxes) = make(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    let budget = usize::try_from(budget).unwrap();
    let sent = budget.checked_add(10).unwrap();
    // Each taken as it is sent, so the sender's queue limit doesn't count.
    let frames: Vec<Vec<u8>> = (0..sent)
        .map(|_| {
            a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
            a.next_frame(NOW).unwrap().1
        })
        .collect();
    // Taken as they arrive, so the stream's limit doesn't count.
    let mut got: usize = 0;
    for frame in &frames {
        b.receive(LINK, frame, NOW);
        got = got
            .checked_add(std::iter::from_fn(|| stream.try_recv()).count())
            .unwrap();
    }
    // One flow alone gets all but the tenth kept for others' first
    // packets (ADR 0020).
    let kept = budget.checked_sub(budget / 10).unwrap();
    assert_eq!(got, kept);
    for frame in &frames {
        b.receive(LINK, frame, Millis(NOW.0.checked_add(1_000).unwrap()));
        got = got
            .checked_add(std::iter::from_fn(|| stream.try_recv()).count())
            .unwrap();
    }
    assert_eq!(got, sent);
}

/// A fast interface has ten times a slow one's budget (ADR 0020).
#[test]
fn res_1_an_interface_past_its_budget_is_ignored_until_the_next_second() {
    flood(10_000_000, INBOUND_PACKETS_PER_SECOND_FAST);
    flood(500_000, INBOUND_PACKETS_PER_SECOND);
}

#[test]
fn an_unopened_interface_is_ignored() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    let (_, announce) = b.next_frame(NOW).unwrap();
    a.receive(InterfaceId::new(9), &announce, NOW);
    assert_eq!(
        a.send(&to, Priority::Bulk, b"m", NOW).err(),
        Some(SendError::NoPath),
    );
}

#[test]
fn a_node_hearing_its_own_announce_has_no_path_to_itself() {
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    let (_, announce) = b.next_frame(NOW).unwrap();
    b.receive(LINK, &announce, NOW);
    assert_eq!(
        b.send(&to, Priority::Bulk, b"m", NOW).err(),
        Some(SendError::NoPath),
    );
}

#[test]
fn a_bad_announce_lowers_its_interfaces_score_and_makes_no_path() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    b.register(&Aspect::new("ithrane.first").unwrap(), NOW);
    pump(&mut b, &mut a);
    let to = b.register(&aspect(), NOW);
    let (_, mut announce) = b.next_frame(NOW).unwrap();
    let before = a.interface_score(LINK, NOW).unwrap();
    let last = announce.len() - 1;
    announce[last - 5] ^= 1;
    a.receive(LINK, &announce, NOW);
    assert!(a.interface_score(LINK, NOW).unwrap() < before);
    assert_eq!(
        a.send(&to, Priority::Bulk, b"m", NOW).err(),
        Some(SendError::NoPath),
    );
}

#[test]
fn an_empty_plaintext_or_a_class_past_bulk_is_dropped() {
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    for plaintext in [&[][..], &[5, 1][..], &[4, 1][..]] {
        let sealed = seal_single(&keys(10).public(), plaintext).unwrap();
        b.receive(LINK, &data(to, sealed.as_bytes()), NOW);
    }
    let got = stream.try_recv().unwrap();
    assert_eq!(got.class, Priority::Bulk);
    assert!(stream.is_empty());
}

#[test]
fn a_path_through_a_transport_node_is_used() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    let (_, frame) = b.next_frame(NOW).unwrap();
    let packet = Packet::parse(&frame, 500).unwrap();
    let verified = Announce::parse(&packet).unwrap().verify().unwrap();
    let relayed = verified.relay([9; 16]).unwrap().encode(500).unwrap();
    a.receive(LINK, &relayed, NOW);
    a.send(&to, Priority::Bulk, &[0; 382], NOW).unwrap();
    let (_, sent) = a.next_frame(NOW).unwrap();
    let sent = Packet::parse(&sent, 500).unwrap();
    assert_eq!(sent.transport_id, Some([9; 16]));
    assert_eq!(sent.flags.propagation, Propagation::Transport);
}

#[test]
fn the_nodes_own_announces_leave_before_data() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    while a.next_frame(NOW).is_some() {}
    a.send(&to, Priority::Control, b"m", NOW).unwrap();
    a.register(&Aspect::new("ithrane.other").unwrap(), NOW);
    let (_, first) = a.next_frame(NOW).unwrap();
    let first = Packet::parse(&first, 500).unwrap();
    assert_eq!(first.flags.packet_type, PacketType::Announce);
    assert_eq!(a.announces_dropped(), 0);
}

#[test]
fn packets_in_one_second_share_its_budget_and_a_reopened_interface_starts_afresh() {
    let (mut a, _) = engine(1);
    // Single packets only: a link request would take a frame and a budget slot.
    a.set_open_links(false);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    let budget = usize::try_from(INBOUND_PACKETS_PER_SECOND_FAST).unwrap();
    // Each taken as it is sent, so the sender's queue limit doesn't count.
    let frames: Vec<Vec<u8>> = (0..budget + 2)
        .map(|_| {
            a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
            a.next_frame(NOW).unwrap().1
        })
        .collect();
    // One flow alone gets all but a tenth (ADR 0020).
    let kept = budget - budget / 10;
    // Taken as they arrive, so the stream's limit doesn't count.
    let mut got = 0;
    for frame in &frames[..kept] {
        b.receive(LINK, frame, NOW);
        got += std::iter::from_fn(|| stream.try_recv()).count();
    }
    b.receive(LINK, &frames[kept], Millis(NOW.0 + 500));
    got += std::iter::from_fn(|| stream.try_recv()).count();
    assert_eq!(got, kept);
    b.close_interface(LINK);
    assert!(b.open_interface(LINK, 10_000_000, false, Millis(NOW.0 + 600)));
    b.receive(LINK, &frames[kept + 1], Millis(NOW.0 + 700));
    got += std::iter::from_fn(|| stream.try_recv()).count();
    assert_eq!(got, kept + 1);
}

#[test]
fn closing_one_interface_keeps_the_others_frames() {
    let (mut a, _) = engine(1);
    let other = InterfaceId::new(2);
    assert!(a.open_interface(other, 10_000_000, false, NOW));
    while a.next_frame(NOW).is_some() {}
    a.register(&aspect(), NOW);
    a.close_interface(LINK);
    let left: Vec<InterfaceId> = std::iter::from_fn(|| a.next_frame(NOW))
        .map(|f| f.0)
        .collect();
    assert_eq!(left, [other]);
}

#[test]
fn own_announces_past_the_queue_are_counted() {
    let (mut a, _) = engine(1);
    for i in 0..300 {
        a.register(&Aspect::new(&format!("ithrane.n{i}")).unwrap(), NOW);
    }
    assert_eq!(a.announces_dropped(), 300 - 256);
    assert_eq!(a.queued(), 256);
}

#[test]
fn res_1_a_slow_interface_fills_at_most_three_quarters_of_a_class_queue() {
    use kouneli_types::limits::OUTBOUND_QUEUE_PER_CLASS;
    let (mut a, _) = engine(1);
    a.set_open_links(false);
    let other = InterfaceId::new(2);
    assert!(a.open_interface(other, 10_000_000, false, NOW));
    let (mut b, _) = engine(10);
    let (mut c, _) = engine(20);
    let to_b = b.register(&aspect(), NOW);
    let to_c = c.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    for (_, bytes) in std::iter::from_fn(|| c.next_frame(NOW)) {
        a.receive(other, &bytes, NOW);
    }
    while a.next_frame(NOW).is_some() {}
    let mut taken = 0;
    while a.send(&to_b, Priority::Sync, b"m", NOW).is_ok() {
        taken += 1;
    }
    assert_eq!(
        taken,
        OUTBOUND_QUEUE_PER_CLASS - OUTBOUND_QUEUE_PER_CLASS / 4
    );
    assert!(a.send(&to_c, Priority::Sync, b"m", NOW).is_ok());
    let third = InterfaceId::new(3);
    assert!(a.open_interface(third, 10_000_000, false, NOW));
    a.close_interface(third);
    assert!(
        a.send(&to_b, Priority::Sync, b"m", NOW).is_err(),
        "two still share"
    );
    a.close_interface(other);
    assert!(
        a.send(&to_b, Priority::Sync, b"m", NOW).is_ok(),
        "alone, it may use the rest"
    );
}
