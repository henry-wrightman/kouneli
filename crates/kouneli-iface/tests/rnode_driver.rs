//! The RNode driver (decision register D66): a session, the transmit gate
//! and a blocking port on their own thread, behind the same `Interface` as
//! TCP and UDP. A pseudo-terminal plays a device that answers as the ADR
//! 0005 captures did. The radio is never turned on.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]
#![cfg(all(feature = "serial", unix))]

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Instant;

use core::time::Duration;

use kouneli_iface::radio::{
    Bandwidth, Callsign, Channel, CodingRate, Identification, LoraParams, Region, SpreadingFactor,
};
use kouneli_iface::rnode::{RnodeConfig, open_port, start};
use kouneli_iface::{FrameDecoder, Framing, Interface, InterfaceId, InterfaceKind};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};
use nix::pty::openpty;
use nix::unistd::ttyname;

const ID: InterfaceId = InterfaceId::new(7);
const DETECT: [u8; 2] = [0x08, 0x73];
const RADIO_OFF: [u8; 2] = [0x06, 0x00];
/// Radio state on: what the driver must never write.
const RADIO_ON: [u8; 2] = [0x06, 0x01];

/// Runs `body` on its own thread and fails if it takes over 20 s.
fn within(body: fn()) {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        body();
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap();
}

fn config(region: Region, frequency_hz: u64, bandwidth: Bandwidth, sf: u8) -> RnodeConfig {
    RnodeConfig {
        region,
        channel: Channel {
            frequency_hz,
            bandwidth,
        },
        spreading_factor: SpreadingFactor::new(sf).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 10,
        identification: (region == Region::Amateur).then(m0abc),
    }
}

/// M0ABC, at the default interval: what an amateur channel needs.
fn m0abc() -> Identification {
    Identification::with_default_interval(Callsign::new("M0ABC").unwrap())
}

fn us() -> RnodeConfig {
    config(Region::Us915, 915_000_000, Bandwidth::Khz500, 7)
}

/// A frame the device read, and when.
type Seen = (Instant, Vec<u8>);

/// The device's side: every frame it reads, and a way to send it frames.
struct Device {
    frames: mpsc::Receiver<Seen>,
    port: File,
}

/// A device on a pty that answers detection and echoes every setting, if
/// `answers`, and reports every frame it reads. Returns the port end for
/// the driver.
fn device(answers: bool) -> (File, Device) {
    let pair = openpty(None, None).unwrap();
    let port = open_port(&ttyname(&pair.slave).unwrap()).unwrap();
    let mut master = File::from(pair.master);
    let writer = master.try_clone().unwrap();
    let (tx, frames) = mpsc::sync_channel(1_024);
    thread::spawn(move || {
        let mut decoder = FrameDecoder::with_framing(Framing::Kiss, usize::MAX);
        let mut buf = [0_u8; 512];
        while let Ok(n @ 1..) = master.read(&mut buf) {
            for frame in decoder.push(&buf[..n]) {
                let answer = if frame == DETECT {
                    vec![0x08, 0x46]
                } else {
                    frame.clone()
                };
                let is_setting = (0x01..=0x06).contains(&frame[0]) || frame[0] == 0x08;
                if answers
                    && is_setting
                    && master.write_all(&Framing::Kiss.encode(&answer)).is_err()
                {
                    return;
                }
                if tx.send((Instant::now(), frame)).is_err() {
                    return;
                }
            }
        }
    });
    (
        port,
        Device {
            frames,
            port: writer,
        },
    )
}

impl Device {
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

    /// Waits until the driver has written the last setting.
    fn configured(&self) -> Vec<Seen> {
        self.until(|frame| frame[0] == 0x05)
    }

    /// The next data frame the driver writes.
    fn data(&self) -> Seen {
        self.until(|frame| frame[0] == 0x00).pop().unwrap()
    }

    /// Sends the driver a received packet.
    fn receive(&mut self, packet: &[u8]) {
        let mut frame = vec![0x00];
        frame.extend_from_slice(packet);
        self.port.write_all(&Framing::Kiss.encode(&frame)).unwrap();
    }
}

fn packet(destination_type: DestinationType, len: usize) -> Vec<u8> {
    let payload = vec![7; len.checked_sub(19).unwrap()];
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([3; 16]),
        context: 0,
        payload: &payload,
    }
    .encode(MTU)
    .unwrap()
}

