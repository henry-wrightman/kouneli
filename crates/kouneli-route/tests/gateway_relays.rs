//! A gateway relays browsers' announces onto its IP interfaces, not its
//! radio interfaces (spec §7, ADR 0014, decision register D135): browsers
//! come and go, and radio airtime is scarce.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{AnnounceOutcome, Medium, Millis, Router, RouterConfig};
use kouneli_types::{Destination, InterfaceId, limits};
use kouneli_wire::{
    Announce, CONTEXT_PATH_RESPONSE, IdentityKeys, NameHash, Packet, sign_announce,
};

const BROWSER: InterfaceId = InterfaceId::new(1);
const PEER: InterfaceId = InterfaceId::new(2);
const RADIO: InterfaceId = InterfaceId::new(3);
const FAST: u64 = 1_000_000;

/// A transport node with a browser's connection, a TCP peer and a radio,
/// each marked as the runner marks them.
fn gateway() -> Router {
    gateway_of(RouterConfig {
        transport: Some([9; 16]),
        ..RouterConfig::default()
    })
}

fn gateway_of(config: RouterConfig) -> Router {
    let mut router = Router::new(config).unwrap();
    for (id, medium) in [
        (BROWSER, Medium::PointToPoint),
        (PEER, Medium::PointToPoint),
        (RADIO, Medium::Shared),
    ] {
        assert!(router.open_interface(id, FAST, medium, Millis(0)));
    }
    assert!(router.mark_gateway(BROWSER, Millis(0)));
    assert!(router.mark_radio(RADIO));
    router
}

/// A fresh announce, as its maker sends it.
fn fresh() -> Vec<u8> {
    signed(&IdentityKeys::generate().unwrap(), 1)
}

/// An announce by `keys` whose random hash is `[random; 10]`, so a higher
/// `random` is a later emission time.
fn signed(keys: &IdentityKeys, random: u8) -> Vec<u8> {
    let name = NameHash::of(&kouneli_types::Aspect::new("app.test").unwrap());
    sign_announce(keys, &name, &[random; 10], None, b"")
        .unwrap()
        .packet()
        .encode(limits::MTU)
        .unwrap()
}

/// Empties the radio's queue.
fn drain_radio(router: &mut Router) {
    while router.next_announce(RADIO, Millis(10_000)).is_some() {}
}

/// `bytes` with their unsigned hops and context changed, as a relay may.
fn altered(bytes: &[u8], hops: u8, context: u8) -> Vec<u8> {
    let packet = Packet::parse(bytes, limits::MTU).unwrap();
    Packet {
        hops,
        context,
        ..packet
    }
    .encode(limits::MTU)
    .unwrap()
}

/// `bytes` heard on `on`, with what routing made of them.
fn hear_copy(router: &mut Router, bytes: &[u8], on: InterfaceId) -> (Destination, AnnounceOutcome) {
    let packet = Packet::parse(bytes, limits::MTU).unwrap();
    let announce = Announce::parse(&packet).unwrap().verify().unwrap();
    let outcome = router.on_announce(&announce, on, Millis(0));
    (announce.destination(), outcome)
}

/// A fresh announce heard on `on`.
fn hear(router: &mut Router, on: InterfaceId) {
    hear_copy(router, &fresh(), on);
}

fn queued(router: &Router) -> (usize, usize, usize) {
    (
        router.queued_announces(BROWSER),
        router.queued_announces(PEER),
        router.queued_announces(RADIO),
    )
}

#[test]
fn a_browsers_announce_is_relayed_onto_ip_interfaces_only() {
    let mut router = gateway();
    hear(&mut router, BROWSER);
    assert_eq!(queued(&router), (0, 1, 0));
}

#[test]
fn other_announces_still_reach_radios_and_browsers() {
    let mut router = gateway();
    hear(&mut router, PEER);
    assert_eq!(queued(&router), (1, 0, 1));
    hear(&mut router, RADIO);
    assert_eq!(queued(&router), (2, 1, 2));
}

#[test]
fn a_radio_mark_needs_an_open_interface_and_goes_when_it_closes() {
    let mut router = gateway();
    assert!(router.is_radio(RADIO));
    assert!(!router.is_radio(PEER));
    assert!(!router.mark_radio(InterfaceId::new(9)), "not open");
    assert!(!router.is_radio(InterfaceId::new(9)));
    router.remove_interface(RADIO);
    assert!(!router.is_radio(RADIO));
    assert!(router.open_interface(RADIO, FAST, Medium::Shared, Millis(0)));
    assert!(
        !router.is_radio(RADIO),
        "a reopened interface is marked again"
    );
    // Opening an open interface again keeps its mark.
    assert!(router.mark_radio(RADIO));
    assert!(router.open_interface(RADIO, FAST, Medium::Shared, Millis(0)));
    assert!(router.is_radio(RADIO));
}

