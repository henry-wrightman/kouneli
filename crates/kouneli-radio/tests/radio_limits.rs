//! Radio limits by region (spec §7, invariants RADIO-1 and CRYPTO-1): which
//! airtime limit a channel gets, whether it may carry encrypted traffic, and
//! that the limiter holds every window to it.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use kouneli_iface::radio::{
    AirtimeLimit, Bandwidth, Channel, CodingRate, DutyCycleError, DutyCycleLimiter, LimitError,
    LoraParams, Region, RegionError, SpreadingFactor,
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
fn radio_1_eu_868_gets_ten_percent_only_in_the_band_spec_7_names() {
    let eu = Region::Eu868;
    assert_eq!(limit(eu, 869_525, Bandwidth::Khz125), share(HOUR, 100_000));
    for khz in [868_100, 867_100, 869_850] {
        assert_eq!(limit(eu, khz, Bandwidth::Khz125), share(HOUR, 1_000));
    }
}

#[test]
fn radio_1_an_eu_channel_across_the_ten_percent_band_edge_gets_the_stricter_limit() {
    let eu = Region::Eu868;
    // 869.525 MHz at 250 kHz fills 869.4–869.65 MHz exactly.
    assert_eq!(limit(eu, 869_525, Bandwidth::Khz250), share(HOUR, 100_000));
    // At 500 kHz it runs past both ends; at 869.45 MHz, past the lower one.
    assert_eq!(limit(eu, 869_525, Bandwidth::Khz500), share(HOUR, 1_000));
    assert_eq!(limit(eu, 869_450, Bandwidth::Khz125), share(HOUR, 1_000));
}

#[test]
fn radio_1_a_channel_filling_its_band_exactly_is_allowed() {
    // 902.25 MHz and 927.75 MHz at 500 kHz touch the US band's edges.
    for khz in [902_250, 927_750] {
        assert_eq!(limit(Region::Us915, khz, Bandwidth::Khz500), None);
    }
}

#[test]
fn radio_1_us_915_takes_only_500_khz_channels_which_have_no_limit() {
    let us = Region::Us915;
    assert_eq!(limit(us, 915_000, Bandwidth::Khz500), None);
    assert_eq!(
        us.rules(channel(915_000, Bandwidth::Khz125)),
        Err(RegionError::NotCovered {
            frequency_hz: 915_000_000
        }),
        "a single narrow channel isn't §7's hopping row"
    );
}

#[test]
fn radio_1_a_channel_outside_its_region_is_refused() {
    for (region, khz, bandwidth) in [
        (Region::Eu868, 915_000, Bandwidth::Khz125),
        (Region::Eu868, 433_175, Bandwidth::Khz125),
        (Region::Eu868, 869_990, Bandwidth::Khz125),
        (Region::Eu868, 863_010, Bandwidth::Khz125),
        (Region::Us915, 868_100, Bandwidth::Khz500),
        (Region::Us915, 927_900, Bandwidth::Khz500),
        (Region::Amateur, 0, Bandwidth::Khz125),
        // Its lower edge would sit at 0 Hz.
        (Region::Amateur, 125, Bandwidth::Khz250),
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
        let rules = region.rules(channel(khz, Bandwidth::Khz500)).unwrap();
        assert!(rules.encryption, "{region:?}");
    }
}

#[test]
fn radio_1_a_frame_longer_than_a_dwell_limit_is_never_sent() {
    let sf12 = LoraParams::new(
        SpreadingFactor::new(12).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    );
    let airtime = sf12.time_on_air(255).unwrap();
    assert!(airtime > Duration::from_millis(400));
    let dwell = AirtimeLimit {
        window: Duration::from_secs(20),
        max_share_ppm: 20_000,
    };
    let mut limiter = DutyCycleLimiter::new(dwell, 16).unwrap();
    assert_eq!(limiter.budget(), Duration::from_millis(400));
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
fn an_airtime_limit_gives_its_share_of_an_hour() {
    let limit = |max_share_ppm| AirtimeLimit {
        window: HOUR,
        max_share_ppm,
    };
    assert_eq!(limit(10_000).per_hour(), Duration::from_secs(36));
    assert_eq!(limit(1_000).per_hour(), Duration::from_millis(3_600));
    assert_eq!(limit(0).per_hour(), Duration::ZERO);
    assert_eq!(limit(1_000_000).per_hour(), HOUR);
    assert_eq!(limit(u32::MAX).per_hour(), HOUR, "at most the hour");
}

#[test]
fn radio_1_no_hour_holds_more_than_one_percent() {
    let one_percent = AirtimeLimit {
        window: HOUR,
        max_share_ppm: 10_000,
    };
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
    // Every window of an hour, sliding a second at a time.
    for end in (0..4 * 3_600).map(Duration::from_secs) {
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
fn a_share_above_the_whole_window_is_refused() {
    let limit = |max_share_ppm| AirtimeLimit {
        window: HOUR,
        max_share_ppm,
    };
    assert_eq!(
        DutyCycleLimiter::new(limit(1_000_001), 16).unwrap_err(),
        LimitError::Share
    );
    let whole = DutyCycleLimiter::new(limit(1_000_000), 16).unwrap();
    assert_eq!(whole.budget(), HOUR);
}

/// 1% of 100 s: a 1 s budget.
fn one_second_in_100(history: usize) -> DutyCycleLimiter {
    let limit = AirtimeLimit {
        window: Duration::from_secs(100),
        max_share_ppm: 10_000,
    };
    DutyCycleLimiter::new(limit, history).unwrap()
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[test]
fn radio_1_a_frame_may_spend_exactly_the_budget_and_no_more() {
    let mut limiter = one_second_in_100(16);
    limiter.try_transmit(ms(0), ms(1_000)).unwrap();
    assert_eq!(
        limiter.try_transmit(ms(1_000), ms(1_001)),
        Err(DutyCycleError::Exceeded)
    );
}

#[test]
fn back_to_back_frames_pass_and_overlapping_ones_are_refused() {
    let mut limiter = one_second_in_100(16);
    limiter.try_transmit(ms(0), ms(100)).unwrap();
    limiter.try_transmit(ms(100), ms(200)).unwrap();
    for (start, end) in [(ms(150), ms(300)), (ms(400), ms(300))] {
        assert_eq!(
            limiter.try_transmit(start, end),
            Err(DutyCycleError::InvalidInterval)
        );
    }
}

#[test]
fn a_frame_that_ended_as_the_window_starts_no_longer_counts() {
    // With room for one frame, the old one must be out of the window.
    let mut limiter = one_second_in_100(1);
    limiter.try_transmit(ms(0), ms(1_000)).unwrap();
    limiter.try_transmit(ms(100_000), ms(101_000)).unwrap();
    assert_eq!(
        limiter.try_transmit(ms(101_000), ms(101_001)),
        Err(DutyCycleError::Exceeded)
    );
}

#[test]
fn errors_say_what_went_wrong() {
    let limit = AirtimeLimit {
        window: Duration::ZERO,
        max_share_ppm: 10_000,
    };
    let error = DutyCycleLimiter::new(limit, 16).unwrap_err();
    assert!(error.to_string().contains("window"));
    assert!(DutyCycleError::Exceeded.to_string().contains("exceeded"));
    let outside = RegionError::OutsideBand {
        frequency_hz: 915_000_000,
    };
    assert!(outside.to_string().contains("915000000 Hz"));
    let narrow = RegionError::NotCovered {
        frequency_hz: 915_000_000,
    };
    assert!(narrow.to_string().contains("no radio limit"));
}
