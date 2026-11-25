//! Interfaces that refuse encryption (spec §7, invariant CRYPTO-1, decision
//! register D65): on an interface configured for amateur use, the node sends
//! nothing encrypted. Its own sends there are refused as not permitted,
//! before a link or a single packet is tried, and frames it would pass on
//! for others are dropped and counted. Announces still go out.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "the line helpers are shared")]
mod chain;
mod common;

use kouneli_core::Inbound;
use kouneli_node::Engine;
use kouneli_route::Millis;
use kouneli_types::{Destination, InterfaceId, Priority, SendError};
use kouneli_wire::{NameHash, Packet, PacketType, RANDOM_HASH_LEN, sign_announce};
use common::{LINK, NOW, aspect, engine, pump};

/// A and B, with B's destination announced to A and subscribed.
fn pair() -> (Engine, Engine, Destination, Inbound) {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    (a, b, to, stream)
}

fn later(ms: u64) -> Millis {
    Millis(NOW.0.checked_add(ms).unwrap())
}

fn kind(bytes: &[u8]) -> PacketType {
    Packet::parse(bytes, 500).unwrap().flags.packet_type
}

#[test]
fn crypto_1_the_nodes_own_sends_are_not_permitted_on_a_plain_interface() {
    let (mut a, _b, to, _stream) = pair();
    assert!(a.encryption_allowed(LINK));
    assert!(a.set_encryption_allowed(LINK, false));
    assert!(!a.encryption_allowed(LINK));
    assert_eq!(
        a.send(&to, Priority::Payment, b"m", NOW).err(),
        Some(SendError::NotPermitted)
    );
    // Nothing was queued, and no link was started.
    assert!(a.next_frame(NOW).is_none());
    assert_eq!(a.links(), 0);
    // Announces still go out.
    a.register(&aspect(), NOW);
    let (_, frame) = a.next_frame(NOW).unwrap();
    assert_eq!(kind(&frame), PacketType::Announce);
    // Allowed again, the same send goes.
    assert!(a.set_encryption_allowed(LINK, true));
    assert!(a.send(&to, Priority::Payment, b"m", NOW).is_ok());
}

#[test]
fn crypto_1_an_open_link_stops_carrying_messages_once_its_interface_refuses() {
    let (mut a, mut b, to, _stream) = pair();
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    assert_eq!(a.links(), 1);
    // A message waits on the link when the interface starts refusing: it
    // is dropped from the queue, and so are the link's retries of it.
    a.send(&to, Priority::Payment, b"m", NOW).unwrap();
    assert!(a.set_encryption_allowed(LINK, false));
    assert_eq!(a.encrypted_refused(), 1);
    assert_eq!(
        a.send(&to, Priority::Payment, b"m", NOW).err(),
        Some(SendError::NotPermitted)
    );
    a.tick(later(30_000));
    let queued: Vec<_> = std::iter::from_fn(|| a.next_frame(later(30_000))).collect();
    assert!(
        queued
            .iter()
            .all(|(_, bytes)| kind(bytes) == PacketType::Announce)
    );
    assert!(a.encrypted_refused() > 1, "a retry was refused");
}

#[test]
fn crypto_1_a_relay_drops_encrypted_packets_for_a_plain_interface() {
    let (mut line, _b_inboxes, to) = chain::three();
    line[0].set_open_links(false);
    assert!(line[1].set_encryption_allowed(chain::ON, false));
    line[0]
        .send(&to, Priority::Payment, b"m", chain::LATER)
        .unwrap();
    for frame in chain::take(&mut line[0], chain::ON, chain::LATER) {
        line[1].receive(chain::BACK, &frame, chain::LATER);
    }
    let onward = chain::take(&mut line[1], chain::ON, chain::LATER);
    assert!(
        onward
            .iter()
            .all(|bytes| kind(bytes) == PacketType::Announce)
    );
    assert_eq!(line[1].encrypted_refused(), 1);
}

#[test]
fn closing_an_interface_forgets_that_it_refused_encryption() {
    let (mut a, _) = engine(1);
    assert!(a.set_encryption_allowed(LINK, false));
    a.close_interface(LINK);
    assert!(a.open_interface(LINK, 10_000_000, false, NOW));
    assert!(a.encryption_allowed(LINK));
    // An interface that isn't open can't be marked.
    a.close_interface(LINK);
    assert!(!a.set_encryption_allowed(LINK, false), "not open");
    assert!(a.open_interface(LINK, 10_000_000, false, NOW));
    assert!(a.encryption_allowed(LINK));
}

