//! Group delivery's stage 2 keys in the engine (ADR 0016, D87): two nodes
//! that offer *groups* and both defined a group give each other their keys
//! over `ami.node`, and nothing moves while either doesn't. A member out
//! of reach is asked for, and a signature check spends a budget.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{LINK, NOW, aspect, engine, engine_with};
use kouneli_core::Backend;
use kouneli_mode::{
    Capabilities, FIRST_SPREAD_MS, KEY_MESSAGE, MESSAGE_VERSION, RESEND_JITTER_MS, RESEND_MS,
};
use kouneli_node::{ANNOUNCE_INTERVAL, AirTiming, Engine, NodeBackend};
use kouneli_route::{AdmissionConfig, Millis, Rate, RouterConfig};
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, GroupId, Priority};
use kouneli_wire::Packet;

const GROUP: GroupId = GroupId::from_bytes([7; 16]);

/// Two nodes, `on` or not, that heard each other's announces, and the
/// group of their destinations.
fn pair(on: bool) -> (Engine, Engine, [Destination; 2]) {
    let ((mut a, _), (mut b, _)) = (engine(1), engine(2));
    for node in [&mut a, &mut b].into_iter().filter(|_| on) {
        node.set_kouneli_mode(Capabilities::GROUPS, NOW);
    }
    let members = [a.register(&aspect(), NOW), b.register(&aspect(), NOW)];
    while common::pump(&mut a, &mut b).max(common::pump(&mut b, &mut a)) > 0 {}
    (a, b, members)
}

/// Delivers every frame `from` has waiting at `at` to `to`.
fn pump(from: &mut Engine, to: &mut Engine, at: Millis) -> usize {
    pump_but(from, to, at, None)
}

/// As `pump`, losing every frame for `lost`.
fn pump_but(from: &mut Engine, to: &mut Engine, at: Millis, lost: Option<Destination>) -> usize {
    std::iter::from_fn(|| from.next_frame(at))
        .filter(|(_, bytes)| Packet::parse(bytes, MTU).is_ok_and(|p| Some(p.destination) != lost))
        .map(|(interface, bytes)| to.receive(interface, &bytes, at))
        .count()
}

/// Two nodes offering *groups*, each with a destination, that heard
/// nothing of each other yet.
fn strangers() -> (Engine, Engine, [Destination; 2]) {
    let ((mut a, _), (mut b, _)) = (engine(1), engine(2));
    for node in [&mut a, &mut b] {
        node.set_kouneli_mode(Capabilities::GROUPS, NOW);
    }
    let members = [a.register(&aspect(), NOW), b.register(&aspect(), NOW)];
    (a, b, members)
}

const SPREAD: Millis = Millis(NOW.0 + FIRST_SPREAD_MS);

fn settle(a: &mut Engine, b: &mut Engine, at: Millis) {
    while pump(a, b, at).max(pump(b, a, at)) > 0 {}
}

/// Both nodes tick `after` past `NOW`, when keys spread from `NOW` are due,
/// and hear each other out.
fn run(a: &mut Engine, b: &mut Engine, after: u64) -> Millis {
    let at = Millis(NOW.0.saturating_add(after));
    a.tick(at);
    b.tick(at);
    settle(a, b, at);
    at
}

#[test]
fn two_members_that_offer_groups_give_and_accept_each_others_keys() {
    let (mut a, mut b, members) = pair(true);
    a.define_group(GROUP, &members, NOW);
    // Until b defines the group, a's key goes unanswered and is due again.
    run(&mut a, &mut b, FIRST_SPREAD_MS);
    assert!(a.group_expected(&GROUP, NOW).is_empty());
    assert_eq!(b.group_keys_held(&GROUP), 0);
    assert!(a.next_wake().0 <= NOW.0 + FIRST_SPREAD_MS + RESEND_MS + RESEND_JITTER_MS);
    b.define_group(GROUP, &members, NOW);
    let at = run(&mut a, &mut b, FIRST_SPREAD_MS);
    assert_eq!(b.group_expected(&GROUP, at), [members[0]]);
    assert_eq!(a.group_keys_held(&GROUP), 1);
    let later = run(&mut a, &mut b, 2 * FIRST_SPREAD_MS + RESEND_MS);
    assert_eq!(a.group_expected(&GROUP, later), [members[1]]);
    assert_eq!(b.group_keys_held(&GROUP), 1);
    a.forget_group(&GROUP);
    assert_eq!(a.group_keys_held(&GROUP), 0);
    assert!(a.group_expected(&GROUP, later).is_empty());
}

