//! Receiving chunked transfers (decision register D26, D137): the responder
//! of a link reassembles them, delivers each whole to its destination's
//! stream in its class, and tells the sender it has it, or that it refused
//! or dropped it. A link that closes drops what it was carrying.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the helpers are shared; these tests drive a peer by hand"
)]
mod common;

use common::{LINK, NOW, aspect, engine, keys};
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_crypto::sha256;
use kouneli_link::{LinkEvent, LinkId, LinkTable};
use kouneli_node::{Capabilities, Engine};
use kouneli_route::{Millis, RouterConfig};
use kouneli_transfer::{Frame, Outgoing, STALL_US};
use kouneli_types::limits::{MTU, TRANSFER_BYTES_MAX};
use kouneli_types::{Destination, Priority};
use kouneli_wire::Packet;

/// A peer that opened a link to the engine's destination, driven by hand.
struct Peer {
    table: LinkTable,
    id: LinkId,
}

fn micros(now: Millis) -> u64 {
    now.0.checked_mul(1_000).unwrap()
}

impl Peer {
    /// Opens a link to `to`, one of `b`'s destinations, at `NOW`.
    fn open(b: &mut Engine, to: Destination) -> Self {
        let mut table = LinkTable::new(4);
        let (id, request) = table.initiate(to, &keys(10).public(), 0).unwrap();
        let mut peer = Self { table, id };
        b.receive(LINK, &request.packet().encode(MTU).unwrap(), NOW);
        peer.hear(b, NOW);
        assert!(peer.table.link(id).unwrap().is_established());
        peer
    }

    /// Hands `b` this peer's packets for its link at `now`.
    fn send(&mut self, b: &mut Engine, frame: &[u8], now: Millis) {
        let packet = self.table.send(self.id, frame, micros(now)).unwrap();
        b.receive(LINK, &packet.packet().encode(MTU).unwrap(), now);
    }

    /// Takes every frame `b` has waiting at `now`, answering the link's own
    /// packets, and returns the transfer frames it received.
    fn hear(&mut self, b: &mut Engine, now: Millis) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        while let Some((_, bytes)) = b.next_frame(now) {
            let Ok(packet) = Packet::parse(&bytes, MTU) else {
                continue;
            };
            let Ok(output) = self.table.handle(&packet, micros(now)) else {
                continue;
            };
            for reply in output.send {
                b.receive(LINK, &reply.packet().encode(MTU).unwrap(), now);
            }
            for event in output.events {
                if let LinkEvent::Messages(_, messages) = event {
                    frames.extend(messages);
                }
            }
        }
        frames
    }
}

