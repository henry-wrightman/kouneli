//! Parsing arbitrary frames (invariants WIRE-1, WIRE-2): never panics, and
//! whatever parses encodes back to the same bytes.

#![no_main]

use kouneli_transfer::Frame;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(frame) = Frame::parse(data) {
        assert_eq!(frame.encode().unwrap(), data);
    }
});
