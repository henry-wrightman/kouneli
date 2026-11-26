//! A transport node answering path requests from its path table (spec §8,
//! decision register D45): with the relayed copy of the announce each path
//! came from, marked as a path response, within the interface's announce
//! budget and a quarter of its relay queue.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{Medium, Millis, Router, RouterConfig};
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::{
    Announce, CONTEXT_PATH_RESPONSE, IdentityKeys, NameHash, Packet, Propagation, VerifiedAnnounce,
    sign_announce,
};

const ME: [u8; 16] = [9; 16];
const A: InterfaceId = InterfaceId::new(1);
const B: InterfaceId = InterfaceId::new(2);
const FAST: u64 = 1_000_000;
/// Long enough for a fast interface's empty budget to cover any burst.
const LATER: Millis = Millis(10_000);
const NOW: Millis = Millis(0);

fn announce_bytes(keys: &IdentityKeys, random: u8, hops: u8, context: u8) -> Vec<u8> {
    let name = NameHash::of(&kouneli_types::Aspect::new("app.test").unwrap());
    let signed = sign_announce(keys, &name, &[random; 10], None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = hops;
    packet.transport_id = Some([1; 16]);
    packet.flags.propagation = Propagation::Transport;
    packet.context = context;
    packet.encode(MTU).unwrap()
}

fn fresh(hops: u8, context: u8) -> Vec<u8> {
    announce_bytes(&IdentityKeys::generate().unwrap(), 1, hops, context)
}

fn verified(bytes: &[u8]) -> VerifiedAnnounce<'_> {
    let packet = Packet::parse(bytes, MTU).unwrap();
    Announce::parse(&packet).unwrap().verify().unwrap()
}

fn router(transport: bool) -> Router {
    let mut router = Router::new(RouterConfig {
        transport: transport.then_some(ME),
        ..RouterConfig::default()
    })
    .unwrap();
    for id in [A, B] {
        assert!(router.open_interface(id, FAST, Medium::PointToPoint, NOW));
    }
    router
}

/// Hears an announce on `A` at `now` and returns its destination.
fn hear(router: &mut Router, bytes: &[u8], now: Millis) -> Destination {
    let announce = verified(bytes);
    router.on_announce(&announce, A, now);
    announce.destination()
}

/// Empties `B`'s relay queue, as its budget allows over the next minutes,
/// and returns what it held.
fn drain(router: &mut Router) -> Vec<Vec<u8>> {
    let mut sent = Vec::new();
    let mut at = LATER;
    while router.queued_announces(B) > 0 {
        sent.extend(std::iter::from_fn(|| router.next_announce(B, at)));
        at = at.saturating_add(LATER);
    }
    sent
}

#[test]
fn a_transport_node_answers_with_its_relayed_copy() {
    let mut router = router(true);
    let bytes = fresh(2, 0);
    let to = hear(&mut router, &bytes, NOW);
    drain(&mut router);
    assert!(router.answer_path_request(&to, B, NOW));
    let answer = drain(&mut router);
    assert_eq!(answer.len(), 1);
    let copy = verified(&answer[0]);
    assert_eq!(copy.context(), CONTEXT_PATH_RESPONSE);
    assert_eq!(copy.hops(), 3);
    assert_eq!(copy.transport_id(), Some(ME));
    assert_eq!(copy.random_hash(), verified(&bytes).random_hash());
}

#[test]
fn a_relay_of_the_same_announce_already_queued_answers_and_stays_a_relay() {
    let mut router = router(true);
    let to = hear(&mut router, &fresh(2, 0), NOW);
    assert!(router.answer_path_request(&to, B, NOW));
    let queued = drain(&mut router);
    assert_eq!(queued.len(), 1);
    assert_eq!(verified(&queued[0]).context(), 0);
}

#[test]
fn a_queued_relay_of_an_older_announce_is_replaced_by_the_answer() {
    // A path response replaces the path but isn't relayed, so the relay of
    // the older announce is still queued.
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router(true);
    let to = hear(&mut router, &announce_bytes(&keys, 1, 2, 0), NOW);
    let newer = announce_bytes(&keys, 2, 1, CONTEXT_PATH_RESPONSE);
    hear(&mut router, &newer, NOW);
    assert!(router.answer_path_request(&to, B, NOW));
    let queued = drain(&mut router);
    assert_eq!(queued.len(), 1);
    assert_eq!(
        verified(&queued[0]).random_hash(),
        verified(&newer).random_hash()
    );
}

