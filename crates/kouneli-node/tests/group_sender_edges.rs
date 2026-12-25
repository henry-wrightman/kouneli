//! The edges of a group sender's choices (ADR 0016 decisions 4 and 5, D93):
//! who isn't expected, when the deadline starts, which proofs count and what
//! they cost, and what becomes of a packet that can't finish.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "the pair helpers are shared")]
mod common;
#[expect(dead_code, reason = "the bus helpers are shared")]
mod group_bus;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use common::LINK;
use group_bus::{Bus, GROUP, Options, READY, is_group_packet, receipts, take};
use kouneli_core::Backend;
use kouneli_delivery::QUEUE_WAIT_MAX;
use kouneli_node::{Capabilities, INBOUND_PACKETS_PER_SECOND_FAST, NodeBackend};
use kouneli_route::{AdmissionConfig, Millis, Rate, RouterConfig};
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Delivery, Destination, Priority};
use kouneli_wire::{DestinationType, Packet, PacketType};

fn kind(bytes: &[u8]) -> (PacketType, DestinationType, Destination) {
    let packet = Packet::parse(bytes, MTU).unwrap();
    (
        packet.flags.packet_type,
        packet.flags.destination_type,
        packet.destination,
    )
}

#[test]
fn a_member_heard_through_a_relay_or_off_groups_isnt_expected() {
    // Node 2's next announce reaches the sender claiming a hop.
    let mut bus = Bus::new();
    bus.nodes[2].tick(READY);
    let frames: Vec<_> = std::iter::from_fn(|| bus.nodes[2].next_frame(READY)).collect();
    for (_, mut bytes) in frames {
        if kind(&bytes).0 == PacketType::Announce {
            bytes[1] = 1;
        }
        bus.nodes[0].receive(LINK, &bytes, READY);
    }
    assert!(bus.send(READY).is_none(), "one direct member is no saving");
    // Node 2 stops offering groups, and says so in its next announce.
    let mut bus = Bus::new();
    bus.nodes[2].set_kouneli_mode(Capabilities::from_bits(2), READY);
    bus.settle(READY);
    assert!(bus.send(READY).is_none());
}

#[test]
fn crypto_1_no_group_packet_goes_on_an_interface_that_refuses_encryption() {
    let mut bus = Bus::new();
    assert!(bus.nodes[0].set_encryption_allowed(LINK, false));
    assert!(bus.send(READY).is_none());
}

#[test]
fn a_node_with_two_destinations_is_expected_under_its_lowest_and_copied_at_the_other() {
    let extra = Aspect::new("ithrane.other").unwrap();
    let mut bus = Bus::build(Options {
        extra: Some("ithrane.other"),
        ..Options::default()
    });
    // A resend round, so both of node 1's destinations have accepted.
    let at = Millis(READY.0 + 100 * 60_000);
    bus.run(at);
    let ones = [bus.own(1), bus.own_as(1, &extra)];
    let expected = bus.nodes[0].group_expected(&GROUP, at);
    assert!(ones.iter().all(|d| expected.contains(d)));
    let (lowest, other) = (ones[0].min(ones[1]), ones[0].max(ones[1]));
    let all = [ones[0], ones[1], bus.own(2)];
    assert!(bus.send_to(&all, at).is_some());
    let frames = take(&mut bus.nodes[0], at);
    let copies: Vec<Destination> = frames
        .iter()
        .map(|b| kind(b))
        .filter(|(t, d, _)| *t == PacketType::Data && *d == DestinationType::Single)
        .map(|(_, _, to)| to)
        .collect();
    assert_eq!(
        copies,
        [other],
        "the copy goes to the other, not {lowest:?}"
    );
}

#[test]
fn silence_starts_at_the_handover_and_the_deadline_at_the_air_report() {
    let mut bus = Bus::new();
    let one = bus.own(1);
    let _ = bus.nodes[0].send(&one, Priority::Consensus, b"first", READY);
    let receipts = receipts(bus.send(READY).unwrap());
    let frames: Vec<_> = std::iter::from_fn(|| bus.nodes[0].next_frame(READY)).collect();
    let packet = &frames.last().unwrap().1;
    assert!(is_group_packet(packet), "frames ahead of it still go");
    assert!(frames.len() > 1);
    // Handed over but not yet on the air: silent, with no deadline yet.
    let _ = bus.nodes[0].send(&one, Priority::Consensus, b"later", READY);
    let late = Millis(READY.0 + 30_000);
    assert!(
        bus.nodes[0].next_frame(late).is_none(),
        "silent until reported"
    );
    assert!(bus.nodes[0].next_wake().0 <= READY.0 + QUEUE_WAIT_MAX.0);
    // Reported as it ends, half a minute on: the deadline counts from then,
    // so a member's slot then still counts.
    bus.nodes[0].frame_sent(LINK, packet, late);
    for node in &mut bus.nodes[1..] {
        node.receive(LINK, packet, late);
    }
    bus.step(late.0, late.0 + 300, &|_, _| false);
    assert!(
        receipts
            .iter()
            .all(|(_, r)| r.delivery() == Delivery::Delivered)
    );
    // Past the deadline the interface speaks again.
    assert!(bus.nodes[0].next_frame(Millis(late.0 + 10_000)).is_some());
}

