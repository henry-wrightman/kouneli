//! Path requests in the node engine (spec §8, decision register D44): a send
//! with no path asks for one, and the destination answers with its latest
//! announce, marked as a path response.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, keys, pump};
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_node::{ANNOUNCE_INTERVAL, Engine, PATH_ANSWER_INTERVAL, PATH_REQUEST_INTERVAL};
use kouneli_route::{Millis, RouterConfig};
use kouneli_types::limits::{MTU, OUTBOUND_QUEUE_PER_CLASS, PENDING_PATH_REQUESTS_MAX};
use kouneli_types::{Destination, InterfaceId, Priority, SendError};
use kouneli_wire::{
    Announce, CONTEXT_PATH_RESPONSE, Packet, PacketType, PathRequest, path_request_destination,
};

const OTHER: InterfaceId = InterfaceId::new(2);

/// Every frame `from` has waiting at `now`.
fn frames(from: &mut Engine, now: Millis) -> Vec<(InterfaceId, Vec<u8>)> {
    std::iter::from_fn(|| from.next_frame(now)).collect()
}

fn requests(sent: &[(InterfaceId, Vec<u8>)]) -> Vec<(InterfaceId, PathRequest)> {
    sent.iter()
        .filter_map(|(interface, bytes)| {
            let packet = Packet::parse(bytes, MTU).ok()?;
            Some((*interface, PathRequest::parse(&packet).ok()?))
        })
        .collect()
}

/// The destinations of path responses among `sent`, with their interfaces.
fn responses(sent: &[(InterfaceId, Vec<u8>)]) -> Vec<(InterfaceId, Destination)> {
    sent.iter()
        .filter_map(|(interface, bytes)| {
            let packet = Packet::parse(bytes, MTU).ok()?;
            let is_response = packet.flags.packet_type == PacketType::Announce
                && packet.context == CONTEXT_PATH_RESPONSE;
            is_response.then_some((*interface, packet.destination))
        })
        .collect()
}

fn deliver(to: &mut Engine, sent: &[(InterfaceId, Vec<u8>)], now: Millis) {
    for (interface, bytes) in sent {
        to.receive(*interface, bytes, now);
    }
}

fn after(base: Millis, by: Millis) -> Millis {
    base.saturating_add(by)
}

/// A destination nobody has announced.
fn unknown(n: usize) -> Destination {
    let mut bytes = [0xA0; 16];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    Destination::from_bytes(bytes)
}

/// A request for `to` with tag `tag`, as a packet.
fn request(to: Destination, tag: u8) -> Vec<(InterfaceId, Vec<u8>)> {
    vec![(LINK, PathRequest::new(to, None, [tag; 16]).encode())]
}

