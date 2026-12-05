//! A transfer not marked necessary never goes on a low-bandwidth interface
//! (spec §13, decision register D137), even when the link this node already
//! opened to the destination is on one and the path has since moved to a
//! fast interface (D86 leaves the link where it is).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the helpers are shared; these tests use two interfaces of their own"
)]
mod common;

use common::{NOW, aspect, keys};
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_node::{ANNOUNCE_INTERVAL, Engine};
use kouneli_route::{Millis, RouterConfig};
use kouneli_types::{Delivery, Destination, InterfaceId, Priority, SendError, Urgency};

const SLOW: InterfaceId = InterfaceId::new(1);
const FAST: InterfaceId = InterfaceId::new(2);

/// An engine with a slow and a fast interface.
fn engine(seed: u8) -> Engine {
    let inboxes = Inboxes::new(InboundConfig::default());
    let mut engine = Engine::new(keys(seed), RouterConfig::default(), inboxes).unwrap();
    assert!(engine.open_interface(SLOW, 300, false, NOW));
    assert!(engine.open_interface(FAST, 10_000_000, false, NOW));
    engine
}

/// Delivers `from`'s frames at `now` to `to`, on the interface each left
/// by, unless it is `skip`. Returns how many were delivered.
fn deliver(from: &mut Engine, to: &mut Engine, now: Millis, skip: Option<InterfaceId>) -> usize {
    std::iter::from_fn(|| from.next_frame(now))
        .filter(|(on, _)| Some(*on) != skip)
        .map(|(on, bytes)| to.receive(on, &bytes, now))
        .count()
}

/// `a` with a link to `b`'s destination on the slow interface, and a path
/// to it that has since moved to the fast one.
fn slow_link_fast_path() -> (Engine, Engine, Destination) {
    let mut a = engine(1);
    let mut b = engine(10);
    let to = b.register(&aspect(), NOW);
    deliver(&mut b, &mut a, NOW, Some(FAST));
    a.send(&to, Priority::Bulk, b"hi", NOW).unwrap();
    while deliver(&mut a, &mut b, NOW, None) > 0 || deliver(&mut b, &mut a, NOW, None) > 0 {}
    assert_eq!(a.links(), 1);
    let later = Millis(NOW.0.checked_add(ANNOUNCE_INTERVAL.0).unwrap());
    b.tick(later);
    deliver(&mut b, &mut a, later, Some(SLOW));
    (a, b, to)
}

#[test]
fn a_link_on_a_slow_interface_carries_no_normal_transfer() {
    let (mut a, _b, to) = slow_link_fast_path();
    let later = Millis(NOW.0.checked_add(ANNOUNCE_INTERVAL.0).unwrap());
    assert_eq!(
        a.send_transfer(&to, Priority::Bulk, &[1; 100], Urgency::Normal, later)
            .err(),
        Some(SendError::NotPermitted)
    );
    a.send_transfer(&to, Priority::Bulk, &[1; 100], Urgency::Necessary, later)
        .unwrap();
}

/// `a` with two transfers queued to `b`'s destination over the fast
/// interface, which then closes; `b` is heard again over the slow one.
fn fast_then_slow() -> (Engine, Destination, Vec<kouneli_types::SendReceipt>, Millis) {
    let mut a = engine(1);
    let mut b = engine(10);
    let to = b.register(&aspect(), NOW);
    deliver(&mut b, &mut a, NOW, Some(SLOW));
    let receipts = (0..2)
        .map(|_| {
            a.send_transfer(&to, Priority::Bulk, &[1; 100], Urgency::Normal, NOW)
                .unwrap()
        })
        .collect();
    a.close_interface(FAST);
    let later = Millis(NOW.0.checked_add(ANNOUNCE_INTERVAL.0).unwrap());
    b.tick(later);
    deliver(&mut b, &mut a, later, Some(FAST));
    (a, to, receipts, later)
}

#[test]
fn a_waiting_transfer_starts_no_link_on_a_slow_interface() {
    let (mut a, _to, receipts, later) = fast_then_slow();
    while a.next_frame(later).is_some() {}
    let ended: Vec<Delivery> = receipts.iter().map(|r| r.delivery()).collect();
    assert_eq!(ended, [Delivery::Unconfirmed, Delivery::Unconfirmed]);
    assert_eq!(a.links(), 0);
}

#[test]
fn a_waiting_transfer_doesnt_take_a_link_on_a_slow_interface() {
    let (mut a, to, receipts, later) = fast_then_slow();
    // A message opens a link on the slow interface, the path's now.
    a.send(&to, Priority::Bulk, b"hi", later).unwrap();
    assert_eq!(a.links(), 1);
    while a.next_frame(later).is_some() {}
    assert_eq!(receipts[1].delivery(), Delivery::Unconfirmed);
    assert_eq!(a.transfers_sending(), 0);
}
