//! A view of a running node (decision register D41): what a tool such as
//! `kounelid`'s control socket sees, without keeping the node running.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::time::Duration;

use kouneli_core::{Aspect, InboundConfig, Network};
use kouneli_iface::{Interface, TcpConfig, connect_tcp, listen_tcp, open_udp};
use kouneli_runner::NodeOptions;
use support::TestNode;
use tokio::time::{sleep, timeout};

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn node() -> TestNode {
    support::start_with(InboundConfig::default(), NodeOptions::default())
}

#[test]
fn a_watch_sees_what_the_node_sees() {
    run(async {
        let node = node();
        let watch = node.watch();
        let bound = node
            .listen("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        assert_eq!(watch.listening(), [bound]);
        let aspect = Aspect::new("ithrane.zone").unwrap();
        assert_eq!(watch.register(&aspect), node.register(&aspect));
        assert_eq!(
            watch.network().local_identity(),
            node.network().local_identity()
        );
        assert!(!watch.inspect(|engine| engine.is_transport()));
        let peer = self::node();
        peer.register(&aspect);
        peer.dial(bound, TcpConfig::default());
        for _ in 0..500 {
            if watch.interfaces() == 1 && watch.traffic().1 > 0 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(watch.interfaces(), node.interfaces());
        assert_eq!(watch.interfaces(), 1);
        assert_eq!(watch.interfaces_refused(), node.interfaces_refused());
        assert_eq!(watch.frames_dropped(), node.frames_dropped());
        // Frames may still move between the two reads, so the node's later
        // totals are at least the watch's.
        let (sent, received) = watch.traffic();
        let (node_sent, node_received) = node.traffic();
        assert!(sent > 0, "the node announced on its new interface");
        assert!(received > 0, "and heard the peer's announce");
        assert!(node_sent >= sent && node_received >= received);
    });
}

#[test]
fn a_watch_stops_waiting_when_the_node_stops() {
    run(async {
        let node = node();
        let watch = node.watch();
        assert!(!watch.is_stopped());
        assert_eq!(watch.unless_stopped(async { 7 }).await, Some(7));
        let waiting = tokio::spawn({
            let watch = watch.clone();
            async move { watch.unless_stopped(std::future::pending::<()>()).await }
        });
        sleep(Duration::from_millis(20)).await;
        drop(node);
        let stopped = timeout(Duration::from_secs(5), waiting).await.unwrap();
        assert_eq!(stopped.unwrap(), None, "a watch doesn't keep it running");
        assert_eq!(watch.unless_stopped(async { 7 }).await, None);
        assert!(watch.is_stopped());
    });
}

/// Waits up to five seconds for `done`.
async fn until(done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("not within five seconds");
}

#[test]
fn a_watch_counts_refused_interfaces_and_dropped_frames() {
    run(async {
        let node = node();
        node.register(&Aspect::new("ithrane.zone").unwrap());
        let watch = node.watch();
        assert_eq!((watch.interfaces(), watch.traffic()), (0, (0, 0)), "fresh");
        let any: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
        let id = node.interface_id();
        node.add_interface(open_udp(id, any, any).await.unwrap())
            .unwrap();
        until(|| watch.interfaces() == 1).await;
        // A second interface with the same ID is refused.
        node.add_interface(open_udp(id, any, any).await.unwrap())
            .unwrap();
        until(|| watch.interfaces_refused() == 1).await;
        // An interface that closed before it was added loses the announce
        // handed to it.
        let acceptor = listen_tcp(any, TcpConfig::default()).await.unwrap();
        let addr = acceptor.local_addr().unwrap();
        let accepting = tokio::spawn(async move {
            acceptor
                .accept(kouneli_iface::InterfaceId::new(u32::MAX))
                .await
        });
        let closed: Interface = connect_tcp(node.interface_id(), addr, TcpConfig::default())
            .await
            .unwrap();
        drop(accepting.await.unwrap().unwrap());
        until(|| closed.is_closed()).await;
        node.add_interface(closed).unwrap();
        until(|| watch.frames_dropped() >= 1).await;
        assert_eq!(watch.frames_dropped(), node.frames_dropped());
        assert_eq!(watch.interfaces_refused(), node.interfaces_refused());
    });
}
