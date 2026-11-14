//! Reassembling transfers (decision register D8, D26): limits checked
//! before anything is allocated, the payload checked against its hash,
//! stalled transfers dropped, and peers kept apart (invariant RES-1).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_transfer::{
    Delivered, Frame, Outgoing, Reassembly, STALL_US, TransferError, TransferLimits, message,
};
use ami_types::limits::{
    TRANSFER_BYTES_MAX, TRANSFER_TOTAL_BYTES_MAX, TRANSFERS_PER_PEER_MAX, TRANSFERS_TOTAL_MAX,
};

fn frames(id: u32, payload: &[u8]) -> Vec<Vec<u8>> {
    let mut outgoing = Outgoing::new(id, payload.to_vec()).unwrap();
    let mut out = Vec::new();
    for _ in 0..100 {
        let Some(frame) = outgoing.next_frame() else {
            return out;
        };
        out.push(frame);
    }
    panic!("the sender never stopped");
}

fn start(id: u32, total: u32) -> Vec<u8> {
    Frame::Start {
        id,
        total,
        hash: [0; 32],
    }
    .encode()
}

/// Feeds every frame but the last and returns the last one's result.
fn feed(table: &mut Reassembly<u8>, peer: u8, frames: &[Vec<u8>], now: u64) -> Option<Delivered> {
    let (last, rest) = frames.split_last().unwrap();
    for frame in rest {
        assert_eq!(table.receive(peer, frame, now), Ok(None));
    }
    table.receive(peer, last, now).unwrap()
}

#[test]
fn a_transfer_is_reassembled_and_delivered_once_complete() {
    let mut table = Reassembly::new();
    let payload: Vec<u8> = (0..5_000_u32).map(|i| i.to_le_bytes()[1]).collect();
    let delivered = feed(&mut table, 1, &frames(9, &payload), 0);
    assert_eq!(delivered, Some(Delivered::Transfer { id: 9, payload }));
    assert!(table.is_empty());
    assert_eq!(table.reserved_bytes(), 0);
}

#[test]
fn messages_and_empty_transfers_are_delivered_at_once() {
    let mut table = Reassembly::new();
    assert_eq!(
        table.receive(1, &message(b"hello").unwrap(), 0),
        Ok(Some(Delivered::Message(b"hello".to_vec())))
    );
    assert_eq!(
        feed(&mut table, 1, &frames(3, b""), 0),
        Some(Delivered::Transfer {
            id: 3,
            payload: Vec::new()
        })
    );
}

#[test]
fn a_transfer_whose_hash_doesnt_match_is_dropped_and_refused() {
    let mut table = Reassembly::new();
    let mut sent = frames(4, b"payment details");
    let last = sent.last_mut().unwrap();
    *last.last_mut().unwrap() ^= 1;
    let (last, rest) = sent.split_last().unwrap();
    for frame in rest {
        table.receive(1, frame, 0).unwrap();
    }
    let refused = table.receive(1, last, 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::Corrupt);
    assert_eq!(refused.reply(), Some(Frame::Refuse { id: 4 }.encode()));
    assert!(table.is_empty());
}

#[test]
fn a_chunk_past_the_stated_size_drops_the_transfer() {
    let mut table = Reassembly::new();
    table.receive(1, &start(2, 3), 0).unwrap();
    let chunk = Frame::Chunk {
        id: 2,
        data: b"four",
    }
    .encode();
    let refused = table.receive(1, &chunk, 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::Overrun);
    assert_eq!(refused.reply(), Some(Frame::Refuse { id: 2 }.encode()));
    assert!(table.is_empty() && table.reserved_bytes() == 0);
}

#[test]
fn a_chunk_for_no_transfer_is_refused() {
    let mut table: Reassembly<u8> = Reassembly::new();
    let chunk = Frame::Chunk { id: 8, data: b"x" }.encode();
    let refused = table.receive(1, &chunk, 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::Unknown);
    assert_eq!(refused.reply(), Some(Frame::Refuse { id: 8 }.encode()));
    let malformed = table.receive(1, &[9], 0).unwrap_err();
    assert_eq!(malformed.reason, TransferError::Malformed);
    assert_eq!(malformed.reply(), None);
}

