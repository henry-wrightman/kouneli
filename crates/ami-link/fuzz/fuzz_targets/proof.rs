//! Parsing and checking arbitrary delivery proofs (invariant WIRE-1): never
//! panics, and only exactly sized input parses.

#![no_main]

use ami_crypto::{Ed25519Secret, X25519Secret};
use ami_link::{DeliveryProof, PROOF_LEN};
use ami_wire::IdentityKeys;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(proof) = DeliveryProof::parse(data) else {
        return;
    };
    assert_eq!(data.len(), PROOF_LEN);
    let signer = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    );
    let _ = proof.verify(&signer.public(), &proof.packet_hash());
});
