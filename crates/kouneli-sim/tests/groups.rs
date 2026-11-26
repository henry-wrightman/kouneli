//! Group delivery's first stage over real engines (spec §12, ADR 0011, D76):
//! one copy to each member, the node's own destination left out by the
//! engine itself.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use bytes::Bytes;
use kouneli_core::{Aspect, Destination, InboundConfig, Network, Priority};
use kouneli_sim::{LinkConfig, SimNet};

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

#[test]
fn group_1_a_committee_send_reaches_every_other_member_once() {
    let mut net = SimNet::new(7);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let c = net.add_node(InboundConfig::default()).unwrap();
    net.connect(&a, &b, LinkConfig::new(64, 500)).unwrap();
    net.connect(&a, &c, LinkConfig::new(64, 500)).unwrap();
    let at_a = a.network().subscribe(&aspect());
    let at_b = b.network().subscribe(&aspect());
    let at_c = c.network().subscribe(&aspect());
    let committee: Vec<Destination> = [&a, &b, &c].iter().map(|n| n.register(&aspect())).collect();
    assert!(net.settle());

    let group = a.network().define_group(&committee).unwrap();
    let proposal = Bytes::from_static(b"proposal");
    let receipt = now(a
        .network()
        .send_group(&group, Priority::Consensus, proposal.clone()))
    .unwrap();
    let tried: Vec<Destination> = receipt.members().iter().map(|(to, _)| *to).collect();
    assert_eq!(tried, committee[1..], "a's own destination is left out");
    assert!(receipt.members().iter().all(|(_, result)| result.is_ok()));
    assert!(net.settle());

    for inbound in [&at_b, &at_c] {
        let got = inbound.try_recv().unwrap();
        assert_eq!(
            (got.class, got.payload),
            (Priority::Consensus, proposal.clone())
        );
        assert!(inbound.try_recv().is_none(), "one copy each");
    }
    assert!(at_a.try_recv().is_none());
}
