//! Delivery proofs for single packets between neighbours (spec §10, decision
//! register D47): a node set to prove deliveries signs a proof for each
//! single packet it delivers, and the sender checks it and counts the
//! delivery.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use ami_link::DeliveryProof;
use ami_node::{Engine, PROOF_WAIT, RECEIPTS_MAX};
use ami_route::Millis;
use ami_types::limits::MTU;
use ami_types::{Destination, Priority};
use ami_wire::{DestinationType, Flags, Packet, PacketType, Propagation};
use common::{LINK, NOW, aspect, engine, keys, pump};

/// A and B, where A heard B's announce and sends single packets only, and
/// B proves deliveries if `proving`.
fn pair(proving: bool) -> (Engine, Engine, Destination) {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    a.set_open_links(false);
    b.set_prove_deliveries(proving);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    (a, b, to)
}

/// Every frame `from` has waiting at `now`.
fn frames(from: &mut Engine, now: Millis) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| from.next_frame(now))
        .map(|(_, bytes)| bytes)
        .collect()
}

fn proofs(frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
    frames
        .iter()
        .filter(|bytes| Packet::parse(bytes, MTU).unwrap().flags.packet_type == PacketType::Proof)
        .cloned()
        .collect()
}

fn deliver(to: &mut Engine, frames: &[Vec<u8>], now: Millis) {
    for bytes in frames {
        to.receive(LINK, bytes, now);
    }
}

#[test]
fn a_proven_delivery_is_counted() {
    let (mut a, mut b, to) = pair(true);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    assert_eq!(a.receipts_waiting(), 1);
    let sent = frames(&mut a, NOW);
    deliver(&mut b, &sent, NOW);
    let back = proofs(&frames(&mut b, NOW));
    assert_eq!(back.len(), 1);
    let proof = DeliveryProof::from_packet(&Packet::parse(&back[0], MTU).unwrap()).unwrap();
    let packet = Packet::parse(&sent[0], MTU).unwrap();
    assert_eq!(proof.packet_hash(), ami_wire::packet_hash(&packet));
    deliver(&mut a, &back, NOW);
    assert_eq!((a.deliveries_proven(), a.receipts_waiting()), (1, 0));
    // A second copy proves nothing more.
    deliver(&mut a, &back, NOW);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn a_node_proves_nothing_unless_set_to() {
    let (mut a, mut b, to) = pair(false);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    deliver(&mut b, &frames(&mut a, NOW), NOW);
    assert!(proofs(&frames(&mut b, NOW)).is_empty());
    assert_eq!((a.deliveries_proven(), a.receipts_waiting()), (0, 1));
}

#[test]
fn a_duplicate_packet_is_proven_once() {
    let (mut a, mut b, to) = pair(true);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    let sent = frames(&mut a, NOW);
    deliver(&mut b, &sent, NOW);
    deliver(&mut b, &sent, NOW);
    assert_eq!(proofs(&frames(&mut b, NOW)).len(), 1);
}

#[test]
fn a_proof_by_another_identity_is_refused_and_the_real_one_still_counts() {
    let (mut a, mut b, to) = pair(true);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    let sent = frames(&mut a, NOW);
    let packet = Packet::parse(&sent[0], MTU).unwrap();
    let forged = DeliveryProof::for_packet(&keys(99), &packet).packet_bytes();
    a.receive(LINK, &forged, NOW);
    assert_eq!((a.deliveries_proven(), a.receipts_waiting()), (0, 1));
    deliver(&mut b, &sent, NOW);
    deliver(&mut a, &proofs(&frames(&mut b, NOW)), NOW);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn a_proof_after_the_wait_is_not_counted() {
    let (mut a, mut b, to) = pair(true);
    a.send(&to, Priority::Payment, b"spend", NOW).unwrap();
    deliver(&mut b, &frames(&mut a, NOW), NOW);
    let back = proofs(&frames(&mut b, NOW));
    let late = NOW.saturating_add(PROOF_WAIT);
    deliver(&mut a, &back, late);
    assert_eq!(a.deliveries_proven(), 0);
    let almost = Millis(late.0.checked_sub(1).unwrap());
    deliver(&mut a, &back, almost);
    assert_eq!(a.deliveries_proven(), 1);
}

#[test]
fn a_proof_of_a_packet_never_sent_is_ignored() {
    let (mut a, _, to) = pair(true);
    let unsent = Packet {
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
        payload: b"never sent",
    };
    let proof = DeliveryProof::for_packet(&keys(10), &unsent).packet_bytes();
    a.receive(LINK, &proof, NOW);
    assert_eq!(a.deliveries_proven(), 0);
}

#[test]
fn res_1_receipts_waiting_stay_within_their_limit() {
    let (mut a, _, to) = pair(true);
    for n in 0..=RECEIPTS_MAX {
        let now = Millis(NOW.0.checked_add(u64::try_from(n).unwrap()).unwrap());
        a.send(&to, Priority::Bulk, &n.to_le_bytes(), now).unwrap();
        frames(&mut a, now);
    }
    assert_eq!(a.receipts_waiting(), RECEIPTS_MAX);
}
