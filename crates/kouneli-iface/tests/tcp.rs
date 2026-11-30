//! The TCP driver (decision register D27, D28): framed packets both ways,
//! bounded queues that drop rather than block, an idle timeout, and a cap
//! on accepted connections (invariant RES-1).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::future::Future;
use std::time::Duration;

use kouneli_iface::{
    IfaceError, Interface, InterfaceKind, PeerList, QUEUE_LEN, TcpConfig, connect_tcp,
    encode_frame, listen_tcp,
};
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn packet(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| i.to_le_bytes()[0] ^ seed).collect()
}

async fn recv(interface: &mut Interface) -> Option<Vec<u8>> {
    timeout(Duration::from_secs(5), interface.recv())
        .await
        .unwrap()
}

async fn pair(config: TcpConfig) -> (Interface, Interface) {
    let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config.clone())
        .await
        .unwrap();
    let addr = acceptor.local_addr().unwrap();
    let dialled = connect_tcp(InterfaceId::new(1), addr, config)
        .await
        .unwrap();
    let accepted = acceptor.accept(InterfaceId::new(2)).await.unwrap();
    (dialled, accepted)
}

#[test]
fn packets_cross_a_connection_both_ways() {
    run(async {
        let (mut a, mut b) = pair(TcpConfig::default()).await;
        assert_eq!(a.id(), InterfaceId::new(1));
        assert_eq!(b.kind(), InterfaceKind::Tcp);
        let sent = [packet(19, 0x7E), packet(MTU, 0x7D), packet(200, 3)];
        for p in &sent {
            a.send(p.clone()).unwrap();
        }
        for p in &sent {
            assert_eq!(recv(&mut b).await.as_ref(), Some(p));
        }
        b.send(packet(40, 9)).unwrap();
        assert_eq!(recv(&mut a).await, Some(packet(40, 9)));
    });
}

#[test]
fn a_packet_over_the_mtu_is_refused() {
    run(async {
        let (a, _b) = pair(TcpConfig::default()).await;
        assert_eq!(a.send(vec![0; MTU + 1]), Err(IfaceError::TooLarge));
    });
}

#[test]
fn bad_frames_are_counted_and_good_ones_still_arrive() {
    run(async {
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let mut b = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        let mut bytes = encode_frame(&packet(MTU + 1, 1));
        bytes.extend(encode_frame(&packet(5, 1)));
        bytes.extend(encode_frame(&packet(30, 1)));
        raw.write_all(&bytes).await.unwrap();
        assert_eq!(recv(&mut b).await, Some(packet(30, 1)));
        assert_eq!(b.stats().bad_frames, 2);
    });
}

