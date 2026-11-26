//! Routing state from announces (spec §8): the path table, known identities
//! and duplicate suppression. Invariants ROUTE-1 (state half) and RES-1.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{AnnounceOutcome, ConfigError, Millis, Router, RouterConfig};
use kouneli_types::{Aspect, Destination, InterfaceId, limits};
use kouneli_wire::{
    Announce, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce, sign_announce,
};

const IFACE: InterfaceId = InterfaceId::new(1);
const HOUR: u64 = 3_600_000;

fn name() -> NameHash {
    NameHash::of(&Aspect::new("app.test").unwrap())
}

/// Wire bytes of a signed announce for `keys`, as received after `hops` hops,
/// relayed by `via` if given.
fn announce_bytes(keys: &IdentityKeys, random: u8, hops: u8, via: Option<u8>) -> Vec<u8> {
    announce_with(keys, [random; 10], hops, via)
}

/// As [`announce_bytes`], with this random hash, whose last 5 bytes are the
/// emission time.
fn announce_with(keys: &IdentityKeys, random: [u8; 10], hops: u8, via: Option<u8>) -> Vec<u8> {
    let signed = sign_announce(keys, &name(), &random, None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = hops;
    if let Some(id) = via {
        packet.transport_id = Some([id; 16]);
        packet.flags.propagation = Propagation::Transport;
    }
    packet.encode(limits::MTU).unwrap()
}

fn verified(bytes: &[u8]) -> VerifiedAnnounce<'_> {
    let packet = Packet::parse(bytes, limits::MTU).unwrap();
    Announce::parse(&packet).unwrap().verify().unwrap()
}

fn router() -> Router {
    Router::new(RouterConfig::default()).unwrap()
}

fn small(paths: usize, identities: usize, seen: usize) -> Router {
    Router::new(RouterConfig {
        path_table_max: paths,
        known_identities_max: identities,
        announce_cache_max: seen,
        ..RouterConfig::default()
    })
    .unwrap()
}

#[test]
fn route_1_a_verified_announce_creates_a_path_and_a_known_identity() {
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, 2, Some(7));
    let announce = verified(&bytes);
    let mut router = router();
    assert_eq!(
        router.on_announce(&announce, IFACE, Millis(0)),
        AnnounceOutcome::New
    );
    let path = router.path(&announce.destination(), Millis(0)).unwrap();
    assert_eq!(path.hops(), 2);
    assert_eq!(path.next_hop(), Some([7; 16]));
    assert_eq!(path.interface(), IFACE);
    assert_eq!(
        router.identity(&announce.destination()),
        Some(keys.public())
    );
}

/// What a node does with received bytes: parse, verify, and only then route.
fn receive(router: &mut Router, bytes: &[u8], now: Millis) -> Option<AnnounceOutcome> {
    let packet = Packet::parse(bytes, limits::MTU).ok()?;
    let announce = Announce::parse(&packet).ok()?.verify().ok()?;
    Some(router.on_announce(&announce, IFACE, now))
}

#[test]
fn route_1_announces_that_fail_verification_never_change_the_router() {
    let keys = IdentityKeys::generate().unwrap();
    let good = announce_bytes(&keys, 1, 0, None);
    let mut router = router();
    for offset in [2, 19, 19 + 64, 19 + 74, good.len() - 1] {
        let mut forged = good.clone();
        forged[offset] ^= 1; // destination, keys, name hash, random hash, signature
        assert_eq!(receive(&mut router, &forged, Millis(0)), None, "{offset}");
    }
    assert_eq!(
        (
            router.path_count(),
            router.identity_count(),
            router.seen_count()
        ),
        (0, 0, 0)
    );
    assert_eq!(
        receive(&mut router, &good, Millis(0)),
        Some(AnnounceOutcome::New)
    );
    assert_eq!(router.path_count(), 1);
}

#[test]
fn a_duplicate_announce_changes_nothing() {
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, 3, None);
    let mut router = router();
    router.on_announce(&verified(&bytes), IFACE, Millis(0));
    let before = router
        .path(&verified(&bytes).destination(), Millis(0))
        .copied();
    assert_eq!(
        router.on_announce(&verified(&bytes), InterfaceId::new(2), Millis(HOUR)),
        AnnounceOutcome::Duplicate
    );
    let after = router
        .path(&verified(&bytes).destination(), Millis(HOUR))
        .copied();
    assert_eq!(before, after);
}

#[test]
fn a_shorter_copy_moves_the_route_but_keeps_the_expiry() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let far = announce_bytes(&keys, 1, 5, Some(1));
    let near = announce_bytes(&keys, 1, 2, Some(2));
    router.on_announce(&verified(&far), IFACE, Millis(0));
    assert_eq!(
        router.on_announce(&verified(&near), InterfaceId::new(2), Millis(HOUR)),
        AnnounceOutcome::Shortened
    );
    let path = router
        .path(&verified(&near).destination(), Millis(HOUR))
        .unwrap();
    assert_eq!((path.hops(), path.next_hop()), (2, Some([2; 16])));
    assert_eq!(path.interface(), InterfaceId::new(2));
    assert_eq!(
        path.expires(),
        Millis(RouterConfig::default().path_expiry.0)
    );
}

