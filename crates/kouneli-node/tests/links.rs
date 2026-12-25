//! Links in the node engine (decision register D31): opened on the first
//! send, then carrying messages that are acknowledged and sent again until
//! they arrive, within the same 382-byte limit.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use bytes::Bytes;
use common::{LINK, NOW, aspect, engine, keys, pump};
use kouneli_link::LinkTable;
use kouneli_node::INBOUND_PACKETS_PER_SECOND_FAST;
use kouneli_route::Millis;
use kouneli_types::{Destination, Priority, SendError};
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

/// Every frame `from` has waiting at `now`, delivered to `to`.
fn pump_at(from: &mut kouneli_node::Engine, to: &mut kouneli_node::Engine, now: Millis) -> usize {
    std::iter::from_fn(|| from.next_frame(now))
        .map(|(_, bytes)| to.receive(LINK, &bytes, now))
        .count()
}

fn kind(bytes: &[u8]) -> (PacketType, DestinationType) {
    let packet = Packet::parse(bytes, 500).unwrap();
    (packet.flags.packet_type, packet.flags.destination_type)
}

#[test]
fn the_first_send_opens_a_link_and_later_sends_use_it() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Payment, b"one", NOW).unwrap();
    let kinds: Vec<_> = std::iter::from_fn(|| a.next_frame(NOW))
        .map(|(_, bytes)| {
            let found = kind(&bytes);
            b.receive(LINK, &bytes, NOW);
            found
        })
        .collect();
    assert!(kinds.contains(&(PacketType::Data, DestinationType::Single)));
    assert!(kinds.contains(&(PacketType::LinkRequest, DestinationType::Single)));
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    assert_eq!(a.links(), 1);
    a.send(&to, Priority::Payment, b"two", NOW).unwrap();
    let (_, frame) = a.next_frame(NOW).unwrap();
    assert_eq!(kind(&frame), (PacketType::Data, DestinationType::Link));
    b.receive(LINK, &frame, NOW);
    let got: Vec<Bytes> = std::iter::from_fn(|| stream.try_recv())
        .map(|m| m.payload)
        .collect();
    assert_eq!(
        got,
        [Bytes::from_static(b"one"), Bytes::from_static(b"two")]
    );
}

#[test]
fn a_link_message_keeps_its_class_and_arrives_once() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"first", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    while stream.try_recv().is_some() {}
    a.send(&to, Priority::Consensus, &[7; 382], NOW).unwrap();
    let (_, frame) = a.next_frame(NOW).unwrap();
    b.receive(LINK, &frame, NOW);
    b.receive(LINK, &frame, NOW);
    let got = stream.try_recv().unwrap();
    assert_eq!(got.class, Priority::Consensus);
    assert_eq!(got.payload.len(), 382);
    assert!(stream.is_empty());
}

#[test]
fn a_lost_link_message_is_sent_again() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"first", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    while stream.try_recv().is_some() {}
    a.send(&to, Priority::Payment, b"lost", NOW).unwrap();
    let (_, lost) = a.next_frame(NOW).unwrap();
    assert_eq!(kind(&lost), (PacketType::Data, DestinationType::Link));
    let later = Millis(a.next_wake().0.max(NOW.0 + 1));
    a.tick(later);
    assert!(pump_at(&mut a, &mut b, later) >= 1);
    assert_eq!(
        stream.try_recv().unwrap().payload,
        Bytes::from_static(b"lost")
    );
}

#[test]
fn link_quality_is_reported_for_a_peer_this_node_opened_a_link_to() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    let peer = keys(10).public().hash();
    assert_eq!(a.link_quality(&peer), None);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    assert_eq!(a.link_quality(&peer), None, "not until the link is open");
    pump(&mut b, &mut a);
    assert!(a.link_quality(&peer).is_some());
    assert_eq!(b.link_quality(&keys(1).public().hash()), None);
}

#[test]
fn with_links_off_only_single_packets_go_out() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    a.set_open_links(false);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    let kinds: Vec<_> = std::iter::from_fn(|| a.next_frame(NOW))
        .map(|(_, f)| kind(&f))
        .collect();
    assert_eq!(kinds, [(PacketType::Data, DestinationType::Single)]);
    assert_eq!(a.links(), 0);
}

#[test]
fn closing_the_interface_drops_its_links() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    assert_eq!(a.links(), 1);
    a.close_interface(LINK);
    assert_eq!(a.links(), 0);
    assert_eq!(a.link_quality(&keys(10).public().hash()), None);
}

#[test]
fn api_1_a_link_takes_no_more_than_a_single_packet() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    assert_eq!(
        a.send(&to, Priority::Bulk, &[0; 383], NOW).err(),
        Some(SendError::PayloadTooLarge { max: 382 })
    );
    assert!(a.send(&to, Priority::Bulk, &[0; 382], NOW).is_ok());
}

/// A packet of `packet_type` to `destination`, of `destination_type`.
fn packet(
    packet_type: PacketType,
    destination_type: DestinationType,
    destination: Destination,
    payload: &[u8],
) -> Vec<u8> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type,
            packet_type,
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
fn res_1_link_requests_count_against_the_interface_budget() {
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    while b.next_frame(NOW).is_some() {}
    let budget = usize::try_from(INBOUND_PACKETS_PER_SECOND_FAST).unwrap();
    for i in 0..budget {
        let junk = [u8::try_from(i % 256).unwrap(); 96];
        b.receive(
            LINK,
            &packet(PacketType::Data, DestinationType::Single, to, &junk),
            NOW,
        );
    }
    let mut table = LinkTable::new(4);
    let (_, request) = table.initiate(to, &keys(10).public(), 0).unwrap();
    let request = request.packet().encode(500).unwrap();
    b.receive(LINK, &request, NOW);
    assert_eq!((b.links(), b.queued()), (0, 0));
    b.receive(LINK, &request, Millis(NOW.0 + 1_000));
    assert_eq!((b.links(), b.queued()), (1, 1));
}

#[test]
fn packets_for_links_the_node_lacks_cost_no_budget() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    a.set_open_links(false);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    let budget = usize::try_from(INBOUND_PACKETS_PER_SECOND_FAST).unwrap();
    for i in 0..budget * 2 {
        let link = Destination::from_bytes([u8::try_from(i % 256).unwrap(); 16]);
        for kind in [PacketType::Data, PacketType::Proof] {
            b.receive(
                LINK,
                &packet(kind, DestinationType::Link, link, &[0; 64]),
                NOW,
            );
        }
    }
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    assert_eq!(stream.len(), 1);
}

#[test]
fn a_request_for_a_destination_the_node_lacks_is_ignored() {
    let (mut b, _) = engine(10);
    b.register(&aspect(), NOW);
    while b.next_frame(NOW).is_some() {}
    let stranger = Destination::from_bytes([9; 16]);
    let mut table = LinkTable::new(4);
    let (_, request) = table.initiate(stranger, &keys(10).public(), 0).unwrap();
    b.receive(LINK, &request.packet().encode(500).unwrap(), NOW);
    assert_eq!((b.links(), b.queued()), (0, 0));
}
