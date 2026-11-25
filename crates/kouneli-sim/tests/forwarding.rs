//! Transport nodes in the simulator (decision register D37, D39, D42):
//! messages cross relays through the section 12 API, by single packets and
//! then by links, and settling waits for relayed announces.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_core::{Aspect, InboundConfig, Network, Priority, SendError};
use kouneli_sim::{LinkConfig, SimNet};
use bytes::Bytes;

fn aspect() -> Aspect {
    Aspect::new("sim.zone").unwrap()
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
fn messages_cross_two_relays_both_ways() {
    let mut net = SimNet::new(7);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let r1 = net.add_transport_node(InboundConfig::default()).unwrap();
    let r2 = net.add_transport_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    for (left, right) in [(&a, &r1), (&r1, &r2), (&r2, &b)] {
        net.connect(left, right, LinkConfig::new(64, 500)).unwrap();
    }
    let at_a = a.network().subscribe(&aspect());
    let at_b = b.network().subscribe(&aspect());
    let to_a = a.register(&aspect());
    let to_b = b.register(&aspect());
    assert!(net.settle(), "relayed announces spread before it settles");
    now(a
        .network()
        .send(&to_b, Priority::Consensus, Bytes::from_static(b"vote")))
    .unwrap();
    now(b
        .network()
        .send(&to_a, Priority::Payment, Bytes::from_static(b"receipt")))
    .unwrap();
    assert!(net.settle());
    assert_eq!(
        at_b.try_recv().unwrap().payload,
        Bytes::from_static(b"vote")
    );
    assert_eq!(
        at_a.try_recv().unwrap().payload,
        Bytes::from_static(b"receipt")
    );
    // The first sends opened links across both relays (D42), which carry
    // the next messages.
    let peer = b.network().local_identity();
    assert!(
        a.network().link_quality(&peer).is_some(),
        "a link two relays long"
    );
    now(a
        .network()
        .send(&to_b, Priority::Consensus, Bytes::from_static(b"again")))
    .unwrap();
    assert!(net.settle());
    assert_eq!(
        at_b.try_recv().unwrap().payload,
        Bytes::from_static(b"again")
    );
}

#[test]
fn an_end_node_in_the_middle_carries_nothing() {
    let mut net = SimNet::new(8);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let e = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    net.connect(&a, &e, LinkConfig::new(64, 500)).unwrap();
    net.connect(&e, &b, LinkConfig::new(64, 500)).unwrap();
    let to_b = b.register(&aspect());
    assert!(net.settle());
    let sent = now(a
        .network()
        .send(&to_b, Priority::Bulk, Bytes::from_static(b"m")));
    assert_eq!(sent.err(), Some(SendError::NoPath));
}
