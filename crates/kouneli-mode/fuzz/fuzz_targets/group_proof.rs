//! A group proof, from any bytes (ADR 0016 decision 5): a sender's wait
//! never panics on a proof's payload, and random bytes never prove a member.

#![no_main]

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_mode::{ProofWait, prove};
use kouneli_types::Destination;
use kouneli_wire::IdentityKeys;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let keys = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([3; 32]),
        Ed25519Secret::from_bytes(&[4; 32]),
    );
    let expected = vec![(Destination::from_bytes([1; 16]), keys.public())];
    let mut wait = ProofWait::new([7; 32], 0, expected).unwrap();
    assert_eq!(wait.take(0, data), None);
    // The real proof still counts after whatever came before.
    assert!(wait.take(0, &prove(&keys, &[7; 32], 0)).is_some());
});