#[test]
fn a_packet_handed_over_but_never_reported_ends_with_copies_and_no_miss() {
    let mut bus = Bus::new();
    let receipts = receipts(bus.send(READY).unwrap());
    let handed = bus.nodes[0].next_frame(READY).unwrap();
    assert!(is_group_packet(&handed.1));
    let end = Millis(READY.0 + QUEUE_WAIT_MAX.0);
    bus.nodes[0].tick(Millis(end.0 - 1));
    assert!(bus.send(READY).is_none(), "still waiting");
    bus.nodes[0].tick(end);
    bus.settle(end);
    assert!(
        receipts
            .iter()
            .all(|(_, r)| r.delivery() == Delivery::Delivered)
    );
    let expected = bus.nodes[0].group_expected(&GROUP, end);
    assert!(expected.contains(&bus.own(1)) && expected.contains(&bus.own(2)));
}

/// Sends to nodes 1 and 2 at `READY`, hands the packet to both, and runs
/// them until each has its proof ready: the sender's receipts and the
/// members' proofs.
fn proofs(bus: &mut Bus) -> (Vec<(Destination, kouneli_types::SendReceipt)>, Vec<Vec<u8>>) {
    let receipts = receipts(bus.send(READY).unwrap());
    let packet = take(&mut bus.nodes[0], READY).pop().unwrap();
    let mut proofs = Vec::new();
    for node in &mut bus.nodes[1..] {
        node.receive(LINK, &packet, READY);
        let proof = (READY.0..READY.0 + 2_000)
            .step_by(10)
            .find_map(|t| node.next_frame(Millis(t)))
            .unwrap();
        proofs.push(proof.1);
    }
    (receipts, proofs)
}

fn state(receipts: &[(Destination, kouneli_types::SendReceipt)], member: &Destination) -> Delivery {
    receipts
        .iter()
        .find(|(m, _)| m == member)
        .unwrap()
        .1
        .delivery()
}

#[test]
fn a_proof_addressed_elsewhere_proves_nothing() {
    let mut bus = Bus::new();
    let (receipts, proofs) = proofs(&mut bus);
    let mut elsewhere = proofs[0].clone();
    elsewhere[2] ^= 1;
    // Within the deadline: the packet's bound, three slots and the backoff.
    let at = Millis(READY.0 + 300);
    bus.nodes[0].receive(LINK, &elsewhere, at);
    assert_eq!(state(&receipts, &bus.own(1)), Delivery::Pending);
    bus.nodes[0].receive(LINK, &proofs[0], at);
    assert_eq!(state(&receipts, &bus.own(1)), Delivery::Delivered);
}

#[test]
fn junk_proofs_spend_the_arrival_interfaces_budget_before_any_check() {
    // A proofs budget far beyond the junk, so only the inbound one counts.
    let plenty = Rate {
        count: 10_000,
        per: Millis(1_000),
        burst: 10_000,
    };
    let admission = AdmissionConfig {
        verify_proofs_per_interface: plenty,
        verify_proofs_node: plenty,
        ..AdmissionConfig::default()
    };
    let sender = RouterConfig {
        admission,
        ..RouterConfig::default()
    };
    let mut bus = Bus::build(Options {
        sender,
        ..Options::default()
    });
    let (receipts, proofs) = proofs(&mut bus);
    let mut junk = proofs[0].clone();
    junk[19..83].fill(0);
    let at = Millis(READY.0 + 300);
    for _ in 0..2 * INBOUND_PACKETS_PER_SECOND_FAST {
        bus.nodes[0].receive(LINK, &junk, at);
    }
    bus.nodes[0].receive(LINK, &proofs[0], at);
    assert_eq!(
        state(&receipts, &bus.own(1)),
        Delivery::Pending,
        "refused unchecked"
    );
    // The budget is back the next second, still within the deadline: the
    // report at `READY`, three slots of 130 ms and 800 ms of backoff.
    bus.nodes[0].receive(LINK, &proofs[1], Millis(READY.0 + 1_050));
    assert_eq!(
        state(&receipts, &bus.own(2)),
        Delivery::Delivered,
        "refilled"
    );
}

