//! The KISS driver identifying its station on an amateur channel (spec §7,
//! D106): before its first packet, on the interval while it sends, and when
//! it stops, each as a data frame of the callsign padded to 15 bytes. Only
//! once transmission is on: a held TNC never identifies (D104). The fake
//! TNC of the driver's other tests reads what is written.

use std::sync::mpsc::RecvTimeoutError;

use core::num::NonZeroU32;
use core::time::Duration;

use super::tests::{ID, Tnc, config, connected, ms, soon, tnc_pair, within};
use crate::kiss::{Kiss, KissConfig, KissConfigError, KissLink};
use crate::radio::{Callsign, ChannelSpan, Identification, Region};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

/// M0ABC's identification frame.
const FRAME: &[u8; 15] = b"M0ABC\0\0\0\0\0\0\0\0\0\0";

/// A 9,600 baud TNC on 70 cm, identifying as M0ABC every `interval`.
fn amateur(interval: Duration) -> KissConfig {
    let callsign = Callsign::new("M0ABC").unwrap();
    KissConfig {
        region: Region::Amateur,
        channel: ChannelSpan {
            frequency_hz: 433_500_000,
            width_hz: NonZeroU32::new(25_000).unwrap(),
        },
        identification: Some(Identification::new(callsign, interval).unwrap()),
        ..config(false)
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
    let destination = Destination::from_bytes([3; 16]);
    Packet {
        flags,
        hops: 0,
        transport_id: None,
        destination,
        context: 0,
        payload: &payload,
    }
    .encode(MTU)
    .unwrap()
}

/// Whether the TNC reads no data frame for `quiet`, or until the port
/// closes.
fn no_data_for(tnc: &Tnc, quiet: Duration) -> bool {
    let deadline = std::time::Instant::now().checked_add(quiet).unwrap();
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match tnc.frames.recv_timeout(left) {
            Ok((_, frame)) if frame[0] == 0x00 => return false,
            Ok(_) => {}
            // Or the driver closed the port, after which nothing comes.
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return true,
        }
    }
}

#[test]
fn an_amateur_tnc_identifies_before_its_first_packet_and_when_it_stops() {
    within(an_amateur_tnc_identifies_before_its_first_packet_and_when_it_stops_body);
}

fn an_amateur_tnc_identifies_before_its_first_packet_and_when_it_stops_body() {
    let (interface, tnc) = connected(amateur(Duration::from_secs(600)));
    assert!(!interface.encryption_allowed());
    let first = plain(0x41, 60);
    interface.send(first.clone()).unwrap();
    assert_eq!(tnc.data().1, FRAME);
    assert_eq!(tnc.data().1, first);
    // Within the interval, the next packet goes alone.
    let second = plain(0x42, 60);
    interface.send(second.clone()).unwrap();
    assert_eq!(tnc.data().1, second);
    // It has sent since it identified, so it identifies as it stops.
    drop(interface);
    assert_eq!(tnc.data().1, FRAME);
    assert!(no_data_for(&tnc, ms(500)));
}

#[test]
fn while_it_sends_it_identifies_on_the_interval_then_goes_quiet() {
    within(while_it_sends_it_identifies_on_the_interval_then_goes_quiet_body);
}

fn while_it_sends_it_identifies_on_the_interval_then_goes_quiet_body() {
    let minute = Duration::from_secs(60);
    let mut kiss = Kiss::new(amateur(minute), KissLink::Tcp)
        .unwrap()
        .transmitting();
    // An earlier start of the same TNC identified, then sent, nearly a
    // minute ago on the gate's clock, rather than the test waiting a minute:
    // the interval runs out half a second after the TNC is set up.
    kiss.epoch = std::time::Instant::now()
        .checked_sub(minute.checked_sub(ms(2_500)).unwrap())
        .unwrap();
    {
        let mut gate = kiss.gate.lock().unwrap();
        let (id, _) = gate.identify(Duration::ZERO).unwrap();
        gate.admit(&plain(0x41, 60), id.end).unwrap();
        assert_eq!(gate.next_identification(), Some(minute));
    }
    let (port, tnc) = tnc_pair();
    let interface = kiss.start(ID, port).unwrap();
    // With nothing to send, it identifies once the interval is out, and not
    // before.
    tnc.until(|frame| frame[0] == 0x05);
    assert!(no_data_for(&tnc, ms(250)));
    let (at, frame) = tnc.data();
    assert_eq!(frame, FRAME);
    assert!(at >= kiss.epoch.checked_add(minute).unwrap());
    // Then, having sent nothing since, it neither identifies again nor as
    // it stops.
    assert!(no_data_for(&tnc, ms(1_000)));
    drop(interface);
    assert!(no_data_for(&tnc, ms(500)));
}

#[test]
fn a_held_tnc_never_identifies() {
    within(a_held_tnc_never_identifies_body);
}

fn a_held_tnc_never_identifies_body() {
    let (port, tnc) = tnc_pair();
    // Transmission off, as outside this crate's tests (D104).
    let kiss = Kiss::new(amateur(Duration::from_secs(600)), KissLink::Tcp).unwrap();
    let interface = kiss.start(ID, port).unwrap();
    interface.send(plain(0x41, 60)).unwrap();
    tnc.until(|frame| frame[0] == 0x05);
    soon(Duration::from_secs(3), || {
        interface.stats().refused_radio == 1
    });
    assert!(no_data_for(&tnc, ms(1_000)));
    drop(interface);
    assert!(no_data_for(&tnc, ms(500)));
}

#[test]
fn an_interval_that_cant_hold_an_identification_and_a_packet_is_refused() {
    // It would identify over and over, sending nothing else. At a minute,
    // 50 bit/s can't carry a whole packet and an identification; 88 bit/s
    // can, with the driver's own turn, but not with a READY's wait too.
    let slow = |bits: u32, flow_control: bool| KissConfig {
        bits_per_second: NonZeroU32::new(bits).unwrap(),
        flow_control,
        ..amateur(Duration::from_secs(60))
    };
    let short = Kiss::new(slow(50, false), KissLink::Tcp);
    assert_eq!(short.err(), Some(KissConfigError::IntervalTooShort));
    assert!(Kiss::new(slow(88, false), KissLink::Tcp).is_ok());
    let flow = slow(88, true);
    assert_eq!(
        Kiss::new(flow, KissLink::Tcp).err(),
        Some(KissConfigError::IntervalTooShort)
    );
    assert!(
        KissConfigError::IntervalTooShort
            .to_string()
            .contains("interval")
    );
}

/// A port that takes everything but data frames, as if the TNC failed as
/// the identification went.
struct NoData(std::net::TcpStream);

impl std::io::Read for NoData {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl std::io::Write for NoData {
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
    let (port, _tnc) = tnc_pair();
    let kiss = Kiss::new(amateur(Duration::from_secs(600)), KissLink::Tcp)
        .unwrap()
        .transmitting();
    let interface = kiss.start(ID, NoData(port)).unwrap();
    interface.send(plain(0x41, 60)).unwrap();
    soon(Duration::from_secs(5), || interface.is_closed());
    // Another start of the same TNC must identify before anything else.
    let gate = kiss.gate.lock().unwrap();
    assert!(gate.owes_identification());
    assert!(gate.wants_identification(kiss.epoch.elapsed(), true));
}
