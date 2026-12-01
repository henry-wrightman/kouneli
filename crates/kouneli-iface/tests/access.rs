//! Access codes on TCP and UDP interfaces (spec §6, §7, §13; ADR 0017
//! decision 5, D132): packets go out sealed and come in opened, a frame
//! whose code doesn't check is dropped and counted, and on a listener only
//! frames whose code checks keep a connection from going idle.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::future::Future;
use std::time::Duration;

use kouneli_iface::{
    ACCESS_CODE_LEN_IP, Access, FAILED_CODES_BURST, FrameDecoder, IfaceError, Interface, TcpConfig,
    connect_tcp, encode_frame, listen_tcp, open_udp, open_udp_with,
};
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::{ACCESS_CODE_MAX, AccessCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::{sleep, timeout};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn access(passphrase: &str, len: usize) -> Access {
    Access::new(AccessCode::new(Some("kouneli"), Some(passphrase), len).unwrap())
}

/// A packet of `len` bytes whose flags byte has no access code bit.
fn packet(len: usize, seed: u8) -> Vec<u8> {
    let mut packet: Vec<u8> = (0..len).map(|i| i.to_le_bytes()[0] ^ seed).collect();
    packet[0] &= 0x7f;
    packet
}

const WAIT: Duration = Duration::from_secs(5);

async fn recv(interface: &mut Interface) -> Option<Vec<u8>> {
    timeout(WAIT, interface.recv()).await.unwrap()
}

/// A dialled interface and the one its listener accepted, with codes
/// `dialler` and `listener`.
async fn tcp_pair(dialler: Option<Access>, listener: Option<Access>) -> (Interface, Interface) {
    let config = |access| TcpConfig {
        access,
        ..TcpConfig::default()
    };
    let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config(listener))
        .await
        .unwrap();
    let addr = acceptor.local_addr().unwrap();
    let dialled = connect_tcp(InterfaceId::new(1), addr, config(dialler))
        .await
        .unwrap();
    let accepted = acceptor.accept(InterfaceId::new(2)).await.unwrap();
    (dialled, accepted)
}

#[test]
fn tcp_with_one_code_carries_packets_up_to_the_mtu_both_ways() {
    run(async {
        let code = access("s3cret", ACCESS_CODE_MAX);
        let (mut a, mut b) = tcp_pair(Some(code.clone()), Some(code)).await;
        a.send(packet(MTU, 1)).unwrap();
        assert_eq!(recv(&mut b).await, Some(packet(MTU, 1)));
        b.send(packet(19, 2)).unwrap();
        assert_eq!(recv(&mut a).await, Some(packet(19, 2)));
        assert_eq!(a.send(packet(MTU + 1, 3)), Err(IfaceError::TooLarge));
        let mut flagged = packet(40, 4);
        flagged[0] |= 0x80;
        assert_eq!(a.send(flagged), Err(IfaceError::Flagged));
        assert_eq!((a.stats().refused_access, b.stats().refused_access), (0, 0));
    });
}

