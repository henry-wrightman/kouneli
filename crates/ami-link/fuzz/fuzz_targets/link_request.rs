//! Answering arbitrary link requests (invariant WIRE-1): never panics, and
//! only a request with a payload of exactly two keys is answered.

#![no_main]

use ami_crypto::{Ed25519Secret, X25519Secret};
use ami_link::{LINK_REQUEST_LEN, respond};
use ami_wire::{IdentityKeys, Packet};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(request) = Packet::parse(data, 500) else {
        return;
    };
    let keys = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    );
    if respond(&keys, request.destination, &request, 0).is_ok() {
        assert_eq!(request.payload.len(), LINK_REQUEST_LEN);
    }
});
