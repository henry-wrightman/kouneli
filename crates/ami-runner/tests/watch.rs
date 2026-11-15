//! A view of a running node (decision register D41): what a tool such as
//! `amid`'s control socket sees, without keeping the node running.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use ami_core::{Aspect, InboundConfig, Network};
use ami_iface::TcpConfig;
use ami_node::IdentityKeys;
use ami_runner::Node;
use tokio::time::{sleep, timeout};

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn node() -> Node {
    Node::start(IdentityKeys::generate().unwrap(), InboundConfig::default()).unwrap()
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
        let aspect = Aspect::new("kizuna.zone").unwrap();
        assert_eq!(watch.register(&aspect), node.register(&aspect));
        assert_eq!(
            watch.network().local_identity(),
            node.network().local_identity()
        );
        assert!(!watch.inspect(|engine| engine.is_transport()));
        let peer = self::node();
        peer.dial(bound, TcpConfig::default());
        for _ in 0..500 {
            if watch.interfaces() == 1 {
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
