//! Transport nodes passing on path requests they can't answer, and the
//! answers back (spec §8, decision register D46): a sender two relays from
//! a destination asks, the nearer relay passes the request on, the farther
//! answers, and the nearer answers the sender.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the line helpers are shared; these tests build their own line and need no data packets"
)]
mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, flood, node, parse, take, transport_id};
use kouneli_core::Inboxes;
use kouneli_node::{
    Engine, PATH_REQUEST_INTERVAL, PATH_REQUESTS_PASSED_ON_IN_ALL_PER_MINUTE,
    PATH_REQUESTS_PASSED_ON_PER_MINUTE,
};
use kouneli_route::Millis;
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{Destination, InterfaceId, Priority, SendError};
use kouneli_wire::{CONTEXT_PATH_RESPONSE, Packet, PacketType, PathRequest};

/// A third interface on the first relay.
const OTHER: InterfaceId = InterfaceId::new(3);

/// A, a relay, a second relay and B, where only the second relay heard B's
/// announce. The first relay is a transport node unless `transport` is
/// false.
fn line(transport: bool) -> (Vec<Engine>, Inboxes, Destination) {
    let (a, _) = node(1, false);
    let (r1, _) = node(2, transport);
    let (mut r2, _) = node(4, true);
    let (mut b, b_inboxes) = node(3, false);
    let to = b.register(&aspect(), NOW);
    for bytes in take(&mut b, BACK, NOW) {
        r2.receive(ON, &bytes, NOW);
    }
    take(&mut r2, BACK, LATER);
    (vec![a, r1, r2, b], b_inboxes, to)
}

/// Moves what `line[from]` has for `out` to `line[to]` at `now`, and
/// returns it.
fn hop(line: &mut [Engine], from: usize, out: InterfaceId, to: usize, now: Millis) -> Vec<Vec<u8>> {
    let frames = take(&mut line[from], out, now);
    let into = if out == ON { BACK } else { ON };
    for bytes in &frames {
        line[to].receive(into, bytes, now);
    }
    frames
}

fn requests(frames: &[Vec<u8>]) -> Vec<PathRequest> {
    frames
        .iter()
        .filter_map(|bytes| PathRequest::parse(&parse(bytes)).ok())
        .collect()
}

/// The path responses among `frames`: their destinations and the
/// transport node they lead through.
fn answers(frames: &[Vec<u8>]) -> Vec<(Destination, Option<[u8; 16]>)> {
    frames
        .iter()
        .map(|bytes| parse(bytes))
        .filter(|packet| {
            packet.flags.packet_type == PacketType::Announce
                && packet.context == CONTEXT_PATH_RESPONSE
        })
        .map(|packet| (packet.destination, packet.transport_id))
        .collect()
}

fn request(to: Destination, tag: u8) -> Vec<u8> {
    PathRequest::new(to, None, [tag; 16]).encode()
}

fn unknown(n: usize) -> Destination {
    let mut bytes = [0xD0; 16];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    Destination::from_bytes(bytes)
}

fn after(base: Millis, by: Millis) -> Millis {
    base.saturating_add(by)
}

#[test]
fn a_sender_two_relays_away_asks_and_the_answer_comes_back() {
    let (mut line, b_inboxes, to) = line(true);
    let stream = b_inboxes.stream(to, &aspect());
    assert_eq!(
        line[0].send(&to, Priority::Bulk, b"m", LATER).err(),
        Some(SendError::NoPath),
    );
    let asked = requests(&hop(&mut line, 0, ON, 1, LATER));
    let onward = requests(&hop(&mut line, 1, ON, 2, LATER));
    assert_eq!(onward.len(), 1);
    assert_eq!(onward[0].destination(), to);
    assert_eq!(onward[0].tag(), asked[0].tag(), "the same request");
    assert_eq!(onward[0].transport_id(), Some(transport_id(2)));
    assert_eq!(onward[0].hops(), 1);
    let back = hop(&mut line, 2, BACK, 1, LATER);
    assert_eq!(answers(&back), [(to, Some(transport_id(4)))]);
    let answer = hop(&mut line, 1, BACK, 0, LATER);
    assert_eq!(answers(&answer), [(to, Some(transport_id(2)))]);
    assert!(line[0].knows_path(&to, LATER));
    line[0].send(&to, Priority::Bulk, b"m", LATER).unwrap();
    flood(&mut line, LATER);
    assert_eq!(&stream.try_recv().unwrap().payload[..], b"m");
}

