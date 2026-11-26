//! Parsing arbitrary message envelopes (invariant WIRE-1): never panics, and
//! whatever parses encodes back to the same bytes.

#![no_main]

use kouneli_link::Envelope;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(envelope) = Envelope::parse(data) {
        assert_eq!(envelope.encode().unwrap(), data);
    }
});