#[test]
fn what_goes_on_the_wire_is_sealed() {
    run(async {
        let code = access("s3cret", ACCESS_CODE_LEN_IP);
        let config = TcpConfig {
            access: Some(code.clone()),
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
            .await
            .unwrap();
        let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let accepted = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        accepted.send(packet(60, 5)).unwrap();
        let mut decoder = FrameDecoder::new(MTU + ACCESS_CODE_LEN_IP);
        let mut buf = [0_u8; 1024];
        let frame = loop {
            let len = timeout(WAIT, raw.read(&mut buf)).await.unwrap().unwrap();
            if let Some(frame) = decoder.push(&buf[..len]).pop() {
                break frame;
            }
        };
        assert_eq!(frame.len(), 60 + ACCESS_CODE_LEN_IP);
        assert_ne!(frame[0] & 0x80, 0, "flagged");
        assert_eq!(code.code().open(&frame), Ok(packet(60, 5)));
    });
}

#[test]
fn tcp_with_another_code_or_none_delivers_nothing_and_counts() {
    run(async {
        for (dialler, listener) in [
            (Some(access("s3cret", 16)), Some(access("other", 16))),
            (Some(access("s3cret", 16)), Some(access("s3cret", 8))),
            (Some(access("s3cret", 16)), None),
            (None, Some(access("s3cret", 16))),
        ] {
            let (a, mut b) = tcp_pair(dialler, listener).await;
            a.send(packet(60, 6)).unwrap();
            let counted = async {
                while b.stats().refused_access == 0 {
                    sleep(Duration::from_millis(10)).await;
                }
            };
            timeout(WAIT, counted).await.unwrap();
            assert!(b.try_recv().is_none());
        }
    });
}

#[test]
fn frames_whose_code_fails_dont_keep_a_listener_s_connection_alive() {
    run(async {
        let config = TcpConfig {
            access: Some(access("s3cret", 16)),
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
        let junk = access("other", 16).code().seal(&packet(40, 7)).unwrap();
        // Junk every 100 ms for 3 s: it must close while the junk still comes.
        let mut closed = false;
        for _ in 0..30 {
            if raw.write_all(&encode_frame(&junk)).await.is_err() {
                closed = true;
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        assert!(closed, "the junk kept the connection open");
        assert_eq!(recv(&mut b).await, None);
        assert!(b.stats().refused_access >= 2);
    });
}

#[test]
fn a_connection_whose_codes_keep_failing_is_checked_only_within_a_budget() {
    run(async {
        let code = access("s3cret", 16);
        let config = TcpConfig {
            access: Some(code.clone()),
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
            .await
            .unwrap();
        let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let mut b = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        let junk = access("other", 16).code().seal(&packet(40, 12)).unwrap();
        let good = code.code().seal(&packet(40, 13)).unwrap();
        // The budget's worth of junk, then a frame that would check: it is
        // dropped unchecked, as the junk spent what checking costs (D134).
        let mut burst = Vec::new();
        for _ in 0..FAILED_CODES_BURST {
            burst.extend(encode_frame(&junk));
        }
        burst.extend(encode_frame(&good));
        raw.write_all(&burst).await.unwrap();
        let refused = u64::from(FAILED_CODES_BURST) + 1;
        let counted = async {
            while b.stats().refused_access < refused {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(WAIT, counted).await.unwrap();
        assert!(b.try_recv().is_none());
        // A second on, a frame is checked again.
        sleep(Duration::from_millis(1_100)).await;
        raw.write_all(&encode_frame(&good)).await.unwrap();
        assert_eq!(recv(&mut b).await, Some(packet(40, 13)));
        assert_eq!(b.stats().refused_access, refused);
    });
}

#[test]
fn codes_that_check_spend_none_of_the_budget() {
    run(async {
        let code = access("s3cret", 16);
        let config = TcpConfig {
            access: Some(code.clone()),
            ..TcpConfig::default()
        };
        let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), config)
            .await
            .unwrap();
        let mut raw = TcpStream::connect(acceptor.local_addr().unwrap())
            .await
            .unwrap();
        let mut b = acceptor.accept(InterfaceId::new(2)).await.unwrap();
        let junk = access("other", 16).code().seal(&packet(40, 14)).unwrap();
        let good = code.code().seal(&packet(40, 15)).unwrap();
        // Many good frames, then one short of the budget's junk: the last
        // good frame is still checked and delivered (D134).
        let mut stream = Vec::new();
        for _ in 0..20 {
            stream.extend(encode_frame(&good));
        }
        for _ in 1..FAILED_CODES_BURST {
            stream.extend(encode_frame(&junk));
        }
        stream.extend(encode_frame(&good));
        raw.write_all(&stream).await.unwrap();
        for _ in 0..21 {
            assert_eq!(recv(&mut b).await, Some(packet(40, 15)));
        }
        assert_eq!(b.stats().refused_access, u64::from(FAILED_CODES_BURST) - 1);
    });
}

#[test]
fn udp_with_one_code_carries_packets_and_refuses_others() {
    run(async {
        let any = "127.0.0.1:0".parse().unwrap();
        let code = access("s3cret", ACCESS_CODE_MAX);
        let raw = UdpSocket::bind(any).await.unwrap();
        let mut b = open_udp_with(
            InterfaceId::new(2),
            any,
            raw.local_addr().unwrap(),
            Some(code.clone()),
        )
        .await
        .unwrap();
        let a = open_udp_with(
            InterfaceId::new(1),
            any,
            b.local_addr().unwrap(),
            Some(code.clone()),
        )
        .await
        .unwrap();
        a.send(packet(MTU, 8)).unwrap();
        assert_eq!(recv(&mut b).await, Some(packet(MTU, 8)));
        let to = b.local_addr().unwrap();
        let other = access("other", ACCESS_CODE_MAX)
            .code()
            .seal(&packet(60, 9))
            .unwrap();
        raw.send_to(&other, to).await.unwrap();
        raw.send_to(&packet(60, 10), to).await.unwrap();
        let plain = open_udp(InterfaceId::new(3), any, any).await.unwrap();
        raw.send_to(
            &code.code().seal(&packet(60, 11)).unwrap(),
            plain.local_addr().unwrap(),
        )
        .await
        .unwrap();
        let counted = async {
            while b.stats().refused_access < 2 || plain.stats().refused_access < 1 {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(WAIT, counted).await.unwrap();
        assert!(b.try_recv().is_none());
    });
}

#[test]
fn a_shared_code_is_equal_to_itself_only() {
    let code = access("s3cret", 16);
    assert_eq!(code, code.clone());
    assert_ne!(code, access("s3cret", 16), "made apart, though alike");
    assert!(!format!("{code:?}").contains("s3cret"));
}
