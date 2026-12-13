//! Inbound streams (spec §12, decision register D5): bounded in messages and
//! in bytes across all streams, dropping the lowest class first and the
//! oldest within it, yielding higher classes first, and working on any
//! executor (invariants RES-1, PRIO-1).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::thread;
use std::time::Duration;

use bytes::Bytes;
use common::block_on;
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_types::limits::{INBOUND_STREAM_DEFAULT, INBOUND_TOTAL_BYTES_MAX};
use kouneli_types::{Aspect, Destination, Priority};

fn aspect(name: &str) -> Aspect {
    Aspect::new(name).unwrap()
}

fn dest(byte: u8) -> Destination {
    Destination::from_bytes([byte; 16])
}

fn msg(byte: u8) -> Bytes {
    Bytes::from(vec![byte; 8])
}

fn config(capacity: usize) -> InboundConfig {
    InboundConfig::new(capacity, INBOUND_TOTAL_BYTES_MAX)
}

#[test]
fn higher_classes_come_first_then_arrival_order() {
    let inboxes = Inboxes::new(config(10));
    let stream = inboxes.stream(dest(1), &aspect("t.order"));
    for (class, byte) in [
        (Priority::Bulk, 1),
        (Priority::Payment, 2),
        (Priority::Bulk, 3),
        (Priority::Control, 4),
        (Priority::Payment, 5),
    ] {
        assert!(inboxes.deliver(&dest(1), None, class, &msg(byte)));
    }
    let order: Vec<(Priority, u8)> = std::iter::from_fn(|| stream.try_recv())
        .map(|m| (m.class, m.payload[0]))
        .collect();
    assert_eq!(
        order,
        [
            (Priority::Control, 4),
            (Priority::Payment, 2),
            (Priority::Payment, 5),
            (Priority::Bulk, 1),
            (Priority::Bulk, 3),
        ]
    );
    assert_eq!(stream.dropped(), 0);
}

#[test]
fn prio_1_a_full_stream_drops_the_oldest_of_the_lowest_class() {
    let inboxes = Inboxes::new(config(3));
    let stream = inboxes.stream(dest(1), &aspect("t.drop"));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(1));
    inboxes.deliver(&dest(1), None, Priority::Payment, &msg(2));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(3));
    inboxes.deliver(&dest(1), None, Priority::Control, &msg(4));
    assert_eq!(stream.len(), 3);
    assert_eq!(stream.dropped(), 1);
    let kept: Vec<u8> = std::iter::from_fn(|| stream.try_recv())
        .map(|m| m.payload[0])
        .collect();
    assert_eq!(kept, [4, 2, 3]);
}

#[test]
fn prio_1_a_lower_class_never_displaces_a_higher_one() {
    let inboxes = Inboxes::new(config(2));
    let stream = inboxes.stream(dest(1), &aspect("t.lower"));
    inboxes.deliver(&dest(1), None, Priority::Control, &msg(1));
    inboxes.deliver(&dest(1), None, Priority::Payment, &msg(2));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(3));
    assert_eq!(stream.dropped(), 1);
    let kept: Vec<u8> = std::iter::from_fn(|| stream.try_recv())
        .map(|m| m.payload[0])
        .collect();
    assert_eq!(kept, [1, 2]);
}

#[test]
fn within_one_full_class_the_oldest_goes() {
    let inboxes = Inboxes::new(config(2));
    let stream = inboxes.stream(dest(1), &aspect("t.same"));
    for byte in 1..=4 {
        inboxes.deliver(&dest(1), None, Priority::Sync, &msg(byte));
    }
    assert_eq!(stream.dropped(), 2);
    let kept: Vec<u8> = std::iter::from_fn(|| stream.try_recv())
        .map(|m| m.payload[0])
        .collect();
    assert_eq!(kept, [3, 4]);
}

