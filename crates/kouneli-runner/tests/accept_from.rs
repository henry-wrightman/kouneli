//! A listener outside the runner hands the node its connections (ADR 0014,
//! D116): `Node::accept_from` runs the accept loop `Node::listen` runs,
//! carrying on after an accept error and ending when the node stops or is
//! dropped.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::future::{Future, pending};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use kouneli_core::InboundConfig;
use kouneli_iface::open_udp;
use kouneli_runner::NodeOptions;
use tokio::sync::{Mutex, mpsc};
use tokio::time::{sleep, timeout};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// A node accepting from a listener that yields a UDP interface for each
/// `Ok` sent, and the error for each `Err`, once both have been taken.
async fn accepting() -> (support::TestNode, mpsc::Sender<io::Result<()>>) {
    let node = support::start_with(InboundConfig::default(), NodeOptions::default());
    let (accepted, next) = mpsc::channel::<io::Result<()>>(4);
    let next = Arc::new(Mutex::new(next));
    node.accept_from(move |id| {
        let next = Arc::clone(&next);
        async move {
            let any = "127.0.0.1:0".parse().unwrap();
            match next.lock().await.recv().await {
                Some(Ok(())) => open_udp(id, any, any).await,
                Some(Err(error)) => Err(error),
                None => pending().await,
            }
        }
    });
    accepted.send(Ok(())).await.unwrap();
    let reset = io::ErrorKind::ConnectionReset.into();
    accepted.send(Err(reset)).await.unwrap();
    accepted.send(Ok(())).await.unwrap();
    for _ in 0..500 {
        if node.interfaces() == 2 {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(node.interfaces(), 2, "both, past the error between them");
    (node, accepted)
}

#[test]
fn interfaces_another_listener_accepts_join_the_node() {
    run(async {
        let (node, accepted) = accepting().await;
        node.shutdown();
        let ended = timeout(Duration::from_secs(5), accepted.closed()).await;
        assert!(ended.is_ok(), "the loop ends with the node");
    });
}

#[test]
fn the_loop_doesnt_keep_a_dropped_node_running() {
    run(async {
        let (node, accepted) = accepting().await;
        drop(node);
        let ended = timeout(Duration::from_secs(5), accepted.closed()).await;
        assert!(ended.is_ok(), "the loop ends once the node is dropped");
    });
}
