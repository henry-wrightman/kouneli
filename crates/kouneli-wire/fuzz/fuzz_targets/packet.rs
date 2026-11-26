//! Packet parsing on arbitrary input (invariants WIRE-1 and WIRE-2): it must
//! never panic, and any packet it accepts must re-encode to the same bytes.

#![no_main]

use kouneli_types::limits::MTU;
use kouneli_wire::Packet;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(packet) = Packet::parse(data, MTU) {
        let encoded = packet.encode(MTU).expect("a parsed packet fits its limit");
        assert_eq!(encoded, data, "re-encoding changed the bytes");
    }
});