#[test]
fn res_1_streams_share_a_byte_budget() {
    let inboxes = Inboxes::new(InboundConfig::new(100, 20));
    let one = inboxes.stream(dest(1), &aspect("t.one"));
    let two = inboxes.stream(dest(2), &aspect("t.two"));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(1));
    inboxes.deliver(&dest(2), None, Priority::Bulk, &msg(2));
    assert_eq!(inboxes.queued_bytes(), 16);
    inboxes.deliver(&dest(2), None, Priority::Bulk, &msg(3));
    assert!(inboxes.queued_bytes() <= 20);
    assert_eq!(two.dropped(), 1);
    assert_eq!(one.try_recv().unwrap().payload[0], 1);
    assert_eq!(two.try_recv().unwrap().payload[0], 3);
    assert_eq!(inboxes.queued_bytes(), 0);
    let too_big = Bytes::from(vec![9; 21]);
    inboxes.deliver(&dest(1), None, Priority::Control, &too_big);
    assert_eq!(one.dropped(), 1);
    assert_eq!(one.len(), 0);
}

#[test]
fn per_aspect_capacities_override_the_default() {
    let config = config(5).with_capacity(aspect("t.small"), 1);
    let inboxes = Inboxes::new(config);
    let small = inboxes.stream(dest(1), &aspect("t.small"));
    let big = inboxes.stream(dest(2), &aspect("t.big"));
    for byte in 0..3 {
        inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(byte));
        inboxes.deliver(&dest(2), None, Priority::Bulk, &msg(byte));
    }
    assert_eq!((small.len(), small.dropped()), (1, 2));
    assert_eq!((big.len(), big.dropped()), (3, 0));
}

#[test]
fn limits_never_pass_the_d8_maxima() {
    let config = InboundConfig::new(usize::MAX, usize::MAX);
    assert_eq!(config.default_capacity(), INBOUND_STREAM_DEFAULT);
    assert_eq!(config.total_bytes(), INBOUND_TOTAL_BYTES_MAX);
    let config = InboundConfig::default().with_capacity(aspect("t.x"), usize::MAX);
    assert_eq!(config.capacity(&aspect("t.x")), INBOUND_STREAM_DEFAULT);
}

#[test]
fn messages_for_no_stream_are_refused() {
    let inboxes = Inboxes::new(config(5));
    assert!(!inboxes.deliver(&dest(9), None, Priority::Bulk, &msg(1)));
}

#[test]
fn subscribing_twice_shares_one_stream() {
    let inboxes = Inboxes::new(config(5));
    let first = inboxes.stream(dest(1), &aspect("t.twice"));
    let second = inboxes.stream(dest(1), &aspect("t.twice"));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(1));
    assert_eq!(second.len(), 1);
    assert!(first.try_recv().is_some());
    assert_eq!(second.len(), 0);
}

#[test]
fn recv_waits_for_a_message_on_any_executor() {
    let inboxes = Inboxes::new(config(5));
    let stream = inboxes.stream(dest(1), &aspect("t.wait"));
    let sender = inboxes.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        sender.deliver(&dest(1), None, Priority::Bulk, &msg(7));
    });
    let got = block_on(stream.recv()).unwrap();
    assert_eq!(got.payload[0], 7);
    handle.join().unwrap();
}

#[test]
fn after_closing_recv_returns_whats_queued_then_none() {
    let inboxes = Inboxes::new(config(5));
    let stream = inboxes.stream(dest(1), &aspect("t.close"));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(1));
    inboxes.close();
    assert!(!inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(2)));
    assert_eq!(block_on(stream.recv()).unwrap().payload[0], 1);
    assert!(block_on(stream.recv()).is_none());
}

#[test]
fn closing_wakes_a_waiting_recv() {
    let inboxes = Inboxes::new(config(5));
    let stream = inboxes.stream(dest(1), &aspect("t.wake"));
    let closer = inboxes.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        closer.close();
    });
    assert!(block_on(stream.recv()).is_none());
    handle.join().unwrap();
}

#[test]
fn res_1_nothing_is_evicted_unless_that_makes_room() {
    let inboxes = Inboxes::new(InboundConfig::new(100, 20));
    let one = inboxes.stream(dest(1), &aspect("t.one"));
    let _two = inboxes.stream(dest(2), &aspect("t.two"));
    inboxes.deliver(&dest(2), None, Priority::Bulk, &msg(1));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(2));
    inboxes.deliver(&dest(1), None, Priority::Control, &[3; 14]);
    assert_eq!(one.dropped(), 1, "only the arrival, which can't fit");
    assert_eq!(one.len(), 1);
    assert_eq!(one.try_recv().unwrap().payload[0], 2);
    let three = Inboxes::new(InboundConfig::new(100, 30));
    let lone = three.stream(dest(1), &aspect("t.lone"));
    for byte in 0..3 {
        three.deliver(&dest(1), None, Priority::Bulk, &msg(byte));
    }
    three.deliver(&dest(1), None, Priority::Bulk, &[9; 31]);
    assert_eq!((lone.len(), lone.dropped()), (3, 1));
    assert_eq!(three.queued_bytes(), 24);
}