#[test]
fn a_request_is_never_passed_back_out_its_own_interface() {
    let (mut line, _, to) = line(true);
    line[1].receive(BACK, &request(to, 1), LATER);
    assert!(requests(&take(&mut line[1], BACK, LATER)).is_empty());
    assert_eq!(requests(&take(&mut line[1], ON, LATER)).len(), 1);
}

#[test]
fn a_destination_is_passed_on_once_but_everyone_waiting_is_answered() {
    let (mut line, _, to) = line(true);
    // Opened with the others, so its announce budget covers the answer.
    assert!(line[1].open_interface(OTHER, 10_000_000, false, NOW));
    take(&mut line[1], OTHER, LATER);
    line[1].receive(BACK, &request(to, 1), LATER);
    line[1].receive(OTHER, &request(to, 2), LATER);
    assert_eq!(requests(&hop(&mut line, 1, ON, 2, LATER)).len(), 1);
    hop(&mut line, 2, BACK, 1, LATER);
    assert_eq!(
        answers(&take(&mut line[1], BACK, LATER)),
        [(to, Some(transport_id(2)))]
    );
    assert_eq!(
        answers(&take(&mut line[1], OTHER, LATER)),
        [(to, Some(transport_id(2)))]
    );
}

#[test]
fn an_answer_after_the_interval_is_not_sent_back() {
    let (mut line, _, to) = line(true);
    line[1].receive(BACK, &request(to, 1), LATER);
    hop(&mut line, 1, ON, 2, LATER);
    let late = after(LATER, PATH_REQUEST_INTERVAL);
    hop(&mut line, 2, BACK, 1, late);
    assert!(line[1].knows_path(&to, late));
    assert!(answers(&take(&mut line[1], BACK, late)).is_empty());
}

#[test]
fn each_interface_may_have_only_so_many_requests_passed_on_a_minute() {
    let (mut line, _, _) = line(true);
    let limit = usize::try_from(PATH_REQUESTS_PASSED_ON_PER_MINUTE).unwrap();
    let mut passed = 0;
    for n in 0..=limit {
        line[1].receive(BACK, &request(unknown(n), 1), LATER);
        passed += requests(&take(&mut line[1], ON, LATER)).len();
    }
    assert_eq!(passed, limit);
    let next = after(LATER, Millis(60_000));
    line[1].receive(BACK, &request(unknown(limit), 2), next);
    assert_eq!(requests(&take(&mut line[1], ON, next)).len(), 1);
}

#[test]
fn an_end_node_passes_nothing_on() {
    let (mut line, _, to) = line(false);
    line[1].receive(BACK, &request(to, 1), LATER);
    assert!(take(&mut line[1], ON, LATER).is_empty());
}

#[test]
fn a_path_through_a_closed_interface_is_passed_on_not_answered() {
    let (mut r, _) = node(2, true);
    let (mut b, _) = node(3, false);
    let to = b.register(&aspect(), NOW);
    assert!(r.open_interface(OTHER, 10_000_000, false, NOW));
    for bytes in take(&mut b, BACK, NOW) {
        r.receive(OTHER, &bytes, NOW);
    }
    r.close_interface(OTHER);
    r.receive(BACK, &request(to, 1), LATER);
    assert!(answers(&take(&mut r, BACK, LATER)).is_empty());
    assert_eq!(requests(&take(&mut r, ON, LATER)).len(), 1);
}

