//! The RNode transmit gate (spec §7, invariants RADIO-1 and CRYPTO-1,
//! decision register D64): before a packet goes to the radio, encrypted
//! packets are refused on an amateur channel, and each frame is charged to
//! the region's airtime limit for longer than it can be on air. The transmit
//! power is checked against the region before anything is written. No radio
//! is turned on.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use kouneli_iface::radio::{
    Bandwidth, Callsign, Channel, CodingRate, DutyCycleError, Identification, LoraParams,
    MAX_LORA_PAYLOAD, Region, SpreadingFactor,
};
use kouneli_iface::rnode::{
    ConfigError, DEVICE_DELAY_ALLOWANCE, MAX_BACKLOG, PART_HEADER_ALLOWANCE, PREAMBLE_ALLOWANCE,
    Refusal, RnodeConfig, Session, TransmitGate,
};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

fn config(region: Region, frequency_hz: u64, bandwidth: Bandwidth) -> RnodeConfig {
    RnodeConfig {
        region,
        channel: Channel {
            frequency_hz,
            bandwidth,
        },
        spreading_factor: SpreadingFactor::new(7).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 14,
        identification: (region == Region::Amateur).then(m0abc),
    }
}

/// M0ABC, at the default interval: what an amateur channel needs.
fn m0abc() -> Identification {
    Identification::with_default_interval(Callsign::new("M0ABC").unwrap())
}

/// The LoRa settings the gate charges with.
fn lora(config: &RnodeConfig) -> LoraParams {
    LoraParams {
        preamble_symbols: PREAMBLE_ALLOWANCE,
        ..LoraParams::new(
            config.spreading_factor,
            config.channel.bandwidth,
            config.coding_rate,
        )
    }
}

/// A packet `len` bytes long, with a transport ID if `relayed`.
fn build(flags: Flags, relayed: bool, len: usize) -> Vec<u8> {
    let transport_id = relayed.then_some([9; 16]);
    let header = if relayed { 35 } else { 19 };
    let payload = vec![7; len.checked_sub(header).unwrap()];
    let bytes = Packet {
        flags,
        hops: 0,
        transport_id,
        destination: Destination::from_bytes([3; 16]),
        context: 0,
        payload: &payload,
    }
    .encode(MTU)
    .unwrap();
    assert_eq!(bytes.len(), len);
    bytes
}

fn flags(packet_type: PacketType, destination_type: DestinationType) -> Flags {
    Flags {
        context_flag: false,
        propagation: Propagation::Broadcast,
        destination_type,
        packet_type,
    }
}

fn packet(packet_type: PacketType, destination_type: DestinationType, len: usize) -> Vec<u8> {
    build(flags(packet_type, destination_type), false, len)
}

const AMATEUR: (Region, u64, Bandwidth) = (Region::Amateur, 433_775_000, Bandwidth::Khz125);
const EU: (Region, u64, Bandwidth) = (Region::Eu868, 868_100_000, Bandwidth::Khz125);
const TEN_PERCENT: (Region, u64, Bandwidth) = (Region::Eu868, 869_525_000, Bandwidth::Khz125);

/// The gate for a channel, where an amateur one has identified at the start.
fn gate((region, frequency_hz, bandwidth): (Region, u64, Bandwidth)) -> TransmitGate {
    let mut gate = config(region, frequency_hz, bandwidth).gate().unwrap();
    if region == Region::Amateur {
        gate.identify(Duration::ZERO).unwrap();
    }
    gate
}

#[test]
fn crypto_1_an_amateur_channel_sends_only_what_isnt_encrypted() {
    let mut gate = gate(AMATEUR);
    let relayed = |destination_type| {
        let mut flags = flags(PacketType::Data, destination_type);
        flags.propagation = Propagation::Transport;
        build(flags, true, 60)
    };
    let plain = [
        packet(PacketType::Announce, DestinationType::Single, 60),
        packet(PacketType::Data, DestinationType::Plain, 60),
        packet(PacketType::Proof, DestinationType::Plain, 60),
        relayed(DestinationType::Plain),
    ];
    for bytes in &plain {
        assert!(gate.admit(bytes, Duration::ZERO).is_ok());
    }
    // An announce carrying a ratchet key asks others to encrypt to it.
    let mut ratchet = flags(PacketType::Announce, DestinationType::Single);
    ratchet.context_flag = true;
    let encrypted = [
        packet(PacketType::Data, DestinationType::Single, 60),
        packet(PacketType::Data, DestinationType::Group, 60),
        packet(PacketType::Data, DestinationType::Link, 60),
        packet(PacketType::LinkRequest, DestinationType::Single, 60),
        packet(PacketType::Proof, DestinationType::Link, 60),
        relayed(DestinationType::Single),
        build(ratchet, false, 60),
    ];
    for bytes in &encrypted {
        assert_eq!(gate.admit(bytes, Duration::ZERO), Err(Refusal::Encrypted));
    }
    // What it can't read, it doesn't send.
    for bytes in [&[0xff; 40][..], &[]] {
        assert_eq!(gate.admit(bytes, Duration::ZERO), Err(Refusal::Unreadable));
    }
}

