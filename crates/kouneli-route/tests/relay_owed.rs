//! A copy that sets a path without being relayed, a path response or one at
//! the hop limit, doesn't keep its announce from being relayed (decision
//! register D44, D136). Its hops and context aren't signed, so anyone could
//! send one first; the first broadcast copy after it is relayed instead.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{AnnounceOutcome, Medium, Millis, Router, RouterConfig};
use kouneli_types::{Destination, InterfaceId, limits};
use kouneli_wire::{
    Announce, CONTEXT_PATH_RESPONSE, IdentityKeys, NameHash, Packet, VerifiedAnnounce,
    sign_announce,
};

const A: InterfaceId = InterfaceId::new(1);
const B: InterfaceId = InterfaceId::new(2);
const C: InterfaceId = InterfaceId::new(3);
const FAST: u64 = 1_000_000;
const LATER: Millis = Millis(10_000);

/// A node with three point-to-point interfaces, relaying if `transport`.
fn router(transport: bool) -> Router {
    let mut router = Router::new(RouterConfig {
        transport: transport.then_some([9; 16]),
        ..RouterConfig::default()
    })
    .unwrap();
    for id in [A, B, C] {
        assert!(router.open_interface(id, FAST, Medium::PointToPoint, Millis(0)));
    }
    router
}

/// A fresh announce, as its maker sends it.
fn fresh() -> Vec<u8> {
    let name = NameHash::of(&kouneli_types::Aspect::new("app.test").unwrap());
    let keys = IdentityKeys::generate().unwrap();
    sign_announce(&keys, &name, &[1; 10], None, b"")
        .unwrap()
        .packet()
        .encode(limits::MTU)
        .unwrap()
}

/// `bytes` with their unsigned hops and context changed, as anyone may.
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

fn verified(bytes: &[u8]) -> VerifiedAnnounce<'_> {
    let packet = Packet::parse(bytes, limits::MTU).unwrap();
    Announce::parse(&packet).unwrap().verify().unwrap()
}

/// `bytes` heard on `on` at `now`, with what routing made of them.
fn hear_at(router: &mut Router, bytes: &[u8], on: InterfaceId, now: Millis) -> AnnounceOutcome {
    router.on_announce(&verified(bytes), on, now)
}

fn hear(router: &mut Router, bytes: &[u8], on: InterfaceId) -> AnnounceOutcome {
    hear_at(router, bytes, on, Millis(0))
}

fn queued(router: &Router) -> (usize, usize, usize) {
    (
        router.queued_announces(A),
        router.queued_announces(B),
        router.queued_announces(C),
    )
}

/// The hops and context of each packet queued on `interface`, emptying its
/// queue.
fn drain(router: &mut Router, interface: InterfaceId) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    while let Some(bytes) = router.next_announce(interface, LATER) {
        let packet = Packet::parse(&bytes, limits::MTU).unwrap();
        out.push((packet.hops, packet.context));
    }
    out
}

fn destination(bytes: &[u8]) -> Destination {
    verified(bytes).destination()
}

#[test]
fn a_path_response_sent_first_doesnt_keep_the_broadcast_copy_from_being_relayed() {
    let mut router = router(true);
    let bytes = fresh();
    let response = altered(&bytes, 0, CONTEXT_PATH_RESPONSE);
    assert_eq!(hear(&mut router, &response, A), AnnounceOutcome::New);
    assert_eq!(queued(&router), (0, 0, 0), "a path response isn't relayed");
    assert_eq!(hear(&mut router, &bytes, B), AnnounceOutcome::Duplicate);
    assert_eq!(queued(&router), (1, 0, 1));
    let relayed = drain(&mut router, C);
    assert_eq!(relayed, [(1, 0)]);
}

#[test]
fn a_copy_at_the_hop_limit_sent_first_doesnt_either() {
    let mut router = router(true);
    let bytes = altered(&fresh(), 2, 0);
    let at_limit = altered(&bytes, limits::MAX_HOPS, 0);
    assert_eq!(hear(&mut router, &at_limit, A), AnnounceOutcome::New);
    assert_eq!(queued(&router), (0, 0, 0), "one more hop is past the limit");
    assert_eq!(hear(&mut router, &bytes, B), AnnounceOutcome::Shortened);
    assert_eq!(queued(&router), (1, 0, 1));
    assert_eq!(drain(&mut router, C), [(3, 0)]);
}

#[test]
fn the_broadcast_copy_is_relayed_once() {
    let mut router = router(true);
    let bytes = fresh();
    hear(&mut router, &altered(&bytes, 0, CONTEXT_PATH_RESPONSE), A);
    hear(&mut router, &bytes, B);
    assert_eq!(queued(&router), (1, 0, 1));
    drain(&mut router, A);
    drain(&mut router, C);
    hear(&mut router, &bytes, C);
    hear(&mut router, &altered(&bytes, 0, 0), A);
    assert_eq!(queued(&router), (0, 0, 0));
}

