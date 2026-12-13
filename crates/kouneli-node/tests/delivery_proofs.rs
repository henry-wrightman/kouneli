//! Delivery proofs for single packets (spec §10, decision register D47,
//! D48): a node set to prove deliveries signs a proof for each single packet
//! that it hands to a stream, and the sender checks it and counts the
//! delivery. Relays passing proofs back are tested on their own.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, engine_with, keys, pump};
use kouneli_core::{Inbound, InboundConfig, Inboxes};
use kouneli_link::{DeliveryProof, ProofPacket};
use kouneli_node::{Engine, PROOF_WAIT, RECEIPTS_MAX};
use kouneli_route::{AdmissionConfig, Millis, Rate, RouterConfig};
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination, Priority};
use kouneli_wire::{Announce, DestinationType, Flags, Packet, PacketType, Propagation};

/// A and B, where A heard B's announce and sends single packets only, and
/// B proves deliveries if `proving`. The stream keeps B's destination
/// subscribed.
fn pair(proving: bool) -> (Engine, Engine, Destination, Inbound) {
    pair_with(RouterConfig::default(), proving)
}

/// As `pair`, with A's router configured by the caller.
fn pair_with(config: RouterConfig, proving: bool) -> (Engine, Engine, Destination, Inbound) {
    let (mut a, _) = engine_with(1, config);
    let (mut b, b_inboxes) = engine(10);
    a.set_open_links(false);
    b.set_prove_deliveries(proving);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    (a, b, to, stream)
}

/// Every frame `from` has waiting at `now`.
fn frames(from: &mut Engine, now: Millis) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| from.next_frame(now))
        .map(|(_, bytes)| bytes)
        .collect()
}

fn kind(bytes: &[u8]) -> PacketType {
    Packet::parse(bytes, MTU).unwrap().flags.packet_type
}

fn proofs(frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
    frames
        .iter()
        .filter(|bytes| kind(bytes) == PacketType::Proof)
        .cloned()
        .collect()
}

fn deliver(to: &mut Engine, frames: &[Vec<u8>], now: Millis) {
    for bytes in frames {
        to.receive(LINK, bytes, now);
    }
}

/// A single packet to `to` that nobody sent, carrying `payload`.
fn unsent(to: Destination, payload: &[u8]) -> Packet<'_> {
    Packet {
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
        payload,
    }
}

/// A sends one message to B, B proves it, and the proof comes back.
fn sent_and_proven(a: &mut Engine, b: &mut Engine, to: &Destination) -> (Vec<u8>, Vec<u8>) {
    a.send(to, Priority::Payment, b"spend", NOW).unwrap();
    let sent = frames(a, NOW);
    deliver(b, &sent, NOW);
    let back = proofs(&frames(b, NOW));
    assert_eq!(back.len(), 1);
    (sent[0].clone(), back[0].clone())
}

