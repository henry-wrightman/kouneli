//! Kouneli mode as an option (ADR 0013, D90): off by default, and on, a node
//! offers *groups* and the nodes it reaches hear that it does.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::future::Future;
use std::time::Duration;

use kouneli_core::{InboundConfig, Network};
use kouneli_iface::{TcpConfig, connect_tcp, listen_tcp};
use kouneli_node::Capabilities;
use kouneli_runner::NodeOptions;
use support::TestNode;
use tokio::time::sleep;

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn node(options: NodeOptions) -> TestNode {
    support::start_with(InboundConfig::default(), options)
}

/// Connects `a` and `b` over TCP.
async fn connect(a: &TestNode, b: &TestNode) {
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
}

#[test]
fn kouneli_mode_is_off_by_default() {
    assert!(!NodeOptions::default().kouneli_mode);
    run(async {
        let plain = node(NodeOptions::default());
        assert!(plain.inspect(|e| e.kouneli_mode().is_empty() && e.kouneli_node().is_none()));
    });
}

#[test]
fn a_node_with_kouneli_mode_offers_groups_and_a_peer_with_it_hears_so() {
    run(async {
        let on = NodeOptions::default().kouneli_mode(true);
        let (a, b) = (node(on), node(on));
        assert_eq!(a.inspect(|e| e.kouneli_mode()), Capabilities::GROUPS);
        assert!(a.inspect(|e| e.kouneli_node().is_some()));
        connect(&a, &b).await;
        let a_identity = a.network().local_identity();
        for _ in 0..1_000 {
            if b.inspect(|e| e.peer_capabilities(&a_identity)) == Capabilities::GROUPS {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("b never heard that a offers groups");
    });
}
