//! Closing links that have gone quiet (decision register D43): a node closes
//! a link it opened once it has sent nothing on it for a while, before the
//! link's first keepalive, and starts another at the next send.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, pump};
use kouneli_link::{CONTEXT_CHANNEL, CONTEXT_LINK_CLOSE, CONTEXT_LINK_PROOF};
use kouneli_node::{Engine, LINK_IDLE_US};
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, Priority};
use kouneli_wire::{Packet, PacketType};

/// `us` microseconds after `base`.
fn at(base: Millis, us: u64) -> Millis {
    Millis(base.0.checked_add(us.checked_div(1_000).unwrap()).unwrap())
}

/// Delivers every frame `from` has waiting to `to` at `now`, and returns
/// each one's type and context.
fn pump_at(from: &mut Engine, to: &mut Engine, now: Millis) -> Vec<(PacketType, u8)> {
    std::iter::from_fn(|| from.next_frame(now))
        .map(|(interface, bytes)| {
            assert_eq!(interface, LINK);
            to.receive(LINK, &bytes, now);
            let packet = Packet::parse(&bytes, MTU).unwrap();
            (packet.flags.packet_type, packet.context)
        })
        .collect()
}

/// A and B, with a link from A to B opened at `NOW`.
fn opened() -> (Engine, Engine, Destination) {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    assert_eq!((a.links(), b.links()), (1, 1));
    (a, b, to)
}

#[test]
fn an_idle_link_closes_before_its_first_keepalive() {
    let (mut a, mut b, _) = opened();
    let idle = at(NOW, LINK_IDLE_US);
    assert!(a.next_wake() <= idle);
    let before = Millis(idle.0.checked_sub(1).unwrap());
    a.tick(before);
    assert_eq!(a.links(), 1);
    assert!(
        pump_at(&mut a, &mut b, before).is_empty(),
        "nothing due yet"
    );
    b.tick(idle);
    assert_eq!(b.links(), 1, "the responder waits for the close");
    a.tick(idle);
    assert_eq!(a.links(), 0);
    assert_eq!(
        pump_at(&mut a, &mut b, idle),
        [(PacketType::Data, CONTEXT_LINK_CLOSE)],
        "a close, and no keepalive"
    );
    assert_eq!(b.links(), 0);
}

#[test]
fn sending_keeps_a_link_open() {
    let (mut a, mut b, to) = opened();
    let half = at(NOW, LINK_IDLE_US.checked_div(2).unwrap());
    a.send(&to, Priority::Bulk, b"again", half).unwrap();
    pump_at(&mut a, &mut b, half);
    pump_at(&mut b, &mut a, half);
    a.tick(at(NOW, LINK_IDLE_US));
    assert_eq!(a.links(), 1);
    let idle = at(half, LINK_IDLE_US);
    assert!(a.next_wake() <= idle);
    a.tick(idle);
    assert_eq!(a.links(), 0);
}

#[test]
fn the_next_send_after_an_idle_close_starts_another_link() {
    let (mut a, mut b, to) = opened();
    let idle = at(NOW, LINK_IDLE_US);
    a.tick(idle);
    pump_at(&mut a, &mut b, idle);
    a.send(&to, Priority::Bulk, b"later", idle).unwrap();
    let sent = pump_at(&mut a, &mut b, idle);
    assert!(sent.contains(&(PacketType::LinkRequest, 0)));
    assert!(pump_at(&mut b, &mut a, idle).contains(&(PacketType::Proof, CONTEXT_LINK_PROOF)));
    pump_at(&mut a, &mut b, idle);
    assert_eq!((a.links(), b.links()), (1, 1));
}

/// Idle close never drops a message waiting for its acknowledgement: the
/// message's tries run out first, even with retries at their longest wait.
#[test]
fn a_message_never_acknowledged_ends_its_link_before_it_could_go_idle() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(10);
    let to = b.register(&aspect(), NOW);
    pump_at(&mut b, &mut a, NOW);
    a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    pump_at(&mut a, &mut b, NOW);
    // A slow handshake makes for a long round trip, so every retry waits
    // as long as it can.
    let slow = at(NOW, 59_000_000);
    pump_at(&mut b, &mut a, slow);
    pump_at(&mut a, &mut b, slow);
    assert_eq!(a.links(), 1);
    a.send(&to, Priority::Bulk, b"lost", slow).unwrap();
    while a.next_frame(slow).is_some() {}
    let idle = at(slow, LINK_IDLE_US);
    let mut last = slow;
    while a.links() == 1 {
        last = a.next_wake();
        assert!(last < idle, "still open at {last:?}");
        a.tick(last);
        while a.next_frame(last).is_some() {}
    }
    assert!(
        last >= at(slow, 300_000_000),
        "retries waited their longest"
    );
}

#[test]
fn a_node_that_wakes_late_still_retries_a_waiting_message() {
    let (mut a, mut b, to) = opened();
    a.send(&to, Priority::Bulk, b"lost", NOW).unwrap();
    while a.next_frame(NOW).is_some() {}
    let first_retry = a.next_wake();
    a.tick(first_retry);
    while a.next_frame(first_retry).is_some() {}
    // Asleep past the idle time, but not so long that the link is stale.
    let late = at(first_retry, 400_000_000);
    a.tick(late);
    assert_eq!(a.links(), 1);
    let sent = pump_at(&mut a, &mut b, late);
    assert!(
        sent.contains(&(PacketType::Data, CONTEXT_CHANNEL)),
        "{sent:?}"
    );
    // The acknowledgement leaves the link idle, and the next tick closes it.
    pump_at(&mut b, &mut a, late);
    assert!(a.next_wake() <= late);
    a.tick(late);
    assert_eq!(a.links(), 0);
}
