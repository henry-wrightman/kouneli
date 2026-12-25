//! What bounds forwarding (decision register D39): the arrival interface's
//! budget, the cache of forwarded packets, the `bulk` queue, and when a
//! relayed announce wakes the driver.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_node::{FORWARDED_MAX, INBOUND_PACKETS_PER_SECOND_FAST};
use kouneli_route::{DEFAULT_RELAY_MAX_AGE, Millis};
use kouneli_types::Priority;
use kouneli_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use kouneli_wire::PacketType;

mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, flood, node, parse, take, three, through, transport_id};

fn at(ms: u64) -> Millis {
    Millis(LATER.0.checked_add(ms).unwrap())
}

#[test]
fn res_1_forwarding_counts_against_the_arrival_interfaces_budget() {
    let (mut line, _, to) = three();
    let via = Some(transport_id(2));
    let budget = usize::try_from(INBOUND_PACKETS_PER_SECOND_FAST).unwrap();
    // One flow alone gets all but the tenth kept for others' first
    // packets (ADR 0020).
    let kept = budget - budget / 10;
    // Taken as they come, so the outbound queue's limit doesn't count.
    let forwarded: usize = (0..=budget)
        .map(|n| {
            let payload = n.to_le_bytes();
            line[1].receive(BACK, &through(to, via, 0, &payload), at(0));
            take(&mut line[1], ON, at(0)).len()
        })
        .sum();
    assert_eq!(forwarded, kept);
    line[1].receive(BACK, &through(to, via, 0, &budget.to_le_bytes()), at(1_000));
    assert_eq!(
        take(&mut line[1], ON, at(1_000)).len(),
        1,
        "dropped, not remembered"
    );
}

#[test]
fn res_1_the_forwarded_cache_stays_within_its_limit() {
    let (mut line, _, to) = three();
    let via = Some(transport_id(2));
    let first = through(to, via, 0, &0_usize.to_le_bytes());
    for n in 0..=FORWARDED_MAX {
        // Within the arrival budget that one flow gets: 90 a second.
        let now = at(u64::try_from(n).unwrap().checked_mul(12).unwrap());
        line[1].receive(BACK, &through(to, via, 0, &n.to_le_bytes()), now);
        assert_eq!(take(&mut line[1], ON, now).len(), 1);
    }
    assert_eq!(line[1].forwarded(), FORWARDED_MAX);
    // The oldest was forgotten, so a copy of it goes out again.
    let end = at(u64::try_from(FORWARDED_MAX)
        .unwrap()
        .checked_mul(24)
        .unwrap());
    line[1].receive(BACK, &first, end);
    assert_eq!(take(&mut line[1], ON, end).len(), 1);
}

#[test]
fn res_1_forwarded_packets_fill_at_most_their_share_of_the_bulk_queue() {
    let (mut line, _, to) = three();
    let via = Some(transport_id(2));
    let share = OUTBOUND_QUEUE_PER_CLASS - OUTBOUND_QUEUE_PER_CLASS / 4;
    for n in 0..=share {
        let now = at(u64::try_from(n).unwrap().checked_mul(12).unwrap());
        line[1].receive(BACK, &through(to, via, 0, &n.to_le_bytes()), now);
    }
    assert_eq!(line[1].queued(), share);
    assert_eq!(
        line[1].forwarded(),
        share,
        "the refused one isn't remembered"
    );
    let later = at(12_000);
    assert_eq!(take(&mut line[1], ON, later).len(), share);
    line[1].receive(BACK, &through(to, via, 0, &share.to_le_bytes()), later);
    assert_eq!(take(&mut line[1], ON, later).len(), 1, "a retry goes out");
}

#[test]
fn forwarded_packets_wait_behind_the_relays_own_traffic() {
    let (mut line, _, to) = three();
    line[1].receive(BACK, &through(to, Some(transport_id(2)), 0, b"x"), LATER);
    line[1].set_open_links(false);
    line[1].send(&to, Priority::Sync, b"own", LATER).unwrap();
    let frames = take(&mut line[1], ON, LATER);
    assert_eq!(frames.len(), 2);
    assert_eq!(parse(&frames[1]).payload, b"x", "forwarded traffic is bulk");
    // So the relay's own bulk traffic shares the queue with it, in order.
    line[1].receive(BACK, &through(to, Some(transport_id(2)), 0, b"y"), LATER);
    line[1].send(&to, Priority::Bulk, b"own", LATER).unwrap();
    assert_eq!(parse(&take(&mut line[1], ON, LATER)[0]).payload, b"y");
}

#[test]
fn a_driver_wakes_when_a_relayed_announce_is_due() {
    let (mut r, _) = node(2, true);
    let (mut b, _) = node(3, false);
    b.register(&aspect(), NOW);
    let announce = take(&mut b, BACK, NOW).remove(0);
    let idle = r.next_wake();
    assert_eq!(r.relays_waiting(), 0);
    r.receive(ON, &announce, NOW);
    assert_eq!(r.relays_waiting(), 1);
    assert!(
        take(&mut r, BACK, NOW).is_empty(),
        "the budget starts empty"
    );
    let due = r.next_wake();
    assert!(due > NOW && due < idle);
    assert!(!r.relays_held(), "waiting on its budget, not for room");
    let early = Millis(due.0.checked_sub(1).unwrap());
    assert!(take(&mut r, BACK, early).is_empty());
    let sent = take(&mut r, BACK, due);
    assert_eq!(parse(&sent[0]).flags.packet_type, PacketType::Announce);
    assert_eq!((r.relays_waiting(), r.next_wake()), (0, idle));
}

#[test]
fn a_relay_waiting_only_for_room_is_left_to_the_driver() {
    let (mut line, _, _) = three();
    let (mut c, _) = node(5, false);
    let to_c = c.register(&aspect(), NOW);
    line[1].receive(ON, &take(&mut c, BACK, NOW).remove(0), LATER);
    // The budget covers the relay, but its interface is full.
    let full = |interface| interface != BACK;
    assert!(line[1].next_frame_where(LATER, full).is_none());
    assert_eq!(line[1].relays_waiting(), 1);
    assert!(line[1].relays_held(), "the driver retries when it has room");
    assert!(line[1].next_wake() > LATER, "no wake in the past");
    flood(&mut line, LATER);
    assert!(line[0].knows_path(&to_c, LATER));
    assert!(!line[1].relays_held());
}

#[test]
fn a_relay_held_past_its_age_is_dropped() {
    let (mut line, _, _) = three();
    let (mut c, _) = node(5, false);
    c.register(&aspect(), NOW);
    line[1].receive(ON, &take(&mut c, BACK, NOW).remove(0), LATER);
    let full = |interface| interface != BACK;
    assert!(line[1].next_frame_where(LATER, full).is_none());
    assert!(line[1].relays_held());
    // Its interface never had room, but it can't keep the driver polling.
    let stale = Millis(LATER.0.checked_add(DEFAULT_RELAY_MAX_AGE.0).unwrap());
    assert!(line[1].next_frame_where(stale, full).is_none());
    assert_eq!(line[1].relays_waiting(), 0);
    assert!(!line[1].relays_held());
}