#[test]
fn a_new_announce_over_fewer_hops_replaces_the_path() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let far = announce_bytes(&keys, 1, 5, Some(1));
    let near = announce_bytes(&keys, 2, 2, Some(2));
    router.on_announce(&verified(&far), IFACE, Millis(0));
    assert_eq!(
        router.on_announce(&verified(&near), IFACE, Millis(HOUR)),
        AnnounceOutcome::Replaced
    );
    let path = router
        .path(&verified(&near).destination(), Millis(HOUR))
        .unwrap();
    assert_eq!(path.hops(), 2);
    assert_eq!(
        path.expires(),
        Millis(HOUR + RouterConfig::default().path_expiry.0)
    );
}

#[test]
fn a_newer_announce_over_more_hops_replaces_a_live_path() {
    // A destination that moved is heard over more hops (D83).
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let expiry = RouterConfig::default().path_expiry.0;
    let near = announce_bytes(&keys, 2, 2, Some(1));
    let far = announce_bytes(&keys, 3, 5, Some(2));
    let destination = verified(&near).destination();
    router.on_announce(&verified(&near), IFACE, Millis(0));
    assert_eq!(
        router.on_announce(&verified(&far), IFACE, Millis(1)),
        AnnounceOutcome::Replaced
    );
    let path = *router.path(&destination, Millis(1)).unwrap();
    assert_eq!((path.hops(), path.expires()), (5, Millis(1 + expiry)));
    // A copy of the newer announce over fewer hops, arriving after it,
    // shortens the path; one made earlier still can't take it (ROUTE-2).
    let shorter = announce_bytes(&keys, 3, 3, Some(3));
    assert_eq!(
        router.on_announce(&verified(&shorter), IFACE, Millis(2)),
        AnnounceOutcome::Shortened
    );
    let older = announce_bytes(&keys, 1, 0, None);
    let older_far = announce_with(&keys, [1, 0, 0, 0, 0, 0, 0, 0, 0, 1], 9, Some(4));
    let expired_far = announce_with(&keys, [1, 0, 0, 0, 0, 0, 0, 0, 0, 2], 9, Some(4));
    for (bytes, at) in [(&older, 3), (&older_far, 3), (&expired_far, 2 + expiry)] {
        // Fewer hops or more, live or expired but not yet removed.
        let outcome = router.on_announce(&verified(bytes), IFACE, Millis(at));
        assert_eq!(outcome, AnnounceOutcome::Stale);
    }
    assert_eq!(router.path(&destination, Millis(3)).unwrap().hops(), 3);
}

#[test]
fn a_new_announce_at_equal_hops_refreshes_the_path() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let first = announce_bytes(&keys, 1, 3, Some(1));
    let second = announce_bytes(&keys, 2, 3, Some(2));
    router.on_announce(&verified(&first), IFACE, Millis(0));
    assert_eq!(
        router.on_announce(&verified(&second), IFACE, Millis(HOUR)),
        AnnounceOutcome::Replaced
    );
    let path = router
        .path(&verified(&second).destination(), Millis(HOUR))
        .unwrap();
    assert_eq!(path.next_hop(), Some([2; 16]));
    assert_eq!(
        path.expires(),
        Millis(HOUR + RouterConfig::default().path_expiry.0)
    );
}

#[test]
fn route_2_an_announce_no_later_than_the_current_path_never_replaces_it() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let expiry = RouterConfig::default().path_expiry.0;
    let current = announce_bytes(&keys, 5, 3, Some(1));
    router.on_announce(&verified(&current), IFACE, Millis(0));
    let same_time = announce_with(&keys, [7, 7, 7, 7, 7, 5, 5, 5, 5, 5], 1, Some(2));
    let earlier = announce_bytes(&keys, 4, 1, Some(2));
    let earlier_still = announce_bytes(&keys, 3, 1, Some(2));
    // Fewer hops don't help, nor does the path having expired.
    for (bytes, now) in [
        (&same_time, Millis(1)),
        (&earlier, Millis(1)),
        (&earlier_still, Millis(expiry)),
    ] {
        assert_eq!(
            router.on_announce(&verified(bytes), IFACE, now),
            AnnounceOutcome::Stale
        );
    }
    let destination = verified(&current).destination();
    let path = router.path(&destination, Millis(1)).unwrap();
    assert_eq!((path.hops(), path.next_hop()), (3, Some([1; 16])));
    // A later one replaces it as usual.
    let later = announce_bytes(&keys, 6, 3, Some(3));
    assert_eq!(
        router.on_announce(&verified(&later), IFACE, Millis(2)),
        AnnounceOutcome::Replaced
    );
}

