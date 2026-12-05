//! Tags on link packets (decision register D60): with a classifier, a
//! message carries the tag the classifier reads from it, and a retry the
//! highest tag of its message and every message after it, which all wait
//! for it at the receiver. Handshake, acknowledgement, keepalive and close
//! packets carry none, so the node keeps them in `control`.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the helpers are shared; these tests exchange by hand"
)]
mod common;

use common::{Peers, dest, only, open, peers};
use kouneli_link::{KEEPALIVE_US, LinkPacket, LinkTable};
use kouneli_types::limits::LINK_TABLE_MAX;
use kouneli_wire::IdentityKeys;

/// Reads a message's first byte as its tag, as a node reads its class. A
/// lower tag is a higher class.
fn first_byte(message: &[u8]) -> Option<u8> {
    message.first().copied()
}

fn tagged_peers() -> Peers {
    Peers {
        keys: IdentityKeys::generate().unwrap(),
        a: LinkTable::new(LINK_TABLE_MAX).with_classifier(first_byte),
        b: LinkTable::new(LINK_TABLE_MAX).with_classifier(first_byte),
    }
}

fn tags(packets: &[LinkPacket]) -> Vec<Option<u8>> {
    packets.iter().map(LinkPacket::tag).collect()
}

#[test]
fn a_message_carries_its_tag_and_its_acknowledgement_none() {
    let mut p = tagged_peers();
    let id = open(&mut p);
    let packet = p.a.send(id, &[3, 9, 9], 3_000).unwrap();
    assert_eq!(packet.tag(), Some(3));
    let ack = p.b.handle(&packet.packet(), 3_000).unwrap();
    assert_eq!(only(&ack).tag(), None);
    // A duplicate's acknowledgement too.
    let again = p.b.handle(&packet.packet(), 3_000).unwrap();
    assert_eq!(only(&again).tag(), None);
}

#[test]
fn a_retry_carries_the_highest_tag_of_the_messages_waiting_on_it() {
    let mut p = tagged_peers();
    let id = open(&mut p);
    // A low class 4, then a higher 2, then 3: none is acknowledged.
    for message in [[4], [2], [3]] {
        p.a.send(id, &message, 3_000).unwrap();
    }
    let deadline = p.a.next_deadline().unwrap();
    let retries = p.a.poll(deadline).send;
    // The first two have the 2 waiting on them; the last only itself.
    assert_eq!(tags(&retries), [Some(2), Some(2), Some(3)]);
}

#[test]
fn a_retry_keeps_the_tag_of_a_later_message_already_acknowledged() {
    let mut p = tagged_peers();
    let id = open(&mut p);
    let _lost = p.a.send(id, &[4], 3_000).unwrap();
    let later = p.a.send(id, &[2], 3_000).unwrap();
    // The later message arrives ahead of the gap and is acknowledged, so
    // the sender forgets it, but the receiver holds it for the lost one.
    let ack = p.b.handle(&later.packet(), 3_000).unwrap();
    p.a.handle(&only(&ack).packet(), 3_000).unwrap();
    let deadline = p.a.next_deadline().unwrap();
    assert_eq!(only(&p.a.poll(deadline)).tag(), Some(2));
}

/// Tags every message by its first byte, except 0, which it leaves
/// untagged.
fn zero_untagged(message: &[u8]) -> Option<u8> {
    message.first().copied().filter(|&byte| byte != 0)
}

#[test]
fn an_untagged_message_counts_as_the_highest_class() {
    let mut p = Peers {
        keys: IdentityKeys::generate().unwrap(),
        a: LinkTable::new(LINK_TABLE_MAX).with_classifier(zero_untagged),
        b: LinkTable::new(LINK_TABLE_MAX).with_classifier(zero_untagged),
    };
    let id = open(&mut p);
    for message in [[4], [0], [3]] {
        p.a.send(id, &message, 3_000).unwrap();
    }
    let deadline = p.a.next_deadline().unwrap();
    let retries = p.a.poll(deadline).send;
    assert_eq!(tags(&retries), [None, None, Some(3)]);
}

#[test]
fn handshake_keepalive_and_close_packets_carry_no_tag() {
    let mut p = tagged_peers();
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    assert_eq!(request.tag(), None);
    let proof =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    assert_eq!(only(&proof).tag(), None);
    let rtt = p.a.handle(&only(&proof).packet(), 1_000).unwrap();
    assert_eq!(only(&rtt).tag(), None);
    p.b.handle(&only(&rtt).packet(), 2_000).unwrap();
    let keepalive = p.a.poll(KEEPALIVE_US.saturating_add(2_000));
    assert_eq!(only(&keepalive).tag(), None);
    assert_eq!(p.a.close(id).unwrap().unwrap().tag(), None);
}

#[test]
fn without_a_classifier_nothing_is_tagged() {
    let mut p = peers();
    let id = open(&mut p);
    let packet = p.a.send(id, &[3], 3_000).unwrap();
    assert_eq!(packet.tag(), None);
    let deadline = p.a.next_deadline().unwrap();
    assert_eq!(only(&p.a.poll(deadline)).tag(), None);
}

#[test]
fn a_message_sent_with_a_tag_carries_it_whatever_the_classifier_reads() {
    let mut p = tagged_peers();
    let id = open(&mut p);
    let tagged = p.a.send_tagged(id, &[4, 9], Some(1), 3_000).unwrap();
    assert_eq!(tagged.tag(), Some(1));
    let untagged = p.a.send_tagged(id, &[4, 9], None, 3_000).unwrap();
    assert_eq!(untagged.tag(), None);
}

#[test]
fn a_retry_counts_the_tags_given_as_the_classifiers() {
    let mut p = tagged_peers();
    let id = open(&mut p);
    p.a.send(id, &[4], 3_000).unwrap();
    p.a.send_tagged(id, &[4], Some(2), 3_000).unwrap();
    p.a.send_tagged(id, &[4], Some(3), 3_000).unwrap();
    let deadline = p.a.next_deadline().unwrap();
    let retries = p.a.poll(deadline).send;
    assert_eq!(tags(&retries), [Some(2), Some(2), Some(3)]);
}

#[test]
fn a_tagged_send_takes_the_next_sequence_number_and_needs_an_open_link() {
    let mut p = tagged_peers();
    let (id, _request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    assert!(p.a.send_tagged(id, &[1], Some(1), 0).is_err());
    let mut p = tagged_peers();
    let id = open(&mut p);
    let before = p.a.next_sequence(id).unwrap();
    p.a.send_tagged(id, &[1], Some(1), 3_000).unwrap();
    assert_eq!(p.a.next_sequence(id), Some(before + 1));
}
