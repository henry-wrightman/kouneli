//! What gets evicted when a table is full, and how limits are validated
//! (invariant RES-1, decision register D8).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_route::{AnnounceOutcome, ConfigError, DEFAULT_PATH_EXPIRY, Millis, Router, RouterConfig};
use ami_types::{Aspect, InterfaceId, limits};
use ami_wire::{
    Announce, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce, sign_announce,
};

const IFACE: InterfaceId = InterfaceId::new(1);

fn announce_bytes(keys: &IdentityKeys, random: u8, hops: u8) -> Vec<u8> {
    let name = NameHash::of(&Aspect::new("app.test").unwrap());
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

fn config(paths: usize, identities: usize, seen: usize) -> RouterConfig {
    RouterConfig {
        path_table_max: paths,
        known_identities_max: identities,
        announce_cache_max: seen,
        ..RouterConfig::default()
    }
}

#[test]
fn res_1_among_paths_expiring_together_the_one_with_most_hops_goes_first() {
    let mut router = Router::new(config(2, 10, 10)).unwrap();
    let (far, near, third) = (
        IdentityKeys::generate().unwrap(),
        IdentityKeys::generate().unwrap(),
        IdentityKeys::generate().unwrap(),
    );
    let far = announce_bytes(&far, 1, 9);
    let near = announce_bytes(&near, 1, 1);
    let third = announce_bytes(&third, 1, 5);
    router.on_announce(&verified(&far), IFACE, Millis(0));
    router.on_announce(&verified(&near), IFACE, Millis(0));
    router.on_announce(&verified(&third), IFACE, Millis(0));
    assert!(
        router
            .path(&verified(&far).destination(), Millis(0))
            .is_none()
    );
    assert!(
        router
            .path(&verified(&near).destination(), Millis(0))
            .is_some()
    );
    assert!(
        router
            .path(&verified(&third).destination(), Millis(0))
            .is_some()
    );
}

#[test]
fn res_1_the_least_recently_announced_identity_is_forgotten_first() {
    let mut router = Router::new(config(10, 2, 10)).unwrap();
    let keys: Vec<IdentityKeys> = (0..3).map(|_| IdentityKeys::generate().unwrap()).collect();
    let bytes: Vec<Vec<u8>> = keys.iter().map(|k| announce_bytes(k, 1, 1)).collect();
    router.on_announce(&verified(&bytes[0]), IFACE, Millis(0));
    router.on_announce(&verified(&bytes[1]), IFACE, Millis(1));
    // A fresh announce from the first moves it to the back of the queue.
    let again = announce_bytes(&keys[0], 2, 1);
    router.on_announce(&verified(&again), IFACE, Millis(2));
    router.on_announce(&verified(&bytes[2]), IFACE, Millis(3));
    assert!(
        router
            .identity(&verified(&bytes[0]).destination())
            .is_some()
    );
    assert!(
        router
            .identity(&verified(&bytes[1]).destination())
            .is_none()
    );
    assert!(
        router
            .identity(&verified(&bytes[2]).destination())
            .is_some()
    );
}

#[test]
fn res_1_a_forgotten_announce_is_no_longer_a_duplicate() {
    let mut router = Router::new(config(10, 10, 1)).unwrap();
    let a = IdentityKeys::generate().unwrap();
    let b = IdentityKeys::generate().unwrap();
    let first = announce_bytes(&a, 1, 2);
    router.on_announce(&verified(&first), IFACE, Millis(0));
    assert_eq!(
        router.on_announce(&verified(&first), IFACE, Millis(1)),
        AnnounceOutcome::Duplicate
    );
    // B's announce pushes A's out of a one-entry cache.
    router.on_announce(&verified(&announce_bytes(&b, 1, 2)), IFACE, Millis(2));
    assert_eq!(router.seen_count(), 1);
    assert_eq!(
        router.on_announce(&verified(&first), IFACE, Millis(3)),
        AnnounceOutcome::Replaced
    );
}

#[test]
fn a_path_reports_the_announce_it_came_from() {
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 7, 1);
    let mut router = Router::new(RouterConfig::default()).unwrap();
    router.on_announce(&verified(&bytes), IFACE, Millis(5));
    let path = router
        .path(&verified(&bytes).destination(), Millis(5))
        .unwrap();
    assert_eq!(path.random_hash(), [7; 10]);
    assert_eq!(
        path.expires(),
        Millis(5).saturating_add(DEFAULT_PATH_EXPIRY)
    );
}

#[test]
fn time_saturates_instead_of_wrapping() {
    assert_eq!(Millis(u64::MAX).saturating_add(Millis(1)), Millis(u64::MAX));
    assert_eq!(Millis(2).saturating_add(Millis(3)), Millis(5));
    assert_eq!(DEFAULT_PATH_EXPIRY, Millis(604_800_000));
}

#[test]
fn no_limit_may_be_zero() {
    let base = RouterConfig::default();
    let zeros = [
        RouterConfig {
            path_table_max: 0,
            ..base
        },
        RouterConfig {
            known_identities_max: 0,
            ..base
        },
        RouterConfig {
            announce_cache_max: 0,
            ..base
        },
        RouterConfig {
            path_expiry: Millis(0),
            ..base
        },
    ];
    for config in zeros {
        assert_eq!(config.validate(), Err(ConfigError::Zero), "{config:?}");
    }
}

#[test]
fn no_limit_may_exceed_its_hard_cap() {
    let base = RouterConfig::default();
    let raised = [
        RouterConfig {
            path_table_max: limits::PATH_TABLE_MAX + 1,
            ..base
        },
        RouterConfig {
            known_identities_max: limits::KNOWN_IDENTITIES_MAX + 1,
            ..base
        },
        RouterConfig {
            announce_cache_max: limits::ANNOUNCE_CACHE_MAX + 1,
            ..base
        },
    ];
    for config in raised {
        assert_eq!(
            config.validate(),
            Err(ConfigError::AboveHardCap),
            "{config:?}"
        );
    }
    let at_caps = RouterConfig {
        path_table_max: limits::PATH_TABLE_MAX,
        known_identities_max: limits::KNOWN_IDENTITIES_MAX,
        announce_cache_max: limits::ANNOUNCE_CACHE_MAX,
        path_expiry: Millis(1),
    };
    assert_eq!(at_caps.validate(), Ok(()));
}

#[test]
fn config_errors_have_messages() {
    assert!(ConfigError::Zero.to_string().contains("zero"));
    assert!(ConfigError::AboveHardCap.to_string().contains("hard cap"));
}
