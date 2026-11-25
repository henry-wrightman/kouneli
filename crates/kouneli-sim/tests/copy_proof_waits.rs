//! Copies queued together on a LoRa channel, with the default proof wait
//! (D95, D97). A group send to three members that aren't expected sends a
//! single-packet copy to each, all handed to the radio at once. At SF10
//! each is about 4.3 s on the air, so the third ends some 13 s after the
//! handover, and no member's proof can come back before then. Each copy's
//! proof wait counts from the radio's report that the sender's frames there
//! last ended, so all three are proven.
//!
//! Across seeds 1 to 40 all three were proven on 38. On the other two, two
//! members' proofs collided with each other, which no proof wait mends.
//! Counting from the handover, none were proven on any of the 40.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use kouneli_core::{Aspect, GroupReceipt, Inbound, InboundConfig, Network, Priority};
use kouneli_node::PROOF_WAIT;
use kouneli_sim::{
    Access, AirConfig, AirRadioConfig, Bandwidth, CodingRate, LoraParams, Ppm, SimNet, SimNode,
    SpreadingFactor,
};
use bytes::Bytes;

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

/// A proposal of the size ADR 0016 works out.
fn proposal() -> Bytes {
    Bytes::from(vec![7_u8; 380])
}

/// Four nodes on one channel at SF10, all in range, links off and the
/// proof wait the default; node 0 sends to the others. Returns the
/// receipt, once the copies have had a minute and a half, and each other
/// node's stream.
fn copies_at_sf10(seed: u64) -> (GroupReceipt, Vec<Inbound>) {
    let mut net = SimNet::new(seed);
    let nodes: Vec<SimNode> = (0..4)
        .map(|_| net.add_node(InboundConfig::default()).unwrap())
        .collect();
    let streams: Vec<Inbound> = nodes
        .iter()
        .map(|n| n.network().subscribe(&aspect()))
        .collect();
    let members: Vec<_> = nodes.iter().map(|n| n.register(&aspect())).collect();
    let sf = SpreadingFactor::new(10).unwrap();
    let lora = LoraParams::new(sf, Bandwidth::Khz125, CodingRate::Cr4_5);
    let access = Access::ListenFirst {
        slot: Duration::from_millis(25),
        max_backoff_slots: 64,
    };
    let air = net.add_air(AirConfig { lora, access }).unwrap();
    for (i, a) in nodes.iter().enumerate() {
        for b in nodes.iter().skip(i).skip(1) {
            assert!(net.set_air_range(air, a, b, Some(Ppm::ZERO)));
        }
    }
    for node in &nodes {
        node.network().backend().engine().set_open_links(false);
        net.join_air(node, air, AirRadioConfig::rnode(64, 64))
            .unwrap();
        net.run_for(Duration::from_secs(30));
    }
    let group = nodes[0].network().define_group(&members).unwrap();
    let network = nodes[0].network();
    let receipt = now(network.send_group(&group, Priority::Consensus, proposal())).unwrap();
    net.run_for(Duration::from_secs(90));
    (receipt, streams.into_iter().skip(1).collect())
}

#[test]
fn three_copies_at_sf10_are_proven_within_the_default_proof_wait() {
    assert_eq!(PROOF_WAIT, kouneli_node::Millis(10_000));
    let (receipt, streams) = copies_at_sf10(42);
    let got: Vec<usize> = streams
        .iter()
        .map(|s| std::iter::from_fn(|| s.try_recv()).count())
        .collect();
    assert_eq!(got, [1, 1, 1], "each member had it once");
    let delivery = receipt.delivery();
    assert_eq!((delivery.delivered, delivery.unconfirmed), (3, 0));
}
