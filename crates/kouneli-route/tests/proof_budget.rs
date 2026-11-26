//! Proofs' own verification budget (spec §8, decision register D62): link
//! and delivery proofs are checked against signature budgets of their own,
//! per interface and for the node, so a relay passing back many proofs no
//! longer spends the budget its announces need.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{AdmissionConfig, ConfigError, Millis, Rate, Router, RouterConfig};
use kouneli_types::InterfaceId;

const IFACE: InterfaceId = InterfaceId::new(1);
const OTHER: InterfaceId = InterfaceId::new(2);
const SECOND: u64 = 1_000;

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
fn proofs_and_announces_have_separate_budgets() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(1, SECOND, 1),
        verify_proofs_per_interface: rate(1, SECOND, 2),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(IFACE, Millis(0)));
    assert!(!router.admit_for_verification(IFACE, Millis(0)));
    // Announces' budget is spent; proofs' is untouched.
    assert!(router.admit_proof_verification(IFACE, Millis(0)));
    assert!(router.admit_proof_verification(IFACE, Millis(0)));
    assert!(!router.admit_proof_verification(IFACE, Millis(0)));
    // And the other way: a second later, announces have theirs back.
    assert!(router.admit_for_verification(IFACE, Millis(SECOND)));
}

#[test]
fn a_flood_of_proofs_leaves_announce_verification_alone() {
    let mut router = router_with(AdmissionConfig::default());
    let proofs = (0..1_000)
        .filter(|_| router.admit_proof_verification(IFACE, Millis(0)))
        .count();
    assert_eq!(proofs, 100);
    let announces = (0..1_000)
        .filter(|_| router.admit_for_verification(IFACE, Millis(0)))
        .count();
    assert_eq!(announces, 40);
}

#[test]
fn the_proofs_node_budget_caps_all_interfaces_together() {
    let mut router = router_with(AdmissionConfig {
        verify_proofs_node: rate(1, SECOND, 3),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_proof_verification(IFACE, Millis(0)));
    assert!(router.admit_proof_verification(OTHER, Millis(0)));
    assert!(router.admit_proof_verification(InterfaceId::new(3), Millis(0)));
    assert!(!router.admit_proof_verification(InterfaceId::new(4), Millis(0)));
    // Announces keep their own node budget.
    assert!(router.admit_for_verification(InterfaceId::new(4), Millis(0)));
}

#[test]
fn an_untracked_interface_past_the_limit_gets_no_proof_checks() {
    let mut router = router_with(AdmissionConfig {
        max_interfaces: 1,
        ..AdmissionConfig::default()
    });
    assert!(router.admit_proof_verification(IFACE, Millis(0)));
    assert!(!router.admit_proof_verification(OTHER, Millis(0)));
}

#[test]
fn proofs_get_the_inbound_budget_per_interface_by_default() {
    let config = AdmissionConfig::default();
    // As many as an interface's inbound packets (D30), which every proof
    // passes first; and four interfaces' worth for the node.
    assert_eq!(config.verify_proofs_per_interface, rate(100, SECOND, 100));
    assert_eq!(config.verify_proofs_node, rate(400, SECOND, 400));
    for zero in [
        AdmissionConfig {
            verify_proofs_per_interface: rate(0, SECOND, 1),
            ..config
        },
        AdmissionConfig {
            verify_proofs_node: rate(1, SECOND, 0),
            ..config
        },
    ] {
        assert_eq!(zero.validate(), Err(ConfigError::Zero));
    }
}

#[test]
fn own_links_have_a_node_budget_of_their_own() {
    let mut router = router_with(AdmissionConfig {
        verify_proofs_node: rate(1, SECOND, 1),
        verify_own_links_node: rate(1, SECOND, 2),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_proof_verification(IFACE, Millis(0)));
    assert!(!router.admit_proof_verification(OTHER, Millis(0)));
    // Proofs passed back have spent theirs; the own links' is untouched (D63).
    assert!(router.admit_own_link_verification(OTHER, Millis(0)));
    assert!(router.admit_own_link_verification(IFACE, Millis(0)));
    assert!(!router.admit_own_link_verification(OTHER, Millis(0)));
}

#[test]
fn own_links_share_the_interfaces_proofs_budget() {
    let mut router = router_with(AdmissionConfig {
        verify_proofs_per_interface: rate(1, SECOND, 2),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_own_link_verification(IFACE, Millis(0)));
    assert!(router.admit_proof_verification(IFACE, Millis(0)));
    assert!(!router.admit_own_link_verification(IFACE, Millis(0)));
    assert!(!router.admit_proof_verification(IFACE, Millis(0)));
    assert!(router.admit_own_link_verification(OTHER, Millis(0)));
}

#[test]
fn one_interface_takes_at_most_a_quarter_of_the_own_links_budget() {
    let mut router = router_with(AdmissionConfig::default());
    let one = (0..1_000)
        .filter(|_| router.admit_own_link_verification(IFACE, Millis(0)))
        .count();
    assert_eq!(one, 100);
    // The rest stays for the node's links on other interfaces.
    let all = (2..10)
        .map(InterfaceId::new)
        .map(|id| {
            (0..1_000)
                .filter(|_| router.admit_own_link_verification(id, Millis(0)))
                .count()
        })
        .sum::<usize>();
    assert_eq!(all, 300);
}

#[test]
fn own_links_get_four_interfaces_worth_by_default() {
    let config = AdmissionConfig::default();
    assert_eq!(config.verify_own_links_node, rate(400, SECOND, 400));
    let zero = AdmissionConfig {
        verify_own_links_node: rate(1, SECOND, 0),
        ..config
    };
    assert_eq!(zero.validate(), Err(ConfigError::Zero));
}
