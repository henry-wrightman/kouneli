//! Identity keys in storage (spec §5, decision register D34): 64 secret
//! bytes, the X25519 key first.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_wire::{IdentityKeys, SECRET_KEY_LEN};

#[test]
fn secret_bytes_hold_both_keys_in_order_and_round_trip() {
    let keys = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([3; 32]),
        Ed25519Secret::from_bytes(&[4; 32]),
    );
    let bytes = keys.to_secret_bytes();
    assert_eq!(SECRET_KEY_LEN, 64);
    assert_eq!(bytes[..32], [3; 32]);
    assert_eq!(bytes[32..], [4; 32]);
    let loaded = IdentityKeys::from_secret_bytes(&bytes);
    assert_eq!(loaded.public(), keys.public());
}
