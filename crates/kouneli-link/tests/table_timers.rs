//! The link table's timers (decision register D25): handshake timeouts,
//! keepalives and their retries, closing quiet links, and what counts as
//! hearing from the peer.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use kouneli_link::{
    CONTEXT_KEEPALIVE, CONTEXT_LINK_CLOSE, CloseReason, HANDSHAKE_TIMEOUT_US, KEEPALIVE_US,
    LinkError, LinkEvent, STALE_US,
};
use kouneli_wire::Packet;
use common::{dest, exchange, only, open, peers};

#[test]
fn an_unanswered_handshake_times_out_at_both_ends() {
    let mut p = peers();
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    p.b.accept_request(&p.keys, dest(), &request.packet(), 100)
        .unwrap();
    assert_eq!(p.a.next_deadline(), Some(HANDSHAKE_TIMEOUT_US));
    assert_eq!(HANDSHAKE_TIMEOUT_US, 60_000_000);
    assert!(p.a.poll(HANDSHAKE_TIMEOUT_US - 1).events.is_empty());
    let out = p.a.poll(HANDSHAKE_TIMEOUT_US);
    assert_eq!(out.events, [LinkEvent::Closed(id, CloseReason::Timeout)]);
    assert!(out.send.is_empty());
    assert!(p.a.is_empty());
    assert!(p.b.poll(HANDSHAKE_TIMEOUT_US + 99).events.is_empty());
    let out = p.b.poll(HANDSHAKE_TIMEOUT_US + 100);
    assert_eq!(out.events, [LinkEvent::Closed(id, CloseReason::Timeout)]);
    assert!(p.b.is_empty());
}

#[test]
fn the_initiator_keeps_a_quiet_link_alive_and_the_responder_answers() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.b, &mut p.a, id, b"confirm", 3_000);
    assert_eq!(p.a.next_deadline(), Some(3_000 + KEEPALIVE_US));
    assert_eq!(p.b.next_deadline(), Some(3_000 + STALE_US));
    assert!(p.a.poll(3_000 + KEEPALIVE_US - 1).send.is_empty());
    let out = p.a.poll(3_000 + KEEPALIVE_US);
    let keepalive = only(&out);
    assert_eq!(keepalive.packet().context, CONTEXT_KEEPALIVE);
    let now = 3_000 + KEEPALIVE_US + 10;
    let reply = p.b.handle(&keepalive.packet(), now).unwrap();
    assert!(reply.events.is_empty());
    let answered = p.a.handle(&only(&reply).packet(), now).unwrap();
    assert!(answered.send.is_empty() && answered.events.is_empty());
    assert_eq!(p.a.next_deadline(), Some(now + KEEPALIVE_US));
    assert_eq!(p.b.next_deadline(), Some(now + STALE_US));
    assert!(p.b.poll(now + KEEPALIVE_US).send.is_empty());
}

#[test]
fn a_keepalive_reflected_to_its_sender_is_refused() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.b, &mut p.a, id, b"confirm", 3_000);
    let out = p.a.poll(3_000 + KEEPALIVE_US);
    assert_eq!(
        p.a.handle(&only(&out).packet(), 3_000 + KEEPALIVE_US).err(),
        Some(LinkError::Malformed)
    );
    let quiet = p.a.poll(3_000 + STALE_US);
    assert!(
        quiet
            .events
            .contains(&LinkEvent::Closed(id, CloseReason::Timeout))
    );
}

#[test]
fn a_silent_peer_is_closed_after_the_stale_time() {
    let mut p = peers();
    let id = open(&mut p);
    assert_eq!(STALE_US, 2 * KEEPALIVE_US);
    assert!(p.b.poll(2_000 + STALE_US - 1).events.is_empty());
    let out = p.b.poll(2_000 + STALE_US);
    assert_eq!(out.events, [LinkEvent::Closed(id, CloseReason::Timeout)]);
    let close = only(&out);
    assert_eq!(close.packet().context, CONTEXT_LINK_CLOSE);
    let out = p.a.handle(&close.packet(), 2_000 + STALE_US).unwrap();
    assert_eq!(out.events, [LinkEvent::Closed(id, CloseReason::Remote)]);
    assert!(p.a.is_empty() && p.b.is_empty());
}

