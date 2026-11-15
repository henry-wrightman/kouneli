//! A transport node on real sockets (decision register D39, D40, D42): two
//! nodes that share no connection talk through a relay over TCP, by single
//! packets and then by links.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use ami_core::{Aspect, Destination, InboundConfig, Network, Priority, SendError};
use ami_iface::{Interface, TcpConfig, connect_tcp, listen_tcp};
use ami_node::IdentityKeys;
use ami_runner::{Node, NodeOptions};
use bytes::Bytes;
use tokio::time::{sleep, timeout};

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn node(transport: bool) -> Node {
    let options = NodeOptions::default().transport(transport);
    Node::start_with(
        IdentityKeys::generate().unwrap(),
        InboundConfig::default(),
        options,
    )
    .unwrap()
}

fn aspect() -> Aspect {
    Aspect::new("kizuna.zone").unwrap()
}

/// Joins `a` and `b` with one TCP connection.
async fn join(a: &Node, b: &Node) {
    let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
        .await
        .unwrap();
    let addr = acceptor.local_addr().unwrap();
    let b_id = b.interface_id();
    let accepting = tokio::spawn(async move { acceptor.accept(b_id).await });
    let dialled: Interface = connect_tcp(a.interface_id(), addr, TcpConfig::default())
        .await
        .unwrap();
    a.add_interface(dialled).unwrap();
    b.add_interface(accepting.await.unwrap().unwrap()).unwrap();
}

/// Waits until `node` has a path to `to`, for at most ten seconds.
async fn reachable(node: &Node, to: &Destination) {
    for _ in 0..1_000 {
        if node.knows_path(to) {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("no path within ten seconds");
}

#[test]
fn a_relay_carries_messages_both_ways() {
    run(async {
        let (a, relay, b) = (node(false), node(true), node(false));
        assert!(relay.is_transport() && !a.is_transport());
        join(&a, &relay).await;
        join(&relay, &b).await;
        let (at_a, at_b) = (
            a.network().subscribe(&aspect()),
            b.network().subscribe(&aspect()),
        );
        let (to_a, to_b) = (a.register(&aspect()), b.register(&aspect()));
        reachable(&a, &to_b).await;
        reachable(&b, &to_a).await;
        a.network()
            .send(&to_b, Priority::Consensus, Bytes::from_static(b"vote"))
            .await
            .unwrap();
        b.network()
            .send(&to_a, Priority::Payment, Bytes::from_static(b"receipt"))
            .await
            .unwrap();
        let wait = Duration::from_secs(10);
        let got = timeout(wait, at_b.recv()).await.unwrap().unwrap();
        assert_eq!(got.payload, Bytes::from_static(b"vote"));
        let got = timeout(wait, at_a.recv()).await.unwrap().unwrap();
        assert_eq!(got.payload, Bytes::from_static(b"receipt"));
        // Each first send went as a single packet and started a link: two
        // packets and two link requests through the relay (D42).
        assert_eq!(relay.inspect(|engine| engine.forwarded()), 4);
        let peer = b.network().local_identity();
        for _ in 0..1_000 {
            if a.network().link_quality(&peer).is_some() {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(
            a.network().link_quality(&peer).is_some(),
            "a link across it"
        );
        assert_eq!(relay.inspect(|engine| engine.relay_links()), 2);
    });
}

#[test]
fn an_end_node_in_the_middle_carries_nothing() {
    run(async {
        let (a, middle, b) = (node(false), node(false), node(false));
        join(&a, &middle).await;
        join(&middle, &b).await;
        let to_b = b.register(&aspect());
        reachable(&middle, &to_b).await;
        // The middle node heard b's announce; a relay would have passed it
        // on by now.
        sleep(Duration::from_millis(200)).await;
        let sent = a
            .network()
            .send(&to_b, Priority::Bulk, Bytes::from_static(b"m"))
            .await;
        assert_eq!(sent, Err(SendError::NoPath));
    });
}
