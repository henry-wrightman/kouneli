//! Nodes on a shared LoRa channel (D82, D85): real engines, one radio each,
//! every frame heard by every radio in range, packets up to the MTU sent in
//! LoRa-sized parts as an RNode does.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Delivery, Inbound, InboundConfig, Network, Priority, SendReceipt};
use kouneli_iface::rnode::packet_airtime;
use kouneli_node::GROUP_PROOF_LEN;
use kouneli_sim::{
    Access, AirConfig, AirId, AirRadioConfig, Bandwidth, CodingRate, ConnectError, DutyCycleLimit,
    LoraParams, Ppm, SimNet, SimNode, SpreadingFactor,
};

fn lora() -> LoraParams {
    let sf = SpreadingFactor::new(7).unwrap();
    LoraParams::new(sf, Bandwidth::Khz125, CodingRate::Cr4_5)
}

fn channel(net: &mut SimNet) -> AirId {
    let access = Access::ListenFirst {
        slot: Duration::from_millis(25),
        max_backoff_slots: 32,
    };
    net.add_air(AirConfig {
        lora: lora(),
        access,
    })
    .unwrap()
}

/// Puts each node on `air`, a few seconds apart, as real nodes start.
fn join(net: &mut SimNet, air: AirId, nodes: &[&SimNode]) {
    for node in nodes {
        net.join_air(node, air, AirRadioConfig::rnode(32, 32))
            .unwrap();
        net.run_for(Duration::from_secs(3));
    }
}

fn in_range(net: &mut SimNet, air: AirId, a: &SimNode, b: &SimNode) {
    assert!(net.set_air_range(air, a, b, Some(Ppm::ZERO)));
}

