//! The browser gateway's shared budgets (spec §7, ADR 0014, D117): its
//! interfaces share one budget of signature checks, one of proof checks and
//! one of new destinations, besides each interface's own and the node's, so
//! a crowd of browsers can't take what the node's peers need. Checks on the
//! node's own links have a shared budget of their own, as they do for the
//! node (D63). Taken together with the others or not at all.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{
    AdmissionConfig, AnnounceOutcome, ConfigError, Millis, Rate, Router, RouterConfig,
};
use kouneli_types::{InterfaceId, limits};
use kouneli_wire::{
    Announce, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce, sign_announce,
};

const PEER: InterfaceId = InterfaceId::new(1);
const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;
const NOW: Millis = Millis(0);

fn rate(count: u32, per_ms: u64, burst: u32) -> Rate {
    Rate {
        count,
        per: Millis(per_ms),
        burst,
    }
}

/// A router whose interfaces 10 to 19 are the gateway's.
fn router_with(admission: AdmissionConfig) -> Router {
    let mut router = Router::new(RouterConfig {
        admission,
        ..RouterConfig::default()
    })
    .unwrap();
    for id in 10..20 {
        assert!(router.mark_gateway(InterfaceId::new(id), NOW));
    }
    router
}

fn browser(n: u32) -> InterfaceId {
    InterfaceId::new(n.checked_add(10).unwrap())
}

fn announce(keys: &IdentityKeys) -> Vec<u8> {
    let name = NameHash::of(&kouneli_types::Aspect::new("app.test").unwrap());
    let signed = sign_announce(keys, &name, &[1; 10], None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = 1;
    packet.transport_id = Some([1; 16]);
    packet.flags.propagation = Propagation::Transport;
    packet.encode(limits::MTU).unwrap()
}

fn verified(bytes: &[u8]) -> VerifiedAnnounce<'_> {
    let packet = Packet::parse(bytes, limits::MTU).unwrap();
    Announce::parse(&packet).unwrap().verify().unwrap()
}

#[test]
fn browsers_share_one_budget_of_signature_checks() {
    let mut router = router_with(AdmissionConfig {
        verify_gateway: rate(1, MINUTE, 3),
        ..AdmissionConfig::default()
    });
    let admitted = (0..6)
        .filter(|&n| router.admit_for_verification(browser(n), NOW))
        .count();
    assert_eq!(
        admitted, 3,
        "three between them, though each has its own 40"
    );
    assert!(
        router.admit_for_verification(PEER, NOW),
        "a peer keeps its own"
    );
    assert!(router.is_gateway(browser(0)));
    assert!(!router.is_gateway(PEER));
}

#[test]
fn an_empty_gateway_budget_spends_nothing_else() {
    let mut router = router_with(AdmissionConfig {
        verify_gateway: rate(1, MINUTE, 1),
        verify_node: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(browser(0), NOW));
    assert!(!router.admit_for_verification(browser(1), NOW));
    assert!(
        router.admit_for_verification(PEER, NOW),
        "the node's second check"
    );
}

#[test]
fn an_empty_interface_budget_spends_no_gateway_check() {
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(1, MINUTE, 1),
        verify_gateway: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(browser(0), NOW));
    assert!(!router.admit_for_verification(browser(0), NOW));
    assert!(router.admit_for_verification(browser(1), NOW));
    assert!(!router.admit_for_verification(browser(2), NOW));
}

