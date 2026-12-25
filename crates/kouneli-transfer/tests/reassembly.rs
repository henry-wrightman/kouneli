//! Reassembling transfers (decision register D8, D26): delivery, integrity,
//! limits checked before anything is allocated, and peers kept apart
//! (invariant RES-1).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{chunk, feed, frames, start};
use kouneli_transfer::{Delivered, Frame, Reassembly, TransferError, TransferLimits, message};
use kouneli_types::limits::{
    TRANSFER_BYTES_MAX, TRANSFER_PEER_BYTES_MAX, TRANSFER_TOTAL_BYTES_MAX, TRANSFERS_PER_PEER_MAX,
    TRANSFERS_TOTAL_MAX,
};

#[test]
fn a_transfer_is_reassembled_and_delivered_once_complete() {
    let mut table = Reassembly::new();
    let payload: Vec<u8> = (0..5_000_u32).map(|i| i.to_le_bytes()[1]).collect();
    let delivered = feed(&mut table, 1, &frames(9, &payload, 100), 0);
    assert_eq!(delivered, Some(Delivered::Transfer { id: 9, payload }));
    assert!(table.is_empty());
    assert_eq!(table.reserved_bytes(), 0);
}

#[test]
fn the_largest_transfer_arrives_whole_without_spare_memory() {
    let mut table = Reassembly::new();
    let payload: Vec<u8> = (0..TRANSFER_BYTES_MAX)
        .map(|i| i.to_le_bytes()[0])
        .collect();
    let sent = frames(1, &payload, 30_000);
    assert_eq!(
        sent.len(),
        1 + TRANSFER_BYTES_MAX.div_ceil(kouneli_transfer::CHUNK_LEN)
    );
    let Some(Delivered::Transfer {
        id: 1,
        payload: got,
    }) = feed(&mut table, 1, &sent, 0)
    else {
        panic!("not delivered");
    };
    assert_eq!(got, payload);
    assert!(got.capacity() <= TRANSFER_BYTES_MAX, "{}", got.capacity());
}

#[test]
fn messages_and_empty_transfers_are_delivered_at_once() {
    let mut table = Reassembly::new();
    assert_eq!(
        table.receive(1, &message(b"hello").unwrap(), 0),
        Ok(Some(Delivered::Message(b"hello".to_vec())))
    );
    assert_eq!(
        feed(&mut table, 1, &frames(3, b"", 10), 0),
        Some(Delivered::Transfer {
            id: 3,
            payload: Vec::new()
        })
    );
}

#[test]
fn messages_interleave_with_two_transfers_from_one_peer() {
    let mut table = Reassembly::new();
    let one = frames(1, &[1; 900], 10);
    let two = frames(2, &[2; 500], 10);
    table.receive(5, &one[0], 0).unwrap();
    table.receive(5, &two[0], 0).unwrap();
    table.receive(5, &one[1], 0).unwrap();
    let hello = table.receive(5, &message(b"hello").unwrap(), 0).unwrap();
    assert_eq!(hello, Some(Delivered::Message(b"hello".to_vec())));
    table.receive(5, &two[1], 0).unwrap();
    let done = table.receive(5, &two[2], 0).unwrap();
    assert_eq!(
        done,
        Some(Delivered::Transfer {
            id: 2,
            payload: vec![2; 500]
        })
    );
    table.receive(5, &one[2], 0).unwrap();
    let done = table.receive(5, &one[3], 0).unwrap();
    assert_eq!(
        done,
        Some(Delivered::Transfer {
            id: 1,
            payload: vec![1; 900]
        })
    );
}

#[test]
fn a_transfer_whose_hash_doesnt_match_is_dropped_and_refused() {
    let mut table = Reassembly::new();
    let mut sent = frames(4, b"payment details", 10);
    *sent.last_mut().unwrap().last_mut().unwrap() ^= 1;
    let (last, rest) = sent.split_last().unwrap();
    for frame in rest {
        table.receive(1, frame, 0).unwrap();
    }
    let refused = table.receive(1, last, 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::Corrupt);
    assert_eq!(
        refused.reply(),
        Some(Frame::Refuse { id: 4 }.encode().unwrap())
    );
    assert!(table.is_empty());
    let empty = table.receive(1, &start(5, 0), 0).unwrap_err();
    assert_eq!(empty.reason, TransferError::Corrupt);
}

