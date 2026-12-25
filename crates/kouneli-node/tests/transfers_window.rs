//! A transfer's window on its link (ADR 0020): the sender widens it only
//! as far as the receiver's window frame allows, one message for each
//! acknowledgement, and never on a slow interface.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, keys, pump};
use kouneli_core::{InboundConfig, Inboxes};
use kouneli_link::{CHANNEL_WINDOW, LinkEvent, LinkId, LinkPacket, LinkTable};
use kouneli_node::Engine;
use kouneli_route::Millis;
use kouneli_route::RouterConfig;
use kouneli_transfer::{Frame, STALL_US};
use kouneli_types::limits::MTU;
use kouneli_types::{Delivery, Destination, Priority, Urgency};
use kouneli_wire::{Packet, PacketType};

const US: u64 = 1_000_000;

/// A sender on an interface of `bitrate_bps`, with its link to a
/// responder that answers by hand open.
fn opened(bitrate_bps: u64) -> (Engine, Responder) {
    let make = |seed| {
        let inboxes = Inboxes::new(InboundConfig::default());
        let mut engine = Engine::new(keys(seed), RouterConfig::default(), inboxes).unwrap();
        assert!(engine.open_interface(LINK, bitrate_bps, false, NOW));
        engine
    };
    let mut a = make(1);
    let mut b = make(10);
    let to = b.register(&aspect(), NOW);
    pump(&mut b, &mut a);
    let mut responder = Responder {
        table: LinkTable::new(4),
        to,
        id: None,
    };
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    while responder.hear(&mut a).1 > 0 {}
    assert_eq!(a.links(), 1);
    (a, responder)
}

struct Responder {
    table: LinkTable,
    to: Destination,
    id: Option<LinkId>,
}

impl Responder {
    /// Takes `a`'s frames, answering the link's own packets, and returns
    /// the acknowledgements of messages, held back, and how many came.
    fn hear(&mut self, a: &mut Engine) -> (Vec<LinkPacket>, usize) {
        let mut acks = Vec::new();
        let mut count: usize = 0;
        while let Some((_, bytes)) = a.next_frame(NOW) {
            let packet = Packet::parse(&bytes, MTU).unwrap();
            let output = if packet.flags.packet_type == PacketType::LinkRequest {
                self.id = Some(LinkId::of_request(&packet));
                self.table.accept_request(&keys(10), self.to, &packet, US)
            } else {
                self.table.handle(&packet, US)
            };
            let Ok(output) = output else { continue };
            let messages = output
                .events
                .iter()
                .any(|event| matches!(event, LinkEvent::Messages(..)));
            if messages {
                count = count.checked_add(1).unwrap();
                acks.extend(output.send);
                continue;
            }
            for reply in output.send {
                a.receive(LINK, &reply.packet().encode(MTU).unwrap(), NOW);
            }
        }
        (acks, count)
    }

    fn answer(&mut self, a: &mut Engine, frame: &Frame<'_>) {
        let bytes = frame.encode().unwrap();
        let packet = self.table.send(self.id.unwrap(), &bytes, US).unwrap();
        a.receive(LINK, &packet.packet().encode(MTU).unwrap(), NOW);
    }
}

/// How many frames `a` sends in each of four rounds of a large transfer,
/// with the round's acknowledgements delivered only after it, once the
/// responder has sent `answers`.
fn rounds(bitrate_bps: u64, answers: &[Frame<'_>]) -> Vec<usize> {
    let (mut a, mut responder) = opened(bitrate_bps);
    let to = responder.to;
    a.send_transfer(&to, Priority::Bulk, &[7; 100_000], Urgency::Necessary, NOW)
        .unwrap();
    for answer in answers {
        responder.answer(&mut a, answer);
    }
    (0..4).map(|_| round(&mut a, &mut responder)).collect()
}

/// How many messages `a` sends before it waits, with their
/// acknowledgements delivered after.
fn round(a: &mut Engine, responder: &mut Responder) -> usize {
    let (acks, count) = responder.hear(a);
    for ack in acks {
        a.receive(LINK, &ack.packet().encode(MTU).unwrap(), NOW);
    }
    count
}

const fn window(span: u16) -> Frame<'static> {
    Frame::Window { span }
}

