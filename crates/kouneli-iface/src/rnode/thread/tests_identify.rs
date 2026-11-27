//! The RNode driver identifying its station on an amateur channel (spec §7,
//! D106, D110): before its first packet, on the interval while it sends,
//! and when it stops, each as a data frame of the callsign padded to 15
//! bytes. A fake device on a loopback TCP port answers as the ADR 0005
//! captures did; the radio is never turned on (D69).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Instant;

use core::time::Duration;

use crate::radio::{
    Bandwidth, Callsign, Channel, CodingRate, Identification, Region, SpreadingFactor,
};
use crate::rnode::{Rnode, RnodeConfig};
use crate::{FrameDecoder, Framing, Interface, InterfaceId};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

const ID: InterfaceId = InterfaceId::new(8);

/// M0ABC's identification frame.
const FRAME: &[u8; 15] = b"M0ABC\0\0\0\0\0\0\0\0\0\0";

const fn ms(n: u64) -> Duration {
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

/// An RNode on 70 cm at SF7 and 125 kHz, identifying as M0ABC every
/// `interval`.
fn amateur(interval: Duration) -> RnodeConfig {
    let callsign = Callsign::new("M0ABC").unwrap();
    RnodeConfig {
        region: Region::Amateur,
        channel: Channel {
            frequency_hz: 433_500_000,
            bandwidth: Bandwidth::Khz125,
        },
        spreading_factor: SpreadingFactor::new(7).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 10,
        identification: Some(Identification::new(callsign, interval).unwrap()),
    }
}

/// A plain packet of `len` bytes, which an amateur channel carries.
fn plain(fill: u8, len: usize) -> Vec<u8> {
    let flags = Flags {
        context_flag: false,
        propagation: Propagation::Broadcast,
        destination_type: DestinationType::Plain,
        packet_type: PacketType::Data,
    };
    let payload = vec![fill; len.checked_sub(19).unwrap()];
    Packet {
        flags,
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([3; 16]),
        context: 0,
        payload: &payload,
    }
    .encode(MTU)
    .unwrap()
}

/// The fake device's side: every frame it reads, and when.
struct Device {
    frames: mpsc::Receiver<(Instant, Vec<u8>)>,
}

impl Device {
    /// Frames read until one satisfies `done`, or panics after 8 s.
    fn until(&self, done: impl Fn(&[u8]) -> bool) -> (Instant, Vec<u8>) {
        let deadline = Instant::now().checked_add(Duration::from_secs(8)).unwrap();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let seen = self.frames.recv_timeout(left).unwrap();
            if done(&seen.1) {
                return seen;
            }
        }
    }

    /// Waits until the device has read the last setting.
    fn set_up(&self) {
        self.until(|frame| frame[0] == 0x05);
    }

    /// The next data frame the driver writes, without its command byte, and
    /// when it was read.
    fn data(&self) -> (Instant, Vec<u8>) {
        let (at, frame) = self.until(|frame| frame[0] == 0x00);
        (at, frame[1..].to_vec())
    }

    /// Whether the device reads no data frame for `quiet`, or until the
    /// port closes.
    fn no_data_for(&self, quiet: Duration) -> bool {
        let deadline = Instant::now().checked_add(quiet).unwrap();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.frames.recv_timeout(left) {
                Ok((_, frame)) if frame[0] == 0x00 => return false,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return true,
            }
        }
    }
}

/// A fake device on loopback that answers detection and echoes every
/// setting, and the driver's end, whose reads time out as a serial port's
/// do.
fn device() -> (TcpStream, Device) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    port.set_read_timeout(Some(ms(100))).unwrap();
    port.set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    let mut writer = stream.try_clone().unwrap();
    let (tx, frames) = mpsc::sync_channel(1_024);
    thread::spawn(move || {
        let mut decoder = FrameDecoder::with_framing(Framing::Kiss, usize::MAX);
        let mut buf = [0_u8; 512];
        while let Ok(n @ 1..) = stream.read(&mut buf) {
            for frame in decoder.push(&buf[..n]) {
                let reply = match frame[0] {
                    0x08 => Some(vec![0x08, 0x46]),
                    0x01..=0x06 => Some(frame.clone()),
                    _ => None,
                };
                let echoed = reply
                    .is_none_or(|answer| writer.write_all(&Framing::Kiss.encode(&answer)).is_ok());
                if !echoed || tx.send((Instant::now(), frame)).is_err() {
                    return;
                }
            }
        }
    });
    (port, Device { frames })
}

/// An amateur RNode started on a fake device.
fn started(interval: Duration) -> (Interface, Device) {
    let (port, device) = device();
    let interface = Rnode::new(amateur(interval)).unwrap().start(ID, port);
    (interface.unwrap(), device)
}

#[test]
fn an_amateur_rnode_identifies_before_its_first_packet_and_when_it_stops() {
    within(an_amateur_rnode_identifies_before_its_first_packet_and_when_it_stops_body);
}

