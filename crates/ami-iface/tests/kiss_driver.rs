//! The KISS driver (ADR 0015 decision 3, D102, D103): a KISS session, the
//! transmit gate and a blocking port on their own thread, behind the same
//! `Interface` as TCP and UDP. A fake TNC on a loopback TCP port, as a
//! software TNC would be, reads what the driver writes and answers as the
//! reference's TNC was observed to (D101). Nothing transmits.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Instant;

use core::num::NonZeroU32;
use core::time::Duration;

use ami_iface::kiss::{
    CHANNEL_ACCESS_BASE, Kiss, KissConfig, KissConfigError, KissLink, TncSettings, channel_access,
    connect_tnc,
};
use ami_iface::radio::{ChannelSpan, Region};
use ami_iface::{FrameDecoder, Framing, Interface, InterfaceId, InterfaceKind};
use ami_types::limits::MTU;

const ID: InterfaceId = InterfaceId::new(9);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Runs `body` on its own thread and fails if it takes over 40 s.
fn within(body: fn()) {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        body();
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(40)).unwrap();
}

fn tnc(persistence: u8, slot_time: Duration) -> TncSettings {
    TncSettings {
        tx_delay: ms(300),
        persistence,
        slot_time,
        tx_tail: ms(30),
    }
}

/// 9,600 baud in the EU's 10% sub-band, so frames clear the gate quickly.
fn config(flow_control: bool) -> KissConfig {
    KissConfig {
        region: Region::Eu868,
        channel: ChannelSpan {
            frequency_hz: 869_525_000,
            width_hz: NonZeroU32::new(25_000).unwrap(),
        },
        bits_per_second: NonZeroU32::new(9_600).unwrap(),
        tx_power_dbm: 14,
        tnc: tnc(100, ms(40)),
        flow_control,
        max_frame: MTU,
    }
}

/// A frame the TNC read, and when.
type Seen = (Instant, Vec<u8>);

/// The fake TNC's side: every frame it reads, and its end of the stream.
struct Tnc {
    frames: mpsc::Receiver<Seen>,
    stream: TcpStream,
}

impl Tnc {
    /// Frames read until one satisfies `done`, or panics after 8 s.
    fn until(&self, done: impl Fn(&[u8]) -> bool) -> Vec<Seen> {
        let deadline = Instant::now().checked_add(Duration::from_secs(8)).unwrap();
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let frame = self.frames.recv_timeout(left).unwrap();
            let found = done(&frame.1);
            seen.push(frame);
            if found {
                return seen;
            }
        }
    }

    /// The next data frame the driver writes, without its command byte, and
    /// when it was read.
    fn data(&self) -> (Instant, Vec<u8>) {
        let (at, frame) = self.until(|frame| frame[0] == 0x00).pop().unwrap();
        (at, frame[1..].to_vec())
    }

    /// Writes `content` to the driver as one KISS frame.
    fn write(&mut self, content: &[u8]) {
        let frame = Framing::Kiss.encode(content);
        self.stream.write_all(&frame).unwrap();
    }

    /// Writes a data frame on port 0 carrying `packet`.
    fn send(&mut self, packet: &[u8]) {
        let mut frame = vec![0x00];
        frame.extend_from_slice(packet);
        self.write(&frame);
    }
}

/// A fake TNC listening on loopback, and the driver's end of a connection.
fn tnc_pair() -> (TcpStream, Tnc) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = connect_tnc(listener.local_addr().unwrap()).unwrap();
    let (stream, _) = listener.accept().unwrap();
    let mut reader = stream.try_clone().unwrap();
    let (tx, frames) = mpsc::sync_channel(1_024);
    thread::spawn(move || {
        let mut decoder = FrameDecoder::with_framing(Framing::Kiss, usize::MAX);
        let mut buf = [0_u8; 512];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            for frame in decoder.push(&buf[..n]) {
                if tx.send((Instant::now(), frame)).is_err() {
                    return;
                }
            }
        }
    });
    (port, Tnc { frames, stream })
}

/// A KISS interface for `config` connected over TCP to a fake TNC.
fn connected(config: KissConfig) -> (Interface, Tnc) {
    let (port, tnc) = tnc_pair();
    let kiss = Kiss::new(config, KissLink::Tcp).unwrap();
    (kiss.start(ID, port).unwrap(), tnc)
}

/// Polls `check` until it holds, or panics after `limit`.
fn soon(limit: Duration, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now().checked_add(limit).unwrap();
    while !check() {
        assert!(Instant::now() < deadline, "not within {limit:?}");
        thread::sleep(ms(20));
    }
}

fn packet(fill: u8, len: usize) -> Vec<u8> {
    vec![fill; len]
}

#[test]
fn a_kiss_tnc_over_tcp_carries_packets_both_ways() {
    within(a_kiss_tnc_over_tcp_carries_packets_both_ways_body);
}

