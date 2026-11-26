//! Rebroadcasting announces (spec §8, decision register D21): a transport node
//! relays each fresh announce on its open interfaces, within a share of each
//! interface's bitrate, through bounded first-in, first-out queues (RES-1).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{
    AdmissionConfig, AnnounceOutcome, ConfigError, DEFAULT_RELAY_MAX_AGE, MAX_RELAY_MAX_AGE,
    Medium, Millis, Rate, Router, RouterConfig,
};
use kouneli_types::{Destination, InterfaceId, limits};
use kouneli_wire::{
    Announce, CONTEXT_PATH_RESPONSE, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce,
    sign_announce,
};

const ME: [u8; 16] = [9; 16];
const A: InterfaceId = InterfaceId::new(1);
const B: InterfaceId = InterfaceId::new(2);
const PLAIN: InterfaceId = InterfaceId::new(3);
const C: InterfaceId = InterfaceId::new(3);
const FAST: u64 = 1_000_000;
/// Long enough for a fast interface's empty budget to cover any burst.
const LATER: Millis = Millis(10_000);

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

fn relayed_destination(bytes: &[u8]) -> Destination {
    verified(bytes).destination()
}

fn transport_router(config: RouterConfig, medium: Medium) -> Router {
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        ..config
    })
    .unwrap();
    for id in [A, B, C] {
        assert!(router.open_interface(id, FAST, medium, Millis(0)));
    }
    router
}

fn announce(router: &mut Router, hops: u8, on: InterfaceId) -> Vec<u8> {
    let bytes = announce_bytes(&IdentityKeys::generate().unwrap(), 1, hops);
    router.on_announce(&verified(&bytes), on, Millis(0));
    bytes
}

#[test]
fn a_node_without_a_transport_id_relays_nothing() {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    router.open_interface(A, FAST, Medium::PointToPoint, Millis(0));
    router.open_interface(B, FAST, Medium::PointToPoint, Millis(0));
    announce(&mut router, 1, A);
    assert_eq!(router.queued_announces(B), 0);
    assert_eq!(router.next_announce(B, LATER), None);
}

#[test]
fn point_to_point_relays_go_everywhere_but_back() {
    let mut router = transport_router(RouterConfig::default(), Medium::PointToPoint);
    let bytes = announce(&mut router, 3, A);
    assert_eq!(
        (
            router.queued_announces(A),
            router.queued_announces(B),
            router.queued_announces(C)
        ),
        (0, 1, 1)
    );
    let relayed = router.next_announce(B, LATER).unwrap();
    let copy = verified(&relayed);
    assert_eq!(copy.hops(), 4);
    assert_eq!(copy.transport_id(), Some(ME));
    assert_eq!(copy.destination(), relayed_destination(&bytes));
    assert_eq!(router.next_announce(B, LATER), None);
    assert_eq!(router.queued_announces(InterfaceId::new(7)), 0);
}

#[test]
fn shared_medium_relays_go_back_out_on_the_arrival_interface() {
    // One LoRa radio: the only way to reach the next hop is the same radio.
    let mut router = transport_router(RouterConfig::default(), Medium::Shared);
    announce(&mut router, 3, A);
    assert_eq!(router.queued_announces(A), 1);
    assert_eq!(verified(&router.next_announce(A, LATER).unwrap()).hops(), 4);
}

#[test]
fn only_fresh_admitted_announces_are_relayed() {
    let mut router = transport_router(
        RouterConfig {
            admission: AdmissionConfig {
                announces_per_identity: Rate {
                    count: 1,
                    per: Millis(60_000),
                    burst: 2,
                },
                ..AdmissionConfig::default()
            },
            ..RouterConfig::default()
        },
        Medium::PointToPoint,
    );
    let keys = IdentityKeys::generate().unwrap();
    router.on_announce(&verified(&announce_bytes(&keys, 1, 3)), A, Millis(0));
    // Kept where encryption is refused: neither relayed nor charged (D83).
    assert!(router.set_encryption_allowed(PLAIN, false));
    let kept = router.on_announce(&verified(&announce_bytes(&keys, 5, 1)), PLAIN, Millis(1));
    assert_eq!(kept, AnnounceOutcome::Kept);
    let cases = [
        (announce_bytes(&keys, 1, 3), AnnounceOutcome::Duplicate),
        (announce_bytes(&keys, 1, 2), AnnounceOutcome::Shortened),
        // Newer, so it replaces the path whatever its hops (D83).
        (announce_bytes(&keys, 2, 9), AnnounceOutcome::Replaced),
        (announce_bytes(&keys, 3, 2), AnnounceOutcome::RateLimited),
    ];
    for (bytes, expected) in &cases {
        assert_eq!(
            router.on_announce(&verified(bytes), A, Millis(1)),
            *expected
        );
    }
    // The Replaced announce took the destination's queued place.
    assert_eq!(router.queued_announces(B), 1);
    let relayed = router.next_announce(B, LATER).unwrap();
    assert_eq!(verified(&relayed).random_hash(), [2; 10]);
}

