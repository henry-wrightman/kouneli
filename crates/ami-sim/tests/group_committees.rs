//! Group delivery's stage 2 between real nodes (ADR 0016 part 2, D90 to
//! D93): committees of 4, 8 and 21 on one shared LoRa channel, every node
//! offering *groups*, defining the committee and holding every other's key.
//! Links are off, as D85 recommends on LoRa, and radios have no duty-cycle
//! limit, so a member's proofs get `NO_LIMIT_PROOF_BUDGET` (D92). The
//! proof wait is a minute, as D85 recommends for LoRa.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use ami_core::{
    Aspect, Destination, GroupId, GroupReceipt, Inbound, InboundConfig, Network, Priority,
};
use ami_iface::rnode::packet_airtime;
use ami_node::{AirTiming, Capabilities, GROUP_PROOF_LEN, Millis};
use ami_sim::{
    Access, AirConfig, AirId, AirRadioConfig, Bandwidth, CodingRate, LoraParams, Ppm, SimNet,
    SimNode, SpreadingFactor,
};
use bytes::Bytes;

const SIZES: [usize; 3] = [4, 8, 21];
/// Long enough for a packet's deadline and a copy's proof at SF10.
const SEND_WAIT: Duration = Duration::from_secs(120);
const KEYS_HOURS_MAX: u32 = 8;
/// A copy's proof wait on LoRa, longer than the default as D85 recommends:
/// at SF10 a copy queued behind two others ends 13 s after it left.
const PROOF_WAIT: Millis = Millis(60_000);

fn aspect() -> Aspect {
    Aspect::new("sim.committee").unwrap()
}

fn millis(net: &SimNet) -> Millis {
    Millis(u64::try_from(net.now().as_millis()).unwrap())
}

/// Polls a future that is ready at once, as the node's sends are.
fn now<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("a send should be ready at once"),
    }
}

fn lora(sf: u8) -> LoraParams {
    let sf = SpreadingFactor::new(sf).unwrap();
    LoraParams::new(sf, Bandwidth::Khz125, CodingRate::Cr4_5)
}

const ACCESS: Access = Access::ListenFirst {
    slot: Duration::from_millis(25),
    max_backoff_slots: 64,
};

/// The engines' timing on the channel, as the simulator gives it (D90).
fn timing(sf: u8) -> AirTiming {
    let proof = packet_airtime(&lora(sf), GROUP_PROOF_LEN).unwrap();
    let turnaround = AirRadioConfig::rnode(1, 1).turnaround;
    AirTiming::new(proof, turnaround, Duration::from_millis(64 * 25), None).unwrap()
}

/// The sender is node 0; `streams[i]` is node `i`'s.
struct Committee {
    net: SimNet,
    nodes: Vec<SimNode>,
    streams: Vec<Inbound>,
    members: Vec<Destination>,
    air: AirId,
    group: GroupId,
    /// Whole hours the keys took to reach every node.
    keys_hours: u32,
}

impl Committee {
    /// `size` nodes on one channel at `sf`, all in range, run until every
    /// node expects every other.
    fn new(size: usize, sf: u8, seed: u64) -> Self {
        let mut net = SimNet::new(seed);
        let nodes: Vec<SimNode> = (0..size)
            .map(|_| net.add_node(InboundConfig::default()).unwrap())
            .collect();
        let streams = nodes
            .iter()
            .map(|n| n.network().subscribe(&aspect()))
            .collect();
        let members = nodes.iter().map(|n| n.register(&aspect())).collect();
        let air = net
            .add_air(AirConfig {
                lora: lora(sf),
                access: ACCESS,
            })
            .unwrap();
        for (i, a) in nodes.iter().enumerate() {
            for b in nodes.iter().skip(i).skip(1) {
                assert!(net.set_air_range(air, a, b, Some(Ppm::ZERO)));
            }
        }
        for node in &nodes {
            let at = millis(&net);
            let mut engine = node.network().backend().engine();
            engine.set_open_links(false);
            engine.set_proof_wait(PROOF_WAIT);
            engine.set_ami_mode(Capabilities::GROUPS, at);
            drop(engine);
            net.join_air(node, air, AirRadioConfig::rnode(64, 64))
                .unwrap();
            net.run_for(Duration::from_secs(3));
        }
        let mut c = Self {
            net,
            nodes,
            streams,
            members,
            air,
            group: GroupId::from_bytes([0; 16]),
            keys_hours: 0,
        };
        c.group = c.nodes[0].network().define_group(&c.members).unwrap();
        for node in &c.nodes[1..] {
            assert_eq!(node.network().define_group(&c.members), Ok(c.group));
        }
        c.exchange_keys();
        c
    }

