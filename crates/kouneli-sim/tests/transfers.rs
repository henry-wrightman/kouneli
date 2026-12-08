//! Chunked transfers through the section 12 API over real engines (spec
//! §12, decision register D137): a payload many times a link message
//! arrives whole on the destination's stream, beyond a relay (D42) and over
//! a lossy link, and its receipt settles `Delivered`.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Delivery, Inbound, InboundConfig, Network, Priority, Urgency};
use kouneli_sim::{LinkConfig, Ppm, SimNet, SimNode};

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

fn payload(len: usize) -> Bytes {
    (0..len)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect::<Vec<u8>>()
        .into()
}

/// Sends `payload` from `a` to `b`'s destination, runs the network for up
/// to `limit`, and returns what `b`'s stream holds and the receipt.
fn transfer(
    net: &mut SimNet,
    a: &SimNode,
    b: &SimNode,
    at_b: &Inbound,
    payload: &Bytes,
    limit: Duration,
) -> (Vec<Bytes>, Delivery) {
    let to = b.register(&aspect());
    let receipt =
        now(a
            .network()
            .send_transfer(&to, Priority::Sync, payload.clone(), Urgency::Normal))
        .unwrap();
    let step = Duration::from_secs(1);
    let mut waited = Duration::ZERO;
    while receipt.delivery() == Delivery::Pending && waited < limit {
        net.run_for(step);
        waited = waited.saturating_add(step);
    }
    let got = std::iter::from_fn(|| at_b.try_recv())
        .map(|m| m.payload)
        .collect();
    (got, receipt.delivery())
}

#[test]
fn a_transfer_reaches_a_destination_beyond_a_relay() {
    let mut net = SimNet::new(21);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let relay = net.add_transport_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    net.connect(&a, &relay, wired()).unwrap();
    net.connect(&relay, &b, wired()).unwrap();
    let at_b = b.network().subscribe(&aspect());
    b.register(&aspect());
    assert!(net.settle());
    let sent = payload(100_000);
    let (got, delivery) = transfer(&mut net, &a, &b, &at_b, &sent, Duration::from_secs(120));
    assert_eq!(got, [sent]);
    assert_eq!(delivery, Delivery::Delivered);
}

#[test]
fn a_transfer_arrives_whole_over_a_lossy_link() {
    let mut net = SimNet::new(22);
    let a = net.add_node(InboundConfig::default()).unwrap();
    let b = net.add_node(InboundConfig::default()).unwrap();
    let mut config = wired();
    config.loss = Ppm::new(100_000).unwrap();
    config.base_delay = Duration::from_millis(20);
    config.jitter = Duration::from_millis(10);
    net.connect(&a, &b, config).unwrap();
    let at_b = b.network().subscribe(&aspect());
    b.register(&aspect());
    net.run_for(Duration::from_secs(5));
    let sent = payload(30_000);
    let (got, delivery) = transfer(&mut net, &a, &b, &at_b, &sent, Duration::from_secs(600));
    assert_eq!(got, [sent]);
    assert_eq!(delivery, Delivery::Delivered);
}
