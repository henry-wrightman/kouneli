//! What a sender learns when the recipient's stream drops its message as it
//! arrives (decision register D138): single packets, group packets and
//! transfers aren't reported delivered, and a held message is tried again.
//! A message over a link still is, as its link acknowledges it first.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;
#[expect(dead_code, reason = "the bus's helpers are shared")]
mod group_bus;

use common::{LINK, NOW, aspect, engine, keys, pump};
use group_bus::{Bus, GROUP, READY, receipts};
use kouneli_core::{Inbound, InboundConfig, Inboxes};
use kouneli_node::{ANNOUNCE_INTERVAL, Engine, PROOF_WAIT};
use kouneli_route::{Millis, RouterConfig};
use kouneli_types::{Delivery, Destination, Priority, Urgency};

const DAY: Millis = Millis(86_400_000);

/// A sender `a` that has heard `b`, and `b`'s stream, limited by `config`.
struct Pair {
    a: Engine,
    b: Engine,
    to: Destination,
    inboxes: Inboxes,
    stream: Inbound,
}

impl Pair {
    fn new(config: InboundConfig) -> Self {
        let (mut a, _) = engine(1);
        let inboxes = Inboxes::new(config);
        let mut b = Engine::new(keys(10), RouterConfig::default(), inboxes.clone()).unwrap();
        assert!(b.open_interface(LINK, 10_000_000, false, NOW));
        let to = b.register(&aspect(), NOW);
        let stream = inboxes.stream(to, &aspect());
        pump(&mut b, &mut a);
        Self {
            a,
            b,
            to,
            inboxes,
            stream,
        }
    }

    /// Puts `len` bytes in `b`'s stream, in a class nothing displaces.
    fn fill(&self, len: usize) {
        let filler = vec![0; len];
        assert!(
            self.inboxes
                .deliver(&self.to, None, Priority::Control, &filler)
        );
    }

    /// Frames back and forth at `now` until neither has one.
    fn settle(&mut self, now: Millis) {
        loop {
            let mut moved = false;
            for (from, to) in [(0, 1), (1, 0)] {
                let nodes = [&mut self.a, &mut self.b];
                while let Some((_, bytes)) = nodes[from].next_frame(now) {
                    nodes[to].receive(LINK, &bytes, now);
                    moved = true;
                }
            }
            if !moved {
                return;
            }
        }
    }
}

fn after(wait: Millis) -> Millis {
    NOW.saturating_add(wait).saturating_add(Millis(1))
}

#[test]
fn a_dropped_single_packets_receipt_ends_unconfirmed() {
    let mut pair = Pair::new(InboundConfig::new(1, 1_024));
    pair.a.set_open_links(false);
    pair.fill(4);
    let receipt = pair.a.send(&pair.to, Priority::Bulk, b"m", NOW).unwrap();
    pair.settle(NOW);
    assert_eq!((pair.stream.dropped(), pair.a.deliveries_proven()), (1, 0));
    assert_eq!(receipt.delivery(), Delivery::Pending);
    pair.a.tick(after(PROOF_WAIT));
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
}

#[test]
fn a_held_message_dropped_by_a_full_stream_is_tried_again() {
    let mut pair = Pair::new(InboundConfig::new(1, 1_024));
    pair.fill(4);
    let receipt = pair
        .a
        .send_held(&pair.to, Priority::Bulk, b"m", DAY, NOW)
        .unwrap();
    pair.settle(NOW);
    assert_eq!(pair.stream.dropped(), 1);
    assert_eq!((receipt.delivery(), pair.a.held()), (Delivery::Pending, 1));
    assert!(pair.stream.try_recv().is_some(), "the application reads");
    let later = after(ANNOUNCE_INTERVAL);
    pair.b.tick(later);
    pair.settle(later);
    assert_eq!(
        (receipt.delivery(), pair.a.held()),
        (Delivery::Delivered, 0)
    );
    assert_eq!(pair.stream.try_recv().unwrap().payload.as_ref(), b"m");
}

#[test]
fn a_transfer_with_no_room_in_bytes_ends_unconfirmed_and_the_next_arrives() {
    let mut pair = Pair::new(InboundConfig::new(8, 1_000));
    pair.fill(600);
    let send = |pair: &mut Pair| {
        let receipt = pair
            .a
            .send_transfer(&pair.to, Priority::Sync, &[7; 900], Urgency::Normal, NOW)
            .unwrap();
        pair.settle(NOW);
        receipt.delivery()
    };
    assert_eq!(send(&mut pair), Delivery::Unconfirmed);
    assert_eq!((pair.stream.len(), pair.stream.dropped()), (1, 1));
    assert!(pair.stream.try_recv().is_some(), "the application reads");
    assert_eq!(send(&mut pair), Delivery::Delivered);
    assert_eq!(pair.stream.try_recv().unwrap().payload.len(), 900);
}

/// D138's stated limit: the link acknowledges before the stream is asked.
#[test]
fn a_link_message_dropped_by_a_full_stream_still_reads_delivered() {
    let mut pair = Pair::new(InboundConfig::new(1, 1_024));
    pair.a.send(&pair.to, Priority::Bulk, b"open", NOW).unwrap();
    pair.settle(NOW);
    assert_eq!(pair.a.links(), 1);
    assert!(pair.stream.try_recv().is_some());
    pair.fill(4);
    let receipt = pair.a.send(&pair.to, Priority::Bulk, b"m", NOW).unwrap();
    pair.settle(NOW);
    assert_eq!((pair.stream.len(), pair.stream.dropped()), (1, 1));
    assert_eq!(receipt.delivery(), Delivery::Delivered);
}

/// Node 2 hears the group packet, but has no stream to take it.
#[test]
fn a_group_member_that_drops_the_packet_is_missed_copied_and_unconfirmed() {
    let mut bus = Bus::new();
    drop(bus.streams.pop());
    let receipts = receipts(bus.send(READY).unwrap());
    let state = |d: &Destination| receipts.iter().find(|(m, _)| m == d).unwrap().1.delivery();
    bus.step(READY.0, READY.0 + 2_000, &|_, _| false);
    assert_eq!(state(&bus.own(1)), Delivery::Delivered);
    assert_eq!(state(&bus.own(2)), Delivery::Pending);
    let deadline = Millis(READY.0 + 10_000);
    bus.nodes[0].tick(deadline);
    bus.settle(deadline);
    let expected = bus.nodes[0].group_expected(&GROUP, deadline);
    assert!(!expected.contains(&bus.own(2)), "missed");
    assert_eq!(state(&bus.own(2)), Delivery::Pending, "its copy is out");
    let ended = deadline
        .saturating_add(PROOF_WAIT)
        .saturating_add(Millis(1));
    bus.nodes[0].tick(ended);
    assert_eq!(state(&bus.own(2)), Delivery::Unconfirmed);
}