#[test]
fn an_announce_a_browser_sent_first_reaches_radios_once_a_peer_sends_it() {
    let mut router = gateway();
    // A gateway client replays another node's announce before it arrives.
    let bytes = fresh();
    assert_eq!(
        hear_copy(&mut router, &bytes, BROWSER).1,
        AnnounceOutcome::New
    );
    assert_eq!(queued(&router), (0, 1, 0));
    // The peer's copy is a duplicate, but the radios get it now.
    assert_eq!(
        hear_copy(&mut router, &bytes, PEER).1,
        AnnounceOutcome::Duplicate
    );
    assert_eq!(queued(&router), (0, 1, 1));
    // Once: another copy owes the radios nothing more.
    assert!(router.next_announce(RADIO, Millis(10_000)).is_some());
    hear_copy(&mut router, &bytes, PEER);
    assert_eq!(queued(&router), (0, 1, 0));
    // Another copy from the gateway doesn't pay it either.
    let other = fresh();
    hear_copy(&mut router, &other, BROWSER);
    hear_copy(&mut router, &other, BROWSER);
    assert_eq!(router.queued_announces(RADIO), 0);
}

#[test]
fn path_requests_for_a_browser_are_still_answered_on_radios() {
    let mut router = gateway();
    let (destination, _) = hear_copy(&mut router, &fresh(), BROWSER);
    assert!(router.answer_path_request(&destination, RADIO, Millis(0)));
    assert_eq!(router.queued_announces(RADIO), 1);
}

#[test]
fn marks_outlast_relaying_switched_off_and_on() {
    let mut router = gateway();
    router.set_transport(None);
    router.set_transport(Some([9; 16]));
    assert!(router.is_radio(RADIO));
    hear(&mut router, BROWSER);
    assert_eq!(queued(&router), (0, 1, 0));
}

#[test]
fn a_path_response_leaves_the_radios_owed_for_the_broadcast_copy() {
    let mut router = gateway();
    let bytes = fresh();
    hear_copy(&mut router, &bytes, BROWSER);
    let response = altered(&bytes, 0, CONTEXT_PATH_RESPONSE);
    hear_copy(&mut router, &response, PEER);
    assert_eq!(router.queued_announces(RADIO), 0);
    hear_copy(&mut router, &bytes, PEER);
    assert_eq!(router.queued_announces(RADIO), 1);
}

#[test]
fn radios_get_the_copy_the_path_was_set_by_not_a_shorter_one() {
    let mut router = gateway();
    let bytes = altered(&fresh(), 3, 0);
    hear_copy(&mut router, &bytes, BROWSER);
    let shorter = altered(&bytes, 0, 0);
    assert_eq!(
        hear_copy(&mut router, &shorter, PEER).1,
        AnnounceOutcome::Shortened
    );
    let relayed = router.next_announce(RADIO, Millis(10_000)).unwrap();
    assert_eq!(Packet::parse(&relayed, limits::MTU).unwrap().hops, 4);
}

#[test]
fn nothing_is_owed_while_relaying_is_off() {
    let mut router = gateway();
    router.set_transport(None);
    let bytes = fresh();
    hear_copy(&mut router, &bytes, BROWSER);
    router.set_transport(Some([9; 16]));
    hear_copy(&mut router, &bytes, PEER);
    assert_eq!(router.queued_announces(RADIO), 0);
}

#[test]
fn a_peers_announce_owes_the_radios_nothing_more() {
    let mut router = gateway();
    let bytes = fresh();
    hear_copy(&mut router, &bytes, PEER);
    assert_eq!(router.queued_announces(RADIO), 1);
    drain_radio(&mut router);
    assert_eq!(
        hear_copy(&mut router, &bytes, PEER).1,
        AnnounceOutcome::Duplicate
    );
    assert_eq!(router.queued_announces(RADIO), 0);
}

#[test]
fn a_shorter_copy_from_a_peer_pays_the_radios_once() {
    let mut router = gateway();
    let bytes = altered(&fresh(), 3, 0);
    hear_copy(&mut router, &bytes, BROWSER);
    let shorter = altered(&bytes, 0, 0);
    assert_eq!(
        hear_copy(&mut router, &shorter, PEER).1,
        AnnounceOutcome::Shortened
    );
    drain_radio(&mut router);
    assert_eq!(
        hear_copy(&mut router, &shorter, PEER).1,
        AnnounceOutcome::Duplicate
    );
    assert_eq!(router.queued_announces(RADIO), 0);
}

