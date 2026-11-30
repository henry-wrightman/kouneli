//! Announce streams (spec §12, ADR 0018 decision 3, D125): one per aspect,
//! shared by its handles, at most 16; each announce later than the last
//! delivered for its destination, a newer one replacing a queued one in
//! place, 256 held, and the last delivered remembered for 4,096
//! destinations.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::thread;

use common::block_on;
use kouneli_core::{AnnounceDataError, Announces, InboundConfig, Inboxes};
use kouneli_types::limits::{
    ANNOUNCE_DESTINATIONS_REMEMBERED, ANNOUNCE_STREAM_CAPACITY, ANNOUNCE_STREAMS_MAX,
};
use kouneli_types::{Aspect, Destination, IdentityHash};
use kouneli_wire::NameHash;

fn aspect(name: &str) -> Aspect {
    Aspect::new(name).unwrap()
}

fn zone() -> Aspect {
    aspect("ithrane.zone")
}

fn to(n: u16) -> Destination {
    let mut bytes = [0; 16];
    bytes[..2].copy_from_slice(&n.to_be_bytes());
    Destination::from_bytes(bytes)
}

/// `n` announces `zone` at `time` with `data`; whether a stream took it.
fn hear(inboxes: &Inboxes, n: u16, time: u64, data: &[u8]) -> bool {
    let identity = IdentityHash::from_bytes([7; 16]);
    inboxes.hear_announce(&NameHash::of(&zone()), to(n), identity, time, data)
}

/// What `stream` holds, as (destination, emission time, data), drained.
fn drain(stream: &Announces) -> Vec<(Destination, u64, Vec<u8>)> {
    std::iter::from_fn(|| stream.try_recv())
        .map(|heard| (heard.destination, heard.emission_time, heard.data.to_vec()))
        .collect()
}

#[test]
fn an_announce_reaches_its_aspects_stream_with_every_field() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    let other = inboxes.announces(&aspect("ithrane.other")).unwrap();
    assert!(hear(&inboxes, 1, 10, b"binding"));
    let heard = stream.try_recv().unwrap();
    assert_eq!(heard.identity, IdentityHash::from_bytes([7; 16]));
    assert_eq!((heard.destination, heard.emission_time), (to(1), 10));
    assert_eq!(heard.data.as_ref(), b"binding");
    assert!(other.is_empty(), "another aspect's");
}

#[test]
fn only_an_announce_later_than_the_last_delivered_comes_and_copies_never_twice() {
    let inboxes = Inboxes::new(InboundConfig::default());
    assert!(!hear(&inboxes, 1, 10, b"none listening"), "no stream yet");
    let stream = inboxes.announces(&zone()).unwrap();
    assert!(hear(&inboxes, 1, 10, b"a"), "nothing was delivered before");
    assert!(!hear(&inboxes, 1, 10, b"a"), "a copy");
    assert_eq!(drain(&stream), [(to(1), 10, b"a".to_vec())]);
    assert!(!hear(&inboxes, 1, 9, b"older"));
    assert!(!hear(&inboxes, 1, 10, b"a"), "a copy, once taken");
    assert!(hear(&inboxes, 1, 11, b"b"));
    assert_eq!(drain(&stream), [(to(1), 11, b"b".to_vec())]);
}

#[test]
fn a_newer_announce_replaces_a_queued_one_in_place() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    hear(&inboxes, 1, 10, b"1");
    hear(&inboxes, 2, 10, b"2");
    assert!(hear(&inboxes, 1, 11, b"1 again"));
    let expected = [(to(1), 11, b"1 again".to_vec()), (to(2), 10, b"2".to_vec())];
    assert_eq!(drain(&stream), expected);
    assert_eq!(stream.dropped(), 0);
}

#[test]
fn a_full_stream_drops_its_oldest_and_counts_it() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    let extra = u16::try_from(ANNOUNCE_STREAM_CAPACITY).unwrap();
    for n in 0..=extra {
        assert!(hear(&inboxes, n, 10, b""));
    }
    assert_eq!(stream.len(), ANNOUNCE_STREAM_CAPACITY);
    assert!(!stream.is_empty());
    assert_eq!(stream.dropped(), 1);
    assert_eq!(stream.try_recv().unwrap().destination, to(1));
}