#[test]
fn junk_doesnt_count_as_activity() {
    let mut p = peers();
    let id = open(&mut p);
    let sent = p.a.send(id, b"real", 3_000).unwrap();
    let mut junk = sent.packet().payload.to_vec();
    junk[20] ^= 1;
    let junk = Packet {
        payload: &junk,
        ..sent.packet()
    };
    assert_eq!(
        p.b.handle(&junk, 2_000 + STALE_US - 1).err(),
        Some(LinkError::Decrypt)
    );
    let out = p.b.poll(2_000 + STALE_US);
    assert!(
        out.events
            .contains(&LinkEvent::Closed(id, CloseReason::Timeout))
    );
}

#[test]
fn a_message_that_runs_out_of_tries_closes_the_link() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.b, &mut p.a, id, b"confirm", 3_000);
    p.a.send(id, b"lost", 4_000).unwrap();
    let mut closed = None;
    for _ in 0..10 {
        let deadline = p.a.next_deadline().unwrap();
        let out = p.a.poll(deadline);
        if let Some(event) = out.events.first() {
            assert_eq!(only(&out).packet().context, CONTEXT_LINK_CLOSE);
            closed = Some(event.clone());
            break;
        }
    }
    assert_eq!(
        closed,
        Some(LinkEvent::Closed(id, CloseReason::Unacknowledged))
    );
    assert!(p.a.is_empty());
}

#[test]
fn an_idle_link_outlives_the_handshake_timeout() {
    let mut p = peers();
    let id = open(&mut p);
    let out = p.a.poll(2 * HANDSHAKE_TIMEOUT_US);
    assert!(out.events.is_empty() && out.send.is_empty());
    assert_eq!(p.a.next_deadline(), Some(1_000 + KEEPALIVE_US));
    let out = p.a.poll(1_000 + KEEPALIVE_US);
    let reply =
        p.b.handle(&only(&out).packet(), 1_000 + KEEPALIVE_US)
            .unwrap();
    p.a.handle(&only(&reply).packet(), 1_000 + KEEPALIVE_US)
        .unwrap();
    assert!(p.a.link(id).is_some() && p.b.link(id).is_some());
}

#[test]
fn keepalives_retry_until_answered() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.b, &mut p.a, id, b"confirm", 3_000);
    let first = 3_000 + KEEPALIVE_US;
    assert_eq!(p.a.poll(first).send.len(), 1);
    assert_eq!(p.a.next_deadline(), Some(first + 500_000));
    let lost = p.a.poll(first + 500_000);
    assert_eq!(only(&lost).packet().context, CONTEXT_KEEPALIVE);
    assert_eq!(p.a.next_deadline(), Some(first + 1_500_000));
    let answer = p.b.handle(&only(&lost).packet(), first + 600_000).unwrap();
    p.a.handle(&only(&answer).packet(), first + 700_000)
        .unwrap();
    assert_eq!(p.a.next_deadline(), Some(first + 700_000 + KEEPALIVE_US));
}

#[test]
fn a_replayed_answer_doesnt_hold_a_dead_link_open() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.b, &mut p.a, id, b"confirm", 3_000);
    let first = 3_000 + KEEPALIVE_US;
    let ask = p.a.poll(first);
    let answer = p.b.handle(&only(&ask).packet(), first).unwrap();
    p.a.handle(&only(&answer).packet(), first).unwrap();
    let second = first + KEEPALIVE_US;
    assert_eq!(p.a.poll(second).send.len(), 1);
    assert_eq!(
        p.a.handle(&only(&answer).packet(), second).err(),
        Some(LinkError::Malformed)
    );
    let out = p.a.poll(first + STALE_US);
    assert!(
        out.events
            .contains(&LinkEvent::Closed(id, CloseReason::Timeout))
    );
}

#[test]
fn a_replayed_message_doesnt_count_as_hearing_the_peer() {
    let mut p = peers();
    let id = open(&mut p);
    let sent = p.a.send(id, b"once", 3_000).unwrap();
    p.b.handle(&sent.packet(), 3_000).unwrap();
    let replay = p.b.handle(&sent.packet(), 3_000 + STALE_US - 1).unwrap();
    assert!(replay.events.is_empty());
    assert_eq!(replay.send.len(), 1);
    let out = p.b.poll(3_000 + STALE_US);
    assert!(
        out.events
            .contains(&LinkEvent::Closed(id, CloseReason::Timeout))
    );
}

#[test]
fn a_clock_running_backwards_never_moves_activity_back() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.b, &mut p.a, id, b"late", 500_000);
    exchange(&mut p.b, &mut p.a, id, b"early", 100);
    assert_eq!(p.a.next_deadline(), Some(500_000 + KEEPALIVE_US));
}
