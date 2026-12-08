//! A change to announce data goes out at once, within the node's pace
//! (spec §12, ADR 0018 decision 4, D126): a burst of 5 fresh signatures,
//! then one a minute, taken by every announce the node signs. Changes that
//! wait go out together.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "the pair helpers are shared")]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use common::{NOW, aspect, engine};
use kouneli_core::Backend;
use kouneli_node::{Engine, NodeBackend};
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination, InterfaceId};
use kouneli_wire::{Announce, NameHash, Packet, PacketType};

/// A minute: the pace's refill.
const MINUTE: Millis = Millis(60_000);

/// The announces waiting at `node`: their destination and app data.
fn announces(node: &mut Engine, now: Millis) -> Vec<(Destination, Vec<u8>)> {
    std::iter::from_fn(|| node.next_frame(now))
        .filter_map(|(_, bytes)| {
            let packet = Packet::parse(&bytes, MTU).unwrap();
            (packet.flags.packet_type == PacketType::Announce).then(|| {
                let announce = Announce::parse(&packet).unwrap().verify().unwrap();
                (announce.destination(), announce.app_data().to_vec())
            })
        })
        .collect()
}

fn data(bytes: &'static [u8]) -> Bytes {
    Bytes::from_static(bytes)
}

#[test]
fn a_change_to_a_registered_destination_is_announced_at_once() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    announces(&mut a, NOW);
    a.set_announce_data(&aspect(), data(b"new"), NOW).unwrap();
    assert_eq!(announces(&mut a, NOW), [(to, b"new".to_vec())]);
    a.set_announce_data(&aspect(), Bytes::new(), NOW).unwrap();
    assert_eq!(announces(&mut a, NOW), [(to, Vec::new())], "clearing");
}

#[test]
fn the_change_goes_out_on_every_interface() {
    let (mut a, _) = engine(1);
    assert!(a.open_interface(InterfaceId::new(2), 10_000_000, false, NOW));
    a.register(&aspect(), NOW);
    announces(&mut a, NOW);
    a.set_announce_data(&aspect(), data(b"new"), NOW).unwrap();
    let mut on: Vec<InterfaceId> = std::iter::from_fn(|| a.next_frame(NOW))
        .map(|(interface, _)| interface)
        .collect();
    on.sort();
    assert_eq!(on, [common::LINK, InterfaceId::new(2)]);
}

#[test]
fn the_same_data_again_or_no_destination_yet_signs_nothing() {
    let (mut a, _) = engine(1);
    a.set_announce_data(&aspect(), data(b"early"), NOW).unwrap();
    assert_eq!(announces(&mut a, NOW), [], "not registered yet");
    a.register(&aspect(), NOW);
    announces(&mut a, NOW);
    a.set_announce_data(&aspect(), data(b"early"), NOW).unwrap();
    assert_eq!(announces(&mut a, NOW), [], "unchanged");
    let other = Aspect::new("ithrane.other").unwrap();
    a.set_announce_data(&other, Bytes::new(), NOW).unwrap();
    assert_eq!(announces(&mut a, NOW), [], "nothing held to clear");
}

#[test]
fn past_the_burst_changes_wait_a_minute_and_go_out_together() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    for change in [b"1", b"2", b"3", b"4"] {
        a.set_announce_data(&aspect(), data(change), NOW).unwrap();
    }
    assert_eq!(announces(&mut a, NOW).len(), 5, "registering, then 4");
    a.set_announce_data(&aspect(), data(b"5"), NOW).unwrap();
    a.set_announce_data(&aspect(), data(b"6"), NOW).unwrap();
    assert_eq!(announces(&mut a, NOW), [], "the burst is spent");
    let due = Millis(NOW.0 + MINUTE.0);
    assert_eq!(a.next_wake(), due);
    let early = Millis(due.0 - 1);
    a.tick(early);
    assert_eq!(announces(&mut a, early), []);
    a.tick(due);
    assert_eq!(announces(&mut a, due), [(to, b"6".to_vec())]);
    let later = Millis(due.0 + MINUTE.0);
    a.tick(later);
    assert_eq!(announces(&mut a, later), [], "sent once");
}

#[test]
fn every_announce_the_node_signs_takes_from_the_pace() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    for id in 2..=5 {
        assert!(a.open_interface(InterfaceId::new(id), 10_000_000, false, NOW));
    }
    announces(&mut a, NOW);
    a.set_announce_data(&aspect(), data(b"new"), NOW).unwrap();
    assert_eq!(announces(&mut a, NOW), [], "5 signed already");
    let due = Millis(NOW.0 + MINUTE.0);
    a.tick(due);
    let sent = announces(&mut a, due);
    assert_eq!(sent.len(), 5, "on each of the 5 interfaces");
    assert!(sent.iter().all(|got| *got == (to, b"new".to_vec())));
}

