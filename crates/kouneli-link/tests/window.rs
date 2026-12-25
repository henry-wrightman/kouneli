//! A link's window between real peers (ADR 0020): the sender grows towards
//! what the receiver allows, one message for each acknowledgement.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{Peers, exchange, open, peers};
use kouneli_link::{
    CHANNEL_WINDOW, CHANNEL_WINDOW_MAX, EARLY_AHEAD_MAX, LinkError, LinkId, LinkPacket,
};

#[test]
fn the_sender_grows_towards_what_the_receiver_allows() {
    let mut p = peers();
    let id = open(&mut p);
    assert_eq!(p.a.link(id).unwrap().window(), CHANNEL_WINDOW);
    assert!(p.a.set_send_limit(id, CHANNEL_WINDOW_MAX));
    assert!(p.b.set_accept_span(id, CHANNEL_WINDOW_MAX));
    assert_eq!(p.b.link(id).unwrap().accept_span(), CHANNEL_WINDOW_MAX);
    let mut now = 3_000;
    for round in 0..3 {
        let window = p.a.link(id).unwrap().window();
        let sent: Vec<_> = std::iter::from_fn(|| p.a.send(id, b"m", now).ok()).collect();
        assert_eq!(sent.len(), window, "round {round}");
        assert_eq!(p.a.send(id, b"m", now).err(), Some(LinkError::WindowFull));
        for message in &sent {
            let out = p.b.handle(&message.packet(), now).unwrap();
            for ack in &out.send {
                p.a.handle(&ack.packet(), now).unwrap();
            }
        }
        // One more for each acknowledgement, up to the receiver's limit.
        let grown = (window * 2).min(CHANNEL_WINDOW_MAX);
        assert_eq!(p.a.link(id).unwrap().window(), grown);
        now += 1_000;
    }
}

#[test]
fn a_link_not_open_takes_no_window() {
    let mut p = peers();
    let (id, _) = p.a.initiate(common::dest(), &p.keys.public(), 0).unwrap();
    assert!(!p.a.set_send_limit(id, CHANNEL_WINDOW_MAX));
    assert!(!p.a.set_accept_span(id, CHANNEL_WINDOW_MAX));
}

const NOW: u64 = 3_000;

/// A link from `a` to `b` with `a`'s window grown to the most, and the
/// message `b` expects next, held back.
fn grown(p: &mut Peers) -> (LinkId, LinkPacket) {
    let id = open(p);
    assert!(p.a.set_send_limit(id, CHANNEL_WINDOW_MAX));
    assert!(p.b.set_accept_span(id, CHANNEL_WINDOW_MAX));
    for _ in CHANNEL_WINDOW..CHANNEL_WINDOW_MAX {
        exchange(&mut p.a, &mut p.b, id, b"m", NOW);
    }
    (id, p.a.send(id, b"gap", NOW).unwrap())
}

/// Sends `b` a message on `id` past its gap; whether `b` took it.
fn ahead(p: &mut Peers, id: LinkId) -> bool {
    let message = p.a.send(id, b"m", NOW).unwrap();
    p.b.handle(&message.packet(), NOW).is_ok()
}

#[test]
fn res_3_messages_far_ahead_wait_only_while_few_wait_over_every_link() {
    let mut p = peers();
    let full = CHANNEL_WINDOW_MAX - 1;
    // Links filled so the table reaches the most exactly when the last
    // holds `last_holds`, past the messages within its window, which always
    // wait: so the next on it is refused by the bound alone.
    let last_holds = 22;
    let rest = EARLY_AHEAD_MAX - last_holds;
    let mut counts = vec![rest % full];
    counts.extend(std::iter::repeat_n(full, rest / full));
    counts.push(last_holds);
    let mut links = Vec::new();
    for count in counts {
        let (id, gap) = grown(&mut p);
        for _ in 0..count {
            assert!(ahead(&mut p, id));
        }
        links.push((id, gap));
    }
    assert_eq!(p.b.early(), EARLY_AHEAD_MAX);
    let (last, _) = *links.last().unwrap();
    assert!(!ahead(&mut p, last), "past the most, none far ahead");
    // A message within the window still waits, on any link.
    let (near, _) = grown(&mut p);
    for _ in 1..CHANNEL_WINDOW {
        assert!(ahead(&mut p, near));
    }
    assert!(!ahead(&mut p, near));
    // Once a gap fills, the room comes back.
    let (_, gap) = &links[1];
    let out = p.b.handle(&gap.packet(), NOW).unwrap();
    assert!(!out.send.is_empty());
    assert!(p.b.early() < EARLY_AHEAD_MAX);
    assert!(ahead(&mut p, last));
    // A link that closes leaves the count.
    let before = p.b.early();
    p.b.close(last).unwrap();
    assert!(p.b.early() < before);
}
