//! Virtual clock: starts at zero and moves only when told to.

#![cfg(test)]

use ami_sim::{ClockError, SimClock, SimInstant};
use core::time::Duration;

#[test]
fn starts_at_zero_and_ignores_wall_time() {
    let clock = SimClock::new();
    assert_eq!(clock.now(), SimInstant::ZERO);
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(clock.now(), SimInstant::ZERO);
}

#[test]
fn advance_adds_exactly() {
    let mut clock = SimClock::new();
    let t = clock.advance(Duration::from_micros(1_500)).unwrap();
    assert_eq!(t, clock.now());
    assert_eq!(t.since_start(), Duration::from_micros(1_500));
    clock.advance(Duration::from_secs(2)).unwrap();
    assert_eq!(clock.now().since_start(), Duration::from_micros(2_001_500));
}

#[test]
fn advance_to_moves_forward_and_allows_now() {
    let mut clock = SimClock::new();
    let target = SimInstant::from_start(Duration::from_secs(10));
    clock.advance_to(target).unwrap();
    assert_eq!(clock.now(), target);
    clock.advance_to(target).unwrap();
    assert_eq!(clock.now(), target);
}

#[test]
fn advance_to_refuses_to_go_backwards() {
    let mut clock = SimClock::new();
    clock.advance(Duration::from_secs(10)).unwrap();
    let earlier = SimInstant::from_start(Duration::from_secs(9));
    let err = clock.advance_to(earlier).unwrap_err();
    assert_eq!(
        err,
        ClockError::Backwards {
            now: SimInstant::from_start(Duration::from_secs(10)),
            requested: earlier,
        }
    );
    assert_eq!(clock.now().since_start(), Duration::from_secs(10));
}

#[test]
fn advance_reports_overflow_and_keeps_time() {
    let mut clock = SimClock::new();
    clock.advance(Duration::MAX).unwrap();
    assert_eq!(
        clock.advance(Duration::from_nanos(1)),
        Err(ClockError::Overflow)
    );
    assert_eq!(clock.now().since_start(), Duration::MAX);
}

#[test]
fn instant_arithmetic_is_checked() {
    let t = SimInstant::from_start(Duration::from_secs(3));
    let later = t.checked_add(Duration::from_secs(2)).unwrap();
    assert_eq!(
        later.checked_duration_since(t),
        Some(Duration::from_secs(2))
    );
    assert_eq!(t.checked_duration_since(later), None);
    assert_eq!(t.saturating_duration_since(later), Duration::ZERO);
    let max = SimInstant::from_start(Duration::MAX);
    assert_eq!(max.checked_add(Duration::from_nanos(1)), None);
}