fn an_amateur_rnode_identifies_before_its_first_packet_and_when_it_stops_body() {
    let (interface, device) = started(Duration::from_secs(600));
    assert!(!interface.encryption_allowed());
    let first = plain(0x41, 60);
    interface.send(first.clone()).unwrap();
    assert_eq!(device.data().1, FRAME);
    assert_eq!(device.data().1, first);
    // Within the interval, the next packet goes alone.
    let second = plain(0x42, 60);
    interface.send(second.clone()).unwrap();
    assert_eq!(device.data().1, second);
    // It has sent since it identified, so it identifies as it stops.
    drop(interface);
    assert_eq!(device.data().1, FRAME);
    assert!(device.no_data_for(ms(500)));
}

#[test]
fn a_quiet_amateur_rnode_never_identifies() {
    within(a_quiet_amateur_rnode_never_identifies_body);
}

fn a_quiet_amateur_rnode_never_identifies_body() {
    let (interface, device) = started(Duration::from_secs(600));
    device.set_up();
    assert!(device.no_data_for(ms(1_000)));
    drop(interface);
    assert!(device.no_data_for(ms(500)));
}

#[test]
fn while_it_sends_it_identifies_on_the_interval_then_goes_quiet() {
    within(while_it_sends_it_identifies_on_the_interval_then_goes_quiet_body);
}

fn while_it_sends_it_identifies_on_the_interval_then_goes_quiet_body() {
    let minute = Duration::from_secs(60);
    let mut rnode = Rnode::new(amateur(minute)).unwrap();
    // An earlier start of the same RNode identified, then sent, nearly a
    // minute ago on the gate's clock, rather than the test waiting a minute:
    // the interval runs out 4 s from now, well after the device is set up.
    rnode.epoch = Instant::now()
        .checked_sub(minute.checked_sub(ms(4_000)).unwrap())
        .unwrap();
    let due = rnode.epoch.checked_add(minute).unwrap();
    {
        let mut gate = rnode.gate.lock().unwrap();
        let (id, _) = gate.identify(Duration::ZERO).unwrap();
        gate.admit(&plain(0x41, 60), id.end).unwrap();
        assert_eq!(gate.next_identification(), Some(minute));
    }
    let (port, device) = device();
    let interface = rnode.start(ID, port).unwrap();
    // With nothing to send, it identifies once the interval is out, and not
    // before.
    device.set_up();
    let before = due.saturating_duration_since(Instant::now());
    assert!(device.no_data_for(before.saturating_sub(ms(200))));
    let (at, frame) = device.data();
    assert_eq!(frame, FRAME);
    assert!(at >= due);
    // Then, having sent nothing since, it neither identifies again nor as
    // it stops.
    assert!(device.no_data_for(ms(1_000)));
    drop(interface);
    assert!(device.no_data_for(ms(500)));
}

/// A port that takes everything but data frames, as if the device failed as
/// the identification went.
struct NoData(TcpStream);

impl Read for NoData {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for NoData {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.starts_with(&[0xC0, 0x00]) {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

#[test]
fn an_identification_that_fails_to_write_is_still_owed() {
    within(an_identification_that_fails_to_write_is_still_owed_body);
}

fn an_identification_that_fails_to_write_is_still_owed_body() {
    let (port, _device) = device();
    let rnode = Rnode::new(amateur(Duration::from_secs(600))).unwrap();
    let interface = rnode.start(ID, NoData(port)).unwrap();
    interface.send(plain(0x41, 60)).unwrap();
    let deadline = Instant::now().checked_add(Duration::from_secs(8)).unwrap();
    while !interface.is_closed() {
        assert!(Instant::now() < deadline, "the driver didn't stop");
        thread::sleep(ms(20));
    }
    // Another start of the same RNode must identify before anything else.
    let gate = rnode.gate.lock().unwrap();
    assert!(gate.owes_identification());
    assert!(gate.wants_identification(rnode.epoch.elapsed(), true));
}

#[test]
fn a_driver_stopping_runs_until_it_has_identified() {
    within(a_driver_stopping_runs_until_it_has_identified_body);
}

fn a_driver_stopping_runs_until_it_has_identified_body() {
    let (port, device) = device();
    let mut config = amateur(Duration::from_secs(600));
    config.spreading_factor = SpreadingFactor::new(9).unwrap();
    let rnode = Rnode::new(config).unwrap();
    let drivers = rnode.drivers();
    assert_eq!(drivers.running(), 0);
    let interface = rnode.start(ID, port).unwrap();
    assert_eq!(drivers.running(), 1);
    // 400 bytes at SF9 and 125 kHz are on air for nearly two seconds.
    interface.send(plain(0x41, 400)).unwrap();
    assert_eq!(device.data().1, FRAME);
    let (sent, _) = device.data();
    drop(interface);
    // The interface is gone, but the driver waits the packet out to
    // identify, and counts as running until it has.
    thread::sleep(ms(800).saturating_sub(sent.elapsed()));
    assert_eq!(drivers.running(), 1, "stopped before identifying");
    assert_eq!(device.data().1, FRAME);
    let deadline = Instant::now().checked_add(Duration::from_secs(4)).unwrap();
    while drivers.running() > 0 {
        assert!(Instant::now() < deadline, "still running");
        thread::sleep(ms(10));
    }
}
