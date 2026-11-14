//! An arbitrary TCP stream, split into reads anywhere, fed to the frame
//! decoder (invariants WIRE-1, RES-1): never panics, never holds more than
//! one packet, and every frame it returns fits a packet. Then the same bytes
//! as a packet, framed and decoded, come back unchanged.

#![no_main]

use ami_iface::{FrameDecoder, encode_frame};
use libfuzzer_sys::fuzz_target;

const MTU: usize = 500;
const HEADER: usize = 19;

fuzz_target!(|data: &[u8]| {
    let Some((&split, stream)) = data.split_first() else {
        return;
    };
    let mut decoder = FrameDecoder::new(MTU);
    let step = usize::from(split).max(1);
    for read in stream.chunks(step) {
        for frame in decoder.push(read) {
            assert!((HEADER..=MTU).contains(&frame.len()));
        }
        assert!(decoder.buffered() <= MTU);
    }
    if (HEADER..=MTU).contains(&stream.len()) {
        let mut fresh = FrameDecoder::new(MTU);
        assert_eq!(fresh.push(&encode_frame(stream)), [stream.to_vec()]);
    }
});
