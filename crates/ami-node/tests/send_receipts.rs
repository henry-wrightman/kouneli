//! Delivery status on send receipts (spec §12, decision register D61): a
//! single packet's receipt is delivered by the destination's proof, or
//! unconfirmed once the proof wait runs out; a link message's by the link's
//! acknowledgement, or unconfirmed if the link goes first.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use ami_core::Inbound;
use ami_node::{Engine, PROOF_WAIT};
use ami_route::Millis;
use ami_types::{Delivery, Destination, Priority, SendReceipt};
use common::{LINK, NOW, aspect, engine, pump};

/// `a` and `b`, with `b`'s destination announced to `a` and a stream
/// subscribed to it: a node proves only what it hands to a stream (D47).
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

#[test]
fn proofs_are_awaited_for_ten_seconds_by_default() {
    assert_eq!(PROOF_WAIT, Millis(10_000));
}

#[test]
fn a_single_packets_receipt_is_delivered_by_its_proof() {
    let (mut a, mut b, to, _stream) = pair();
    a.set_open_links(false);
    let receipt = a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    assert_eq!(receipt.delivery(), Delivery::Pending);
    pump(&mut a, &mut b);
    assert_eq!(receipt.delivery(), Delivery::Pending);
    // `b` proves what it receives by default.
    pump(&mut b, &mut a);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
}

#[test]
fn a_single_packets_receipt_is_unconfirmed_when_the_wait_runs_out() {
    let (mut a, mut b, to, _stream) = pair();
    a.set_open_links(false);
    a.set_proof_wait(Millis(2_000));
    b.set_prove_deliveries(false);
    let receipt = a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    a.tick(later(1_999));
    assert_eq!(receipt.delivery(), Delivery::Pending);
    // The engine wakes in time to settle it, with nothing else to do.
    assert!(a.next_wake() <= later(2_000));
    a.tick(later(2_000));
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
}

/// A message sent on the link `a` opened to `to`, and its receipt.
fn on_link(a: &mut Engine, b: &mut Engine, to: &Destination) -> SendReceipt {
    a.send(to, Priority::Bulk, b"open", NOW).unwrap();
    pump(a, b);
    pump(b, a);
    pump(a, b);
    assert_eq!(a.links(), 1);
    a.send(to, Priority::Payment, b"m", NOW).unwrap()
}

#[test]
fn a_link_messages_receipt_is_delivered_by_its_acknowledgement() {
    let (mut a, mut b, to, _stream) = pair();
    let receipt = on_link(&mut a, &mut b, &to);
    assert_eq!(receipt.delivery(), Delivery::Pending);
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
}

#[test]
fn a_link_messages_receipt_is_unconfirmed_when_the_link_goes_first() {
    let (mut a, mut b, to, _stream) = pair();
    let receipt = on_link(&mut a, &mut b, &to);
    a.close_interface(LINK);
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
}

#[test]
fn a_link_message_held_behind_a_gap_is_delivered_only_when_the_gap_fills() {
    let (mut a, mut b, to, _stream) = pair();
    let first = on_link(&mut a, &mut b, &to);
    let (_, _lost) = a.next_frame(NOW).unwrap();
    let second = a.send(&to, Priority::Payment, b"n", NOW).unwrap();
    // The second arrives and is acknowledged, but `b` holds it for the first.
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    assert_eq!(second.delivery(), Delivery::Pending);
    // The first's retry fills the gap; both are delivered.
    let retry_at = a.next_wake();
    a.tick(retry_at);
    let frames: Vec<Vec<u8>> = std::iter::from_fn(|| a.next_frame(retry_at))
        .map(|(_, frame)| frame)
        .collect();
    for frame in &frames {
        b.receive(LINK, frame, retry_at);
    }
    let acks: Vec<Vec<u8>> = std::iter::from_fn(|| b.next_frame(retry_at))
        .map(|(_, frame)| frame)
        .collect();
    for ack in &acks {
        a.receive(LINK, ack, retry_at);
    }
    assert_eq!(first.delivery(), Delivery::Delivered);
    assert_eq!(second.delivery(), Delivery::Delivered);
}

#[test]
fn abandoning_receipts_leaves_them_unconfirmed() {
    let (mut a, mut b, to, _stream) = pair();
    let on_the_link = on_link(&mut a, &mut b, &to);
    a.set_open_links(false);
    let (mut c, _) = engine(20);
    let other = c.register(&aspect(), NOW);
    pump(&mut c, &mut a);
    let single = a.send(&other, Priority::Bulk, b"m", NOW).unwrap();
    assert_eq!(single.delivery(), Delivery::Pending);
    a.abandon_receipts();
    assert_eq!(on_the_link.delivery(), Delivery::Unconfirmed);
    assert_eq!(single.delivery(), Delivery::Unconfirmed);
}
