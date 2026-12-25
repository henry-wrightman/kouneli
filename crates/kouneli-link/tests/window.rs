//! A link's window between real peers (ADR 0020): the sender grows towards
//! what the receiver allows, one message for each acknowledgement, its
//! retries go no further than any receiver takes, and a link whose gap isn't
//! filled closes (D148).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{Peers, exchange, open, peers};
use kouneli_link::{
    CHANNEL_WINDOW, CHANNEL_WINDOW_MAX, CloseReason, EARLY_AHEAD_MAX, GAP_MAX_US, LinkError,
    LinkEvent, LinkId, LinkPacket, MAX_TRIES,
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

/// With 64 sent to a receiver that has narrowed to 8, the 56 it refused wait
/// their turn, spending no tries, however often the gap's message is lost.
#[test]
fn retries_go_no_further_than_any_receiver_takes() {
    let mut p = peers();
    let (id, _lost) = grown(&mut p);
    assert!(p.b.set_accept_span(id, CHANNEL_WINDOW));
    let mut now = NOW;
    let mut last = None;
    for sent in 1..CHANNEL_WINDOW_MAX {
        let message = p.a.send(id, b"m", now).unwrap();
        let taken = p.b.handle(&message.packet(), now);
        assert_eq!(taken.is_ok(), sent < CHANNEL_WINDOW);
        for ack in taken.iter().flat_map(|out| &out.send) {
            p.a.handle(&ack.packet(), now).unwrap();
        }
    }
    for _ in 1..MAX_TRIES {
        let due = p.a.next_deadline().unwrap();
        assert!(due > now, "none is due at once again");
        now = due;
        let mut retries = p.a.poll(now).send;
        assert_eq!(retries.len(), 1);
        last = retries.pop();
    }
    // The gap's last try arrives, and the rest follow, a window at a time.
    let mut arriving = vec![last.unwrap()];
    let mut rounds = 0;
    while !arriving.is_empty() {
        for message in &arriving {
            let out = p.b.handle(&message.packet(), now).unwrap();
            p.a.handle(&out.send[0].packet(), now).unwrap();
        }
        assert!(p.a.next_deadline().unwrap() <= now || p.a.link(id).unwrap().outstanding() == 0);
        arriving = p.a.poll(now).send;
        assert!(arriving.len() <= CHANNEL_WINDOW);
        rounds += 1;
    }
    assert_eq!((p.a.link(id).unwrap().outstanding(), rounds), (0, 8));
}

#[test]
fn a_link_holding_many_behind_one_gap_too_long_closes() {
    let mut p = peers();
    let (id, _lost) = grown(&mut p);
    for _ in 1..CHANNEL_WINDOW {
        assert!(ahead(&mut p, id));
    }
    // The peer is still there, sending one more behind the same gap.
    let more = p.a.send(id, b"m", NOW).unwrap();
    p.b.handle(&more.packet(), NOW + GAP_MAX_US / 2).unwrap();
    assert_eq!(p.b.early(), CHANNEL_WINDOW);
    let over = NOW + GAP_MAX_US;
    assert_eq!(p.b.next_deadline(), Some(over));
    assert!(p.b.poll(over - 1).events.is_empty());
    let out = p.b.poll(over);
    assert_eq!(out.events, [LinkEvent::Closed(id, CloseReason::Timeout)]);
    assert_eq!((out.send.len(), p.b.early()), (1, 0));
}

/// What a link holds within the usual window never closes it, so one that
/// never widened, as on a slow interface, closes as it did before.
#[test]
fn a_gap_within_the_usual_window_closes_no_link() {
    let mut p = peers();
    let (id, _lost) = grown(&mut p);
    for _ in 2..CHANNEL_WINDOW {
        assert!(ahead(&mut p, id));
    }
    let more = p.a.send(id, b"m", NOW).unwrap();
    p.b.handle(&more.packet(), NOW + GAP_MAX_US / 2).unwrap();
    assert_eq!(p.b.early(), CHANNEL_WINDOW - 1);
    assert!(p.b.poll(NOW + GAP_MAX_US).events.is_empty());
    assert!(p.b.link(id).is_some());
}

/// Filling a gap starts the time afresh for the next one.
#[test]
fn a_gap_is_timed_from_when_it_opened() {
    let mut p = peers();
    let (id, first) = grown(&mut p);
    let _second = p.a.send(id, b"gap", NOW).unwrap();
    for _ in 0..CHANNEL_WINDOW {
        assert!(ahead(&mut p, id));
    }
    let filled = NOW + GAP_MAX_US - 1;
    let out = p.b.handle(&first.packet(), filled).unwrap();
    assert_eq!(out.events, [LinkEvent::Messages(id, vec![b"gap".to_vec()])]);
    // A duplicate, or one more behind the same gap, doesn't.
    let _ = p.b.handle(&first.packet(), filled + 5).unwrap();
    let more = p.a.send(id, b"m", NOW).unwrap();
    let _ = p.b.handle(&more.packet(), filled + 9).unwrap();
    assert!(p.b.poll(filled + GAP_MAX_US - 1).events.is_empty());
    assert_eq!(p.b.poll(filled + GAP_MAX_US).events.len(), 1);
}

/// A sender whose acknowledgements are lost over and over, all but each
/// message's last, still fills its gap in time. Retries go 8 messages at a
/// time, so the gap's message waits for the ones before it (D148).
#[test]
fn a_gap_that_waits_behind_lost_acknowledgements_is_filled_in_time() {
    for (rtt_s, gap) in [(2, 40), (5, 24), (24, 8)] {
        let rtt = rtt_s * 1_000_000;
        let mut p = peers();
        let id = open(&mut p);
        assert!(p.a.set_send_limit(id, CHANNEL_WINDOW_MAX));
        assert!(p.b.set_accept_span(id, CHANNEL_WINDOW_MAX));
        let mut now = NOW;
        // Until the round trip is learned.
        for _ in 0..120 {
            let message = p.a.send(id, b"m", now).unwrap();
            let out = p.b.handle(&message.packet(), now).unwrap();
            now += rtt;
            p.a.handle(&out.send[0].packet(), now).unwrap();
        }
        let mut acks = Vec::new();
        for sent in 0..CHANNEL_WINDOW_MAX {
            let message = p.a.send(id, b"m", now).unwrap();
            if sent != gap {
                let out = p.b.handle(&message.packet(), now).unwrap();
                if sent > gap {
                    acks.extend(out.send);
                }
            }
        }
        now += rtt;
        for ack in &acks {
            p.a.handle(&ack.packet(), now).unwrap();
        }
        assert_eq!(p.a.link(id).unwrap().outstanding(), gap + 1);
        let mut tries = 1;
        while p.a.link(id).unwrap().outstanding() > 0 {
            now = now.max(p.a.next_deadline().unwrap());
            assert!(p.b.poll(now).events.is_empty(), "gap {gap}, at {now}");
            let retries = p.a.poll(now);
            assert!(retries.events.is_empty() && !retries.send.is_empty());
            tries += 1;
            if tries == MAX_TRIES {
                now += rtt;
                for message in &retries.send {
                    let out = p.b.handle(&message.packet(), now).unwrap();
                    p.a.handle(&out.send[0].packet(), now).unwrap();
                }
                tries = 1;
            }
        }
        assert_eq!(p.b.early(), 0);
    }
}
