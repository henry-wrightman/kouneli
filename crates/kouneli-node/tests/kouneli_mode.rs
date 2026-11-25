//! Kouneli mode in the engine (spec §11, ADR 0013, D87): off by default; when on,
//! the capability field opens every announce, `ami.node` is registered and
//! announced every 6 hours, peers' capabilities are read from their newest
//! announce, and messages to `ami.node` never reach an application stream.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, pump};
use kouneli_core::Inbound;
use kouneli_mode::{Capabilities, MESSAGE_VERSION, NODE_ANNOUNCE_INTERVAL, field};
use kouneli_node::{ANNOUNCE_INTERVAL, Engine};
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination, InterfaceId, Priority};
use kouneli_wire::{Announce, CONTEXT_PATH_RESPONSE, Packet, PacketType, PathRequest};

const OTHER: InterfaceId = InterfaceId::new(2);

/// Each announce waiting at `node` by `now`: where it goes, for which
/// destination, its app data, its context and its emission time.
fn announces(node: &mut Engine, now: Millis) -> Vec<(InterfaceId, Destination, Vec<u8>, u8, u64)> {
    std::iter::from_fn(|| node.next_frame(now))
        .filter_map(|(interface, bytes)| {
            let packet = Packet::parse(&bytes, MTU).unwrap();
            if packet.flags.packet_type != PacketType::Announce {
                return None;
            }
            let announce = Announce::parse(&packet).unwrap().verify().unwrap();
            let fields = (announce.destination(), announce.app_data().to_vec());
            Some((
                interface,
                fields.0,
                fields.1,
                packet.context,
                announce.emission_time(),
            ))
        })
        .collect()
}

fn on(node: &mut Engine, now: Millis) -> Destination {
    node.set_kouneli_mode(Capabilities::GROUPS, now);
    node.kouneli_node().unwrap()
}

fn node_aspect() -> Aspect {
    Aspect::new(kouneli_mode::NODE_ASPECT).unwrap()
}

#[test]
fn off_by_default_announces_carry_no_app_data_and_there_is_no_kouneli_node() {
    let (mut a, _) = engine(1);
    a.register(&aspect(), NOW);
    let sent = announces(&mut a, NOW);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].2.is_empty());
    assert_eq!(a.kouneli_node(), None);
}

#[test]
fn on_every_announce_opens_with_the_field_and_nothing_follows_it() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    announces(&mut a, NOW);
    let node = on(&mut a, NOW);
    let first = announces(&mut a, NOW);
    let later = Millis(NOW.0 + ANNOUNCE_INTERVAL.0);
    a.tick(later);
    let timed = announces(&mut a, later);
    assert_eq!(first.iter().map(|s| s.1).collect::<Vec<_>>(), [node]);
    assert_eq!(timed.iter().map(|s| s.1).collect::<Vec<_>>(), [to]);
    for sent in first.iter().chain(&timed) {
        assert_eq!(sent.2, field(Capabilities::GROUPS));
    }
}

#[test]
fn kouneli_node_is_announced_when_turned_on_and_every_6_hours_not_when_an_interface_opens() {
    let (mut a, _) = engine(1);
    a.register(&aspect(), NOW);
    announces(&mut a, NOW);
    let node = on(&mut a, NOW);
    let first = announces(&mut a, NOW);
    assert_eq!(first.iter().map(|s| s.1).collect::<Vec<_>>(), [node]);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    let opened = announces(&mut a, NOW);
    assert!(!opened.is_empty() && opened.iter().all(|s| s.1 != node));
    let six_hours = Millis(NOW.0 + u64::try_from(NODE_ANNOUNCE_INTERVAL.as_millis()).unwrap());
    let just_before = Millis(six_hours.0 - 1);
    a.tick(just_before);
    assert!(announces(&mut a, just_before).iter().all(|s| s.1 != node));
    assert!(a.next_wake() <= six_hours);
    a.tick(six_hours);
    let due = announces(&mut a, six_hours);
    let on_each: Vec<InterfaceId> = due.iter().filter(|s| s.1 == node).map(|s| s.0).collect();
    assert_eq!(on_each.len(), 2, "on both interfaces: {on_each:?}");
}

