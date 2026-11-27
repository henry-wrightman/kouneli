//! The wait before the identification as a driver stops (spec §7, D110).

use core::time::Duration;

use super::sign_off_wait;
use crate::radio::{
    Bandwidth, Callsign, Channel, CodingRate, Identification, MAX_BACKLOG, Refusal, Region,
    SpreadingFactor,
};
use crate::rnode::RnodeConfig;
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

/// A plain packet of 400 bytes, which an amateur channel carries.
fn plain() -> Vec<u8> {
    let flags = Flags {
        context_flag: false,
        propagation: Propagation::Broadcast,
        destination_type: DestinationType::Plain,
        packet_type: PacketType::Data,
    };
    Packet {
        flags,
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([3; 16]),
        context: 0,
        payload: &[7; 381],
    }
    .encode(MTU)
    .unwrap()
}

#[test]
fn a_station_stopping_waits_out_its_last_frame_however_long_to_identify() {
    // At SF12 and 7.8 kHz a long packet takes minutes on air, and ten
    // minutes' interval holds it.
    let callsign = Callsign::new("M0ABC").unwrap();
    let config = RnodeConfig {
        region: Region::Amateur,
        channel: Channel {
            frequency_hz: 433_500_000,
            bandwidth: Bandwidth::Khz7_8,
        },
        spreading_factor: SpreadingFactor::new(12).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 10,
        identification: Some(Identification::with_default_interval(callsign)),
    };
    let mut gate = config.gate().unwrap();
    let start = Duration::ZERO;
    assert_eq!(sign_off_wait(&gate, start), None, "it hasn't sent");
    let (id, _) = gate.identify(start).unwrap();
    let packet = gate.admit(&plain(), id.end).unwrap();
    // Just after it was written, the packet is still minutes from over.
    let now = id.end;
    let wait = sign_off_wait(&gate, now).unwrap();
    assert_eq!(now.saturating_add(wait), packet.end);
    assert!(wait > MAX_BACKLOG.saturating_mul(2), "{wait:?}");
    // Waiting only the backlog, the identification would be refused.
    let early = gate.clone().identify(now.saturating_add(MAX_BACKLOG));
    assert_eq!(early.err(), Some(Refusal::Backlog));
    let (last, _) = gate.identify(now.saturating_add(wait)).unwrap();
    assert_eq!(last.start, packet.end);
    assert_eq!(sign_off_wait(&gate, last.end), None, "nothing is owed");
}
