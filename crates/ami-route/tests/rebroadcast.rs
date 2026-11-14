//! Rebroadcasting announces (spec §8): a transport node relays each fresh
//! announce on its other interfaces, within a capped share of each
//! interface's bandwidth, through bounded queues (invariant RES-1).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_route::{AnnounceOutcome, ConfigError, Millis, Router, RouterConfig};
use ami_types::{InterfaceId, limits};
use ami_wire::{
    Announce, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce, sign_announce,
};

const ME: [u8; 16] = [9; 16];
const A: InterfaceId = InterfaceId::new(1);
const B: InterfaceId = InterfaceId::new(2);
const C: InterfaceId = InterfaceId::new(3);
const FAST: u64 = 1_000_000;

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

fn transport_router(config: RouterConfig) -> Router {
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        ..config
    })
    .unwrap();
    for id in [A, B, C] {
        assert!(router.open_interface(id, FAST, Millis(0)));
    }
    router
}

#[test]
fn a_node_without_a_transport_id_relays_nothing() {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    router.open_interface(A, FAST, Millis(0));
    router.open_interface(B, FAST, Millis(0));
    let keys = IdentityKeys::generate().unwrap();
    router.on_announce(&verified(&announce_bytes(&keys, 1, 1)), A, Millis(0));
    assert_eq!(router.queued_announces(B), 0);
    assert_eq!(router.next_announce(B, Millis(0)), None);
}

#[test]
fn a_fresh_announce_goes_out_on_every_other_open_interface() {
    let mut router = transport_router(RouterConfig::default());
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, 3);
    router.on_announce(&verified(&bytes), A, Millis(0));
    assert_eq!(
        (
            router.queued_announces(A),
            router.queued_announces(B),
            router.queued_announces(C)
        ),
        (0, 1, 1)
    );
    let relayed = router.next_announce(B, Millis(0)).unwrap();
    let announce = verified(&relayed);
    assert_eq!(announce.hops(), 4);
    assert_eq!(announce.transport_id(), Some(ME));
    assert_eq!(announce.destination(), verified(&bytes).destination());
    assert_eq!(router.next_announce(B, Millis(0)), None);
    // An interface that was never opened gets nothing.
    assert_eq!(router.queued_announces(InterfaceId::new(7)), 0);
}

#[test]
fn only_fresh_announces_are_relayed() {
    let mut router = transport_router(RouterConfig::default());
    let keys = IdentityKeys::generate().unwrap();
    let first = announce_bytes(&keys, 1, 3);
    router.on_announce(&verified(&first), A, Millis(0));
    let cases = [
        (announce_bytes(&keys, 1, 3), AnnounceOutcome::Duplicate),
        (announce_bytes(&keys, 1, 2), AnnounceOutcome::Shortened),
        (announce_bytes(&keys, 2, 9), AnnounceOutcome::Kept),
    ];
    for (bytes, expected) in &cases {
        assert_eq!(
            router.on_announce(&verified(bytes), A, Millis(1)),
            *expected
        );
    }
    assert_eq!(router.queued_announces(B), 1);
    let replaced = announce_bytes(&keys, 3, 2);
    assert_eq!(
        router.on_announce(&verified(&replaced), A, Millis(2)),
        AnnounceOutcome::Replaced
    );
    assert_eq!(router.queued_announces(B), 2);
}

#[test]
fn an_announce_at_the_hop_limit_is_accepted_but_not_relayed() {
    let mut router = transport_router(RouterConfig::default());
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, limits::MAX_HOPS);
    assert_eq!(
        router.on_announce(&verified(&bytes), A, Millis(0)),
        AnnounceOutcome::New
    );
    assert_eq!(router.queued_announces(B), 0);
}

#[test]
fn relays_stay_within_the_announce_share_of_a_slow_link() {
    // 1,200 bit/s at 2%: 3 bytes a second, with a burst of one MTU. A relayed
    // minimal announce is 35 + 148 = 183 bytes.
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        ..RouterConfig::default()
    })
    .unwrap();
    router.open_interface(A, FAST, Millis(0));
    router.open_interface(B, 1_200, Millis(0));
    for _ in 0..4 {
        let keys = IdentityKeys::generate().unwrap();
        router.on_announce(&verified(&announce_bytes(&keys, 1, 1)), A, Millis(0));
    }
    let first = router.next_announce(B, Millis(0)).unwrap();
    assert_eq!(first.len(), 183);
    assert!(router.next_announce(B, Millis(0)).is_some());
    // 500 - 366 = 134 bytes left; 49 more take about 16.3 seconds.
    assert_eq!(router.next_announce(B, Millis(0)), None);
    assert_eq!(router.next_announce(B, Millis(16_000)), None);
    assert!(router.next_announce(B, Millis(16_400)).is_some());
    assert_eq!(router.queued_announces(B), 1);
}