/// Polls `check` until it holds, or panics after `limit`.
fn soon(limit: Duration, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now().checked_add(limit).unwrap();
    while !check() {
        assert!(Instant::now() < deadline, "not within {limit:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The next packet the interface received, or panics after 5 s.
fn received(interface: &mut Interface) -> Vec<u8> {
    let mut got = None;
    soon(Duration::from_secs(5), || {
        got = interface.try_recv();
        got.is_some()
    });
    got.unwrap()
}

#[test]
fn a_configured_rnode_carries_packets_both_ways_with_its_radio_off() {
    within(a_configured_rnode_carries_packets_both_ways_with_its_radio_off_body);
}

fn a_configured_rnode_carries_packets_both_ways_with_its_radio_off_body() {
    let (port, mut device) = device(true);
    let mut interface = start(ID, port, us()).unwrap();
    assert_eq!(interface.id(), ID);
    assert_eq!(interface.kind(), InterfaceKind::Rnode);
    assert!(InterfaceKind::Rnode.is_shared());
    assert_eq!(InterfaceKind::Rnode.default_bitrate_bps(), 300);
    assert!(interface.encryption_allowed());
    // Queued before the device is configured, it waits until it is.
    let early = packet(DestinationType::Single, 120);
    interface.send(early.clone()).unwrap();
    let mut written: Vec<Vec<u8>> = device.configured().into_iter().map(|(_, f)| f).collect();
    // Detection, then the radio off before any other setting.
    assert_eq!(written[..2], [DETECT.to_vec(), RADIO_OFF.to_vec()]);
    let (_, down) = device.data();
    assert_eq!(down[1..], early[..]);
    written.push(down);
    // Up: a packet the device received.
    let up = packet(DestinationType::Single, 80);
    device.receive(&up);
    assert_eq!(received(&mut interface), up);
    assert!(!written.iter().any(|frame| frame[..] == RADIO_ON));
    assert_eq!(interface.stats().refused_radio, 0);
}

#[test]
fn crypto_1_an_amateur_rnode_writes_nothing_encrypted() {
    within(crypto_1_an_amateur_rnode_writes_nothing_encrypted_body);
}

fn crypto_1_an_amateur_rnode_writes_nothing_encrypted_body() {
    let (port, device) = device(true);
    let amateur = config(Region::Amateur, 433_775_000, Bandwidth::Khz125, 7);
    let interface = start(ID, port, amateur).unwrap();
    assert!(!interface.encryption_allowed());
    device.configured();
    interface.send(packet(DestinationType::Single, 60)).unwrap();
    let plain = packet(DestinationType::Plain, 61);
    interface.send(plain.clone()).unwrap();
    // Only the plain one reaches the device, after the station identifies.
    assert_eq!(&device.data().1[1..], b"M0ABC\0\0\0\0\0\0\0\0\0\0");
    assert_eq!(device.data().1[1..], plain[..]);
    assert_eq!(interface.stats().refused_radio, 1);
}

#[test]
fn radio_1_the_driver_writes_a_frame_only_once_the_radio_is_free() {
    within(radio_1_the_driver_writes_a_frame_only_once_the_radio_is_free_body);
}

fn radio_1_the_driver_writes_a_frame_only_once_the_radio_is_free_body() {
    let slow = config(Region::Us915, 915_000_000, Bandwidth::Khz500, 9);
    let airtime = slow.gate().unwrap().airtime(200).unwrap();
    let (port, device) = device(true);
    let interface = start(ID, port, slow).unwrap();
    device.configured();
    for _ in 0..2 {
        interface
            .send(packet(DestinationType::Single, 200))
            .unwrap();
    }
    let (first, _) = device.data();
    let (second, _) = device.data();
    assert!(second.duration_since(first) >= airtime, "{airtime:?}");
}

#[test]
fn radio_1_a_frame_over_the_airtime_limit_is_refused() {
    within(radio_1_a_frame_over_the_airtime_limit_is_refused_body);
}

fn radio_1_a_frame_over_the_airtime_limit_is_refused_body() {
    // At SF12, one 150-byte frame takes longer than 0.1% of an hour.
    let eu = config(Region::Eu868, 868_100_000, Bandwidth::Khz125, 12);
    let (port, device) = device(true);
    let interface = start(ID, port, eu).unwrap();
    device.configured();
    interface
        .send(packet(DestinationType::Single, 150))
        .unwrap();
    soon(Duration::from_secs(2), || {
        interface.stats().refused_radio == 1
    });
    let next = device.frames.recv_timeout(Duration::from_millis(300));
    assert_eq!(next.err(), Some(RecvTimeoutError::Timeout));
}

#[test]
fn an_rnodes_interface_carries_its_lora_settings_and_its_regions_airtime_limit() {
    within(an_rnodes_interface_carries_its_lora_settings_and_its_regions_airtime_limit_body);
}

fn an_rnodes_interface_carries_its_lora_settings_and_its_regions_airtime_limit_body() {
    let eu = config(Region::Eu868, 868_100_000, Bandwidth::Khz125, 10);
    let (port, _device) = device(true);
    let interface = start(ID, port, eu).unwrap();
    let (lora, limit) = interface.air().unwrap();
    let sf10 = SpreadingFactor::new(10).unwrap();
    let expected = LoraParams::new(sf10, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(lora, expected);
    assert_eq!(lora.nominal_bit_rate_bps(), interface.bitrate_bps());
    assert_eq!(limit.unwrap().per_hour(), Duration::from_millis(3_600));
    // US 915 MHz at 500 kHz has no airtime limit.
    let (port, _device) = device(true);
    let interface = start(ID, port, us()).unwrap();
    assert_eq!(interface.air().map(|(_, limit)| limit), Some(None));
}

#[test]
fn the_driver_reports_each_packet_it_writes_with_when_it_ends_on_the_air() {
    within(the_driver_reports_each_packet_it_writes_with_when_it_ends_on_the_air_body);
}

fn the_driver_reports_each_packet_it_writes_with_when_it_ends_on_the_air_body() {
    let (port, device) = device(true);
    let written = Instant::now();
    let mut interface = start(ID, port, us()).unwrap();
    device.configured();
    assert!(interface.try_sent().is_none());
    let sent = packet(DestinationType::Single, 60);
    interface.send(sent.clone()).unwrap();
    let mut report = None;
    soon(Duration::from_secs(2), || {
        report = interface.try_sent();
        report.is_some()
    });
    let (packet, ended) = report.unwrap();
    assert_eq!(packet, sent);
    assert!(ended > written, "it ends after it was written");
    assert!(interface.try_sent().is_none(), "once");
}

#[test]
fn a_device_that_never_answers_closes_the_interface() {
    within(a_device_that_never_answers_closes_the_interface_body);
}

fn a_device_that_never_answers_closes_the_interface_body() {
    let (port, _device) = device(false);
    let interface = start(ID, port, us()).unwrap();
    // Detection after 2 s, and 2 s for its answer.
    soon(Duration::from_secs(8), || interface.is_closed());
}

#[test]
fn dropping_the_interface_stops_the_driver() {
    within(dropping_the_interface_stops_the_driver_body);
}

fn dropping_the_interface_stops_the_driver_body() {
    let (port, device) = device(true);
    let interface = start(ID, port, us()).unwrap();
    device.configured();
    drop(interface);
    // The driver's thread closes the port within a read or so, and the
    // device then reads nothing more: its channel disconnects.
    let next = device.frames.recv_timeout(Duration::from_secs(1));
    assert_eq!(next.err(), Some(RecvTimeoutError::Disconnected));
}

#[test]
fn dropping_the_interface_before_the_device_answers_stops_the_driver() {
    within(dropping_the_interface_before_the_device_answers_stops_the_driver_body);
}

fn dropping_the_interface_before_the_device_answers_stops_the_driver_body() {
    let (port, device) = device(true);
    let interface = start(ID, port, us()).unwrap();
    drop(interface);
    // Well before detection, 2 s after the start.
    let next = device.frames.recv_timeout(Duration::from_secs(1));
    assert_eq!(next.err(), Some(RecvTimeoutError::Disconnected));
}

#[test]
fn a_configuration_the_region_refuses_starts_nothing() {
    let (port, device) = device(true);
    let mut wrong = us();
    wrong.channel.bandwidth = Bandwidth::Khz125;
    let error = start(ID, port, wrong).err().unwrap();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    // Nothing was written, not even after the open delay.
    let next = device.frames.recv_timeout(Duration::from_millis(2_500));
    assert_eq!(next.err(), Some(RecvTimeoutError::Disconnected));
}
