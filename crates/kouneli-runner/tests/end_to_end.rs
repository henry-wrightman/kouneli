//! Nodes talking over real sockets (spec §12, decision register D11, D33):
//! the engine driven on Tokio, over TCP and UDP on the loopback address.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, InboundConfig, Network, Priority, SendError};
use kouneli_iface::{Interface, TcpConfig, connect_tcp, listen_tcp, open_udp};
use kouneli_runner::{Node, NodeOptions};
use support::TestNode;
use tokio::time::{sleep, timeout};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn node() -> TestNode {
    support::start_with(InboundConfig::default(), NodeOptions::default())
}

fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
}

/// A TCP connection between `a` and `b`, as one interface on each.
async fn tcp(a: &Node, b: &Node) -> (Interface, Interface) {
    let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
        .await
        .unwrap();
    let addr = acceptor.local_addr().unwrap();
    let b_id = b.interface_id();
    let accepting = tokio::spawn(async move { acceptor.accept(b_id).await });
    let dialled = connect_tcp(a.interface_id(), addr, TcpConfig::default())
        .await
        .unwrap();
    (dialled, accepting.await.unwrap().unwrap())
}

/// Sends until `to` has a path, for at most ten seconds.
async fn send_when_reachable(from: &Node, to: &kouneli_core::Destination, payload: &'static [u8]) {
    for _ in 0..1_000 {
        match from
            .network()
            .send(to, Priority::Consensus, Bytes::from_static(payload))
            .await
        {
            Err(SendError::NoPath) => sleep(Duration::from_millis(10)).await,
            result => {
                result.unwrap();
                return;
            }
        }
    }
    panic!("no path within ten seconds");
}

