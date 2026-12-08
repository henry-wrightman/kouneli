//! Store-and-forward's first stage over real engines (spec §12, ADR 0012):
//! the sender's node holds a message for a recipient out of range, and
//! sends it again when the recipient's newer announce arrives.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Delivery, Inbound, InboundConfig, Network, Priority, SendOptions};
use kouneli_sim::{LinkConfig, SimNet, SimNode};

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3_600);

fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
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

fn wired() -> LinkConfig {
    LinkConfig::new(64, 500)
}

/// Copies waiting on `inbound`.
fn copies(inbound: &Inbound) -> usize {
    std::iter::from_fn(|| inbound.try_recv()).count()
}

/// `a` and `b` side by side, `b` with a stream on its destination, which
/// `a` has heard.
fn side_by_side(net: &mut SimNet) -> (SimNode, SimNode, Inbound) {
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    net.connect(&a, &b, wired()).unwrap();
    let at_b = b.network().subscribe(&aspect());
    b.register(&aspect());
    assert!(net.settle());
    (a, b, at_b)
}

fn held(a: &SimNode, b: &SimNode, hold: Duration) -> kouneli_core::SendReceipt {
    let to = b.register(&aspect());
    let options = SendOptions::new().hold(hold);
    now(a.network().send_with(
        &to,
        Priority::Payment,
        Bytes::from_static(b"spend"),
        &options,
    ))
    .unwrap()
}

fn apart(net: &mut SimNet, a: &SimNode, b: &SimNode, in_range: bool) {
    assert!(net.set_in_range(a, b, in_range));
    assert!(net.set_in_range(b, a, in_range));
}

#[test]
fn a_recipient_that_comes_back_over_more_hops_gets_the_message() {
    let mut net = SimNet::new(11);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let relay = net.add_transport_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    net.connect(&a, &b, wired()).unwrap();
    net.connect(&a, &relay, wired()).unwrap();
    net.connect(&relay, &b, wired()).unwrap();
    let at_b = b.network().subscribe(&aspect());
    b.register(&aspect());
    assert!(net.settle());

    // b leaves a's range but stays in the relay's, so a's direct path goes
    // stale while it lives.
    apart(&mut net, &a, &b, false);
    let receipt = held(&a, &b, HOUR);
    net.run_for(MINUTE);
    assert_eq!(receipt.delivery(), Delivery::Pending);
    assert_eq!(copies(&at_b), 0);
    // b's next announce reaches a through the relay, over one more hop.
    net.run_for(10 * MINUTE);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    assert_eq!(copies(&at_b), 1);
    assert_eq!(a.network().backend().engine().held(), 0);
}

#[test]
fn store_1_a_recipient_that_never_comes_back_is_never_sent_to_after() {
    let mut net = SimNet::new(12);
    let (a, b, at_b) = side_by_side(&mut net);
    apart(&mut net, &a, &b, false);
    let receipt = held(&a, &b, HOUR);
    net.run_for(HOUR - MINUTE);
    assert_eq!(receipt.delivery(), Delivery::Pending);
    net.run_for(2 * MINUTE);
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert_eq!(a.network().backend().engine().held(), 0);
    apart(&mut net, &a, &b, true);
    net.run_for(HOUR);
    assert_eq!(copies(&at_b), 0, "never sent after the hold ends");
}

#[test]
fn a_lost_proof_means_a_second_copy_and_then_delivered() {
    let mut net = SimNet::new(13);
    let (a, b, at_b) = side_by_side(&mut net);
    // a reaches b, but b's proofs and announces don't get back.
    assert!(net.set_in_range(&b, &a, false));
    let receipt = held(&a, &b, HOUR);
    net.run_for(MINUTE);
    assert_eq!((copies(&at_b), receipt.delivery()), (1, Delivery::Pending));
    assert!(net.set_in_range(&b, &a, true));
    net.run_for(10 * MINUTE);
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    assert_eq!(copies(&at_b), 1, "the second copy");
}

#[test]
fn a_recipient_that_never_proves_gets_sixteen_copies_at_most() {
    let mut net = SimNet::new(14);
    let (a, b, at_b) = side_by_side(&mut net);
    b.network().backend().engine().set_prove_deliveries(false);
    let receipt = held(&a, &b, 24 * HOUR);
    net.run_for(12 * HOUR);
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert_eq!(copies(&at_b), 16);
}

#[test]
fn store_1_closing_the_node_ends_what_it_holds() {
    let mut net = SimNet::new(15);
    let (a, b, _at_b) = side_by_side(&mut net);
    apart(&mut net, &a, &b, false);
    let receipt = held(&a, &b, HOUR);
    a.network().close();
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert_eq!(a.network().backend().engine().held(), 0);
}
