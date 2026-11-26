//! Sending a transfer (decision register D26): a start stating the size and
//! hash, then chunks of at most 404 bytes, never more than 8 MiB in all
//! (invariant API-1: refused, never truncated).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::sha256;
use kouneli_transfer::{CHUNK_LEN, Frame, Outgoing, TransferError};
use kouneli_types::limits::TRANSFER_BYTES_MAX;

/// Every frame of `outgoing`, at most 100 of them, so a sender that never
/// stops fails instead of hanging.
fn frames(mut outgoing: Outgoing) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for _ in 0..100 {
        let Some(frame) = outgoing.next_frame() else {
            assert!(outgoing.is_done());
            return out;
        };
        out.push(frame);
    }
    panic!("the sender never stopped");
}

#[test]
fn a_transfer_is_a_start_then_its_chunks_in_order() {
    let payload: Vec<u8> = (0..1_000_u32).map(|i| i.to_le_bytes()[0]).collect();
    let sent = frames(Outgoing::new(5, payload.clone()).unwrap());
    assert_eq!(sent.len(), 4);
    assert_eq!(
        Frame::parse(&sent[0]),
        Ok(Frame::Start {
            id: 5,
            total: 1_000,
            hash: sha256(&payload),
        })
    );
    let mut joined = Vec::new();
    for bytes in &sent[1..] {
        let Ok(Frame::Chunk { id: 5, data }) = Frame::parse(bytes) else {
            panic!("not a chunk of 5: {bytes:?}");
        };
        assert!(data.len() <= CHUNK_LEN);
        joined.extend_from_slice(data);
    }
    assert_eq!(joined, payload);
    assert_eq!(
        sent.iter().skip(1).map(Vec::len).collect::<Vec<_>>(),
        [5 + CHUNK_LEN, 5 + CHUNK_LEN, 5 + 1_000 - 2 * CHUNK_LEN]
    );
}

#[test]
fn an_empty_transfer_is_only_a_start() {
    assert!(!Outgoing::new(1, Vec::new()).unwrap().is_done());
    let sent = frames(Outgoing::new(1, Vec::new()).unwrap());
    assert_eq!(sent.len(), 1);
    assert_eq!(
        Frame::parse(&sent[0]),
        Ok(Frame::Start {
            id: 1,
            total: 0,
            hash: sha256(&[]),
        })
    );
}

#[test]
fn api_1_a_transfer_over_the_limit_is_refused_not_truncated() {
    assert_eq!(
        Outgoing::new(1, vec![0; TRANSFER_BYTES_MAX + 1]).err(),
        Some(TransferError::TooLarge {
            max: TRANSFER_BYTES_MAX
        })
    );
    let largest = Outgoing::new(77, vec![0; TRANSFER_BYTES_MAX]).unwrap();
    assert_eq!(largest.id(), 77);
    assert!(!largest.is_done());
}

#[test]
fn an_exact_multiple_of_the_chunk_size_has_no_empty_chunk() {
    let sent = frames(Outgoing::new(2, vec![7; 2 * CHUNK_LEN]).unwrap());
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().skip(1).all(|f| f.len() == 5 + CHUNK_LEN));
}