#[test]
fn a_peers_capabilities_come_from_its_newest_announce() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(2);
    on(&mut b, NOW);
    announces(&mut b, NOW);
    a.register(&aspect(), NOW);
    on(&mut a, NOW);
    let with_field: Vec<Vec<u8>> = std::iter::from_fn(|| a.next_frame(NOW))
        .map(|f| f.1)
        .collect();
    for bytes in &with_field {
        b.receive(LINK, bytes, NOW);
    }
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::GROUPS);
    // a stops offering it: its next announce, newer, has no field.
    a.set_kouneli_mode(Capabilities::NONE, NOW);
    let later = Millis(NOW.0 + ANNOUNCE_INTERVAL.0);
    a.tick(later);
    pump(&mut a, &mut b);
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::NONE);
    // A replay of the older announce, with the field, rolls nothing back.
    for bytes in &with_field {
        b.receive(LINK, bytes, later);
    }
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::NONE);
}

#[test]
fn a_node_with_kouneli_mode_off_reads_no_capabilities() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(2);
    a.register(&aspect(), NOW);
    on(&mut a, NOW);
    pump(&mut a, &mut b);
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::NONE);
}

#[test]
fn a_path_request_for_kouneli_node_is_answered_with_a_freshly_signed_announce() {
    let (mut a, _) = engine(1);
    let node = on(&mut a, NOW);
    let first = announces(&mut a, NOW);
    let later = Millis(NOW.0 + 60_000);
    let request = PathRequest::new(node, None, [7; 16]).encode();
    a.receive(LINK, &request, later);
    let answer = announces(&mut a, later);
    assert_eq!(answer.len(), 1);
    let (interface, destination, _, context, emitted) = answer[0].clone();
    assert_eq!(
        (interface, destination, context),
        (LINK, node, CONTEXT_PATH_RESPONSE)
    );
    assert!(
        emitted > first[0].4,
        "signed afresh, not the copy sent before"
    );
}

#[test]
fn messages_to_kouneli_node_of_unknown_type_or_version_are_dropped_counted_and_kept_from_streams() {
    // As single packets, and over a link to ami.node.
    for links in [false, true] {
        let (mut a, _) = engine(1);
        let (mut b, b_inboxes) = engine(2);
        a.set_open_links(links);
        let node = on(&mut b, NOW);
        // An application that tries to listen on ami.node hears nothing.
        let listening: Inbound = b_inboxes.stream(node, &node_aspect());
        pump(&mut b, &mut a);
        for message in [
            vec![MESSAGE_VERSION, 0xee, 1, 2],
            vec![MESSAGE_VERSION + 1, 1],
            vec![],
        ] {
            a.send(&node, Priority::Bulk, &message, NOW).unwrap();
            for _ in 0..3 {
                pump(&mut a, &mut b);
                pump(&mut b, &mut a);
            }
        }
        assert!(
            b.kouneli_mode_dropped() >= 3,
            "links {links}: {}",
            b.kouneli_mode_dropped()
        );
        assert!(listening.try_recv().is_none(), "links {links}");
    }
}

fn node_announce(node: &mut Engine, now: Millis) -> Vec<u8> {
    let destination = node.kouneli_node().unwrap();
    std::iter::from_fn(|| node.next_frame(now))
        .map(|(_, bytes)| bytes)
        .find(|bytes| {
            let packet = Packet::parse(bytes, MTU).unwrap();
            packet.flags.packet_type == PacketType::Announce && packet.destination == destination
        })
        .unwrap()
}

#[test]
fn an_application_cant_register_kouneli_node() {
    let (mut a, _) = engine(1);
    let node = a.register(&node_aspect(), NOW);
    assert!(!a.is_local(&node));
    assert!(announces(&mut a, NOW).is_empty());
    assert_eq!(on(&mut a, NOW), node);
    a.set_kouneli_mode(Capabilities::NONE, NOW);
    assert!(!a.is_local(&node));
}