#[test]
fn a_start_over_any_limit_is_refused_before_allocating() {
    let mut table = Reassembly::with_limits(TransferLimits::new(2, 3, 100, 150, 220));
    let too_big = table.receive(1, &start(1, 101), 0).unwrap_err();
    assert_eq!(too_big.reason, TransferError::TooLarge { max: 100 });
    assert_eq!(
        too_big.reply(),
        Some(Frame::Refuse { id: 1 }.encode().unwrap())
    );
    table.receive(1, &start(2, 100), 0).unwrap();
    let peer_bytes = table.receive(1, &start(3, 51), 0).unwrap_err();
    assert_eq!(peer_bytes.reason, TransferError::NoRoom);
    table.receive(1, &start(4, 50), 0).unwrap();
    let per_peer = table.receive(1, &start(5, 0), 0).unwrap_err();
    assert_eq!(per_peer.reason, TransferError::TooMany);
    // Peer 1 holds 150 of the 220, over its share of 110 with peer 2
    // counted, so peer 2's start drops peer 1's newest transfer (ADR 0020).
    table.receive(2, &start(6, 100), 0).unwrap();
    assert_eq!(table.take_dropped(), [(1, 4)]);
    // Three peers share the 220: 73 each, so peer 3's 80 is refused.
    let all_bytes = table.receive(3, &start(7, 80), 0).unwrap_err();
    assert_eq!(all_bytes.reason, TransferError::NoRoom);
    table.receive(3, &start(8, 1), 0).unwrap();
    // Each peer holds one of the three places, its share of four.
    let total = table.receive(4, &start(9, 1), 0).unwrap_err();
    assert_eq!(total.reason, TransferError::TooMany);
    assert!(table.take_dropped().is_empty());
    assert_eq!(table.len(), 3);
    assert_eq!(table.reserved_bytes(), 201);
}

#[test]
fn res_1_reassembly_never_holds_more_than_its_limits() {
    let limits = TransferLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    assert_eq!(limits, TransferLimits::MAX);
    assert_eq!(TransferLimits::MAX.per_peer(), TRANSFERS_PER_PEER_MAX);
    assert_eq!(TransferLimits::MAX.total(), TRANSFERS_TOTAL_MAX);
    assert_eq!(TransferLimits::MAX.bytes_each(), TRANSFER_BYTES_MAX);
    assert_eq!(
        TransferLimits::MAX.bytes_per_peer(),
        TRANSFER_PEER_BYTES_MAX
    );
    assert_eq!(TransferLimits::MAX.bytes_total(), TRANSFER_TOTAL_BYTES_MAX);
    let mut table = Reassembly::new();
    let size = u32::try_from(TRANSFER_BYTES_MAX).unwrap();
    for peer in 0..20_u8 {
        for id in 0..6 {
            let _ = table.receive(peer, &start(id, size), 0);
            assert!(table.len() <= TRANSFERS_TOTAL_MAX);
            assert!(table.reserved_bytes() <= TRANSFER_TOTAL_BYTES_MAX);
        }
    }
    // One peer can reserve at most a quarter, so four peers fill it.
    assert_eq!(table.reserved_bytes(), TRANSFER_TOTAL_BYTES_MAX);
    assert_eq!(table.len(), 4);
}

#[test]
fn transfers_are_kept_apart_by_peer_and_dropped_with_it() {
    let mut table = Reassembly::new();
    let one = frames(1, b"from peer one", 10);
    let two = frames(1, b"from peer two", 10);
    table.receive(1, &one[0], 0).unwrap();
    table.receive(2, &two[0], 0).unwrap();
    assert_eq!(
        table.receive(2, &two[1], 0),
        Ok(Some(Delivered::Transfer {
            id: 1,
            payload: b"from peer two".to_vec()
        }))
    );
    table.receive(3, &start(2, 10), 0).unwrap();
    assert!(!table.is_empty());
    table.drop_peer(1);
    assert_eq!(table.len(), 1);
    assert_eq!(table.reserved_bytes(), 10);
    let after = table.receive(1, &chunk(1, b"late"), 0).unwrap_err();
    assert_eq!(after.reason, TransferError::Unknown);
    assert_eq!(after.reply(), None);
    assert_ne!(one.len(), 0);
}

#[test]
fn a_window_is_passed_on_and_holds_tells_whose_transfers_are_in_progress() {
    let mut table = Reassembly::new();
    let window = Frame::Window { span: 64 }.encode().unwrap();
    assert_eq!(
        table.receive(1, &window, 0),
        Ok(Some(Delivered::Window { span: 64 }))
    );
    assert!(!table.holds(1));
    table.receive(1, &start(1, 10), 0).unwrap();
    assert!(table.holds(1));
    assert!(!table.holds(2));
    table
        .receive(1, &Frame::Abort { id: 1 }.encode().unwrap(), 0)
        .unwrap();
    assert!(!table.holds(1));
}
