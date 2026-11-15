//! The simulator backend (decision register D29, D37): real `ami-node`
//! engines behind the section 12 API, over simulated links and time.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use ami_core::{Aspect, InboundConfig, Network, Priority, SendError};
use ami_sim::{Bandwidth, CodingRate, LinkConfig, LoraParams, Ppm, SimNet, SpreadingFactor};
use bytes::Bytes;

fn aspect() -> Aspect {
    Aspect::new("sim.zone").unwrap()
}

fn lossless() -> LinkConfig {
    LinkConfig::new(64, 500)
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

#[test]
fn two_nodes_talk_through_the_section_12_api() {
    let mut net = SimNet::new(1);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    net.connect(&a, &b, lossless()).unwrap();
    let inbound = b.network().subscribe(&aspect());
    let to = b.register(&aspect());
    net.settle();
    now(a
        .network()
        .send(&to, Priority::Consensus, Bytes::from_static(b"vote")))
    .unwrap();
    net.settle();
    let got = inbound.try_recv().unwrap();
    assert_eq!(
        (got.class, got.payload),
        (Priority::Consensus, Bytes::from_static(b"vote"))
    );
    assert!(
        a.network()
            .link_quality(&b.network().local_identity())
            .is_some()
    );
}

#[test]
fn nodes_that_share_no_link_have_no_path() {
    let mut net = SimNet::new(2);
    let (a, b, c) = (
        net.add_node(InboundConfig::default()).unwrap(),
        net.add_node(InboundConfig::default()).unwrap(),
        net.add_node(InboundConfig::default()).unwrap(),
    );
    net.connect(&a, &b, lossless()).unwrap();
    net.connect(&b, &c, lossless()).unwrap();
    let to_c = c.register(&aspect());
    net.settle();
    let sent = now(a
        .network()
        .send(&to_c, Priority::Bulk, Bytes::from_static(b"m")));
    assert_eq!(sent, Err(SendError::NoPath), "no forwarding through b yet");
}

#[test]
fn a_lossy_link_still_delivers_link_messages_in_time() {
    let mut net = SimNet::new(3);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let mut config = lossless();
    config.loss = Ppm::new(200_000).unwrap();
    config.base_delay = Duration::from_millis(20);
    net.connect(&a, &b, config).unwrap();
    let inbound = b.network().subscribe(&aspect());
    let to = b.register(&aspect());
    net.run_for(Duration::from_secs(5));
    let mut delivered = 0;
    for byte in 0..20_u8 {
        if now(a
            .network()
            .send(&to, Priority::Sync, Bytes::from(vec![byte; 8])))
        .is_ok()
        {
            delivered += 1;
        }
        net.run_for(Duration::from_secs(2));
    }
    net.run_for(Duration::from_secs(60));
    assert_eq!(delivered, 20, "every send was accepted");
    assert!(
        inbound.len() >= 15,
        "most arrive despite 20% loss: {}",
        inbound.len()
    );
}

#[test]
fn the_same_seed_gives_the_same_run() {
    let run = |seed| {
        let mut net = SimNet::new(seed);
        let a = net.add_node(InboundConfig::default()).unwrap();
        let b = net.add_node(InboundConfig::default()).unwrap();
        let mut config = lossless();
        config.loss = Ppm::new(300_000).unwrap();
        config.jitter = Duration::from_millis(50);
        net.connect(&a, &b, config).unwrap();
        let inbound = b.network().subscribe(&aspect());
        let to = b.register(&aspect());
        net.run_for(Duration::from_secs(5));
        let identity = a.network().local_identity();
        let mut accepted = Vec::new();
        for byte in 0..10_u8 {
            let sent = now(a
                .network()
                .send(&to, Priority::Bulk, Bytes::from(vec![byte; 4])));
            accepted.push(sent.is_ok());
            net.run_for(Duration::from_secs(1));
        }
        net.run_for(Duration::from_secs(30));
        (identity, accepted, inbound.len(), net.now())
    };
    assert_eq!(run(7), run(7));
    assert_ne!(run(7).0, run(8).0, "the seed picks the identities");
}

#[test]
fn a_lora_link_takes_airtime() {
    let mut net = SimNet::new(4);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let mut config = LinkConfig::new(64, 255);
    config.lora = Some(LoraParams::new(
        SpreadingFactor::new(9).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    ));
    net.connect(&a, &b, config).unwrap();
    let to = b.register(&aspect());
    let before = net.now();
    net.settle();
    assert!(net.now() > before, "the announce took time on air");
    assert!(a.network().max_payload(&to) > 0);
}