#[test]
fn two_nodes_talk_over_tcp_both_ways() {
    run(async {
        let (a, b) = (node(), node());
        let (on_a, on_b) = tcp(&a, &b).await;
        a.add_interface(on_a).unwrap();
        b.add_interface(on_b).unwrap();
        let to_b = b.register(&aspect());
        let to_a = a.register(&aspect());
        let (at_a, at_b) = (
            a.network().subscribe(&aspect()),
            b.network().subscribe(&aspect()),
        );
        assert_eq!(a.network().max_payload(&to_b), 382);
        assert!(!a.knows_path(&kouneli_core::Destination::from_bytes([3; 16])));
        send_when_reachable(&a, &to_b, b"vote").await;
        assert!(a.knows_path(&to_b));
        let got = timeout(Duration::from_secs(5), at_b.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (got.class, got.payload),
            (Priority::Consensus, Bytes::from_static(b"vote"))
        );
        send_when_reachable(&b, &to_a, b"ack").await;
        let got = timeout(Duration::from_secs(5), at_a.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.payload, Bytes::from_static(b"ack"));
        // Over one point-to-point link, what one sends the other takes.
        for _ in 0..500 {
            let ((a_sent, a_got), (b_sent, b_got)) = (a.traffic(), b.traffic());
            if a_sent == b_got && b_sent == a_got {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        let ((a_sent, a_got), (b_sent, b_got)) = (a.traffic(), b.traffic());
        assert!(a_sent > 0 && b_sent > 0);
        assert_eq!((a_sent, b_sent), (b_got, a_got));
    });
}

#[test]
fn later_messages_go_over_the_link_the_first_one_opened() {
    run(async {
        let (a, b) = (node(), node());
        let (on_a, on_b) = tcp(&a, &b).await;
        a.add_interface(on_a).unwrap();
        b.add_interface(on_b).unwrap();
        let to_b = b.register(&aspect());
        let at_b = b.network().subscribe(&aspect());
        send_when_reachable(&a, &to_b, b"one").await;
        for _ in 0..500 {
            if a.network()
                .link_quality(&b.network().local_identity())
                .is_some()
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(
            a.network()
                .link_quality(&b.network().local_identity())
                .is_some()
        );
        send_when_reachable(&a, &to_b, b"two").await;
        let mut got = Vec::new();
        for _ in 0..2 {
            let message = timeout(Duration::from_secs(5), at_b.recv())
                .await
                .unwrap()
                .unwrap();
            got.push(message.payload);
        }
        assert_eq!(
            got,
            [Bytes::from_static(b"one"), Bytes::from_static(b"two")]
        );
        let singles = b.inspect(|engine| engine.seen());
        assert_eq!(singles, 1, "only the first went as a single packet");
    });
}

#[test]
fn two_nodes_talk_over_udp() {
    run(async {
        let (a, b) = (node(), node());
        let (a_addr, b_addr) = (free_udp_port(), free_udp_port());
        a.add_interface(open_udp(a.interface_id(), a_addr, b_addr).await.unwrap())
            .unwrap();
        b.add_interface(open_udp(b.interface_id(), b_addr, a_addr).await.unwrap())
            .unwrap();
        let to_b = b.register(&aspect());
        let at_b = b.network().subscribe(&aspect());
        send_when_reachable(&a, &to_b, b"over udp").await;
        let got = timeout(Duration::from_secs(5), at_b.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.payload, Bytes::from_static(b"over udp"));
    });
}

#[test]
fn a_closed_connection_is_forgotten_with_its_links() {
    run(async {
        let (a, b) = (node(), node());
        let (on_a, on_b) = tcp(&a, &b).await;
        a.add_interface(on_a).unwrap();
        b.add_interface(on_b).unwrap();
        let to_b = b.register(&aspect());
        send_when_reachable(&a, &to_b, b"m").await;
        for _ in 0..500 {
            if b.interfaces() == 1 && b.inspect(|engine| engine.links()) == 1 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(b.inspect(|engine| engine.links()), 1);
        a.shutdown();
        for _ in 0..500 {
            if b.interfaces() == 0 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(b.interfaces(), 0);
        assert_eq!(b.inspect(|engine| engine.links()), 0);
    });
}

#[test]
fn a_shut_down_node_refuses_sends_and_interfaces() {
    run(async {
        let (a, b) = (node(), node());
        let (on_a, _on_b) = tcp(&a, &b).await;
        let to_b = b.register(&aspect());
        a.shutdown();
        assert!(a.add_interface(on_a).is_err());
        assert_eq!(
            a.network()
                .send(&to_b, Priority::Bulk, Bytes::from_static(b"m"))
                .await
                .err(),
            Some(SendError::Closed)
        );
    });
}

#[test]
fn an_interface_whose_id_is_in_use_is_refused() {
    run(async {
        let (a, b) = (node(), node());
        let (first, _keep) = tcp(&a, &b).await;
        let id = first.id();
        a.add_interface(first).unwrap();
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        let addr = acceptor.local_addr().unwrap();
        let accepting =
            tokio::spawn(async move { acceptor.accept(kouneli_iface::InterfaceId::new(9)).await });
        let again = connect_tcp(id, addr, TcpConfig::default()).await.unwrap();
        let _accepted = accepting.await.unwrap().unwrap();
        a.add_interface(again).unwrap();
        for _ in 0..500 {
            if a.interfaces_refused() == 1 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!((a.interfaces(), a.interfaces_refused()), (1, 1));
        assert_eq!(a.frames_dropped(), 0);
    });
}

#[test]
fn dropping_a_node_shuts_it_down_and_closes_its_connections() {
    run(async {
        let (a, b) = (node(), node());
        let (on_a, on_b) = tcp(&a, &b).await;
        a.add_interface(on_a).unwrap();
        b.add_interface(on_b).unwrap();
        let to_b = b.register(&aspect());
        send_when_reachable(&a, &to_b, b"m").await;
        let kept = a.network();
        drop(a);
        for _ in 0..500 {
            if b.interfaces() == 0 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(b.interfaces(), 0);
        assert_eq!(
            kept.send(&to_b, Priority::Bulk, Bytes::from_static(b"m"))
                .await
                .err(),
            Some(SendError::Closed)
        );
    });
}

#[test]
fn a_listening_node_accepts_and_a_dialling_node_reconnects() {
    run(async {
        let (a, b) = (node(), node());
        let any = "127.0.0.1:0".parse().unwrap();
        let addr = b.listen(any, TcpConfig::default()).await.unwrap();
        a.dial(addr, TcpConfig::default());
        let to_b = b.register(&aspect());
        let at_b = b.network().subscribe(&aspect());
        send_when_reachable(&a, &to_b, b"one").await;
        let got = timeout(Duration::from_secs(5), at_b.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.payload, Bytes::from_static(b"one"));
        drop(b);
        for _ in 0..500 {
            if a.interfaces() == 0
                && connect_tcp(a.interface_id(), addr, TcpConfig::default())
                    .await
                    .is_err()
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(a.interfaces(), 0);
        assert!(
            connect_tcp(a.interface_id(), addr, TcpConfig::default())
                .await
                .is_err(),
            "the listener stopped with its node"
        );
        let c = node();
        assert_eq!(c.listen(addr, TcpConfig::default()).await.unwrap(), addr);
        let to_c = c.register(&aspect());
        let at_c = c.network().subscribe(&aspect());
        send_when_reachable(&a, &to_c, b"two").await;
        let got = timeout(Duration::from_secs(5), at_c.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.payload, Bytes::from_static(b"two"));
    });
}

#[test]
fn a_shut_down_node_stops_dialling_and_listening() {
    run(async {
        let a = node();
        let raw = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        a.dial(raw.local_addr().unwrap(), TcpConfig::default());
        let (first, _) = timeout(Duration::from_secs(5), raw.accept())
            .await
            .unwrap()
            .unwrap();
        let bound = a
            .listen("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        assert_eq!(a.listening(), [bound]);
        a.shutdown();
        drop(first);
        assert!(
            timeout(Duration::from_millis(1_500), raw.accept())
                .await
                .is_err(),
            "no redial"
        );
        for _ in 0..500 {
            if a.listening().is_empty() {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(a.listening().is_empty());
        assert!(
            connect_tcp(a.interface_id(), bound, TcpConfig::default())
                .await
                .is_err()
        );
        assert!(
            a.listen("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
                .await
                .is_err()
        );
    });
}

#[test]
fn a_listener_keeps_accepting_and_a_live_connection_is_not_dialled_again() {
    run(async {
        let (a, b, c) = (node(), node(), node());
        let addr = b
            .listen("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        a.dial(addr, TcpConfig::default());
        c.dial(addr, TcpConfig::default());
        for _ in 0..500 {
            if b.interfaces() == 2 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(b.interfaces(), 2, "both dialled in");
        // Past the first redial wait: neither dialler connects again.
        sleep(Duration::from_millis(1_500)).await;
        assert_eq!((a.interfaces(), b.interfaces(), c.interfaces()), (1, 2, 1));
    });
}

/// A loopback address with a UDP port free a moment ago.
fn free_udp_port() -> SocketAddr {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}
