//! Forwarding for other nodes (spec §8, decision register D39): a transport
//! node passes on single packets addressed through it, along its own path
//! to their destination.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use bytes::Bytes;
use kouneli_route::Millis;
use kouneli_types::limits::MAX_HOPS;
use kouneli_types::{Priority, SendError};
use kouneli_wire::{DestinationType, PacketType, Propagation};

mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, flood, node, parse, take, three, through, transport_id};

#[test]
fn a_packet_crosses_a_relay_to_a_node_two_hops_away() {
    let (mut line, b_inboxes, to) = three();
    let stream = b_inboxes.stream(to, &aspect());
    // Single packets only: links across relays are tested on their own.
    line[0].set_open_links(false);
    assert!(line[1].is_transport());
    assert!(line[0].knows_path(&to, LATER));
    line[0]
        .send(&to, Priority::Payment, b"spend", LATER)
        .unwrap();
    let sent = take(&mut line[0], ON, LATER);
    let first = parse(&sent[0]);
    assert_eq!(first.transport_id, Some(transport_id(2)));
    assert_eq!(first.hops, 0);
    line[1].receive(BACK, &sent[0], LATER);
    let forwarded = take(&mut line[1], ON, LATER);
    let last = parse(&forwarded[0]);
    assert_eq!(
        (last.transport_id, last.hops, last.flags.propagation),
        (None, 1, Propagation::Broadcast),
        "the last relay sends directly"
    );
    assert_eq!((last.payload, last.destination), (first.payload, to));
    line[2].receive(BACK, &forwarded[0], LATER);
    let got = stream.try_recv().unwrap();
    assert_eq!(
        (got.class, got.payload),
        (Priority::Payment, Bytes::from_static(b"spend"))
    );
}

#[test]
fn each_relay_names_the_next_one() {
    let (a, _) = node(1, false);
    let (r1, _) = node(2, true);
    let (r2, _) = node(4, true);
    let (mut b, b_inboxes) = node(3, false);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    let mut line = vec![a, r1, r2, b];
    flood(&mut line, NOW);
    flood(&mut line, LATER);
    flood(&mut line, Millis(LATER.0 * 2));
    line[0].send(&to, Priority::Sync, b"block", LATER).unwrap();
    let sent = take(&mut line[0], ON, LATER);
    line[1].receive(BACK, &sent[0], LATER);
    let middle = take(&mut line[1], ON, LATER);
    let packet = parse(&middle[0]);
    assert_eq!(
        (packet.transport_id, packet.hops, packet.flags.propagation),
        (Some(transport_id(4)), 1, Propagation::Transport)
    );
    line[2].receive(BACK, &middle[0], LATER);
    assert_eq!(parse(&take(&mut line[2], ON, LATER)[0]).hops, 2);
    assert!(stream.is_empty(), "not delivered until it reaches the end");
    line[2].receive(BACK, &middle[0], LATER);
    assert!(take(&mut line[2], ON, LATER).is_empty(), "forwarded once");
}

#[test]
fn an_end_node_forwards_nothing() {
    let (a, _) = node(1, false);
    let (e, _) = node(2, false);
    let (mut b, _) = node(3, false);
    let to = b.register(&aspect(), NOW);
    let mut line = vec![a, e, b];
    flood(&mut line, LATER);
    assert!(line[1].knows_path(&to, LATER));
    assert!(!line[1].is_transport());
    assert!(
        !line[0].knows_path(&to, LATER),
        "an end node relays no announce"
    );
    assert_eq!(
        line[0].send(&to, Priority::Bulk, b"x", LATER).err(),
        Some(SendError::NoPath),
    );
    line[1].receive(BACK, &through(to, Some(transport_id(2)), 0, b"x"), LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty());
}

#[test]
fn only_packets_through_this_node_are_forwarded() {
    let (mut line, _, to) = three();
    for via in [Some(transport_id(3)), Some([7; 16]), None] {
        line[1].receive(BACK, &through(to, via, 0, b"x"), LATER);
    }
    assert!(take(&mut line[1], ON, LATER).is_empty());
}

#[test]
fn a_packet_with_no_path_is_dropped() {
    let (mut line, _, _) = three();
    let nowhere = kouneli_types::Destination::from_bytes([5; 16]);
    line[1].receive(
        BACK,
        &through(nowhere, Some(transport_id(2)), 0, b"x"),
        LATER,
    );
    assert_eq!((line[1].queued(), line[1].forwarded()), (0, 0));
}

