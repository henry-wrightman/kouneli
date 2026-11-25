//! Phase 3 item 9's committee tests: a group send to committees of 4, 8 and
//! 21 over Wi-Fi links and over one shared LoRa channel (ADR 0011 stage 1,
//! D76, D85). Stage 1 sends a copy per member, so each send costs the
//! sender a transmission per other member, as one send per member would.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Delivery, Destination, Inbound, InboundConfig, Network, Priority};
use kouneli_sim::{
    Access, AirConfig, AirId, AirRadioConfig, Bandwidth, CodingRate, LinkConfig, LoraParams, Ppm,
    SimNet, SimNode, SpreadingFactor,
};

const SIZES: [usize; 3] = [4, 8, 21];

fn aspect() -> Aspect {
    Aspect::new("sim.committee").unwrap()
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

/// A committee of `size`, the first the sender, each with a stream.
struct Committee {
    net: SimNet,
    nodes: Vec<SimNode>,
    streams: Vec<Inbound>,
    members: Vec<Destination>,
    air: Option<AirId>,
}

fn committee(size: usize, seed: u64) -> Committee {
    let mut net = SimNet::new(seed);
    let nodes: Vec<SimNode> = (0..size)
        .map(|_| net.add_node(InboundConfig::default()).unwrap())
        .collect();
    let streams = nodes
        .iter()
        .map(|n| n.network().subscribe(&aspect()))
        .collect();
    let members = nodes.iter().map(|n| n.register(&aspect())).collect();
    Committee {
        net,
        nodes,
        streams,
        members,
        air: None,
    }
}

/// Every member joined to the first over its own Wi-Fi link.
fn over_wifi(size: usize) -> Committee {
    let mut c = committee(size, 41);
    let mut wifi = LinkConfig::new(64, 500);
    wifi.base_delay = Duration::from_millis(2);
    for member in &c.nodes[1..] {
        c.net.connect(&c.nodes[0], member, wifi).unwrap();
    }
    assert!(c.net.settle());
    c
}

/// Everyone on one LoRa channel, all in range of each other, joining a few
/// seconds apart.
fn over_lora(size: usize) -> Committee {
    lora_channel(committee(size, 42))
}

/// Puts committee `c` on one LoRa channel, everyone in range of everyone,
/// joining a few seconds apart.
fn lora_channel(mut c: Committee) -> Committee {
    let sf = SpreadingFactor::new(7).unwrap();
    let lora = LoraParams::new(sf, Bandwidth::Khz125, CodingRate::Cr4_5);
    let access = Access::ListenFirst {
        slot: Duration::from_millis(25),
        max_backoff_slots: 64,
    };
    let air = c.net.add_air(AirConfig { lora, access }).unwrap();
    for (i, a) in c.nodes.iter().enumerate() {
        for b in c.nodes.iter().skip(i).skip(1) {
            assert!(c.net.set_air_range(air, a, b, Some(Ppm::ZERO)));
        }
    }
    for node in &c.nodes {
        c.net
            .join_air(node, air, AirRadioConfig::rnode(64, 64))
            .unwrap();
        c.net.run_for(Duration::from_secs(3));
    }
    c.air = Some(air);
    assert!(c.net.settle());
    c
}

const PROPOSAL: &[u8] = b"proposal for block 7";

/// Sends the proposal to the whole committee and runs until the network
/// settles. Returns the receipt.
fn group_send(c: &mut Committee) -> kouneli_core::GroupReceipt {
    let group = c.nodes[0].network().define_group(&c.members).unwrap();
    let proposal = Bytes::from_static(PROPOSAL);
    let network = c.nodes[0].network();
    let receipt = now(network.send_group(&group, Priority::Consensus, proposal)).unwrap();
    let others = c.nodes.len().checked_sub(1).unwrap();
    assert_eq!(receipt.members().len(), others);
    assert!(c.net.settle());
    receipt
}

/// Copies of the proposal each other member got.
fn copies(c: &Committee) -> Vec<usize> {
    let got = |s: &Inbound| {
        std::iter::from_fn(|| s.try_recv())
            .filter(|m| m.payload == PROPOSAL)
            .count()
    };
    c.streams[1..].iter().map(got).collect()
}

#[test]
fn group_1_committees_of_4_8_and_21_get_a_copy_each_over_wifi() {
    for size in SIZES {
        let mut c = over_wifi(size);
        let delivery = group_send(&mut c).delivery();
        assert_eq!(
            delivery.delivered,
            size.checked_sub(1).unwrap(),
            "{delivery:?}"
        );
        assert!(copies(&c).iter().all(|&n| n == 1), "one copy each");
    }
}

/// Sends again to each member `receipt` hasn't proven, then to each of those
/// still not proven, for three rounds in all. Returns those never proven.
fn resend_until_proven(
    c: &mut Committee,
    receipt: &kouneli_core::GroupReceipt,
) -> Vec<Destination> {
    let mut waiting: Vec<_> = receipt
        .members()
        .iter()
        .filter(|(_, r)| r.as_ref().map(|r| r.delivery()) != Ok(Delivery::Delivered))
        .map(|(to, _)| *to)
        .collect();
    for _ in 1..3 {
        let network = c.nodes[0].network();
        let resent: Vec<_> = waiting
            .iter()
            .map(|to| {
                (
                    *to,
                    now(network.send(to, Priority::Consensus, Bytes::from_static(PROPOSAL))),
                )
            })
            .collect();
        assert!(c.net.settle());
        waiting = resent
            .into_iter()
            .filter(|(_, r)| r.as_ref().map(|r| r.delivery()) != Ok(Delivery::Delivered))
            .map(|(to, _)| to)
            .collect();
    }
    waiting
}

#[test]
fn group_1_committees_of_4_8_and_21_get_a_copy_each_over_lora() {
    // Single packets aren't sent again, and a shared channel loses some to
    // collisions, so the sender sends again to each member not yet proven,
    // as an application does: at most three rounds in all (D85).
    for size in SIZES {
        let mut c = over_lora(size);
        let receipt = group_send(&mut c);
        // The group send itself must reach most members: at least three in
        // four in the first round, before anything is sent again.
        let first = copies(&c);
        let reached = first.iter().filter(|&&n| n > 0).count();
        let others = size.checked_sub(1).unwrap();
        let enough = reached.checked_mul(4).unwrap() >= others.checked_mul(3).unwrap();
        assert!(enough, "round 1 reached {reached} of {others}");
        let waiting = resend_until_proven(&mut c, &receipt);
        assert!(
            waiting.is_empty(),
            "{} of {size} never proven",
            waiting.len()
        );
        let total: Vec<usize> = first
            .iter()
            .zip(copies(&c))
            .map(|(a, b)| a.checked_add(b).unwrap())
            .collect();
        assert!(total.iter().all(|n| (1..=3).contains(n)), "{total:?}");
    }
}

#[test]
fn on_lora_a_group_send_costs_a_transmission_per_member() {
    // Stage 1's cost, which stage 2 (one transmission to the members in
    // range) is to cut: the sender transmits at least once per other member.
    for size in SIZES {
        let mut c = over_lora(size);
        let air = c.air.unwrap();
        let before = c.net.air_stats(air, &c.nodes[0]).unwrap().transmitted;
        group_send(&mut c);
        let after = c.net.air_stats(air, &c.nodes[0]).unwrap().transmitted;
        let sent = usize::try_from(after.checked_sub(before).unwrap()).unwrap();
        assert!(
            sent >= size.checked_sub(1).unwrap(),
            "{sent} transmissions for {size}"
        );
    }
}

#[test]
fn on_lora_without_links_a_group_send_is_one_transmission_per_member() {
    // A link to each member nearly triples the sender's transmissions on
    // LoRa (D85); with links off it is a single packet each, the same as
    // sending to each member in turn.
    for size in SIZES {
        let c = committee(size, 43);
        for node in &c.nodes {
            node.network().backend().engine().set_open_links(false);
        }
        let c = &mut lora_channel(c);
        let air = c.air.unwrap();
        let before = c.net.air_stats(air, &c.nodes[0]).unwrap().transmitted;
        group_send(c);
        let after = c.net.air_stats(air, &c.nodes[0]).unwrap().transmitted;
        assert_eq!(
            after.checked_sub(before).unwrap(),
            u64::try_from(size).unwrap().checked_sub(1).unwrap()
        );
    }
}

#[test]
fn on_lora_a_group_send_costs_what_one_send_per_member_does() {
    for size in SIZES {
        let sends = |group: bool| {
            let c = committee(size, 44);
            for node in &c.nodes {
                node.network().backend().engine().set_open_links(false);
            }
            let c = &mut lora_channel(c);
            let air = c.air.unwrap();
            let before = c.net.air_stats(air, &c.nodes[0]).unwrap();
            if group {
                group_send(c);
            } else {
                let network = c.nodes[0].network();
                for to in &c.members[1..] {
                    now(network.send(to, Priority::Consensus, Bytes::from_static(PROPOSAL)))
                        .unwrap();
                }
                assert!(c.net.settle());
            }
            let after = c.net.air_stats(air, &c.nodes[0]).unwrap();
            let airtime = after.airtime.checked_sub(before.airtime).unwrap();
            (
                after.transmitted.checked_sub(before.transmitted).unwrap(),
                airtime,
            )
        };
        assert_eq!(
            sends(true),
            sends(false),
            "stage 1 costs no less (ADR 0011)"
        );
    }
}
