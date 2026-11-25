//! Opening arbitrary single-packet payloads (invariant WIRE-1): never panics.

#![no_main]

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_link::open_single;
use kouneli_wire::IdentityKeys;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let keys = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    );
    let _ = open_single(&keys, data);
});
