//! Announce admission (spec §8, §13): verification budgets before signature
//! checks, interface scores, per-destination rate limits and a per-interface
//! limit on new destinations. Invariants ROUTE-1 and RES-1, decision register
//! D20.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_route::{
    AdmissionConfig, AnnounceOutcome, ConfigError, Millis, Rate, Router, RouterConfig,
};
use ami_types::{Destination, InterfaceId, limits};
use ami_wire::{
    Announce, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce, sign_announce,
};

const IFACE: InterfaceId = InterfaceId::new(1);
const OTHER: InterfaceId = InterfaceId::new(2);
const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;

fn announce_bytes(keys: &IdentityKeys, random: u8, hops: u8) -> Vec<u8> {
    let name = NameHash::of(&ami_types::Aspect::new("app.test").unwrap());
    let signed = sign_announce(keys, &name, &[random; 10], None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = hops;
    packet.transport_id = Some([1; 16]);
    packet.flags.propagation = Propagation::Transport;
    packet.encode(limits::MTU).unwrap()
}

fn verified(bytes: &[u8]) -> VerifiedAnnounce<'_> {
    let packet = Packet::parse(bytes, limits::MTU).unwrap();
    Announce::parse(&packet).unwrap().verify().unwrap()
}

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
fn an_interface_sending_bad_announces_is_muted_until_it_recovers() {
    let mut router = router_with(AdmissionConfig {
        bad_announces_per_interface: rate(1, MINUTE, 3),
        ..AdmissionConfig::default()
    });
    // A burst of three: two failures are tolerated, the third mutes.
    for _ in 0..2 {
        router.report_bad_announce(IFACE, Millis(0));
    }
    assert!(router.admit_for_verification(IFACE, Millis(0)));
    router.report_bad_announce(IFACE, Millis(0));
    assert!(!router.admit_for_verification(IFACE, Millis(0)));
    assert!(router.admit_for_verification(OTHER, Millis(0)));
    assert!(router.admit_for_verification(IFACE, Millis(MINUTE)));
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
}

