//! Links across transport nodes (spec §8, decision register D42): a relay
//! carries a link's packets between the two interfaces its request crossed,
//! once the destination's proof has verified.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use bytes::Bytes;
use kouneli_link::LinkId;
use kouneli_node::LINK_IDLE_US;
use kouneli_route::Millis;
use kouneli_types::{Destination, Priority};
use kouneli_wire::{DestinationType, Packet, PacketType, Propagation};

mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, flood, keys, node, parse, take, three, transport_id};

/// Each frame's packet type and destination type.
fn kinds(frames: &[Vec<u8>]) -> Vec<(PacketType, DestinationType)> {
    frames
        .iter()
        .map(|bytes| {
            let packet = parse(bytes);
            (packet.flags.packet_type, packet.flags.destination_type)
        })
        .collect()
}

fn request_in(frames: &[Vec<u8>]) -> Vec<u8> {
    frames
        .iter()
        .find(|bytes| parse(bytes).flags.packet_type == PacketType::LinkRequest)
        .unwrap()
        .clone()
}

#[test]
fn a_link_opens_across_a_relay_and_carries_messages() {
    let (mut line, b_inboxes, to) = three();
    let stream = b_inboxes.stream(to, &aspect());
    line[0]
        .send(&to, Priority::Payment, b"first", LATER)
        .unwrap();
    let sent = take(&mut line[0], ON, LATER);
    let request = request_in(&sent);
    let request = parse(&request);
    assert_eq!(
        (request.transport_id, request.flags.propagation),
        (Some(transport_id(2)), Propagation::Transport),
        "the request goes through the relay"
    );
    for bytes in &sent {
        line[1].receive(BACK, bytes, LATER);
    }
    flood(&mut line, LATER);
    assert_eq!(line[1].relay_links(), 1);
    let peer = keys(3).public().hash();
    assert!(line[0].link_quality(&peer).is_some(), "the link is open");
    line[0]
        .send(&to, Priority::Payment, b"second", LATER)
        .unwrap();
    let on_link = take(&mut line[0], ON, LATER);
    assert_eq!(kinds(&on_link), [(PacketType::Data, DestinationType::Link)]);
    for bytes in &on_link {
        line[1].receive(BACK, bytes, LATER);
    }
    flood(&mut line, LATER);
    let got: Vec<Bytes> = std::iter::from_fn(|| stream.try_recv())
        .map(|message| message.payload)
        .collect();
    assert_eq!(
        got,
        [Bytes::from_static(b"first"), Bytes::from_static(b"second")]
    );
}

#[test]
fn a_link_crosses_two_relays() {
    let (a, _) = node(1, false);
    let (r1, _) = node(2, true);
    let (r2, _) = node(4, true);
    let (mut b, b_inboxes) = node(3, false);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    let mut line = vec![a, r1, r2, b];
    flood(&mut line, NOW);
    flood(&mut line, LATER);
    line[0].send(&to, Priority::Sync, b"one", LATER).unwrap();
    flood(&mut line, LATER);
    assert_eq!((line[1].relay_links(), line[2].relay_links()), (1, 1));
    line[0].send(&to, Priority::Sync, b"two", LATER).unwrap();
    flood(&mut line, LATER);
    assert_eq!(stream.len(), 2);
    assert!(line[0].link_quality(&keys(3).public().hash()).is_some());
}

/// A relay that has passed on a request, and the request it passed on.
fn requested() -> (Vec<kouneli_node::Engine>, Destination, LinkId, Vec<u8>) {
    let (mut line, _, to) = three();
    line[0].send(&to, Priority::Payment, b"x", LATER).unwrap();
    let request = request_in(&take(&mut line[0], ON, LATER));
    let id = LinkId::of_request(&parse(&request));
    line[1].receive(BACK, &request, LATER);
    let onward = request_in(&take(&mut line[1], ON, LATER));
    assert_eq!(line[1].relay_links(), 1);
    (line, to, id, onward)
}

fn on_link(id: LinkId, packet_type: PacketType, context: u8, payload: &[u8]) -> Vec<u8> {
    let mut flags = parse(&chain::through(id.destination(), None, 0, b"")).flags;
    flags.packet_type = packet_type;
    flags.destination_type = DestinationType::Link;
    Packet {
        flags,
        hops: 0,
        transport_id: None,
        destination: id.destination(),
        context,
        payload,
    }
    .encode(kouneli_types::limits::MTU)
    .unwrap()
}