#[test]
fn nothing_moves_without_the_capability_and_definitions_outlive_kouneli_mode() {
    let (mut a, mut b, members) = pair(false);
    a.define_group(GROUP, &members, NOW);
    b.define_group(GROUP, &members, NOW);
    run(&mut a, &mut b, FIRST_SPREAD_MS);
    let held = |node: &Engine| node.group_keys_held(&GROUP);
    assert_eq!((held(&a), held(&b)), (0, 0));
    for node in [&mut a, &mut b] {
        node.set_kouneli_mode(Capabilities::GROUPS, NOW);
    }
    run(&mut a, &mut b, 0);
    let at = run(&mut a, &mut b, FIRST_SPREAD_MS);
    assert_eq!(a.group_expected(&GROUP, at), [members[1]]);
    assert_eq!(held(&b), 1);
    // Off, every key and what peers offer go; the definitions stay, and
    // keys move again once b hears a's next announce.
    b.set_kouneli_mode(Capabilities::NONE, at);
    assert_eq!(held(&b), 0);
    b.set_kouneli_mode(Capabilities::GROUPS, at);
    run(&mut a, &mut b, ANNOUNCE_INTERVAL.0);
    let at = run(&mut a, &mut b, ANNOUNCE_INTERVAL.0 + FIRST_SPREAD_MS);
    assert_eq!(b.group_expected(&GROUP, at), [members[0]]);
}

#[test]
fn a_peer_that_turns_groups_on_is_sent_its_key_once_heard_without_a_tick() {
    let (mut a, mut b, members) = pair(false);
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.define_group(GROUP, &members, NOW);
    b.define_group(GROUP, &members, NOW);
    run(&mut a, &mut b, FIRST_SPREAD_MS);
    assert_eq!(b.group_keys_held(&GROUP), 0, "b doesn't offer groups");
    b.set_kouneli_mode(Capabilities::GROUPS, SPREAD);
    settle(&mut a, &mut b, SPREAD);
    assert_eq!(a.group_expected(&GROUP, SPREAD), [members[1]]);
}

#[test]
fn a_member_whose_identity_or_kouneli_node_is_unknown_is_asked_for() {
    // a never hears b: it asks for a path to b's destination.
    let (mut a, mut b, members) = strangers();
    while a.next_frame(NOW).or_else(|| b.next_frame(NOW)).is_some() {}
    a.define_group(GROUP, &members, NOW);
    a.tick(SPREAD);
    assert!(a.queued() > 0, "a path request for b's destination");
    // a hears b's destination, which offers groups, but not its ami.node.
    let (mut a, mut b, members) = strangers();
    let node = b.kouneli_node();
    while pump_but(&mut b, &mut a, NOW, node) > 0 {}
    while a.next_frame(NOW).is_some() {}
    a.define_group(GROUP, &members, NOW);
    a.tick(SPREAD);
    assert!(a.queued() > 0, "a path request for b's ami.node");
}

#[test]
fn an_answer_with_no_path_back_asks_for_one() {
    let (mut a, mut b, members) = strangers();
    let node = a.kouneli_node();
    while pump_but(&mut a, &mut b, NOW, node).max(pump(&mut b, &mut a, NOW)) > 0 {}
    a.define_group(GROUP, &members, NOW);
    b.define_group(GROUP, &members, NOW);
    a.tick(SPREAD);
    assert_eq!(b.queued(), 0);
    pump(&mut a, &mut b, SPREAD);
    assert_eq!(b.group_keys_held(&GROUP), 1);
    assert_eq!(b.queued(), 1, "a path request for a's ami.node, no answer");
}

