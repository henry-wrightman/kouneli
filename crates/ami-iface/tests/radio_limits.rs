//! Radio limits by region (spec §7, invariants RADIO-1 and CRYPTO-1): which
//! airtime limit a channel gets, whether it may carry encrypted traffic, and
//! that the limiter holds every window to it.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use ami_iface::radio::{
    AirtimeLimit, Bandwidth, Channel, CodingRate, DutyCycleError, DutyCycleLimiter, LoraParams,
    Region, RegionError, SpreadingFactor,
};

const HOUR: Duration = Duration::from_secs(3_600);

fn channel(khz: u64, bandwidth: Bandwidth) -> Channel {
    Channel {
        frequency_hz: khz.saturating_mul(1_000),
        bandwidth,
    }
}

fn limit(region: Region, khz: u64, bandwidth: Bandwidth) -> Option<AirtimeLimit> {
    region.rules(channel(khz, bandwidth)).unwrap().airtime
}

fn share(window: Duration, ppm: u32) -> Option<AirtimeLimit> {
    Some(AirtimeLimit {
        window,
        max_share_ppm: ppm,
    })
}

#[test]
fn radio_1_eu_868_sub_bands_get_their_duty_cycle() {
    let eu = Region::Eu868;
    assert_eq!(limit(eu, 868_100, Bandwidth::Khz125), share(HOUR, 10_000));
    assert_eq!(limit(eu, 869_525, Bandwidth::Khz125), share(HOUR, 100_000));
    assert_eq!(limit(eu, 867_100, Bandwidth::Khz125), share(HOUR, 1_000));
    assert_eq!(limit(eu, 869_850, Bandwidth::Khz125), share(HOUR, 1_000));
}

#[test]
fn radio_1_an_eu_channel_across_a_sub_band_edge_gets_the_stricter_limit() {
    // 868.55 MHz at 250 kHz runs to 868.675 MHz, past the 1% band's end.
    let eu = Region::Eu868;
    assert_eq!(limit(eu, 868_550, Bandwidth::Khz250), share(HOUR, 1_000));
    assert_eq!(limit(eu, 868_550, Bandwidth::Khz62_5), share(HOUR, 10_000));
    // 869.5 MHz at 500 kHz runs past both ends of the 10% band.
    assert_eq!(limit(eu, 869_525, Bandwidth::Khz500), share(HOUR, 1_000));
}

#[test]
fn radio_1_us_915_limits_dwell_unless_the_channel_is_500_khz() {
    let us = Region::Us915;
    assert_eq!(limit(us, 915_000, Bandwidth::Khz500), None);
    assert_eq!(
        limit(us, 915_000, Bandwidth::Khz125),
        share(Duration::from_secs(20), 20_000),
        "400 ms in 20 s"
    );
}

#[test]
fn radio_1_a_channel_outside_its_region_is_refused() {
    for (region, khz, bandwidth) in [
        (Region::Eu868, 915_000, Bandwidth::Khz125),
        (Region::Eu868, 433_175, Bandwidth::Khz125),
        (Region::Eu868, 869_990, Bandwidth::Khz125),
        (Region::Eu868, 863_010, Bandwidth::Khz125),
        (Region::Us915, 868_100, Bandwidth::Khz125),
        (Region::Us915, 927_900, Bandwidth::Khz500),
        (Region::Amateur, 0, Bandwidth::Khz125),
    ] {
        let frequency_hz = u64::saturating_mul(khz, 1_000);
        assert_eq!(
            region.rules(channel(khz, bandwidth)),
            Err(RegionError::OutsideBand { frequency_hz }),
            "{region:?} at {khz} kHz"
        );
    }
}

#[test]
fn crypto_1_only_amateur_channels_refuse_encryption() {
    let amateur = Region::Amateur
        .rules(channel(433_775, Bandwidth::Khz125))
        .unwrap();
    assert!(!amateur.encryption);
    assert_eq!(amateur.airtime, None, "the licence holder's own limits");
    for (region, khz) in [(Region::Eu868, 868_100), (Region::Us915, 915_000)] {
        assert!(
            region
                .rules(channel(khz, Bandwidth::Khz125))
                .unwrap()
                .encryption
        );
    }
}

#[test]
fn radio_1_a_frame_longer_than_the_us_dwell_limit_is_never_sent() {
    let sf12 = LoraParams::new(
        SpreadingFactor::new(12).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    );
    let airtime = sf12.time_on_air(255).unwrap();
    assert!(airtime > Duration::from_millis(400));
    let dwell = limit(Region::Us915, 915_000, Bandwidth::Khz125).unwrap();
    let mut limiter = DutyCycleLimiter::new(dwell, 16).unwrap();
    assert_eq!(
        limiter.try_transmit(Duration::ZERO, airtime),
        Err(DutyCycleError::Exceeded)
    );
    let sf7 = LoraParams {
        spreading_factor: SpreadingFactor::new(7).unwrap(),
        ..sf12
    };
    let short = sf7.time_on_air(50).unwrap();
    assert!(short < Duration::from_millis(400));
    limiter.try_transmit(Duration::ZERO, short).unwrap();
}

#[test]
fn radio_1_no_hour_holds_more_than_one_percent() {
    let one_percent = limit(Region::Eu868, 868_100, Bandwidth::Khz125).unwrap();
    let mut limiter = DutyCycleLimiter::new(one_percent, 1_024).unwrap();
    assert_eq!(limiter.budget(), Duration::from_secs(36));
    let frame = Duration::from_millis(700);
    let mut sent = Vec::new();
    // Offer a frame every 2 s for three hours; keep what the limiter takes.
    for start in (0..3 * 3_600).step_by(2).map(Duration::from_secs) {
        if limiter
            .try_transmit(start, start.saturating_add(frame))
            .is_ok()
        {
            sent.push(start);
        }
    }
    assert!(sent.len() > 100, "the limit isn't a ban");
    for end in sent.iter().map(|start| start.saturating_add(frame)) {
        let from = end.saturating_sub(HOUR);
        // Each frame's overlap with the hour ending at `end`.
        let used: Duration = sent
            .iter()
            .map(|s| {
                s.saturating_add(frame)
                    .min(end)
                    .saturating_sub((*s).max(from))
            })
            .sum();
        assert!(used <= Duration::from_secs(36), "window ending at {end:?}");
    }
}

#[test]
fn a_limit_above_the_whole_window_is_refused() {
    let too_much = AirtimeLimit {
        window: HOUR,
        max_share_ppm: 1_000_001,
    };
    assert!(DutyCycleLimiter::new(too_much, 16).is_err());
}