#[test]
fn a_connection_with_no_valid_frame_is_closed_when_idle() {
    run(async {
        let config = TcpConfig {
            idle: Duration::from_millis(200),
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
            .await
            .unwrap();
        let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let mut b = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        raw.write_all(&[0x41; 100]).await.unwrap();
        assert_eq!(recv(&mut b).await, None);
        assert!(b.is_closed());
        assert_eq!(b.send(packet(30, 1)), Err(IfaceError::Closed));
        let mut rest = Vec::new();
        let read = timeout(Duration::from_secs(5), raw.read_to_end(&mut rest)).await;
        assert!(read.is_ok(), "the peer should see the connection close");
    });
}

#[test]
fn res_1_a_full_inbound_queue_drops_rather_than_grows() {
    run(async {
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let mut b = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        let extra = 10;
        let mut bytes = Vec::new();
        for i in 0..QUEUE_LEN + extra {
            bytes.extend(encode_frame(&packet(30, u8::try_from(i % 200).unwrap())));
        }
        raw.write_all(&bytes).await.unwrap();
        let extra_u64 = u64::try_from(extra).unwrap();
        let settled = async {
            while b.stats().dropped_incoming < extra_u64 {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(5), settled).await.unwrap();
        let mut received = 0;
        for _ in 0..QUEUE_LEN + extra {
            if b.try_recv().is_some() {
                received += 1;
            }
        }
        assert_eq!(received, QUEUE_LEN);
        assert_eq!(b.try_recv(), None);
        assert_eq!(b.stats().dropped_incoming, extra_u64);
    });
}

#[test]
fn res_1_an_acceptor_holds_at_most_its_connections() {
    run(async {
        let config = TcpConfig {
            max_connections: 1,
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config.clone())
            .await
            .unwrap();
        let addr = acceptor.local_addr().unwrap();
        let _first = connect_tcp(InterfaceId::new(1), addr, config)
            .await
            .unwrap();
        let held = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        let mut refused = TcpStream::connect(addr).await.unwrap();
        let waiting = timeout(
            Duration::from_millis(300),
            acceptor.accept(InterfaceId::new(3)),
        );
        assert!(
            waiting.await.is_err(),
            "no second interface while the first is held"
        );
        let mut rest = Vec::new();
        let closed = timeout(Duration::from_secs(5), refused.read_to_end(&mut rest)).await;
        assert!(closed.is_ok(), "the extra connection should be closed");
        drop(held);
        sleep(Duration::from_millis(100)).await;
        let _again = TcpStream::connect(addr).await.unwrap();
        let next = timeout(Duration::from_secs(5), acceptor.accept(InterfaceId::new(4))).await;
        assert!(next.is_ok());
    });
}

#[test]
fn a_closed_peer_closes_the_interface() {
    run(async {
        let (a, mut b) = pair(TcpConfig::default()).await;
        drop(a);
        assert_eq!(recv(&mut b).await, None);
        assert!(b.is_closed());
    });
}

#[test]
fn res_1_an_acceptor_holds_at_most_its_share_from_one_address() {
    run(async {
        let config = TcpConfig {
            max_per_address: 1,
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
            .await
            .unwrap();
        let addr = acceptor.local_addr().unwrap();
        let _first = TcpStream::connect(addr).await.unwrap();
        let _held = acceptor.accept(InterfaceId::new(1)).await.unwrap();
        let mut second = TcpStream::connect(addr).await.unwrap();
        let waiting = timeout(
            Duration::from_millis(300),
            acceptor.accept(InterfaceId::new(2)),
        );
        assert!(waiting.await.is_err());
        let mut rest = Vec::new();
        let closed = timeout(Duration::from_secs(5), second.read_to_end(&mut rest)).await;
        assert!(closed.is_ok(), "the second connection should be closed");
    });
}

#[test]
fn a_peer_closing_frees_its_slot_while_the_interface_lives() {
    run(async {
        let config = TcpConfig {
            max_connections: 1,
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
            .await
            .unwrap();
        let addr = acceptor.local_addr().unwrap();
        let first = TcpStream::connect(addr).await.unwrap();
        let mut held = acceptor.accept(InterfaceId::new(1)).await.unwrap();
        drop(first);
        assert_eq!(recv(&mut held).await, None);
        let _second = TcpStream::connect(addr).await.unwrap();
        let next = timeout(Duration::from_secs(5), acceptor.accept(InterfaceId::new(2))).await;
        assert!(next.is_ok(), "the closed peer's slot should be free");
    });
}

#[test]
fn a_dialled_connection_has_no_idle_timeout() {
    run(async {
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
            .await
            .unwrap();
        let quick = TcpConfig {
            idle: Duration::from_millis(100),
            ..TcpConfig::default()
        };
        let dialled = connect_tcp(InterfaceId::new(1), acceptor.local_addr().unwrap(), quick)
            .await
            .unwrap();
        let _accepted = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        sleep(Duration::from_millis(400)).await;
        assert!(!dialled.is_closed());
    });
}

#[test]
fn valid_frames_keep_an_accepted_connection_open() {
    run(async {
        let config = TcpConfig {
            idle: Duration::from_millis(300),
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
            .await
            .unwrap();
        let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let mut b = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        for _ in 0..4 {
            raw.write_all(&encode_frame(&packet(30, 5))).await.unwrap();
            assert_eq!(recv(&mut b).await, Some(packet(30, 5)));
            sleep(Duration::from_millis(150)).await;
        }
        assert!(!b.is_closed());
    });
}

/// Whether a listener keeping every slot for `listed` accepts a loopback
/// peer: it is accepted, or closed at once.
async fn kept_for(listed: &str) -> bool {
    let config = TcpConfig {
        peers: std::sync::Arc::new(PeerList::parse(listed).unwrap()),
        kept_slots: 1,
        max_connections: 1,
        ..TcpConfig::default()
    };
    let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
        .await
        .unwrap();
    let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
        .await
        .unwrap();
    let wait = Duration::from_millis(500);
    let accepted = timeout(wait, acceptor.accept(InterfaceId::new(2))).await;
    let mut rest = Vec::new();
    let closed = timeout(wait, raw.read_to_end(&mut rest)).await.is_ok();
    assert_ne!(accepted.is_ok(), closed, "accepted, or else closed");
    accepted.is_ok()
}

#[test]
fn a_listener_kept_for_listed_peers_takes_only_them() {
    run(async {
        assert!(kept_for("127.0.0.0/8").await);
        assert!(!kept_for("10.0.0.0/8").await);
    });
}