#[test]
fn a_proven_delivery_is_counted() {
    let (mut a, mut b, to, _stream) = pair(true);
    let (sent, proof) = sent_and_proven(&mut a, &mut b, &to);
    assert_eq!(a.receipts_waiting(), 1);
    let carried = Packet::parse(&proof, MTU).unwrap();
    assert_eq!(carried.payload.len(), 64, "implicit (D52)");
    let read = ProofPacket::from_packet(&carried).unwrap();
    let packet = Packet::parse(&sent, MTU).unwrap();
    let hash = kouneli_wire::packet_hash(&packet);
    assert_eq!(read.verify(&keys(10).public(), &hash), Ok(()));
    a.receive(LINK, &proof, NOW);
    assert_eq!((a.deliveries_proven(), a.receipts_waiting()), (1, 0));
    // A second copy proves nothing more.
    a.receive(LINK, &proof, NOW);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn a_node_proves_nothing_unless_set_to() {
    let (mut a, mut b, to, _stream) = pair(false);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    deliver(&mut b, &frames(&mut a, NOW), NOW);
    assert!(proofs(&frames(&mut b, NOW)).is_empty());
    assert_eq!((a.deliveries_proven(), a.receipts_waiting()), (0, 1));
}

#[test]
fn a_message_no_stream_takes_is_not_proven() {
    let (mut a, mut b, to, stream) = pair(true);
    drop(stream);
    let other = b.register(&Aspect::new("ithrane.other").unwrap(), NOW);
    pump(&mut b, &mut a);
    for dest in [to, other] {
        a.send(&dest, Priority::Payment, b"spend", NOW).unwrap();
    }
    deliver(&mut b, &frames(&mut a, NOW), NOW);
    assert!(proofs(&frames(&mut b, NOW)).is_empty());
}

#[test]
fn a_duplicate_packet_is_proven_once() {
    let (mut a, mut b, to, _stream) = pair(true);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    let sent = frames(&mut a, NOW);
    deliver(&mut b, &sent, NOW);
    deliver(&mut b, &sent, NOW);
    assert_eq!(proofs(&frames(&mut b, NOW)).len(), 1);
}

#[test]
fn a_proof_queues_in_bulk_whatever_class_the_message_claims() {
    // The class byte is the sender's to choose, so a proof never jumps
    // ahead of the node's own traffic.
    let (mut a, mut b, to, _stream) = pair(true);
    let back_to = a.register(&aspect(), NOW);
    pump(&mut a, &mut b);
    b.set_open_links(false);
    b.send(&back_to, Priority::Payment, b"own", NOW).unwrap();
    a.send(&to, Priority::Control, b"urgent", NOW).unwrap();
    deliver(&mut b, &frames(&mut a, NOW), NOW);
    let out: Vec<PacketType> = frames(&mut b, NOW).iter().map(|f| kind(f)).collect();
    assert_eq!(out, [PacketType::Data, PacketType::Proof]);
}

#[test]
fn a_packet_that_crossed_a_relay_is_proven_back_the_way_it_came() {
    // The relay passes it on from there (D48).
    let (mut a, mut b, to, _stream) = pair(true);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    let sent = frames(&mut a, NOW);
    let relayed = Packet {
        hops: 1,
        ..Packet::parse(&sent[0], MTU).unwrap()
    }
    .encode(MTU)
    .unwrap();
    b.receive(LINK, &relayed, NOW);
    let back: Vec<_> = std::iter::from_fn(|| b.next_frame(NOW)).collect();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].0, LINK);
    assert_eq!(kind(&back[0].1), PacketType::Proof);
}

#[test]
fn a_send_through_a_relay_awaits_its_proof() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    a.set_open_links(false);
    let to = b.register(&aspect(), NOW);
    let announced = frames(&mut b, NOW);
    let packet = Packet::parse(&announced[0], MTU).unwrap();
    let copy = Announce::parse(&packet).unwrap().verify().unwrap();
    let relayed = copy.relay([7; 16]).unwrap().encode(MTU).unwrap();
    a.receive(LINK, &relayed, NOW);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    assert_eq!(a.receipts_waiting(), 1);
}

#[test]
fn a_proof_by_another_identity_is_refused_and_the_real_one_still_counts() {
    let (mut a, mut b, to, _stream) = pair(true);
    let (sent, proof) = sent_and_proven(&mut a, &mut b, &to);
    let packet = Packet::parse(&sent, MTU).unwrap();
    let forged = ProofPacket::implicit(&keys(99), &packet).packet_bytes();
    let score = a.interface_score(LINK, NOW).unwrap();
    a.receive(LINK, &forged, NOW);
    assert_eq!((a.deliveries_proven(), a.receipts_waiting()), (0, 1));
    let lowered = a.interface_score(LINK, NOW).unwrap();
    assert!(
        lowered < score,
        "a forged proof counts against the interface"
    );
    a.receive(LINK, &proof, NOW);
    assert_eq!(a.deliveries_proven(), 1);
    assert_eq!(a.interface_score(LINK, NOW).unwrap(), lowered);
}

