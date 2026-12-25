//! Which packets for a node's own links would cost a signature check (spec
//! §8, decision register D63): the proof answering a link it started, and an
//! acknowledgement of a message it still awaits. The node asks before it
//! hands a packet to its links, so it spends a check from the proofs' budget
//! only on those, and a packet that fails a cheap check first costs nothing.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the helpers are shared; these tests exchange by hand"
)]
mod common;

use common::{dest, only, open, peers};
use kouneli_link::{LinkError, LinkPacket, LinkTable};
use kouneli_types::limits::LINK_TABLE_MAX;
use kouneli_wire::Packet;

/// `packet` with one bit of its payload's byte `at` flipped.
fn flipped(packet: &LinkPacket, at: usize) -> Vec<u8> {
    let mut payload = packet.packet().payload.to_vec();
    payload[at] ^= 1;
    payload
}

#[test]
fn the_proof_of_a_link_this_table_started_needs_a_check() {
    let mut p = peers();
    let (_, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let out =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    let proof = only(&out);
    assert!(p.a.needs_signature_check(&proof.packet()));
    // A forged one costs a check too, and leaves the link waiting.
    let payload = flipped(proof, 0);
    let forged = Packet {
        payload: &payload,
        ..proof.packet()
    };
    assert!(p.a.needs_signature_check(&forged));
    assert_eq!(p.a.handle(&forged, 1).err(), Some(LinkError::BadProof));
    assert!(p.a.needs_signature_check(&proof.packet()));
    p.a.handle(&proof.packet(), 2).unwrap();
    // Once the link is open, another copy fails before any check.
    assert!(!p.a.needs_signature_check(&proof.packet()));
}

#[test]
fn a_proof_of_the_wrong_shape_or_for_no_link_costs_nothing() {
    let mut p = peers();
    let (_, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let out =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    let proof = only(&out).packet();
    let short = Packet {
        payload: proof.payload.split_last().unwrap().1,
        ..proof
    };
    assert!(!p.a.needs_signature_check(&short));
    // The responder's side, and a table without the link.
    assert!(!p.b.needs_signature_check(&proof));
    assert!(!LinkTable::new(LINK_TABLE_MAX).needs_signature_check(&proof));
}

#[test]
fn an_acknowledgement_of_an_awaited_message_needs_a_check() {
    let mut p = peers();
    let id = open(&mut p);
    let message = p.a.send(id, b"m", 3_000).unwrap();
    assert!(!p.a.needs_signature_check(&message.packet()), "not a proof");
    let out = p.b.handle(&message.packet(), 3_000).unwrap();
    let ack = only(&out);
    assert!(p.a.needs_signature_check(&ack.packet()));
    // A forged signature costs a check; the message is still awaited.
    let last = ack.packet().payload.len().checked_sub(1).unwrap();
    let payload = flipped(ack, last);
    let forged = Packet {
        payload: &payload,
        ..ack.packet()
    };
    assert!(p.a.needs_signature_check(&forged));
    assert_eq!(p.a.handle(&forged, 3_000).err(), Some(LinkError::BadProof));
    p.a.handle(&ack.packet(), 3_000).unwrap();
    // Acknowledged: another copy no longer names an awaited message.
    assert!(!p.a.needs_signature_check(&ack.packet()));
}

#[test]
fn an_acknowledgement_of_nothing_awaited_costs_nothing() {
    let mut p = peers();
    let id = open(&mut p);
    let message = p.a.send(id, b"m", 3_000).unwrap();
    let out = p.b.handle(&message.packet(), 3_000).unwrap();
    let ack = only(&out);
    // The claimed hash changes, so it names no message.
    let payload = flipped(ack, 0);
    let other = Packet {
        payload: &payload,
        ..ack.packet()
    };
    assert!(!p.a.needs_signature_check(&other));
    // The receiver awaits nothing on this link.
    assert!(!p.b.needs_signature_check(&ack.packet()));
}

#[test]
fn a_first_transmission_covers_a_check_and_later_ones_still_check() {
    let mut p = peers();
    let id = open(&mut p);
    let message = p.a.send(id, b"m", 3_000).unwrap();
    let out = p.b.handle(&message.packet(), 3_000).unwrap();
    let ack = only(&out);
    let last = ack.packet().payload.len().checked_sub(1).unwrap();
    let payload = flipped(ack, last);
    let forged = Packet {
        payload: &payload,
        ..ack.packet()
    };
    // Sending the message pays for one check (ADR 0020).
    assert!(p.a.check_is_covered(&forged));
    assert_eq!(p.a.handle(&forged, 3_000).err(), Some(LinkError::BadProof));
    // Past it a check isn't covered, so it spends the node's budget, but
    // the real acknowledgement is still checked and taken.
    assert!(p.a.needs_signature_check(&ack.packet()));
    assert!(!p.a.check_is_covered(&ack.packet()));
    p.a.handle(&ack.packet(), 3_000).unwrap();
    assert!(!p.a.needs_signature_check(&ack.packet()));
    // A retry's acknowledgement is never covered: the peer can force
    // retries by not answering.
    p.a.send(id, b"n", 3_000).unwrap();
    let retry = p.a.poll(60_000_000).send.pop().unwrap();
    let out = p.b.handle(&retry.packet(), 60_000_000).unwrap();
    assert!(p.a.needs_signature_check(&only(&out).packet()));
    assert!(!p.a.check_is_covered(&only(&out).packet()));
    // Nor is one of a responder's message: it answers what the peer sent.
    let reply = p.b.send(id, b"r", 60_000_000).unwrap();
    let out = p.a.handle(&reply.packet(), 60_000_000).unwrap();
    assert!(p.b.needs_signature_check(&only(&out).packet()));
    assert!(!p.b.check_is_covered(&only(&out).packet()));
    // A link's proof is never covered.
    let (_, request) = p.a.initiate(common::dest(), &p.keys.public(), 0).unwrap();
    let out =
        p.b.accept_request(&p.keys, common::dest(), &request.packet(), 0)
            .unwrap();
    assert!(p.a.needs_signature_check(&only(&out).packet()));
    assert!(!p.a.check_is_covered(&only(&out).packet()));
}
