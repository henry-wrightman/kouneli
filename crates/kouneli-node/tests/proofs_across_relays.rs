//! Delivery proofs across relays (spec §10, decision register D48): a relay
//! remembers each single packet it forwarded, and passes the destination's
//! proof of it back the way the packet came, once the proof verifies.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_core::Inbound;
use kouneli_link::{DeliveryProof, ProofPacket};
use kouneli_node::Engine;
use kouneli_route::{AdmissionConfig, Millis, REVERSE_PER_INTERFACE, REVERSE_WAIT, Rate};
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{Destination, Priority};
use kouneli_wire::{Packet, PacketType, Propagation};

mod chain;

use chain::{
    BACK, LATER, NOW, ON, aspect, flood, keys, node, parse, take, three, three_with, through,
    transport_id,
};

/// A, a relay and B, where B proves deliveries and A sends single packets
/// only. The relay doesn't prove deliveries itself.
fn line_of_three() -> (Vec<Engine>, Destination, Inbound) {
    proving(three())
}

/// As `line_of_three`, with the relay's admission budgets set by the caller.
fn line_of_three_with(relay: AdmissionConfig) -> (Vec<Engine>, Destination, Inbound) {
    proving(three_with(relay))
}

/// Sets the line up as `line_of_three` describes.
fn proving(
    (mut line, b_inboxes, to): (Vec<Engine>, kouneli_core::Inboxes, Destination),
) -> (Vec<Engine>, Destination, Inbound) {
    let stream = b_inboxes.stream(to, &aspect());
    line[0].set_open_links(false);
    line[2].set_prove_deliveries(true);
    (line, to, stream)
}

fn of_kind(frames: Vec<Vec<u8>>, kind: PacketType) -> Vec<Vec<u8>> {
    frames
        .into_iter()
        .filter(|bytes| parse(bytes).flags.packet_type == kind)
        .collect()
}

/// A sends one message across the relay, and B proves it. Returns A's
/// packet and B's proof, which hasn't reached the relay yet.
fn sent_and_proven(line: &mut [Engine], to: &Destination) -> (Vec<u8>, Vec<u8>) {
    line[0]
        .send(to, Priority::Payment, b"spend", LATER)
        .unwrap();
    let sent = of_kind(take(&mut line[0], ON, LATER), PacketType::Data);
    line[1].receive(BACK, &sent[0], LATER);
    let forwarded = take(&mut line[1], ON, LATER);
    line[2].receive(BACK, &forwarded[0], LATER);
    let back = of_kind(take(&mut line[2], BACK, LATER), PacketType::Proof);
    assert_eq!(back.len(), 1);
    (sent[0].clone(), back[0].clone())
}

fn at(offset: u64) -> Millis {
    Millis(LATER.0.checked_add(offset).unwrap())
}

#[test]
fn a_delivery_across_a_relay_is_proven() {
    let (mut line, to, _stream) = line_of_three();
    let (_, proof) = sent_and_proven(&mut line, &to);
    assert_eq!(line[0].receipts_waiting(), 1);
    assert_eq!(line[1].reverse_entries(), 1);
    line[1].receive(ON, &proof, LATER);
    let back = take(&mut line[1], BACK, LATER);
    assert_eq!(back.len(), 1);
    let packet = parse(&back[0]);
    assert_eq!(
        (
            packet.flags.packet_type,
            packet.hops,
            packet.transport_id,
            packet.flags.propagation
        ),
        (PacketType::Proof, 1, None, Propagation::Broadcast)
    );
    assert_eq!(line[1].reverse_entries(), 0, "forgotten once passed back");
    line[0].receive(ON, &back[0], LATER);
    assert_eq!(
        (line[0].deliveries_proven(), line[0].receipts_waiting()),
        (1, 0)
    );
}

#[test]
fn a_delivery_across_two_relays_is_proven() {
    let (a, _) = node(1, false);
    let (r1, _) = node(2, true);
    let (r2, _) = node(4, true);
    let (mut b, b_inboxes) = node(3, false);
    let to = b.register(&aspect(), NOW);
    let _stream = b_inboxes.stream(to, &aspect());
    b.set_prove_deliveries(true);
    let mut line = vec![a, r1, r2, b];
    line[0].set_open_links(false);
    flood(&mut line, NOW);
    flood(&mut line, LATER);
    let now = Millis(LATER.0 * 2);
    flood(&mut line, now);
    line[0].send(&to, Priority::Sync, b"block", now).unwrap();
    flood(&mut line, now);
    assert_eq!(line[0].deliveries_proven(), 1);
    assert_eq!(
        (line[1].reverse_entries(), line[2].reverse_entries()),
        (0, 0)
    );
}

#[test]
fn a_relay_passes_back_only_a_proof_from_where_its_packet_went() {
    let (mut line, to, _stream) = line_of_three();
    let (_, proof) = sent_and_proven(&mut line, &to);
    line[1].receive(BACK, &proof, LATER);
    assert!(take(&mut line[1], BACK, LATER).is_empty());
    assert!(take(&mut line[1], ON, LATER).is_empty());
    line[1].receive(ON, &proof, LATER);
    assert_eq!(take(&mut line[1], BACK, LATER).len(), 1);
}