/// `b` and its destination, with a stream, and a peer linked to it.
fn linked() -> (Engine, kouneli_core::Inbound, Peer) {
    let (mut b, inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    while b.next_frame(NOW).is_some() {}
    let peer = Peer::open(&mut b, to);
    (b, stream, peer)
}

/// Every frame of a transfer of `payload` in `class`, under `id`.
fn frames(id: u32, class: Priority, payload: &[u8]) -> Vec<Vec<u8>> {
    let mut body = vec![class.rank()];
    body.extend_from_slice(payload);
    let mut outgoing = Outgoing::new(id, body).unwrap();
    std::iter::from_fn(|| outgoing.next_frame()).collect()
}

fn received(id: u32) -> Vec<u8> {
    Frame::Received { id }.encode().unwrap()
}

fn refused(id: u32) -> Vec<u8> {
    Frame::Refuse { id }.encode().unwrap()
}

#[test]
fn a_transfer_arrives_whole_in_its_class_and_the_sender_is_told() {
    let (mut b, stream, mut peer) = linked();
    let payload: Vec<u8> = (0..1_000u32)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    let all = frames(1, Priority::Consensus, &payload);
    assert_eq!(all.len(), 4);
    for frame in &all {
        peer.send(&mut b, frame, NOW);
    }
    assert_eq!(peer.hear(&mut b, NOW), [received(1)]);
    let got = stream.try_recv().unwrap();
    assert_eq!(got.class, Priority::Consensus);
    assert_eq!(got.payload.as_ref(), payload.as_slice());
    assert!(stream.is_empty());
    assert_eq!(b.transfers_receiving(), 0);
}

#[test]
fn an_empty_transfer_arrives_as_an_empty_message() {
    let (mut b, stream, mut peer) = linked();
    for frame in frames(1, Priority::Bulk, &[]) {
        peer.send(&mut b, &frame, NOW);
    }
    assert_eq!(peer.hear(&mut b, NOW), [received(1)]);
    assert!(stream.try_recv().unwrap().payload.is_empty());
}

#[test]
fn messages_and_transfers_share_a_link() {
    let (mut b, stream, mut peer) = linked();
    let all = frames(1, Priority::Bulk, &[5; 900]);
    peer.send(&mut b, &all[0], NOW);
    peer.send(&mut b, &kouneli_transfer::message(&[0, 1]).unwrap(), NOW);
    for frame in &all[1..] {
        peer.send(&mut b, frame, NOW);
    }
    assert_eq!(peer.hear(&mut b, NOW), [received(1)]);
    assert_eq!(stream.try_recv().unwrap().payload.as_ref(), [1]);
    assert_eq!(stream.try_recv().unwrap().payload.len(), 900);
}

#[test]
fn a_transfer_too_large_is_refused_before_any_chunk() {
    let (mut b, stream, mut peer) = linked();
    let start = Frame::Start {
        id: 1,
        total: u32::try_from(TRANSFER_BYTES_MAX.checked_add(1).unwrap()).unwrap(),
        hash: [0; 32],
    };
    peer.send(&mut b, &start.encode().unwrap(), NOW);
    assert_eq!(peer.hear(&mut b, NOW), [refused(1)]);
    assert_eq!(b.transfers_receiving(), 0);
    assert!(stream.is_empty());
}

#[test]
fn a_transfer_that_doesnt_match_its_hash_is_dropped_and_refused() {
    let (mut b, stream, mut peer) = linked();
    let start = Frame::Start {
        id: 1,
        total: 3,
        hash: sha256(b"xyz"),
    };
    peer.send(&mut b, &start.encode().unwrap(), NOW);
    let chunk = Frame::Chunk {
        id: 1,
        data: b"abc",
    };
    peer.send(&mut b, &chunk.encode().unwrap(), NOW);
    assert_eq!(peer.hear(&mut b, NOW), [refused(1)]);
    assert!(stream.is_empty());
}

#[test]
fn a_transfer_with_no_class_is_dropped_and_refused() {
    let (mut b, stream, mut peer) = linked();
    let mut outgoing =
        Outgoing::new(1, vec![u8::try_from(Priority::ALL.len()).unwrap(), 1, 2]).unwrap();
    while let Some(frame) = outgoing.next_frame() {
        peer.send(&mut b, &frame, NOW);
    }
    assert_eq!(peer.hear(&mut b, NOW), [refused(1)]);
    assert!(stream.is_empty());
}

#[test]
fn a_stalled_transfer_is_dropped_and_refused() {
    let (mut b, stream, mut peer) = linked();
    let all = frames(1, Priority::Bulk, &[5; 900]);
    peer.send(&mut b, &all[0], NOW);
    peer.send(&mut b, &all[1], NOW);
    assert!(peer.hear(&mut b, NOW).is_empty());
    assert_eq!(b.transfers_receiving(), 1);
    let stalled = Millis(NOW.0.checked_add(STALL_US / 1_000).unwrap());
    assert!(b.next_wake() <= stalled);
    b.tick(stalled);
    assert_eq!(peer.hear(&mut b, stalled), [refused(1)]);
    assert_eq!(b.transfers_receiving(), 0);
    assert!(stream.is_empty());
}

#[test]
fn a_link_that_closes_drops_its_transfers() {
    let (mut b, stream, mut peer) = linked();
    let all = frames(1, Priority::Bulk, &[5; 900]);
    peer.send(&mut b, &all[0], NOW);
    assert_eq!(b.transfers_receiving(), 1);
    let close = peer.table.close(peer.id).unwrap().unwrap();
    b.receive(LINK, &close.packet().encode(MTU).unwrap(), NOW);
    assert_eq!(b.transfers_receiving(), 0);
    assert!(stream.is_empty());
}

#[test]
fn receipts_and_refusals_from_an_initiator_are_ignored() {
    let (mut b, stream, mut peer) = linked();
    peer.send(&mut b, &received(1), NOW);
    peer.send(&mut b, &refused(1), NOW);
    assert!(peer.hear(&mut b, NOW).is_empty());
    assert!(stream.is_empty());
}

/// A transfer whose last chunk comes late finishes in the same batch as a
/// message sent after it, and still goes first (spec §12).
#[test]
fn a_transfer_finished_by_a_filled_gap_goes_before_a_later_message() {
    let (mut b, stream, mut peer) = linked();
    let mut all = frames(1, Priority::Bulk, &[5; 200]);
    let last = all.pop().unwrap();
    for frame in &all {
        peer.send(&mut b, frame, NOW);
    }
    let late = peer.table.send(peer.id, &last, micros(NOW)).unwrap();
    let message = kouneli_transfer::message(&[Priority::Bulk.rank(), 1]).unwrap();
    peer.send(&mut b, &message, NOW);
    assert!(stream.is_empty());
    b.receive(LINK, &late.packet().encode(MTU).unwrap(), NOW);
    assert_eq!(stream.try_recv().unwrap().payload.len(), 200);
    assert_eq!(stream.try_recv().unwrap().payload.as_ref(), [1]);
    assert_eq!(peer.hear(&mut b, NOW), [received(1)]);
}

#[test]
fn a_transfer_dropped_by_a_full_stream_is_refused_not_received() {
    let inboxes = Inboxes::new(InboundConfig::new(1, 500));
    let mut b = Engine::new(keys(10), RouterConfig::default(), inboxes.clone()).unwrap();
    assert!(b.open_interface(LINK, 10_000_000, false, NOW));
    let to = b.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    while b.next_frame(NOW).is_some() {}
    let mut peer = Peer::open(&mut b, to);
    assert!(inboxes.deliver(&to, None, Priority::Control, b"held"));
    for frame in frames(1, Priority::Bulk, &[5; 200]) {
        peer.send(&mut b, &frame, NOW);
    }
    assert_eq!(peer.hear(&mut b, NOW), [refused(1)]);
    assert_eq!((stream.len(), stream.dropped()), (1, 1));
}

#[test]
fn a_transfer_with_no_stream_is_refused() {
    let (mut b, stream, mut peer) = linked();
    drop(stream);
    for frame in frames(1, Priority::Bulk, &[5; 200]) {
        peer.send(&mut b, &frame, NOW);
    }
    assert_eq!(peer.hear(&mut b, NOW), [refused(1)]);
}

#[test]
fn a_transfer_to_kouneli_node_is_refused_and_counted() {
    let (mut b, _) = engine(10);
    b.set_kouneli_mode(Capabilities::GROUPS, NOW);
    let node = b.kouneli_node().unwrap();
    while b.next_frame(NOW).is_some() {}
    let mut peer = Peer::open(&mut b, node);
    for frame in frames(1, Priority::Bulk, &[5; 200]) {
        peer.send(&mut b, &frame, NOW);
    }
    assert_eq!(peer.hear(&mut b, NOW), [refused(1)]);
    assert_eq!(b.kouneli_mode_dropped(), 1);
}
