//! KISS TNCs in the runner (ADR 0015, D103, D104): a software TNC over
//! loopback TCP or a TNC on a serial port, connected from the blocking pool,
//! handed to the node, and connected again after it hangs up, as RNodes are
//! (D67). A fake TNC listens on 127.0.0.1. Nothing transmits.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::future::Future;
use std::io::Read;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::Duration;

use kouneli_core::{Aspect, InboundConfig};
use kouneli_iface::kiss::{KissConfig, KissConfigError, TncSettings};
use kouneli_iface::radio::{ChannelSpan, Region};
use kouneli_iface::{FrameDecoder, Framing, InterfaceId, InterfaceKind};
use kouneli_runner::{KissOpenError, KissPort, NodeOptions};
use tokio::time::{Instant, sleep};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn config() -> KissConfig {
    KissConfig {
        region: Region::Eu868,
        channel: ChannelSpan {
            frequency_hz: 869_525_000,
            width_hz: NonZeroU32::new(25_000).unwrap(),
        },
        bits_per_second: NonZeroU32::new(9_600).unwrap(),
        tx_power_dbm: 14,
        tnc: TncSettings {
            tx_delay: Duration::from_millis(300),
            persistence: 63,
            slot_time: Duration::from_millis(100),
            tx_tail: Duration::from_millis(30),
        },
        flow_control: false,
        max_frame: InterfaceKind::Kiss.mtu(),
        identification: None,
    }
}

fn node() -> support::TestNode {
    support::start_with(InboundConfig::default(), NodeOptions::default())
}

/// Waits until `check` holds, for at most `limit`.
async fn soon(limit: Duration, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now().checked_add(limit).unwrap();
    while !check() {
        assert!(Instant::now() < deadline, "not within {limit:?}");
        sleep(Duration::from_millis(20)).await;
    }
}

/// A fake TNC listening on loopback, which never blocks the runtime.
fn tnc() -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

/// The command byte of every frame the TNC reads in 6 s.
fn read_commands(stream: &mut TcpStream) -> Vec<u8> {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let until = std::time::Instant::now()
        .checked_add(Duration::from_secs(6))
        .unwrap();
    let mut decoder = FrameDecoder::with_framing(Framing::Kiss, usize::MAX);
    let mut commands = Vec::new();
    let mut buf = [0_u8; 512];
    while std::time::Instant::now() < until {
        if let Ok(n @ 1..) = stream.read(&mut buf) {
            commands.extend(decoder.push(&buf[..n]).into_iter().map(|frame| frame[0]));
        }
    }
    commands
}

/// The next connection to `listener`, within 8 s.
async fn accepted(listener: &TcpListener) -> TcpStream {
    let mut stream = None;
    soon(Duration::from_secs(8), || {
        stream = listener.accept().ok().map(|(stream, _)| stream);
        stream.is_some()
    })
    .await;
    stream.unwrap()
}

#[test]
fn a_software_tnc_over_tcp_is_connected_and_reaches_the_node() {
    run(async {
        let node = node();
        let _destination = node.register(&Aspect::new("kiss.held").unwrap());
        let listener = tnc();
        let port = KissPort::Tcp(listener.local_addr().unwrap());
        node.open_kiss(config(), port).unwrap();
        let mut stream = accepted(&listener).await;
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
        let id = InterfaceId::new(1);
        assert!(node.inspect(|engine| engine.encryption_allowed(id)));
        assert_eq!(node.inspect(|engine| engine.air_timing(id)), None);
        // The TNC's settings come 2 s after connecting. The destination
        // registered before the TNC opened is announced on it at once, and goes
        // nowhere near the TNC: nothing is transmitted until item 8 (D104).
        // Read on the blocking pool, so the node runs meanwhile.
        let commands = tokio::task::spawn_blocking(move || read_commands(&mut stream))
            .await
            .unwrap();
        assert_eq!(
            commands[..5],
            [0x01, 0x02, 0x03, 0x04, 0x05],
            "the settings"
        );
        assert!(
            !commands.contains(&0x00),
            "a data frame was written: {commands:?}"
        );
    });
}

#[test]
fn a_software_tnc_is_connected_again_after_it_hangs_up() {
    run(async {
        let node = node();
        let listener = tnc();
        let port = KissPort::Tcp(listener.local_addr().unwrap());
        node.open_kiss(config(), port).unwrap();
        let first = accepted(&listener).await;
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
        first.shutdown(Shutdown::Both).unwrap();
        let _again = accepted(&listener).await;
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
    });
}

#[test]
fn a_serial_port_that_wont_open_gives_no_interface() {
    run(async {
        let node = node();
        let port = KissPort::Serial {
            path: PathBuf::from("/dev/kouneli-no-such-tnc"),
            baud: NonZeroU32::new(9_600).unwrap(),
        };
        node.open_kiss(config(), port).unwrap();
        sleep(Duration::from_secs(2)).await;
        assert_eq!(node.interfaces(), 0);
    });
}

#[test]
fn a_configuration_the_region_refuses_opens_nothing() {
    run(async {
        let node = node();
        let listener = tnc();
        let mut amateur = config();
        amateur.region = Region::Amateur;
        let port = KissPort::Tcp(listener.local_addr().unwrap());
        assert_eq!(
            node.open_kiss(amateur, port),
            Err(KissOpenError::Refused(KissConfigError::Amateur))
        );
        // Ports that could never open are refused up front, not retried.
        let remote = KissPort::Tcp("192.0.2.1:8001".parse().unwrap());
        assert!(matches!(
            node.open_kiss(config(), remote),
            Err(KissOpenError::NotLoopback(_))
        ));
        let odd = KissPort::Serial {
            path: PathBuf::from("/dev/ttyUSB0"),
            baud: NonZeroU32::new(12_345).unwrap(),
        };
        assert!(matches!(
            node.open_kiss(config(), odd),
            Err(KissOpenError::Baud(_))
        ));
        sleep(Duration::from_millis(500)).await;
        assert!(listener.accept().is_err(), "nothing connected");
        // A serial TNC is charged at the port's own baud rate.
        let serial = KissPort::Serial {
            path: PathBuf::from("/dev/ttyUSB0"),
            baud: NonZeroU32::new(9_600).unwrap(),
        };
        assert_eq!(
            serial.link(),
            kouneli_iface::kiss::KissLink::Serial {
                baud: NonZeroU32::new(9_600).unwrap()
            }
        );
    });
}