#[test]
fn a_browsers_shorter_copy_of_a_peers_announce_owes_the_radios_nothing() {
    let mut router = gateway();
    let bytes = altered(&fresh(), 3, 0);
    hear_copy(&mut router, &bytes, PEER);
    drain_radio(&mut router);
    let shorter = altered(&bytes, 0, 0);
    assert_eq!(
        hear_copy(&mut router, &shorter, BROWSER).1,
        AnnounceOutcome::Shortened
    );
    assert_eq!(
        hear_copy(&mut router, &shorter, PEER).1,
        AnnounceOutcome::Duplicate
    );
    assert_eq!(router.queued_announces(RADIO), 0);
}

#[test]
fn an_older_announce_replayed_by_a_peer_doesnt_pay_the_radios() {
    let mut router = gateway();
    let keys = IdentityKeys::generate().unwrap();
    let (older, current) = (signed(&keys, 4), signed(&keys, 5));
    hear_copy(&mut router, &older, PEER);
    assert_eq!(
        hear_copy(&mut router, &current, BROWSER).1,
        AnnounceOutcome::Replaced
    );
    drain_radio(&mut router);
    assert_eq!(
        hear_copy(&mut router, &older, PEER).1,
        AnnounceOutcome::Duplicate
    );
    assert_eq!(router.queued_announces(RADIO), 0);
    // The current announce's own copy still pays.
    hear_copy(&mut router, &current, PEER);
    assert_eq!(router.queued_announces(RADIO), 1);
}

#[test]
fn a_browsers_path_response_doesnt_keep_a_peers_copy_off_any_interface() {
    // Its context isn't signed, so a browser could send another node's
    // announce as a path response first (D136).
    let mut router = gateway();
    let bytes = fresh();
    let response = altered(&bytes, 0, CONTEXT_PATH_RESPONSE);
    hear_copy(&mut router, &response, BROWSER);
    assert_eq!(queued(&router), (0, 0, 0));
    assert_eq!(
        hear_copy(&mut router, &bytes, PEER).1,
        AnnounceOutcome::Duplicate
    );
    assert_eq!(queued(&router), (1, 0, 1));
}

#[test]
fn a_browsers_broadcast_copy_after_its_path_response_stays_off_radios() {
    let mut router = gateway();
    let bytes = fresh();
    hear_copy(
        &mut router,
        &altered(&bytes, 0, CONTEXT_PATH_RESPONSE),
        BROWSER,
    );
    hear_copy(&mut router, &bytes, BROWSER);
    assert_eq!(queued(&router), (0, 1, 0));
    // The radios are owed what the peer got.
    hear_copy(&mut router, &bytes, PEER);
    assert_eq!(queued(&router), (0, 1, 1));
}

#[test]
fn a_shorter_path_response_from_a_peer_leaves_the_radios_owed() {
    let mut router = gateway();
    let bytes = altered(&fresh(), 3, 0);
    hear_copy(&mut router, &bytes, BROWSER);
    let response = altered(&bytes, 0, CONTEXT_PATH_RESPONSE);
    assert_eq!(
        hear_copy(&mut router, &response, PEER).1,
        AnnounceOutcome::Shortened
    );
    assert_eq!(router.queued_announces(RADIO), 0);
    hear_copy(&mut router, &altered(&bytes, 0, 0), PEER);
    assert_eq!(router.queued_announces(RADIO), 1);
}

#[test]
fn an_end_node_pays_the_radios_nothing() {
    let mut router = gateway();
    let bytes = fresh();
    hear_copy(&mut router, &bytes, BROWSER);
    router.set_transport(None);
    hear_copy(&mut router, &bytes, PEER);
    assert_eq!(queued(&router), (0, 0, 0), "an end node relays nothing");
}

#[test]
fn the_radios_are_paid_once_the_kept_copy_is_pushed_out() {
    // Answers forget the least recently kept copy, the path table the path
    // that expires first with most hops: with both full, a browser's path
    // can outlive its kept copy.
    let mut router = gateway_of(RouterConfig {
        transport: Some([9; 16]),
        path_table_max: 2,
        ..RouterConfig::default()
    });
    let bytes = fresh();
    let (destination, _) = hear_copy(&mut router, &bytes, BROWSER);
    hear_copy(&mut router, &altered(&fresh(), 5, 0), PEER);
    hear_copy(&mut router, &fresh(), PEER);
    assert!(router.path(&destination, Millis(0)).is_some());
    drain_radio(&mut router);
    hear_copy(&mut router, &bytes, PEER);
    assert_eq!(router.queued_announces(RADIO), 1);
}
