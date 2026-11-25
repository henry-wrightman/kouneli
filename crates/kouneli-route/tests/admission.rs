//! Announce admission after verification (spec §13): the per-identity rate
//! limit and the per-interface limit on new destinations, and admission
//! settings. Decision register D20. Budgets before verification are in
//! budgets.rs.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{
    AdmissionConfig, AnnounceOutcome, ConfigError, Millis, Rate, Router, RouterConfig,
};
use kouneli_types::{Destination, InterfaceId, limits};
use kouneli_wire::{
    Announce, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce, sign_announce,
};

const IFACE: InterfaceId = InterfaceId::new(1);
const OTHER: InterfaceId = InterfaceId::new(2);
const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;

fn announce_bytes(keys: &IdentityKeys, random: u8, hops: u8) -> Vec<u8> {
    let name = NameHash::of(&kouneli_types::Aspect::new("app.test").unwrap());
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
fn an_identity_announcing_too_often_is_rate_limited() {
    let mut router = router_with(AdmissionConfig {
        announces_per_identity: rate(1, MINUTE, 2),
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
        announces_per_identity: rate(1, MINUTE, 1),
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
fn a_burst_of_new_destinations_from_one_interface_is_held_back() {
    // D20: the new-destination rate slows displacement of honest paths; here
    // the burst fits the table's free space, so nothing honest is evicted.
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
fn admission_settings_are_validated() {
    let zero_rate = AdmissionConfig {
        verify_node: rate(0, SECOND, 1),
        ..AdmissionConfig::default()
    };
    assert_eq!(zero_rate.validate(), Err(ConfigError::Zero));
    let zero_period = AdmissionConfig {
        announces_per_identity: rate(1, 0, 1),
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

#[test]
fn default_admission_rates_match_the_decision_register() {
    // Decision register D20. Changing a default means changing D20 too.
    let defaults = AdmissionConfig::default();
    assert_eq!(defaults.max_interfaces, 64);
    assert_eq!(defaults.verify_per_interface, rate(20, SECOND, 40));
    assert_eq!(defaults.verify_node, rate(100, SECOND, 200));
    assert_eq!(defaults.bad_announces_per_interface, rate(10, MINUTE, 20));
    assert_eq!(defaults.announces_per_identity, rate(1, MINUTE, 5));
    assert_eq!(defaults.new_paths_per_interface, rate(30, MINUTE, 60));
    assert_eq!(
        defaults.rate_limit_entries_max,
        limits::RATE_LIMIT_ENTRIES_MAX
    );
}

#[test]
fn every_admission_limit_is_checked_on_its_own() {
    let base = AdmissionConfig::default();
    for zero in [
        AdmissionConfig {
            max_interfaces: 0,
            ..base
        },
        AdmissionConfig {
            rate_limit_entries_max: 0,
            ..base
        },
        AdmissionConfig {
            verify_per_interface: rate(0, SECOND, 1),
            ..base
        },
        AdmissionConfig {
            bad_announces_per_interface: rate(1, SECOND, 0),
            ..base
        },
    ] {
        assert_eq!(zero.validate(), Err(ConfigError::Zero), "{zero:?}");
    }
    let at_caps = AdmissionConfig {
        max_interfaces: limits::INTERFACES_MAX,
        rate_limit_entries_max: limits::RATE_LIMIT_ENTRIES_MAX,
        ..base
    };
    assert_eq!(at_caps.validate(), Ok(()));
    let router_level = RouterConfig {
        admission: AdmissionConfig {
            max_interfaces: 0,
            ..base
        },
        ..RouterConfig::default()
    };
    assert_eq!(Router::new(router_level).err(), Some(ConfigError::Zero));
}

#[test]
fn shortened_copies_dont_spend_the_identitys_budget() {
    let mut router = router_with(AdmissionConfig {
        announces_per_identity: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    let keys = IdentityKeys::generate().unwrap();
    router.on_announce(&verified(&announce_bytes(&keys, 1, 50)), IFACE, Millis(0));
    // Anyone can relay copies with ever fewer hops.
    for hops in (1..50).rev() {
        assert_eq!(
            router.on_announce(&verified(&announce_bytes(&keys, 1, hops)), OTHER, Millis(1)),
            AnnounceOutcome::Shortened
        );
    }
    // The honest identity's next announce still has its budget.
    assert_eq!(
        router.on_announce(&verified(&announce_bytes(&keys, 2, 1)), IFACE, Millis(2)),
        AnnounceOutcome::Replaced
    );
}

#[test]
fn one_identitys_destinations_share_its_budget() {
    let mut router = router_with(AdmissionConfig {
        announces_per_identity: rate(1, MINUTE, 2),
        ..AdmissionConfig::default()
    });
    let keys = IdentityKeys::generate().unwrap();
    let outcomes: Vec<AnnounceOutcome> = ["app.one", "app.two", "app.three"]
        .iter()
        .map(|name| {
            let name = NameHash::of(&kouneli_types::Aspect::new(name).unwrap());
            let signed = sign_announce(&keys, &name, &[1; 10], None, b"").unwrap();
            let bytes = signed.packet().encode(limits::MTU).unwrap();
            router.on_announce(&verified(&bytes), IFACE, Millis(0))
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            AnnounceOutcome::New,
            AnnounceOutcome::New,
            AnnounceOutcome::RateLimited
        ]
    );
}
