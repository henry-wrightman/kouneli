//! Duty-cycle limits (invariant RADIO-1): no window of the configured length
//! ever holds more airtime than the configured share.

// Marks the helpers below as test code, so Clippy lets them unwrap.
#![cfg(test)]

use kouneli_sim::{
    Bandwidth, CodingRate, ConfigError, DutyCycleError, DutyCycleLimit, DutyCycleLimiter, Link,
    LinkConfig, LoraParams, Ppm, SendError, SendOutcome, SimInstant, SimRng, SpreadingFactor,
};
use core::time::Duration;

fn at_ms(ms: u64) -> SimInstant {
    SimInstant::from_start(Duration::from_millis(ms))
}

fn limit(window: Duration, ppm: u32, history: usize) -> DutyCycleLimit {
    DutyCycleLimit {
        window,
        max_share: Ppm::new(ppm).unwrap(),
        history_capacity: history,
    }
}

fn one_percent(window: Duration, history: usize) -> DutyCycleLimit {
    limit(window, 10_000, history)
}

#[test]
fn budget_is_share_of_window() {
    let limiter = DutyCycleLimiter::new(one_percent(Duration::from_secs(3_600), 16)).unwrap();
    assert_eq!(limiter.budget(), Duration::from_secs(36));
}

#[test]
fn refuses_once_budget_is_spent_then_recovers() {
    // 1% of 100 s is a 1 s budget.
    let mut d = DutyCycleLimiter::new(one_percent(Duration::from_secs(100), 16)).unwrap();
    d.try_transmit(at_ms(0), at_ms(600)).unwrap();
    d.try_transmit(at_ms(1_000), at_ms(1_400)).unwrap();
    assert_eq!(
        d.try_transmit(at_ms(2_000), at_ms(2_001)),
        Err(DutyCycleError::Exceeded)
    );
    // The window ending at 100.6 s holds only 0.4 s + 0.6 s of airtime.
    d.try_transmit(at_ms(100_000), at_ms(100_600)).unwrap();
    assert_eq!(
        d.try_transmit(at_ms(100_600), at_ms(100_601)),
        Err(DutyCycleError::Exceeded)
    );
    d.try_transmit(at_ms(101_400), at_ms(101_800)).unwrap();
}

#[test]
fn history_is_bounded() {
    let mut d = DutyCycleLimiter::new(one_percent(Duration::from_secs(100), 2)).unwrap();
    d.try_transmit(at_ms(0), at_ms(1)).unwrap();
    d.try_transmit(at_ms(2), at_ms(3)).unwrap();
    assert_eq!(
        d.try_transmit(at_ms(4), at_ms(5)),
        Err(DutyCycleError::HistoryFull)
    );
    // Old entries leave the window and free their slots.
    d.try_transmit(at_ms(200_000), at_ms(200_001)).unwrap();
}

#[test]
fn rejects_backwards_or_overlapping_intervals() {
    let mut d = DutyCycleLimiter::new(one_percent(Duration::from_secs(100), 4)).unwrap();
    assert_eq!(
        d.try_transmit(at_ms(5), at_ms(4)),
        Err(DutyCycleError::InvalidInterval)
    );
    d.try_transmit(at_ms(10), at_ms(20)).unwrap();
    assert_eq!(
        d.try_transmit(at_ms(15), at_ms(25)),
        Err(DutyCycleError::InvalidInterval)
    );
}

#[test]
fn config_is_validated() {
    let zero_window = one_percent(Duration::ZERO, 4);
    assert!(matches!(
        DutyCycleLimiter::new(zero_window),
        Err(ConfigError::Window)
    ));
    let no_history = one_percent(Duration::from_secs(1), 0);
    assert!(matches!(
        DutyCycleLimiter::new(no_history),
        Err(ConfigError::History { .. })
    ));
}

fn sf9() -> LoraParams {
    LoraParams::new(
        SpreadingFactor::new(9).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    )
}

/// Sends random traffic for an hour of simulated time and returns every
/// transmission the link put on the air.
fn random_traffic(window: Duration) -> (Vec<(SimInstant, SimInstant)>, u64) {
    let mut config = LinkConfig::new(64, 255);
    config.lora = Some(sf9());
    config.loss = Ppm::new(100_000).unwrap();
    config.duty_cycle = Some(limit(window, 100_000, 1_024));
    let mut l = Link::new(config, SimRng::new(77)).unwrap();
    let mut traffic = SimRng::new(78);
    let mut on_air = Vec::new();
    let mut now = SimInstant::ZERO;
    while now < at_ms(3_600_000) {
        now = now
            .checked_add(Duration::from_millis(traffic.at_most(4_000)))
            .unwrap();
        let len = usize::try_from(traffic.at_most(255)).unwrap();
        match l.send(now, vec![0; len]) {
            Ok(
                SendOutcome::Scheduled {
                    tx_start, tx_end, ..
                }
                | SendOutcome::Lost { tx_start, tx_end },
            ) => {
                on_air.push((tx_start, tx_end));
            }
            Err(SendError::DutyCycle(DutyCycleError::Exceeded)) => {}
            other => panic!("unexpected {other:?}"),
        }
        while l.poll(now).unwrap().is_some() {}
    }
    (on_air, l.stats().duty_cycle_refused)
}

