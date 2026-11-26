//! What gets evicted when a table is full, and how limits are validated
//! (invariant RES-1, decision register D8).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{
    AnnounceOutcome, ConfigError, DEFAULT_PATH_EXPIRY, MAX_PATH_EXPIRY, Millis, Router,
    RouterConfig,
};
use kouneli_types::{Aspect, InterfaceId, limits};
use kouneli_wire::{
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
fn res_1_a_full_duplicate_cache_still_blocks_replaying_the_current_announce() {
    let mut router = Router::new(config(10, 10, 1)).unwrap();
    let a = IdentityKeys::generate().unwrap();
    let b = IdentityKeys::generate().unwrap();
    let first = announce_bytes(&a, 1, 2);
    router.on_announce(&verified(&first), IFACE, Millis(0));
    // B's announce pushes A's out of a one-entry cache.
    router.on_announce(&verified(&announce_bytes(&b, 1, 2)), IFACE, Millis(1));
    assert_eq!(router.seen_count(), 1);
    // The path remembers its own announce, so the replay is still caught.
    let before = router
        .path(&verified(&first).destination(), Millis(2))
        .copied();
    assert_eq!(
        router.on_announce(&verified(&first), IFACE, Millis(2)),
        AnnounceOutcome::Duplicate
    );
    assert_eq!(
        router
            .path(&verified(&first).destination(), Millis(2))
            .copied(),
        before
    );
}

#[test]
fn a_replay_never_revives_an_expired_path() {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, 2);
    let destination = verified(&bytes).destination();
    let expiry = DEFAULT_PATH_EXPIRY.0;
    router.on_announce(&verified(&bytes), IFACE, Millis(0));
    // Expired but still in the table.
    assert_eq!(
        router.on_announce(&verified(&bytes), IFACE, Millis(expiry)),
        AnnounceOutcome::Duplicate
    );
    assert!(router.path(&destination, Millis(expiry)).is_none());
    // Removed from the table, but still in the duplicate cache.
    router.expire(Millis(expiry));
    assert_eq!(
        router.on_announce(&verified(&bytes), IFACE, Millis(expiry + 1)),
        AnnounceOutcome::Duplicate
    );
    assert_eq!(router.path_count(), 0);
}

#[test]
fn a_kept_announce_leaves_the_path_unchanged() {
    // Kept only on an interface that refuses encryption (D74, D83).
    let mut router = Router::new(RouterConfig::default()).unwrap();
    assert!(router.set_encryption_allowed(InterfaceId::new(9), false));
    let keys = IdentityKeys::generate().unwrap();
    let near = announce_bytes(&keys, 1, 2);
    let far = announce_bytes(&keys, 2, 6);
    router.on_announce(&verified(&near), IFACE, Millis(0));
    let before = router
        .path(&verified(&near).destination(), Millis(5))
        .copied();
    assert_eq!(
        router.on_announce(&verified(&far), InterfaceId::new(9), Millis(5)),
        AnnounceOutcome::Kept
    );
    assert_eq!(
        router
            .path(&verified(&near).destination(), Millis(5))
            .copied(),
        before
    );
}

#[test]
fn res_1_refreshing_a_path_moves_it_in_the_eviction_order() {
    let mut router = Router::new(config(2, 10, 10)).unwrap();
    let keys: Vec<IdentityKeys> = (0..3).map(|_| IdentityKeys::generate().unwrap()).collect();
    let a = announce_bytes(&keys[0], 1, 3);
    let b = announce_bytes(&keys[1], 1, 3);
    router.on_announce(&verified(&a), IFACE, Millis(0));
    router.on_announce(&verified(&b), IFACE, Millis(1));
    // A fresh announce for A at equal hops renews it past B.
    let a_again = announce_bytes(&keys[0], 2, 3);
    router.on_announce(&verified(&a_again), IFACE, Millis(2));
    router.on_announce(&verified(&announce_bytes(&keys[2], 1, 3)), IFACE, Millis(3));
    assert!(
        router
            .path(&verified(&a).destination(), Millis(3))
            .is_some()
    );
    assert!(
        router
            .path(&verified(&b).destination(), Millis(3))
            .is_none()
    );
    assert_eq!(router.path_count(), 2);
}

#[test]
fn the_path_expiry_has_a_hard_cap() {
    let base = RouterConfig::default();
    let longest = RouterConfig {
        path_expiry: MAX_PATH_EXPIRY,
        ..base
    };
    assert_eq!(longest.validate(), Ok(()));
    let longer = RouterConfig {
        path_expiry: Millis(MAX_PATH_EXPIRY.0 + 1),
        ..base
    };
    assert_eq!(longer.validate(), Err(ConfigError::AboveHardCap));
    assert_eq!(MAX_PATH_EXPIRY, Millis(2_592_000_000));
}

#[test]
fn debug_output_shows_counts_not_contents() {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    let keys = IdentityKeys::generate().unwrap();
    router.on_announce(&verified(&announce_bytes(&keys, 1, 1)), IFACE, Millis(0));
    let text = format!("{router:?}");
    assert!(text.contains("paths: 1"), "{text}");
    assert!(!text.contains("IdentityPublic"), "{text}");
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
        ..RouterConfig::default()
    };
    assert_eq!(at_caps.validate(), Ok(()));
}

#[test]
fn config_errors_have_messages() {
    assert!(ConfigError::Zero.to_string().contains("zero"));
    assert!(ConfigError::AboveHardCap.to_string().contains("hard cap"));
}
