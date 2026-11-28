//! The gateway's listener (spec §7, ADR 0014, D115), with a raw TCP client
//! as the browser: the handshake, its timeout, and the connection cap.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::time::Duration;

use common::{WAIT, closes, frame, gateway, head, masked, open, packet, recv, request, run};
use kouneli_iface::Interface;
use kouneli_types::InterfaceId;
use kouneli_ws::{WsAcceptor, WsConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep, timeout};

/// A browser's connection, accepted but not yet upgraded.
async fn connect(acceptor: &WsAcceptor) -> (Interface, TcpStream) {
    let browser = TcpStream::connect(acceptor.local_addr().unwrap())
        .await
        .unwrap();
    let interface = acceptor.accept(InterfaceId::new(1)).await.unwrap();
    (interface, browser)
}

#[test]
fn frames_sent_with_the_request_are_read() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (mut interface, mut browser) = connect(&acceptor).await;
        let mut bytes = request("http://127.0.0.1");
        bytes.extend(masked(0x82, &packet(40, 5)));
        browser.write_all(&bytes).await.unwrap();
        assert!(head(&mut browser).await.starts_with("HTTP/1.1 101 "));
        assert_eq!(recv(&mut interface).await, Some(packet(40, 5)));
    });
}

#[test]
fn packets_queued_before_the_upgrade_follow_it() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (interface, mut browser) = connect(&acceptor).await;
        interface.send(packet(19, 9)).unwrap();
        browser
            .write_all(&request("http://localhost"))
            .await
            .unwrap();
        assert!(head(&mut browser).await.starts_with("HTTP/1.1 101 "));
        assert_eq!(frame(&mut browser).await, (0x82, packet(19, 9)));
    });
}

#[test]
fn an_origin_not_allowed_is_refused_and_sent_nothing() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (mut interface, mut browser) = connect(&acceptor).await;
        interface.send(packet(19, 8)).unwrap();
        browser
            .write_all(&request("https://elsewhere.example"))
            .await
            .unwrap();
        assert!(head(&mut browser).await.starts_with("HTTP/1.1 403 "));
        let mut rest = Vec::new();
        timeout(WAIT, browser.read_to_end(&mut rest))
            .await
            .unwrap()
            .unwrap();
        assert!(rest.is_empty(), "nothing follows a refusal");
        assert_eq!(recv(&mut interface).await, None);
        assert_eq!(interface.stats().bad_frames, 1);
    });
}

#[test]
fn a_connection_that_never_upgrades_is_closed() {
    run(async {
        let config = WsConfig {
            handshake_timeout: Duration::from_millis(200),
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (mut interface, mut browser) = connect(&acceptor).await;
        browser.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        assert!(closes(&mut browser).await);
        assert_eq!(recv(&mut interface).await, None);
    });
}

#[test]
fn a_request_trickled_in_is_closed_at_the_handshake_timeout() {
    run(async {
        let config = WsConfig {
            handshake_timeout: Duration::from_millis(300),
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (mut interface, browser) = connect(&acceptor).await;
        let (mut read, mut write) = browser.into_split();
        let trickle = tokio::spawn(async move {
            for byte in request("http://localhost") {
                if write.write_all(&[byte]).await.is_err() {
                    return;
                }
                sleep(Duration::from_millis(50)).await;
            }
        });
        let started = Instant::now();
        assert!(closes(&mut read).await);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "bytes bought time"
        );
        assert_eq!(recv(&mut interface).await, None);
        trickle.abort();
    });
}

#[test]
fn connections_past_the_cap_are_closed() {
    run(async {
        let config = WsConfig {
            max_connections: 1,
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (first, _browser) = open(&acceptor, 1).await;
        let mut second = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let waited = timeout(
            Duration::from_millis(300),
            acceptor.accept(InterfaceId::new(2)),
        );
        assert!(waited.await.is_err(), "no room for a second");
        assert!(closes(&mut second).await);
        drop(first);
        sleep(Duration::from_millis(50)).await;
        let (third, _browser) = open(&acceptor, 3).await;
        assert!(!third.is_closed());
    });
}

#[test]
fn a_refused_connection_gives_back_its_place_while_still_held() {
    run(async {
        let config = WsConfig {
            max_connections: 1,
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (refused, mut browser) = connect(&acceptor).await;
        browser
            .write_all(&request("https://elsewhere.example"))
            .await
            .unwrap();
        assert!(head(&mut browser).await.starts_with("HTTP/1.1 403 "));
        assert!(closes(&mut browser).await);
        let (next, _browser) = timeout(WAIT, open(&acceptor, 2)).await.unwrap();
        assert!(!next.is_closed());
        drop(refused);
    });
}