#[test]
fn no_answer_back_along_the_path_from_an_end_node_or_with_no_live_path() {
    let bytes = fresh(2, 0);
    let mut relay = router(true);
    let to = hear(&mut relay, &bytes, NOW);
    drain(&mut relay);
    assert!(!relay.answer_path_request(&to, A, NOW), "its own interface");
    let unknown = Destination::from_bytes([5; 16]);
    assert!(!relay.answer_path_request(&unknown, B, NOW));
    let expiry = RouterConfig::default().path_expiry;
    assert!(!relay.answer_path_request(&to, B, expiry), "expired");
    assert_eq!(relay.queued_announces(B), 0);
    let mut end = router(false);
    let to = hear(&mut end, &bytes, NOW);
    assert!(!end.answer_path_request(&to, B, NOW));
    assert_eq!(end.answer_count(), 0);
}

#[test]
fn a_path_from_a_path_response_can_be_answered_too() {
    let mut router = router(true);
    let to = hear(&mut router, &fresh(2, CONTEXT_PATH_RESPONSE), NOW);
    assert_eq!(router.queued_announces(B), 0, "not relayed");
    assert!(router.answer_path_request(&to, B, NOW));
    assert_eq!(router.queued_announces(B), 1);
}

#[test]
fn a_shorter_copy_moves_the_path_but_answers_keep_the_hops_rebroadcast() {
    // Hops aren't signed, so a copy claiming fewer is no one's to pass on.
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router(true);
    let to = hear(&mut router, &announce_bytes(&keys, 1, 5, 0), NOW);
    drain(&mut router);
    hear(&mut router, &announce_bytes(&keys, 1, 0, 0), NOW);
    assert_eq!(router.path(&to, NOW).unwrap().hops(), 0);
    assert!(router.answer_path_request(&to, B, NOW));
    assert_eq!(verified(&drain(&mut router)[0]).hops(), 6);
}

#[test]
fn an_answer_never_gives_an_older_announce_than_the_path() {
    // The path was replaced by an announce at the hop limit, which can't be
    // relayed, so the copy kept is of the older one.
    let keys = IdentityKeys::generate().unwrap();
    let mut router = router(true);
    let to = hear(&mut router, &announce_bytes(&keys, 1, 2, 0), NOW);
    let expiry = RouterConfig::default().path_expiry;
    hear(&mut router, &announce_bytes(&keys, 2, MAX_HOPS, 0), expiry);
    assert!(router.path(&to, expiry).is_some());
    drain(&mut router);
    assert!(!router.answer_path_request(&to, B, expiry));
}

#[test]
fn answers_take_at_most_a_quarter_of_the_relay_queue() {
    let mut router = router(true);
    let max = RouterConfig::default().announce_queue_max;
    let quarter = max.checked_div(4).unwrap();
    let wanted: Vec<Destination> = (0..=quarter)
        .map(|_| hear(&mut router, &fresh(2, 0), NOW))
        .collect();
    drain(&mut router);
    let answered = wanted
        .iter()
        .filter(|to| router.answer_path_request(to, B, NOW))
        .count();
    assert_eq!(answered, quarter);
    // Relays still have the rest of the queue.
    hear(&mut router, &fresh(2, 0), NOW);
    assert_eq!(router.queued_announces(B), quarter.checked_add(1).unwrap());
}

#[test]
fn res_1_kept_copies_stay_within_the_path_table_limit() {
    let mut router = Router::new(RouterConfig {
        transport: Some(ME),
        path_table_max: 2,
        ..RouterConfig::default()
    })
    .unwrap();
    assert!(router.open_interface(A, FAST, Medium::PointToPoint, NOW));
    for _ in 0..5 {
        hear(&mut router, &fresh(2, 0), NOW);
    }
    assert_eq!(router.answer_count(), 2);
}
