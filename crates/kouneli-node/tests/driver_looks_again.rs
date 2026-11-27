//! How soon a driver looks at the engine again while frames wait, whatever
//! its timers say (ADR 0014 decision 2): every driver applies the same rule,
//! so it lives here. An emission time left unstored (D58) waits for the
//! store, and frames or a relay held for a full interface (D40) wait for
//! room.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the line helpers are shared; these tests parse no packets"
)]
mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, flood, node, take, three};
use kouneli_node::{EMISSION_RETRY, Engine, ROOM_RETRY};
use kouneli_route::Millis;

/// Offers `engine`'s frames to interfaces none of which has room.
fn none_with_room(engine: &mut Engine, now: Millis) {
    assert!(engine.next_frame_where(now, |_| false).is_none());
}

#[test]
fn with_nothing_waiting_the_timers_say_when() {
    let (mut engine, _) = node(1, false);
    engine.register(&aspect(), NOW);
    take(&mut engine, BACK, NOW);
    take(&mut engine, ON, NOW);
    assert_eq!(engine.queued(), 0);
    assert_eq!(engine.look_again_within(), None);
}

#[test]
fn frames_waiting_for_room_bring_the_driver_back_soon() {
    let (mut engine, _) = node(1, false);
    engine.register(&aspect(), NOW);
    none_with_room(&mut engine, NOW);
    assert!(engine.queued() > 0);
    assert_eq!(engine.look_again_within(), Some(ROOM_RETRY));
    take(&mut engine, BACK, NOW);
    take(&mut engine, ON, NOW);
    assert_eq!(engine.look_again_within(), None, "all taken");
}

#[test]
fn a_relay_held_for_room_brings_the_driver_back_soon() {
    let (mut line, _, _) = three();
    let (mut c, _) = node(5, false);
    c.register(&aspect(), NOW);
    line[1].receive(ON, &take(&mut c, BACK, NOW).remove(0), LATER);
    // The budget covers the relay, but its interface is full.
    assert!(line[1].next_frame_where(LATER, |id| id != BACK).is_none());
    assert!(line[1].relays_held());
    assert_eq!(line[1].queued(), 0, "held as a relay, not queued");
    assert_eq!(line[1].look_again_within(), Some(ROOM_RETRY));
    flood(&mut line, LATER);
    assert_eq!(line[1].look_again_within(), None);
}

#[test]
fn an_emission_time_left_unstored_waits_for_the_store_not_for_room() {
    let (mut engine, _) = node(1, false);
    engine.keep_emission_times(0);
    engine.register(&aspect(), NOW);
    // The driver's write failed: frames wait, and room doesn't help.
    assert!(engine.emission_to_store().is_some());
    assert!(engine.next_frame(NOW).is_none());
    assert!(engine.queued() > 0);
    assert_eq!(engine.look_again_within(), Some(EMISSION_RETRY));
    let time = engine.emission_to_store().unwrap();
    engine.emission_stored(time);
    assert_eq!(engine.look_again_within(), Some(ROOM_RETRY), "now frames");
}