fn airtime_in(on_air: &[(SimInstant, SimInstant)], from: SimInstant, to: SimInstant) -> Duration {
    on_air
        .iter()
        .map(|(s, e)| (*s.max(&from), *e.min(&to)))
        .filter_map(|(s, e)| e.checked_duration_since(s))
        .sum()
}

#[test]
fn radio_1_no_window_exceeds_the_duty_cycle() {
    let window = Duration::from_secs(60);
    let (on_air, refused) = random_traffic(window);
    assert!(refused > 0, "the test traffic must hit the limit");
    assert!(on_air.len() > 50);
    let budget = Duration::from_secs(6);
    // The busiest window always ends where some transmission ends, so checking
    // those windows checks every window.
    for (_, end) in &on_air {
        let start = SimInstant::from_start(end.since_start().saturating_sub(window));
        assert!(
            airtime_in(&on_air, start, *end) <= budget,
            "window ending {end:?}"
        );
    }
    // Spot-check windows at other offsets too.
    for ms in (0..3_600_000).step_by(997) {
        let end = at_ms(ms).checked_add(window).unwrap();
        assert!(airtime_in(&on_air, at_ms(ms), end) <= budget);
    }
}

#[test]
fn link_reports_duty_cycle_refusals() {
    let mut config = LinkConfig::new(64, 255);
    config.lora = Some(sf9());
    config.duty_cycle = Some(one_percent(Duration::from_secs(300), 64));
    let mut l = Link::new(config, SimRng::new(1)).unwrap();
    // 255 bytes at SF9 is about 1.25 s on air; the budget is 3 s per 5 minutes.
    assert!(l.send(at_ms(0), vec![0; 255]).is_ok());
    assert!(l.send(at_ms(0), vec![0; 255]).is_ok());
    assert_eq!(
        l.send(at_ms(0), vec![0; 255]),
        Err(SendError::DutyCycle(DutyCycleError::Exceeded))
    );
    assert_eq!(l.stats().duty_cycle_refused, 1);
    assert_eq!(l.in_flight(), 2);
}

#[test]
fn a_refused_transmission_does_not_forget_history() {
    // 10% of 10 s is a 1 s budget. B is refused, and must not prune A from
    // the window that C, ending earlier than B, still overlaps.
    let mut d = DutyCycleLimiter::new(limit(Duration::from_secs(10), 100_000, 8)).unwrap();
    d.try_transmit(at_ms(0), at_ms(1_000)).unwrap();
    assert_eq!(
        d.try_transmit(at_ms(1_000), at_ms(12_000)),
        Err(DutyCycleError::Exceeded)
    );
    assert_eq!(
        d.try_transmit(at_ms(1_000), at_ms(1_500)),
        Err(DutyCycleError::Exceeded)
    );
}

#[test]
fn zero_airtime_frames_do_not_fill_the_history() {
    let mut d = DutyCycleLimiter::new(one_percent(Duration::from_secs(3_600), 2)).unwrap();
    for ms in 0..10 {
        d.try_transmit(at_ms(ms), at_ms(ms)).unwrap();
    }
}

#[test]
fn radio_1_holds_when_frames_are_long_compared_to_the_window() {
    // SF12 frames last 1 to 14 s against a 10 s window at 30%, so refusals of
    // long frames are mixed with acceptances of short ones.
    let mut config = LinkConfig::new(64, 255);
    config.lora = Some(LoraParams::new(
        SpreadingFactor::new(12).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_8,
    ));
    let window = Duration::from_secs(10);
    config.duty_cycle = Some(limit(window, 300_000, 64));
    let mut l = Link::new(config, SimRng::new(5)).unwrap();
    let mut traffic = SimRng::new(6);
    let mut on_air = Vec::new();
    let mut now = SimInstant::ZERO;
    for _ in 0..2_000 {
        now = now
            .checked_add(Duration::from_millis(traffic.at_most(3_000)))
            .unwrap();
        let len = usize::try_from(traffic.at_most(255)).unwrap();
        if let Ok(SendOutcome::Scheduled {
            tx_start, tx_end, ..
        }) = l.send(now, vec![0; len])
        {
            on_air.push((tx_start, tx_end));
        }
        while l.poll(now).unwrap().is_some() {}
    }
    assert!(l.stats().duty_cycle_refused > 0 && on_air.len() > 100);
    for (_, end) in &on_air {
        let start = SimInstant::from_start(end.since_start().saturating_sub(window));
        assert!(
            airtime_in(&on_air, start, *end) <= Duration::from_secs(3),
            "window ending {end:?}"
        );
    }
}
