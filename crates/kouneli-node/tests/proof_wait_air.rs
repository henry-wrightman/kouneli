//! A single packet's proof wait on an interface with LoRa timing (D93, D97):
//! it counts from the driver's report that the packet ended on the air, and
//! from each later frame's there while it runs.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use core::time::Duration;

use kouneli_core::Inbound;
use kouneli_node::{AirTiming, Engine, PROOF_WAIT, QUEUE_WAIT_MAX};
use kouneli_route::Millis;
use kouneli_types::{Delivery, Destination, Priority, SendReceipt};
use common::{LINK, NOW, aspect, engine, pump};

/// `a` and `b`, `b`'s destination announced to `a`, links off, and `a`'s
/// interface given LoRa timing when `timed`.
fn pair(timed: bool) -> (Engine, Engine, Destination, Inbound) {
    let (mut a, _) = engine(1);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.set_open_links(false);
    let ms = Duration::from_millis;
    let timing = AirTiming::new(ms(100), ms(10), ms(800), None).unwrap();
    assert!(!timed || a.set_air_timing(LINK, timing));
    (a, b, to, stream)
}

fn later(ms: u64) -> Millis {
    Millis(NOW.0.checked_add(ms).unwrap())
}

/// A queue wait and a proof wait: how long after the handover a receipt
/// can wait at most.
fn bound() -> u64 {
    QUEUE_WAIT_MAX.0.checked_add(PROOF_WAIT.0).unwrap()
}

/// `a` sends to `to` and hands the frame to its driver at `NOW`; the driver
/// reports it ended on the air at `ended`, if at all, and `b` proves it
/// then, its proof reaching `a` a second later.
fn sent(timed: bool, ended: Option<u64>) -> SendReceipt {
    let (mut a, mut b, to, _stream) = pair(timed);
    let receipt = a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
    let (interface, frame) = a.next_frame(NOW).unwrap();
    let Some(ended) = ended.map(later) else {
        return receipt;
    };
    a.frame_sent(interface, &frame, ended);
    b.receive(LINK, &frame, ended);
    let (_, proof) = b.next_frame(ended).unwrap();
    a.receive(LINK, &proof, Millis(ended.0.checked_add(1_000).unwrap()));
    receipt
}

#[test]
fn on_a_timed_interface_the_proof_wait_counts_from_the_air_report_within_a_bound() {
    let ended = PROOF_WAIT.0.checked_add(2_000).unwrap();
    assert_eq!(sent(true, Some(ended)).delivery(), Delivery::Delivered);
    // Elsewhere it counts from the handover, and the report is ignored.
    assert_eq!(sent(false, Some(ended)).delivery(), Delivery::Unconfirmed);
    // A report counts as no later than a queue wait after the handover.
    let last = bound().checked_sub(2_000).unwrap();
    assert_eq!(sent(true, Some(last)).delivery(), Delivery::Delivered);
    assert_eq!(sent(true, Some(bound())).delivery(), Delivery::Unconfirmed);
}

#[test]
fn an_unreported_packet_waits_the_bound_unless_its_interface_closes() {
    for closes in [false, true] {
        let (mut a, _b, to, _stream) = pair(true);
        let receipt = a.send(&to, Priority::Bulk, b"m", NOW).unwrap();
        assert!(a.next_frame(NOW).is_some());
        if closes {
            a.close_interface(LINK);
        }
        let bound = later(if closes { PROOF_WAIT.0 } else { bound() });
        a.tick(Millis(bound.0.checked_sub(1).unwrap()));
        assert_eq!(receipt.delivery(), Delivery::Pending, "closes: {closes}");
        assert!(a.next_wake() <= bound);
        a.tick(bound);
        assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    }
}

#[test]
fn a_wait_runs_on_while_the_nodes_later_frames_hold_the_channel() {
    let (mut a, mut b, to, _stream) = pair(true);
    let first = a.send(&to, Priority::Bulk, b"first", NOW).unwrap();
    let _second = a.send(&to, Priority::Bulk, b"second", NOW).unwrap();
    let frames: Vec<_> = std::iter::from_fn(|| a.next_frame(NOW)).collect();
    assert_eq!(frames.len(), 2);
    a.frame_sent(LINK, &frames[0].1, later(4_000));
    b.receive(LINK, &frames[0].1, later(4_000));
    // The second ends 8 s on; the first's proof comes back after it, 11 s
    // after the first ended.
    a.frame_sent(LINK, &frames[1].1, later(12_000));
    let (_, proof) = b.next_frame(later(12_000)).unwrap();
    a.receive(LINK, &proof, later(15_000));
    assert_eq!(first.delivery(), Delivery::Delivered);
}