#[test]
fn a_relay_passes_a_proof_back_once() {
    let (mut line, to, _stream) = line_of_three();
    let (_, proof) = sent_and_proven(&mut line, &to);
    line[1].receive(ON, &proof, LATER);
    line[1].receive(ON, &proof, LATER);
    assert_eq!(take(&mut line[1], BACK, LATER).len(), 1);
}

#[test]
fn a_forged_proof_at_a_relay_is_dropped_and_the_real_one_still_passes() {
    let (mut line, to, _stream) = line_of_three();
    let (sent, proof) = sent_and_proven(&mut line, &to);
    let forged = ProofPacket::implicit(&keys(99), &parse(&sent)).packet_bytes();
    let score = line[1].interface_score(ON, LATER).unwrap();
    // No announce came on BACK, so it has no score until something counts.
    let back_score = line[1].interface_score(BACK, LATER);
    line[1].receive(ON, &forged, LATER);
    assert!(take(&mut line[1], BACK, LATER).is_empty());
    assert_eq!(line[1].reverse_entries(), 1);
    assert!(
        line[1].interface_score(ON, LATER).unwrap() < score,
        "a forged proof counts against the interface it came on"
    );
    assert_eq!(line[1].interface_score(BACK, LATER), back_score);
    line[1].receive(ON, &proof, LATER);
    assert_eq!(take(&mut line[1], BACK, LATER).len(), 1);
}

#[test]
fn proofs_a_relay_has_no_entry_for_cost_nothing() {
    // Checked before any budget, so a flood of them leaves the budget for
    // the proof that matters.
    let (mut line, to, _stream) = line_of_three();
    let (_, proof) = sent_and_proven(&mut line, &to);
    for n in 0_u32..200 {
        let bytes = through(to, None, 0, &n.to_le_bytes());
        let stranger = ProofPacket::implicit(&keys(3), &parse(&bytes));
        line[1].receive(ON, &stranger.packet_bytes(), LATER);
    }
    assert!(take(&mut line[1], BACK, LATER).is_empty());
    line[1].receive(ON, &proof, LATER);
    assert_eq!(take(&mut line[1], BACK, LATER).len(), 1);
}

#[test]
fn proofs_a_relay_awaits_spend_the_signature_budget() {
    // The proofs' budget at 20 checks a second on the interface, 40 at once.
    // By default it matches the interface's inbound packets (D62), which
    // would refuse a flood before this budget could.
    let (mut line, to, _stream) = line_of_three_with(AdmissionConfig {
        verify_proofs_per_interface: Rate {
            count: 20,
            per: Millis(1_000),
            burst: 40,
        },
        ..AdmissionConfig::default()
    });
    let (sent, proof) = sent_and_proven(&mut line, &to);
    let forged = ProofPacket::implicit(&keys(99), &parse(&sent)).packet_bytes();
    for _ in 0..50 {
        line[1].receive(ON, &forged, LATER);
    }
    line[1].receive(ON, &proof, LATER);
    assert!(
        take(&mut line[1], BACK, LATER).is_empty(),
        "no budget left this instant"
    );
    line[1].receive(ON, &proof, at(3_000));
    assert_eq!(take(&mut line[1], BACK, at(3_000)).len(), 1);
}

#[test]
fn a_relay_drops_a_proof_once_the_sender_stops_waiting() {
    let (mut line, to, _stream) = line_of_three();
    let (_, proof) = sent_and_proven(&mut line, &to);
    line[1].receive(ON, &proof, at(REVERSE_WAIT.0));
    assert!(take(&mut line[1], BACK, at(REVERSE_WAIT.0)).is_empty());
    let almost = at(REVERSE_WAIT.0 - 1);
    line[1].receive(ON, &proof, almost);
    assert_eq!(take(&mut line[1], BACK, almost).len(), 1);
}

#[test]
fn a_relay_remembers_only_packets_that_could_be_proven() {
    // A link request has its own proof (D42), and the receiver opens only
    // packets with context 0.
    let (mut line, to, _stream) = line_of_three();
    line[0].set_open_links(true);
    line[0]
        .send(&to, Priority::Payment, b"spend", LATER)
        .unwrap();
    for bytes in take(&mut line[0], ON, LATER) {
        line[1].receive(BACK, &bytes, LATER);
    }
    assert_eq!((line[1].forwarded(), line[1].relay_links()), (2, 1));
    let plain = through(to, Some(transport_id(2)), 0, b"other");
    let other = Packet {
        context: 1,
        ..parse(&plain)
    }
    .encode(MTU)
    .unwrap();
    line[1].receive(BACK, &other, LATER);
    assert_eq!(line[1].forwarded(), 3);
    assert_eq!(line[1].reverse_entries(), 1);
}