/// An announce for `seed`'s identity under the test aspect, with a ratchet
/// key if `ratchet`, emitted at Unix second 2.
fn announce(seed: u8, ratchet: bool) -> Vec<u8> {
    let mut random = [0; RANDOM_HASH_LEN];
    random[RANDOM_HASH_LEN - 1] = 2;
    let key = [5; 32];
    let signed = sign_announce(
        &common::keys(seed),
        &NameHash::of(&aspect()),
        &random,
        ratchet.then_some(&key),
        b"",
    )
    .unwrap();
    signed.packet().encode(500).unwrap()
}

#[test]
fn crypto_1_a_relay_passes_no_ratchet_announce_to_a_plain_interface() {
    let (mut line, _b_inboxes, _to) = chain::three();
    assert!(line[1].set_encryption_allowed(chain::ON, false));
    let relayed = |line: &mut [Engine], bytes: &[u8]| {
        line[1].receive(chain::BACK, bytes, chain::LATER);
        let later = Millis(chain::LATER.0 + 10_000);
        line[1].tick(later);
        chain::take(&mut line[1], chain::ON, later)
    };
    // Without a ratchet, it goes on as usual.
    assert_eq!(relayed(&mut line, &announce(40, false)).len(), 1);
    assert_eq!(line[1].encrypted_refused(), 0);
    // With one, it doesn't, and is counted.
    assert!(relayed(&mut line, &announce(41, true)).is_empty());
    assert_eq!(line[1].encrypted_refused(), 1);
}

#[test]
fn crypto_1_no_link_is_answered_and_no_delivery_proved_on_a_plain_interface() {
    let (mut a, mut b, to, _stream) = pair();
    // B proves what it receives by default, and answers link requests.
    assert!(b.set_encryption_allowed(LINK, false));
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    // The packet is delivered, but nothing goes back: no link was set up,
    // and the proof wasn't signed.
    assert_eq!(b.links(), 0);
    let back: Vec<_> = std::iter::from_fn(|| b.next_frame(NOW)).collect();
    assert!(
        back.iter()
            .all(|(_, bytes)| kind(bytes) == PacketType::Announce)
    );
    assert_eq!(b.encrypted_refused(), 2);
}

#[test]
fn a_proof_for_a_plain_interface_costs_no_signature_check() {
    let (mut line, b_inboxes, to) = chain::three();
    // B proves only what it hands to a stream (D47).
    let _stream = b_inboxes.stream(to, &aspect());
    line[0].set_open_links(false);
    line[2].set_prove_deliveries(true);
    // A packet from BACK crosses the relay; its proof would go back there.
    line[0]
        .send(&to, Priority::Payment, b"m", chain::LATER)
        .unwrap();
    for frame in chain::take(&mut line[0], chain::ON, chain::LATER) {
        line[1].receive(chain::BACK, &frame, chain::LATER);
    }
    for frame in chain::take(&mut line[1], chain::ON, chain::LATER) {
        line[2].receive(chain::BACK, &frame, chain::LATER);
    }
    let mut forged = chain::take(&mut line[2], chain::BACK, chain::LATER)
        .into_iter()
        .find(|bytes| kind(bytes) == PacketType::Proof)
        .unwrap();
    let last = forged.len().checked_sub(1).unwrap();
    forged[last] ^= 1;
    assert!(line[1].set_encryption_allowed(chain::BACK, false));
    let score = line[1].interface_score(chain::ON, chain::LATER);
    line[1].receive(chain::ON, &forged, chain::LATER);
    // Checked, it would fail and lower ON's score; it wasn't checked.
    assert_eq!(line[1].interface_score(chain::ON, chain::LATER), score);
    assert_eq!(line[1].encrypted_refused(), 1);
}

#[test]
fn a_path_heard_on_a_plain_interface_moves_when_the_announce_arrives_on_another() {
    let plain = InterfaceId::new(2);
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    assert!(a.open_interface(plain, 10_000_000, false, NOW));
    assert!(a.set_encryption_allowed(plain, false));
    let to = b.register(&aspect(), NOW);
    let _stream = b_inboxes.stream(to, &aspect());
    let (_, announce) = b.next_frame(NOW).unwrap();
    a.receive(plain, &announce, NOW);
    assert_eq!(
        a.send(&to, Priority::Payment, b"m", NOW).err(),
        Some(SendError::NotPermitted)
    );
    a.receive(LINK, &announce, NOW);
    assert!(a.send(&to, Priority::Payment, b"m", NOW).is_ok());
    let frames: Vec<InterfaceId> = std::iter::from_fn(|| a.next_frame(NOW))
        .map(|(on, _)| on)
        .collect();
    assert!(frames.contains(&LINK) && !frames.is_empty());
}
