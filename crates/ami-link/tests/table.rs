//! The link table (decision register D25): bounded, no I/O, with handshake
//! timeouts, RTT resends, keepalives and closing.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_link::{
    CONTEXT_KEEPALIVE, CONTEXT_LINK_CLOSE, CONTEXT_LINK_RTT, CloseReason, HANDSHAKE_TIMEOUT_US,
    KEEPALIVE_US, LinkError, LinkEvent, LinkId, LinkPacket, LinkTable, Output, STALE_US,
};
use ami_types::Destination;
use ami_types::limits::LINK_TABLE_MAX;
use ami_wire::{IdentityKeys, Packet};

fn dest() -> Destination {
    Destination::from_bytes([7; 16])
}

struct Peers {
    keys: IdentityKeys,
    a: LinkTable,
    b: LinkTable,
}

fn peers() -> Peers {
    Peers {
        keys: IdentityKeys::generate().unwrap(),
        a: LinkTable::new(LINK_TABLE_MAX),
        b: LinkTable::new(LINK_TABLE_MAX),
    }
}

fn only(output: &Output) -> &LinkPacket {
    assert_eq!(output.send.len(), 1, "{output:?}");
    &output.send[0]
}

/// Opens a link from `a` to `b`: request at 0, proof back at 1 000 µs, RTT
/// packet at `b` at 2 000. `b` hasn't been heard from since the proof.
fn open(p: &mut Peers) -> LinkId {
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let out =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    assert!(out.events.is_empty());
    let out = p.a.handle(&only(&out).packet(), 1_000).unwrap();
    assert_eq!(out.events, [LinkEvent::Established(id)]);
    let out = p.b.handle(&only(&out).packet(), 2_000).unwrap();
    assert_eq!(out.events, [LinkEvent::Established(id)]);
    assert!(out.send.is_empty());
    id
}

/// Sends `message` from `from` to `to` and delivers the acknowledgement.
fn exchange(from: &mut LinkTable, to: &mut LinkTable, id: LinkId, message: &[u8], now: u64) {
    let packet = from.send(id, message, now).unwrap();
    let out = to.handle(&packet.packet(), now).unwrap();
    assert_eq!(
        out.events,
        [LinkEvent::Messages(id, vec![message.to_vec()])]
    );
    let ack = from.handle(&only(&out).packet(), now).unwrap();
    assert!(ack.send.is_empty() && ack.events.is_empty());
}

#[test]
fn a_link_opens_and_carries_messages_both_ways() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.a, &mut p.b, id, b"hello", 3_000);
    exchange(&mut p.b, &mut p.a, id, b"hi", 4_000);
    assert_eq!(p.a.len(), 1);
    // The handshake measured 2 000 µs; the acknowledgement came back at once.
    assert_eq!(p.b.link(id).unwrap().rtt_us(), Some(1_750));
}

#[test]
fn a_replayed_request_gets_the_stored_proof_until_the_link_opens() {
    let mut p = peers();
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let first =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    let again =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 5)
            .unwrap();
    assert_eq!(only(&first), only(&again));
    assert_eq!(p.b.len(), 1);
    let rtt = p.a.handle(&only(&first).packet(), 10).unwrap();
    p.b.handle(&only(&rtt).packet(), 20).unwrap();
    assert_eq!(
        p.b.accept_request(&p.keys, dest(), &request.packet(), 30)
            .err(),
        Some(LinkError::Malformed)
    );
    assert!(p.b.link(id).unwrap().is_established());
}

#[test]
fn handshakes_peers_start_take_at_most_a_quarter_of_the_table() {
    let keys = IdentityKeys::generate().unwrap();
    let mut b = LinkTable::new(8);
    let mut initiator = LinkTable::new(8);
    for _ in 0..2 {
        let (_, request) = initiator.initiate(dest(), &keys.public(), 0).unwrap();
        b.accept_request(&keys, dest(), &request.packet(), 0)
            .unwrap();
    }
    let (_, request) = initiator.initiate(dest(), &keys.public(), 0).unwrap();
    assert_eq!(
        b.accept_request(&keys, dest(), &request.packet(), 0).err(),
        Some(LinkError::TableFull)
    );
    assert_eq!(b.len(), 2);
    for _ in 0..6 {
        b.initiate(dest(), &keys.public(), 0).unwrap();
    }
    assert_eq!(
        b.initiate(dest(), &keys.public(), 0).err(),
        Some(LinkError::TableFull)
    );
    assert_eq!(b.len(), 8);
}

