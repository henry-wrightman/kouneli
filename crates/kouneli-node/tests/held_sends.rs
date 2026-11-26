//! Held sends (spec §12, ADR 0012): tried at once with a path, else asked
//! for; tried again on the recipient's newer announce once spaced, along a
//! kept announce's own route; settled by any attempt's proof or the link's
//! acknowledgement, or unconfirmed when the hold ends or the node closes,
//! with nothing sent after.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "the pair helpers are shared")]
mod common;

use kouneli_core::Inbound;
use kouneli_link::{DeliveryProof, ProofPacket};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use common::{LINK, NOW, aspect, engine, keys};
use kouneli_core::Backend;
use kouneli_node::{ANNOUNCE_INTERVAL, Engine, NodeBackend};
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{
    Delivery, Destination, InterfaceId, Priority, SendError, SendOptions, SendReceipt,
};
use kouneli_wire::{DestinationType, Packet, PacketType};

const OTHER: InterfaceId = InterfaceId::new(2);
const DAY: Millis = Millis(86_400_000);

fn at(ms: u64) -> Millis {
    NOW.saturating_add(Millis(ms))
}

/// Every frame `from` has waiting at `now`, with its interface.
fn frames(from: &mut Engine, now: Millis) -> Vec<(InterfaceId, Vec<u8>)> {
    std::iter::from_fn(|| from.next_frame(now)).collect()
}

/// Delivers every frame `from` has waiting to `to` at `now`, on `LINK`.
fn pump(from: &mut Engine, to: &mut Engine, now: Millis) -> usize {
    let sent = frames(from, now);
    for (_, bytes) in &sent {
        to.receive(LINK, bytes, now);
    }
    sent.len()
}

fn kind(bytes: &[u8]) -> (PacketType, DestinationType) {
    let packet = Packet::parse(bytes, MTU).unwrap();
    (packet.flags.packet_type, packet.flags.destination_type)
}

/// `a`, and `b` with a destination and a stream on it, announced to `a`
/// only if `announced`.
fn pair(announced: bool) -> (Engine, Engine, Destination, Inbound) {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    let announce = frames(&mut b, NOW);
    if announced {
        a.receive(LINK, &announce[0].1, NOW);
    }
    (a, b, to, stream)
}

fn hold(a: &mut Engine, to: &Destination, hold: Millis, now: Millis) -> SendReceipt {
    a.send_held(to, Priority::Payment, b"m", hold, now).unwrap()
}

/// `b` announces afresh at `now`, and returns the announce.
fn announce(b: &mut Engine, now: Millis) -> Vec<u8> {
    b.tick(now);
    let sent = frames(b, now);
    let (_, bytes) = sent
        .into_iter()
        .find(|(_, bytes)| kind(bytes).0 == PacketType::Announce)
        .unwrap();
    bytes
}

#[test]
fn with_a_path_a_held_send_goes_at_once_opens_no_link_and_its_proof_delivers() {
    let (mut a, mut b, to, stream) = pair(true);
    let receipt = hold(&mut a, &to, DAY, NOW);
    assert_eq!((receipt.delivery(), a.held()), (Delivery::Pending, 1));
    let sent = frames(&mut a, NOW);
    assert_eq!(sent.len(), 1, "no link request");
    assert_eq!(
        kind(&sent[0].1),
        (PacketType::Data, DestinationType::Single)
    );
    b.receive(LINK, &sent[0].1, NOW);
    assert_eq!(stream.try_recv().unwrap().payload.as_ref(), b"m");
    pump(&mut b, &mut a, NOW);
    assert_eq!(
        (receipt.delivery(), a.held(), a.links()),
        (Delivery::Delivered, 0, 0)
    );
}

#[test]
fn without_a_path_it_asks_for_one_and_goes_on_the_answer() {
    let (mut a, mut b, to, stream) = pair(false);
    let receipt = hold(&mut a, &to, DAY, NOW);
    let asked = frames(&mut a, NOW);
    assert_eq!(
        kind(&asked[0].1),
        (PacketType::Data, DestinationType::Plain)
    );
    b.receive(LINK, &asked[0].1, NOW);
    pump(&mut b, &mut a, NOW);
    pump(&mut a, &mut b, NOW);
    assert!(stream.try_recv().is_some());
    pump(&mut b, &mut a, NOW);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
}

#[test]
fn a_held_destination_is_asked_for_every_five_minutes() {
    let (mut a, _b, to, _stream) = pair(true);
    let _receipt = hold(&mut a, &to, DAY, NOW);
    frames(&mut a, NOW);
    assert!(a.next_wake() <= at(300_000));
    a.tick(at(299_999));
    assert!(frames(&mut a, at(299_999)).is_empty());
    a.tick(at(300_000));
    let asked = frames(&mut a, at(300_000));
    assert_eq!(
        kind(&asked[0].1),
        (PacketType::Data, DestinationType::Plain)
    );
}