#[test]
fn proofs_and_own_links_each_have_a_shared_budget() {
    let mut router = router_with(AdmissionConfig {
        verify_proofs_gateway: rate(1, MINUTE, 2),
        verify_own_links_gateway: rate(1, MINUTE, 1),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_proof_verification(browser(0), NOW));
    assert!(router.admit_proof_verification(browser(1), NOW));
    assert!(!router.admit_proof_verification(browser(2), NOW));
    // A flood of proofs leaves the browsers' own links their checks (D63).
    assert!(router.admit_own_link_verification(browser(2), NOW));
    assert!(!router.admit_own_link_verification(browser(3), NOW));
    assert!(router.admit_proof_verification(PEER, NOW));
    assert!(router.admit_own_link_verification(PEER, NOW));
    let announce = router.admit_for_verification(browser(4), NOW);
    assert!(announce, "announces apart");
}

#[test]
fn an_empty_node_budget_spends_no_gateway_check() {
    // The gateway's budget refills too slowly to hide a token taken.
    let mut router = router_with(AdmissionConfig {
        verify_node: rate(1, SECOND, 1),
        verify_gateway: rate(1, 10 * MINUTE, 1),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(PEER, NOW));
    assert!(!router.admit_for_verification(browser(0), NOW));
    let later = Millis(SECOND);
    assert!(
        router.admit_for_verification(browser(1), later),
        "still there"
    );
}

#[test]
fn an_empty_gateway_budget_spends_no_browsers_own_check() {
    // The browser's own budget refills too slowly to hide a token taken.
    let mut router = router_with(AdmissionConfig {
        verify_per_interface: rate(1, 10 * MINUTE, 1),
        verify_gateway: rate(1, SECOND, 1),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(browser(1), NOW));
    assert!(!router.admit_for_verification(browser(0), NOW));
    let later = Millis(SECOND);
    assert!(
        router.admit_for_verification(browser(0), later),
        "its own is whole"
    );
}

#[test]
fn browsers_share_one_budget_of_new_destinations() {
    let mut router = router_with(AdmissionConfig {
        new_paths_gateway: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    let outcomes: Vec<AnnounceOutcome> = (0..3)
        .map(|n| {
            let keys = IdentityKeys::generate().unwrap();
            router.on_announce(&verified(&announce(&keys)), browser(n), NOW)
        })
        .collect();
    use AnnounceOutcome::{New, RateLimited};
    assert_eq!(outcomes, [New, New, RateLimited]);
    let keys = IdentityKeys::generate().unwrap();
    assert_eq!(
        router.on_announce(&verified(&announce(&keys)), PEER, NOW),
        New
    );
}

#[test]
fn a_refused_new_destination_spends_none_of_its_identitys_budget() {
    let mut router = router_with(AdmissionConfig {
        new_paths_gateway: rate(1, MINUTE, 1),
        announces_per_identity: rate(1, MINUTE, 1),
        ..AdmissionConfig::default()
    });
    let first = IdentityKeys::generate().unwrap();
    let bytes = announce(&first);
    assert_eq!(
        router.on_announce(&verified(&bytes), browser(0), NOW),
        AnnounceOutcome::New
    );
    let second = IdentityKeys::generate().unwrap();
    let bytes = announce(&second);
    let refused = router.on_announce(&verified(&bytes), browser(1), NOW);
    assert_eq!(refused, AnnounceOutcome::RateLimited);
    assert_eq!(
        router.on_announce(&verified(&bytes), PEER, NOW),
        AnnounceOutcome::New
    );
}

#[test]
fn a_destination_refused_for_its_identity_spends_no_shared_new_path() {
    let mut router = router_with(AdmissionConfig {
        new_paths_gateway: rate(1, MINUTE, 1),
        announces_per_identity: rate(1, MINUTE, 1),
        ..AdmissionConfig::default()
    });
    let keys = IdentityKeys::generate().unwrap();
    let name = NameHash::of(&kouneli_types::Aspect::new("app.other").unwrap());
    let signed = sign_announce(&keys, &name, &[2; 10], None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = 1;
    packet.transport_id = Some([1; 16]);
    packet.flags.propagation = Propagation::Transport;
    let other = packet.encode(limits::MTU).unwrap();
    // The identity's one change goes to the peer; its next, a new
    // destination from a browser, is refused for the identity.
    assert_eq!(
        router.on_announce(&verified(&announce(&keys)), PEER, NOW),
        AnnounceOutcome::New
    );
    let refused = router.on_announce(&verified(&other), browser(0), NOW);
    assert_eq!(refused, AnnounceOutcome::RateLimited);
    let fresh = IdentityKeys::generate().unwrap();
    let taken = router.on_announce(&verified(&announce(&fresh)), browser(1), NOW);
    assert_eq!(
        taken,
        AnnounceOutcome::New,
        "the shared new path is still there"
    );
}

#[test]
fn a_browsers_empty_new_path_budget_spends_no_shared_one() {
    let mut router = router_with(AdmissionConfig {
        new_paths_per_interface: rate(1, MINUTE, 1),
        new_paths_gateway: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    let keys: Vec<IdentityKeys> = (0..3).map(|_| IdentityKeys::generate().unwrap()).collect();
    let on = |router: &mut Router, n: usize, at: u32| {
        router.on_announce(&verified(&announce(&keys[n])), browser(at), NOW)
    };
    assert_eq!(on(&mut router, 0, 0), AnnounceOutcome::New);
    assert_eq!(on(&mut router, 1, 0), AnnounceOutcome::RateLimited);
    assert_eq!(
        on(&mut router, 2, 1),
        AnnounceOutcome::New,
        "one shared left"
    );
}

#[test]
fn removing_an_interface_takes_it_out_of_the_gateway() {
    let mut router = router_with(AdmissionConfig {
        verify_gateway: rate(1, MINUTE, 1),
        ..AdmissionConfig::default()
    });
    assert!(router.admit_for_verification(browser(1), NOW));
    assert!(!router.admit_for_verification(browser(0), NOW));
    router.remove_interface(browser(0));
    assert!(!router.is_gateway(browser(0)));
    assert!(
        router.admit_for_verification(browser(0), NOW),
        "a peer's again"
    );
}

#[test]
fn marking_stays_within_the_interface_limit() {
    let mut router = Router::new(RouterConfig {
        admission: AdmissionConfig {
            max_interfaces: 2,
            ..AdmissionConfig::default()
        },
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(router.mark_gateway(browser(0), NOW));
    assert!(router.mark_gateway(browser(0), NOW), "again is no more");
    assert!(router.admit_for_verification(PEER, NOW));
    assert!(!router.mark_gateway(browser(1), NOW));
    assert!(!router.is_gateway(browser(1)));
}

#[test]
fn the_gateways_budgets_are_two_peers_worth_and_checked() {
    let defaults = AdmissionConfig::default();
    assert_eq!(defaults.verify_gateway, rate(40, SECOND, 80));
    assert_eq!(defaults.verify_proofs_gateway, rate(200, SECOND, 200));
    assert_eq!(defaults.verify_own_links_gateway, rate(200, SECOND, 200));
    assert_eq!(defaults.new_paths_gateway, rate(60, MINUTE, 120));
    for zero in [
        AdmissionConfig {
            verify_gateway: rate(0, SECOND, 1),
            ..defaults
        },
        AdmissionConfig {
            verify_proofs_gateway: rate(1, SECOND, 0),
            ..defaults
        },
        AdmissionConfig {
            verify_own_links_gateway: rate(0, SECOND, 1),
            ..defaults
        },
        AdmissionConfig {
            new_paths_gateway: rate(1, 0, 1),
            ..defaults
        },
    ] {
        assert_eq!(zero.validate(), Err(ConfigError::Zero));
    }
}