#[test]
fn a_start_over_any_limit_is_refused_before_allocating() {
    let limits = TransferLimits::new(2, 3, 100, 250);
    let mut table = Reassembly::with_limits(limits);
    let too_big = table.receive(1, &start(1, 101), 0).unwrap_err();
    assert_eq!(too_big.reason, TransferError::TooLarge { max: 100 });
    assert_eq!(too_big.reply(), Some(Frame::Refuse { id: 1 }.encode()));
    table.receive(1, &start(2, 100), 0).unwrap();
    table.receive(1, &start(3, 100), 0).unwrap();
    let per_peer = table.receive(1, &start(4, 1), 0).unwrap_err();
    assert_eq!(per_peer.reason, TransferError::TooMany);
    let bytes = table.receive(2, &start(5, 51), 0).unwrap_err();
    assert_eq!(bytes.reason, TransferError::NoRoom);
    table.receive(2, &start(6, 50), 0).unwrap();
    let total = table.receive(3, &start(7, 0), 0).unwrap_err();
    assert_eq!(total.reason, TransferError::TooMany);
    assert_eq!(table.len(), 3);
    assert_eq!(table.reserved_bytes(), 250);
}

#[test]
fn res_1_reassembly_never_holds_more_than_its_limits() {
    let limits = TransferLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    assert_eq!(limits, TransferLimits::MAX);
    assert_eq!(TransferLimits::MAX.per_peer(), TRANSFERS_PER_PEER_MAX);
    assert_eq!(TransferLimits::MAX.total(), TRANSFERS_TOTAL_MAX);
    assert_eq!(TransferLimits::MAX.bytes_each(), TRANSFER_BYTES_MAX);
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
    assert_eq!(table.reserved_bytes(), TRANSFER_TOTAL_BYTES_MAX);
    assert_eq!(table.len(), 4);
}

#[test]
fn a_second_start_with_a_live_id_drops_both() {
    let mut table = Reassembly::new();
    table.receive(1, &start(5, 10), 0).unwrap();
    let refused = table.receive(1, &start(5, 10), 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::Duplicate);
    assert_eq!(refused.reply(), Some(Frame::Refuse { id: 5 }.encode()));
    assert!(table.is_empty());
}

#[test]
fn a_stalled_transfer_is_dropped_and_its_room_freed() {
    let mut table = Reassembly::new();
    table.receive(1, &start(1, 10), 0).unwrap();
    let chunk = Frame::Chunk {
        id: 1,
        data: b"abc",
    }
    .encode();
    table.receive(1, &chunk, 1_000).unwrap();
    assert_eq!(table.next_deadline(), Some(1_000 + STALL_US));
    assert_eq!(STALL_US, 120_000_000);
    assert!(table.poll(1_000 + STALL_US - 1).is_empty());
    assert_eq!(table.poll(1_000 + STALL_US), [(1, 1)]);
    assert!(table.is_empty() && table.reserved_bytes() == 0);
    assert_eq!(table.next_deadline(), None);
}

#[test]
fn transfers_are_kept_apart_by_peer_and_dropped_with_it() {
    let mut table = Reassembly::new();
    let one = frames(1, b"from peer one");
    let two = frames(1, b"from peer two");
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
    let refused = table.receive(1, &one[1], 0).unwrap_err();
    assert_eq!(refused.reason, TransferError::Unknown);
}

#[test]
fn an_abort_drops_a_transfer_and_a_refusal_is_reported() {
    let mut table = Reassembly::new();
    table.receive(1, &start(6, 10), 0).unwrap();
    assert_eq!(
        table.receive(1, &Frame::Abort { id: 6 }.encode(), 0),
        Ok(None)
    );
    assert!(table.is_empty());
    assert_eq!(
        table.receive(1, &Frame::Abort { id: 6 }.encode(), 0),
        Ok(None)
    );
    assert_eq!(
        table.receive(1, &Frame::Refuse { id: 6 }.encode(), 0),
        Ok(Some(Delivered::Refused { id: 6 }))
    );
}