fn a_kiss_tnc_over_tcp_carries_packets_both_ways_body() {
    let (mut interface, mut tnc) = connected(config(false));
    assert_eq!(
        (interface.id(), interface.kind()),
        (ID, InterfaceKind::Kiss)
    );
    assert!(InterfaceKind::Kiss.is_shared());
    assert_eq!(InterfaceKind::Kiss.default_bitrate_bps(), 1_200);
    assert_eq!(interface.bitrate_bps(), 9_600);
    assert!(interface.encryption_allowed());
    assert!(interface.air().is_none(), "LoRa timing only");
    // Queued before the TNC is set up, it waits until it is.
    let early = packet(0x41, 60);
    interface.send(early.clone()).unwrap();
    let settings = tnc.until(|frame| frame[0] == 0x05);
    assert_eq!(settings.len(), 5, "no data before the settings");
    let (handed, data) = tnc.data();
    assert_eq!(data, early);
    // Reported sent, ending no sooner than its time on air after it went.
    let airtime = config(false).airtime().time_on_air(60);
    let mut sent = None;
    soon(Duration::from_secs(3), || {
        sent = interface.try_sent();
        sent.is_some()
    });
    let (packet_sent, ended) = sent.unwrap();
    assert_eq!(packet_sent, early);
    assert!(ended >= handed.checked_add(airtime).unwrap());
    // From the TNC: a malformed frame, another station's identification,
    // then a packet. Once the packet is up, the malformed frame is counted
    // and the identification isn't.
    tnc.write(&[0x00, 0xFF, 0xFE]);
    tnc.write(b"\x00AMI0TST\x00\x00\x00\x00\x00\x00\x00\x00");
    let incoming = packet(0x42, 80);
    tnc.send(&incoming);
    let mut got = None;
    soon(Duration::from_secs(5), || {
        got = interface.try_recv();
        got.is_some()
    });
    assert_eq!(got.unwrap(), incoming);
    assert_eq!(interface.stats().bad_frames, 1);
}

#[test]
fn radio_1_without_flow_control_the_next_frame_waits_for_the_gate() {
    within(radio_1_without_flow_control_the_next_frame_waits_for_the_gate_body);
}

fn radio_1_without_flow_control_the_next_frame_waits_for_the_gate_body() {
    let (interface, tnc) = connected(config(false));
    tnc.until(|frame| frame[0] == 0x05);
    interface.send(packet(0x41, 40)).unwrap();
    interface.send(packet(0x42, 40)).unwrap();
    let (first, _) = tnc.data();
    let (second, data) = tnc.data();
    assert_eq!(data, packet(0x42, 40));
    // Charged its channel access and its time on air, at least.
    let access = channel_access(&config(false).tnc).unwrap();
    let airtime = config(false).airtime().time_on_air(40);
    let spacing = access.checked_add(airtime).unwrap();
    // Less a margin for the reader thread's own lateness.
    assert!(second.duration_since(first) >= spacing.checked_sub(ms(200)).unwrap());
}

#[test]
fn with_flow_control_the_next_frame_waits_for_the_tncs_ready() {
    within(with_flow_control_the_next_frame_waits_for_the_tncs_ready_body);
}

fn with_flow_control_the_next_frame_waits_for_the_tncs_ready_body() {
    let (interface, mut tnc) = connected(config(true));
    let settings = tnc.until(|frame| frame[0] == 0x0F);
    assert_eq!(settings.last().unwrap().1, [0x0F, 0x01]);
    for fill in [0x41, 0x42, 0x43] {
        interface.send(packet(fill, 40)).unwrap();
    }
    let (first, _) = tnc.data();
    // Long past the gate's spacing, the second still waits for READY.
    let waited = tnc.frames.recv_timeout(ms(2_500));
    assert!(waited.is_err(), "sent without READY: {waited:?}");
    tnc.write(&[0x0F, 0x01]);
    let asked = Instant::now();
    let (second, data) = tnc.data();
    assert_eq!(data, packet(0x42, 40));
    assert!(second.duration_since(asked) < ms(2_000));
    // With no READY at all, the third goes once the wait runs out, 5 s
    // after the second.
    let (third, data) = tnc.data();
    assert_eq!(data, packet(0x43, 40));
    assert!(third.duration_since(second) >= ms(4_500));
    assert!(third.duration_since(first) > ms(7_000));
}

#[test]
fn a_packet_that_cant_be_framed_is_refused_and_counted() {
    within(a_packet_that_cant_be_framed_is_refused_and_counted_body);
}

fn a_packet_that_cant_be_framed_is_refused_and_counted_body() {
    let (interface, tnc) = connected(config(false));
    tnc.until(|frame| frame[0] == 0x05);
    interface.send(Vec::new()).unwrap();
    interface.send(packet(0x41, 40)).unwrap();
    assert_eq!(tnc.data().1, packet(0x41, 40));
    soon(Duration::from_secs(2), || {
        interface.stats().refused_radio == 1
    });
}

#[test]
fn radio_1_every_start_of_one_tnc_shares_its_airtime_history() {
    within(radio_1_every_start_of_one_tnc_shares_its_airtime_history_body);
}

