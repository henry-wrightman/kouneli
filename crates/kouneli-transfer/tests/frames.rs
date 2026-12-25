//! Frames on an Kouneli link (decision register D26): one frame byte, then a
//! message, a transfer's start, a chunk, an abort, a refusal, a receipt
//! (D137) or a window (ADR 0020). Parsing is
//! strict and encoding reproduces the bytes (invariants WIRE-1, WIRE-3).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_transfer::{CHUNK_LEN, Frame, MESSAGE_MDU, START_LEN, TransferError, message};
use kouneli_types::limits::CHANNEL_MDU;

#[test]
fn every_frame_round_trips_with_its_layout() {
    let hash = [9; 32];
    let cases: [(Frame<'_>, Vec<u8>); 7] = [
        (Frame::Message(b"hi"), vec![0, b'h', b'i']),
        (
            Frame::Start {
                id: 0x0102_0304,
                total: 0x0506_0708,
                hash,
            },
            [&[1, 1, 2, 3, 4, 5, 6, 7, 8][..], &hash].concat(),
        ),
        (
            Frame::Chunk {
                id: 7,
                data: b"abc",
            },
            vec![2, 0, 0, 0, 7, b'a', b'b', b'c'],
        ),
        (Frame::Abort { id: 7 }, vec![3, 0, 0, 0, 7]),
        (Frame::Refuse { id: 7 }, vec![4, 0, 0, 0, 7]),
        (Frame::Received { id: 7 }, vec![5, 0, 0, 0, 7]),
        (Frame::Window { span: 64 }, vec![6, 0, 64]),
    ];
    for (frame, bytes) in cases {
        assert_eq!(frame.encode(), Ok(bytes.clone()), "{frame:?}");
        assert_eq!(Frame::parse(&bytes), Ok(frame), "{bytes:?}");
    }
}

#[test]
fn sizes_fit_a_channel_message() {
    assert_eq!(MESSAGE_MDU, CHANNEL_MDU - 1);
    assert_eq!(MESSAGE_MDU, 408);
    assert_eq!(CHUNK_LEN, CHANNEL_MDU - 5);
    assert_eq!(START_LEN, 41);
    assert_eq!(message(&[0; MESSAGE_MDU]).unwrap().len(), CHANNEL_MDU);
    assert_eq!(
        message(&[0; MESSAGE_MDU + 1]).err(),
        Some(TransferError::TooLarge { max: MESSAGE_MDU })
    );
    assert_eq!(message(b"").unwrap(), [0]);
}

#[test]
fn badly_formed_frames_are_refused() {
    let start = Frame::Start {
        id: 1,
        total: 2,
        hash: [0; 32],
    }
    .encode()
    .unwrap();
    let bad: [&[u8]; 13] = [
        &[],
        &[5],
        &[0xFF, 1, 2],
        &start[..START_LEN - 1],
        &[start.as_slice(), &[0]].concat(),
        &[2, 0, 0, 0],
        &[2, 0, 0, 0, 1],
        &[3, 0, 0, 0],
        &[3, 0, 0, 0, 1, 0],
        &[4, 0, 0, 0, 1, 0],
        &[5, 0, 0, 0],
        &[5, 0, 0, 0, 1, 0],
        &[6, 0, 0, 0, 1],
    ];
    for bytes in bad {
        assert_eq!(
            Frame::parse(bytes),
            Err(TransferError::Malformed),
            "{bytes:?}"
        );
    }
}

#[test]
fn a_message_frame_may_be_empty_but_never_longer_than_the_limit() {
    assert_eq!(Frame::parse(&[0]), Ok(Frame::Message(&[])));
    let long = [vec![0], vec![1; MESSAGE_MDU + 1]].concat();
    assert_eq!(Frame::parse(&long), Err(TransferError::Malformed));
    let chunk = [vec![2, 0, 0, 0, 1], vec![1; CHUNK_LEN + 1]].concat();
    assert_eq!(Frame::parse(&chunk), Err(TransferError::Malformed));
}

#[test]
fn only_frames_that_fit_can_be_encoded() {
    assert_eq!(
        Frame::Message(&[0; MESSAGE_MDU + 1]).encode(),
        Err(TransferError::TooLarge { max: MESSAGE_MDU })
    );
    for data in [&[][..], &[0; CHUNK_LEN + 1][..]] {
        assert_eq!(
            Frame::Chunk { id: 1, data }.encode(),
            Err(TransferError::Malformed)
        );
    }
    let largest = Frame::Chunk {
        id: 1,
        data: &[0; CHUNK_LEN],
    };
    assert_eq!(largest.encode().unwrap().len(), CHANNEL_MDU);
}

#[test]
fn errors_have_distinct_messages() {
    let errors = [
        (TransferError::Malformed, "malformed"),
        (TransferError::TooLarge { max: 408 }, "408"),
        (TransferError::TooMany, "too many"),
        (TransferError::NoRoom, "room"),
        (TransferError::Unknown, "unknown"),
        (TransferError::Overrun, "more than"),
        (TransferError::Corrupt, "hash"),
        (TransferError::Duplicate, "already"),
    ];
    for (error, text) in errors {
        assert!(error.to_string().contains(text), "{error:?}");
    }
}

#[test]
fn a_window_frame_is_exactly_a_two_byte_span() {
    for bytes in [&[6][..], &[6, 0], &[6, 0, 64, 0], &[6, 0, 0, 0, 7]] {
        assert_eq!(
            Frame::parse(bytes),
            Err(TransferError::Malformed),
            "{bytes:?}"
        );
    }
}
