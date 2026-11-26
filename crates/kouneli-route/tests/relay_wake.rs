//! When a relayed announce can next go out (decision register D21, D39): a
//! driver sleeps until then rather than polling a slow interface's budget.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{DEFAULT_RELAY_MAX_AGE, Medium, Millis, Router, RouterConfig};
use kouneli_types::{InterfaceId, limits};
use kouneli_wire::{Announce, IdentityKeys, NameHash, Packet, Propagation, sign_announce};

const ME: [u8; 16] = [9; 16];
const A: InterfaceId = InterfaceId::new(1);
const B: InterfaceId = InterfaceId::new(2);

fn relay_one(router: &mut Router, on: InterfaceId, at: Millis) {
    let keys = IdentityKeys::generate().unwrap();
    let name = NameHash::of(&kouneli_types::Aspect::new("app.test").unwrap());
    let signed = sign_announce(&keys, &name, &[1; 10], None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = 1;
    packet.transport_id = Some([1; 16]);
    packet.flags.propagation = Propagation::Transport;
    let bytes = packet.encode(limits::MTU).unwrap();
    let packet = Packet::parse(&bytes, limits::MTU).unwrap();
    let announce = Announce::parse(&packet).unwrap().verify().unwrap();
    router.on_announce(&announce, on, at);
}

fn transport(bitrate_bps: u64, at: Millis) -> Router {
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(router.open_interface(A, 10_000_000, Medium::PointToPoint, at));
    assert!(router.open_interface(B, bitrate_bps, Medium::PointToPoint, at));
    router
}

#[test]
fn the_transport_id_is_reported() {
    assert_eq!(transport(1_200, Millis(0)).transport(), Some(ME));
    let end = Router::new(RouterConfig::default()).unwrap();
    assert_eq!(end.transport(), None);
}

#[test]
fn nothing_queued_means_no_relay_is_due() {
    let router = transport(1_200, Millis(0));
    assert_eq!(router.next_relay_due(Millis(0)), None);
}

#[test]
fn a_relay_is_due_exactly_when_its_budget_covers_it() {
    // 300 and 1,000 bit/s earn fractions of a thousandth each ms, so the
    // bucket carries a remainder between refills.
    for bitrate in [300, 1_000, 1_200, 9_600, 115_200, 1_000_000, 10_000_000] {
        for start in [0, 1, 7_777] {
            let mut router = transport(bitrate, Millis(start));
            relay_one(&mut router, A, Millis(start));
            let due = router.next_relay_due(Millis(start)).unwrap();
            assert!(due.0 > start, "{bitrate} bit/s: an empty budget waits");
            let early = Millis(due.0.checked_sub(1).unwrap());
            assert_eq!(router.next_announce(B, early), None, "{bitrate} bit/s");
            // Refilled at `early`, with whatever it carries, it is due as before.
            assert_eq!(router.next_relay_due(early), Some(due), "{bitrate} bit/s");
            assert!(router.next_announce(B, due).is_some(), "{bitrate} bit/s");
            assert_eq!(router.next_relay_due(due), None, "nothing left");
        }
    }
}

#[test]
fn a_relay_already_due_is_not_reported_again() {
    let mut router = transport(1_200, Millis(0));
    relay_one(&mut router, A, Millis(0));
    let due = router.next_relay_due(Millis(0)).unwrap();
    // A driver whose interface was full at `due` waits for room instead.
    assert_eq!(router.next_relay_due(due), None);
    assert_eq!(router.next_relay_due(Millis(due.0.saturating_add(1))), None);
    assert_eq!(
        router.next_relay_due(Millis(due.0.checked_sub(1).unwrap())),
        Some(due)
    );
}

#[test]
fn the_earliest_interface_is_due_first() {
    let mut router = transport(1_200, Millis(0));
    assert!(router.open_interface(InterfaceId::new(3), 9_600, Medium::PointToPoint, Millis(0)));
    relay_one(&mut router, A, Millis(0));
    let due = router.next_relay_due(Millis(0)).unwrap();
    assert!(router.next_announce(InterfaceId::new(3), due).is_some());
    assert_eq!(router.next_announce(B, due), None, "the slower link waits");
    assert!(router.next_relay_due(due).is_some());
}

#[test]
fn a_relay_that_will_go_stale_first_is_due_when_it_does() {
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        announce_relay_max_age: Millis(1_000),
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(router.open_interface(A, 10_000_000, Medium::PointToPoint, Millis(0)));
    assert!(router.open_interface(B, 1_200, Medium::PointToPoint, Millis(0)));
    relay_one(&mut router, A, Millis(0));
    assert_eq!(router.next_relay_due(Millis(0)), Some(Millis(1_000)));
    assert_eq!(router.next_announce(B, Millis(1_000)), None);
    assert_eq!(router.queued_announces(B), 0, "dropped, not sent late");
    assert_eq!(router.next_relay_due(Millis(1_000)), None);
}

#[test]
fn a_relay_covered_before_it_goes_stale_is_due_when_covered() {
    let mut router = transport(1_200, Millis(0));
    relay_one(&mut router, A, Millis(0));
    let due = router.next_relay_due(Millis(0)).unwrap();
    assert!(due < DEFAULT_RELAY_MAX_AGE);
}

#[test]
fn a_relay_is_covered_from_the_moment_its_budget_allows_it() {
    let mut router = transport(1_200, Millis(0));
    assert!(!router.relay_covered(Millis(u64::MAX)), "nothing queued");
    relay_one(&mut router, A, Millis(0));
    let due = router.next_relay_due(Millis(0)).unwrap();
    assert!(!router.relay_covered(Millis(due.0.checked_sub(1).unwrap())));
    assert!(router.relay_covered(due));
}

#[test]
fn stale_relays_are_dropped_on_every_interface() {
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        announce_relay_max_age: Millis(1_000),
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(router.open_interface(A, 10_000_000, Medium::PointToPoint, Millis(0)));
    assert!(router.open_interface(B, 1_200, Medium::PointToPoint, Millis(0)));
    relay_one(&mut router, A, Millis(0));
    router.drop_stale_relays(Millis(999));
    assert_eq!(router.queued_announces(B), 1, "not stale yet");
    router.drop_stale_relays(Millis(1_000));
    assert_eq!(router.queued_announces(B), 0);
}
