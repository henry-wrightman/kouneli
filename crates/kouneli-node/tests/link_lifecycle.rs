//! Links coming and going in the node engine (decision register D31): a
//! handshake that times out, a request with no room to queue, and a
//! neighbour that moves to another interface.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, keys, pump};
use kouneli_link::HANDSHAKE_TIMEOUT_US;
use kouneli_node::{Engine, LINK_IDLE_US};
use kouneli_route::Millis;
use kouneli_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use kouneli_types::{Delivery, Destination, IdentityHash, InterfaceId, Priority};
use kouneli_wire::{DestinationType, Packet, PacketType};

fn kinds(engine: &mut Engine, now: Millis) -> Vec<(InterfaceId, PacketType, DestinationType)> {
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

const OTHER: InterfaceId = InterfaceId::new(2);

/// A link from `a` to `b` on `LINK`, then `b` on a second interface too, and
/// its fresh announce from there: the bytes `a` would hear on `OTHER`.
fn linked_then_moved() -> (Engine, Engine, Destination, Vec<u8>) {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    while a.next_frame(NOW).is_some() {}
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    assert_eq!((a.links(), b.links()), (1, 1));
    assert!(b.open_interface(OTHER, 10_000_000, false, NOW));
    let frames: Vec<_> = std::iter::from_fn(|| b.next_frame(NOW)).collect();
    let is_announce =
        |bytes: &[u8]| Packet::parse(bytes, 500).unwrap().flags.packet_type == PacketType::Announce;
    let fresh = frames
        .into_iter()
        .find(|(_, bytes)| is_announce(bytes))
        .unwrap()
        .1;
    (a, b, to, fresh)
}

/// b's identity, which `a`'s link goes to.
fn peer() -> IdentityHash {
    keys(10).public().hash()
}

const SINGLE: (PacketType, DestinationType) = (PacketType::Data, DestinationType::Single);
const ON_LINK: (PacketType, DestinationType) = (PacketType::Data, DestinationType::Link);

fn kinds_on(engine: &mut Engine, now: Millis) -> Vec<(InterfaceId, (PacketType, DestinationType))> {
    kinds(engine, now)
        .into_iter()
        .map(|(i, t, d)| (i, (t, d)))
        .collect()
}

#[test]
fn a_link_whose_path_moved_is_left_and_the_message_goes_the_new_way() {
    // b moved: its fresh announce takes a's path to OTHER (D83). The link
    // on LINK is left open, not closed, and the message goes as a single
    // packet on the new path, with no new link while the old one is open
    // (D86).
    let (mut a, _b, to, fresh) = linked_then_moved();
    a.receive(OTHER, &fresh, NOW);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    assert_eq!(kinds_on(&mut a, NOW), [(OTHER, SINGLE)]);
    assert_eq!(a.links(), 1);
    assert!(
        a.link_quality(&peer()).is_none(),
        "its route isn't the path's"
    );
    // Single packets on the new path don't keep the old link alive.
    let half = Millis(NOW.0 + LINK_IDLE_US / 2_000);
    a.send(&to, Priority::Bulk, b"m", half).unwrap();
    assert_eq!(kinds_on(&mut a, half), [(OTHER, SINGLE)]);
    // Carrying nothing, the old link closes once idle (D43), and the next
    // send starts a link on the new path.
    let idle = Millis(NOW.0 + LINK_IDLE_US / 1_000);
    a.tick(idle);
    assert_eq!(
        kinds_on(&mut a, idle),
        [(LINK, ON_LINK)],
        "the old link's close"
    );
    assert_eq!(a.links(), 0);
    a.send(&to, Priority::Bulk, b"m", idle).unwrap();
    let request = (PacketType::LinkRequest, DestinationType::Single);
    assert_eq!(kinds_on(&mut a, idle), [(OTHER, request), (OTHER, SINGLE)]);
}

#[test]
fn a_link_whose_path_moves_away_and_back_carries_on_with_no_new_handshake() {
    // A destination reached two ways: the fresh announce's longer copy
    // arrives first and moves the path, then its shorter copy moves it back
    // (D83's churn). The link stays up throughout.
    let (mut a, _b, to, fresh) = linked_then_moved();
    assert!(a.link_quality(&peer()).is_some());
    let mut longer = fresh.clone();
    longer[1] = fresh[1] + 1;
    a.receive(OTHER, &longer, NOW);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    assert_eq!(kinds_on(&mut a, NOW), [(OTHER, SINGLE)]);
    assert!(a.link_quality(&peer()).is_none());
    a.receive(LINK, &fresh, NOW);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    assert_eq!(kinds_on(&mut a, NOW), [(LINK, ON_LINK)]);
    assert_eq!(a.links(), 1);
    assert!(a.link_quality(&peer()).is_some(), "back on the path");
}

#[test]
fn a_message_waiting_on_the_link_when_the_path_moves_is_still_proven() {
    // Closing the link at the next send would have given up on it (D86).
    let (mut a, mut b, to, fresh) = linked_then_moved();
    let receipt = a.send(&to, Priority::Bulk, b"w", NOW).unwrap();
    pump(&mut a, &mut b);
    a.receive(OTHER, &fresh, NOW);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    assert_eq!(kinds_on(&mut a, NOW), [(OTHER, SINGLE)]);
    pump(&mut b, &mut a);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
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
    let busy = b.register(&kouneli_types::Aspect::new("ithrane.busy").unwrap(), NOW);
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