/// B with a registered destination whose announce A never heard.
fn unheard() -> (Engine, Engine, Inboxes, Destination) {
    let (a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    frames(&mut b, NOW);
    (a, b, b_inboxes, to)
}

#[test]
fn a_send_with_no_path_asks_for_one_and_the_destination_answers() {
    let (mut a, mut b, b_inboxes, to) = unheard();
    let stream = b_inboxes.stream(to, &aspect());
    assert_eq!(
        a.send(&to, Priority::Bulk, b"m", NOW).err(),
        Some(SendError::NoPath),
    );
    let asked = frames(&mut a, NOW);
    let wanted = requests(&asked);
    assert_eq!(wanted.len(), 1);
    let (on, request) = &wanted[0];
    assert_eq!(*on, LINK);
    assert_eq!(request.destination(), to);
    assert_eq!(request.transport_id(), None);
    assert_eq!(request.tag().len(), 16);
    deliver(&mut b, &asked, NOW);
    let answer = frames(&mut b, NOW);
    assert_eq!(responses(&answer), [(LINK, to)]);
    deliver(&mut a, &answer, NOW);
    assert!(a.knows_path(&to, NOW));
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    assert_eq!(&stream.try_recv().unwrap().payload[..], b"m");
}

#[test]
fn a_request_goes_out_on_every_open_interface() {
    let (mut a, _, _, to) = unheard();
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    let _ = a.send(&to, Priority::Bulk, b"m", NOW);
    let on: Vec<InterfaceId> = requests(&frames(&mut a, NOW))
        .into_iter()
        .map(|(interface, _)| interface)
        .collect();
    assert_eq!(on, [LINK, OTHER]);
}

#[test]
fn one_destination_is_asked_for_at_most_once_per_interval() {
    let (mut a, _, _, to) = unheard();
    let _ = a.send(&to, Priority::Bulk, b"m", NOW);
    let _ = a.send(&to, Priority::Bulk, b"m", NOW);
    assert_eq!(requests(&frames(&mut a, NOW)).len(), 1);
    let almost = Millis(after(NOW, PATH_REQUEST_INTERVAL).0.checked_sub(1).unwrap());
    let _ = a.send(&to, Priority::Bulk, b"m", almost);
    assert_eq!(requests(&frames(&mut a, almost)).len(), 0);
    let next = after(NOW, PATH_REQUEST_INTERVAL);
    let _ = a.send(&to, Priority::Bulk, b"m", next);
    assert_eq!(requests(&frames(&mut a, next)).len(), 1);
}

#[test]
fn a_transport_node_asks_with_its_transport_id() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let id = *keys(4).public().hash().as_bytes();
    let config = RouterConfig {
        transport: Some(id),
        ..RouterConfig::default()
    };
    let mut relay = Engine::new(keys(4), config, inboxes).unwrap();
    assert!(relay.open_interface(LINK, 10_000_000, false, NOW));
    let _ = relay.send(&unknown(1), Priority::Bulk, b"m", NOW);
    let asked = requests(&frames(&mut relay, NOW));
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1.transport_id(), Some(id));
}

#[test]
fn the_destination_answers_at_most_once_per_interval_on_each_interface() {
    let (_, mut b, _, to) = unheard();
    deliver(&mut b, &request(to, 1), NOW);
    deliver(&mut b, &request(to, 2), NOW);
    assert_eq!(responses(&frames(&mut b, NOW)), [(LINK, to)]);
    assert!(b.open_interface(OTHER, 10_000_000, false, NOW));
    frames(&mut b, NOW);
    b.receive(OTHER, &request(to, 3)[0].1, NOW);
    assert_eq!(responses(&frames(&mut b, NOW)), [(OTHER, to)]);
    let almost = Millis(after(NOW, PATH_ANSWER_INTERVAL).0.checked_sub(1).unwrap());
    deliver(&mut b, &request(to, 4), almost);
    assert!(responses(&frames(&mut b, almost)).is_empty());
    let next = after(NOW, PATH_ANSWER_INTERVAL);
    deliver(&mut b, &request(to, 5), next);
    assert_eq!(responses(&frames(&mut b, next)), [(LINK, to)]);
}

#[test]
fn requests_for_destinations_the_node_lacks_get_no_answer() {
    let (_, mut b, _, _) = unheard();
    deliver(&mut b, &request(unknown(1), 1), NOW);
    assert!(frames(&mut b, NOW).is_empty());
    // Nor does anything else sent to the request destination.
    let template = PathRequest::new(unknown(1), None, [1; 16]).encode();
    let packet = Packet::parse(&template, MTU).unwrap();
    assert_eq!(packet.destination, path_request_destination());
    let junk = Packet {
        payload: &[0; 8],
        ..packet
    }
    .encode(MTU)
    .unwrap();
    b.receive(LINK, &junk, NOW);
    assert!(frames(&mut b, NOW).is_empty());
}

#[test]
fn res_1_pending_path_requests_stay_within_their_limit() {
    let (mut a, _) = engine(1);
    let mut asked = 0;
    for n in 0..=PENDING_PATH_REQUESTS_MAX {
        let _ = a.send(&unknown(n), Priority::Bulk, b"m", NOW);
        asked += requests(&frames(&mut a, NOW)).len();
    }
    assert_eq!(asked, PENDING_PATH_REQUESTS_MAX);
    // Once the interval has passed, the old entries make room.
    let next = after(NOW, PATH_REQUEST_INTERVAL);
    let _ = a.send(
        &unknown(PENDING_PATH_REQUESTS_MAX),
        Priority::Bulk,
        b"m",
        next,
    );
    assert_eq!(requests(&frames(&mut a, next)).len(), 1);
}

