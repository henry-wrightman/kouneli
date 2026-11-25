//! A LoRa interface's timing (ADR 0016 decisions 4 and 5, D90): what is
//! refused, the reply slot a sender sets, which slots a member finds
//! plausible, and the proof budget.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use kouneli_mode::{
    AirTiming, AirTimingError, BACKOFF_MAX, GROUP_PROOF_LEN, NO_LIMIT_PROOF_BUDGET, SLOT_GUARD,
};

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
    assert!(AirTiming::new(ms(100), ms(0), BACKOFF_MAX, None).is_ok());
    let hour = Duration::from_secs(3_600);
    for allowance in [ms(0), hour + ms(1)] {
        let error = refused(ms(100), ms(0), ms(0), Some(allowance));
        assert_eq!(error, AirTimingError::Allowance);
    }
    assert!(AirTiming::new(ms(100), ms(0), ms(0), Some(hour)).is_ok());
    // A quarter of the allowance must pay for one proof: 0.1% of an hour,
    // 3.6 s, can't for a 1 s proof.
    let tenth_percent = Some(ms(3_600));
    let budget = refused(ms(1_000), ms(50), ms(0), tenth_percent);
    assert_eq!(budget, AirTimingError::Budget);
    assert!(AirTiming::new(ms(900), ms(50), ms(0), tenth_percent).is_ok());
    // The 20 ms guard can't be more than three times a proof and turnaround,
    // or a node would refuse its own slot.
    assert_eq!(refused(ms(6), ms(0), ms(0), None), AirTimingError::Guard);
    let shortest = AirTiming::new(ms(7), ms(0), ms(0), None).unwrap();
    assert!(shortest.plausible_slot(shortest.slot_ms()));
    // The slot must fit the 2-byte slot length; an hour's allowance pays
    // for a proof that long.
    let largest = ms(65_535 - 20);
    let all = Some(hour);
    let timing = AirTiming::new(largest, ms(0), ms(0), all).unwrap();
    assert_eq!(timing.slot_ms(), u16::MAX);
    assert_eq!(refused(largest, ms(1), ms(0), all), AirTimingError::Slot);
    assert_eq!(
        refused(Duration::MAX, ms(1), ms(0), all),
        AirTimingError::Slot
    );
}

#[test]
fn each_refusal_says_what_it_is() {
    let over = AirTiming::new(ms(65_535 - 20), ms(1), ms(0), None).unwrap_err();
    let errors = [
        AirTimingError::Proof,
        AirTimingError::Slot,
        AirTimingError::Backoff,
        AirTimingError::Allowance,
        AirTimingError::Budget,
        AirTimingError::Guard,
    ];
    let texts: std::collections::BTreeSet<String> =
        errors.iter().map(ToString::to_string).collect();
    assert_eq!(texts.len(), errors.len(), "each says what it is");
    assert!(texts.iter().all(|text| !text.is_empty()));
    assert!(format!("{over}").contains("65,535"));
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
    assert_eq!(sf10().proof_budget(), ms(9_000));
    let unlimited = AirTiming::new(ms(100), ms(50), ms(0), None).unwrap();
    assert_eq!(NO_LIMIT_PROOF_BUDGET, ms(9_000));
    assert_eq!(
        unlimited.proof_budget(),
        NO_LIMIT_PROOF_BUDGET,
        "never without a cap"
    );
    // A proof longer than that cap is refused where there's no limit too.
    let slow = AirTiming::new(ms(9_001), ms(0), ms(0), None).unwrap_err();
    assert_eq!(slow, AirTimingError::Budget);
}