#[test]
fn closing_an_interface_forgets_what_it_waits_for() {
    let (mut line, _, to) = line(true);
    assert!(line[1].open_interface(OTHER, 10_000_000, false, LATER));
    line[1].receive(OTHER, &request(to, 1), LATER);
    assert_eq!(line[1].path_requests_waiting(), 1);
    line[1].close_interface(OTHER);
    assert_eq!(line[1].path_requests_waiting(), 0);
}

#[test]
fn res_1_requests_waiting_for_answers_grow_no_faster_than_the_budget() {
    // A wait is started only for a request passed on within budget.
    let (mut line, _, _) = line(true);
    for n in 0..1_024 {
        line[1].receive(BACK, &request(unknown(n), 1), LATER);
        take(&mut line[1], ON, LATER);
    }
    let budget = usize::try_from(PATH_REQUESTS_PASSED_ON_PER_MINUTE).unwrap();
    assert_eq!(line[1].path_requests_waiting(), budget);
}

#[test]
fn a_copy_back_round_a_loop_is_dropped() {
    let (mut line, _, to) = line(true);
    assert!(line[1].open_interface(OTHER, 10_000_000, false, NOW));
    take(&mut line[1], OTHER, LATER);
    line[1].receive(BACK, &request(to, 1), LATER);
    take(&mut line[1], OTHER, LATER);
    // The same request, back on another interface.
    line[1].receive(OTHER, &request(to, 1), LATER);
    hop(&mut line, 1, ON, 2, LATER);
    hop(&mut line, 2, BACK, 1, LATER);
    assert_eq!(answers(&take(&mut line[1], BACK, LATER)).len(), 1);
    assert!(answers(&take(&mut line[1], OTHER, LATER)).is_empty());
}

#[test]
fn a_destination_the_relay_asks_for_itself_is_not_passed_on_again() {
    let (mut line, _, to) = line(true);
    assert_eq!(
        line[1].send(&to, Priority::Bulk, b"m", LATER).err(),
        Some(SendError::NoPath),
    );
    assert_eq!(requests(&take(&mut line[1], ON, LATER)).len(), 1);
    line[1].receive(BACK, &request(to, 1), LATER);
    assert!(requests(&take(&mut line[1], ON, LATER)).is_empty());
    assert_eq!(line[1].path_requests_waiting(), 0);
}

#[test]
fn the_relay_passes_on_only_so_many_a_minute_in_all() {
    let (mut line, _, _) = line(true);
    let arrivals: Vec<InterfaceId> = (3..8).map(InterfaceId::new).collect();
    for interface in &arrivals {
        assert!(line[1].open_interface(*interface, 10_000_000, false, NOW));
    }
    let each = usize::try_from(PATH_REQUESTS_PASSED_ON_PER_MINUTE).unwrap();
    let mut passed = 0;
    let mut n = 0;
    for interface in &arrivals {
        for _ in 0..each {
            line[1].receive(*interface, &request(unknown(n), 1), LATER);
            n += 1;
            passed += requests(&take(&mut line[1], ON, LATER)).len();
        }
    }
    let in_all = usize::try_from(PATH_REQUESTS_PASSED_ON_IN_ALL_PER_MINUTE).unwrap();
    assert!(arrivals.len().checked_mul(each).unwrap() > in_all);
    assert_eq!(passed, in_all);
}

#[test]
fn a_request_at_the_hop_limit_goes_no_further() {
    let (mut line, _, to) = line(true);
    let bytes = request(to, 1);
    let at_limit = Packet {
        hops: MAX_HOPS,
        ..Packet::parse(&bytes, MTU).unwrap()
    }
    .encode(MTU)
    .unwrap();
    line[1].receive(BACK, &at_limit, LATER);
    assert!(requests(&take(&mut line[1], ON, LATER)).is_empty());
    assert_eq!(line[1].path_requests_waiting(), 0);
}