#[test]
fn closing_an_interface_forgets_the_packets_that_crossed_it() {
    let (mut line, to, _stream) = line_of_three();
    let (_, proof) = sent_and_proven(&mut line, &to);
    line[1].close_interface(BACK);
    assert_eq!(line[1].reverse_entries(), 0);
    line[1].receive(ON, &proof, LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty());
}

#[test]
fn res_1_a_relays_reverse_table_holds_at_most_its_share_from_one_neighbour() {
    let (mut line, to, _stream) = line_of_three();
    let flood = u32::try_from(REVERSE_PER_INTERFACE).unwrap() + 20;
    for n in 0..flood {
        let now = at(u64::from(n) * 20);
        let bytes = through(to, Some(transport_id(2)), 0, &n.to_le_bytes());
        line[1].receive(BACK, &bytes, now);
        let _ = take(&mut line[1], ON, now);
    }
    assert_eq!(line[1].forwarded(), usize::try_from(flood).unwrap());
    assert_eq!(line[1].reverse_entries(), REVERSE_PER_INTERFACE);
}

#[test]
fn a_proof_of_another_hash_with_the_same_start_is_refused() {
    let (mut line, to, _stream) = line_of_three();
    let (sent, proof) = sent_and_proven(&mut line, &to);
    // An explicit proof (D52) by the destination itself, claiming a hash
    // that differs from the packet's only after the first 16 bytes.
    let explicit = ProofPacket::explicit(&DeliveryProof::for_packet(&keys(3), &parse(&sent)));
    let mut bytes = explicit.packet_bytes();
    // The claimed hash follows the header (2 bytes), destination (16) and
    // context (1); change its last byte.
    bytes[2 + 16 + 1 + 31] ^= 1;
    assert_eq!(parse(&bytes).destination, parse(&proof).destination);
    let score = line[1].interface_score(ON, LATER).unwrap();
    line[1].receive(ON, &bytes, LATER);
    assert!(take(&mut line[1], BACK, LATER).is_empty());
    assert!(line[1].interface_score(ON, LATER).unwrap() < score);
    line[1].receive(ON, &proof, LATER);
    assert_eq!(take(&mut line[1], BACK, LATER).len(), 1);
}

#[test]
fn a_proof_past_the_hop_limit_is_dropped_and_the_entry_stays() {
    let (mut line, to, _stream) = line_of_three();
    let (_, proof) = sent_and_proven(&mut line, &to);
    let worn = Packet {
        hops: MAX_HOPS,
        ..parse(&proof)
    }
    .encode(MTU)
    .unwrap();
    line[1].receive(ON, &worn, LATER);
    assert!(take(&mut line[1], BACK, LATER).is_empty());
    assert_eq!(line[1].reverse_entries(), 1);
    let last = Packet {
        hops: MAX_HOPS - 1,
        ..parse(&proof)
    }
    .encode(MTU)
    .unwrap();
    line[1].receive(ON, &last, LATER);
    let back = take(&mut line[1], BACK, LATER);
    assert_eq!(parse(&back[0]).hops, MAX_HOPS);
}

#[test]
fn a_proof_with_no_room_back_waits_for_room() {
    let (mut line, to, _stream) = line_of_three();
    // The relay learns a path back to a destination of A's, and packets to
    // it fill the relay's `bulk` queue toward A.
    let home = line[0].register(&aspect(), LATER);
    flood(&mut line, LATER);
    let (_, proof) = sent_and_proven(&mut line, &to);
    for n in 0_u32..300 {
        let bytes = through(home, Some(transport_id(2)), 0, &n.to_le_bytes());
        line[1].receive(ON, &bytes, at(u64::from(n) * 20));
    }
    let now = at(6_000);
    let entries = line[1].reverse_entries();
    // More copies than the signature budget allows at once: none spends it.
    for _ in 0..50 {
        line[1].receive(ON, &proof, now);
    }
    assert_eq!(line[1].reverse_entries(), entries, "kept for a later copy");
    let queued = take(&mut line[1], BACK, now);
    assert!(
        queued
            .iter()
            .all(|bytes| parse(bytes).flags.packet_type == PacketType::Data)
    );
    line[1].receive(ON, &proof, now);
    assert_eq!(
        of_kind(take(&mut line[1], BACK, now), PacketType::Proof).len(),
        1
    );
}

#[test]
fn a_relay_passes_back_an_explicit_proof_too() {
    // A reference node may be set to send explicit proofs (D52).
    let (mut line, to, _stream) = line_of_three();
    let (sent, proof) = sent_and_proven(&mut line, &to);
    assert_eq!(parse(&proof).payload.len(), 64, "Kouneli proves implicitly");
    let explicit =
        ProofPacket::explicit(&DeliveryProof::for_packet(&keys(3), &parse(&sent))).packet_bytes();
    line[1].receive(ON, &explicit, LATER);
    let back = take(&mut line[1], BACK, LATER);
    assert_eq!(back.len(), 1);
    assert_eq!(parse(&back[0]).payload.len(), 96);
    line[0].receive(ON, &back[0], LATER);
    assert_eq!(line[0].deliveries_proven(), 1);
}