#[test]
fn an_older_announce_or_a_copy_never_replaces_a_queued_one() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    hear(&inboxes, 1, 11, b"newer");
    assert!(!hear(&inboxes, 1, 10, b"older"));
    assert!(!hear(&inboxes, 1, 11, b"copy"));
    assert_eq!(drain(&stream), [(to(1), 11, b"newer".to_vec())]);
}

#[test]
fn an_announce_dropped_before_delivery_may_come_again() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    let capacity = u16::try_from(ANNOUNCE_STREAM_CAPACITY).unwrap();
    for n in 0..=capacity {
        hear(&inboxes, n, 10, b"");
    }
    assert!(hear(&inboxes, 0, 10, b""), "0 was dropped, never delivered");
    assert_eq!(stream.dropped(), 2);
    drop(stream);
    let reopened = inboxes.announces(&zone()).unwrap();
    assert!(hear(&inboxes, 2, 10, b""), "left when the last handle went");
    assert_eq!(drain(&reopened), [(to(2), 10, Vec::new())]);
}

#[test]
fn the_last_delivered_is_remembered_for_4096_destinations() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    let remembered = u16::try_from(ANNOUNCE_DESTINATIONS_REMEMBERED).unwrap();
    for n in 0..remembered {
        hear(&inboxes, n, 10, b"");
        drain(&stream);
    }
    assert!(!hear(&inboxes, 0, 10, b""), "all 4,096 remembered");
    hear(&inboxes, 0, 11, b"");
    drain(&stream);
    assert!(hear(&inboxes, remembered, 10, b""), "forgets 1");
    drain(&stream);
    assert!(!hear(&inboxes, 0, 11, b""), "0 was updated after 1");
    assert!(hear(&inboxes, 1, 10, b""), "1 was forgotten");
}

#[test]
fn handles_share_a_stream_and_a_node_has_at_most_16() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let first = inboxes.announces(&zone()).unwrap();
    let second = inboxes.announces(&zone()).unwrap();
    let mut others: Vec<Announces> = (1..ANNOUNCE_STREAMS_MAX)
        .map(|n| {
            inboxes
                .announces(&aspect(&format!("ithrane.s{n}")))
                .unwrap()
        })
        .collect();
    let extra = aspect("ithrane.extra");
    assert_eq!(
        inboxes.announces(&extra).err(),
        Some(AnnounceDataError::TooManyStreams)
    );
    assert!(inboxes.announces(&zone()).is_ok(), "an existing one");
    hear(&inboxes, 1, 10, b"");
    assert_eq!((first.len(), second.try_recv().is_some()), (1, true));
    drop(first);
    assert!(inboxes.announces(&extra).is_err(), "a handle is left");
    drop(second);
    assert!(!hear(&inboxes, 2, 10, b""), "the stream ended");
    assert!(inboxes.announces(&extra).is_ok(), "room again");
    others.clear();
}

#[test]
fn after_close_a_stream_yields_what_it_holds_then_none() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    hear(&inboxes, 1, 10, b"held");
    inboxes.close();
    assert!(!hear(&inboxes, 2, 10, b"late"));
    assert_eq!(block_on(stream.recv()).unwrap().destination, to(1));
    assert!(block_on(stream.recv()).is_none());
}

#[test]
fn recv_waiting_when_the_node_closes_returns_none() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    let closer = inboxes.clone();
    let closed = thread::spawn(move || {
        thread::sleep(std::time::Duration::from_millis(20));
        closer.close();
    });
    assert!(block_on(stream.recv()).is_none());
    closed.join().unwrap();
}

#[test]
fn recv_waits_for_an_announce() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let stream = inboxes.announces(&zone()).unwrap();
    let hearer = inboxes.clone();
    let heard = thread::spawn(move || {
        thread::sleep(std::time::Duration::from_millis(20));
        hear(&hearer, 1, 10, b"later");
    });
    assert_eq!(block_on(stream.recv()).unwrap().data.as_ref(), b"later");
    heard.join().unwrap();
}
