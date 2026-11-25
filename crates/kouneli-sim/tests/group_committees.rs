//! Group delivery's stage 2 between real nodes (ADR 0016 part 2, D90 to
//! D93): committees of 4, 8 and 21 on one shared LoRa channel, every node
//! offering *groups*, defining the committee and holding every other's key.
//! Links are off, as D85 recommends on LoRa, and radios have no duty-cycle
//! limit, so a member's proofs get `NO_LIMIT_PROOF_BUDGET` (D92). The
//! proof wait is D85's 120 s.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{
    Aspect, Destination, GroupId, GroupReceipt, Inbound, InboundConfig, Network, Priority,
};
use kouneli_iface::rnode::packet_airtime;
use kouneli_node::{AirTiming, Capabilities, GROUP_PROOF_LEN, Millis};
use kouneli_sim::{
    Access, AirConfig, AirId, AirRadioConfig, Bandwidth, CodingRate, LoraParams, Ppm, SimNet,
    SimNode, SpreadingFactor,
};

const SIZES: [usize; 3] = [4, 8, 21];
/// Long enough for a packet's deadline and a copy's proof at SF10.
const SEND_WAIT: Duration = Duration::from_secs(150);
const KEYS_HOURS_MAX: u32 = 8;
/// A copy's proof wait on LoRa, as D85 measured. Since D97 it counts from
/// when the sender's frames last ended on the air, and 60 s would cover a
/// copy to each member at SF10.
const PROOF_WAIT: Millis = Millis(120_000);
/// How long after its last key message a member is next due the key at
/// most: an hour, plus up to 10 minutes' jitter (ADR 0016 decision 1;
/// `kouneli-mode`'s `RESEND_MS` and `RESEND_JITTER_MS`). A member that misses
/// is sent the key again at once only past that.
const KEY_AGAIN: Duration = Duration::from_secs(70 * 60);
/// Steps of a run watched as it goes.
const STEP: Duration = Duration::from_millis(10);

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
            engine.set_kouneli_mode(Capabilities::GROUPS, at);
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
        self.send_from(0)
    }

    fn send_from(&self, i: usize) -> GroupReceipt {
        let network = self.nodes[i].network();
        now(network.send_group(&self.group, Priority::Consensus, proposal())).unwrap()
    }

    /// How many times node `i` has been handed the proposal since last
    /// asked.
    fn got(&self, i: usize) -> usize {
        std::iter::from_fn(|| self.streams[i].try_recv())
            .filter(|m| m.payload == proposal())
            .count()
    }

    /// [`got`](Self::got) for every node but the sender.
    fn got_each(&self) -> Vec<usize> {
        (1..self.nodes.len()).map(|i| self.got(i)).collect()
    }

    /// Runs until node `i` has the proposal, at most `limit`.
    fn until_got(&mut self, i: usize, limit: Duration) {
        let start = self.net.now();
        while self.got(i) == 0 {
            let spent = self.net.now().checked_sub(start).unwrap();
            assert!(spent < limit, "node {i} had nothing within {limit:?}");
            self.net.run_for(STEP);
        }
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
fn group_1_one_transmission_reaches_committees_of_4_8_and_21_and_each_proves_it() {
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

/// A packet's deadline after its air report, at `sf` with `expected`
/// members: their slots, one more and the longest backoff (D93).
fn after_end(sf: u8, expected: u32) -> Duration {
    let slot = Duration::from_millis(u64::from(timing(sf).slot_ms()));
    let slots = slot.checked_mul(expected.checked_add(1).unwrap()).unwrap();
    slots.checked_add(timing(sf).max_backoff()).unwrap()
}

#[test]
fn a_member_out_of_range_of_the_packet_gets_a_copy_at_the_deadline_and_the_key_again() {
    let mut c = Committee::new(8, 7, 43);
    // Every member's last key message an hourly resend old, so a miss
    // brings the key again at once (ADR 0016 decision 1). Without this the
    // key comes at the straggler's next due time, up to 70 minutes on.
    c.net.run_for(KEY_AGAIN);
    let straggler = 3;
    c.reach(straggler, false);
    let before = c.sender_tx().0;
    let receipt = c.send();
    // Back in range once the packet has ended, before its deadline.
    c.net.run_for(Duration::from_secs(2));
    c.reach(straggler, true);
    // Silent until the deadline the air report starts (D93): the packet
    // and nothing else.
    let deadline = after_end(7, 7);
    c.net
        .run_for(deadline.checked_sub(Duration::from_secs(2)).unwrap());
    assert_eq!(c.sender_tx().0.checked_sub(before).unwrap(), 1);
    // Then the copy at once, not after the queue wait's minute an
    // unreported packet takes.
    c.until_got(straggler, Duration::from_secs(5));
    // Marked missed, it is no longer expected until it takes the key again.
    assert!(!c.expected(0).contains(&c.members[straggler]));
    c.net.run_for(SEND_WAIT);
    assert_eq!(receipt.delivery().delivered, 7);
    assert_eq!(c.got_each(), [1, 1, 0, 1, 1, 1, 1], "the others once");
    // Sent the key again, it took it, and the next packet reaches it (D88).
    assert!(c.expected(0).contains(&c.members[straggler]));
    let (_, delivery) = send_and_wait(&mut c);
    assert_eq!(delivery, (7, 0));
    assert_eq!(c.got_each(), [1; 7]);
}

#[test]
fn a_member_whose_proof_is_lost_gets_a_copy_and_the_message_twice() {
    let sf = 7;
    let mut c = Committee::new(8, sf, 44);
    let member = 5;
    let receipt = c.send();
    // Out of the sender's range from when it has the packet until every
    // slot has ended, and back before the deadline (ADR 0016 decision 5).
    c.until_got(member, Duration::from_secs(5));
    c.reach(member, false);
    let slot = Duration::from_millis(u64::from(timing(sf).slot_ms()));
    let slots = slot.checked_mul(7).unwrap().checked_add(slot / 2).unwrap();
    c.net.run_for(slots);
    c.reach(member, true);
    c.until_got(member, Duration::from_secs(5));
    assert!(!c.expected(0).contains(&c.members[member]), "missed");
    c.net.run_for(SEND_WAIT);
    assert_eq!(receipt.delivery().delivered, 7);
    let mut others = c.got_each();
    others.remove(member.checked_sub(1).unwrap());
    assert_eq!(others, [1; 6], "the others once");
}

#[test]
fn a_members_proof_budget_is_shared_by_every_sender_and_past_it_it_gets_copies() {
    // A member holding a sender's key could forge packets to make the
    // others prove (D91). The budget caps a member's proofs across every
    // sender: here nodes 0 and 1 send in turn, every two and a half
    // minutes, and nodes 2 and 3 prove each packet.
    let sf = 10;
    let mut c = Committee::new(4, sf, 45);
    let start = c.net.now();
    let mut proven = 0_u32;
    let got = loop {
        assert!(proven < 40, "the budget never ran out");
        let receipt = c.send_from(usize::try_from(proven % 2).unwrap());
        c.net.run_for(SEND_WAIT);
        let delivery = receipt.delivery();
        assert_eq!((delivery.delivered, delivery.unconfirmed), (3, 0));
        let got = [c.got(2), c.got(3)];
        if got != [1, 1] {
            break got;
        }
        proven = proven.checked_add(1).unwrap();
    };
    // Both budgets ran out on the same packet: each got a copy, so the
    // message twice.
    assert_eq!(got, [2, 2]);
    // One budget, and what it refilled meanwhile: more than the budget
    // alone pays for, and about half what a budget per sender would.
    let timing = timing(sf);
    let proof = timing.proof_airtime().as_secs_f64();
    let hours = c.net.now().checked_sub(start).unwrap().as_secs_f64() / 3_600.0;
    let budget = timing.proof_budget().as_secs_f64();
    let least = budget / proof;
    let most = budget * (1.0 + hours) / proof;
    let proven = f64::from(proven);
    assert!(
        least < proven && proven <= most,
        "{proven} in {least}..{most}"
    );
}

/// The figures for the decision register. Run with `--ignored --nocapture`.
#[test]
#[ignore = "prints measurements"]
fn measurements() {
    for sf in [7, 10] {
        let key = |len| packet_airtime(&lora(sf), len).unwrap();
        eprintln!(
            "SF{sf}: key message {:.2?}, acceptance {:.2?}, proof {:.2?}",
            key(260),
            key(188),
            timing(sf).proof_airtime()
        );
        for size in SIZES {
            let mut c = Committee::new(size, sf, 42);
            let before = c.sender_tx();
            let (sent, delivery) = send_and_wait(&mut c);
            let airtime = c.sender_tx().1.checked_sub(before.1).unwrap();
            eprintln!(
                "SF{sf} size {size:2}: keys within {} h, sent {sent}, airtime {airtime:.2?}, delivered {delivery:?}, slot {} ms, deadline {:.2?} after the end",
                c.keys_hours,
                timing(sf).slot_ms(),
                after_end(sf, u32::try_from(size).unwrap().checked_sub(1).unwrap())
            );
        }
    }
}
