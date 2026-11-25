//! Emission times of the node's own announces (spec §8, invariant ROUTE-2,
//! decision register D58): each later than the last, from the driver's
//! clock or, when that is behind or unset, from the last time stored. A
//! driver that keeps the times gets no frames until the latest is stored.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the helpers are shared; these tests take frames themselves"
)]
mod common;

use kouneli_core::{InboundConfig, Inboxes};
use kouneli_node::{ANNOUNCE_INTERVAL, EMISSION_RESERVE as RESERVE, Engine};
use kouneli_route::Millis;
use kouneli_route::RouterConfig;
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::{Announce, EMISSION_TIME_MAX, Packet, PacketType};
use common::{LINK, NOW, aspect, engine, keys};

/// A Unix time the reference was seen announcing at (ADR 0004).
const UNIX: u64 = 1_794_928_956;

const OTHER: InterfaceId = InterfaceId::new(2);

/// The emission times of the announces `node` has waiting at `now`.
fn times(node: &mut Engine, now: Millis) -> Vec<u64> {
    std::iter::from_fn(|| node.next_frame(now))
        .filter_map(|(_, bytes)| {
            let packet = Packet::parse(&bytes, MTU).unwrap();
            (packet.flags.packet_type == PacketType::Announce)
                .then(|| Announce::parse(&packet).unwrap().verify().unwrap())
                .map(|announce| announce.emission_time())
        })
        .collect()
}

/// Stores whatever `node` asks to, as a driver does before taking frames,
/// and returns it.
fn store(node: &mut Engine) -> Option<u64> {
    let time = node.emission_to_store()?;
    node.emission_stored(time);
    Some(time)
}

/// A node with this clock, if any, that keeps its times and last stored
/// `stored`: one just restarted.
fn restarted(clock: Option<u64>, stored: u64) -> Engine {
    let (mut node, _) = engine(1);
    if let Some(unix) = clock {
        node.set_unix_time(NOW, unix);
    }
    node.keep_emission_times(stored);
    node
}

#[test]
fn route_2_each_announce_is_later_than_the_last_even_after_a_restart() {
    let mut node = restarted(Some(UNIX), 0);
    node.register(&aspect(), NOW);
    // Nothing leaves until a time no earlier than the one it carries is
    // stored: a reserve ahead of it.
    assert_eq!(node.next_frame(NOW), None);
    assert_eq!(store(&mut node), Some(UNIX + RESERVE));
    assert_eq!(store(&mut node), None);
    assert_eq!(times(&mut node, NOW), [UNIX]);
    // Another in the same second is still later, and within the reserve.
    assert!(node.open_interface(OTHER, 10_000_000, false, NOW));
    assert_eq!(store(&mut node), None);
    assert_eq!(times(&mut node, NOW), [UNIX + 1]);
    // The periodic one follows the clock, past the reserve.
    let due = NOW.saturating_add(ANNOUNCE_INTERVAL);
    node.tick(due);
    let periodic = UNIX + ANNOUNCE_INTERVAL.0 / 1_000;
    assert_eq!(store(&mut node), Some(periodic + RESERVE));
    assert_eq!(times(&mut node, due), [periodic, periodic]);
    // Restarted within the same second, it goes on from what was stored.
    let stored = periodic + RESERVE;
    let mut again = restarted(Some(periodic), stored);
    again.register(&aspect(), NOW);
    assert_eq!(store(&mut again), Some(stored + 1 + RESERVE));
    assert_eq!(times(&mut again, NOW), [stored + 1]);
}

#[test]
fn route_2_a_clock_behind_the_stored_time_still_counts_on() {
    let mut behind = restarted(Some(UNIX), UNIX + 1_000);
    behind.register(&aspect(), NOW);
    assert_eq!(store(&mut behind), Some(UNIX + 1_001 + RESERVE));
    assert_eq!(times(&mut behind, NOW), [UNIX + 1_001]);
    // With no clock at all, it counts on from the stored time.
    let mut unset = restarted(None, 5);
    unset.register(&aspect(), NOW);
    assert_eq!(store(&mut unset), Some(6 + RESERVE));
    assert_eq!(times(&mut unset, NOW), [6]);
    // The largest time 5 bytes hold is still used, and stored without a
    // reserve past it; past it, the node stops
    // announcing rather than send a time that wraps round to an earlier one.
    let mut last = restarted(None, EMISSION_TIME_MAX - 1);
    last.register(&aspect(), NOW);
    assert_eq!(store(&mut last), Some(EMISSION_TIME_MAX));
    assert_eq!(times(&mut last, NOW), [EMISSION_TIME_MAX]);
    let mut full = restarted(None, EMISSION_TIME_MAX);
    full.register(&aspect(), NOW);
    assert_eq!(store(&mut full), None);
    assert!(times(&mut full, NOW).is_empty());
}

#[test]
fn a_node_that_keeps_no_times_never_holds_frames() {
    let (mut node, _) = engine(1);
    node.register(&aspect(), NOW);
    assert_eq!(node.emission_to_store(), None);
    assert_eq!(times(&mut node, NOW), [1]);
}

#[test]
fn held_frames_leave_no_wake_time_in_the_past() {
    // A transport node holding its own announce hears another to relay.
    let router = RouterConfig {
        transport: Some([7; 16]),
        ..RouterConfig::default()
    };
    let inboxes = Inboxes::new(InboundConfig::default());
    let mut relay = Engine::new(keys(1), router, inboxes).unwrap();
    assert!(relay.open_interface(LINK, 10_000_000, false, NOW));
    assert!(relay.open_interface(OTHER, 10_000_000, false, NOW));
    relay.keep_emission_times(0);
    relay.register(&aspect(), NOW);
    let (mut other, _) = engine(2);
    other.register(&aspect(), NOW);
    let (_, announce) = other.next_frame(NOW).unwrap();
    let later = Millis(NOW.0 + 2_000);
    relay.receive(LINK, &announce, later);
    assert_eq!(relay.next_frame(later), None);
    // Otherwise a driver would be woken again at once, for ever.
    assert!(relay.next_wake() > later, "{:?}", relay.next_wake());
}