#[test]
fn proofs_of_packets_never_sent_cost_nothing() {
    // Checked before any budget, so a flood of them leaves the budget for
    // the proof that matters.
    let (mut a, mut b, to, _stream) = pair(true);
    let (_, proof) = sent_and_proven(&mut a, &mut b, &to);
    for n in 0_u32..200 {
        let payload = n.to_le_bytes();
        let stranger = ProofPacket::implicit(&keys(10), &unsent(to, &payload));
        a.receive(LINK, &stranger.packet_bytes(), NOW);
    }
    a.receive(LINK, &proof, NOW);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn proofs_of_an_awaited_packet_spend_the_signature_budget() {
    // The proofs' budget at 20 checks a second on the interface, 40 at once.
    // By default it matches the interface's inbound packets (D62), which
    // would refuse a flood before this budget could.
    let admission = AdmissionConfig {
        verify_proofs_per_interface: Rate {
            count: 20,
            per: Millis(1_000),
            burst: 40,
        },
        ..AdmissionConfig::default()
    };
    let config = RouterConfig {
        admission,
        ..RouterConfig::default()
    };
    let (mut a, mut b, to, _stream) = pair_with(config, true);
    let (sent, proof) = sent_and_proven(&mut a, &mut b, &to);
    let packet = Packet::parse(&sent, MTU).unwrap();
    let forged = ProofPacket::implicit(&keys(99), &packet).packet_bytes();
    for _ in 0..50 {
        a.receive(LINK, &forged, NOW);
    }
    a.receive(LINK, &proof, NOW);
    assert_eq!(a.deliveries_proven(), 0, "no budget left this instant");
    let later = Millis(NOW.0.checked_add(3_000).unwrap());
    a.receive(LINK, &proof, later);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn a_proof_after_the_wait_is_not_counted() {
    let (mut a, mut b, to, _stream) = pair(true);
    let (_, proof) = sent_and_proven(&mut a, &mut b, &to);
    let late = NOW.saturating_add(PROOF_WAIT);
    a.receive(LINK, &proof, late);
    assert_eq!(a.deliveries_proven(), 0);
    let almost = Millis(late.0.checked_sub(1).unwrap());
    a.receive(LINK, &proof, almost);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn res_1_receipts_waiting_stay_within_their_limit_and_the_oldest_goes() {
    let (mut a, mut b, to, _stream) = pair(true);
    let mut first = Vec::new();
    let mut second = Vec::new();
    for n in 0..=RECEIPTS_MAX {
        let now = Millis(NOW.0.checked_add(u64::try_from(n).unwrap()).unwrap());
        a.send(&to, Priority::Bulk, &n.to_le_bytes(), now).unwrap();
        let sent = frames(&mut a, now);
        if n < 2 {
            deliver(&mut b, &sent, now);
            let back = proofs(&frames(&mut b, now));
            if n == 0 {
                first = back;
            } else {
                second = back;
            }
        }
    }
    assert_eq!(a.receipts_waiting(), RECEIPTS_MAX);
    let now = Millis(NOW.0.checked_add(2_000).unwrap());
    deliver(&mut a, &first, now);
    assert_eq!(a.deliveries_proven(), 0, "the oldest was forgotten");
    deliver(&mut a, &second, now);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn an_explicit_proof_claiming_another_hash_spends_no_budget_at_the_sender() {
    // It is forged, which needs no signature check to tell (D52), so a
    // flood of them leaves the budget for the real proof, as at a relay.
    let (mut a, mut b, to, _stream) = pair(true);
    let (sent, proof) = sent_and_proven(&mut a, &mut b, &to);
    let packet = Packet::parse(&sent, MTU).unwrap();
    let explicit = ProofPacket::explicit(&DeliveryProof::for_packet(&keys(10), &packet));
    let mut forged = explicit.packet_bytes();
    // The claimed hash follows the header (2 bytes), destination (16) and
    // context (1); change its last byte.
    forged[2 + 16 + 1 + 31] ^= 1;
    let score = a.interface_score(LINK, NOW).unwrap();
    for _ in 0..50 {
        a.receive(LINK, &forged, NOW);
    }
    assert!(a.interface_score(LINK, NOW).unwrap() < score);
    assert_eq!(a.deliveries_proven(), 0);
    a.receive(LINK, &proof, NOW);
    assert_eq!(a.deliveries_proven(), 1, "the budget was left for it");
}

#[test]
fn an_explicit_proof_of_the_right_hash_is_counted() {
    let (mut a, mut b, to, _stream) = pair(true);
    let (sent, _) = sent_and_proven(&mut a, &mut b, &to);
    let packet = Packet::parse(&sent, MTU).unwrap();
    let explicit = ProofPacket::explicit(&DeliveryProof::for_packet(&keys(10), &packet));
    a.receive(LINK, &explicit.packet_bytes(), NOW);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn a_dropped_single_packet_is_not_proven() {
    let (mut a, _) = engine(1);
    let b_inboxes = Inboxes::new(InboundConfig::new(1, 1_024));
    let mut b = Engine::new(keys(10), RouterConfig::default(), b_inboxes.clone()).unwrap();
    assert!(b.open_interface(LINK, 10_000_000, false, NOW));
    a.set_open_links(false);
    b.set_prove_deliveries(true);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    assert!(b_inboxes.deliver(&to, None, Priority::Control, b"held"));
    a.send(&to, Priority::Bulk, b"dropped", NOW).unwrap();
    deliver(&mut b, &frames(&mut a, NOW), NOW);
    assert_eq!((stream.len(), stream.dropped()), (1, 1));
    assert!(proofs(&frames(&mut b, NOW)).is_empty());
}