#[test]
fn a_dropped_handle_ends_its_stream_and_frees_its_bytes() {
    let inboxes = Inboxes::new(config(5));
    let first = inboxes.stream(dest(1), &aspect("t.end"));
    let second = inboxes.stream(dest(1), &aspect("t.end"));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(1));
    drop(first);
    assert_eq!(second.len(), 1);
    drop(second);
    assert_eq!(inboxes.queued_bytes(), 0);
    assert!(!inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(2)));
}

#[test]
fn a_message_keeps_its_sender_and_owns_its_bytes() {
    let inboxes = Inboxes::new(config(5));
    let stream = inboxes.stream(dest(1), &aspect("t.from"));
    let sender = kouneli_types::IdentityHash::from_bytes([4; 16]);
    let big = [5_u8; 64];
    inboxes.deliver(&dest(1), Some(sender), Priority::Bulk, &big[..8]);
    let got = stream.try_recv().unwrap();
    assert_eq!(got.from, Some(sender));
    assert_eq!(got.payload.len(), 8);
    assert!(stream.is_empty());
}

#[test]
fn two_waiting_handles_each_get_a_message() {
    let inboxes = Inboxes::new(config(5));
    let a = inboxes.stream(dest(1), &aspect("t.two"));
    let b = inboxes.stream(dest(1), &aspect("t.two"));
    let sender = inboxes.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        sender.deliver(&dest(1), None, Priority::Bulk, &msg(1));
        sender.deliver(&dest(1), None, Priority::Bulk, &msg(2));
    });
    let waiter = thread::spawn(move || block_on(b.recv()).map(|m| m.payload[0]));
    let mine = block_on(a.recv()).map(|m| m.payload[0]);
    let theirs = waiter.join().unwrap();
    handle.join().unwrap();
    let mut both = [mine.unwrap(), theirs.unwrap()];
    both.sort_unstable();
    assert_eq!(both, [1, 2]);
}

#[test]
fn the_futures_are_send() {
    fn is_send<T: Send>(_: &T) {}
    let inboxes = Inboxes::new(config(5));
    let stream = inboxes.stream(dest(1), &aspect("t.send"));
    is_send(&stream.recv());
    is_send(&stream);
}

#[test]
fn res_1_an_exact_fit_evicts_nothing() {
    let inboxes = Inboxes::new(InboundConfig::new(2, 16));
    let stream = inboxes.stream(dest(1), &aspect("t.exact"));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(1));
    inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(2));
    assert_eq!((stream.len(), stream.dropped()), (2, 0));
    assert!(!stream.is_empty());
    let whole = Inboxes::new(InboundConfig::new(2, 16));
    let one = whole.stream(dest(1), &aspect("t.whole"));
    whole.deliver(&dest(1), None, Priority::Bulk, &[7; 16]);
    assert_eq!((one.len(), one.dropped()), (1, 0));
    whole.deliver(&dest(1), None, Priority::Bulk, &[8; 17]);
    assert_eq!((one.len(), one.dropped()), (1, 1));
}

#[test]
fn deliver_says_whether_the_message_was_queued() {
    let inboxes = Inboxes::new(InboundConfig::new(1, 16));
    assert!(!inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(0)));
    let stream = inboxes.stream(dest(1), &aspect("t.full"));
    assert!(inboxes.deliver(&dest(1), None, Priority::Payment, &msg(1)));
    assert!(!inboxes.deliver(&dest(1), None, Priority::Bulk, &msg(2)));
    assert!(!inboxes.deliver(&dest(1), None, Priority::Control, &[9; 17]));
    assert_eq!((stream.len(), stream.dropped()), (1, 2));
    assert!(
        inboxes.deliver(&dest(1), None, Priority::Control, &msg(3)),
        "queued in the place of one it displaced"
    );
    assert_eq!((stream.len(), stream.dropped()), (1, 3));
}
