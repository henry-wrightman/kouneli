//! Paths and interfaces that refuse encryption (spec §7, decision register
//! D65, D74): such an interface ranks below one that allows it, ahead of
//! hops. An announce there never takes a live path from an interface that
//! allows encryption, and a path there moves off it when the announce, or a
//! later one, arrives on one that does. ROUTE-2 still holds.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{AdmissionConfig, AnnounceOutcome, Millis, Router, RouterConfig};
use kouneli_types::{Aspect, Destination, InterfaceId, limits};
use kouneli_wire::{Announce, IdentityKeys, NameHash, Packet, VerifiedAnnounce, sign_announce};

/// An interface that allows encryption, and one that doesn't.
const OPEN: InterfaceId = InterfaceId::new(1);
const PLAIN: InterfaceId = InterfaceId::new(2);
const HOUR: u64 = 3_600_000;

/// Wire bytes of an announce for `keys` with emission time `emitted`, after
/// `hops` hops.
fn announce(keys: &IdentityKeys, emitted: u8, hops: u8) -> Vec<u8> {
    let name = NameHash::of(&Aspect::new("app.test").unwrap());
    let signed = sign_announce(keys, &name, &[emitted; 10], None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = hops;
    packet.encode(limits::MTU).unwrap()
}

fn verified(bytes: &[u8]) -> VerifiedAnnounce<'_> {
    let packet = Packet::parse(bytes, limits::MTU).unwrap();
    Announce::parse(&packet).unwrap().verify().unwrap()
}

/// A router where `PLAIN` refuses encryption.
fn router() -> Router {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    assert!(router.set_encryption_allowed(PLAIN, false));
    router
}

fn hear(router: &mut Router, bytes: &[u8], on: InterfaceId, now: Millis) -> AnnounceOutcome {
    router.on_announce(&verified(bytes), on, now)
}

fn route(router: &Router, bytes: &[u8], now: Millis) -> (InterfaceId, u8) {
    let destination: Destination = verified(bytes).destination();
    let path = router.path(&destination, now).unwrap();
    (path.interface(), path.hops())
}

#[test]
fn a_plain_interface_never_takes_a_live_path_from_one_that_allows_encryption() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let first = announce(&keys, 1, 3);
    assert_eq!(
        hear(&mut router, &first, OPEN, Millis(0)),
        AnnounceOutcome::New
    );
    let shorter_copy = announce(&keys, 1, 1);
    let outcome = hear(&mut router, &shorter_copy, PLAIN, Millis(0));
    assert_eq!(outcome, AnnounceOutcome::Duplicate);
    let later = announce(&keys, 2, 0);
    assert_eq!(
        hear(&mut router, &later, PLAIN, Millis(0)),
        AnnounceOutcome::Kept
    );
    assert_eq!(route(&router, &first, Millis(0)), (OPEN, 3));
}

#[test]
fn a_kept_announce_can_still_take_the_path_on_an_interface_that_allows_encryption() {
    // The moved destination's announce is heard first where encryption is
    // refused, then where it isn't (D83).
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    hear(&mut router, &announce(&keys, 1, 1), OPEN, Millis(0));
    let later = announce(&keys, 2, 4);
    let kept = hear(&mut router, &later, PLAIN, Millis(0));
    assert_eq!(kept, AnnounceOutcome::Kept);
    let taken = hear(&mut router, &later, OPEN, Millis(0));
    assert_eq!(taken, AnnounceOutcome::Replaced);
    assert_eq!(route(&router, &later, Millis(0)), (OPEN, 4));
}

#[test]
fn a_copy_of_the_announce_moves_the_path_off_a_plain_interface() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let first = announce(&keys, 1, 1);
    assert_eq!(
        hear(&mut router, &first, PLAIN, Millis(0)),
        AnnounceOutcome::New
    );
    let expires = router
        .path(&verified(&first).destination(), Millis(0))
        .unwrap()
        .expires();
    let longer_copy = announce(&keys, 1, 4);
    let outcome = hear(&mut router, &longer_copy, OPEN, Millis(10));
    assert_eq!(outcome, AnnounceOutcome::Shortened);
    assert_eq!(route(&router, &first, Millis(10)), (OPEN, 4));
    let path = router
        .path(&verified(&first).destination(), Millis(10))
        .unwrap();
    assert_eq!(path.expires(), expires, "a copy never refreshes the path");
}

#[test]
fn a_later_announce_moves_the_path_off_a_plain_interface_whatever_its_hops() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let first = announce(&keys, 1, 1);
    hear(&mut router, &first, PLAIN, Millis(0));
    let later = announce(&keys, 2, 6);
    assert_eq!(
        hear(&mut router, &later, OPEN, Millis(0)),
        AnnounceOutcome::Replaced
    );
    assert_eq!(route(&router, &first, Millis(0)), (OPEN, 6));
}

#[test]
fn route_2_an_older_announce_never_moves_the_path_off_a_plain_interface() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    let current = announce(&keys, 2, 1);
    hear(&mut router, &current, PLAIN, Millis(0));
    let older = announce(&keys, 1, 1);
    assert_eq!(
        hear(&mut router, &older, OPEN, Millis(0)),
        AnnounceOutcome::Stale
    );
    assert_eq!(route(&router, &current, Millis(0)), (PLAIN, 1));
}

#[test]
fn a_plain_interface_may_carry_a_path_once_the_better_one_expires() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    hear(&mut router, &announce(&keys, 1, 1), OPEN, Millis(0));
    let later = Millis(7 * 24 * HOUR);
    let fresh = announce(&keys, 2, 2);
    assert_eq!(
        hear(&mut router, &fresh, PLAIN, later),
        AnnounceOutcome::Replaced
    );
    assert_eq!(route(&router, &fresh, later), (PLAIN, 2));
}

#[test]
fn closing_an_interface_forgets_that_it_refused_encryption() {
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router();
    router.remove_interface(PLAIN);
    hear(&mut router, &announce(&keys, 1, 3), OPEN, Millis(0));
    let fewer = announce(&keys, 2, 1);
    assert_eq!(
        hear(&mut router, &fewer, PLAIN, Millis(0)),
        AnnounceOutcome::Replaced
    );
    assert!(
        router.set_encryption_allowed(PLAIN, true),
        "allowing again is fine"
    );
}

#[test]
fn res_1_marks_stay_within_the_interface_limit() {
    let admission = AdmissionConfig {
        max_interfaces: 2,
        ..AdmissionConfig::default()
    };
    let mut router = Router::new(RouterConfig {
        admission,
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(router.set_encryption_allowed(InterfaceId::new(1), false));
    assert!(router.set_encryption_allowed(InterfaceId::new(2), false));
    assert!(!router.set_encryption_allowed(InterfaceId::new(3), false));
    router.remove_interface(InterfaceId::new(1));
    assert!(router.set_encryption_allowed(InterfaceId::new(3), false));
}