    fn exchange_keys(&mut self) {
        let others = self.nodes.len().checked_sub(1).unwrap();
        while self.keys_hours < KEYS_HOURS_MAX {
            self.net.run_for(Duration::from_secs(3_600));
            self.keys_hours = self.keys_hours.checked_add(1).unwrap();
            if (0..self.nodes.len()).all(|i| self.expected(i).len() == others) {
                return;
            }
        }
        panic!("keys not exchanged in {KEYS_HOURS_MAX} hours");
    }

    /// The members node `i` expects a group packet to reach.
    fn expected(&self, i: usize) -> Vec<Destination> {
        let at = millis(&self.net);
        let engine = self.nodes[i].network().backend().engine();
        engine.group_expected(&self.group, at)
    }

    fn sender_tx(&self) -> (u64, Duration) {
        let stats = self.net.air_stats(self.air, &self.nodes[0]).unwrap();
        (stats.transmitted, stats.airtime)
    }

    fn send(&self) -> GroupReceipt {
        let network = self.nodes[0].network();
        now(network.send_group(&self.group, Priority::Consensus, proposal())).unwrap()
    }

    /// How many times node `i` has been handed the proposal since last
    /// asked.
    fn got(&self, i: usize) -> usize {
        std::iter::from_fn(|| self.streams[i].try_recv())
            .filter(|m| m.payload == proposal())
            .count()
    }

    fn got_each(&self) -> Vec<usize> {
        (1..self.nodes.len()).map(|i| self.got(i)).collect()
    }

    /// Puts the sender and node `i` in or out of range of each other.
    fn reach(&mut self, i: usize, in_range: bool) {
        let loss = in_range.then_some(Ppm::ZERO);
        let (sender, member) = (&self.nodes[0], &self.nodes[i]);
        assert!(self.net.set_air_range(self.air, sender, member, loss));
    }
}

/// A proposal of the size ADR 0016 works out.
fn proposal() -> Bytes {
    Bytes::from(vec![7_u8; 380])
}

/// Sent and settled: what it cost the sender, and the receipt's counts.
fn send_and_wait(c: &mut Committee) -> (u64, (usize, usize)) {
    let before = c.sender_tx().0;
    let receipt = c.send();
    c.net.run_for(SEND_WAIT);
    let delivery = receipt.delivery();
    let sent = c.sender_tx().0.checked_sub(before).unwrap();
    (sent, (delivery.delivered, delivery.unconfirmed))
}

#[test]
fn group_3_one_transmission_reaches_committees_of_4_8_and_21_and_each_proves_it() {
    for sf in [7, 10] {
        for size in SIZES {
            let mut c = Committee::new(size, sf, 42);
            let others = size.checked_sub(1).unwrap();
            let (sent, delivery) = send_and_wait(&mut c);
            let case = format!("SF{sf}, {size}");
            assert_eq!(sent, 1, "{case}: one transmission, no copies");
            assert_eq!(delivery, (others, 0), "{case}: every member proven");
            assert!(c.got_each().iter().all(|n| *n == 1), "{case}: once each");
            assert_eq!(c.expected(0).len(), others, "{case}: no one missed");
        }
    }
}