fn radio_1_every_start_of_one_tnc_shares_its_airtime_history_body() {
    // 0.1% of the hour at 868.3 MHz is 3.6 s: four of these frames, each
    // charged about 0.83 s.
    let mut tight = config(false);
    tight.channel.frequency_hz = 868_300_000;
    let kiss = Kiss::new(tight, KissLink::Tcp).unwrap();
    let (port, tnc) = tnc_pair();
    let first = kiss.start(ID, port).unwrap();
    tnc.until(|frame| frame[0] == 0x05);
    for fill in 0..4 {
        first.send(packet(fill, 40)).unwrap();
        tnc.data();
    }
    drop(first);
    // Started again, as after the TNC was unplugged, it has no room left.
    let (port, tnc) = tnc_pair();
    let again = kiss.clone().start(ID, port).unwrap();
    tnc.until(|frame| frame[0] == 0x05);
    again.send(packet(0x41, 40)).unwrap();
    soon(Duration::from_secs(3), || again.stats().refused_radio == 1);
    assert!(tnc.frames.recv_timeout(ms(300)).is_err());
}

#[test]
fn the_interface_closes_when_the_tnc_hangs_up_and_the_thread_when_it_is_dropped() {
    within(the_interface_closes_when_the_tnc_hangs_up_and_the_thread_when_it_is_dropped_body);
}

fn the_interface_closes_when_the_tnc_hangs_up_and_the_thread_when_it_is_dropped_body() {
    let (interface, tnc) = connected(config(false));
    tnc.until(|frame| frame[0] == 0x05);
    // Its reader holds a clone, so close the connection itself.
    tnc.stream.shutdown(Shutdown::Both).unwrap();
    soon(Duration::from_secs(5), || interface.is_closed());
    // Dropped, the driver's thread ends and closes its end.
    let (interface, tnc) = connected(config(false));
    tnc.until(|frame| frame[0] == 0x05);
    drop(interface);
    let closed = tnc.frames.recv_timeout(Duration::from_secs(5));
    assert_eq!(closed, Err(RecvTimeoutError::Disconnected));
}

#[test]
fn radio_1_the_channel_access_allowance_covers_the_tncs_persistence() {
    // It sends at once with chance 101 in 256, else waits a slot: 9 waits
    // to have sent with 99% chance, a slot more for TNCs that wait before
    // every draw, after 50 ms for the TNC itself.
    assert_eq!(channel_access(&tnc(100, ms(40))), Some(ms(450)));
    assert_eq!(channel_access(&tnc(255, ms(40))), Some(ms(90)));
    assert_eq!(
        channel_access(&tnc(0, Duration::ZERO)),
        Some(CHANNEL_ACCESS_BASE)
    );
    // Slots count as the TNC is sent them, rounded up to 10 ms.
    assert_eq!(channel_access(&tnc(100, ms(35))), Some(ms(450)));
    // 1 in 256 a slot would need over 47 s: refused, not capped.
    assert_eq!(channel_access(&tnc(0, ms(40))), None);
    let mut slow = config(false);
    slow.tnc = tnc(0, ms(40));
    assert_eq!(
        Kiss::new(slow, KissLink::Tcp).err(),
        Some(KissConfigError::ChannelAccess)
    );
}

#[test]
fn a_configuration_the_region_refuses_or_a_remote_tnc_starts_nothing() {
    let mut amateur = config(false);
    amateur.region = Region::Amateur;
    let serial = KissLink::Serial {
        baud: NonZeroU32::new(9_600).unwrap(),
    };
    assert_eq!(
        Kiss::new(amateur, serial).err(),
        Some(KissConfigError::Amateur)
    );
    assert!(Kiss::new(config(false), serial).is_ok());
    let remote: SocketAddr = "192.0.2.1:8001".parse().unwrap();
    assert_eq!(
        connect_tnc(remote).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[cfg(all(feature = "serial", unix))]
#[test]
fn a_kiss_tnc_on_a_serial_port_at_9600_baud_is_set_up() {
    within(a_kiss_tnc_on_a_serial_port_at_9600_baud_is_set_up_body);
}

#[cfg(all(feature = "serial", unix))]
fn a_kiss_tnc_on_a_serial_port_at_9600_baud_is_set_up_body() {
    use ami_iface::serial::open_port_at;
    use nix::pty::openpty;
    use nix::unistd::ttyname;

    let pair = openpty(None, None).unwrap();
    let port = open_port_at(&ttyname(&pair.slave).unwrap(), 9_600).unwrap();
    let mut master = std::fs::File::from(pair.master);
    let baud = NonZeroU32::new(9_600).unwrap();
    let kiss = Kiss::new(config(false), KissLink::Serial { baud }).unwrap();
    let _interface = kiss.start(ID, port).unwrap();
    let mut decoder = FrameDecoder::with_framing(Framing::Kiss, usize::MAX);
    let mut frames = Vec::new();
    let mut buf = [0_u8; 64];
    while frames.len() < 5 {
        let n = master.read(&mut buf).unwrap();
        frames.extend(decoder.push(&buf[..n]));
    }
    assert_eq!(frames[0], [0x01, 0x1E]);
    assert_eq!(frames[4], [0x05, 0x00]);
}
