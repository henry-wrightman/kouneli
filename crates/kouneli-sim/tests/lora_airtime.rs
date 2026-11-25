//! LoRa time-on-air against values worked out by hand from Semtech's formula
//! (SX1276 datasheet, section 4.1.1.7; AN1200.13), and the spec §7 rates.
//!
//! Each expected value is (preamble + 4.25 + payload symbols) * symbol time,
//! with payload symbols = 8 + max(ceil((8PL - 4SF + 28 + 16CRC - 20IH) /
//! (4(SF - 2DE))) * (CR + 4), 0) and symbol time = 2^SF / BW.

// Marks the helpers below as test code, so Clippy lets them unwrap.
#![cfg(test)]

use kouneli_sim::{
    Bandwidth, CodingRate, HeaderMode, LoraError, LoraParams, LowDataRateOptimize,
    MAX_LORA_PAYLOAD, SpreadingFactor,
};
use core::time::Duration;

fn params(sf: u8, bw: Bandwidth, cr: CodingRate) -> LoraParams {
    LoraParams::new(SpreadingFactor::new(sf).unwrap(), bw, cr)
}

fn toa_ms(p: &LoraParams, len: usize) -> f64 {
    p.time_on_air(len).unwrap().as_secs_f64() * 1_000.0
}

#[test]
fn sf7_125khz_20_bytes() {
    // 12.25 preamble + 8 + ceil(176 / 28) * 5 = 43 payload symbols, 1.024 ms each.
    let p = params(7, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(p.time_on_air(20).unwrap(), Duration::from_micros(56_576));
}

#[test]
fn sf12_125khz_20_bytes_uses_low_data_rate_optimisation() {
    // Symbol time 32.768 ms, so DE = 1: 8 + ceil(156 / 40) * 5 = 28 symbols.
    let p = params(12, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(p.time_on_air(20).unwrap(), Duration::from_micros(1_318_912));
}

#[test]
fn more_known_values() {
    let cases = [
        (params(9, Bandwidth::Khz125, CodingRate::Cr4_7), 51, 427_008),
        (
            params(10, Bandwidth::Khz125, CodingRate::Cr4_5),
            120,
            1_189_888,
        ),
        (params(7, Bandwidth::Khz500, CodingRate::Cr4_5), 1, 6_464),
        (
            params(7, Bandwidth::Khz125, CodingRate::Cr4_5),
            255,
            399_616,
        ),
        (
            params(12, Bandwidth::Khz125, CodingRate::Cr4_8),
            255,
            14_032_896,
        ),
    ];
    for (p, len, micros) in cases {
        assert_eq!(
            p.time_on_air(len).unwrap(),
            Duration::from_micros(micros),
            "{p:?} {len}"
        );
    }
}

#[test]
fn long_preamble_at_250khz_has_no_low_data_rate_optimisation() {
    // SF11 at 250 kHz: symbol time 8.192 ms, below the 16 ms threshold.
    let mut p = params(11, Bandwidth::Khz250, CodingRate::Cr4_5);
    p.preamble_symbols = 16;
    assert_eq!(p.time_on_air(50).unwrap(), Duration::from_micros(641_024));
}

#[test]
fn implicit_header_without_crc() {
    let mut p = params(8, Bandwidth::Khz125, CodingRate::Cr4_5);
    p.header = HeaderMode::Implicit;
    p.crc = false;
    assert_eq!(p.time_on_air(10).unwrap(), Duration::from_micros(61_952));
}

#[test]
fn forcing_low_data_rate_optimisation() {
    let mut p = params(12, Bandwidth::Khz125, CodingRate::Cr4_5);
    p.low_data_rate = LowDataRateOptimize::On;
    assert_eq!(p.time_on_air(51).unwrap(), Duration::from_micros(2_465_792));
    p.low_data_rate = LowDataRateOptimize::Off;
    assert_eq!(p.time_on_air(51).unwrap(), Duration::from_micros(2_138_112));
}

#[test]
fn symbol_times() {
    let sf7 = params(7, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(sf7.symbol_time(), Duration::from_micros(1_024));
    let sf12 = params(12, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(sf12.symbol_time(), Duration::from_micros(32_768));
    // 7.8 kHz is 125 kHz / 16, exactly 7812.5 Hz.
    let narrow = params(7, Bandwidth::Khz7_8, CodingRate::Cr4_5);
    assert_eq!(narrow.symbol_time(), Duration::from_micros(16_384));
}

#[test]
fn nominal_rates_match_spec_section_7() {
    // Spec §7: about 5.5 kbps at SF7 and about 0.3 kbps at SF12, 125 kHz.
    let sf7 = params(7, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(sf7.nominal_bit_rate_bps(), 5_468);
    let sf12 = params(12, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(sf12.nominal_bit_rate_bps(), 292);
    // Meshtastic LongFast (SF11, 250 kHz, 4/5): about 1.07 kbps.
    let long_fast = params(11, Bandwidth::Khz250, CodingRate::Cr4_5);
    assert_eq!(long_fast.nominal_bit_rate_bps(), 1_074);
}

#[test]
fn full_frame_throughput_is_close_to_nominal() {
    let sf7 = params(7, Bandwidth::Khz125, CodingRate::Cr4_5);
    let bps = 255.0 * 8.0 / (toa_ms(&sf7, 255) / 1_000.0);
    assert!((4_500.0..5_500.0).contains(&bps), "bps = {bps}");
}

#[test]
fn airtime_never_shrinks_as_payload_grows() {
    for sf in 7..=12 {
        let p = params(sf, Bandwidth::Khz125, CodingRate::Cr4_6);
        let mut previous = Duration::ZERO;
        for len in 0..=MAX_LORA_PAYLOAD {
            let t = p.time_on_air(len).unwrap();
            assert!(t >= previous, "sf {sf} len {len}");
            previous = t;
        }
    }
}

#[test]
fn oversized_payload_is_rejected() {
    let p = params(7, Bandwidth::Khz125, CodingRate::Cr4_5);
    assert_eq!(MAX_LORA_PAYLOAD, 255);
    assert_eq!(
        p.time_on_air(256),
        Err(LoraError::PayloadTooLarge { len: 256, max: 255 })
    );
}

#[test]
fn spreading_factor_range() {
    assert!(SpreadingFactor::new(6).is_none());
    assert!(SpreadingFactor::new(13).is_none());
    for sf in 7..=12 {
        assert_eq!(SpreadingFactor::new(sf).map(SpreadingFactor::get), Some(sf));
    }
}
