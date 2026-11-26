//! Link model: loss, delay, queue bounds, LoRa serialisation, determinism.

// Marks the helpers below as test code, so Clippy lets them unwrap.
#![cfg(test)]

use core::time::Duration;
use kouneli_sim::{
    Bandwidth, CodingRate, ConfigError, Delivery, Link, LinkConfig, LoraParams, MAX_LINK_CAPACITY,
    Ppm, SendError, SendOutcome, SimClock, SimInstant, SimRng, SpreadingFactor,
};

fn link(config: LinkConfig, seed: u64) -> Link {
    Link::new(config, SimRng::new(seed)).unwrap()
}

fn at_ms(ms: u64) -> SimInstant {
    SimInstant::from_start(Duration::from_millis(ms))
}

fn sf7() -> LoraParams {
    LoraParams::new(
        SpreadingFactor::new(7).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    )
}

#[test]
fn loss_rate_within_tolerance() {
    let mut config = LinkConfig::new(16, 64);
    config.loss = Ppm::new(100_000).unwrap();
    let mut l = link(config, 99);
    let mut clock = SimClock::new();
    let mut lost = 0_u32;
    for _ in 0..100_000 {
        match l.send(clock.now(), vec![0; 8]).unwrap() {
            SendOutcome::Lost { .. } => lost += 1,
            SendOutcome::Scheduled { .. } => assert!(l.poll(clock.now()).unwrap().is_some()),
        }
        clock.advance(Duration::from_millis(1)).unwrap();
    }
    // Expected 10,000 with a standard deviation of about 95.
    assert!((9_500..=10_500).contains(&lost), "lost = {lost}");
    assert_eq!(u64::from(lost), l.stats().lost);
}

#[test]
fn loss_extremes() {
    let mut never = link(LinkConfig::new(1, 8), 1);
    let mut config = LinkConfig::new(1, 8);
    config.loss = Ppm::ONE;
    let mut always = link(config, 1);
    for ms in 0..1_000 {
        let now = at_ms(ms);
        assert!(matches!(
            never.send(now, vec![1]),
            Ok(SendOutcome::Scheduled { .. })
        ));
        assert!(never.poll(now).unwrap().is_some());
        assert!(matches!(
            always.send(now, vec![1]),
            Ok(SendOutcome::Lost { .. })
        ));
    }
    assert_eq!(always.poll(at_ms(1_000)).unwrap(), None);
    assert_eq!(always.in_flight(), 0);
}

#[test]
fn delay_stays_within_base_plus_jitter() {
    let mut config = LinkConfig::new(4, 8);
    config.base_delay = Duration::from_millis(50);
    config.jitter = Duration::from_millis(20);
    let mut l = link(config, 4);
    let (mut min, mut max) = (Duration::MAX, Duration::ZERO);
    // Sends are 100 ms apart, so each poll comes before the next send.
    for step in 0..10_000 {
        let Ok(SendOutcome::Scheduled {
            tx_end, deliver_at, ..
        }) = l.send(at_ms(step * 100), vec![0])
        else {
            panic!("expected a scheduled frame");
        };
        let delay = deliver_at.checked_duration_since(tx_end).unwrap();
        min = min.min(delay);
        max = max.max(delay);
        assert!(l.poll(deliver_at).unwrap().is_some());
    }
    assert!(min >= Duration::from_millis(50) && max <= Duration::from_millis(70));
    assert!(min < Duration::from_millis(51) && max > Duration::from_millis(69));
}

#[test]
fn zero_jitter_gives_exact_delay() {
    let mut config = LinkConfig::new(4, 8);
    config.base_delay = Duration::from_millis(30);
    let mut l = link(config, 4);
    let outcome = l.send(at_ms(5), vec![0]).unwrap();
    assert_eq!(
        outcome,
        SendOutcome::Scheduled {
            tx_start: at_ms(5),
            tx_end: at_ms(5),
            deliver_at: at_ms(35)
        }
    );
}

#[test]
fn queue_is_bounded_and_reports_drops() {
    let mut l = link(LinkConfig::new(4, 8), 0);
    for _ in 0..4 {
        assert!(l.send(at_ms(0), vec![0]).is_ok());
    }
    assert_eq!(l.send(at_ms(0), vec![0]), Err(SendError::QueueFull));
    assert_eq!(l.send(at_ms(0), vec![0]), Err(SendError::QueueFull));
    assert_eq!(l.in_flight(), 4);
    assert_eq!(l.stats().queue_full, 2);
    assert!(l.poll(at_ms(0)).unwrap().is_some());
    assert!(l.send(at_ms(0), vec![0]).is_ok());
    assert_eq!(l.in_flight(), 4);
}

#[test]
fn delivers_on_time_and_not_early() {
    let mut config = LinkConfig::new(8, 8);
    config.base_delay = Duration::from_millis(10);
    let mut l = link(config, 0);
    l.send(at_ms(0), vec![1]).unwrap();
    assert_eq!(l.poll(at_ms(9)).unwrap(), None);
    l.send(at_ms(20), vec![2]).unwrap();
    assert_eq!(l.next_delivery_at(), Some(at_ms(10)));
    assert_eq!(
        l.poll(at_ms(40)).unwrap(),
        Some(Delivery {
            at: at_ms(10),
            frame: vec![1]
        })
    );
    assert_eq!(
        l.poll(at_ms(40)).unwrap(),
        Some(Delivery {
            at: at_ms(30),
            frame: vec![2]
        })
    );
    assert_eq!(l.poll(at_ms(40)).unwrap(), None);
    assert_eq!(l.stats().delivered, 2);
}