#[test]
fn an_amateur_channel_sends_nothing_until_the_station_identifies() {
    let (region, frequency_hz, bandwidth) = AMATEUR;
    let mut amateur = config(region, frequency_hz, bandwidth).gate().unwrap();
    let plain = packet(PacketType::Data, DestinationType::Plain, 60);
    assert_eq!(
        amateur.admit(&plain, Duration::ZERO),
        Err(Refusal::Unidentified)
    );
    let (id, frame) = amateur.identify(Duration::ZERO).unwrap();
    assert_eq!(&frame, b"M0ABC\0\0\0\0\0\0\0\0\0\0");
    assert_eq!(amateur.admit(&plain, Duration::ZERO).unwrap().start, id.end);
    // A licence-free channel has no callsign to identify with.
    let mut ism = gate(EU);
    assert_eq!(
        ism.identify(Duration::ZERO).err(),
        Some(Refusal::NoCallsign)
    );
}

#[test]
fn an_interval_that_cant_hold_an_identification_and_a_packet_is_refused() {
    // It would identify over and over, sending nothing else. At SF12 and
    // 7.8 kHz, a whole packet takes minutes on air: a minute can't hold it,
    // ten can.
    let (region, frequency_hz, _) = AMATEUR;
    let mut slow = config(region, frequency_hz, Bandwidth::Khz7_8);
    slow.spreading_factor = SpreadingFactor::new(12).unwrap();
    let callsign = Callsign::new("M0ABC").unwrap();
    let minute = Identification::new(callsign, Duration::from_secs(60)).unwrap();
    slow.identification = Some(minute);
    assert_eq!(slow.gate().err(), Some(ConfigError::IntervalTooShort));
    slow.identification = Some(m0abc());
    assert!(slow.gate().is_ok());
    // At SF7 and 125 kHz, a minute is plenty.
    let fast = RnodeConfig {
        identification: Some(minute),
        ..config(region, frequency_hz, Bandwidth::Khz125)
    };
    assert!(fast.gate().is_ok());
}

#[test]
fn crypto_1_an_ism_channel_sends_encrypted_packets() {
    let mut gate = gate(TEN_PERCENT);
    let bytes = packet(PacketType::Data, DestinationType::Single, 60);
    assert!(gate.admit(&bytes, Duration::ZERO).is_ok());
    // It doesn't parse what it doesn't need to.
    assert!(gate.admit(&[], Duration::ZERO).is_ok());
}

#[test]
fn a_refused_packet_changes_nothing() {
    let mut gate = gate(AMATEUR);
    let plain = packet(PacketType::Data, DestinationType::Plain, 60);
    let first = gate.admit(&plain, Duration::ZERO).unwrap();
    let encrypted = packet(PacketType::Data, DestinationType::Single, 60);
    assert!(gate.admit(&encrypted, Duration::ZERO).is_err());
    assert!(gate.admit(&vec![0; MTU + 1], Duration::ZERO).is_err());
    let second = gate.admit(&plain, Duration::ZERO).unwrap();
    assert_eq!(second.start, first.end);
}

#[test]
fn a_frame_costs_its_parts_time_on_air() {
    let config = config(EU.0, EU.1, EU.2);
    let lora = lora(&config);
    let gate = config.gate().unwrap();
    let part = MAX_LORA_PAYLOAD - PART_HEADER_ALLOWANCE;
    let on_air = |len| lora.time_on_air(len).unwrap();
    // One part, with room for the device's header, up to a full one.
    assert_eq!(gate.airtime(150), Ok(on_air(150 + PART_HEADER_ALLOWANCE)));
    assert_eq!(gate.airtime(part), Ok(on_air(MAX_LORA_PAYLOAD)));
    // One byte more takes a second part.
    let two = on_air(MAX_LORA_PAYLOAD) + on_air(1 + PART_HEADER_ALLOWANCE);
    assert_eq!(gate.airtime(part + 1), Ok(two));
    let full = on_air(MAX_LORA_PAYLOAD) + on_air(MTU - part + PART_HEADER_ALLOWANCE);
    assert_eq!(gate.airtime(MTU), Ok(full));
    assert_eq!(
        gate.airtime(MTU + 1),
        Err(Refusal::TooLong { len: MTU + 1 })
    );
}

