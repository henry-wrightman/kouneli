//! Edges of sending a transfer (decision register D137): the size limit
//! exactly, a path through a closed interface, the count of transfers held,
//! and the driver woken only when something was queued.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use common::{LINK, NOW, aspect, engine, pump};
use kouneli_core::Backend;
use kouneli_node::{Engine, NodeBackend};
use kouneli_types::limits::TRANSFER_PAYLOAD_MAX;
use kouneli_types::{Destination, Priority, SendError, Urgency};

/// A sender `a` that has heard `b`'s destination.
fn pair() -> (Engine, Engine, Destination) {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    (a, b, to)
}

#[test]
fn a_transfer_of_exactly_the_limit_is_taken_and_counted() {
    let (mut a, _b, to) = pair();
    assert_eq!(a.transfers_sending(), 0);
    let payload = vec![0; TRANSFER_PAYLOAD_MAX];
    a.send_transfer(&to, Priority::Bulk, &payload, Urgency::Normal, NOW)
        .unwrap();
    assert_eq!(a.transfers_sending(), 1);
}

#[test]
fn a_path_through_a_closed_interface_is_no_path() {
    let (mut a, _b, to) = pair();
    a.close_interface(LINK);
    assert_eq!(
        a.send_transfer(&to, Priority::Bulk, &[1], Urgency::Normal, NOW)
            .err(),
        Some(SendError::NoPath)
    );
    assert_eq!(a.transfers_sending(), 0);
}

#[test]
fn the_backend_wakes_the_driver_only_when_a_transfer_queued_something() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let (a, _b, to) = pair();
    let backend = NodeBackend::new(a, || NOW).with_notify(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let too_large = Bytes::from(vec![0; TRANSFER_PAYLOAD_MAX.checked_add(1).unwrap()]);
    let refused = backend.send_transfer(&to, Priority::Bulk, too_large, Urgency::Normal);
    assert!(refused.is_err());
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    backend
        .send_transfer(
            &to,
            Priority::Bulk,
            Bytes::from_static(b"x"),
            Urgency::Normal,
        )
        .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1, "its link's request");
}