#[test]
fn a_member_out_of_range_of_the_packet_gets_a_copy_and_the_key_again() {
    let mut c = Committee::new(8, 7, 43);
    let straggler = 3;
    c.reach(straggler, false);
    let receipt = c.send();
    // Back in range once the packet has ended, before its deadline.
    c.net.run_for(Duration::from_secs(2));
    c.reach(straggler, true);
    c.net.run_for(SEND_WAIT);
    assert_eq!(receipt.delivery().delivered, 7);
    // It never heard the packet, so the copy reached it, once.
    assert_eq!(c.got_each(), [1; 7]);
    // Marked missed, it was due the key again, took it, and is expected
    // again (D88).
    assert!(c.expected(0).contains(&c.members[straggler]));
    let (_, delivery) = send_and_wait(&mut c);
    assert_eq!(delivery, (7, 0));
    assert_eq!(c.got_each(), [1; 7], "the next packet reaches it");
}

#[test]
fn a_member_whose_proof_is_lost_gets_a_copy_and_the_message_twice() {
    let sf = 7;
    let mut c = Committee::new(8, sf, 44);
    let member = 5;
    let receipt = c.send();
    // Out of the sender's range from when it has the packet until every
    // slot has ended, and back before the deadline (ADR 0016 decision 5).
    while c.got(member) == 0 {
        c.net.run_for(Duration::from_millis(10));
    }
    c.reach(member, false);
    let slot = Duration::from_millis(u64::from(timing(sf).slot_ms()));
    let slots = slot.checked_mul(7).unwrap().checked_add(slot / 2).unwrap();
    c.net.run_for(slots);
    c.reach(member, true);
    c.net.run_for(SEND_WAIT);
    assert_eq!(receipt.delivery().delivered, 7);
    assert_eq!(c.got(member), 1, "a second time, from the copy");
    let mut others = c.got_each();
    others.remove(member.checked_sub(1).unwrap());
    assert_eq!(others, [1; 6], "the others once");
}

#[test]
fn members_prove_at_most_their_budget_whoever_sends_and_past_it_get_copies() {
    // A member holding the sender's key could forge packets to make the
    // others prove (D91); the budget caps the proofs whoever sends. Here
    // the sender itself sends as fast as its waits allow.
    let sf = 10;
    let mut c = Committee::new(4, sf, 45);
    let start = c.net.now();
    let mut proven = 0_u32;
    let got = loop {
        let (_, delivery) = send_and_wait(&mut c);
        let got = c.got_each();
        assert_eq!(delivery, (3, 0), "every receipt settles, by proof or copy");
        if got != [1, 1, 1] {
            break got;
        }
        proven = proven.checked_add(1).unwrap();
    };
    // Every member's budget ran out on the same packet: each got a copy,
    // so the message twice.
    assert_eq!(got, [2, 2, 2]);
    // The budget, and what it refilled meanwhile.
    let timing = timing(sf);
    let proof = timing.proof_airtime().as_secs_f64();
    let hours = c.net.now().checked_sub(start).unwrap().as_secs_f64() / 3_600.0;
    let budget = timing.proof_budget().as_secs_f64();
    let least = budget / proof;
    let most = budget * (1.0 + hours) / proof;
    let proven = f64::from(proven);
    assert!(
        least.floor() <= proven && proven <= most.ceil(),
        "{proven} in {least}..{most}"
    );
}

/// The figures for the decision register. Run with `--ignored --nocapture`.
#[test]
#[ignore = "prints measurements"]
fn measurements() {
    for sf in [7, 10] {
        for size in SIZES {
            let mut c = Committee::new(size, sf, 42);
            let before = c.sender_tx();
            let (sent, delivery) = send_and_wait(&mut c);
            let airtime = c.sender_tx().1.checked_sub(before.1).unwrap();
            eprintln!(
                "SF{sf} size {size:2}: keys within {} h, sent {sent}, airtime {airtime:.2?}, delivered {delivery:?}, slot {} ms",
                c.keys_hours,
                timing(sf).slot_ms()
            );
        }
    }
}
