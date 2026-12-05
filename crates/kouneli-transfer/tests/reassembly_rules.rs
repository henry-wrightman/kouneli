//! Reassembly's rules (decision register D26): transfer IDs that only
//! increase, refusals sent once and only for started IDs, transfers that
//! stall or run out of time, and memory that never passes the stated size.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{chunk, feed, frames, start};
use kouneli_transfer::{
    CHUNK_LEN, Delivered, Frame, MIN_RATE_BYTES_PER_S, Reassembly, STALL_US, TransferError,
};

fn refuse(id: u32) -> Option<Vec<u8>> {
    Some(Frame::Refuse { id }.encode().unwrap())
}

#[test]
fn transfer_ids_must_increase_and_are_never_reused() {
    let mut table = Reassembly::new();
    table.receive(1, &start(5, 10), 0).unwrap();
    let live = table.receive(1, &start(5, 10), 0).unwrap_err();
    assert_eq!(live.reason, TransferError::Duplicate);
    assert_eq!(live.reply(), refuse(5));
    assert!(table.is_empty());
    let older = table.receive(1, &start(3, 10), 0).unwrap_err();
    assert_eq!(older.reason, TransferError::Duplicate);
    assert_eq!(older.reply(), refuse(3));
    let done = feed(&mut table, 1, &frames(6, b"ok", 10), 0);
    assert!(matches!(done, Some(Delivered::Transfer { id: 6, .. })));
    let reused = table.receive(1, &start(6, 2), 0).unwrap_err();
    assert_eq!(reused.reason, TransferError::Duplicate);
    assert!(table.receive(2, &start(1, 10), 0).is_ok());
}

#[test]
fn a_refusal_is_sent_once_and_only_for_a_started_id() {
    let mut table = Reassembly::new();
    let never_started = table.receive(1, &chunk(9, b"x"), 0).unwrap_err();
    assert_eq!(never_started.reason, TransferError::Unknown);
    assert_eq!(never_started.reply(), None);
    table.receive(1, &start(2, 3), 0).unwrap();
    let overrun = table.receive(1, &chunk(2, b"four"), 0).unwrap_err();
    assert_eq!(overrun.reason, TransferError::Overrun);
    assert_eq!(overrun.reply(), refuse(2));
    assert_eq!(table.reserved_bytes(), 0);
    for _ in 0..7 {
        let after = table.receive(1, &chunk(2, b"a"), 0).unwrap_err();
        assert_eq!(after.reason, TransferError::Unknown);
        assert_eq!(after.reply(), None);
    }
    table.receive(1, &start(3, 1), 0).unwrap();
    let earlier = table.receive(1, &chunk(1, b"a"), 0).unwrap_err();
    assert_eq!(earlier.reply(), refuse(1));
}

#[test]
fn a_stalled_transfer_is_dropped_and_its_room_freed() {
    let mut table = Reassembly::new();
    table.receive(1, &start(1, 10), 0).unwrap();
    table.receive(1, &chunk(1, b"abc"), 1_000).unwrap();
    assert_eq!(table.next_deadline(), Some(1_000 + STALL_US));
    assert_eq!(STALL_US, 120_000_000);
    assert!(table.poll(1_000 + STALL_US - 1).is_empty());
    assert_eq!(table.poll(1_000 + STALL_US), [(1, 1)]);
    assert!(table.is_empty() && table.reserved_bytes() == 0);
    assert_eq!(table.next_deadline(), None);
    let late = table.receive(1, &chunk(1, b"d"), 2_000).unwrap_err();
    assert_eq!(late.reply(), None);
}

#[test]
fn a_trickling_transfer_runs_out_of_time() {
    let mut table = Reassembly::new();
    let total = 100 * CHUNK_LEN;
    table
        .receive(1, &start(1, u32::try_from(total).unwrap()), 0)
        .unwrap();
    assert_eq!(MIN_RATE_BYTES_PER_S, 512);
    let allowed = STALL_US + u64::try_from(total).unwrap() * 1_000_000 / 512;
    let mut now = 0;
    while now + STALL_US / 2 < allowed {
        now += STALL_US / 2;
        table.receive(1, &chunk(1, b"x"), now).unwrap();
    }
    assert_eq!(table.next_deadline(), Some(allowed));
    assert_eq!(table.poll(allowed), [(1, 1)]);
}

#[test]
fn the_next_deadline_is_the_earliest_of_several() {
    let mut table = Reassembly::new();
    table.receive(1, &start(1, 10), 5_000).unwrap();
    table.receive(2, &start(1, 10), 1_000).unwrap();
    table.receive(3, &start(1, 10), 9_000).unwrap();
    assert_eq!(table.next_deadline(), Some(1_000 + STALL_US));
    assert_eq!(table.poll(5_000 + STALL_US), [(1, 1), (2, 1)]);
    assert_eq!(table.next_deadline(), Some(9_000 + STALL_US));
}

#[test]
fn memory_never_passes_the_stated_size() {
    let mut table = Reassembly::new();
    let payload = vec![3; 3 * CHUNK_LEN + 7];
    let Some(Delivered::Transfer { payload: got, .. }) =
        feed(&mut table, 1, &frames(1, &payload, 10), 0)
    else {
        panic!("not delivered");
    };
    assert_eq!(got.capacity(), payload.len());
}

#[test]
fn an_abort_drops_a_transfer_and_a_refusal_is_reported() {
    let mut table = Reassembly::new();
    table.receive(1, &start(6, 10), 0).unwrap();
    let abort = Frame::Abort { id: 6 }.encode().unwrap();
    assert_eq!(table.receive(1, &abort, 0), Ok(None));
    assert!(table.is_empty());
    assert_eq!(table.receive(1, &abort, 0), Ok(None));
    let refusal = Frame::Refuse { id: 6 }.encode().unwrap();
    assert_eq!(
        table.receive(1, &refusal, 0),
        Ok(Some(Delivered::Refused { id: 6 }))
    );
}

#[test]
fn a_receipt_is_reported_and_changes_nothing() {
    let mut table = Reassembly::new();
    table.receive(1, &start(6, 10), 0).unwrap();
    let received = Frame::Received { id: 6 }.encode().unwrap();
    assert_eq!(
        table.receive(1, &received, 0),
        Ok(Some(Delivered::Received { id: 6 }))
    );
    assert_eq!(table.len(), 1);
}