#[test]
fn fewest_hops_go_first() {
    let mut router = transport_router(RouterConfig::default());
    for hops in [7, 2, 5] {
        let keys = IdentityKeys::generate().unwrap();
        router.on_announce(&verified(&announce_bytes(&keys, 1, hops)), A, Millis(0));
    }
    let order: Vec<u8> = (0..3)
        .map(|_| verified(&router.next_announce(B, Millis(0)).unwrap()).hops())
        .collect();
    assert_eq!(order, [3, 6, 8]);
}

#[test]
fn res_1_relay_queues_stay_within_their_limit_keeping_the_fewest_hops() {
    let mut router = transport_router(RouterConfig {
        announce_queue_max: 3,
        ..RouterConfig::default()
    });
    for hops in [9, 1, 8, 2, 7, 3] {
        let keys = IdentityKeys::generate().unwrap();
        router.on_announce(&verified(&announce_bytes(&keys, 1, hops)), A, Millis(0));
        assert!(router.queued_announces(B) <= 3);
    }
    let kept: Vec<u8> = (0..3)
        .map(|_| verified(&router.next_announce(B, Millis(0)).unwrap()).hops())
        .collect();
    assert_eq!(kept, [2, 3, 4]);
}

#[test]
fn removing_an_interface_drops_its_queue() {
    let mut router = transport_router(RouterConfig::default());
    let keys = IdentityKeys::generate().unwrap();
    router.on_announce(&verified(&announce_bytes(&keys, 1, 1)), A, Millis(0));
    router.remove_interface(B);
    assert_eq!(router.queued_announces(B), 0);
    assert_eq!(router.next_announce(B, Millis(0)), None);
    assert_eq!(router.queued_announces(C), 1);
}

#[test]
fn res_1_interfaces_open_only_up_to_the_limit() {
    let mut router = Router::new(RouterConfig {
        admission: ami_route::AdmissionConfig {
            max_interfaces: 2,
            ..ami_route::AdmissionConfig::default()
        },
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(router.open_interface(A, FAST, Millis(0)));
    assert!(router.open_interface(B, FAST, Millis(0)));
    assert!(!router.open_interface(C, FAST, Millis(0)));
    // Reopening an open interface just updates it.
    assert!(router.open_interface(A, 9_600, Millis(0)));
    router.remove_interface(A);
    assert!(router.open_interface(C, FAST, Millis(0)));
}

#[test]
fn a_zero_bitrate_interface_cannot_open() {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    assert!(!router.open_interface(A, 0, Millis(0)));
}

#[test]
fn rebroadcast_settings_are_validated() {
    let base = RouterConfig::default();
    let checks = [
        (
            RouterConfig {
                announce_share_ppm: 0,
                ..base
            },
            Err(ConfigError::Zero),
        ),
        (
            RouterConfig {
                announce_share_ppm: limits::ANNOUNCE_BANDWIDTH_PPM + 1,
                ..base
            },
            Err(ConfigError::AboveHardCap),
        ),
        (
            RouterConfig {
                announce_queue_max: 0,
                ..base
            },
            Err(ConfigError::Zero),
        ),
        (
            RouterConfig {
                announce_queue_max: limits::ANNOUNCE_QUEUE_MAX + 1,
                ..base
            },
            Err(ConfigError::AboveHardCap),
        ),
        (
            RouterConfig {
                announce_share_ppm: limits::ANNOUNCE_BANDWIDTH_PPM,
                announce_queue_max: limits::ANNOUNCE_QUEUE_MAX,
                ..base
            },
            Ok(()),
        ),
    ];
    for (config, expected) in checks {
        assert_eq!(config.validate(), expected, "{config:?}");
    }
    assert_eq!(base.announce_share_ppm, 20_000);
    assert_eq!(base.announce_queue_max, 64);
    assert_eq!(base.transport, None);
}
