//! Packets framed and cut into GATT chunks of arbitrary sizes, as a
//! Bluetooth link pulls them (ADR 0007, invariants WIRE-1, RES-1): every
//! chunk is non-empty and fits the size it was cut at and GATT's limits, and
//! decoding the chunks gives back every packet long enough to be one.

#![no_main]

use kouneli_iface::{CHUNK_MAX, CHUNK_MIN, Chunker, FrameDecoder, encode_frame};
use kouneli_types::limits::MTU;
use kouneli_wire::HEADER_1_LEN;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut chunker = Chunker::default();
    let mut decoder = FrameDecoder::new(MTU);
    let (mut sent, mut back) = (Vec::new(), Vec::new());
    let mut rest = data;
    // Each packet: two length bytes, a chunk size byte, then its bytes.
    while let Some((&[high, low, size], tail)) = rest.split_first_chunk::<3>() {
        let len = (usize::from(high) << 8 | usize::from(low)) % (MTU + 1);
        let (packet, after) = tail.split_at(len.min(tail.len()));
        rest = after;
        assert!(chunker.is_empty());
        chunker.start(encode_frame(packet));
        let size = usize::from(size).saturating_mul(3);
        while let Some(chunk) = chunker.next_chunk(size) {
            assert!(!chunk.is_empty());
            assert!(chunk.len() <= size.clamp(CHUNK_MIN, CHUNK_MAX));
            back.extend(decoder.push(&chunk));
            assert!(decoder.buffered() <= MTU);
        }
        if packet.len() >= HEADER_1_LEN {
            sent.push(packet.to_vec());
        }
    }
    assert_eq!(back, sent);
});
