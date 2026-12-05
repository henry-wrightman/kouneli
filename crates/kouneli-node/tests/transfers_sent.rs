//! Sending chunked transfers (decision register D137): over the link this
//! node opens to the destination, one at a time per destination, within the
//! receiver's limits mirrored, and refused on low-bandwidth interfaces
//! unless necessary. The receipt settles on the receiver's answer.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, keys, pump};
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_link::{LinkEvent, LinkId, LinkTable};
use kouneli_node::Engine;
use kouneli_route::{Millis, RouterConfig};
use kouneli_transfer::{Frame, STALL_US};
use kouneli_types::limits::{MTU, TRANSFER_PAYLOAD_MAX};
use kouneli_types::{Delivery, Destination, Priority, SendError, Urgency};
use kouneli_wire::{Packet, PacketType};

/// Frames back and forth until neither engine has one.
fn settle(a: &mut Engine, b: &mut Engine) {
    while pump(a, b) > 0 || pump(b, a) > 0 {}
}

/// A sender `a` that has heard `b`'s destination, and `b`'s stream.
fn pair() -> (Engine, Engine, Destination, kouneli_core::Inbound) {
    let (a, _) = engine(1);
    let (mut b, inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    let mut a = a;
    pump(&mut b, &mut a);
    (a, b, to, stream)
}

fn micros(now: Millis) -> u64 {
    now.0.checked_mul(1_000).unwrap()
}

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect()
}

#[test]
fn a_transfer_opens_a_link_and_arrives_whole_in_its_class() {
    let (mut a, mut b, to, stream) = pair();
    let payload = bytes(20_000);
    let receipt = a
        .send_transfer(&to, Priority::Consensus, &payload, Urgency::Normal, NOW)
        .unwrap();
    assert_eq!(receipt.delivery(), Delivery::Pending);
    settle(&mut a, &mut b);
    let got = stream.try_recv().unwrap();
    assert_eq!(got.class, Priority::Consensus);
    assert_eq!(got.payload.as_ref(), payload.as_slice());
    assert!(stream.is_empty());
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    assert_eq!(a.transfers_sending(), 0);
}

#[test]
fn transfers_to_one_destination_arrive_in_the_order_sent() {
    let (mut a, mut b, to, stream) = pair();
    let receipts: Vec<_> = (1..=3)
        .map(|len: usize| {
            a.send_transfer(
                &to,
                Priority::Bulk,
                &bytes(len.checked_mul(1_000).unwrap()),
                Urgency::Normal,
                NOW,
            )
            .unwrap()
        })
        .collect();
    settle(&mut a, &mut b);
    let lens: Vec<usize> = std::iter::from_fn(|| stream.try_recv())
        .map(|m| m.payload.len())
        .collect();
    assert_eq!(lens, [1_000, 2_000, 3_000]);
    assert!(receipts.iter().all(|r| r.delivery() == Delivery::Delivered));
}

#[test]
fn a_destination_holds_four_transfers_at_most() {
    let (mut a, _b, to, _stream) = pair();
    for _ in 0..4 {
        a.send_transfer(&to, Priority::Bulk, &[1], Urgency::Normal, NOW)
            .unwrap();
    }
    assert_eq!(
        a.send_transfer(&to, Priority::Payment, &[1], Urgency::Normal, NOW)
            .err(),
        Some(SendError::QueueFull {
            class: Priority::Payment
        })
    );
}

#[test]
fn a_transfer_above_the_limit_is_too_large() {
    let (mut a, _b, to, _stream) = pair();
    let payload = vec![0; TRANSFER_PAYLOAD_MAX.checked_add(1).unwrap()];
    assert_eq!(
        a.send_transfer(&to, Priority::Bulk, &payload, Urgency::Normal, NOW)
            .err(),
        Some(SendError::PayloadTooLarge {
            max: TRANSFER_PAYLOAD_MAX
        })
    );
}

#[test]
fn without_links_or_a_path_nothing_is_sent() {
    let (mut a, _b, to, _stream) = pair();
    let stranger = Destination::from_bytes([9; 16]);
    assert_eq!(
        a.send_transfer(&stranger, Priority::Bulk, &[1], Urgency::Normal, NOW)
            .err(),
        Some(SendError::NoPath)
    );
    a.set_open_links(false);
    assert_eq!(
        a.send_transfer(&to, Priority::Bulk, &[1], Urgency::Normal, NOW)
            .err(),
        Some(SendError::NotPermitted)
    );
    assert_eq!(a.transfers_sending(), 0);
}