/// The random hash of the announce in `bytes`, which tells announces apart.
fn random_of(bytes: &[u8]) -> [u8; 10] {
    let packet = Packet::parse(bytes, MTU).unwrap();
    Announce::parse(&packet)
        .unwrap()
        .verify()
        .unwrap()
        .random_hash()
}

#[test]
fn an_answer_repeats_the_latest_announce_rather_than_signing_another() {
    // Neighbours that heard the announce take the answer as a duplicate, so
    // requests can't spend the destination's announce rate there.
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    let announced = random_of(&frames(&mut b, NOW)[0].1);
    deliver(&mut b, &request(to, 1), NOW);
    assert_eq!(random_of(&frames(&mut b, NOW)[0].1), announced);
    // An interface that opens gets a fresh announce, which answers there
    // repeat. Answers elsewhere still repeat what was sent there, which the
    // neighbours there heard.
    assert!(b.open_interface(OTHER, 10_000_000, false, NOW));
    let opened = random_of(&frames(&mut b, NOW)[0].1);
    assert_ne!(opened, announced);
    b.receive(OTHER, &request(to, 2)[0].1, NOW);
    assert_eq!(random_of(&frames(&mut b, NOW)[0].1), opened);
    let later = after(NOW, PATH_ANSWER_INTERVAL);
    deliver(&mut b, &request(to, 3), later);
    assert_eq!(random_of(&frames(&mut b, later)[0].1), announced);
    // The periodic announce is one announce on every interface.
    let due = after(later, ANNOUNCE_INTERVAL);
    b.tick(due);
    let round: Vec<[u8; 10]> = frames(&mut b, due)
        .iter()
        .map(|(_, bytes)| random_of(bytes))
        .collect();
    assert_eq!(round.len(), 2);
    assert_eq!(round[0], round[1]);
    assert_ne!(round[0], opened);
}

#[test]
fn requests_take_at_most_a_quarter_of_the_control_queue() {
    let (mut a, _) = engine(1);
    for n in 0..OUTBOUND_QUEUE_PER_CLASS {
        let _ = a.send(&unknown(n), Priority::Bulk, b"m", NOW);
    }
    let quarter = OUTBOUND_QUEUE_PER_CLASS.checked_div(4).unwrap();
    assert_eq!(requests(&frames(&mut a, NOW)).len(), quarter);
    // Those with no room weren't recorded, so the next send asks.
    let last = unknown(OUTBOUND_QUEUE_PER_CLASS.checked_sub(1).unwrap());
    let _ = a.send(&last, Priority::Bulk, b"m", NOW);
    assert_eq!(requests(&frames(&mut a, NOW)).len(), 1);
}

#[test]
fn a_send_to_the_nodes_own_destination_asks_nothing() {
    let (_, mut b, _, to) = unheard();
    assert_eq!(
        b.send(&to, Priority::Bulk, b"m", NOW).err(),
        Some(SendError::NoPath),
    );
    assert!(frames(&mut b, NOW).is_empty());
}

#[test]
fn with_no_interface_open_nothing_is_remembered() {
    let (mut a, _) = engine(1);
    a.close_interface(LINK);
    let _ = a.send(&unknown(1), Priority::Bulk, b"m", NOW);
    assert!(a.open_interface(LINK, 10_000_000, false, NOW));
    let _ = a.send(&unknown(1), Priority::Bulk, b"m", NOW);
    assert_eq!(requests(&frames(&mut a, NOW)).len(), 1);
}

#[test]
fn res_1_announces_kept_for_answers_go_with_their_interface() {
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    let announced = random_of(&frames(&mut b, NOW)[0].1);
    b.register(&kouneli_types::Aspect::new("ithrane.other").unwrap(), NOW);
    for id in 2..10 {
        let interface = InterfaceId::new(id);
        assert!(b.open_interface(interface, 10_000_000, false, NOW));
        assert_eq!(b.announces_kept(), 4);
        b.close_interface(interface);
    }
    assert_eq!(b.announces_kept(), 2);
    frames(&mut b, NOW);
    // The open interface's own announce is still the one answered with.
    deliver(&mut b, &request(to, 1), NOW);
    assert_eq!(random_of(&frames(&mut b, NOW)[0].1), announced);
}
