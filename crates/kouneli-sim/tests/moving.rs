//! A destination that moves (spec §8, D83): its newer announce, heard over
//! more hops, replaces live paths, so relays pass it on and sends follow.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use bytes::Bytes;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use kouneli_core::{Aspect, Delivery, InboundConfig, Network, Priority};
use kouneli_sim::{LinkConfig, SimNet};

#[test]
fn a_relay_follows_a_destination_that_moved_and_so_does_the_sender() {
    let mut net = SimNet::new(21);
    let inbound = InboundConfig::default;
    let (a, b) = (
        net.add_node(inbound()).unwrap(),
        net.add_node(inbound()).unwrap(),
    );
    let r1 = net.add_transport_node(inbound()).unwrap();
    let r2 = net.add_transport_node(inbound()).unwrap();
    for (x, y) in [(&a, &r1), (&r1, &b), (&r1, &r2), (&r2, &b)] {
        net.connect(x, y, LinkConfig::new(64, 500)).unwrap();
    }
    let aspect = Aspect::new("ithrane.zone").unwrap();
    let at_b = b.network().subscribe(&aspect);
    let to = b.register(&aspect);
    assert!(net.settle());
    // b moves out of r1's range, and its next announce reaches r1 through
    // r2 only, over one more hop than r1's live path.
    assert!(net.set_in_range(&r1, &b, false) && net.set_in_range(&b, &r1, false));
    net.run_for(Duration::from_secs(11 * 60));
    let mut send = pin!(
        a.network()
            .send(&to, Priority::Payment, Bytes::from_static(b"m"))
    );
    let Poll::Ready(receipt) = send.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("a send is ready at once");
    };
    let receipt = receipt.unwrap();
    net.run_for(Duration::from_secs(60));
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    assert!(at_b.try_recv().is_some());
}
