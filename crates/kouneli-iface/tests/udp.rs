//! The UDP driver (decision register D27, D28): one packet per datagram,
//! oversized and short datagrams dropped and counted.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::future::Future;
use std::time::Duration;

use kouneli_iface::{IfaceError, InterfaceKind, open_udp};
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::HEADER_1_LEN;
use tokio::net::UdpSocket;
use tokio::time::timeout;

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn datagrams_carry_one_packet_each_way() {
    run(async {
        let any = "127.0.0.1:0".parse().unwrap();
        let peer = UdpSocket::bind(any).await.unwrap();
        let mut a = open_udp(InterfaceId::new(1), any, peer.local_addr().unwrap())
            .await
            .unwrap();
        assert_eq!(a.kind(), InterfaceKind::Udp);
        assert_eq!(a.air(), None, "only a LoRa radio has air settings");
        a.send(vec![7; MTU]).unwrap();
        let mut buf = vec![0; MTU + 1];
        let (len, _) = timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(buf[..len], [7; MTU]);
        peer.send_to(&[8; HEADER_1_LEN], a.local_addr().unwrap())
            .await
            .unwrap();
        let got = timeout(Duration::from_secs(5), a.recv()).await.unwrap();
        assert_eq!(got, Some(vec![8; HEADER_1_LEN]));
        assert_eq!(a.send(vec![0; MTU + 1]), Err(IfaceError::TooLarge));
    });
}

#[test]
fn oversized_and_short_datagrams_are_dropped_and_counted() {
    run(async {
        let any = "127.0.0.1:0".parse().unwrap();
        let raw = UdpSocket::bind(any).await.unwrap();
        let mut b = open_udp(InterfaceId::new(2), any, raw.local_addr().unwrap())
            .await
            .unwrap();
        let to = b.local_addr().unwrap();
        raw.send_to(&[1; MTU + 1], to).await.unwrap();
        raw.send_to(&[1; HEADER_1_LEN - 1], to).await.unwrap();
        raw.send_to(&[2; 40], to).await.unwrap();
        raw.send_to(&[3; 41], to).await.unwrap();
        let got = timeout(Duration::from_secs(5), b.recv()).await.unwrap();
        assert_eq!(got, Some(vec![2; 40]));
        let got = timeout(Duration::from_secs(5), b.recv()).await.unwrap();
        assert_eq!(got, Some(vec![3; 41]));
        assert_eq!(b.stats().bad_frames, 2);
        assert_eq!(b.try_recv(), None);
        assert!(!b.is_closed());
    });
}

#[test]
fn dropping_an_interface_frees_its_socket() {
    run(async {
        let any = "127.0.0.1:0".parse().unwrap();
        let a = open_udp(InterfaceId::new(1), any, any).await.unwrap();
        let addr = a.local_addr().unwrap();
        drop(a);
        tokio::task::yield_now().await;
        let again = timeout(Duration::from_secs(5), async {
            loop {
                if UdpSocket::bind(addr).await.is_ok() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        assert!(again.await.is_ok(), "the port should be free once dropped");
    });
}
