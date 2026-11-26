//! Verification budgets and interface scores (spec §8): signature checks are
//! budgeted per interface and per node before verification, keyed only by
//! interface. Also the token buckets behind every rate. Invariant RES-1.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{AdmissionConfig, Millis, Rate, Router, RouterConfig};
use kouneli_types::InterfaceId;

const IFACE: InterfaceId = InterfaceId::new(1);
const OTHER: InterfaceId = InterfaceId::new(2);
const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;

fn rate(count: u32, per_ms: u64, burst: u32) -> Rate {
    Rate {
        count,
        per: Millis(per_ms),
        burst,
    }
}

fn router_with(admission: AdmissionConfig) -> Router {
    Router::new(RouterConfig {
        admission,
        ..RouterConfig::default()
    })
    .unwrap()
}

#[test]
fn each_interface_has_a_verification_budget_that_refills() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(2, SECOND, 3),
        ..AdmissionConfig::default()
    });
    let admitted = (0..5)
        .filter(|_| router.admit_for_verification(IFACE, Millis(0)))
        .count();
    assert_eq!(admitted, 3);
    // Another interface has its own budget.
    assert!(router.admit_for_verification(OTHER, Millis(0)));
    // Two tokens a second: half a second later, one more.
    assert!(router.admit_for_verification(IFACE, Millis(500)));
    assert!(!router.admit_for_verification(IFACE, Millis(500)));
}

#[test]
fn the_node_wide_budget_caps_all_interfaces_together() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(100, SECOND, 100),
        verify_node: rate(1, SECOND, 4),
        ..AdmissionConfig::default()
    });
    let mut admitted = 0;
    for id in 0..10 {
        if router.admit_for_verification(InterfaceId::new(id), Millis(0)) {
            admitted += 1;
        }
    }
    assert_eq!(admitted, 4);
}

#[test]
fn an_empty_node_budget_doesnt_spend_the_interface_budget() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(1, MINUTE, 1),
        verify_node: rate(1, SECOND, 1),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(OTHER, Millis(0)));
    // The node budget is empty, so this is refused without using IFACE's token.
    assert!(!router.admit_for_verification(IFACE, Millis(0)));
    assert!(router.admit_for_verification(IFACE, Millis(SECOND)));
}

#[test]
fn an_empty_interface_budget_doesnt_spend_the_node_budget() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(1, MINUTE, 1),
        verify_node: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(IFACE, Millis(0)));
    for _ in 0..5 {
        assert!(!router.admit_for_verification(IFACE, Millis(0)));
    }
    // The node still has its second token.
    assert!(router.admit_for_verification(OTHER, Millis(0)));
    assert!(!router.admit_for_verification(InterfaceId::new(3), Millis(0)));
}

#[test]
fn bad_announces_lower_the_score_but_never_mute() {
    let mut router = router_with(AdmissionConfig {
        bad_announces_per_interface: rate(1, MINUTE, 3),
        ..AdmissionConfig::default()
    });
    assert_eq!(router.interface_score(IFACE, Millis(0)), None);
    for _ in 0..5 {
        router.report_bad_announce(IFACE, Millis(0));
    }
    assert_eq!(router.interface_score(IFACE, Millis(0)), Some(0));
    // Muting would let anyone silence a shared interface with garbage.
    assert!(router.admit_for_verification(IFACE, Millis(0)));
    assert_eq!(router.interface_score(IFACE, Millis(MINUTE)), Some(1));
}

#[test]
fn res_1_interfaces_past_the_limit_are_refused() {
    let mut router = router_with(AdmissionConfig {
        max_interfaces: 2,
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(InterfaceId::new(1), Millis(0)));
    assert!(router.admit_for_verification(InterfaceId::new(2), Millis(0)));
    assert!(!router.admit_for_verification(InterfaceId::new(3), Millis(0)));
    router.report_bad_announce(InterfaceId::new(4), Millis(0));
    assert_eq!(router.interface_count(), 2);
    // Removing a closed interface frees its slot.
    router.remove_interface(InterfaceId::new(1));
    assert!(router.admit_for_verification(InterfaceId::new(3), Millis(0)));
    assert_eq!(router.interface_count(), 2);
}

#[test]
fn budgets_survive_time_going_backwards_and_huge_gaps() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(1, SECOND, 1),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(IFACE, Millis(10 * SECOND)));
    assert!(!router.admit_for_verification(IFACE, Millis(0)));
    assert!(router.admit_for_verification(IFACE, Millis(u64::MAX)));
    assert!(!router.admit_for_verification(IFACE, Millis(u64::MAX)));
}

#[test]
fn slow_rates_still_refill_when_asked_often() {
    // One token a minute, asked every millisecond: fractions must add up.
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(1, MINUTE, 1),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(IFACE, Millis(0)));
    let mut admitted_at = None;
    for ms in 1..=MINUTE {
        if router.admit_for_verification(IFACE, Millis(ms)) {
            admitted_at = Some(ms);
            break;
        }
    }
    assert_eq!(admitted_at, Some(MINUTE));
}

#[test]
fn buckets_never_exceed_their_rate_at_awkward_periods() {
    // Rates whose periods don't divide evenly, asked every millisecond for
    // ten minutes: at most the burst plus the rate's share of the time.
    for (count, per, burst) in [(2, 3_000, 2), (3, 2_000, 3), (7, 3, 7)] {
        let mut router = router_with(AdmissionConfig {
            verify_per_interface: rate(count, per, burst),
            verify_node: rate(1_000_000, SECOND, 1_000_000),
            ..AdmissionConfig::default()
        });
        let duration = 10 * MINUTE;
        let admitted = (0..=duration)
            .filter(|&ms| router.admit_for_verification(IFACE, Millis(ms)))
            .count();
        let allowed = u64::from(burst) + duration * u64::from(count) / per;
        assert!(
            u64::try_from(admitted).unwrap() <= allowed,
            "{count}/{per}ms: {admitted} > {allowed}"
        );
        // One admission per call at most, so very fast rates are capped there.
        let reachable = allowed.min(duration + 1);
        assert!(
            u64::try_from(admitted).unwrap() + 1 >= reachable,
            "{count}/{per}ms starved"
        );
    }
}

#[test]
fn asking_repeatedly_at_one_instant_earns_nothing() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(7, 3, 2),
        ..AdmissionConfig::default()
    });
    let admitted = (0..100)
        .filter(|_| router.admit_for_verification(IFACE, Millis(5)))
        .count();
    assert_eq!(admitted, 2);
}
