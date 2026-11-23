//! Group packets as a sender sends them (ADR 0016 decisions 4 to 6): one
//! packet to the members expected on a LoRa interface, silence until the
//! deadline, receipts settled by proofs, and a copy to each expected member
//! that misses it. Three engines share one interface, as on a LoRa channel.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use core::time::Duration;

use ami_core::Inbound;
use ami_mode::FIRST_SPREAD_MS;
use ami_node::{AirTiming, Capabilities, Engine};
use ami_route::Millis;
use ami_types::limits::MTU;
use ami_types::{Delivery, Destination, GroupId, Priority, SendReceipt};
use ami_wire::{DestinationType, Packet};
use common::{LINK, NOW, aspect, engine, pump};

const GROUP: GroupId = GroupId::from_bytes([7; 16]);

/// The sender, two members, and the group's members in ascending order.
struct Bus {
    nodes: Vec<Engine>,
    members: Vec<Destination>,
    /// Each node's stream, so single packets to it are delivered and proven.
    streams: Vec<Inbound>,
}

/// Each frame `nodes[from]` has waiting at `at`, as every other node hears
/// it, unless `deaf` says that node is out of range of it.
fn hear(
    nodes: &mut [Engine],
    from: usize,
    at: Millis,
    deaf: &impl Fn(usize, &[u8]) -> bool,
) -> usize {
    let frames: Vec<_> = std::iter::from_fn(|| nodes[from].next_frame(at)).collect();
    for (_, bytes) in &frames {
        for (to, node) in nodes.iter_mut().enumerate() {
            if to != from && !deaf(to, bytes) {
                node.receive(LINK, bytes, at);
            }
        }
    }
    frames.len()
}

impl Bus {
    fn new() -> Self {
        let (mut nodes, inboxes): (Vec<Engine>, Vec<_>) = (1..=3).map(engine).unzip();
        // `pump` is the two-node helper; the bus uses it to clear the first
        // pair's frames once, so it is used here too.
        let (first, rest) = nodes.split_at_mut(1);
        pump(&mut first[0], &mut rest[0]);
        let timing = AirTiming::new(ms(100), ms(10), ms(800), None).unwrap();
        let mut members = Vec::new();
        for node in &mut nodes {
            node.set_ami_mode(Capabilities::GROUPS, NOW);
            members.push(node.register(&aspect(), NOW));
            assert!(node.set_air_timing(LINK, timing));
        }
        let streams = members
            .iter()
            .zip(&inboxes)
            .map(|(own, inboxes)| inboxes.stream(*own, &aspect()))
            .collect();
        members.sort();
        let mut bus = Self {
            nodes,
            members,
            streams,
        };
        bus.settle(NOW);
        let members = bus.members.clone();
        for node in &mut bus.nodes {
            node.define_group(GROUP, &members, NOW);
        }
        bus.run(Millis(NOW.0 + FIRST_SPREAD_MS));
        bus.run(Millis(NOW.0 + 2 * FIRST_SPREAD_MS));
        bus
    }

    fn settle(&mut self, at: Millis) {
        self.settle_but(at, &|_, _| false);
    }

    fn settle_but(&mut self, at: Millis, deaf: &impl Fn(usize, &[u8]) -> bool) {
        while (0..self.nodes.len())
            .map(|from| hear(&mut self.nodes, from, at, deaf))
            .sum::<usize>()
            > 0
        {}
    }

    fn run(&mut self, at: Millis) {
        for node in &mut self.nodes {
            node.tick(at);
        }
        self.settle(at);
    }

    fn own(&self, node: usize) -> Destination {
        let identity = self.nodes[node].identity();
        *self
            .members
            .iter()
            .find(|m| {
                **m == ami_wire::destination_hash(&ami_wire::NameHash::of(&aspect()), &identity)
            })
            .unwrap()
    }

    /// Node 0's group send to the others.
    fn send(
        &mut self,
        at: Millis,
    ) -> Option<Vec<(Destination, Result<SendReceipt, ami_types::SendError>)>> {
        let others = [self.own(1), self.own(2)];
        self.nodes[0].send_group(&GROUP, &others, Priority::Consensus, b"proposal", at)
    }
}

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn is_group_packet(bytes: &[u8]) -> bool {
    Packet::parse(bytes, MTU).is_ok_and(|p| p.flags.destination_type == DestinationType::Group)
}

/// Runs the bus every 10 ms from `from` to `to`.
fn step(bus: &mut Bus, from: u64, to: u64, deaf: &impl Fn(usize, &[u8]) -> bool) {
    for t in (from..=to).step_by(10) {
        bus.settle_but(Millis(t), deaf);
    }
}

