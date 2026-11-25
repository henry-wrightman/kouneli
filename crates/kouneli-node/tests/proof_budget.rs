//! Proofs' own verification budget at a relay (spec §8, decision register
//! D62): proofs passed back or relayed, even forged ones that fail, draw on a
//! budget of their own, so they can't stop the relay verifying announces.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_types::Priority;
use kouneli_wire::PacketType;

#[expect(dead_code, reason = "the line helpers are shared")]
mod chain;

use chain::{BACK, LATER, ON, aspect, node, parse, take, three};

/// More forged proofs than an interface's announce checks in a burst (40).
const FORGED: usize = 50;

fn of_type(frames: Vec<Vec<u8>>, packet_type: PacketType) -> Vec<u8> {
    frames
        .into_iter()
        .find(|bytes| parse(bytes).flags.packet_type == packet_type)
        .unwrap()
}

/// Flips a bit at the start of a packet's payload, so its signature fails.
fn forge(mut proof: Vec<u8>) -> Vec<u8> {
    let at = proof
        .len()
        .checked_sub(parse(&proof).payload.len())
        .unwrap();
    proof[at] ^= 1;
    proof
}

/// The relay receives `forged` many times on ON; each spends a signature
/// check and fails, which empties the interface's score. Then a new node
/// announces on the same interface at the same moment, and the relay still
/// verifies it.
fn flood_then_announce(line: &mut [kouneli_node::Engine], forged: &[u8]) {
    for _ in 0..FORGED {
        line[1].receive(ON, forged, LATER);
    }
    assert_eq!(line[1].interface_score(ON, LATER), Some(0), "checked");
    let (mut c, _) = node(30, false);
    let c_dest = c.register(&aspect(), LATER);
    for frame in take(&mut c, ON, LATER) {
        line[1].receive(ON, &frame, LATER);
    }
    assert!(line[1].knows_path(&c_dest, LATER));
}

#[test]
fn forged_proofs_passed_back_leave_announce_verification_alone() {
    let (mut line, b_inboxes, to) = three();
    // B proves only what it hands to a stream (D47).
    let _stream = b_inboxes.stream(to, &aspect());
    line[0].set_open_links(false);
    line[2].set_prove_deliveries(true);
    // One packet across the relay, and B's proof of it, forged.
    line[0].send(&to, Priority::Payment, b"m", LATER).unwrap();
    let packet = of_type(take(&mut line[0], ON, LATER), PacketType::Data);
    line[1].receive(BACK, &packet, LATER);
    let forwarded = take(&mut line[1], ON, LATER);
    line[2].receive(BACK, &forwarded[0], LATER);
    let proof = of_type(take(&mut line[2], BACK, LATER), PacketType::Proof);
    flood_then_announce(&mut line, &forge(proof));
}

#[test]
fn forged_link_proofs_relayed_leave_announce_verification_alone() {
    let (mut line, _, to) = three();
    // A link request across the relay, and B's proof of it, forged.
    line[0].send(&to, Priority::Payment, b"m", LATER).unwrap();
    let request = of_type(take(&mut line[0], ON, LATER), PacketType::LinkRequest);
    line[1].receive(BACK, &request, LATER);
    let onward = of_type(take(&mut line[1], ON, LATER), PacketType::LinkRequest);
    line[2].receive(BACK, &onward, LATER);
    let proof = of_type(take(&mut line[2], BACK, LATER), PacketType::Proof);
    flood_then_announce(&mut line, &forge(proof));
}
