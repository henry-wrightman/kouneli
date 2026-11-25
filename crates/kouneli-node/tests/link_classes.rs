//! Link packets' classes (decision register D31, D60): acknowledgements stay
//! in `control`, so a link stays alive whatever this node is busy sending.
//! A retry goes in the highest class of the messages waiting on it, so a
//! bulk retry doesn't jump ahead of a payment, but one that a payment waits
//! behind goes in `payment`.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use kouneli_node::Engine;
use kouneli_types::{Destination, Priority};
use kouneli_wire::{DestinationType, Packet, PacketType};
use bytes::Bytes;
use common::{LINK, NOW, aspect, engine, pump};

fn kind(bytes: &[u8]) -> (PacketType, DestinationType) {
    let packet = Packet::parse(bytes, 500).unwrap();
    (packet.flags.packet_type, packet.flags.destination_type)
}

/// Two nodes that have heard each other's announce, with a link from `a`
/// to `b` open. Returns their destinations.
fn linked(a: &mut Engine, b: &mut Engine) -> (Destination, Destination) {
    let a_dest = a.register(&aspect(), NOW);
    let b_dest = b.register(&aspect(), NOW);
    pump(a, b);
    pump(b, a);
    a.send(&b_dest, Priority::Bulk, b"hello", NOW).unwrap();
    pump(a, b);
    pump(b, a);
    pump(a, b);
    assert_eq!(a.links(), 1);
    (a_dest, b_dest)
}

#[test]
fn an_acknowledgement_goes_ahead_of_the_receivers_own_payments() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let (a_dest, b_dest) = linked(&mut a, &mut b);
    b.set_open_links(false);
    b.send(&a_dest, Priority::Payment, b"pay", NOW).unwrap();
    a.send(&b_dest, Priority::Bulk, b"m", NOW).unwrap();
    let (_, message) = a.next_frame(NOW).unwrap();
    b.receive(LINK, &message, NOW);
    let (_, first) = b.next_frame(NOW).unwrap();
    assert_eq!(kind(&first), (PacketType::Proof, DestinationType::Link));
}

/// What `b`'s stream holds now.
fn drain(stream: &kouneli_core::Inbound) -> Vec<Bytes> {
    std::iter::from_fn(|| stream.try_recv())
        .map(|message| message.payload)
        .collect()
}

#[test]
fn a_bulk_retry_waits_behind_a_later_payment() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let (_, b_dest) = linked(&mut a, &mut b);
    let stream = b_inboxes.stream(b_dest, &aspect());
    drain(&stream);
    a.send(&b_dest, Priority::Bulk, b"m", NOW).unwrap();
    let _lost = a.next_frame(NOW).unwrap();
    let retry_at = a.next_wake();
    a.tick(retry_at);
    a.send(&b_dest, Priority::Payment, b"pay", retry_at)
        .unwrap();
    // Nothing waits on the bulk retry but its own message, so the payment
    // leaves first; `b` holds it until the retry fills the gap.
    let (_, first) = a.next_frame(retry_at).unwrap();
    b.receive(LINK, &first, retry_at);
    assert!(drain(&stream).is_empty());
}

#[test]
fn a_retry_a_payment_waits_on_goes_ahead_of_bulk() {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let (_, b_dest) = linked(&mut a, &mut b);
    let stream = b_inboxes.stream(b_dest, &aspect());
    drain(&stream);
    a.send(&b_dest, Priority::Bulk, b"m", NOW).unwrap();
    a.send(&b_dest, Priority::Payment, b"pay", NOW).unwrap();
    // The payment arrives and the bulk message before it is lost, so `b`
    // holds the payment until the bulk message comes.
    let (_, pay) = a.next_frame(NOW).unwrap();
    b.receive(LINK, &pay, NOW);
    // Its acknowledgement comes back, so `a` no longer holds the payment.
    pump(&mut b, &mut a);
    let _lost = a.next_frame(NOW).unwrap();
    a.send(&b_dest, Priority::Bulk, b"later", NOW).unwrap();
    let retry_at = a.next_wake();
    a.tick(retry_at);
    // The bulk message's retry carries the payment's class, so it leaves
    // ahead of the later bulk message queued before it.
    let (_, first) = a.next_frame(retry_at).unwrap();
    b.receive(LINK, &first, retry_at);
    let got = drain(&stream);
    assert!(got.contains(&Bytes::from_static(b"m")), "{got:?}");
}
