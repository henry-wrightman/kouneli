//! A LoRa interface's timing (ADR 0016 decisions 4 and 5, D90): what is
//! refused, the reply slot a sender sets, which slots a member finds
//! plausible, and the proof budget.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use ami_mode::{AirTiming, AirTimingError, BACKOFF_MAX, GROUP_PROOF_LEN, SLOT_GUARD};

const fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// About SF10 at 125 kHz: a proof's airtime, RNode's turnaround, a 1.6 s
/// backoff and 1% of an hour.
fn sf10() -> AirTiming {
    AirTiming::new(ms(1_250), ms(50), ms(1_600), Some(ms(36_000))).unwrap()
}

#[test]
fn a_proof_is_84_bytes_and_a_slot_adds_a_20_ms_guard() {
    assert_eq!(GROUP_PROOF_LEN, 84);
    assert_eq!(SLOT_GUARD, ms(20));
    let timing = sf10();
    assert_eq!(timing.slot_ms(), 1_320);
    assert_eq!(
        (
            timing.proof_airtime(),
            timing.turnaround(),
            timing.max_backoff()
        ),
        (ms(1_250), ms(50), ms(1_600))
    );
    assert_eq!(timing.hourly_allowance(), Some(ms(36_000)));
    // A part of a millisecond rounds the slot up.
    let odd = AirTiming::new(Duration::from_micros(1_000_001), ms(0), ms(0), None).unwrap();
    assert_eq!(odd.slot_ms(), 1_021);
}

#[test]
fn out_of_range_timings_are_refused() {
    let refused = |proof, turnaround, backoff, allowance| {
        AirTiming::new(proof, turnaround, backoff, allowance).unwrap_err()
    };
    assert_eq!(refused(ms(0), ms(50), ms(0), None), AirTimingError::Proof);
    let backoff = BACKOFF_MAX + ms(1);
    assert_eq!(
        refused(ms(1), ms(0), backoff, None),
        AirTimingError::Backoff
    );
    assert!(AirTiming::new(ms(1), ms(0), BACKOFF_MAX, None).is_ok());
    let hour = Duration::from_secs(3_600);
    for allowance in [ms(0), hour + ms(1)] {
        let error = refused(ms(1), ms(0), ms(0), Some(allowance));
        assert_eq!(error, AirTimingError::Allowance);
    }
    assert!(AirTiming::new(ms(1), ms(0), ms(0), Some(hour)).is_ok());
    // The slot must fit the 2-byte slot length.
    let largest = ms(65_535 - 20);
    assert_eq!(
        AirTiming::new(largest, ms(0), ms(0), None)
            .unwrap()
            .slot_ms(),
        u16::MAX
    );
    let over = refused(largest, ms(1), ms(0), None);
    assert_eq!(over, AirTimingError::Slot);
    assert_eq!(
        refused(Duration::MAX, ms(1), ms(0), None),
        AirTimingError::Slot
    );
    assert!(!format!("{over}").is_empty());
}

#[test]
fn a_member_finds_a_slot_plausible_from_its_own_proof_and_turnaround_to_four_times_that() {
    let timing = sf10();
    assert!(!timing.plausible_slot(1_299));
    assert!(timing.plausible_slot(1_300));
    assert!(timing.plausible_slot(timing.slot_ms()));
    assert!(timing.plausible_slot(5_200));
    assert!(!timing.plausible_slot(5_201));
}

#[test]
fn group_proofs_may_spend_a_quarter_of_the_hourly_allowance() {
    assert_eq!(sf10().proof_budget(), Some(ms(9_000)));
    let unlimited = AirTiming::new(ms(100), ms(50), ms(0), None).unwrap();
    assert_eq!(unlimited.proof_budget(), None);
}