#[test]
fn the_answer_to_its_transfer_takes_the_window_back_to_eight() {
    // One for another transfer changes nothing.
    let other = Frame::Received { id: 9 };
    assert_eq!(rounds(10_000_000, &[window(64), other]), [6, 12, 24, 48]);
    for answer in [Frame::Received { id: 0 }, Frame::Refuse { id: 0 }] {
        let (mut a, mut responder) = opened(10_000_000);
        let to = responder.to;
        for size in [3_000, 100_000] {
            a.send_transfer(&to, Priority::Bulk, &vec![7; size], Urgency::Necessary, NOW)
                .unwrap();
        }
        responder.answer(&mut a, &window(64));
        // The first transfer's 9 messages, which grow the window to 17.
        assert_eq!(
            [round(&mut a, &mut responder), round(&mut a, &mut responder)],
            [6, 3]
        );
        responder.answer(&mut a, &answer);
        assert_eq!(round(&mut a, &mut responder), 6, "{answer:?}");
    }
}

/// A transfer whose answer never comes is given up. The window goes back to
/// 8 then, as the receiver's does, unless another transfer is waiting to use
/// it: that one's answer takes it back.
#[test]
fn a_transfer_given_up_takes_the_window_back_to_eight_if_none_follows() {
    for (follows, next) in [(false, 6), (true, 15)] {
        let (mut a, mut responder) = opened(10_000_000);
        let to = responder.to;
        let send = |a: &mut Engine, size| {
            a.send_transfer(&to, Priority::Bulk, &vec![7; size], Urgency::Necessary, NOW)
                .unwrap()
        };
        let given_up = send(&mut a, 3_000);
        if follows {
            send(&mut a, 100_000);
        }
        responder.answer(&mut a, &window(64));
        while round(&mut a, &mut responder) > 0 {}
        a.tick(Millis(NOW.0.checked_add(STALL_US / 1_000).unwrap()));
        assert_eq!(given_up.delivery(), Delivery::Unconfirmed);
        if !follows {
            send(&mut a, 100_000);
        }
        assert_eq!(round(&mut a, &mut responder), next, "follows: {follows}");
    }
}

#[test]
fn without_a_window_frame_a_transfer_keeps_six_of_eight() {
    assert_eq!(rounds(10_000_000, &[]), [6, 6, 6, 6]);
}

#[test]
fn a_window_frame_lets_the_window_grow_with_acknowledgements() {
    // Each acknowledgement adds one, so the window doubles each round,
    // less the two places a transfer leaves for messages.
    assert_eq!(rounds(10_000_000, &[window(64)]), [6, 12, 24, 48]);
}

#[test]
fn a_window_frame_grows_it_only_as_far_as_it_says() {
    assert_eq!(rounds(10_000_000, &[window(12)]), [6, 10, 10, 10]);
    assert_eq!(rounds(10_000_000, &[window(16)]), [6, 12, 14, 14]);
}

#[test]
fn res_3_on_a_slow_interface_a_window_frame_changes_nothing() {
    assert_eq!(rounds(500_000, &[window(64)]), [6, 6, 6, 6]);
}

/// Delivers frames between `a` and `b` at `now` until neither has one,
/// losing `a`'s frame number `lose`. Returns how many `a` sent.
fn settle_losing(a: &mut Engine, b: &mut Engine, now: Millis, lose: usize) -> usize {
    let mut sent: usize = 0;
    loop {
        let mut moved = false;
        while let Some((on, bytes)) = b.next_frame(now) {
            moved = true;
            a.receive(on, &bytes, now);
        }
        while let Some((on, bytes)) = a.next_frame(now) {
            moved = true;
            sent = sent.checked_add(1).unwrap();
            if sent != lose {
                b.receive(on, &bytes, now);
            }
        }
        if !moved {
            return sent;
        }
    }
}

/// A receiver holding a transfer takes messages far ahead of a gap, so the
/// one lost message is all the sender sends again.
#[test]
fn a_lost_message_costs_one_retry_with_the_wide_window() {
    let (mut a, _) = engine(1);
    let (mut b, inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    let _ = settle_losing(&mut a, &mut b, NOW, 0);
    a.send_transfer(&to, Priority::Bulk, &[7; 40_000], Urgency::Normal, NOW)
        .unwrap();
    // With the window of 8, the sender would stop within 8 of the gap.
    let sent = settle_losing(&mut a, &mut b, NOW, 40);
    assert!(sent > 40 + 2 * CHANNEL_WINDOW, "{sent}");
    assert!(stream.is_empty());
    let retry = Millis(NOW.0.checked_add(2_000).unwrap());
    a.tick(retry);
    let again: Vec<_> = std::iter::from_fn(|| a.next_frame(retry)).collect();
    assert_eq!(again.len(), 1, "only the lost message");
    for (on, bytes) in again {
        b.receive(on, &bytes, retry);
    }
    let _ = settle_losing(&mut a, &mut b, retry, 0);
    assert_eq!(stream.try_recv().unwrap().payload.len(), 40_000);
}
