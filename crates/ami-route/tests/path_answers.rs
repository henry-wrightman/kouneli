//! A transport node answering path requests from its path table (spec §8,
//! decision register D45): with the relayed copy of the announce each path
//! came from, marked as a path response, within the interface's announce
//! budget.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_route::{Medium, Millis, Router, RouterConfig};
use ami_types::limits::{MAX_HOPS, MTU};
use ami_types::{Destination, InterfaceId};
use ami_wire::{
    Announce, CONTEXT_PATH_RESPONSE, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce,
    sign_announce,
};

const ME: [u8; 16] = [9; 16];
const A: InterfaceId = InterfaceId::new(1);
const B: InterfaceId = InterfaceId::new(2);
const FAST: u64 = 1_000_000;
/// Long enough for a fast interface's empty budget to cover any burst.
const LATER: Millis = Millis(10_000);

fn announce_bytes(keys: &IdentityKeys, random: u8, hops: u8, context: u8) -> Vec<u8> {
    let name = NameHash::of(&ami_types::Aspect::new("app.test").unwrap());
    let signed = sign_announce(keys, &name, &[random; 10], None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = hops;
    packet.transport_id = Some([1; 16]);
    packet.flags.propagation = Propagation::Transport;
    packet.context = context;
    packet.encode(MTU).unwrap()
}

fn verified(bytes: &[u8]) -> VerifiedAnnounce<'_> {
    let packet = Packet::parse(bytes, MTU).unwrap();
    Announce::parse(&packet).unwrap().verify().unwrap()
}

fn router(transport: bool, config: RouterConfig) -> Router {
    let mut router = Router::new(RouterConfig {
        transport: transport.then_some(ME),
        ..config
    })
    .unwrap();
    for id in [A, B] {
        assert!(router.open_interface(id, FAST, Medium::PointToPoint, Millis(0)));
    }
    router
}

/// Hears an announce on `A` at `now` and returns its destination.
fn hear(router: &mut Router, bytes: &[u8], now: Millis) -> Destination {
    let announce = verified(bytes);
    router.on_announce(&announce, A, now);
    announce.destination()
}

/// Empties `B`'s relay queue.
fn drain(router: &mut Router) {
    while router.next_announce(B, LATER).is_some() {}
}

#[test]
fn a_transport_node_answers_with_its_relayed_copy() {
    let mut router = router(true, RouterConfig::default());
    let bytes = announce_bytes(&IdentityKeys::generate().unwrap(), 1, 2, 0);
    let to = hear(&mut router, &bytes, Millis(0));
    drain(&mut router);
    assert!(router.can_answer_path_request(&to, B, Millis(0)));
    assert!(router.answer_path_request(&to, B, Millis(0)));
    assert_eq!(router.queued_announces(B), 1);
    let answer = router.next_announce(B, LATER).unwrap();
    let copy = verified(&answer);
    assert_eq!(copy.context(), CONTEXT_PATH_RESPONSE);
    assert_eq!(copy.hops(), 3);
    assert_eq!(copy.transport_id(), Some(ME));
    assert_eq!(copy.random_hash(), verified(&bytes).random_hash());
}

#[test]
fn a_relay_already_queued_answers_and_stays_a_relay() {
    let mut router = router(true, RouterConfig::default());
    let bytes = announce_bytes(&IdentityKeys::generate().unwrap(), 1, 2, 0);
    let to = hear(&mut router, &bytes, Millis(0));
    assert!(router.answer_path_request(&to, B, Millis(0)));
    assert_eq!(router.queued_announces(B), 1);
    let relayed = router.next_announce(B, LATER).unwrap();
    assert_eq!(verified(&relayed).context(), 0);
}

#[test]
fn no_answer_back_along_the_path_from_an_end_node_or_with_no_live_path() {
    let keys = IdentityKeys::generate().unwrap();
    let bytes = announce_bytes(&keys, 1, 2, 0);
    let mut relay = router(true, RouterConfig::default());
    let to = hear(&mut relay, &bytes, Millis(0));
    assert!(
        !relay.can_answer_path_request(&to, A, Millis(0)),
        "its own interface"
    );
    assert!(!relay.answer_path_request(&to, A, Millis(0)));
    let unknown = Destination::from_bytes([5; 16]);
    assert!(!relay.can_answer_path_request(&unknown, B, Millis(0)));
    assert!(!relay.answer_path_request(&unknown, B, Millis(0)));
    let expiry = RouterConfig::default().path_expiry;
    assert!(!relay.can_answer_path_request(&to, B, expiry), "expired");
    assert!(!relay.answer_path_request(&to, B, expiry));
    let mut end = router(false, RouterConfig::default());
    let to = hear(&mut end, &bytes, Millis(0));
    assert!(!end.can_answer_path_request(&to, B, Millis(0)));
    assert!(!end.answer_path_request(&to, B, Millis(0)));
    assert_eq!(end.answer_count(), 0);
}

#[test]
fn a_path_from_a_path_response_can_be_answered_too() {
    let mut router = router(true, RouterConfig::default());
    let bytes = announce_bytes(
        &IdentityKeys::generate().unwrap(),
        1,
        2,
        CONTEXT_PATH_RESPONSE,
    );
    let to = hear(&mut router, &bytes, Millis(0));
    assert_eq!(router.queued_announces(B), 0, "not relayed");
    assert!(router.answer_path_request(&to, B, Millis(0)));
    assert_eq!(router.queued_announces(B), 1);
}

#[test]
fn an_answer_never_gives_an_older_announce_than_the_path() {
    // The copy kept is of an announce the path no longer comes from: one
    // that replaced it could not be relayed, being at the hop limit.
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router(true, RouterConfig::default());
    let to = hear(&mut router, &announce_bytes(&keys, 1, 2, 0), Millis(0));
    let expiry = RouterConfig::default().path_expiry;
    hear(&mut router, &announce_bytes(&keys, 2, MAX_HOPS, 0), expiry);
    assert!(router.path(&to, expiry).is_some());
    assert!(!router.can_answer_path_request(&to, B, expiry));
    assert!(!router.answer_path_request(&to, B, expiry));
}

#[test]
fn a_full_relay_queue_answers_nothing() {
    let config = RouterConfig {
        announce_queue_max: 1,
        ..RouterConfig::default()
    };
    let mut router = router(true, config);
    let first = hear(
        &mut router,
        &announce_bytes(&IdentityKeys::generate().unwrap(), 1, 2, 0),
        Millis(0),
    );
    drain(&mut router);
    let second = hear(
        &mut router,
        &announce_bytes(&IdentityKeys::generate().unwrap(), 1, 2, 0),
        Millis(0),
    );
    assert_eq!(router.queued_announces(B), 1);
    assert!(router.can_answer_path_request(&first, B, Millis(0)));
    assert!(!router.answer_path_request(&first, B, Millis(0)));
    assert!(
        router.answer_path_request(&second, B, Millis(0)),
        "already queued"
    );
}

#[test]
fn res_1_kept_copies_stay_within_the_path_table_limit() {
    let config = RouterConfig {
        path_table_max: 2,
        ..RouterConfig::default()
    };
    let mut router = router(true, config);
    for _ in 0..5 {
        hear(
            &mut router,
            &announce_bytes(&IdentityKeys::generate().unwrap(), 1, 2, 0),
            Millis(0),
        );
    }
    assert_eq!(router.answer_count(), 2);
}