#[test]
fn nothing_crosses_until_the_destinations_proof_verifies() {
    let (mut line, _, id, onward) = requested();
    let data = on_link(id, PacketType::Data, 0, &[1; 48]);
    line[1].receive(BACK, &data, LATER);
    assert!(
        take(&mut line[1], ON, LATER).is_empty(),
        "not before the proof"
    );
    let forged = on_link(
        id,
        PacketType::Proof,
        kouneli_link::CONTEXT_LINK_PROOF,
        &[2; 96],
    );
    line[1].receive(ON, &forged, LATER);
    assert!(take(&mut line[1], BACK, LATER).is_empty(), "a bad proof");
    line[1].receive(BACK, &data, LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty(), "still closed");
    // The destination's own proof opens it.
    line[2].receive(BACK, &onward, LATER);
    let proof = take(&mut line[2], BACK, LATER).remove(0);
    line[1].receive(ON, &proof, LATER);
    let back = take(&mut line[1], BACK, LATER);
    assert_eq!(
        parse(&back[0]).hops,
        1,
        "one hop more, still no transport ID"
    );
    assert_eq!(parse(&back[0]).transport_id, None);
    line[1].receive(BACK, &data, LATER);
    assert_eq!(take(&mut line[1], ON, LATER).len(), 1, "open both ways");
}

#[test]
fn a_proof_from_the_initiators_side_is_dropped() {
    let (mut line, _, _, onward) = requested();
    line[2].receive(BACK, &onward, LATER);
    let proof = take(&mut line[2], BACK, LATER).remove(0);
    line[1].receive(BACK, &proof, LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty());
    assert!(take(&mut line[1], BACK, LATER).is_empty());
}

#[test]
fn packets_for_a_link_the_relay_never_saw_are_dropped() {
    let (mut line, _, _) = three();
    let id = LinkId::of_request(&parse(&chain::through(
        Destination::from_bytes([4; 16]),
        None,
        0,
        b"",
    )));
    line[1].receive(BACK, &on_link(id, PacketType::Data, 0, &[1; 48]), LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty());
    assert_eq!(line[1].relay_links(), 0);
}

#[test]
fn a_link_is_left_when_its_next_relay_changes_and_restarts_once_idle() {
    let (mut line, _, to) = three();
    line[0].send(&to, Priority::Payment, b"x", LATER).unwrap();
    flood(&mut line, LATER);
    assert!(line[0].link_quality(&keys(3).public().hash()).is_some());
    // A fresh announce of the far end, through another relay, moves the path.
    let (mut b, _) = node(3, false);
    // Made later than the one the path came from, so it isn't stale (§8).
    b.set_unix_time(NOW, 10);
    b.register(&aspect(), NOW);
    let announced = take(&mut b, BACK, NOW).remove(0);
    let mut announce = parse(&announced);
    announce.transport_id = Some([9; 16]);
    announce.flags.propagation = Propagation::Transport;
    let later = Millis(LATER.0.checked_mul(2).unwrap());
    line[0].receive(
        ON,
        &announce.encode(kouneli_types::limits::MTU).unwrap(),
        later,
    );
    line[0].send(&to, Priority::Payment, b"y", later).unwrap();
    // The message goes the new way as a single packet, and the link is
    // left (D86).
    let sent = take(&mut line[0], ON, later);
    let sent: Vec<_> = sent.iter().map(|bytes| parse(bytes)).collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].flags.packet_type, sent[0].transport_id),
        (PacketType::Data, Some([9; 16]))
    );
    assert_eq!(line[0].links(), 1, "the old one left");
    // Carrying nothing, it closes once idle, and the next send starts a
    // link the new way.
    let idle = Millis(later.0.checked_add(LINK_IDLE_US / 1_000).unwrap());
    line[0].tick(idle);
    let closing = take(&mut line[0], ON, idle);
    assert_eq!(kinds(&closing), [(PacketType::Data, DestinationType::Link)]);
    assert_eq!(line[0].links(), 0);
    line[0].send(&to, Priority::Payment, b"z", idle).unwrap();
    let request = request_in(&take(&mut line[0], ON, idle));
    assert_eq!(
        parse(&request).transport_id,
        Some([9; 16]),
        "a new link, the new way"
    );
}

#[test]
fn a_request_with_other_signalling_bytes_isnt_passed_on_again() {
    // Its packet hash differs, but it names the same link (D50).
    let (mut line, _, to) = three();
    line[0].send(&to, Priority::Payment, b"x", LATER).unwrap();
    let request = request_in(&take(&mut line[0], ON, LATER));
    line[1].receive(BACK, &request, LATER);
    assert_eq!(take(&mut line[1], ON, LATER).len(), 1);
    let parsed = parse(&request);
    let mut payload = parsed.payload.to_vec();
    payload.extend_from_slice(&[0x20, 0x01, 0xf4]);
    let variant = Packet {
        payload: &payload,
        ..parsed
    }
    .encode(kouneli_types::limits::MTU)
    .unwrap();
    line[1].receive(BACK, &variant, LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty());
    assert_eq!(line[1].relay_links(), 1);
}