#[test]
fn a_lost_proof_is_made_good_by_a_spaced_attempt_on_a_newer_announce() {
    let (mut a, mut b, to, stream) = pair(true);
    a.set_proof_wait(Millis(15 * 60_000));
    let first = b.next_frame(NOW);
    assert!(first.is_none(), "b's first announce was taken");
    let receipt = hold(&mut a, &to, DAY, NOW);
    pump(&mut a, &mut b, NOW);
    frames(&mut b, NOW); // The proof is lost.
    // Ten minutes on, b announces again, but the spacing is fifteen.
    let ten = at(ANNOUNCE_INTERVAL.0);
    a.receive(LINK, &announce(&mut b, ten), ten);
    assert!(frames(&mut a, ten).is_empty(), "spaced");
    let twenty = at(2 * ANNOUNCE_INTERVAL.0);
    let newer = announce(&mut b, twenty);
    a.receive(LINK, &newer, twenty);
    pump(&mut a, &mut b, twenty);
    a.receive(LINK, &newer, twenty);
    assert!(frames(&mut a, twenty).is_empty(), "a copy releases nothing");
    pump(&mut b, &mut a, twenty);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    assert_eq!(
        (stream.try_recv().is_some(), stream.try_recv().is_some()),
        (true, true)
    );
}

#[test]
fn a_newer_announce_over_more_hops_takes_the_attempt_its_own_way() {
    let (mut a, mut b, to, _stream) = pair(true);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    frames(&mut a, NOW);
    let receipt = hold(&mut a, &to, DAY, NOW);
    frames(&mut a, NOW); // Lost on the old way.
    let later = at(ANNOUNCE_INTERVAL.0);
    let mut moved = announce(&mut b, later);
    moved[1] = 2; // Heard over two hops, on the other interface.
    a.receive(OTHER, &moved, later);
    let sent = frames(&mut a, later);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, OTHER);
    b.receive(LINK, &sent[0].1, later);
    let proof = frames(&mut b, later);
    a.receive(OTHER, &proof[0].1, later);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    // The path moved with it, so other sends go that way too (D83).
    a.set_open_links(false);
    a.send(&to, Priority::Bulk, b"x", later).unwrap();
    assert_eq!(frames(&mut a, later)[0].0, OTHER);
}

#[test]
fn store_1_a_hold_ends_unconfirmed_and_its_queued_attempt_never_leaves() {
    let (mut a, _b, to, _stream) = pair(true);
    let receipt = hold(&mut a, &to, Millis(1_000), NOW);
    assert_eq!(a.queued(), 1);
    assert!(a.next_wake() <= at(1_000));
    a.tick(at(999));
    assert_eq!(receipt.delivery(), Delivery::Pending);
    a.tick(at(1_000));
    assert_eq!(
        (receipt.delivery(), a.queued(), a.held()),
        (Delivery::Unconfirmed, 0, 0)
    );
}

#[test]
fn store_1_closing_ends_what_is_held_and_refuses_more() {
    for abandon in [Engine::abandon_held, Engine::abandon_receipts] {
        let (mut a, _b, to, _stream) = pair(true);
        let receipt = hold(&mut a, &to, DAY, NOW);
        abandon(&mut a);
        assert_eq!((receipt.delivery(), a.queued()), (Delivery::Unconfirmed, 0));
        let refused = a.send_held(&to, Priority::Payment, b"m", DAY, NOW);
        assert_eq!(refused.err(), Some(SendError::Closed));
    }
}

#[test]
fn an_older_announce_after_a_newer_one_releases_nothing() {
    let (mut a, mut b, to, _stream) = pair(true);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    a.set_proof_wait(Millis(1));
    let _receipt = hold(&mut a, &to, DAY, NOW);
    frames(&mut a, NOW);
    let (ten, twenty) = (at(ANNOUNCE_INTERVAL.0), at(2 * ANNOUNCE_INTERVAL.0));
    let (mut older, mut newer) = (announce(&mut b, ten), announce(&mut b, twenty));
    newer[1] = 2;
    a.receive(OTHER, &newer, twenty);
    assert_eq!(frames(&mut a, twenty).len(), 1, "the newer one releases");
    // The older one, replayed over more hops, is stale: it was made
    // before one already heard.
    older[1] = 3;
    a.receive(OTHER, &older, at(3 * ANNOUNCE_INTERVAL.0));
    assert!(frames(&mut a, at(3 * ANNOUNCE_INTERVAL.0)).is_empty());
}

#[test]
fn on_an_open_link_a_held_message_is_settled_by_its_acknowledgement() {
    let (mut a, mut b, to, stream) = pair(true);
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    for _ in 0..3 {
        pump(&mut a, &mut b, NOW);
        pump(&mut b, &mut a, NOW);
    }
    assert_eq!(a.links(), 1);
    let receipt = hold(&mut a, &to, DAY, NOW);
    let sent = frames(&mut a, NOW);
    assert_eq!(kind(&sent[0].1).1, DestinationType::Link);
    for (_, bytes) in &sent {
        b.receive(LINK, bytes, NOW);
    }
    assert_eq!(receipt.delivery(), Delivery::Pending);
    pump(&mut b, &mut a, NOW);
    assert_eq!((receipt.delivery(), a.held()), (Delivery::Delivered, 0));
    // The stream hands over the higher class first.
    assert_eq!(stream.try_recv().unwrap().payload.as_ref(), b"m");
    assert_eq!(stream.try_recv().unwrap().payload.as_ref(), b"open");
}