/// Two engines over an interface of `bitrate_bps`.
fn slow_pair(bitrate_bps: u64) -> (Engine, Engine, Destination, kouneli_core::Inbound) {
    let make = |seed| {
        let inboxes = Inboxes::new(InboundConfig::default());
        let mut engine = Engine::new(keys(seed), RouterConfig::default(), inboxes.clone()).unwrap();
        assert!(engine.open_interface(LINK, bitrate_bps, false, NOW));
        (engine, inboxes)
    };
    let (mut a, _) = make(1);
    let (mut b, inboxes) = make(10);
    let to = b.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    (a, b, to, stream)
}

#[test]
fn a_low_bandwidth_interface_carries_only_necessary_transfers() {
    let (mut a, mut b, to, stream) = slow_pair(999_999);
    assert_eq!(
        a.send_transfer(&to, Priority::Bulk, &[1; 500], Urgency::Normal, NOW)
            .err(),
        Some(SendError::NotPermitted)
    );
    let receipt = a
        .send_transfer(&to, Priority::Bulk, &[1; 500], Urgency::Necessary, NOW)
        .unwrap();
    settle(&mut a, &mut b);
    assert_eq!(stream.try_recv().unwrap().payload.len(), 500);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    let (mut a, _b, to, _stream) = slow_pair(1_000_000);
    a.send_transfer(&to, Priority::Bulk, &[1], Urgency::Normal, NOW)
        .unwrap();
}

#[test]
fn stopping_the_node_leaves_transfers_unconfirmed() {
    let (mut a, _b, to, _stream) = pair();
    let receipt = a
        .send_transfer(&to, Priority::Bulk, &[1], Urgency::Normal, NOW)
        .unwrap();
    a.abandon_receipts();
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert_eq!(a.transfers_sending(), 0);
}

/// `b`'s destination answered by hand: it accepts `a`'s link and returns
/// the transfer frames it receives, answering only as a test says.
struct Responder {
    table: LinkTable,
    to: Destination,
    id: Option<LinkId>,
}

impl Responder {
    fn new(to: Destination) -> Self {
        Self {
            table: LinkTable::new(4),
            to,
            id: None,
        }
    }

    /// Takes `a`'s frames at `now`, answering the link's own packets, and
    /// returns the messages that arrived.
    fn hear(&mut self, a: &mut Engine, now: Millis) -> Vec<Vec<u8>> {
        let us = micros(now);
        let mut messages = Vec::new();
        while let Some((_, bytes)) = a.next_frame(now) {
            let packet = Packet::parse(&bytes, MTU).unwrap();
            let output = if packet.flags.packet_type == PacketType::LinkRequest {
                self.id = Some(LinkId::of_request(&packet));
                self.table.accept_request(&keys(10), self.to, &packet, us)
            } else {
                self.table.handle(&packet, us)
            };
            let Ok(output) = output else { continue };
            for reply in output.send {
                a.receive(LINK, &reply.packet().encode(MTU).unwrap(), now);
            }
            for event in output.events {
                if let LinkEvent::Messages(_, got) = event {
                    messages.extend(got);
                }
            }
        }
        messages
    }

    fn answer(&mut self, a: &mut Engine, frame: &Frame<'_>, now: Millis) {
        let id = self.id.unwrap();
        let bytes = frame.encode().unwrap();
        let packet = self.table.send(id, &bytes, micros(now)).unwrap();
        a.receive(LINK, &packet.packet().encode(MTU).unwrap(), now);
    }
}

/// A sender that has heard `b`'s destination, and a responder for it in
/// `b`'s place.
fn answered_by_hand() -> (Engine, Destination, Responder) {
    let (a, _b, to, _stream) = pair();
    (a, to, Responder::new(to))
}

/// Sends frames both ways until `a` has nothing more, and returns what the
/// responder received.
fn run(a: &mut Engine, responder: &mut Responder, now: Millis) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    loop {
        let got = responder.hear(a, now);
        if got.is_empty() && a.queued() == 0 {
            return all;
        }
        all.extend(got);
    }
}