fn aspect() -> Aspect {
    Aspect::new("sim.lora").unwrap()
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

fn send(from: &SimNode, to: &SimNode) -> SendReceipt {
    let to = to.register(&aspect());
    let payload = Bytes::from_static(b"over the air");
    now(from.network().send(&to, Priority::Payment, payload)).unwrap()
}

fn got(inbound: &Inbound) -> usize {
    std::iter::from_fn(|| inbound.try_recv()).count()
}

#[test]
fn two_nodes_on_one_channel_hear_each_other_and_prove_delivery() {
    let mut net = SimNet::new(31);
    let (a, b) = (
        net.add_node(InboundConfig::default()).unwrap(),
        net.add_node(InboundConfig::default()).unwrap(),
    );
    let air = channel(&mut net);
    let at_b = b.network().subscribe(&aspect());
    b.register(&aspect());
    in_range(&mut net, air, &a, &b);
    join(&mut net, air, &[&a, &b]);
    assert!(net.settle());
    let receipt = send(&a, &b);
    assert!(net.settle());
    assert_eq!((receipt.delivery(), got(&at_b)), (Delivery::Delivered, 1));
    let stats = net.air_stats(air, &a).unwrap();
    assert!(
        stats.transmitted >= 2,
        "an announce and the message, at least"
    );
    assert!(stats.airtime >= lora().time_on_air(100).unwrap());
}

#[test]
fn a_transport_node_relays_between_nodes_that_cant_hear_each_other() {
    let mut net = SimNet::new(32);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let relay = net.add_transport_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let air = channel(&mut net);
    let at_b = b.network().subscribe(&aspect());
    b.register(&aspect());
    in_range(&mut net, air, &a, &relay);
    in_range(&mut net, air, &relay, &b);
    join(&mut net, air, &[&a, &relay, &b]);
    net.run_for(Duration::from_secs(60));
    let receipt = send(&a, &b);
    net.run_for(Duration::from_secs(60));
    assert_eq!((receipt.delivery(), got(&at_b)), (Delivery::Delivered, 1));
    assert!(net.air_stats(air, &relay).unwrap().transmitted >= 2);
}

#[test]
fn a_node_out_of_everyones_range_hears_nothing() {
    let mut net = SimNet::new(33);
    let (a, b) = (
        net.add_node(InboundConfig::default()).unwrap(),
        net.add_node(InboundConfig::default()).unwrap(),
    );
    let air = channel(&mut net);
    a.register(&aspect());
    join(&mut net, air, &[&a, &b]);
    assert!(net.settle());
    assert_eq!(net.air_stats(air, &b).unwrap().heard, 0);
    assert!(net.air_stats(air, &a).unwrap().transmitted >= 1);
}

#[test]
fn joining_is_checked() {
    let mut net = SimNet::new(34);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let air = channel(&mut net);
    let radio = AirRadioConfig::new(8, 8);
    net.join_air(&a, air, radio).unwrap();
    assert_eq!(net.join_air(&a, air, radio), Err(ConnectError::Nodes));
    let mut other = SimNet::new(35);
    let stranger = other.add_node(InboundConfig::default()).unwrap();
    assert_eq!(
        net.join_air(&stranger, air, radio),
        Err(ConnectError::Nodes)
    );
    let b = net.add_node(InboundConfig::default()).unwrap();
    let bad = AirRadioConfig::new(0, 8);
    assert!(matches!(
        net.join_air(&b, air, bad),
        Err(ConnectError::Config(_))
    ));
    assert!(!net.set_air_range(air, &a, &stranger, Some(Ppm::ZERO)));
    assert!(net.air_stats(air, &stranger).is_none());
}

#[test]
fn a_radio_heard_by_no_one_sends_its_whole_backlog_before_the_network_settles() {
    // Its first frame ends unheard; the radio must still free up for the
    // next one then, not at the node's next timer.
    let mut net = SimNet::new(36);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let air = channel(&mut net);
    a.register(&aspect());
    a.register(&Aspect::new("sim.other").unwrap());
    net.join_air(&a, air, AirRadioConfig::rnode(1, 1)).unwrap();
    assert!(net.settle());
    assert_eq!(net.air_stats(air, &a).unwrap().transmitted, 2);
    assert!(
        net.now() < Duration::from_secs(2),
        "settled at {:?}",
        net.now()
    );
}

#[test]
fn a_range_set_after_joining_applies_at_once() {
    let mut net = SimNet::new(37);
    let (a, b) = (
        net.add_node(InboundConfig::default()).unwrap(),
        net.add_node(InboundConfig::default()).unwrap(),
    );
    let air = channel(&mut net);
    b.register(&aspect());
    join(&mut net, air, &[&a, &b]);
    let heard = |net: &SimNet| net.air_stats(air, &a).unwrap().heard;
    assert_eq!(heard(&net), 0);
    in_range(&mut net, air, &a, &b);
    net.run_for(Duration::from_secs(11 * 60));
    let before = heard(&net);
    assert!(before >= 1, "b's next announce");
    assert!(net.set_air_range(air, &a, &b, None));
    net.run_for(Duration::from_secs(11 * 60));
    assert_eq!(heard(&net), before);
}

#[test]
fn a_radio_on_a_channel_gives_its_node_the_channels_timing() {
    let mut net = SimNet::new(9);
    let air = channel(&mut net);
    let (a, b) = (
        net.add_node(InboundConfig::default()).unwrap(),
        net.add_node(InboundConfig::default()).unwrap(),
    );
    let mut limited = AirRadioConfig::rnode(32, 32);
    limited.turnaround = Duration::from_millis(30);
    limited.duty_cycle = Some(DutyCycleLimit {
        window: Duration::from_secs(3_600),
        max_share: Ppm::new(10_000).unwrap(),
        history_capacity: 1_024,
    });
    net.join_air(&a, air, AirRadioConfig::rnode(32, 32))
        .unwrap();
    net.join_air(&b, air, limited).unwrap();
    let timing = |node: &SimNode| {
        let engine = node.network().backend().engine();
        engine
            .air_timing(kouneli_types::InterfaceId::new(1))
            .unwrap()
    };
    let expected = packet_airtime(&lora(), GROUP_PROOF_LEN).unwrap();
    let a = timing(&a);
    assert_eq!(a.proof_airtime(), expected);
    assert_eq!(a.turnaround(), Duration::from_millis(50));
    assert_eq!(a.max_backoff(), Duration::from_millis(25 * 32));
    assert_eq!(a.hourly_allowance(), None);
    let b = timing(&b);
    assert_eq!(b.hourly_allowance(), Some(Duration::from_secs(36)));
    assert_eq!(b.turnaround(), Duration::from_millis(30), "the radio's own");
}