#[test]
fn a_copy_with_other_hops_is_still_a_duplicate() {
    let (mut line, _, to) = three();
    let via = Some(transport_id(2));
    line[1].receive(BACK, &through(to, via, 0, b"x"), LATER);
    line[1].receive(BACK, &through(to, via, 9, b"x"), LATER);
    assert_eq!(take(&mut line[1], ON, LATER).len(), 1);
    assert_eq!(line[1].forwarded(), 1);
    line[1].receive(BACK, &through(to, via, 0, b"y"), LATER);
    assert_eq!(take(&mut line[1], ON, LATER).len(), 1, "another packet");
}

#[test]
fn a_packet_past_the_hop_limit_is_dropped() {
    let (mut line, _, to) = three();
    let via = Some(transport_id(2));
    line[1].receive(BACK, &through(to, via, MAX_HOPS, b"x"), LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty());
    line[1].receive(BACK, &through(to, via, MAX_HOPS - 1, b"x"), LATER);
    assert_eq!(parse(&take(&mut line[1], ON, LATER)[0]).hops, MAX_HOPS);
}

#[test]
fn a_path_back_through_this_node_is_not_followed() {
    let (mut line, _, to) = three();
    // A copy of the far end's announce claiming to come through the relay
    // itself, over fewer hops, moves the relay's path onto itself.
    let (mut b, _) = node(3, false);
    // Made later than the one the relay holds, so it isn't stale (§8).
    b.set_unix_time(NOW, 10);
    b.register(&aspect(), NOW);
    let announce = take(&mut b, BACK, NOW).remove(0);
    let mut packet = parse(&announce);
    packet.transport_id = Some(transport_id(2));
    packet.flags.propagation = Propagation::Transport;
    let looped = packet.encode(kouneli_types::limits::MTU).unwrap();
    line[1].receive(BACK, &looped, LATER);
    line[1].receive(BACK, &through(to, Some(transport_id(2)), 0, b"x"), LATER);
    let only_announces = |frames: Vec<Vec<u8>>| {
        frames
            .iter()
            .all(|bytes| parse(bytes).flags.packet_type == PacketType::Announce)
    };
    assert!(only_announces(take(&mut line[1], ON, LATER)));
    assert!(only_announces(take(&mut line[1], BACK, LATER)));
    assert_eq!(line[1].forwarded(), 0);
}

#[test]
fn other_kinds_of_packet_are_not_forwarded() {
    let (mut line, _, to) = three();
    let data = through(to, Some(transport_id(2)), 0, &[1; 64]);
    let kinds = [
        (DestinationType::Single, PacketType::Proof),
        (DestinationType::Link, PacketType::Data),
        (DestinationType::Plain, PacketType::Data),
        // Group packets go only to members heard directly (ADR 0016).
        (DestinationType::Group, PacketType::Data),
    ];
    for (destination_type, packet_type) in kinds {
        let mut packet = parse(&data);
        packet.flags.destination_type = destination_type;
        packet.flags.packet_type = packet_type;
        let bytes = packet.encode(kouneli_types::limits::MTU).unwrap();
        line[1].receive(BACK, &bytes, LATER);
    }
    assert!(take(&mut line[1], ON, LATER).is_empty());
    assert_eq!(line[1].forwarded(), 0);
}

#[test]
fn a_packet_for_the_relays_own_destination_is_delivered_not_forwarded() {
    let (mut a, _) = node(1, false);
    let (mut r, r_inboxes) = node(2, true);
    let own = r.register(&aspect(), NOW);
    let stream = r_inboxes.stream(own, &aspect());
    a.receive(ON, &take(&mut r, BACK, NOW)[0], NOW);
    a.send(&own, Priority::Control, b"hi", NOW).unwrap();
    let sent = take(&mut a, ON, NOW);
    // The same packet, addressed through the relay as well.
    let mut packet = parse(&sent[0]);
    packet.transport_id = Some(transport_id(2));
    packet.flags.propagation = Propagation::Transport;
    r.receive(
        BACK,
        &packet.encode(kouneli_types::limits::MTU).unwrap(),
        NOW,
    );
    assert_eq!(
        stream.try_recv().unwrap().payload,
        Bytes::from_static(b"hi")
    );
    assert_eq!(r.forwarded(), 0);
}