#[test]
fn route_2_an_older_announce_already_seen_never_moves_the_path() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let older = announce_bytes(&keys, 4, 3, Some(1));
    let current = announce_bytes(&keys, 5, 3, Some(2));
    router.on_announce(&verified(&older), IFACE, Millis(0));
    router.on_announce(&verified(&current), IFACE, Millis(1));
    // A retried or replayed copy of the older one, over fewer hops through
    // anyone, is a duplicate: only the current announce's copies shorten.
    let replayed = announce_bytes(&keys, 4, 0, Some(9));
    assert_eq!(
        router.on_announce(&verified(&replayed), IFACE, Millis(2)),
        AnnounceOutcome::Duplicate
    );
    let path = router
        .path(&verified(&current).destination(), Millis(2))
        .unwrap();
    assert_eq!((path.hops(), path.next_hop()), (3, Some([2; 16])));
}

#[test]
fn announces_past_the_hop_limit_are_ignored() {
    // Spec §8: paths of at most 128 hops.
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let past = announce_bytes(&keys, 1, limits::MAX_HOPS + 1, Some(1));
    assert_eq!(
        router.on_announce(&verified(&past), IFACE, Millis(0)),
        AnnounceOutcome::TooManyHops
    );
    assert_eq!((router.path_count(), router.identity_count()), (0, 0));
    let at_limit = announce_bytes(&keys, 2, limits::MAX_HOPS, Some(1));
    assert_eq!(
        router.on_announce(&verified(&at_limit), IFACE, Millis(0)),
        AnnounceOutcome::New
    );
}

#[test]
fn expired_paths_are_hidden_then_removed() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let expiry = RouterConfig::default().path_expiry.0;
    let bytes = announce_bytes(&keys, 1, 1, None);
    let destination = verified(&bytes).destination();
    router.on_announce(&verified(&bytes), IFACE, Millis(0));
    assert_eq!(router.path_count(), 1);
    assert!(router.path(&destination, Millis(expiry - 1)).is_some());
    assert!(router.path(&destination, Millis(expiry)).is_none());
    assert_eq!(router.expire(Millis(expiry - 1)), 0);
    assert_eq!(router.expire(Millis(expiry)), 1);
    assert_eq!(router.path_count(), 0);
}

#[test]
fn res_1_the_path_table_stays_within_its_limit_and_evicts_the_oldest() {
    let mut router = small(4, 100, 100);
    let mut destinations = Vec::new();
    for i in 0..10u64 {
        let keys = IdentityKeys::generate().unwrap();
        let bytes = announce_bytes(&keys, 1, 1, None);
        destinations.push(verified(&bytes).destination());
        router.on_announce(&verified(&bytes), IFACE, Millis(i * HOUR));
        assert!(router.path_count() <= 4);
    }
    let now = Millis(10 * HOUR);
    let kept: Vec<Destination> = destinations
        .iter()
        .copied()
        .filter(|d| router.path(d, now).is_some())
        .collect();
    assert_eq!(kept, destinations[6..]);
    assert_eq!(router.path_count(), 4);
}

#[test]
fn res_1_known_identities_and_seen_announces_stay_within_their_limits() {
    let mut router = small(100, 3, 5);
    for i in 0..12u64 {
        let keys = IdentityKeys::generate().unwrap();
        let bytes = announce_bytes(&keys, 1, 1, None);
        router.on_announce(&verified(&bytes), IFACE, Millis(i));
        assert!(router.identity_count() <= 3);
        assert!(router.seen_count() <= 5);
    }
    assert_eq!((router.identity_count(), router.seen_count()), (3, 5));
}

#[test]
fn res_1_random_announce_streams_never_exceed_any_limit() {
    let identities: Vec<IdentityKeys> =
        (0..12).map(|_| IdentityKeys::generate().unwrap()).collect();
    let mut router = small(5, 4, 6);
    let mut state: u64 = 0x5eed_0000_0000_0004;
    for step in 0..600u64 {
        state ^= state.wrapping_shl(13);
        state ^= state.wrapping_shr(7);
        state ^= state.wrapping_shl(17);
        let pick = usize::try_from(state.checked_rem(12).unwrap()).unwrap();
        let bytes = state.to_le_bytes();
        let hops = bytes[1].checked_rem(130).unwrap();
        let random = bytes[2].checked_rem(3).unwrap();
        let wire = announce_bytes(&identities[pick], random, hops, Some(bytes[3]));
        router.on_announce(&verified(&wire), IFACE, Millis(step * HOUR / 10));
        assert!(router.path_count() <= 5);
        assert!(router.identity_count() <= 4);
        assert!(router.seen_count() <= 6);
        if step % 50 == 0 {
            router.expire(Millis(step * HOUR / 10));
        }
    }
}

#[test]
fn configuration_may_lower_limits_but_never_raise_them() {
    let raised = RouterConfig {
        path_table_max: limits::PATH_TABLE_MAX + 1,
        ..RouterConfig::default()
    };
    assert_eq!(Router::new(raised).err(), Some(ConfigError::AboveHardCap));
    let zero = RouterConfig {
        announce_cache_max: 0,
        ..RouterConfig::default()
    };
    assert_eq!(Router::new(zero).err(), Some(ConfigError::Zero));
    assert!(Router::new(RouterConfig::default()).is_ok());
}
