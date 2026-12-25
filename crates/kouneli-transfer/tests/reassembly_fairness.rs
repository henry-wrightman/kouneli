//! Fair shares between links (ADR 0020, D146): a stranger holding the room
//! can't keep a new link out, and a link within its share keeps what it
//! has.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{chunk, feed, frames, start};
use kouneli_crypto::sha256;
use kouneli_transfer::{Delivered, Frame, Reassembly, TransferError, TransferLimits};
use kouneli_types::limits::{TRANSFER_BYTES_MAX, TRANSFERS_PER_PEER_MAX};

/// One of Ithrane's pieces of blocks, with its class byte.
const PIECE: u32 = 256 * 1024 + 1;

const MIB: u32 = 1024 * 1024;

fn largest() -> u32 {
    u32::try_from(TRANSFER_BYTES_MAX).unwrap()
}

#[test]
fn res_2_strangers_holding_every_byte_cant_keep_a_new_link_out() {
    let mut table = Reassembly::new();
    for peer in 1..=4 {
        table.receive(peer, &start(1, largest()), 0).unwrap();
    }
    assert_eq!(table.reserved_bytes(), TransferLimits::MAX.bytes_total());
    let piece = vec![5; usize::try_from(PIECE).unwrap()];
    let sent = frames(1, &piece, 1_000);
    assert_eq!(table.receive(9, &sent[0], 0), Ok(None));
    let dropped = table.take_dropped();
    assert_eq!(dropped.len(), 1);
    assert!((1..=4).contains(&dropped[0].0) && dropped[0].1 == 1);
    assert!(table.take_dropped().is_empty());
    assert!(table.reserved_bytes() <= TransferLimits::MAX.bytes_total());
    let Some(Delivered::Transfer { payload, .. }) = feed(&mut table, 9, &sent[1..], 0) else {
        panic!("not delivered");
    };
    assert_eq!(payload, piece);
}

#[test]
fn res_2_strangers_holding_every_place_cant_keep_a_new_link_out() {
    let mut table = Reassembly::new();
    let places = TransferLimits::MAX.total();
    let peers = u8::try_from(places / TRANSFERS_PER_PEER_MAX).unwrap();
    for peer in 0..peers {
        for id in 0..4 {
            table.receive(peer, &start(id, 1), 0).unwrap();
        }
    }
    assert_eq!(table.len(), places);
    assert_eq!(table.receive(255, &start(1, PIECE), 0), Ok(None));
    assert_eq!(table.take_dropped().len(), 1);
    assert_eq!(table.len(), places);
}

/// The first new link refused when each link holds one transfer of
/// `size` bytes.
fn first_refused(size: u32) -> u8 {
    let mut table = Reassembly::new();
    (0..=u8::MAX)
        .find(|&peer| {
            let refused = table.receive(peer, &start(1, size), 0).is_err();
            assert!(table.take_dropped().is_empty(), "link {peer}");
            refused
        })
        .unwrap()
}

#[test]
fn res_2_keeping_every_link_out_takes_a_hundred_links_or_more() {
    let floor = TransferLimits::MAX.bytes_total() / 100;
    assert_eq!(first_refused(1), 128);
    assert_eq!(first_refused(u32::try_from(floor).unwrap()), 100);
}

#[test]
fn a_new_link_that_would_pass_its_share_is_refused_and_drops_nothing() {
    let mut table = Reassembly::new();
    for (peer, size) in [(1, 8 * MIB), (2, 8 * MIB), (3, 8 * MIB), (4, 4 * MIB)] {
        table.receive(peer, &start(1, size), 0).unwrap();
    }
    // Five links share 32 MiB: 6.4 MiB each, less than the 8 MiB asked.
    let refused = table.receive(9, &start(1, 8 * MIB), 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::NoRoom);
    assert!(table.take_dropped().is_empty());
    assert_eq!(table.len(), 4);
}

#[test]
fn res_2_only_a_link_over_its_share_loses_a_transfer_its_least_progressed() {
    let mut table = Reassembly::new();
    for id in 0..4 {
        table.receive(1, &start(id, 2 * MIB), 0).unwrap();
    }
    table.receive(1, &chunk(0, &[7; 400]), 0).unwrap();
    for (peer, size) in [(2, 15 * MIB / 2), (3, 7 * MIB), (4, 7 * MIB)] {
        table.receive(peer, &start(1, size), 0).unwrap();
    }
    // 29.5 MiB held; the new 3 MiB needs half a MiB. Link 1 is furthest
    // over the 6.4 MiB share, and of its transfers, the newest of those
    // with nothing yet goes.
    assert_eq!(table.receive(9, &start(1, 3 * MIB), 0), Ok(None));
    assert_eq!(table.take_dropped(), [(1, 3)]);
    // The dropped ID is refused once, so its later chunks earn nothing.
    let late = table.receive(1, &chunk(3, b"x"), 0).unwrap_err();
    assert_eq!(late.reply(), None);
}

#[test]
fn dropped_transfers_are_also_reported_by_poll() {
    let mut table = Reassembly::new();
    for peer in 1..=4 {
        table.receive(peer, &start(1, largest()), 0).unwrap();
    }
    table.receive(9, &start(1, PIECE), 0).unwrap();
    assert_eq!(table.poll(0).len(), 1);
    assert!(table.take_dropped().is_empty());
}

#[test]
fn an_empty_start_drops_nothing() {
    let places = TransferLimits::MAX.total();
    let peers = u8::try_from(places / TRANSFERS_PER_PEER_MAX).unwrap();
    let mut full = Reassembly::new();
    for peer in 0..peers {
        for id in 0..4 {
            full.receive(peer, &start(id, 1), 0).unwrap();
        }
    }
    let refused = full.receive(255, &start(1, 0), 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::Corrupt);
    // One whose hash does check would be delivered and gone at once.
    let empty = Frame::Start {
        id: 2,
        total: 0,
        hash: sha256(&[]),
    };
    let refused = full.receive(255, &empty.encode().unwrap(), 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::TooMany);
    assert!(full.take_dropped().is_empty());
    assert_eq!(full.len(), places);
}
