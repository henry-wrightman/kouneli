//! A browser's connection to the gateway (spec §7, ADR 0014, D115), with a
//! raw TCP client as the browser: packets both ways, faults closed with
//! their codes, pings, closes, the idle close and the write timeout.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::time::Duration;

use common::{closes, frame, gateway, masked, open, packet, recv, run};
use kouneli_iface::InterfaceKind;
use kouneli_types::limits::MTU;
use kouneli_ws::WsConfig;
use tokio::io::AsyncWriteExt;
use tokio::time::{sleep, timeout};

#[test]
fn packets_cross_both_ways() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (mut interface, mut browser) = open(&acceptor, 1).await;
        assert_eq!(interface.kind(), InterfaceKind::WebSocket);
        for p in [packet(19, 1), packet(MTU, 2)] {
            browser.write_all(&masked(0x82, &p)).await.unwrap();
            assert_eq!(recv(&mut interface).await, Some(p));
        }
        for p in [packet(19, 3), packet(MTU, 4)] {
            interface.send(p.clone()).unwrap();
            assert_eq!(frame(&mut browser).await, (0x82, p));
        }
    });
}

#[test]
fn a_text_message_is_closed_with_its_code() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (mut interface, mut browser) = open(&acceptor, 1).await;
        browser.write_all(&masked(0x81, b"text")).await.unwrap();
        assert_eq!(
            frame(&mut browser).await,
            (0x88, 1003_u16.to_be_bytes().to_vec())
        );
        assert!(closes(&mut browser).await);
        assert_eq!(recv(&mut interface).await, None);
        assert_eq!(interface.stats().bad_frames, 1);
    });
}

#[test]
fn a_packet_too_short_is_counted_not_handed_up() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (mut interface, mut browser) = open(&acceptor, 1).await;
        browser.write_all(&masked(0x82, &[1; 5])).await.unwrap();
        browser
            .write_all(&masked(0x82, &packet(19, 6)))
            .await
            .unwrap();
        assert_eq!(recv(&mut interface).await, Some(packet(19, 6)));
        assert_eq!(interface.stats().bad_frames, 1);
    });
}

#[test]
fn a_ping_is_answered_and_a_close_echoed() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (mut interface, mut browser) = open(&acceptor, 1).await;
        browser
            .write_all(&masked(0x89, b"are you there"))
            .await
            .unwrap();
        assert_eq!(frame(&mut browser).await, (0x8a, b"are you there".to_vec()));
        browser
            .write_all(&masked(0x88, &1000_u16.to_be_bytes()))
            .await
            .unwrap();
        assert_eq!(
            frame(&mut browser).await,
            (0x88, 1000_u16.to_be_bytes().to_vec())
        );
        assert!(closes(&mut browser).await);
        assert_eq!(recv(&mut interface).await, None);
    });
}

#[test]
fn the_gateway_pings_while_it_sends() {
    run(async {
        let config = WsConfig {
            ping_every: Duration::from_millis(200),
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (interface, mut browser) = open(&acceptor, 1).await;
        let mut pinged = false;
        for seed in 0..40 {
            interface.send(packet(19, seed)).unwrap();
            let (first, data) = frame(&mut browser).await;
            if first == 0x89 {
                assert!(data.is_empty());
                pinged = true;
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        assert!(pinged, "no ping while packets flowed");
    });
}

#[test]
fn a_silent_connection_is_closed_and_pongs_keep_one_open() {
    run(async {
        let config = WsConfig {
            idle: Duration::from_secs(1),
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (mut kept, mut answering) = open(&acceptor, 1).await;
        let (mut silent, mut quiet) = open(&acceptor, 2).await;
        for _ in 0..15 {
            answering.write_all(&masked(0x8a, b"")).await.unwrap();
            sleep(Duration::from_millis(100)).await;
        }
        assert!(!kept.is_closed(), "pongs every 100 ms keep it open");
        assert!(closes(&mut quiet).await);
        assert_eq!(recv(&mut silent).await, None);
        assert!(closes(&mut answering).await, "closed once the pongs stop");
        assert_eq!(recv(&mut kept).await, None);
    });
}

#[test]
fn short_packets_dont_keep_a_connection_open() {
    run(async {
        let config = WsConfig {
            idle: Duration::from_millis(300),
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (mut interface, mut browser) = open(&acceptor, 1).await;
        for _ in 0..10 {
            let _ = browser.write_all(&masked(0x82, &[1; 5])).await;
            sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(recv(&mut interface).await, None);
        assert!(interface.stats().bad_frames >= 2);
    });
}

#[test]
fn a_browser_that_doesnt_read_is_closed() {
    run(async {
        let config = WsConfig {
            write_timeout: Duration::from_millis(200),
            ..WsConfig::default()
        };
        let acceptor = gateway(config).await;
        let (interface, _unread) = open(&acceptor, 1).await;
        let filling = async {
            while !interface.is_closed() {
                if interface.has_room() {
                    let _ = interface.send(packet(MTU, 7));
                } else {
                    sleep(Duration::from_millis(5)).await;
                }
            }
        };
        assert!(timeout(Duration::from_secs(20), filling).await.is_ok());
    });
}

#[test]
fn a_browser_closing_its_side_ends_the_interface() {
    run(async {
        let acceptor = gateway(WsConfig::default()).await;
        let (mut interface, mut browser) = open(&acceptor, 1).await;
        browser.shutdown().await.unwrap();
        assert_eq!(
            recv(&mut interface).await,
            None,
            "long before the idle time"
        );
    });
}
