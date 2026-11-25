//! A transport node answering path requests for destinations beyond it
//! (spec §8, decision register D45): a sender that missed the far end's
//! announce asks, the relay answers from its path table, and the next send
//! goes through.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the line helpers are shared; these tests build their own line and need no data packets"
)]
mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, flood, node, parse, take, transport_id};
use kouneli_core::Inboxes;
use kouneli_node::{Engine, PATH_ANSWER_INTERVAL};
use kouneli_route::Millis;
use kouneli_types::{Destination, Priority, SendError};
use kouneli_wire::{CONTEXT_PATH_RESPONSE, PacketType, PathRequest};

/// A line of A, a relay (a transport node unless `transport` is false) and
/// B, where only the relay heard B's announce.
fn heard_by_relay_only(transport: bool) -> (Vec<Engine>, Inboxes, Destination) {
    let (a, _) = node(1, false);
    let (mut r, _) = node(2, transport);
    let (mut b, b_inboxes) = node(3, false);
    let to = b.register(&aspect(), NOW);
    for bytes in take(&mut b, BACK, NOW) {
        r.receive(ON, &bytes, NOW);
    }
    // The relay's rebroadcast never reaches A.
    take(&mut r, BACK, LATER);
    (vec![a, r, b], b_inboxes, to)
}

fn request(to: Destination, tag: u8) -> Vec<u8> {
    PathRequest::new(to, None, [tag; 16]).encode()
}

/// The path responses among `frames`, with their destinations and the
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

#[test]
fn a_sender_beyond_a_relay_asks_and_the_relay_answers() {
    let (mut line, b_inboxes, to) = heard_by_relay_only(true);
    let stream = b_inboxes.stream(to, &aspect());
    assert_eq!(
        line[0].send(&to, Priority::Bulk, b"m", LATER).err(),
        Some(SendError::NoPath),
    );
    for bytes in take(&mut line[0], ON, LATER) {
        line[1].receive(BACK, &bytes, LATER);
    }
    let answer = take(&mut line[1], BACK, LATER);
    assert_eq!(answers(&answer), [(to, Some(transport_id(2)))]);
    for bytes in &answer {
        line[0].receive(ON, bytes, LATER);
    }
    assert!(line[0].knows_path(&to, LATER));
    line[0].send(&to, Priority::Bulk, b"m", LATER).unwrap();
    flood(&mut line, LATER);
    assert_eq!(&stream.try_recv().unwrap().payload[..], b"m");
}

#[test]
fn the_relay_answers_for_a_destination_at_most_once_a_minute() {
    let (mut line, _, to) = heard_by_relay_only(true);
    line[1].receive(BACK, &request(to, 1), LATER);
    assert_eq!(answers(&take(&mut line[1], BACK, LATER)).len(), 1);
    line[1].receive(BACK, &request(to, 2), LATER);
    assert!(answers(&take(&mut line[1], BACK, LATER)).is_empty());
    let almost = Millis(
        LATER
            .saturating_add(PATH_ANSWER_INTERVAL)
            .0
            .checked_sub(1)
            .unwrap(),
    );
    line[1].receive(BACK, &request(to, 3), almost);
    assert!(answers(&take(&mut line[1], BACK, almost)).is_empty());
    let next = LATER.saturating_add(PATH_ANSWER_INTERVAL);
    line[1].receive(BACK, &request(to, 4), next);
    assert_eq!(answers(&take(&mut line[1], BACK, next)).len(), 1);
}

#[test]
fn no_answer_back_the_way_the_path_goes() {
    let (mut line, _, to) = heard_by_relay_only(true);
    line[1].receive(ON, &request(to, 1), LATER);
    assert!(answers(&take(&mut line[1], ON, LATER)).is_empty());
}

#[test]
fn an_end_node_with_a_path_does_not_answer_for_others() {
    let (mut line, _, to) = heard_by_relay_only(false);
    line[1].receive(BACK, &request(to, 1), LATER);
    assert!(answers(&take(&mut line[1], BACK, LATER)).is_empty());
}

#[test]
fn requests_for_unknown_destinations_leave_room_for_real_ones() {
    // Nothing is recorded for a request the relay can't answer, so a flood
    // of them can't fill the table that limits its answers.
    let (mut line, _, to) = heard_by_relay_only(true);
    for n in 0..=kouneli_types::limits::PENDING_PATH_REQUESTS_MAX {
        let mut bytes = [0xC0; 16];
        bytes[..8].copy_from_slice(&n.to_le_bytes());
        let unknown = Destination::from_bytes(bytes);
        line[1].receive(BACK, &request(unknown, 1), LATER);
    }
    line[1].receive(BACK, &request(to, 1), LATER);
    assert_eq!(answers(&take(&mut line[1], BACK, LATER)).len(), 1);
}

#[test]
fn an_answer_with_no_room_is_not_recorded() {
    // Answers take at most a quarter of the relay queue. One refused for
    // want of room goes out at the next request, not a minute later.
    let (mut r, _) = node(2, true);
    let room = kouneli_route::RouterConfig::default()
        .announce_queue_max
        .checked_div(4)
        .unwrap();
    let mut far = Vec::new();
    for seed in 0..=room {
        let (mut b, _) = node(u8::try_from(seed).unwrap().checked_add(10).unwrap(), false);
        far.push(b.register(&aspect(), NOW));
        for bytes in take(&mut b, BACK, NOW) {
            r.receive(ON, &bytes, NOW);
        }
    }
    take(&mut r, BACK, LATER);
    for to in &far {
        r.receive(BACK, &request(*to, 1), LATER);
    }
    let last = *far.last().unwrap();
    let sent = answers(&take(&mut r, BACK, LATER));
    assert_eq!(sent.len(), room);
    assert!(!sent.iter().any(|(to, _)| *to == last));
    r.receive(BACK, &request(last, 2), LATER);
    assert_eq!(
        answers(&take(&mut r, BACK, LATER)),
        [(last, Some(transport_id(2)))]
    );
}