#[test]
fn radio_1_a_frame_is_charged_from_its_write_until_it_must_be_over() {
    let mut gate = gate(EU);
    let bytes = packet(PacketType::Announce, DestinationType::Single, 150);
    let first = gate.admit(&bytes, Duration::ZERO).unwrap();
    assert_eq!(first.start, Duration::ZERO);
    assert_eq!(first.airtime, gate.airtime(150).unwrap());
    // Writing 150 bytes at 115,200 baud takes at most about 26 ms.
    let serial = first.end - first.airtime - DEVICE_DELAY_ALLOWANCE;
    assert!(serial >= Duration::from_millis(26) && serial < Duration::from_millis(27));
    // The radio is busy until the first must be over, so the second starts
    // then, and so does one asked for at a time before it.
    let second = gate.admit(&bytes, Duration::from_millis(1)).unwrap();
    assert_eq!(second.start, first.end);
    let third = gate.admit(&bytes, Duration::ZERO).unwrap();
    assert_eq!(third.start, second.end);
}

#[test]
fn radio_1_frames_keep_within_the_duty_cycle() {
    let mut gate = gate(EU);
    let bytes = packet(PacketType::Announce, DestinationType::Single, 150);
    // 0.1% of an hour is 3.6 s, counted over each frame's whole charge.
    let mut charged = Duration::ZERO;
    let mut first_end = None;
    let mut now = Duration::ZERO;
    loop {
        match gate.admit(&bytes, now) {
            Ok(slot) => {
                charged += slot.end - slot.start;
                first_end.get_or_insert(slot.end);
            }
            Err(refusal) => {
                assert_eq!(refusal, Refusal::Airtime(DutyCycleError::Exceeded));
                break;
            }
        }
        now += Duration::from_millis(1);
    }
    assert!(charged <= Duration::from_millis(3_600), "{charged:?}");
    assert!(charged > Duration::from_millis(3_000), "{charged:?}");
    // An hour after the first ends, it may send again.
    let later = first_end.unwrap() + Duration::from_secs(3_600);
    assert!(gate.admit(&bytes, later).is_ok());
}

#[test]
fn radio_1_a_channel_without_a_limit_queues_no_further_than_its_backlog() {
    let mut gate = gate((Region::Us915, 915_000_000, Bandwidth::Khz500));
    // The longest packet without a transport ID.
    let bytes = packet(PacketType::Data, DestinationType::Single, 484);
    let mut free = Duration::ZERO;
    let refusal = loop {
        match gate.admit(&bytes, Duration::ZERO) {
            Ok(slot) => {
                assert_eq!(slot.start, free);
                assert!(slot.start <= MAX_BACKLOG);
                free = slot.end;
            }
            Err(refusal) => break refusal,
        }
    };
    assert_eq!(refusal, Refusal::Backlog);
    assert!(free > MAX_BACKLOG, "it filled the backlog first");
    // Exactly the backlog ahead is still allowed.
    let last = gate.admit(&bytes, free - MAX_BACKLOG).unwrap();
    assert_eq!(last.start, free);
    // Once time catches up, it takes frames again, starting when the last
    // must be over.
    let now = last.end - MAX_BACKLOG;
    assert_eq!(gate.admit(&bytes, now).unwrap().start, last.end);
}

#[test]
fn radio_1_the_ten_percent_band_caps_transmit_power_at_500_mw() {
    // 27 dBm is 501 mW, over spec §7's 500 mW.
    let mut over = config(TEN_PERCENT.0, TEN_PERCENT.1, TEN_PERCENT.2);
    over.tx_power_dbm = 27;
    let refused = ConfigError::TxPower {
        dbm: 27,
        max_dbm: 26,
    };
    assert_eq!(Session::new(over).err(), Some(refused));
    assert_eq!(over.gate().err(), Some(refused));
    // So does a channel that reaches into the band: 869.3875–869.5125 MHz.
    over.channel.frequency_hz = 869_450_000;
    assert_eq!(Session::new(over).err(), Some(refused));
    over.tx_power_dbm = 26;
    assert!(Session::new(over).is_ok());
    // A channel whose edge only touches the band isn't in it: one ending
    // at 869.4 MHz, and one starting at 869.65 MHz.
    over.tx_power_dbm = 27;
    for frequency_hz in [869_337_500, 869_712_500] {
        over.channel.frequency_hz = frequency_hz;
        assert!(Session::new(over).is_ok(), "{frequency_hz}");
    }
    // Spec §7 names no power limit elsewhere.
    let mut elsewhere = config(EU.0, EU.1, EU.2);
    elsewhere.tx_power_dbm = 27;
    assert!(Session::new(elsewhere).is_ok());
}

#[test]
fn each_refusal_says_why() {
    let refusals = [
        Refusal::Encrypted,
        Refusal::Unreadable,
        Refusal::TooLong { len: 501 },
        Refusal::Backlog,
        Refusal::Airtime(DutyCycleError::Exceeded),
        Refusal::Unidentified,
        Refusal::NoCallsign,
    ];
    let texts: Vec<String> = refusals.iter().map(ToString::to_string).collect();
    assert!(texts.iter().all(|text| !text.is_empty()));
    assert!(texts[2].contains("501"));
    let mut unique = texts.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), texts.len());
}