#[test]
fn a_destination_announcing_too_often_is_rate_limited() {
    let mut router = router_with(AdmissionConfig {
        announces_per_destination: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    let keys = IdentityKeys::generate().unwrap();
    let outcomes: Vec<AnnounceOutcome> = (1..=3)
        .map(|r| router.on_announce(&verified(&announce_bytes(&keys, r, 2)), IFACE, Millis(0)))
        .collect();
    assert_eq!(
        outcomes,
        [
            AnnounceOutcome::New,
            AnnounceOutcome::Replaced,
            AnnounceOutcome::RateLimited
        ]
    );
    let destination = verified(&announce_bytes(&keys, 1, 2)).destination();
    assert_eq!(
        router.path(&destination, Millis(0)).unwrap().random_hash(),
        [2; 10]
    );
    assert_eq!(
        router.on_announce(
            &verified(&announce_bytes(&keys, 4, 2)),
            IFACE,
            Millis(MINUTE)
        ),
        AnnounceOutcome::Replaced
    );
}

#[test]
fn duplicates_dont_use_up_a_destinations_rate() {
    let mut router = router_with(AdmissionConfig {
        announces_per_destination: rate(1, MINUTE, 1),
        ..AdmissionConfig::default()
    });
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, 2);
    router.on_announce(&verified(&bytes), IFACE, Millis(0));
    for _ in 0..5 {
        assert_eq!(
            router.on_announce(&verified(&bytes), OTHER, Millis(1)),
            AnnounceOutcome::Duplicate
        );
    }
    assert_eq!(
        router.on_announce(
            &verified(&announce_bytes(&keys, 2, 2)),
            IFACE,
            Millis(MINUTE)
        ),
        AnnounceOutcome::Replaced
    );
}

#[test]
fn route_1_a_flood_of_new_destinations_cannot_evict_honest_paths() {
    // D20: one interface may introduce only so many new destinations.
    let mut router = Router::new(RouterConfig {
        path_table_max: 8,
        admission: AdmissionConfig {
            new_paths_per_interface: rate(1, MINUTE, 4),
            ..AdmissionConfig::default()
        },
        ..RouterConfig::default()
    })
    .unwrap();
    let honest: Vec<Vec<u8>> = (0..4)
        .map(|_| announce_bytes(&IdentityKeys::generate().unwrap(), 1, 1))
        .collect();
    for bytes in &honest {
        router.on_announce(&verified(bytes), IFACE, Millis(0));
    }
    let mut limited = 0;
    for _ in 0..30 {
        let bytes = announce_bytes(&IdentityKeys::generate().unwrap(), 1, 1);
        if router.on_announce(&verified(&bytes), OTHER, Millis(1)) == AnnounceOutcome::RateLimited {
            limited += 1;
        }
    }
    assert_eq!(limited, 26);
    let survivors: Vec<Destination> = honest
        .iter()
        .map(|b| verified(b).destination())
        .filter(|d| router.path(d, Millis(1)).is_some())
        .collect();
    assert_eq!(survivors.len(), 4);
}

#[test]
fn a_rate_limited_announce_changes_nothing() {
    let mut router = router_with(AdmissionConfig {
        new_paths_per_interface: rate(1, MINUTE, 1),
        ..AdmissionConfig::default()
    });
    router.on_announce(
        &verified(&announce_bytes(&IdentityKeys::generate().unwrap(), 1, 1)),
        IFACE,
        Millis(0),
    );
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, 1);
    assert_eq!(
        router.on_announce(&verified(&bytes), IFACE, Millis(0)),
        AnnounceOutcome::RateLimited
    );
    let destination = verified(&bytes).destination();
    assert!(router.path(&destination, Millis(0)).is_none());
    assert!(router.identity(&destination).is_none());
    assert_eq!(router.seen_count(), 1);
    // Not remembered as seen, so it is accepted once the budget refills.
    assert_eq!(
        router.on_announce(&verified(&bytes), IFACE, Millis(MINUTE)),
        AnnounceOutcome::New
    );
}

#[test]
fn res_1_rate_limit_state_stays_within_its_limit() {
    let mut router = router_with(AdmissionConfig {
        rate_limit_entries_max: 3,
        ..AdmissionConfig::default()
    });
    for i in 0..10u64 {
        let bytes = announce_bytes(&IdentityKeys::generate().unwrap(), 1, 1);
        router.on_announce(&verified(&bytes), IFACE, Millis(i));
        assert!(router.rate_limit_count() <= 3);
    }
    assert_eq!(router.rate_limit_count(), 3);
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
fn admission_settings_are_validated() {
    let zero_rate = AdmissionConfig {
        verify_node: rate(0, SECOND, 1),
        ..AdmissionConfig::default()
    };
    assert_eq!(zero_rate.validate(), Err(ConfigError::Zero));
    let zero_period = AdmissionConfig {
        announces_per_destination: rate(1, 0, 1),
        ..AdmissionConfig::default()
    };
    assert_eq!(zero_period.validate(), Err(ConfigError::Zero));
    let zero_burst = AdmissionConfig {
        new_paths_per_interface: rate(1, SECOND, 0),
        ..AdmissionConfig::default()
    };
    assert_eq!(zero_burst.validate(), Err(ConfigError::Zero));
    let too_many = AdmissionConfig {
        max_interfaces: limits::INTERFACES_MAX + 1,
        ..AdmissionConfig::default()
    };
    assert_eq!(too_many.validate(), Err(ConfigError::AboveHardCap));
    let too_much_state = AdmissionConfig {
        rate_limit_entries_max: limits::RATE_LIMIT_ENTRIES_MAX + 1,
        ..AdmissionConfig::default()
    };
    assert_eq!(too_much_state.validate(), Err(ConfigError::AboveHardCap));
    assert_eq!(AdmissionConfig::default().validate(), Ok(()));
}