#[test]
fn another_path_response_owes_nothing_and_pays_nothing() {
    let mut router = router(true);
    let bytes = fresh();
    let response = altered(&bytes, 3, CONTEXT_PATH_RESPONSE);
    hear(&mut router, &response, A);
    // Shorter or not, a path response answers one requester.
    let shorter = altered(&bytes, 0, CONTEXT_PATH_RESPONSE);
    assert_eq!(hear(&mut router, &shorter, B), AnnounceOutcome::Shortened);
    hear(&mut router, &response, C);
    assert_eq!(queued(&router), (0, 0, 0));
    // The broadcast copy still pays.
    hear(&mut router, &bytes, C);
    assert_eq!(queued(&router), (1, 1, 0));
}

#[test]
fn answers_give_the_copy_relayed() {
    let mut router = router(true);
    let bytes = altered(&fresh(), 4, 0);
    hear(&mut router, &altered(&bytes, 1, CONTEXT_PATH_RESPONSE), A);
    hear(&mut router, &bytes, B);
    drain(&mut router, C);
    assert!(router.answer_path_request(&destination(&bytes), C, Millis(0)));
    assert_eq!(drain(&mut router, C), [(5, CONTEXT_PATH_RESPONSE)]);
}

#[test]
fn a_path_that_expired_owes_nothing() {
    let mut router = router(true);
    let bytes = fresh();
    hear(&mut router, &altered(&bytes, 0, CONTEXT_PATH_RESPONSE), A);
    let expired = RouterConfig::default().path_expiry;
    assert_eq!(
        hear_at(&mut router, &bytes, B, expired),
        AnnounceOutcome::Duplicate
    );
    assert_eq!(queued(&router), (0, 0, 0));
}

#[test]
fn nothing_is_owed_while_relaying_is_off() {
    let mut router = router(false);
    let bytes = fresh();
    hear(&mut router, &altered(&bytes, 0, CONTEXT_PATH_RESPONSE), A);
    router.set_transport(Some([9; 16]));
    hear(&mut router, &bytes, B);
    assert_eq!(queued(&router), (0, 0, 0));
}

#[test]
fn an_older_announces_copy_pays_nothing_once_a_newer_one_has_the_path() {
    let mut router = router(true);
    let name = NameHash::of(&kouneli_types::Aspect::new("app.test").unwrap());
    let keys = IdentityKeys::generate().unwrap();
    let sign = |random: u8| {
        sign_announce(&keys, &name, &[random; 10], None, b"")
            .unwrap()
            .packet()
            .encode(limits::MTU)
            .unwrap()
    };
    let (older, newer) = (sign(4), sign(5));
    hear(&mut router, &altered(&older, 0, CONTEXT_PATH_RESPONSE), A);
    assert_eq!(hear(&mut router, &newer, B), AnnounceOutcome::Replaced);
    drain(&mut router, A);
    drain(&mut router, C);
    // The older announce's broadcast copy is a replay now.
    assert_eq!(hear(&mut router, &older, C), AnnounceOutcome::Duplicate);
    assert_eq!(queued(&router), (0, 0, 0));
}

#[test]
fn a_copy_past_the_hop_limit_leaves_the_debt_for_the_next() {
    let mut router = router(true);
    let bytes = fresh();
    hear(&mut router, &altered(&bytes, 0, CONTEXT_PATH_RESPONSE), A);
    let at_limit = altered(&bytes, limits::MAX_HOPS, 0);
    assert_eq!(hear(&mut router, &at_limit, B), AnnounceOutcome::Duplicate);
    assert_eq!(queued(&router), (0, 0, 0));
    hear(&mut router, &altered(&bytes, 1, 0), C);
    assert_eq!(queued(&router), (1, 1, 0));
}

#[test]
fn a_copy_one_hop_short_of_the_limit_still_cuts_the_announces_reach() {
    // Relayed at 128 hops, it goes no further than the next node, and the
    // real copy after it is shorter, which isn't relayed (D21). D136 leaves
    // this to how shorter copies are handled.
    let mut router = router(true);
    let bytes = altered(&fresh(), 2, 0);
    hear(&mut router, &altered(&bytes, limits::MAX_HOPS - 1, 0), A);
    assert_eq!(drain(&mut router, C), [(limits::MAX_HOPS, 0)]);
    drain(&mut router, B);
    assert_eq!(hear(&mut router, &bytes, B), AnnounceOutcome::Shortened);
    assert_eq!(queued(&router), (0, 0, 0));
}
