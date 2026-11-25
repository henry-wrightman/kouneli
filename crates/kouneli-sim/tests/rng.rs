//! Seeded PRNG: known answers, determinism and distribution.

// Marks the helpers below as test code, so Clippy lets them unwrap.
#![cfg(test)]

use kouneli_sim::{Ppm, SimRng};
use core::num::NonZeroU64;

#[test]
fn splitmix64_known_answers() {
    // Published SplitMix64 reference outputs for seed 0.
    let mut rng = SimRng::new(0);
    assert_eq!(rng.next_u64(), 0xE220_A839_7B1D_CDAF);
    assert_eq!(rng.next_u64(), 0x6E78_9E6A_A1B9_65F4);
    assert_eq!(rng.next_u64(), 0x06C4_5D18_8009_454F);
}

#[test]
fn same_seed_gives_same_sequence() {
    let mut a = SimRng::new(42);
    let mut b = SimRng::new(42);
    for _ in 0..1_000 {
        assert_eq!(a.next_u64(), b.next_u64());
    }
}

#[test]
fn different_seeds_give_different_sequences() {
    let mut a = SimRng::new(1);
    let mut b = SimRng::new(2);
    let same = (0..100).filter(|_| a.next_u64() == b.next_u64()).count();
    assert_eq!(same, 0);
}

#[test]
fn fork_is_deterministic_and_independent() {
    let mut parent_a = SimRng::new(7);
    let mut parent_b = SimRng::new(7);
    let mut child_a = parent_a.fork();
    let child_b = parent_b.fork();
    assert_eq!(child_a, child_b);
    let child_first = child_a.next_u64();
    assert_ne!(child_first, parent_a.next_u64());
    assert_eq!(child_first, SimRng::new(7).fork().next_u64());
}

#[test]
fn below_stays_in_range_and_covers_it() {
    let mut rng = SimRng::new(3);
    let bound = NonZeroU64::new(10).unwrap();
    let mut seen = [false; 10];
    for _ in 0..10_000 {
        let v = rng.below(bound);
        assert!(v < 10);
        seen[usize::try_from(v).unwrap()] = true;
    }
    assert!(seen.iter().all(|s| *s));
}

#[test]
fn below_one_is_always_zero() {
    let mut rng = SimRng::new(9);
    for _ in 0..100 {
        assert_eq!(rng.below(NonZeroU64::MIN), 0);
    }
}

#[test]
fn at_most_includes_both_ends() {
    let mut rng = SimRng::new(11);
    let draws: Vec<u64> = (0..10_000).map(|_| rng.at_most(3)).collect();
    assert!(draws.iter().all(|v| *v <= 3));
    assert!(draws.contains(&0));
    assert!(draws.contains(&3));
    // The full range does not overflow.
    let _ = rng.at_most(u64::MAX);
}

#[test]
fn chance_extremes() {
    let mut rng = SimRng::new(5);
    for _ in 0..10_000 {
        assert!(!rng.chance(Ppm::ZERO));
        assert!(rng.chance(Ppm::ONE));
    }
}

#[test]
fn chance_rate_within_tolerance() {
    let mut rng = SimRng::new(2026);
    let p = Ppm::new(250_000).unwrap();
    let hits = (0..100_000).filter(|_| rng.chance(p)).count();
    // Expected 25,000 with a standard deviation of about 137.
    assert!((24_300..=25_700).contains(&hits), "hits = {hits}");
}

#[test]
fn ppm_rejects_values_above_one_million() {
    assert_eq!(Ppm::new(1_000_000), Some(Ppm::ONE));
    assert_eq!(Ppm::new(1_000_001), None);
    assert_eq!(Ppm::new(0), Some(Ppm::ZERO));
    assert_eq!(Ppm::new(12_345).map(Ppm::get), Some(12_345));
}
