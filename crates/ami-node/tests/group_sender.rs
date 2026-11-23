//! Group packets as a sender sends them (ADR 0016 decisions 4 to 6): one
//! packet to the members expected on a LoRa interface, silence until the
//! deadline, receipts settled by proofs, and a copy to each expected member
//! that misses it. Three engines share one interface, as on a LoRa channel.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "the pair helpers are shared")]
mod common;
mod group_bus;

use ami_node::Capabilities;
use ami_route::Millis;
use ami_types::{Delivery, Destination, Priority, SendReceipt};
use common::LINK;
use group_bus::{Bus, GROUP, READY, hear, is_group_packet, receipts};

#[test]
fn one_packet_reaches_both_members_whose_proofs_settle_their_receipts() {
    let mut bus = Bus::new();
    assert_eq!(bus.nodes[0].group_expected(&GROUP, READY).len(), 2);
    let results = bus.send(READY).unwrap();
    assert_eq!(results.len(), 2);
    let receipts = receipts(results);
    assert!(
        receipts
            .iter()
            .all(|(_, r)| r.delivery() == Delivery::Pending)
    );
    let frames: Vec<_> = std::iter::from_fn(|| bus.nodes[0].next_frame(READY)).collect();
    let group_packets = frames.iter().filter(|(_, b)| is_group_packet(b)).count();
    assert_eq!(group_packets, 1, "one transmission for both members");
    for (_, bytes) in &frames {
        for node in &mut bus.nodes[1..] {
            node.receive(LINK, bytes, READY);
        }
    }
    bus.step(READY.0, READY.0 + 2_000, &|_, _| false);
    assert!(
        receipts
            .iter()
            .all(|(_, r)| r.delivery() == Delivery::Delivered)
    );
}

#[test]
fn the_sender_is_silent_until_the_deadline_then_copies_go_to_whoever_missed() {
    let mut bus = Bus::new();
    let receipts = receipts(bus.send(READY).unwrap());
    let frames: Vec<_> = std::iter::from_fn(|| bus.nodes[0].next_frame(READY)).collect();
    assert_eq!(frames.len(), 1);
    for node in &mut bus.nodes[1..] {
        node.receive(LINK, &frames[0].1, READY);
    }
    // Silent: a send queued now waits for the deadline.
    let other = bus.own(1);
    let _ = bus.nodes[0].send(&other, Priority::Consensus, b"later", READY);
    let soon = Millis(READY.0 + 10);
    assert!(bus.nodes[0].next_frame(soon).is_none(), "silent");
    assert!(
        bus.nodes[0].next_wake().0 < READY.0 + 10_000,
        "woken by the deadline"
    );
    // Only node 1 proves: node 2's frames go nowhere.
    for t in (READY.0..=READY.0 + 2_000).step_by(10) {
        let t = Millis(t);
        hear(&mut bus.nodes, 1, t, &|_, _| false);
        while bus.nodes[2].next_frame(t).is_some() {}
    }
    let state = |d: &Destination| receipts.iter().find(|(m, _)| m == d).unwrap().1.delivery();
    assert_eq!(state(&bus.own(1)), Delivery::Delivered);
    assert_eq!(state(&bus.own(2)), Delivery::Pending);
    // Past the deadline, node 2 gets a copy, whose proof settles its receipt.
    let after = Millis(READY.0 + 10_000);
    bus.nodes[0].tick(after);
    bus.settle(after);
    assert_eq!(state(&bus.own(2)), Delivery::Delivered);
    let got = std::iter::from_fn(|| bus.streams[2].try_recv()).count();
    assert_eq!(got, 2, "the group packet, then its copy");
    let expected = bus.nodes[0].group_expected(&GROUP, after);
    assert!(
        !expected.contains(&bus.own(2)),
        "missed: not expected until it accepts again"
    );
}

#[test]
fn without_two_expected_members_or_groups_the_send_is_left_to_copies() {
    let mut bus = Bus::new();
    // Only one member to send to: nothing to save.
    let one = [bus.own(1)];
    assert!(bus.send_to(&one, READY).is_none());
    // A second send while the first waits for proofs is left to copies.
    assert!(bus.send(READY).is_some());
    assert!(bus.send(READY).is_none());
    // A node not offering groups leaves every send to copies.
    bus.nodes[0].set_ami_mode(Capabilities::from_bits(2), READY);
    assert!(bus.send(READY).is_none());
}

#[test]
fn closing_the_interface_stopping_or_ami_mode_off_ends_the_wait_unconfirmed() {
    type End = fn(&mut Bus);
    let ends: [End; 3] = [
        |bus| bus.nodes[0].close_interface(LINK),
        |bus| bus.nodes[0].abandon_receipts(),
        |bus| bus.nodes[0].set_ami_mode(Capabilities::NONE, READY),
    ];
    for end in ends {
        let mut bus = Bus::new();
        let receipts: Vec<SendReceipt> = receipts(bus.send(READY).unwrap())
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        end(&mut bus);
        assert!(
            receipts
                .iter()
                .all(|r| r.delivery() == Delivery::Unconfirmed)
        );
    }
}
