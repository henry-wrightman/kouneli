//! Helpers shared by the reassembly tests.

use kouneli_transfer::{Delivered, Frame, Outgoing, Reassembly};

/// Every frame of a transfer of `payload`, at most `max` of them, so a
/// sender that never stops fails instead of hanging.
pub fn frames(id: u32, payload: &[u8], max: usize) -> Vec<Vec<u8>> {
    let mut outgoing = Outgoing::new(id, payload.to_vec()).unwrap();
    let mut out = Vec::new();
    for _ in 0..max {
        let Some(frame) = outgoing.next_frame() else {
            return out;
        };
        out.push(frame);
    }
    panic!("the sender never stopped");
}

/// A start for `id` stating `total` bytes, with a hash nothing will match.
pub fn start(id: u32, total: u32) -> Vec<u8> {
    Frame::Start {
        id,
        total,
        hash: [0; 32],
    }
    .encode()
    .unwrap()
}

pub fn chunk(id: u32, data: &[u8]) -> Vec<u8> {
    Frame::Chunk { id, data }.encode().unwrap()
}

/// Feeds every frame but the last and returns the last one's result.
pub fn feed(
    table: &mut Reassembly<u8>,
    peer: u8,
    frames: &[Vec<u8>],
    now: u64,
) -> Option<Delivered> {
    let (last, rest) = frames.split_last().unwrap();
    for frame in rest {
        assert_eq!(table.receive(peer, frame, now), Ok(None));
    }
    table.receive(peer, last, now).unwrap()
}
