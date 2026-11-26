//! The simulator backend (decision register D29, D37): real `kouneli-node`
//! engines behind the section 12 API, over simulated links and time.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Destination, InboundConfig, Network, Priority, SendError};
use kouneli_sim::{
    Bandwidth, CodingRate, ConnectError, LinkConfig, LoraParams, Ppm, SimNet, SimNode,
    SpreadingFactor,
};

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
    assert!(net.settle());
    now(a
        .network()
        .send(&to, Priority::Consensus, Bytes::from_static(b"vote")))
    .unwrap();
    assert!(net.settle());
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
    assert!(net.settle());
    let sent = now(a
        .network()
        .send(&to_c, Priority::Bulk, Bytes::from_static(b"m")));
    assert_eq!(sent.err(), Some(SendError::NoPath), "b is an end node");
}

/// Runs until `from` has an open link to `to`'s node, sending once to start
/// it and trying again after each periodic announce if one was lost.
fn open_link(net: &mut SimNet, from: &SimNode, to: &SimNode, destination: &Destination) {
    let peer = to.network().local_identity();
    for _ in 0..4 {
        let _ = now(from
            .network()
            .send(destination, Priority::Bulk, Bytes::from_static(b"open")));
        net.run_for(Duration::from_secs(5));
        if from.network().link_quality(&peer).is_some() {
            return;
        }
        net.run_for(Duration::from_secs(600));
    }
    panic!("no link after four announce periods");
}

#[test]
fn every_link_message_arrives_over_a_lossy_link() {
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
    open_link(&mut net, &a, &b, &to);
    while inbound.try_recv().is_some() {}
    for byte in 0..20_u8 {
        now(a
            .network()
            .send(&to, Priority::Sync, Bytes::from(vec![byte; 8])))
        .unwrap();
        assert!(net.settle(), "settled once acknowledged");
    }
    let got: Vec<u8> = std::iter::from_fn(|| inbound.try_recv())
        .map(|m| m.payload[0])
        .collect();
    assert_eq!(
        got,
        (0..20).collect::<Vec<u8>>(),
        "each sent again until it arrived"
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
            net.run_for(Duration::from_millis(700));
        }
        net.run_for(Duration::from_secs(30));
        let got: Vec<Bytes> = std::iter::from_fn(|| inbound.try_recv())
            .map(|m| m.payload)
            .collect();
        (identity, accepted, got, net.link_stats(), net.now())
    };
    let first = run(7);
    assert_eq!(first, run(7));
    assert_ne!(first.0, run(8).0, "the seed picks the identities");
    assert!(
        first.3.iter().any(|stats| stats.lost > 0),
        "the run exercised loss"
    );
}

#[test]
fn res_1_frames_wait_in_the_node_while_the_link_is_full() {
    let mut net = SimNet::new(5);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let mut config = LinkConfig::new(2, 500);
    config.base_delay = Duration::from_millis(100);
    net.connect(&a, &b, config).unwrap();
    a.network().backend().engine().set_open_links(false);
    let inbound = b.network().subscribe(&aspect());
    let to = b.register(&aspect());
    assert!(net.settle());
    for byte in 0..11_u8 {
        now(a
            .network()
            .send(&to, Priority::Bulk, Bytes::from(vec![byte; 8])))
        .unwrap();
    }
    assert!(net.settle());
    assert_eq!(inbound.len(), 11);
    let refused: u64 = net.link_stats().iter().map(|stats| stats.queue_full).sum();
    assert_eq!(refused, 0, "no link was ever handed more than it holds");
}

#[test]
fn a_link_too_small_for_a_packet_is_refused() {
    let mut net = SimNet::new(4);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let mut lora = LinkConfig::new(64, 500);
    lora.lora = Some(LoraParams::new(
        SpreadingFactor::new(9).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    ));
    assert_eq!(
        net.connect(&a, &b, lora),
        Err(ConnectError::FrameLimit { max: 255 })
    );
    assert_eq!(
        net.connect(&a, &b, LinkConfig::new(64, 499)),
        Err(ConnectError::FrameLimit { max: 499 })
    );
    assert_eq!(net.connect(&a, &a, lossless()), Err(ConnectError::Nodes));
    let mut elsewhere = SimNet::new(4);
    elsewhere.add_node(InboundConfig::default()).unwrap();
    let stranger = elsewhere.add_node(InboundConfig::default()).unwrap();
    assert_eq!(
        net.connect(&a, &stranger, lossless()),
        Err(ConnectError::Nodes)
    );
    assert_eq!(
        net.connect(&stranger, &b, lossless()),
        Err(ConnectError::Nodes)
    );
    let texts = [
        ConnectError::Nodes.to_string(),
        ConnectError::NoRoom.to_string(),
        ConnectError::FrameLimit { max: 255 }.to_string(),
    ];
    assert_eq!(
        texts,
        [
            "those nodes can't be connected",
            "a node has no room for another interface",
            "frames of at most 255 bytes can't carry a packet",
        ]
    );
    assert!(net.connect(&a, &b, lossless()).is_ok());
}

#[test]
fn settling_waits_for_frames_in_flight_and_can_give_up() {
    let mut net = SimNet::new(6);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let mut config = lossless();
    config.base_delay = Duration::from_millis(100);
    net.connect(&a, &b, config).unwrap();
    a.network().backend().engine().set_open_links(false);
    let inbound = b.network().subscribe(&aspect());
    let to = b.register(&aspect());
    assert!(
        !net.settle_within(Duration::from_millis(50)),
        "the announce is still on its way"
    );
    assert!(net.settle());
    assert_eq!(net.now(), Duration::from_millis(100));
    now(a
        .network()
        .send(&to, Priority::Bulk, Bytes::from_static(b"m")))
    .unwrap();
    assert!(net.settle(), "only a single packet and its proof in flight");
    assert_eq!(inbound.len(), 1);
    // The packet arrives at 200 ms; `b` proves it by default (spec §12),
    // and its proof reaches `a` at 300 ms.
    assert_eq!(net.now(), Duration::from_millis(300));
}
