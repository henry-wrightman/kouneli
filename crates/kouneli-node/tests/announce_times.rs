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

use bytes::Bytes;
use common::{LINK, NOW, aspect, engine, keys};
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_mode::Capabilities;
use kouneli_node::{
    ANNOUNCE_INTERVAL, EMISSION_RESERVE as RESERVE, Engine, OPEN_ANNOUNCE_BURST as BURST,
};
use kouneli_route::Millis;
use kouneli_route::RouterConfig;
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::{Announce, EMISSION_TIME_MAX, Packet, PacketType};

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

/// Opens interface `id` at `now`, stores what the node asks, and returns
/// the times of the announces it then sends.
fn open(node: &mut Engine, id: u32, now: Millis) -> (bool, Vec<u64>) {
    assert!(node.open_interface(InterfaceId::new(id), 10_000_000, false, now));
    let stored = store(node).is_some();
    (stored, times(node, now))
}

#[test]
fn interfaces_opening_fast_dont_run_emission_times_ahead() {
    let mut node = restarted(Some(UNIX), 0);
    node.register(&aspect(), NOW);
    let mut stores = usize::from(store(&mut node).is_some());
    assert_eq!(times(&mut node, NOW), [UNIX]);
    // A peer connects and leaves 1,000 times within one second (D133).
    let mut last = UNIX;
    for id in 10..1_010 {
        let (stored, sent) = open(&mut node, id, NOW);
        stores += usize::from(stored);
        assert_eq!(sent.len(), 1, "each interface still gets an announce");
        assert!(sent[0] >= last && sent[0] <= UNIX + BURST, "{sent:?}");
        last = sent[0];
        node.close_interface(InterfaceId::new(id));
    }
    assert_eq!(last, UNIX + BURST, "the burst signs fresh, then none");
    assert!(stores <= 2, "{stores} stores");
    // A second on, one more interface gets a fresh announce.
    let later = Millis(NOW.0 + 1_000);
    assert_eq!(open(&mut node, 5, later).1, [UNIX + BURST + 1]);
    assert_eq!(open(&mut node, 6, later).1, [UNIX + BURST + 1]);
}

#[test]
fn a_clock_behind_the_stored_time_still_signs_for_interfaces_that_open() {
    let mut node = restarted(Some(UNIX), UNIX + 100_000);
    node.register(&aspect(), NOW);
    let _ = store(&mut node);
    assert_eq!(times(&mut node, NOW), [UNIX + 100_001]);
    assert_eq!(open(&mut node, 10, NOW).1, [UNIX + 100_002]);
}

#[test]
fn an_interface_that_opens_never_gets_data_since_changed() {
    let mut node = restarted(Some(UNIX), 0);
    node.register(&aspect(), NOW);
    let _ = store(&mut node);
    for id in 10..80 {
        let _ = open(&mut node, id, NOW);
        node.close_interface(InterfaceId::new(id));
    }
    // The pace for data is spent too, so the change waits; an interface
    // that opens meanwhile gets it freshly signed, not the old announce.
    node.set_announce_data(&aspect(), Bytes::from_static(b"new"), NOW)
        .unwrap();
    assert!(times(&mut node, NOW).is_empty(), "the change waits");
    assert!(node.open_interface(InterfaceId::new(5), 10_000_000, false, NOW));
    let _ = store(&mut node);
    let (_, bytes) = node.next_frame(NOW).unwrap();
    let packet = Packet::parse(&bytes, MTU).unwrap();
    let announce = Announce::parse(&packet).unwrap().verify().unwrap();
    assert_eq!(announce.app_data(), b"new");
    assert_eq!(announce.emission_time(), UNIX + BURST + 1);
}

#[test]
fn an_interface_that_opens_never_gets_an_old_kouneli_mode_field() {
    let mut node = restarted(Some(UNIX), 0);
    let to = node.register(&aspect(), NOW);
    let _ = store(&mut node);
    for id in 10..80 {
        let _ = open(&mut node, id, NOW);
        node.close_interface(InterfaceId::new(id));
    }
    let _ = times(&mut node, NOW);
    // The field goes on every announce, so an interface that opens signs
    // afresh with it, past the pace (D133).
    node.set_kouneli_mode(Capabilities::GROUPS, NOW);
    let _ = store(&mut node);
    let _ = times(&mut node, NOW);
    let field = |node: &mut Engine, id| {
        assert!(node.open_interface(InterfaceId::new(id), 10_000_000, false, NOW));
        let _ = store(node);
        std::iter::from_fn(|| node.next_frame(NOW))
            .filter_map(|(_, bytes)| {
                let packet = Packet::parse(&bytes, MTU).unwrap();
                let announce = Announce::parse(&packet).unwrap().verify().unwrap();
                (announce.destination() == to).then(|| {
                    let field = announce.app_data().starts_with(b"\0ami");
                    (announce.emission_time(), field)
                })
            })
            .collect::<Vec<_>>()
    };
    let fresh = field(&mut node, 5);
    assert!(
        fresh.len() == 1 && fresh[0].0 > UNIX + BURST && fresh[0].1,
        "{fresh:?}"
    );
    // Offering the same again forgets nothing, so the next is reused.
    node.set_kouneli_mode(Capabilities::GROUPS, NOW);
    assert_eq!(field(&mut node, 6), fresh);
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