#[test]
fn turned_on_before_any_interface_kouneli_node_is_announced_on_the_first() {
    let inboxes = kouneli_core::Inboxes::new(kouneli_core::InboundConfig::default());
    let mut a = Engine::new(
        common::keys(1),
        kouneli_route::RouterConfig::default(),
        inboxes,
    )
    .unwrap();
    let node = on(&mut a, NOW);
    assert!(a.open_interface(LINK, 10_000_000, false, NOW));
    assert_eq!(a.next_wake(), Millis(0));
    a.tick(NOW);
    let sent = announces(&mut a, NOW);
    assert_eq!(sent.iter().map(|s| s.1).collect::<Vec<_>>(), [node]);
    let six_hours = Millis(NOW.0 + u64::try_from(NODE_ANNOUNCE_INTERVAL.as_millis()).unwrap());
    assert_eq!(a.next_wake(), six_hours, "nothing due until the timer");
    a.tick(NOW);
    assert!(announces(&mut a, NOW).is_empty(), "once");
}

#[test]
fn turning_kouneli_mode_off_tells_peers_and_stops_answering_for_kouneli_node() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(2);
    on(&mut b, NOW);
    announces(&mut b, NOW);
    let to = a.register(&aspect(), NOW);
    let node = on(&mut a, NOW);
    pump(&mut a, &mut b);
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::GROUPS);
    a.set_kouneli_mode(Capabilities::NONE, NOW);
    let told = announces(&mut a, NOW);
    assert_eq!(
        told.iter()
            .map(|s| (s.1, s.2.is_empty()))
            .collect::<Vec<_>>(),
        [(to, true)]
    );
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.set_kouneli_mode(Capabilities::NONE, NOW);
    pump(&mut a, &mut b);
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::NONE);
    a.receive(LINK, &PathRequest::new(node, None, [3; 16]).encode(), NOW);
    assert!(
        announces(&mut a, NOW).is_empty(),
        "no answer for ami.node when off"
    );
}

#[test]
fn kouneli_nodes_own_old_announce_heard_back_gives_it_no_path_to_itself() {
    let (mut a, _) = engine(1);
    on(&mut a, NOW);
    let old = node_announce(&mut a, NOW);
    let node = a.kouneli_node().unwrap();
    a.set_kouneli_mode(Capabilities::NONE, NOW);
    a.receive(LINK, &old, NOW);
    assert!(!a.knows_path(&node, NOW));
}

#[test]
fn answers_for_kouneli_node_keep_the_per_interface_limit_and_reuse_a_fresh_one() {
    let (mut a, _) = engine(1);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    let node = on(&mut a, NOW);
    announces(&mut a, NOW);
    let later = Millis(NOW.0 + 60_000);
    let ask = |tag| PathRequest::new(node, None, [tag; 16]).encode();
    a.receive(LINK, &ask(1), later);
    a.receive(LINK, &ask(2), later);
    let on_link = announces(&mut a, later);
    assert_eq!(on_link.len(), 1, "one answer a minute on an interface");
    // Asked on another interface within the minute: the same announce.
    a.receive(OTHER, &ask(3), later);
    let on_other = announces(&mut a, later);
    assert_eq!((on_other.len(), on_other[0].0), (1, OTHER));
    assert_eq!(on_other[0].4, on_link[0].4, "reused, not signed again");
    // A minute after it was signed, an answer is signed afresh.
    let minute = Millis(later.0 + 60_000);
    let fresh_iface = InterfaceId::new(3);
    assert!(a.open_interface(fresh_iface, 10_000_000, false, minute));
    announces(&mut a, minute);
    a.receive(fresh_iface, &ask(4), minute);
    let after = announces(&mut a, minute);
    assert!(after[0].4 > on_link[0].4, "signed again after a minute");
}

#[test]
fn a_peer_whose_path_expired_takes_the_fresh_answer() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(2);
    let node = on(&mut a, NOW);
    let first = node_announce(&mut a, NOW);
    b.receive(LINK, &first, NOW);
    assert!(b.knows_path(&node, NOW));
    // b's path expires, but the announce stays in its duplicate cache.
    let expired = Millis(NOW.0 + kouneli_route::RouterConfig::default().path_expiry.0 + 1);
    b.tick(expired);
    b.receive(LINK, &first, expired);
    assert!(
        !b.knows_path(&node, expired),
        "a copy of the old one is a duplicate"
    );
    a.receive(
        LINK,
        &PathRequest::new(node, None, [9; 16]).encode(),
        expired,
    );
    for (_, bytes) in std::iter::from_fn(|| a.next_frame(expired)) {
        b.receive(LINK, &bytes, expired);
    }
    assert!(b.knows_path(&node, expired));
}
