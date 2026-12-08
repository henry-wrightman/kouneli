//! The driver's scheduling: when it wakes, and what it sends.

use std::sync::atomic::Ordering;
use std::time::Duration;

use kouneli_core::{Aspect, InboundConfig, Inboxes, Kouneli};
use kouneli_iface::{
    Interface, InterfaceId, QUEUE_LEN, TcpConfig, connect_tcp, listen_tcp, open_udp,
};
use kouneli_node::{
    ANNOUNCE_INTERVAL, Engine, IdentityKeys, Millis, NodeBackend, ROOM_RETRY, RouterConfig,
};
use tokio::time::Instant;

use super::{flush, prepare};
use crate::clock;
use crate::node::{Backend, Shared};

fn network() -> Kouneli<Backend> {
    let inboxes = Inboxes::new(InboundConfig::default());
    let keys = IdentityKeys::generate().unwrap();
    let engine = Engine::new(keys, RouterConfig::default(), inboxes.clone()).unwrap();
    let now: fn() -> Millis = clock::now;
    Kouneli::new(NodeBackend::new(engine, now), inboxes)
}

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn open(network: &Kouneli<Backend>, id: InterfaceId, now: Millis) {
    assert!(
        network
            .backend()
            .engine()
            .open_interface(id, 10_000_000, false, now)
    );
}

fn register(network: &Kouneli<Backend>, now: Millis) {
    network
        .backend()
        .engine()
        .register(&Aspect::new("ithrane.zone").unwrap(), now);
}

#[test]
fn frames_held_for_an_unstored_time_wake_the_driver_a_second_later() {
    let (network, shared) = (network(), Shared::default());
    open(&network, InterfaceId::new(1), Millis(0));
    network.backend().engine().keep_emission_times(0);
    register(&network, Millis(0));
    let before = Instant::now();
    let at = prepare(&network, &[], &shared, Millis(0));
    assert!(at >= before + Duration::from_millis(900));
    assert!(at <= Instant::now() + Duration::from_secs(1));
}

#[test]
fn with_nothing_queued_the_driver_waits_for_the_next_timer() {
    let (network, shared) = (network(), Shared::default());
    let at = prepare(&network, &[], &shared, Millis(0));
    assert!(at > Instant::now() + Duration::from_secs(3_600));
}

#[test]
fn frames_waiting_for_an_interface_bring_the_next_look_close() {
    let (network, shared) = (network(), Shared::default());
    let now = clock::now();
    open(&network, InterfaceId::new(1), now);
    register(&network, now);
    let at = prepare(&network, &[], &shared, now);
    assert!(at <= Instant::now() + Duration::from_millis(ROOM_RETRY.0));
    assert_eq!(network.backend().engine().queued(), 1, "the frame waits");
    assert_eq!(shared.frames_dropped.load(Ordering::Relaxed), 0);
}

#[test]
fn a_relay_held_for_a_full_interface_brings_the_next_look_close() {
    run(async {
        let inboxes = Inboxes::new(InboundConfig::default());
        let keys = IdentityKeys::generate().unwrap();
        let config = RouterConfig {
            transport: Some(*keys.public().hash().as_bytes()),
            ..RouterConfig::default()
        };
        let engine = Engine::new(keys, config, inboxes.clone()).unwrap();
        let now: fn() -> Millis = clock::now;
        let relay = Kouneli::new(NodeBackend::new(engine, now), inboxes);
        let shared = Shared::default();
        let any: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
        let full = open_udp(InterfaceId::new(1), any, any).await.unwrap();
        for _ in 0..QUEUE_LEN {
            full.send(vec![0; 20]).unwrap();
        }
        open(&relay, full.id(), Millis(0));
        open(&relay, InterfaceId::new(2), Millis(0));
        // Another node's announce arrives on the second interface.
        let peer = network();
        open(&peer, InterfaceId::new(1), Millis(0));
        register(&peer, Millis(0));
        let (_, announce) = peer.backend().engine().next_frame(Millis(0)).unwrap();
        // A minute on, the relay budget covers the announce at once.
        let now = Millis(60_000);
        relay
            .backend()
            .engine()
            .receive(InterfaceId::new(2), &announce, now);
        let at = prepare(&relay, &[full], &shared, now);
        assert!(relay.backend().engine().relays_held());
        assert!(at <= Instant::now() + Duration::from_millis(ROOM_RETRY.0));
    });
}

#[test]
fn due_timers_run_and_others_wait() {
    let (network, shared) = (network(), Shared::default());
    open(&network, InterfaceId::new(1), Millis(0));
    register(&network, Millis(0));
    while network.backend().engine().next_frame(Millis(0)).is_some() {}
    prepare(&network, &[], &shared, Millis(1));
    assert_eq!(network.backend().engine().queued(), 0);
    prepare(&network, &[], &shared, ANNOUNCE_INTERVAL);
    assert_eq!(network.backend().engine().queued(), 1, "announced again");
}

#[test]
fn frames_for_a_full_interface_wait_while_others_go() {
    run(async {
        let (network, shared) = (network(), Shared::default());
        let any: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
        let full = open_udp(InterfaceId::new(1), any, any).await.unwrap();
        let free = open_udp(InterfaceId::new(2), any, any).await.unwrap();
        // The writer can't run until this task yields, so the queue stays full.
        for _ in 0..QUEUE_LEN {
            full.send(vec![0; 20]).unwrap();
        }
        let now = clock::now();
        open(&network, full.id(), now);
        open(&network, free.id(), now);
        register(&network, now);
        let mut engine = network.backend().engine();
        flush(&mut engine, &[full, free], &shared, now);
        assert_eq!(engine.queued(), 1, "the full interface's announce waits");
        assert_eq!(shared.frames_dropped.load(Ordering::Relaxed), 0);
        assert_eq!(
            shared.frames_sent.load(Ordering::Relaxed),
            1,
            "the free one's"
        );
    });
}

#[test]
fn a_frame_for_an_interface_that_closed_is_counted_as_dropped() {
    run(async {
        let (network, shared) = (network(), Shared::default());
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        let addr = acceptor.local_addr().unwrap();
        let accepting = tokio::spawn(async move { acceptor.accept(InterfaceId::new(9)).await });
        let ours: Interface = connect_tcp(InterfaceId::new(1), addr, TcpConfig::default())
            .await
            .unwrap();
        drop(accepting.await.unwrap().unwrap());
        for _ in 0..500 {
            if ours.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let now = clock::now();
        open(&network, ours.id(), now);
        register(&network, now);
        flush(&mut network.backend().engine(), &[ours], &shared, now);
        assert_eq!(shared.frames_dropped.load(Ordering::Relaxed), 1);
        assert_eq!(shared.frames_sent.load(Ordering::Relaxed), 0);
    });
}
