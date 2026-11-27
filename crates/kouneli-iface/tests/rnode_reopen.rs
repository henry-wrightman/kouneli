//! An RNode kept across reopening its port (decision register D67): every
//! start shares one airtime history and clock, so a reopened port doesn't
//! get a fresh budget (RADIO-1), and the interface carries the bitrate of
//! its LoRa settings. An in-memory device answers as the ADR 0005 captures
//! did; the radio is never turned on.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use core::time::Duration;

use kouneli_iface::radio::{Bandwidth, Channel, CodingRate, LoraParams, Region, SpreadingFactor};
use kouneli_iface::rnode::{Rnode, RnodeConfig};
use kouneli_iface::{FrameDecoder, Framing, InterfaceId};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

/// What the in-memory device has to send the host, and the data frames it
/// was given.
struct State {
    to_host: VecDeque<u8>,
    decoder: FrameDecoder,
    data: usize,
}

/// A device that answers detection and echoes every setting. Reads with
/// nothing to give wait 20 ms, as a serial port's do.
#[derive(Clone)]
struct Device(Arc<Mutex<State>>);

impl Device {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(State {
            to_host: VecDeque::new(),
            decoder: FrameDecoder::with_framing(Framing::Kiss, usize::MAX),
            data: 0,
        })))
    }

    fn data(&self) -> usize {
        self.0.lock().unwrap().data
    }
}

impl Read for Device {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self.0.lock().unwrap();
        if state.to_host.is_empty() {
            drop(state);
            thread::sleep(Duration::from_millis(20));
            return Ok(0);
        }
        let len = buf.len().min(state.to_host.len());
        for (slot, byte) in buf.iter_mut().zip(state.to_host.drain(..len)) {
            *slot = byte;
        }
        Ok(len)
    }
}

impl Write for Device {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.0.lock().unwrap();
        for frame in state.decoder.push(bytes) {
            let answer = match frame[0] {
                0x00 => {
                    state.data = state.data.saturating_add(1);
                    continue;
                }
                0x08 => vec![0x08, 0x46],
                _ => frame,
            };
            state.to_host.extend(Framing::Kiss.encode(&answer));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn config() -> RnodeConfig {
    RnodeConfig {
        region: Region::Eu868,
        channel: Channel {
            frequency_hz: 868_100_000,
            bandwidth: Bandwidth::Khz125,
        },
        spreading_factor: SpreadingFactor::new(7).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 10,
        identification: None,
    }
}

fn packet() -> Vec<u8> {
    let payload = [7; 131];
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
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

#[test]
fn radio_1_a_reopened_rnode_keeps_its_airtime_history() {
    let rnode = Rnode::new(config()).unwrap();
    let first = Device::new();
    let interface = rnode.start(InterfaceId::new(1), first.clone()).unwrap();
    // 0.1% of an hour is 3.6 s: more 150-byte frames than that holds.
    for _ in 0..20 {
        interface.send(packet()).unwrap();
    }
    soon(Duration::from_secs(10), || {
        interface.stats().refused_radio > 0
    });
    let sent = first.data();
    assert!(sent > 0, "some went out first");
    drop(interface);
    // Reopened, as after a hangup: the budget is still spent.
    let second = Device::new();
    let reopened = rnode.start(InterfaceId::new(2), second.clone()).unwrap();
    reopened.send(packet()).unwrap();
    soon(Duration::from_secs(8), || {
        reopened.stats().refused_radio == 1
    });
    assert_eq!(second.data(), 0);
    // A fresh RNode would have sent it.
    let fresh = Rnode::new(config()).unwrap();
    let third = Device::new();
    let other = fresh.start(InterfaceId::new(3), third.clone()).unwrap();
    other.send(packet()).unwrap();
    soon(Duration::from_secs(8), || third.data() == 1);
}

#[test]
fn an_rnode_interface_carries_the_bitrate_of_its_settings() {
    let config = config();
    let rnode = Rnode::new(config).unwrap();
    let lora = LoraParams::new(
        config.spreading_factor,
        config.channel.bandwidth,
        config.coding_rate,
    );
    assert_eq!(rnode.bitrate_bps(), lora.nominal_bit_rate_bps());
    assert_eq!(rnode.config(), config);
    let interface = rnode.start(InterfaceId::new(1), Device::new()).unwrap();
    assert_eq!(interface.bitrate_bps(), rnode.bitrate_bps());
    // SF7 at 125 kHz: about 5.5 kbit/s (spec §7).
    assert!((5_000..6_000).contains(&interface.bitrate_bps()));
}

#[test]
fn a_configuration_the_region_refuses_makes_no_rnode() {
    let mut wrong = config();
    wrong.channel.frequency_hz = 915_000_000;
    assert!(Rnode::new(wrong).is_err());
}