#[test]
fn relays_stop_at_the_hop_limit() {
    let mut router = transport_router(RouterConfig::default(), Medium::PointToPoint);
    announce(&mut router, limits::MAX_HOPS - 1, A);
    assert_eq!(router.queued_announces(B), 1);
    assert_eq!(
        verified(&router.next_announce(B, LATER).unwrap()).hops(),
        limits::MAX_HOPS
    );
    announce(&mut router, limits::MAX_HOPS, A);
    assert_eq!(router.queued_announces(B), 0);
}

#[test]
fn a_slow_link_starts_empty_and_earns_its_share() {
    // 1,200 bit/s at 2%: 3 bytes a second. A relayed minimal announce is
    // 35 + 148 = 183 bytes, so the first goes out after 61 seconds.
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        ..RouterConfig::default()
    })
    .unwrap();
    router.open_interface(A, FAST, Medium::PointToPoint, Millis(0));
    router.open_interface(B, 1_200, Medium::Shared, Millis(0));
    announce(&mut router, 1, A);
    assert_eq!(router.next_announce(B, Millis(60_900)), None);
    assert_eq!(router.next_announce(B, Millis(61_000)).unwrap().len(), 183);
    // Reopening keeps the (now empty) budget rather than granting a burst.
    announce(&mut router, 1, A);
    assert!(router.open_interface(B, 1_200, Medium::Shared, Millis(61_000)));
    assert_eq!(router.next_announce(B, Millis(61_000)), None);
}

#[test]
fn reopening_updates_the_rate() {
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        ..RouterConfig::default()
    })
    .unwrap();
    router.open_interface(A, FAST, Medium::PointToPoint, Millis(0));
    router.open_interface(B, 1_200, Medium::Shared, Millis(0));
    assert!(router.open_interface(B, FAST, Medium::Shared, Millis(0)));
    announce(&mut router, 1, A);
    // At 1 Mbit/s, 183 bytes take well under a second.
    assert!(router.next_announce(B, Millis(1_000)).is_some());
}

#[test]
fn queued_relays_go_out_oldest_first_whatever_their_hops() {
    let mut router = transport_router(RouterConfig::default(), Medium::PointToPoint);
    for hops in [7, 2, 5] {
        announce(&mut router, hops, A);
    }
    let order: Vec<u8> = (0..3)
        .map(|_| verified(&router.next_announce(B, LATER).unwrap()).hops())
        .collect();
    assert_eq!(order, [8, 3, 6]);
}

#[test]
fn res_1_a_full_queue_keeps_its_relays_against_a_low_hop_flood() {
    let mut router = transport_router(
        RouterConfig {
            announce_queue_max: 3,
            ..RouterConfig::default()
        },
        Medium::PointToPoint,
    );
    let honest: Vec<Destination> = (0..3)
        .map(|_| relayed_destination(&announce(&mut router, 6, A)))
        .collect();
    // Unsigned hops: claiming zero must not jump or evict the queue.
    for _ in 0..10 {
        announce(&mut router, 0, A);
        assert_eq!(router.queued_announces(B), 3);
    }
    let sent: Vec<Destination> = (0..3)
        .map(|_| relayed_destination(&router.next_announce(B, LATER).unwrap()))
        .collect();
    assert_eq!(sent, honest);
}

#[test]
fn stale_relays_are_dropped_not_sent_late() {
    let mut router = transport_router(RouterConfig::default(), Medium::PointToPoint);
    announce(&mut router, 1, A);
    let stale = Millis(DEFAULT_RELAY_MAX_AGE.0);
    assert_eq!(router.next_announce(B, stale), None);
    assert_eq!(router.queued_announces(B), 0);
    announce(&mut router, 1, A);
    assert!(
        router
            .next_announce(B, Millis(DEFAULT_RELAY_MAX_AGE.0 - 1))
            .is_some()
    );
}

#[test]
fn removing_an_interface_drops_its_queue() {
    let mut router = transport_router(RouterConfig::default(), Medium::PointToPoint);
    announce(&mut router, 1, A);
    router.remove_interface(B);
    assert_eq!(router.queued_announces(B), 0);
    assert_eq!(router.next_announce(B, LATER), None);
    assert_eq!(router.queued_announces(C), 1);
}