#[test]
fn each_signature_check_on_kouneli_node_spends_the_proofs_budget() {
    let one = Rate {
        count: 1,
        per: Millis(3_600_000),
        burst: 1,
    };
    let admission = AdmissionConfig {
        verify_proofs_per_interface: one,
        ..AdmissionConfig::default()
    };
    let config = RouterConfig {
        admission,
        ..RouterConfig::default()
    };
    let ((mut a, _), (mut b, _)) = (engine(1), engine_with(2, config));
    for node in [&mut a, &mut b] {
        node.set_kouneli_mode(Capabilities::GROUPS, NOW);
    }
    let members = [a.register(&aspect(), NOW), b.register(&aspect(), NOW)];
    settle(&mut a, &mut b, NOW);
    a.define_group(GROUP, &members, NOW);
    b.define_group(GROUP, &members, NOW);
    let at = run(&mut a, &mut b, FIRST_SPREAD_MS);
    // b checked one signature: a's key or a's acceptance of its own.
    let b_took = (
        b.group_keys_held(&GROUP),
        b.group_expected(&GROUP, at).len(),
    );
    assert!(b_took == (1, 0) || b_took == (0, 1), "{b_took:?}");
}

#[test]
fn a_node_not_offering_groups_drops_key_messages_and_sleeps_through_its_old_keys() {
    let (mut a, mut b, members) = pair(true);
    a.set_open_links(false);
    b.define_group(GROUP, &members, NOW);
    run(&mut a, &mut b, 0);
    b.set_kouneli_mode(Capabilities::from_bits(2), NOW);
    let later = Millis(NOW.0 + 2 * FIRST_SPREAD_MS);
    b.tick(later);
    assert!(b.next_wake() > later, "woken for keys it no longer sends");
    let node = b.kouneli_node().unwrap();
    let message = [MESSAGE_VERSION, KEY_MESSAGE.byte()];
    a.send(&node, Priority::Bulk, &message, later).unwrap();
    settle(&mut a, &mut b, later);
    assert_eq!(b.kouneli_mode_dropped(), 1);
}

#[test]
fn the_backend_tells_the_driver_of_each_group_defined_and_forgets_each_forgotten() {
    let (a, _, members) = pair(true);
    let notified = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&notified);
    let backend = NodeBackend::new(a, || NOW).with_notify(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    backend.group_defined(&GROUP, &members);
    // Nothing queued yet: the keys fall due within the spread.
    assert_eq!(notified.load(Ordering::Relaxed), 1);
    assert!(backend.engine().next_wake() < SPREAD);
    backend.group_forgotten(&GROUP);
    assert!(backend.engine().next_wake() >= SPREAD);
}

#[test]
fn an_open_interface_keeps_its_air_timing_until_it_closes() {
    let (mut a, _) = engine(1);
    let ms = core::time::Duration::from_millis;
    let timing = AirTiming::new(ms(1_250), ms(50), ms(1_600), None).unwrap();
    assert!(!a.set_air_timing(kouneli_types::InterfaceId::new(9), timing));
    assert_eq!(a.air_timing(LINK), None);
    assert!(a.set_air_timing(LINK, timing));
    assert_eq!(a.air_timing(LINK), Some(timing));
    // Kouneli mode's state goes when it's turned off; the interface's doesn't.
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.set_kouneli_mode(Capabilities::NONE, NOW);
    assert_eq!(a.air_timing(LINK), Some(timing));
    a.close_interface(LINK);
    assert_eq!(a.air_timing(LINK), None);
    assert!(a.open_interface(LINK, 10_000_000, true, NOW));
    assert_eq!(
        a.air_timing(LINK),
        None,
        "a reopened interface starts without"
    );
}
