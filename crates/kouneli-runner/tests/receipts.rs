//! Send receipts through a running node (spec §12, decision register D61):
//! a receiver's proof settles a single packet's receipt, and stopping the
//! node settles whatever still waits as unconfirmed.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::future::Future;
use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Delivery, InboundConfig, Network, Priority, SendError, SendReceipt};
use kouneli_iface::{TcpConfig, connect_tcp, listen_tcp};
use kouneli_runner::NodeOptions;
use support::TestNode;
use tokio::time::{sleep, timeout};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// `a` and `b` joined over TCP, with `b`'s destination registered and
/// subscribed. A first send to it goes as a single packet.
async fn pair(
    b_proves: bool,
) -> (
    TestNode,
    TestNode,
    kouneli_core::Destination,
    kouneli_core::Inbound,
) {
    let a = support::start_with(InboundConfig::default(), NodeOptions::default());
    let b_options = NodeOptions::default().prove_deliveries(b_proves);
    let b = support::start_with(InboundConfig::default(), b_options);
    let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
        .await
        .unwrap();
    let addr = acceptor.local_addr().unwrap();
    let b_id = b.interface_id();
    let accepting = tokio::spawn(async move { acceptor.accept(b_id).await });
    let dialled = connect_tcp(a.interface_id(), addr, TcpConfig::default())
        .await
        .unwrap();
    a.add_interface(dialled).unwrap();
    b.add_interface(accepting.await.unwrap().unwrap()).unwrap();
    let aspect = Aspect::new("ithrane.zone").unwrap();
    let to_b = b.register(&aspect);
    let stream = b.network().subscribe(&aspect);
    (a, b, to_b, stream)
}

/// Sends until `to` has a path, for at most ten seconds.
async fn send(from: &TestNode, to: &kouneli_core::Destination) -> SendReceipt {
    for _ in 0..1_000 {
        match from
            .network()
            .send(to, Priority::Payment, Bytes::from_static(b"m"))
            .await
        {
            Err(SendError::NoPath) => sleep(Duration::from_millis(10)).await,
            result => return result.unwrap(),
        }
    }
    panic!("no path within ten seconds");
}

#[test]
fn a_proven_send_is_delivered() {
    run(async {
        let (a, _b, to_b, _stream) = pair(true).await;
        let receipt = send(&a, &to_b).await;
        let settled = timeout(Duration::from_secs(5), receipt.delivered()).await;
        assert_eq!(settled, Ok(Delivery::Delivered));
    });
}

#[test]
fn stopping_a_node_leaves_its_waiting_receipts_unconfirmed() {
    run(async {
        let (a, _b, to_b, _stream) = pair(false).await;
        let receipt = send(&a, &to_b).await;
        assert_eq!(receipt.delivery(), Delivery::Pending);
        a.shutdown();
        let settled = timeout(Duration::from_secs(5), receipt.delivered()).await;
        assert_eq!(settled, Ok(Delivery::Unconfirmed));
    });
}
