//! Links coming and going in the node engine (decision register D31): a
//! handshake that times out, a request with no room to queue, and a
//! neighbour that moves to another interface.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use ami_link::HANDSHAKE_TIMEOUT_US;
use ami_route::Millis;
use ami_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use ami_types::{InterfaceId, Priority};
use ami_wire::{DestinationType, Packet, PacketType};
use common::{LINK, NOW, aspect, engine, pump};

fn kinds(
    engine: &mut ami_node::Engine,
    now: Millis,
) -> Vec<(InterfaceId, PacketType, DestinationType)> {
    std::iter::from_fn(|| engine.next_frame(now))
        .map(|(interface, bytes)| {
            let packet = Packet::parse(&bytes, 500).unwrap();
            (
                interface,
                packet.flags.packet_type,
                packet.flags.destination_type,
            )
        })
        .collect()
}

#[test]
fn a_handshake_that_times_out_lets_the_next_send_start_another() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    while a.next_frame(NOW).is_some() {}
    assert_eq!(a.links(), 1);
    let later = Millis(NOW.0 + HANDSHAKE_TIMEOUT_US / 1_000);
    assert!(a.next_wake() <= later);
    a.tick(later);
    assert_eq!(a.links(), 0);
    a.send(&to, Priority::Bulk, b"m", later).unwrap();
    assert!(kinds(&mut a, later).contains(&(
        LINK,
        PacketType::LinkRequest,
        DestinationType::Single
    )));
}

#[test]
fn res_1_a_request_with_no_room_to_queue_is_abandoned() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.set_open_links(false);
    for _ in 1..OUTBOUND_QUEUE_PER_CLASS {
        a.send(&to, Priority::Control, b"m", NOW).unwrap();
    }
    a.set_open_links(true);
    a.send(&to, Priority::Control, b"m", NOW).unwrap();
    assert_eq!(a.links(), 0);
    while a.next_frame(NOW).is_some() {}
    a.send(&to, Priority::Control, b"m", NOW).unwrap();
    assert_eq!(a.links(), 1);
}

#[test]
fn a_link_whose_neighbour_moved_is_closed_and_another_starts() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let other = InterfaceId::new(2);
    assert!(a.open_interface(other, 10_000_000, false, NOW));
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    while a.next_frame(NOW).is_some() {}
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    assert_eq!((a.links(), b.links()), (1, 1));
    // B comes up on a second interface, and its fresh announce moves A's
    // path there.
    assert!(b.open_interface(other, 10_000_000, false, NOW));
    for (_, bytes) in std::iter::from_fn(|| b.next_frame(NOW)) {
        a.receive(other, &bytes, NOW);
    }
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    let sent: Vec<(InterfaceId, Vec<u8>)> = std::iter::from_fn(|| a.next_frame(NOW)).collect();
    let on = |interface: InterfaceId| sent.iter().filter(move |(i, _)| *i == interface).count();
    // A close on the old interface; a single packet and a request on the new.
    assert_eq!((on(LINK), on(other)), (1, 2));
    for (interface, bytes) in &sent {
        b.receive(*interface, bytes, NOW);
    }
    assert_eq!((a.links(), b.links()), (1, 1));
}

#[test]
fn a_second_send_before_the_handshake_starts_no_second_link() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"one", NOW).unwrap();
    a.send(&to, Priority::Bulk, b"two", NOW).unwrap();
    assert_eq!(a.links(), 1);
    let requests = kinds(&mut a, NOW)
        .into_iter()
        .filter(|(_, kind, _)| *kind == PacketType::LinkRequest)
        .count();
    assert_eq!(requests, 1);
}

#[test]
fn res_1_a_send_refused_for_a_full_queue_never_arrives_later() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let busy = b.register(&ami_types::Aspect::new("kizuna.busy").unwrap(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    while stream.try_recv().is_some() {}
    // Another destination's single packets fill the bulk queue exactly.
    a.set_open_links(false);
    for _ in 0..OUTBOUND_QUEUE_PER_CLASS {
        a.send(&busy, Priority::Bulk, b"m", NOW).unwrap();
    }
    assert!(a.send(&to, Priority::Bulk, b"refused", NOW).is_err());
    while a.next_frame(NOW).is_some() {}
    let later = Millis(NOW.0 + 10_000);
    a.tick(later);
    pump(&mut a, &mut b);
    assert!(stream.is_empty());
}

#[test]
fn a_node_is_busy_while_its_link_opens_or_awaits_an_acknowledgement() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    assert!(!a.links_busy());
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    assert!(a.links_busy(), "the link is opening");
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    assert!(!a.links_busy(), "open and quiet");
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    assert!(a.links_busy(), "the message waits for its acknowledgement");
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    assert!(!a.links_busy());
}