#[test]
fn store_1_a_forged_proof_of_a_held_attempt_settles_nothing() {
    let (mut a, mut b, to, _stream) = pair(true);
    let receipt = hold(&mut a, &to, DAY, NOW);
    let sent = frames(&mut a, NOW);
    let packet = Packet::parse(&sent[0].1, MTU).unwrap();
    let explicit = ProofPacket::explicit(&DeliveryProof::for_packet(&keys(10), &packet));
    let mut forged = explicit.packet_bytes();
    forged[2 + 16 + 1 + 31] ^= 1;
    let score = a.interface_score(LINK, NOW).unwrap();
    // Forged without a signature check, so a flood of as many as the
    // interface's proofs budget allows a second leaves it for the real one.
    for _ in 0..100 {
        a.receive(LINK, &forged, NOW);
    }
    assert!(a.interface_score(LINK, NOW).unwrap() < score);
    assert_eq!(receipt.delivery(), Delivery::Pending);
    b.receive(LINK, &sent[0].1, NOW);
    pump(&mut b, &mut a, NOW);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
}

#[test]
fn store_2_a_destination_holds_32_and_its_own_waits_unsent() {
    let (mut a, _b, to, _stream) = pair(true);
    for _ in 0..32 {
        let _ = hold(&mut a, &to, DAY, NOW);
    }
    let full = a.send_held(&to, Priority::Payment, b"m", DAY, NOW);
    assert_eq!(full.err(), Some(SendError::HoldFull));
    frames(&mut a, NOW);
    let own = a.register(&aspect(), NOW);
    frames(&mut a, NOW);
    let receipt = hold(&mut a, &own, Millis(1_000), NOW);
    assert!(frames(&mut a, NOW).is_empty());
    a.tick(at(1_000));
    assert_eq!((receipt.delivery(), a.held()), (Delivery::Unconfirmed, 32));
}

#[test]
fn a_kept_announce_releases_nothing_and_its_copy_elsewhere_still_does() {
    let (mut a, mut b, to, _stream) = pair(true);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    assert!(a.open_interface(InterfaceId::new(4), 10_000_000, false, NOW));
    assert!(a.set_encryption_allowed(InterfaceId::new(4), false));
    let _receipt = hold(&mut a, &to, DAY, NOW);
    frames(&mut a, NOW); // Lost.
    let later = at(ANNOUNCE_INTERVAL.0);
    let newer = announce(&mut b, later);
    a.receive(InterfaceId::new(4), &newer, later);
    assert!(
        frames(&mut a, later).is_empty(),
        "kept: the path stays (D74)"
    );
    a.receive(OTHER, &newer, later);
    assert_eq!(frames(&mut a, later)[0].0, OTHER);
}

#[test]
fn a_moved_recipients_old_link_is_left_and_the_attempt_goes_the_new_way() {
    let (mut a, mut b, to, _stream) = pair(true);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    a.set_proof_wait(Millis(1));
    let _receipt = hold(&mut a, &to, DAY, NOW);
    frames(&mut a, NOW); // Lost.
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    for _ in 0..3 {
        pump(&mut a, &mut b, NOW);
        pump(&mut b, &mut a, NOW);
    }
    assert_eq!(a.links(), 1);
    // b announces afresh as a new interface opens, heard over more hops.
    assert!(b.open_interface(InterfaceId::new(3), 10_000_000, false, at(1_000)));
    let mut moved = frames(&mut b, at(1_000))
        .into_iter()
        .find(|(_, bytes)| kind(bytes).0 == PacketType::Announce)
        .unwrap()
        .1;
    moved[1] = 2;
    a.receive(OTHER, &moved, at(1_000));
    // The path moved (D83): the attempt goes the new way; the link is left.
    let sent = frames(&mut a, at(1_000));
    let sent: Vec<_> = sent.iter().map(|(on, bytes)| (*on, kind(bytes))).collect();
    let single = (PacketType::Data, DestinationType::Single);
    assert_eq!(sent, [(OTHER, single)]);
    assert_eq!(a.links(), 1, "left open, to close once idle (D86)");
}

#[test]
fn the_backend_notifies_only_what_a_held_send_queued_and_close_ends_holds() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let (a, _b, to, _stream) = pair(true);
    let backend = NodeBackend::new(a, || NOW).with_notify(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let own = backend.register(&aspect());
    let options = SendOptions::new().hold(Duration::from_secs(60));
    let payload = || Bytes::from_static(b"m");
    let waits = backend
        .send_held(&own, Priority::Bulk, payload(), &options)
        .unwrap();
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "nothing queued for its own"
    );
    let receipt = backend
        .send_held(&to, Priority::Bulk, payload(), &options)
        .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    backend.close();
    assert_eq!(
        (receipt.delivery(), waits.delivery()),
        (Delivery::Unconfirmed, Delivery::Unconfirmed)
    );
}
