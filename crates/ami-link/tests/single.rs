//! Encrypted single packets (spec §9, §10, ADR 0004): an ephemeral X25519 key
//! then a token, at most 383 bytes of plaintext. Invariants CRYPTO-1 and API-1
//! (never split, never truncated).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_link::{LinkError, SINGLE_OVERHEAD_MIN, open_single, seal_single};
use ami_types::limits::{ENCRYPTED_MDU, PLAIN_MDU};
use ami_wire::IdentityKeys;

fn keys() -> IdentityKeys {
    IdentityKeys::generate().unwrap()
}

#[test]
fn a_single_packet_round_trips_at_every_size() {
    let recipient = keys();
    for len in [0, 1, 15, 16, 17, 200, ENCRYPTED_MDU] {
        let plaintext: Vec<u8> = (0..len).map(|i: usize| i.to_le_bytes()[0]).collect();
        let sealed = seal_single(&recipient.public(), &plaintext).unwrap();
        assert_eq!(
            open_single(&recipient, sealed.as_bytes()).unwrap(),
            plaintext,
            "{len}"
        );
    }
}

#[test]
fn the_largest_plaintext_fills_a_plain_payload_exactly() {
    let recipient = keys();
    let sealed = seal_single(&recipient.public(), &[0; ENCRYPTED_MDU]).unwrap();
    assert_eq!(sealed.as_bytes().len(), PLAIN_MDU);
    assert_eq!(SINGLE_OVERHEAD_MIN, 32 + 16 + 16 + 32);
    let empty = seal_single(&recipient.public(), &[]).unwrap();
    assert_eq!(empty.as_bytes().len(), SINGLE_OVERHEAD_MIN);
}

#[test]
fn api_1_a_plaintext_over_the_limit_is_refused_not_split() {
    let recipient = keys();
    assert_eq!(
        seal_single(&recipient.public(), &[0; ENCRYPTED_MDU + 1]).err(),
        Some(LinkError::TooLarge { max: ENCRYPTED_MDU })
    );
}

#[test]
fn crypto_1_a_sealed_payload_never_contains_its_plaintext() {
    let recipient = keys();
    let plaintext = b"a payment marked encrypted";
    let sealed = seal_single(&recipient.public(), plaintext).unwrap();
    assert!(
        !sealed
            .as_bytes()
            .windows(plaintext.len())
            .any(|w| w == plaintext)
    );
}

#[test]
fn every_seal_uses_a_fresh_ephemeral_key() {
    let recipient = keys();
    let a = seal_single(&recipient.public(), b"same").unwrap();
    let b = seal_single(&recipient.public(), b"same").unwrap();
    assert_ne!(a.as_bytes()[..32], b.as_bytes()[..32]);
    assert_ne!(a.as_bytes(), b.as_bytes());
}

#[test]
fn only_the_recipient_can_open_it() {
    let recipient = keys();
    let sealed = seal_single(&recipient.public(), b"for you").unwrap();
    assert_eq!(
        open_single(&keys(), sealed.as_bytes()),
        Err(LinkError::Decrypt)
    );
}

#[test]
fn any_changed_byte_is_rejected() {
    let recipient = keys();
    let sealed = seal_single(&recipient.public(), b"hello").unwrap();
    for i in 0..sealed.as_bytes().len() {
        let mut bytes = sealed.as_bytes().to_vec();
        bytes[i] ^= 1;
        assert_eq!(
            open_single(&recipient, &bytes),
            Err(LinkError::Decrypt),
            "byte {i}"
        );
    }
}

#[test]
fn short_and_low_order_payloads_are_rejected() {
    let recipient = keys();
    for len in [0, 31, 32, 79, SINGLE_OVERHEAD_MIN - 1] {
        assert_eq!(
            open_single(&recipient, &vec![0; len]),
            Err(LinkError::Decrypt),
            "{len}"
        );
    }
    // A zero ephemeral key is low order: the shared secret would be known.
    let sealed = seal_single(&recipient.public(), b"x").unwrap();
    let mut bytes = sealed.as_bytes().to_vec();
    bytes[..32].fill(0);
    assert_eq!(open_single(&recipient, &bytes), Err(LinkError::Decrypt));
}

#[test]
fn oversize_payloads_are_rejected_before_any_work() {
    let recipient = keys();
    assert_eq!(
        open_single(&recipient, &vec![0; PLAIN_MDU + 1]),
        Err(LinkError::Decrypt)
    );
}

#[test]
fn sealing_to_a_low_order_encryption_key_is_refused() {
    // A valid signing key with a zero X25519 key: no secret could be shared.
    let mut bytes = IdentityKeys::generate().unwrap().public().to_bytes();
    bytes[..32].fill(0);
    let recipient = ami_wire::IdentityPublic::from_bytes(bytes).unwrap();
    assert_eq!(
        seal_single(&recipient, b"x").err(),
        Some(LinkError::InvalidKey)
    );
}