#[test]
fn the_periodic_announce_carries_a_waiting_change_and_ends_its_wait() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    for change in [b"1", b"2", b"3", b"4", b"5"] {
        a.set_announce_data(&aspect(), data(change), NOW).unwrap();
    }
    announces(&mut a, NOW);
    let periodic = Millis(NOW.0 + kouneli_node::ANNOUNCE_INTERVAL.0);
    // Ticking only when the interval is up: the periodic announce comes
    // first and carries the change, so no second one follows.
    a.tick(periodic);
    assert_eq!(announces(&mut a, periodic), [(to, b"5".to_vec())]);
}

#[test]
fn the_backend_announces_a_change_and_tells_its_driver() {
    let (a, _) = engine(1);
    let told = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&told);
    let backend = NodeBackend::new(a, || NOW).with_notify(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let to = backend.register(&aspect());
    announces(&mut backend.engine(), NOW);
    let before = told.load(Ordering::Relaxed);
    backend.set_announce_data(&aspect(), data(b"new")).unwrap();
    assert_eq!(told.load(Ordering::Relaxed), before + 1);
    assert_eq!(
        announces(&mut backend.engine(), NOW),
        [(to, b"new".to_vec())]
    );
}

#[test]
fn signing_while_the_pace_is_empty_runs_up_no_debt() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    for n in 0..7 {
        a.register(&Aspect::new(&format!("ithrane.more{n}")).unwrap(), NOW);
    }
    announces(&mut a, NOW);
    a.set_announce_data(&aspect(), data(b"new"), NOW).unwrap();
    let due = Millis(NOW.0 + MINUTE.0);
    assert_eq!(a.next_wake(), due, "8 signed, but only 5 counted");
    a.tick(due);
    assert_eq!(announces(&mut a, due), [(to, b"new".to_vec())]);
}

#[test]
fn after_an_idle_hour_the_burst_is_still_5() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    let idle = Millis(NOW.0 + 60 * MINUTE.0);
    a.tick(idle);
    announces(&mut a, idle);
    for change in [b"1", b"2", b"3", b"4", b"5"] {
        a.set_announce_data(&aspect(), data(change), idle).unwrap();
    }
    assert_eq!(announces(&mut a, idle).len(), 4, "the timer took one");
    a.set_announce_data(&aspect(), data(b"6"), idle).unwrap();
    assert_eq!(announces(&mut a, idle), [], "the 6th waits");
    let due = Millis(idle.0 + MINUTE.0);
    a.tick(due);
    assert_eq!(announces(&mut a, due), [(to, b"6".to_vec())]);
}

#[test]
fn waiting_changes_go_out_in_the_order_they_were_made() {
    let (mut a, _) = engine(1);
    let first = Aspect::new("ithrane.first").unwrap();
    let second = Aspect::new("ithrane.second").unwrap();
    let to_first = a.register(&first, NOW);
    let to_second = a.register(&second, NOW);
    for change in [b"1", b"2", b"3"] {
        a.set_announce_data(&first, data(change), NOW).unwrap();
    }
    announces(&mut a, NOW);
    // Whichever name sorts first, the one changed first goes first.
    let (early, late) = if NameHash::of(&first).as_bytes() > NameHash::of(&second).as_bytes() {
        ((&first, to_first), (&second, to_second))
    } else {
        ((&second, to_second), (&first, to_first))
    };
    a.set_announce_data(early.0, data(b"early"), NOW).unwrap();
    a.set_announce_data(late.0, data(b"late"), NOW).unwrap();
    a.set_announce_data(early.0, data(b"early again"), NOW)
        .unwrap();
    let due = Millis(NOW.0 + MINUTE.0);
    a.tick(due);
    assert_eq!(announces(&mut a, due), [(early.1, b"early again".to_vec())]);
    let next = Millis(due.0 + MINUTE.0);
    a.tick(next);
    assert_eq!(announces(&mut a, next), [(late.1, b"late".to_vec())]);
}

#[test]
fn a_new_interface_alone_doesnt_end_a_changes_wait() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    for change in [b"1", b"2", b"3", b"4", b"5"] {
        a.set_announce_data(&aspect(), data(change), NOW).unwrap();
    }
    announces(&mut a, NOW);
    assert!(a.open_interface(InterfaceId::new(2), 10_000_000, false, NOW));
    announces(&mut a, NOW);
    let due = Millis(NOW.0 + MINUTE.0);
    a.tick(due);
    let mut on: Vec<_> = std::iter::from_fn(|| a.next_frame(due))
        .map(|(interface, _)| interface)
        .collect();
    on.sort();
    assert_eq!(
        on,
        [common::LINK, InterfaceId::new(2)],
        "{to:?} again on both"
    );
}