#[test]
fn res_1_the_table_never_exceeds_its_capacity() {
    assert_eq!(LinkTable::new(usize::MAX).capacity(), LINK_TABLE_MAX);
    assert_eq!(LinkTable::new(0).capacity(), 0);
    let keys = IdentityKeys::generate().unwrap();
    let mut table = LinkTable::new(4);
    let mut other = LinkTable::new(LINK_TABLE_MAX);
    for round in 0..20 {
        if round % 3 == 0 {
            let (_, request) = other.initiate(dest(), &keys.public(), 0).unwrap();
            let _ = table.accept_request(&keys, dest(), &request.packet(), 0);
        } else {
            let _ = table.initiate(dest(), &keys.public(), 0);
        }
        assert!(table.len() <= 4);
    }
    assert_eq!(table.len(), 4);
    assert_eq!(
        LinkTable::new(0).initiate(dest(), &keys.public(), 0).err(),
        Some(LinkError::TableFull)
    );
}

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
fn the_rtt_packet_is_resent_until_the_responder_is_heard() {
    let mut p = peers();
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let out =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    let lost = p.a.handle(&only(&out).packet(), 1_000).unwrap();
    assert_eq!(p.a.next_deadline(), Some(501_000));
    assert!(p.a.poll(500_999).send.is_empty());
    let resent = p.a.poll(501_000);
    let (first, again) = (only(&lost).packet(), only(&resent).packet());
    assert_eq!(again.context, CONTEXT_LINK_RTT);
    assert_eq!(again.destination, first.destination);
    assert_ne!(again.payload, first.payload);
    let out = p.b.handle(&only(&resent).packet(), 600_000).unwrap();
    assert_eq!(out.events, [LinkEvent::Established(id)]);
    exchange(&mut p.b, &mut p.a, id, b"heard", 700_000);
    assert!(p.a.poll(10_000_000).send.is_empty());
}

#[test]
fn an_unconfirmed_link_closes_when_the_handshake_times_out() {
    let mut p = peers();
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let out =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    p.a.handle(&only(&out).packet(), 1_000).unwrap();
    let out = p.a.poll(HANDSHAKE_TIMEOUT_US);
    assert!(
        out.events
            .contains(&LinkEvent::Closed(id, CloseReason::Timeout))
    );
    assert!(p.a.is_empty());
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
fn closing_sends_a_close_the_peer_accepts() {
    let mut p = peers();
    let id = open(&mut p);
    let close = p.a.close(id).unwrap().unwrap();
    assert!(p.a.is_empty());
    let out = p.b.handle(&close.packet(), 3_000).unwrap();
    assert_eq!(out.events, [LinkEvent::Closed(id, CloseReason::Remote)]);
    assert!(p.b.is_empty());
    assert_eq!(p.a.close(id).err(), Some(LinkError::NoLink));
    let (pending, _) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    assert_eq!(p.a.close(pending), Ok(None));
}

#[test]
fn a_message_relabelled_as_a_close_is_refused() {
    let mut p = peers();
    let id = open(&mut p);
    let sent = p.a.send(id, b"not a close", 3_000).unwrap();
    let relabelled = Packet {
        context: CONTEXT_LINK_CLOSE,
        ..sent.packet()
    };
    assert_eq!(
        p.b.handle(&relabelled, 3_000).err(),
        Some(LinkError::Malformed)
    );
    assert_eq!(p.b.len(), 1);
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
fn packets_for_no_link_or_of_the_wrong_kind_are_refused() {
    let mut p = peers();
    let id = open(&mut p);
    let sent = p.a.send(id, b"m", 3_000).unwrap();
    let elsewhere = Packet {
        destination: dest(),
        ..sent.packet()
    };
    assert_eq!(p.b.handle(&elsewhere, 3_000).err(), Some(LinkError::NoLink));
    let odd_context = Packet {
        context: 0x42,
        ..sent.packet()
    };
    assert_eq!(
        p.b.handle(&odd_context, 3_000).err(),
        Some(LinkError::Malformed)
    );
    assert_eq!(
        p.b.send(LinkId::of_request(&elsewhere), b"m", 0).err(),
        Some(LinkError::NoLink)
    );
    let (pending, _) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    assert_eq!(
        p.a.send(pending, b"m", 0).err(),
        Some(LinkError::NotEstablished)
    );
}
