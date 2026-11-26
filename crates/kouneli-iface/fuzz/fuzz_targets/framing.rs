//! An arbitrary TCP stream, split into reads anywhere, fed to a frame
//! decoder of arbitrary size (invariants WIRE-1, RES-1): never panics, never
//! holds more than its limit, returns only frames that fit, and returns the
//! same frames and drops as reading the stream in one go. Then the same bytes
//! as a packet, framed and read in pieces, come back unchanged.

#![no_main]

use kouneli_iface::{FrameDecoder, encode_frame};
use kouneli_types::limits::MTU;
use kouneli_wire::HEADER_1_LEN;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&[split, size], stream)) = data.split_first_chunk::<2>() else {
        return;
    };
    let max_len = usize::from(size).saturating_mul(2);
    let step = usize::from(split).max(1);
    let mut whole = FrameDecoder::new(max_len);
    let expected = whole.push(stream);
    let mut pieces = FrameDecoder::new(max_len);
    let mut got = Vec::new();
    for read in stream.chunks(step) {
        for frame in pieces.push(read) {
            assert!((HEADER_1_LEN..=pieces.max_len()).contains(&frame.len()));
            got.push(frame);
        }
        assert!(pieces.buffered() <= pieces.max_len());
    }
    assert_eq!(got, expected);
    assert_eq!(pieces.dropped(), whole.dropped());
    if (HEADER_1_LEN..=MTU).contains(&stream.len()) {
        let mut fresh = FrameDecoder::new(MTU);
        let mut back = Vec::new();
        for read in encode_frame(stream).chunks(step) {
            back.extend(fresh.push(read));
        }
        assert_eq!(back, [stream.to_vec()]);
    }
});