#[test]
fn a_copy_that_cant_be_sent_leaves_its_receipt_unconfirmed() {
    let mut bus = Bus::new();
    let (receipts, _) = proofs(&mut bus);
    assert!(bus.nodes[0].set_encryption_allowed(LINK, false));
    bus.nodes[0].tick(Millis(READY.0 + 60_000));
    assert!(
        receipts
            .iter()
            .all(|(_, r)| r.delivery() == Delivery::Unconfirmed)
    );
}

#[test]
fn a_packet_that_never_leaves_ends_after_the_queue_wait_with_copies_and_no_miss() {
    let mut bus = Bus::new();
    let receipts = receipts(bus.send(READY).unwrap());
    let stuck = Millis(READY.0 + QUEUE_WAIT_MAX.0);
    assert!(bus.nodes[0].next_wake() <= stuck);
    bus.nodes[0].tick(Millis(stuck.0 - 1));
    assert!(bus.send(READY).is_none(), "still waiting");
    bus.nodes[0].tick(stuck);
    bus.settle(stuck);
    assert!(
        receipts
            .iter()
            .all(|(_, r)| r.delivery() == Delivery::Delivered)
    );
    let expected = bus.nodes[0].group_expected(&GROUP, stuck);
    assert!(expected.contains(&bus.own(1)) && expected.contains(&bus.own(2)));
}

#[test]
fn the_backend_hands_a_group_send_to_the_engine_and_tells_the_driver() {
    let mut bus = Bus::new();
    let members = [bus.own(1), bus.own(2)];
    let engine = bus.nodes.swap_remove(0);
    let told = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&told);
    let backend = NodeBackend::new(engine, || READY).with_notify(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    let payload = Bytes::from_static(b"proposal");
    let results = backend.send_group(&GROUP, &members, Priority::Consensus, &payload);
    assert_eq!(results.map(|r| r.len()), Some(2));
    assert_eq!(told.load(Ordering::Relaxed), 1);
}

#[test]
fn the_queue_wait_counts_from_the_handover_and_a_report_only_from_the_packet() {
    let mut bus = Bus::new();
    let receipts = receipts(bus.send(READY).unwrap());
    // Not handed over until half a minute on: the wait counts from then.
    assert!(bus.nodes[0].next_frame_where(READY, |_| false).is_none());
    let handed = Millis(READY.0 + 30_000);
    let packet = bus.nodes[0].next_frame(handed).unwrap().1;
    bus.nodes[0].tick(Millis(READY.0 + QUEUE_WAIT_MAX.0));
    assert!(bus.send(handed).is_none(), "still waiting");
    // A report of anything else starts no deadline: still silent.
    let one = bus.own(1);
    let _ = bus.nodes[0].send(&one, Priority::Consensus, b"later", handed);
    bus.nodes[0].frame_sent(LINK, b"another frame", handed);
    assert!(bus.nodes[0].next_frame(Millis(handed.0 + 5_000)).is_none());
    // The packet's report starts it: three slots of 130 ms and 800 ms.
    let reported = Millis(handed.0 + 5_000);
    bus.nodes[0].frame_sent(LINK, &packet, reported);
    // A second report changes nothing.
    bus.nodes[0].frame_sent(LINK, &packet, Millis(reported.0 + 30_000));
    let deadline = reported.0 + 3 * 130 + 800;
    assert!(
        bus.nodes[0].next_frame(Millis(deadline - 1)).is_none(),
        "silent"
    );
    assert!(
        bus.nodes[0].next_frame(Millis(deadline)).is_some(),
        "spoken"
    );
    bus.nodes[0].tick(Millis(deadline));
    bus.settle(Millis(deadline));
    assert!(
        receipts
            .iter()
            .all(|(_, r)| r.delivery() == Delivery::Delivered)
    );
}

#[test]
fn a_report_from_a_clock_gone_wrong_waits_no_longer_than_the_queue_wait() {
    let mut bus = Bus::new();
    let _ = receipts(bus.send(READY).unwrap());
    let packet = bus.nodes[0].next_frame(READY).unwrap().1;
    bus.nodes[0].frame_sent(LINK, &packet, Millis(u64::MAX));
    let end = READY.0 + QUEUE_WAIT_MAX.0 + 3 * 130 + 800;
    assert!(bus.nodes[0].next_wake().0 <= end);
    assert!(bus.nodes[0].next_frame(Millis(end - 1)).is_none(), "silent");
    bus.nodes[0].tick(Millis(end));
    assert!(bus.nodes[0].next_frame(Millis(end)).is_some(), "copies go");
}
