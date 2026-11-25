//! Answering arbitrary link requests (invariant WIRE-1): never panics, and
//! only a request with a payload of two keys, or two keys and signalling
//! Kouneli can honour (D50), is answered, with a proof of the matching length.

#![no_main]

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_link::{LINK_PROOF_LEN, LINK_REQUEST_LEN, SIGNALLING_LEN, respond};
use kouneli_wire::{IdentityKeys, Packet};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(request) = Packet::parse(data, 500) else {
        return;
    };
    let keys = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    );
    if let Ok((_, proof)) = respond(&keys, request.destination, &request, 0) {
        let proof_len = proof.packet().payload.len();
        match request.payload.len() {
            LINK_REQUEST_LEN => assert_eq!(proof_len, LINK_PROOF_LEN),
            len => {
                assert_eq!(len, LINK_REQUEST_LEN + SIGNALLING_LEN);
                let signalling = &request.payload[LINK_REQUEST_LEN..];
                assert_eq!(signalling[0] >> 5, 1, "mode 1 only");
                assert_eq!(proof_len, LINK_PROOF_LEN + SIGNALLING_LEN);
            }
        }
    }
});
