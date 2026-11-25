//! The link table (decision register D25): bounded, with shares that keep
//! peers from crowding out the node's own links, replayed requests and
//! closing.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use kouneli_link::{CONTEXT_LINK_CLOSE, CloseReason, LinkError, LinkEvent, LinkId, LinkTable};
use kouneli_types::limits::LINK_TABLE_MAX;
use kouneli_wire::{IdentityKeys, Packet};
use common::{dest, exchange, only, open, peers};

/// Opens a link that `attacker` starts and completes to `table`.
fn completed(attacker: &mut LinkTable, table: &mut LinkTable, keys: &IdentityKeys) {
    let (_, request) = attacker.initiate(dest(), &keys.public(), 0).unwrap();
    let proof = table
        .accept_request(keys, dest(), &request.packet(), 0)
        .unwrap();
    let rtt = attacker.handle(&only(&proof).packet(), 0).unwrap();
    table.handle(&only(&rtt).packet(), 0).unwrap();
}

#[test]
fn a_link_opens_and_carries_messages_both_ways() {
    let mut p = peers();
    let id = open(&mut p);
    exchange(&mut p.a, &mut p.b, id, b"hello", 3_000);
    exchange(&mut p.b, &mut p.a, id, b"hi", 4_000);
    assert_eq!(p.a.len(), 1);
    assert!(!p.a.is_empty());
    // The handshake measured 2 000 µs; the acknowledgement came back at once.
    assert_eq!(p.b.link(id).unwrap().rtt_us(), Some(1_750));
}

#[test]
fn an_acknowledgement_reports_the_sequence_number_the_send_took() {
    let mut p = peers();
    let id = open(&mut p);
    let unknown = LinkId::from_destination(dest());
    assert_eq!(p.a.next_sequence(unknown), None);
    let mut acks = Vec::new();
    for message in [&b"one"[..], b"two"] {
        let sequence = p.a.next_sequence(id).unwrap();
        let packet = p.a.send(id, message, 3_000).unwrap();
        let ack = p.b.handle(&packet.packet(), 3_000).unwrap();
        let out = p.a.handle(&only(&ack).packet(), 3_000).unwrap();
        assert_eq!(out.events, [LinkEvent::Acknowledged(id, sequence)]);
        acks.push(sequence);
    }
    assert_eq!(acks, [0, 1]);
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

#[test]
fn links_peers_start_never_take_the_last_quarter() {
    let keys = IdentityKeys::generate().unwrap();
    let mut table = LinkTable::new(8);
    let mut attacker = LinkTable::new(LINK_TABLE_MAX);
    for _ in 0..6 {
        completed(&mut attacker, &mut table, &keys);
    }
    let (_, request) = attacker.initiate(dest(), &keys.public(), 0).unwrap();
    assert_eq!(
        table
            .accept_request(&keys, dest(), &request.packet(), 0)
            .err(),
        Some(LinkError::TableFull)
    );
    for _ in 0..2 {
        table.initiate(dest(), &keys.public(), 0).unwrap();
    }
    assert_eq!(table.len(), 8);
}

#[test]
fn a_small_table_still_takes_a_peers_handshake() {
    let keys = IdentityKeys::generate().unwrap();
    let mut attacker = LinkTable::new(LINK_TABLE_MAX);
    for capacity in [1, 3] {
        let mut table = LinkTable::new(capacity);
        let (_, request) = attacker.initiate(dest(), &keys.public(), 0).unwrap();
        assert!(
            table
                .accept_request(&keys, dest(), &request.packet(), 0)
                .is_ok()
        );
        let (_, request) = attacker.initiate(dest(), &keys.public(), 0).unwrap();
        assert_eq!(
            table
                .accept_request(&keys, dest(), &request.packet(), 0)
                .err(),
            Some(LinkError::TableFull),
            "{capacity}"
        );
    }
}

#[test]
fn the_first_message_opens_a_responder_whose_rtt_was_lost() {
    let mut p = peers();
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let proof =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    p.a.handle(&only(&proof).packet(), 1_000).unwrap();
    let sent = p.a.send(id, b"first", 2_000).unwrap();
    let out = p.b.handle(&sent.packet(), 3_000).unwrap();
    assert_eq!(
        out.events,
        [
            LinkEvent::Established(id),
            LinkEvent::Messages(id, vec![b"first".to_vec()])
        ]
    );
    assert!(
        p.a.handle(&only(&out).packet(), 3_000)
            .unwrap()
            .send
            .is_empty()
    );
    assert_eq!(
        p.b.accept_request(&p.keys, dest(), &request.packet(), 4_000)
            .err(),
        Some(LinkError::Malformed)
    );
}

#[test]
fn a_table_is_busy_while_a_link_opens_or_a_message_waits_for_its_ack() {
    let mut p = peers();
    assert!(!p.a.is_busy());
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    assert!(p.a.is_busy(), "opening");
    let proof =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    let rtt = p.a.handle(&only(&proof).packet(), 10).unwrap();
    p.b.handle(&only(&rtt).packet(), 20).unwrap();
    assert!(!p.a.is_busy(), "open and quiet");
    let message = p.a.send(id, b"m", 30).unwrap();
    assert!(p.a.is_busy(), "waiting for the acknowledgement");
    let ack = p.b.handle(&message.packet(), 40).unwrap();
    p.a.handle(&ack.send.first().unwrap().packet(), 50).unwrap();
    assert!(!p.a.is_busy());
    assert!(!p.b.is_busy());
}

/// `request` with signalling bytes appended (D50).
fn with_signalling(request: &Packet<'_>, signalling: [u8; 3]) -> Vec<u8> {
    let mut payload = request.payload.to_vec();
    payload.extend_from_slice(&signalling);
    Packet {
        payload: &payload,
        ..*request
    }
    .encode(kouneli_types::limits::MTU)
    .unwrap()
}

#[test]
fn a_request_with_other_signalling_is_a_replay_of_the_same_link() {
    // Both forms share the link ID (D50), so the second gets the stored
    // proof and opens nothing, valid signalling or not.
    for (first_signalled, second) in [(false, [0x20, 0x01, 0xf4]), (true, [0x00, 0x00, 0x00])] {
        let mut p = peers();
        let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
        let bare = request.packet();
        let signalled = with_signalling(&bare, [0x20, 0x40, 0x00]);
        let first = if first_signalled {
            Packet::parse(&signalled, kouneli_types::limits::MTU).unwrap()
        } else {
            bare
        };
        let answered = p.b.accept_request(&p.keys, dest(), &first, 0).unwrap();
        let other = with_signalling(&bare, second);
        let other = Packet::parse(&other, kouneli_types::limits::MTU).unwrap();
        let again = p.b.accept_request(&p.keys, dest(), &other, 5).unwrap();
        assert_eq!(only(&answered), only(&again));
        assert_eq!(p.b.len(), 1);
        let rtt = p.a.handle(&only(&answered).packet(), 10).unwrap();
        p.b.handle(&only(&rtt).packet(), 20).unwrap();
        assert!(p.b.link(id).unwrap().is_established());
    }
}
