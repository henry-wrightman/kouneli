//! Group delivery's stage 2 keys over LoRa (ADR 0016 part 1, D87): a
//! committee on one shared channel, every node offering *groups* and
//! defining the committee, ends with every member holding every other's key
//! and expected by every other, collisions and resends included.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use kouneli_core::{Aspect, Destination, InboundConfig, Network};
use kouneli_node::{Capabilities, Millis};
use kouneli_sim::{
    Access, AirConfig, AirRadioConfig, Bandwidth, CodingRate, LoraParams, Ppm, SimNet, SimNode,
    SpreadingFactor,
};

fn millis(net: &SimNet) -> Millis {
    Millis(u64::try_from(net.now().as_millis()).unwrap())
}

/// `size` nodes offering *groups*, all in range on one SF7 channel, each
/// with a destination, joining a few seconds apart.
fn committee(size: usize) -> (SimNet, Vec<SimNode>, Vec<Destination>) {
    let mut net = SimNet::new(43);
    let nodes: Vec<SimNode> = (0..size)
        .map(|_| net.add_node(InboundConfig::default()).unwrap())
        .collect();
    let aspect = Aspect::new("sim.committee").unwrap();
    let members = nodes.iter().map(|n| n.register(&aspect)).collect();
    let lora = LoraParams::new(
        SpreadingFactor::new(7).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    );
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
        let now = millis(&net);
        let backend = node.network().backend();
        backend.engine().set_kouneli_mode(Capabilities::GROUPS, now);
        net.join_air(node, air, AirRadioConfig::rnode(64, 64))
            .unwrap();
        net.run_for(Duration::from_secs(3));
    }
    assert!(net.settle());
    (net, nodes, members)
}

#[test]
fn a_committee_of_8_on_lora_exchanges_every_key() {
    let (mut net, nodes, members) = committee(8);
    let groups: Vec<_> = nodes
        .iter()
        .map(|n| n.network().define_group(&members).unwrap())
        .collect();
    let group = groups[0];
    assert!(groups.iter().all(|g| *g == group));
    // Long enough for two rounds of hourly resends, should collisions lose
    // some.
    net.run_for(Duration::from_secs(2 * 3_600 + 60));
    let now = millis(&net);
    for (i, node) in nodes.iter().enumerate() {
        let engine = node.network().backend().engine();
        let mut others = members.clone();
        others.remove(i);
        others.sort();
        let mut expected = engine.group_expected(&group, now);
        expected.sort();
        assert_eq!(expected, others, "node {i} expects");
        assert_eq!(engine.group_keys_held(&group), 7, "node {i} holds");
    }
    // Kouneli mode stays apart from streams, and forgetting the group at one
    // node forgets its keys.
    nodes[0].network().forget_group(&group);
    let engine = nodes[0].network().backend().engine();
    assert_eq!(engine.group_keys_held(&group), 0);
    assert_eq!(engine.kouneli_mode_dropped(), 0);
}