#[test]
fn jitter_reorders_but_poll_returns_earliest_first() {
    let mut config = LinkConfig::new(64, 8);
    config.jitter = Duration::from_millis(100);
    let mut l = link(config, 8);
    for i in 0..50_u8 {
        l.send(at_ms(u64::from(i)), vec![i]).unwrap();
    }
    let mut arrivals = Vec::new();
    while let Some(d) = l.poll(at_ms(1_000)).unwrap() {
        arrivals.push(d);
    }
    assert_eq!(arrivals.len(), 50);
    assert!(arrivals.windows(2).all(|w| w[0].at <= w[1].at));
    assert!(
        arrivals.windows(2).any(|w| w[0].frame > w[1].frame),
        "expected reordering"
    );
}

#[test]
fn lora_frames_are_serialised_on_the_air() {
    let mut config = LinkConfig::new(8, 255);
    config.lora = Some(sf7());
    config.base_delay = Duration::from_millis(1);
    let mut l = link(config, 0);
    let first = l.send(at_ms(0), vec![0; 20]).unwrap();
    let second = l.send(at_ms(0), vec![0; 20]).unwrap();
    let airtime = Duration::from_micros(56_576);
    let end1 = SimInstant::from_start(airtime);
    let end2 = end1.checked_add(airtime).unwrap();
    assert_eq!(
        first,
        SendOutcome::Scheduled {
            tx_start: at_ms(0),
            tx_end: end1,
            deliver_at: end1.checked_add(Duration::from_millis(1)).unwrap(),
        }
    );
    assert!(
        matches!(second, SendOutcome::Scheduled { tx_start, tx_end, .. }
        if tx_start == end1 && tx_end == end2)
    );
    assert_eq!(l.busy_until(), end2);
}

#[test]
fn oversized_frames_are_rejected() {
    let mut l = link(LinkConfig::new(4, 8), 0);
    assert_eq!(
        l.send(at_ms(0), vec![0; 9]),
        Err(SendError::FrameTooLarge { len: 9, max: 8 })
    );
    assert_eq!(l.stats().too_large, 1);
    assert_eq!(l.in_flight(), 0);
}

#[test]
fn config_is_validated() {
    let bad = |c: LinkConfig| Link::new(c, SimRng::new(0)).err();
    assert!(matches!(
        bad(LinkConfig::new(0, 8)),
        Some(ConfigError::Capacity { .. })
    ));
    let too_big = LinkConfig::new(MAX_LINK_CAPACITY + 1, 8);
    assert!(matches!(bad(too_big), Some(ConfigError::Capacity { .. })));
    let mut lora = LinkConfig::new(4, 256);
    lora.lora = Some(sf7());
    assert!(matches!(bad(lora), Some(ConfigError::FrameLimit { .. })));
    let mut jitter = LinkConfig::new(4, 8);
    jitter.jitter = Duration::MAX;
    assert!(matches!(bad(jitter), Some(ConfigError::Jitter)));
}

fn run_scenario(seed: u64) -> (Vec<Result<SendOutcome, SendError>>, Vec<Delivery>) {
    let mut config = LinkConfig::new(8, 255);
    config.loss = Ppm::new(200_000).unwrap();
    config.base_delay = Duration::from_millis(5);
    config.jitter = Duration::from_millis(40);
    config.lora = Some(sf7());
    let mut l = link(config, seed);
    let mut outcomes = Vec::new();
    let mut delivered = Vec::new();
    for (step, len) in (0..2_000_u64).zip((0..200_usize).cycle()) {
        let now = at_ms(step.saturating_mul(30));
        outcomes.push(l.send(now, vec![0; len]));
        while let Some(d) = l.poll(now).unwrap() {
            delivered.push(d);
        }
    }
    (outcomes, delivered)
}

#[test]
fn same_seed_and_inputs_give_same_results() {
    let a = run_scenario(1234);
    let b = run_scenario(1234);
    assert_eq!(a, b);
    assert!(a.0.iter().any(|o| matches!(o, Err(SendError::QueueFull))));
    assert!(
        a.0.iter()
            .any(|o| matches!(o, Ok(SendOutcome::Lost { .. })))
    );
    assert_ne!(a, run_scenario(1235));
}

#[test]
fn lost_frames_still_hold_queue_space_while_on_the_air() {
    let mut config = LinkConfig::new(1, 255);
    config.loss = Ppm::ONE;
    config.lora = Some(sf7());
    let mut l = link(config, 0);
    assert!(matches!(
        l.send(at_ms(0), vec![0; 20]),
        Ok(SendOutcome::Lost { .. })
    ));
    assert_eq!(l.send(at_ms(0), vec![0; 20]), Err(SendError::QueueFull));
    assert_eq!(l.in_flight(), 1);
    // The first frame left the air at 56.576 ms.
    assert!(l.send(at_ms(57), vec![0; 20]).is_ok());
}

#[test]
fn time_overflow_changes_nothing() {
    // Near the end of time a long frame's delivery overflows and a short
    // one's doesn't. Time can't go back, so both are sent at the same instant.
    let mut config = LinkConfig::new(4, 255);
    config.lora = Some(sf7());
    config.base_delay = Duration::from_millis(900);
    config.jitter = Duration::from_millis(50);
    config.loss = Ppm::new(500_000).unwrap();
    let mut l = link(config, 3);
    let near_end = SimInstant::from_start(Duration::MAX.saturating_sub(Duration::from_secs(1)));
    assert_eq!(l.send(near_end, vec![0; 255]), Err(SendError::TimeOverflow));
    assert_eq!(l.busy_until(), SimInstant::ZERO);
    assert_eq!(l.in_flight(), 0);
    // The RNG did not draw: the next frame matches a fresh link's.
    let mut fresh = link(config, 3);
    let short = l.send(near_end, vec![0; 1]);
    assert!(short.is_ok());
    assert_eq!(short, fresh.send(near_end, vec![0; 1]));
}
