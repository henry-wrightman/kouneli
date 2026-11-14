//! Announce parsing and verification on arbitrary packets (invariants WIRE-1
//! and ROUTE-1): never panics, and nothing random ever verifies.

#![no_main]

use ami_types::limits::MTU;
use ami_wire::{Announce, Packet};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(packet) = Packet::parse(data, MTU) else {
        return;
    };
    if let Ok(announce) = Announce::parse(&packet) {
        assert!(announce.verify().is_err(), "a random announce verified");
    }
});
