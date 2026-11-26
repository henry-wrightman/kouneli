//! A KISS session (invariants WIRE-1, RES-1, ADR 0015, D102) fed arbitrary
//! reads from a TNC, sends and time, interleaved: it never panics, passes up
//! only packets from a header to the MTU long, its counts never fall, and
//! with flow control a second frame is never handed over before a READY or
//! the timeout. The same stream read in pieces gives what it gives whole.

#![no_main]

use core::num::NonZeroU32;
use core::time::Duration;

use kouneli_iface::kiss::{KissConfig, KissSession, OPEN_DELAY, TncSettings};
use kouneli_iface::radio::{ChannelSpan, Region};
use kouneli_types::limits::MTU;
use kouneli_wire::HEADER_1_LEN;
use libfuzzer_sys::fuzz_target;

fn session() -> KissSession {
    let config = KissConfig {
        region: Region::Eu868,
        channel: ChannelSpan {
            frequency_hz: 869_525_000,
            width_hz: NonZeroU32::MIN.saturating_add(12_499),
        },
        bits_per_second: NonZeroU32::MIN.saturating_add(1_199),
        tx_power_dbm: 14,
        tnc: TncSettings {
            tx_delay: Duration::from_millis(300),
            persistence: 100,
            slot_time: Duration::from_millis(40),
            tx_tail: Duration::from_millis(30),
        },
        flow_control: true,
        max_frame: MTU,
        identification: None,
    };
    let mut session = KissSession::new(config).unwrap();
    session.on_tick(OPEN_DELAY);
    session
}

fuzz_target!(|data: &[u8]| {
    let Some((&split, ops)) = data.split_first() else {
        return;
    };
    pieces_match_whole(ops, usize::from(split).max(1));
    let mut session = session();
    let mut now = OPEN_DELAY;
    let mut last = session.stats();
    let mut rest = ops;
    while let Some((&op, tail)) = rest.split_first() {
        let take = usize::from(op >> 2).min(tail.len());
        let (bytes, next) = tail.split_at(take);
        rest = next;
        match op & 0b11 {
            0 => {
                for packet in session.on_read(bytes, now).packets {
                    assert!((HEADER_1_LEN..=MTU).contains(&packet.len()));
                }
            }
            1 => now = now.saturating_add(Duration::from_millis(u64::from(op) * 40)),
            2 => {
                if session.can_send(now) {
                    session.sent(now);
                    // Handed over: the next waits for READY or the timeout.
                    assert!(!session.can_send(now));
                }
            }
            _ => drop(session.on_tick(now)),
        }
        let stats = session.stats();
        let counts = |s: &kouneli_iface::kiss::KissStats| {
            [s.packets, s.identifications, s.other_ports, s.commands]
                .into_iter()
                .chain([s.ready, s.ready_timeouts, s.malformed])
        };
        assert!(counts(&stats).zip(counts(&last)).all(|(now, then)| now >= then));
        last = stats;
    }
});

/// The same stream read whole and in pieces of `step` gives the same packets
/// and counts.
fn pieces_match_whole(stream: &[u8], step: usize) {
    let mut whole = session();
    let expected = whole.on_read(stream, OPEN_DELAY).packets;
    let mut pieces = session();
    let mut got = Vec::new();
    for read in stream.chunks(step) {
        got.extend(pieces.on_read(read, OPEN_DELAY).packets);
    }
    assert_eq!(got, expected);
    assert_eq!(pieces.stats(), whole.stats());
}
