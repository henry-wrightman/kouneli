//! A connection's bytes after the handshake, read as frames (ADR 0014,
//! D114): it never panics; it waits only while fewer than `FRAME_MAX` bytes
//! have arrived, and bytes past them change nothing; a frame it takes ended
//! within them, was waited for until then, reads the same from just its own
//! bytes, and a browser reads back what the gateway sends for it; a refusal
//! holds as bytes arrive, and text, fragments and size are refused from the
//! header alone.

#![no_main]

use kouneli_ws::{FRAME_MAX, Fault, read_frame};
use libfuzzer_sys::fuzz_target;

/// The gateway's frame as a browser would send it: its own length, masked.
fn masked(sent: &[u8]) -> Vec<u8> {
    let at = if sent[1] & 0x7f == 126 { 4 } else { 2 };
    let mask = [0x5a, 0x01, 0xc3, 0x7e];
    let mut out = sent[..at].to_vec();
    out[1] |= 0x80;
    out.extend(mask);
    out.extend(sent[at..].iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

fuzz_target!(|data: &[u8]| {
    let result = read_frame(data);
    let bounded = &data[..data.len().min(FRAME_MAX)];
    assert_eq!(read_frame(bounded), result);
    match result {
        Ok(Some((frame, len))) => {
            assert!(len <= data.len() && len <= FRAME_MAX);
            for short in 0..len {
                assert_eq!(read_frame(&data[..short]), Ok(None));
            }
            assert_eq!(read_frame(&data[..len]), Ok(Some((frame.clone(), len))));
            let sent = frame.encode().unwrap();
            assert_eq!(read_frame(&masked(&sent)), Ok(Some((frame, sent.len() + 4))));
        }
        Ok(None) => assert!(data.len() < FRAME_MAX),
        Err(fault) => {
            for short in 0..bounded.len() {
                let prefix = read_frame(&data[..short]);
                assert!(prefix == Ok(None) || prefix == Err(fault));
            }
            if matches!(fault, Fault::Unsupported | Fault::TooBig) {
                assert_eq!(read_frame(&data[..data.len().min(10)]), Err(fault));
            }
        }
    }
});