#[test]
fn one_packet_reaches_both_members_whose_proofs_settle_their_receipts() {
    let mut bus = Bus::new();
    assert_eq!(bus.nodes[0].group_expected(&GROUP, NOW).len(), 2);
    let at = Millis(NOW.0 + 3 * FIRST_SPREAD_MS);
    let results = bus.send(at).unwrap();
    assert_eq!(results.len(), 2);
    let receipts: Vec<SendReceipt> = results.into_iter().map(|(_, r)| r.unwrap()).collect();
    assert!(receipts.iter().all(|r| r.delivery() == Delivery::Pending));
    let mut group_packets = 0;
    let frames: Vec<_> = std::iter::from_fn(|| bus.nodes[0].next_frame(at)).collect();
    for (_, bytes) in &frames {
        group_packets += usize::from(is_group_packet(bytes));
        for node in &mut bus.nodes[1..] {
            node.receive(LINK, bytes, at);
        }
    }
    assert_eq!(group_packets, 1, "one transmission for both members");
    step(&mut bus, at.0, at.0 + 2_000, &|_, _| false);
    assert!(receipts.iter().all(|r| r.delivery() == Delivery::Delivered));
}

#[test]
fn the_sender_is_silent_until_the_deadline_then_copies_go_to_whoever_missed() {
    let mut bus = Bus::new();
    let at = Millis(NOW.0 + 3 * FIRST_SPREAD_MS);
    let receipts: Vec<(Destination, SendReceipt)> = bus
        .send(at)
        .unwrap()
        .into_iter()
        .map(|(d, r)| (d, r.unwrap()))
        .collect();
    let frames: Vec<_> = std::iter::from_fn(|| bus.nodes[0].next_frame(at)).collect();
    assert_eq!(frames.len(), 1);
    for node in &mut bus.nodes[1..] {
        node.receive(LINK, &frames[0].1, at);
    }
    // Silent: a send queued now waits for the deadline.
    let other = bus.own(1);
    let _ = bus.nodes[0].send(&other, Priority::Consensus, b"later", at);
    assert!(
        bus.nodes[0].next_frame(Millis(at.0 + 10)).is_none(),
        "silent"
    );
    // Only node 1 proves: node 2's frames go nowhere.
    for t in (at.0..=at.0 + 2_000).step_by(10) {
        let t = Millis(t);
        hear(&mut bus.nodes, 1, t, &|_, _| false);
        while bus.nodes[2].next_frame(t).is_some() {}
    }
    let state = |d: &Destination| receipts.iter().find(|(m, _)| m == d).unwrap().1.delivery();
    assert_eq!(state(&bus.own(1)), Delivery::Delivered);
    assert_eq!(state(&bus.own(2)), Delivery::Pending);
    // Past the deadline, node 2 gets a copy, whose proof settles its receipt.
    let after = Millis(at.0 + 10_000);
    bus.nodes[0].tick(after);
    bus.settle(after);
    assert_eq!(state(&bus.own(2)), Delivery::Delivered);
    let got = std::iter::from_fn(|| bus.streams[2].try_recv()).count();
    assert_eq!(got, 2, "the group packet, then its copy");
    assert!(
        !bus.nodes[0]
            .group_expected(&GROUP, after)
            .contains(&bus.own(2)),
        "missed: no longer expected until it accepts again"
    );
}

#[test]
fn without_two_expected_members_or_groups_the_send_is_left_to_copies() {
    let mut bus = Bus::new();
    let at = Millis(NOW.0 + 3 * FIRST_SPREAD_MS);
    // Only one member to send to: nothing to save.
    let one = [bus.own(1)];
    let single = bus.nodes[0].send_group(&GROUP, &one, Priority::Consensus, b"x", at);
    assert!(single.is_none());
    // A second send while the first waits for proofs is left to copies.
    assert!(bus.send(at).is_some());
    assert!(bus.send(at).is_none());
    // A node not offering groups leaves every send to copies.
    bus.nodes[0].set_ami_mode(Capabilities::from_bits(2), at);
    assert!(bus.send(at).is_none());
}

#[test]
fn closing_the_interface_or_ami_mode_ends_the_wait_unconfirmed() {
    let mut bus = Bus::new();
    let at = Millis(NOW.0 + 3 * FIRST_SPREAD_MS);
    let receipts: Vec<SendReceipt> = bus
        .send(at)
        .unwrap()
        .into_iter()
        .map(|(_, r)| r.unwrap())
        .collect();
    bus.nodes[0].close_interface(LINK);
    assert!(
        receipts
            .iter()
            .all(|r| r.delivery() == Delivery::Unconfirmed)
    );
    let mut bus = Bus::new();
    let receipts: Vec<SendReceipt> = bus
        .send(at)
        .unwrap()
        .into_iter()
        .map(|(_, r)| r.unwrap())
        .collect();
    bus.nodes[0].set_ami_mode(Capabilities::NONE, at);
    assert!(
        receipts
            .iter()
            .all(|r| r.delivery() == Delivery::Unconfirmed)
    );
}