fn kind(frame: &[u8]) -> u8 {
    frame[0]
}

#[test]
fn a_refusal_leaves_the_receipt_unconfirmed_and_the_next_transfer_starts() {
    let (mut a, to, mut responder) = answered_by_hand();
    let first = a
        .send_transfer(&to, Priority::Bulk, &[1; 100], Urgency::Normal, NOW)
        .unwrap();
    let second = a
        .send_transfer(&to, Priority::Bulk, &[2; 100], Urgency::Normal, NOW)
        .unwrap();
    let got = run(&mut a, &mut responder, NOW);
    let starts: Vec<u32> = got
        .iter()
        .filter_map(|f| match Frame::parse(f) {
            Ok(Frame::Start { id, .. }) => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 1, "the second waits for the first");
    responder.answer(&mut a, &Frame::Refuse { id: starts[0] }, NOW);
    assert_eq!(first.delivery(), Delivery::Unconfirmed);
    let got = run(&mut a, &mut responder, NOW);
    assert!(got.iter().any(|f| kind(f) == 1), "the second starts");
    assert_eq!(second.delivery(), Delivery::Pending);
}

#[test]
fn an_answer_for_another_transfer_settles_nothing() {
    let (mut a, to, mut responder) = answered_by_hand();
    let receipt = a
        .send_transfer(&to, Priority::Bulk, &[1; 100], Urgency::Normal, NOW)
        .unwrap();
    run(&mut a, &mut responder, NOW);
    responder.answer(&mut a, &Frame::Received { id: 999 }, NOW);
    responder.answer(&mut a, &Frame::Refuse { id: 999 }, NOW);
    assert_eq!(receipt.delivery(), Delivery::Pending);
}

#[test]
fn with_no_answer_the_receipt_ends_unconfirmed() {
    let (mut a, to, mut responder) = answered_by_hand();
    let receipt = a
        .send_transfer(&to, Priority::Bulk, &[1; 100], Urgency::Normal, NOW)
        .unwrap();
    run(&mut a, &mut responder, NOW);
    assert_eq!(receipt.delivery(), Delivery::Pending);
    let quiet = Millis(NOW.0.checked_add(STALL_US / 1_000).unwrap());
    assert!(a.next_wake() <= quiet);
    a.tick(quiet);
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert_eq!(a.transfers_sending(), 0);
}

#[test]
fn a_link_that_closes_leaves_its_transfer_unconfirmed() {
    let (mut a, to, mut responder) = answered_by_hand();
    let receipt = a
        .send_transfer(&to, Priority::Bulk, &[1; 100], Urgency::Normal, NOW)
        .unwrap();
    run(&mut a, &mut responder, NOW);
    let close = responder
        .table
        .close(responder.id.unwrap())
        .unwrap()
        .unwrap();
    a.receive(LINK, &close.packet().encode(MTU).unwrap(), NOW);
    a.tick(NOW);
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
}

/// `a` with its link to the responder open.
fn opened() -> (Engine, Destination, Responder) {
    let (mut a, to, mut responder) = answered_by_hand();
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    run(&mut a, &mut responder, NOW);
    assert_eq!(a.links(), 1);
    (a, to, responder)
}

/// The size of the first frame `a` sends. A transfer's frames here are
/// under 200 bytes, its messages over 300, and the receiver delivers link
/// messages only in order, so size tells them apart.
fn first_out(a: &mut Engine) -> usize {
    a.next_frame(NOW).unwrap().1.len()
}

#[test]
fn a_transfers_frames_go_in_its_class() {
    let (mut a, to, _responder) = opened();
    a.send(&to, Priority::Bulk, &[0; 300], NOW).unwrap();
    a.send_transfer(&to, Priority::Consensus, &[1; 10], Urgency::Normal, NOW)
        .unwrap();
    assert!(first_out(&mut a) < 200, "the transfer's start goes first");
    let (mut a, to, _responder) = opened();
    a.send_transfer(&to, Priority::Bulk, &[1; 10], Urgency::Normal, NOW)
        .unwrap();
    a.send(&to, Priority::Payment, &[0; 300], NOW).unwrap();
    assert!(first_out(&mut a) > 300, "the payment goes first");
}
