//! The radio limits and the transmit gate, apart from the RNode (ADR 0015
//! decision 2): a channel's width in hertz, airtime from a bit rate, and a
//! gate built from a region's rules, an airtime model and the host link.
//! The RNode builds its gate from the same parts, so its own tests are
//! unchanged. Invariants RADIO-1 and CRYPTO-1.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::num::NonZeroU32;
use core::time::Duration;

use kouneli_iface::radio::{
    AirtimeModel, Bandwidth, BitRateAirtime, Channel, ChannelSpan, CodingRate, DutyCycleError,
    HostLink, LoraParams, RadioRules, Region, RegionError, SpreadingFactor, TransmitGate,
};
use kouneli_iface::rnode::{
    DEVICE_DELAY_ALLOWANCE, PREAMBLE_ALLOWANCE, Refusal, RnodeConfig, start_delay,
};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

const NARROW: u32 = 12_500;

fn span(frequency_hz: u64, width_hz: u32) -> ChannelSpan {
    ChannelSpan {
        frequency_hz,
        width_hz: NonZeroU32::new(width_hz).unwrap(),
    }
}

/// A data packet of `len` bytes to a destination of `destination_type`:
/// encrypted to a single one, not to a plain one.
fn data(destination_type: DestinationType, len: usize) -> Vec<u8> {
    let payload = vec![7; len.checked_sub(19).unwrap()];
    let flags = Flags {
        context_flag: false,
        propagation: Propagation::Broadcast,
        destination_type,
        packet_type: PacketType::Data,
    };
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

/// 1,200 baud packet radio: 4 bytes of flags and checksum, a fifth more for
/// bit stuffing, and 300 ms to key up and tail.
fn packet_radio() -> BitRateAirtime {
    BitRateAirtime {
        bits_per_second: NonZeroU32::new(1_200).unwrap(),
        frame_overhead_bytes: 4,
        stuffing_percent: 20,
        keying: Duration::from_millis(300),
    }
}

fn link(bits_per_second: u32) -> HostLink {
    HostLink {
        bits_per_second: NonZeroU32::new(bits_per_second).unwrap(),
        device_delay: Duration::from_millis(50),
    }
}

#[test]
fn radio_1_a_channel_in_hertz_is_judged_by_its_exact_width() {
    // A LoRa channel is the span its bandwidth occupies.
    let lora = Channel {
        frequency_hz: 915_000_000,
        bandwidth: Bandwidth::Khz500,
    };
    assert_eq!(ChannelSpan::from(lora), span(915_000_000, 500_000));
    let seven = Channel {
        frequency_hz: 868_100_000,
        bandwidth: Bandwidth::Khz7_8,
    };
    assert_eq!(ChannelSpan::from(seven), span(868_100_000, 7_813));
    // §7's US digital-modulation row: exactly 500 kHz, with no limit.
    let us = Region::Us915.rules(span(915_000_000, 500_000)).unwrap();
    assert_eq!(
        (us.airtime, us.encryption, us.max_tx_power_dbm),
        (None, true, None)
    );
    for width in [499_999, 500_001] {
        assert_eq!(
            Region::Us915.rules(span(915_000_000, width)),
            Err(RegionError::NotCovered {
                frequency_hz: 915_000_000
            }),
            "{width}"
        );
    }
    // An odd width's half rounds up: 7,813 Hz reaches the band's top edge
    // from 869,996,093 Hz, and 7,815 Hz passes it.
    assert!(Region::Eu868.rules(span(869_996_093, 7_813)).is_ok());
    assert_eq!(
        Region::Eu868.rules(span(869_996_093, 7_815)),
        Err(RegionError::OutsideBand {
            frequency_hz: 869_996_093
        })
    );
}

#[test]
fn radio_1_a_narrow_channel_gets_its_sub_bands_rules() {
    let ten_percent = Region::Eu868.rules(span(869_525_000, NARROW)).unwrap();
    let airtime = ten_percent.airtime.unwrap();
    assert_eq!(airtime.per_hour(), Duration::from_secs(360));
    assert_eq!(ten_percent.max_tx_power_dbm, Some(26));
    let elsewhere = Region::Eu868.rules(span(868_300_000, NARROW)).unwrap();
    assert_eq!(
        elsewhere.airtime.unwrap().per_hour(),
        Duration::from_millis(3_600)
    );
    assert_eq!(elsewhere.max_tx_power_dbm, None);
    // §7's US row takes 500 kHz channels only.
    assert_eq!(
        Region::Us915.rules(span(915_000_000, NARROW)),
        Err(RegionError::NotCovered {
            frequency_hz: 915_000_000
        })
    );
    // Half a channel over the band's edge is outside it.
    assert_eq!(
        Region::Eu868.rules(span(869_995_000, NARROW)),
        Err(RegionError::OutsideBand {
            frequency_hz: 869_995_000
        })
    );
}

#[test]
fn airtime_from_a_bit_rate_counts_overhead_stuffing_and_keying() {
    // (96 + 4) bytes, 800 bits, 960 with stuffing: 0.8 s, then 0.3 s.
    assert_eq!(packet_radio().time_on_air(96), Duration::from_millis(1_100));
    assert_eq!(packet_radio().time_on_air(0), Duration::from_millis(332));
    let plain = BitRateAirtime {
        bits_per_second: NonZeroU32::new(9_600).unwrap(),
        frame_overhead_bytes: 0,
        stuffing_percent: 0,
        keying: Duration::ZERO,
    };
    assert_eq!(plain.time_on_air(1_200), Duration::from_secs(1));
    // Rounded up, never down.
    assert_eq!(plain.time_on_air(1), Duration::from_nanos(833_334));
    assert!(packet_radio().time_on_air(usize::MAX) > Duration::from_secs(1_000_000));
}

#[test]
fn radio_1_a_bit_rate_gate_charges_each_frame_to_the_regions_limit() {
    let rules = Region::Eu868.rules(span(869_525_000, NARROW)).unwrap();
    let model = AirtimeModel::BitRate(packet_radio());
    let mut gate = TransmitGate::with(rules, model, link(9_600)).unwrap();
    let packet = vec![0x01; 96];
    let airtime = packet_radio().time_on_air(96);
    assert_eq!(gate.airtime(96), Ok(airtime));
    let slot = gate.admit(&packet, Duration::ZERO).unwrap();
    // KISS framing at most doubles each byte and adds three, at ten bits a
    // byte: 195 bytes at 9,600 baud.
    let serial = Duration::from_nanos(203_125_000);
    let busy = serial
        .checked_add(Duration::from_millis(50))
        .unwrap()
        .checked_add(airtime)
        .unwrap();
    assert_eq!(slot.start, Duration::ZERO);
    assert_eq!(slot.airtime, airtime);
    assert_eq!(slot.end, busy);
    assert_eq!(
        link(9_600).start_delay(96),
        serial.checked_add(Duration::from_millis(50)).unwrap()
    );
    // 360 s of the hour, each frame charged for `busy`, back to back.
    let mut admitted = 1_u32;
    let refused = loop {
        match gate.admit(&packet, gate.free_at()) {
            Ok(_) => admitted = admitted.checked_add(1).unwrap(),
            Err(refusal) => break refusal,
        }
        assert!(admitted < 1_000, "never refused");
    };
    assert_eq!(refused, Refusal::Airtime(DutyCycleError::Exceeded));
    // 266 frames of 1.353125 s take 359.93 s; a 267th would take 361.28 s.
    assert_eq!(admitted, 266);
}

#[test]
fn crypto_1_a_gate_whose_rules_refuse_encryption_refuses_encrypted_packets() {
    let rules = RadioRules {
        airtime: None,
        encryption: false,
        max_tx_power_dbm: None,
    };
    let model = AirtimeModel::BitRate(packet_radio());
    let mut gate = TransmitGate::with(rules, model, link(9_600)).unwrap();
    assert_eq!(
        gate.admit(&data(DestinationType::Single, 100), Duration::ZERO),
        Err(Refusal::Encrypted)
    );
    assert_eq!(
        gate.admit(&[0xFF; 3], Duration::ZERO),
        Err(Refusal::Unreadable)
    );
    assert_eq!(gate.free_at(), Duration::ZERO, "a refusal changes nothing");
    // A plain packet carries nothing encrypted, so it goes.
    let plain = data(DestinationType::Plain, 100);
    let slot = gate.admit(&plain, Duration::ZERO).unwrap();
    assert_eq!(slot.airtime, packet_radio().time_on_air(100));
    assert_eq!(gate.free_at(), slot.end);
}

#[test]
fn a_packet_over_the_mtu_takes_no_airtime_under_either_model() {
    let too_long = MTU.checked_add(1).unwrap();
    let lora = LoraParams::new(
        SpreadingFactor::new(7).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    );
    for model in [
        AirtimeModel::BitRate(packet_radio()),
        AirtimeModel::Lora(lora),
    ] {
        assert_eq!(
            model.time_on_air(too_long),
            Err(Refusal::TooLong { len: too_long })
        );
        assert!(model.time_on_air(MTU).is_ok());
    }
}

#[test]
fn the_rnodes_gate_is_the_neutral_gate_with_its_lora_and_link() {
    let config = RnodeConfig {
        region: Region::Eu868,
        channel: Channel {
            frequency_hz: 868_100_000,
            bandwidth: Bandwidth::Khz125,
        },
        spreading_factor: SpreadingFactor::new(9).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 14,
        identification: None,
    };
    let lora = LoraParams {
        preamble_symbols: PREAMBLE_ALLOWANCE,
        ..LoraParams::new(
            config.spreading_factor,
            Bandwidth::Khz125,
            CodingRate::Cr4_5,
        )
    };
    let rnode_link = HostLink {
        bits_per_second: NonZeroU32::new(115_200).unwrap(),
        device_delay: DEVICE_DELAY_ALLOWANCE,
    };
    let mut neutral = TransmitGate::with(
        config.rules().unwrap(),
        AirtimeModel::Lora(lora),
        rnode_link,
    )
    .unwrap();
    let mut rnode = config.gate().unwrap();
    for (len, at) in [(100, 0), (MTU, 1), (20, 2), (300, 3_600), (MTU, 3_601)] {
        let packet = vec![0x01; len];
        let now = Duration::from_secs(at);
        assert_eq!(
            neutral.admit(&packet, now),
            rnode.admit(&packet, now),
            "{len} at {at}"
        );
    }
    assert_eq!(rnode_link.start_delay(MTU), start_delay(MTU));
}