#[test]
fn res_1_interfaces_open_only_up_to_the_limit() {
    let mut router = Router::new(RouterConfig {
        admission: AdmissionConfig {
            max_interfaces: 2,
            ..AdmissionConfig::default()
        },
        ..RouterConfig::default()
    })
    .unwrap();
    let open = |router: &mut Router, id| router.open_interface(id, FAST, Medium::Shared, Millis(0));
    assert!(open(&mut router, A));
    assert!(open(&mut router, B));
    assert!(!open(&mut router, C));
    assert!(router.open_interface(A, 9_600, Medium::Shared, Millis(0)));
    router.remove_interface(A);
    assert!(open(&mut router, C));
}

#[test]
fn a_link_too_slow_for_a_byte_per_period_cannot_open() {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    assert!(!router.open_interface(A, 0, Medium::Shared, Millis(0)));
    // At 1 ppm, 999 bit/s comes to under a byte per 8,000 seconds.
    let mut thin = Router::new(RouterConfig {
        announce_share_ppm: 1,
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(!thin.open_interface(A, 999, Medium::Shared, Millis(0)));
    assert!(thin.open_interface(A, 1_000, Medium::Shared, Millis(0)));
}

#[test]
fn rebroadcast_limits_are_validated() {
    let base = RouterConfig::default();
    let share = |ppm| RouterConfig {
        announce_share_ppm: ppm,
        ..base
    };
    let queue = |max| RouterConfig {
        announce_queue_max: max,
        ..base
    };
    assert_eq!(share(0).validate(), Err(ConfigError::Zero));
    assert_eq!(
        share(limits::ANNOUNCE_BANDWIDTH_PPM + 1).validate(),
        Err(ConfigError::AboveHardCap)
    );
    assert_eq!(share(limits::ANNOUNCE_BANDWIDTH_PPM).validate(), Ok(()));
    assert_eq!(queue(0).validate(), Err(ConfigError::Zero));
    assert_eq!(
        queue(limits::ANNOUNCE_QUEUE_MAX + 1).validate(),
        Err(ConfigError::AboveHardCap)
    );
    assert_eq!(queue(limits::ANNOUNCE_QUEUE_MAX).validate(), Ok(()));
}

#[test]
fn the_relay_age_is_validated() {
    let base = RouterConfig::default();
    let age = |ms| RouterConfig {
        announce_relay_max_age: Millis(ms),
        ..base
    };
    assert_eq!(age(0).validate(), Err(ConfigError::Zero));
    assert_eq!(
        age(MAX_RELAY_MAX_AGE.0 + 1).validate(),
        Err(ConfigError::AboveHardCap)
    );
    assert_eq!(age(MAX_RELAY_MAX_AGE.0).validate(), Ok(()));
}

#[test]
fn rebroadcast_defaults_match_the_decision_register() {
    let base = RouterConfig::default();
    assert_eq!(base.announce_share_ppm, 20_000);
    assert_eq!(base.announce_queue_max, 64);
    assert_eq!(base.announce_relay_max_age, Millis(600_000));
    assert_eq!(MAX_RELAY_MAX_AGE, Millis(3_600_000));
    assert_eq!(base.transport, None);
}

#[test]
fn a_path_response_gives_a_path_but_is_not_relayed() {
    // It answers one requester, so passing it on to everyone would only
    // spend bandwidth (decision register D44).
    let mut router = transport_router(RouterConfig::default(), Medium::PointToPoint);
    let bytes = announce_bytes(&IdentityKeys::generate().unwrap(), 1, 2);
    let packet = Packet::parse(&bytes, limits::MTU).unwrap();
    let response = Packet {
        context: CONTEXT_PATH_RESPONSE,
        ..packet
    }
    .encode(limits::MTU)
    .unwrap();
    assert_eq!(
        router.on_announce(&verified(&response), A, Millis(0)),
        AnnounceOutcome::New
    );
    assert!(
        router
            .path(&relayed_destination(&response), Millis(0))
            .is_some()
    );
    assert_eq!(
        (router.queued_announces(B), router.queued_announces(C)),
        (0, 0)
    );
}

#[test]
fn switching_relaying_off_drops_what_is_queued_and_relays_nothing_more() {
    let mut router = transport_router(RouterConfig::default(), Medium::PointToPoint);
    announce(&mut router, 1, A);
    assert_eq!(router.queued_announces(B), 1);

    router.set_transport(None);
    assert_eq!(router.transport(), None);
    assert_eq!(
        (router.queued_announces(B), router.queued_announces(C)),
        (0, 0)
    );
    assert_eq!(router.next_announce(B, LATER), None);
    announce(&mut router, 1, A);
    assert_eq!(router.queued_announces(B), 0);

    router.set_transport(Some(ME));
    assert_eq!(router.transport(), Some(ME));
    announce(&mut router, 1, A);
    assert_eq!(router.queued_announces(B), 1);
}
