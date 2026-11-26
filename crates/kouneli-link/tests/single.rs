//! Encrypted single packets (spec §9, §10, ADR 0004): an ephemeral X25519 key
//! then a token, at most 383 bytes of plaintext. Invariants CRYPTO-1 and API-1
//! (never split, never truncated).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{Token, TokenKey, X25519Secret};
use kouneli_link::{LinkError, SINGLE_OVERHEAD_MIN, open_single, seal_single};
use kouneli_types::limits::{ENCRYPTED_MDU, PLAIN_MDU};
use kouneli_wire::IdentityKeys;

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
fn any_changed_bit_is_rejected() {
    let recipient = keys();
    let sealed = seal_single(&recipient.public(), b"hello").unwrap();
    for i in 0..sealed.as_bytes().len() {
        for bit in 0..8 {
            let mut bytes = sealed.as_bytes().to_vec();
            bytes[i] ^= 1 << bit;
            assert_eq!(
                open_single(&recipient, &bytes),
                Err(LinkError::Decrypt),
                "byte {i} bit {bit}"
            );
        }
    }
}

#[test]
fn short_misaligned_and_low_order_payloads_are_rejected() {
    let recipient = keys();
    let sealed = seal_single(&recipient.public(), b"hello").unwrap();
    let valid = sealed.as_bytes();
    // Real ephemeral key, wrong lengths: too short, or not a whole block.
    for len in [0, 31, 32, 79, SINGLE_OVERHEAD_MIN - 1] {
        assert_eq!(
            open_single(&recipient, &valid[..len]),
            Err(LinkError::Decrypt),
            "{len}"
        );
    }
    let mut misaligned = valid.to_vec();
    misaligned.push(0);
    assert_eq!(
        open_single(&recipient, &misaligned),
        Err(LinkError::Decrypt)
    );
    // A zero ephemeral key is low order: the shared secret would be known.
    let mut zero = valid.to_vec();
    zero[..32].fill(0);
    assert_eq!(open_single(&recipient, &zero), Err(LinkError::Decrypt));
}

#[test]
fn a_non_canonical_ephemeral_key_is_rejected() {
    // X25519 ignores the top bit, so without this check the same packet could
    // be resent with different bytes: a new hash past duplicate suppression.
    let recipient = keys();
    let sealed = seal_single(&recipient.public(), b"pay 5").unwrap();
    let mut copy = sealed.as_bytes().to_vec();
    copy[31] |= 0x80;
    assert_eq!(open_single(&recipient, &copy), Err(LinkError::Decrypt));
}

/// Seals by hand with the documented construction (D22), so the key
/// derivation is pinned and a payload larger than seal_single allows can be
/// built.
fn seal_by_hand(recipient: &IdentityKeys, plaintext: &[u8]) -> Vec<u8> {
    let ephemeral = X25519Secret::generate().unwrap();
    let shared = ephemeral
        .diffie_hellman(recipient.public().x25519())
        .unwrap();
    let salt = recipient.public().hash();
    let key = TokenKey::derive(shared.as_bytes(), Some(salt.as_bytes()), &[]).unwrap();
    let mut out = ephemeral.public_key().as_bytes().to_vec();
    out.extend_from_slice(Token::encrypt(&key, plaintext).unwrap().as_bytes());
    out
}

#[test]
fn the_construction_matches_its_documented_key_derivation() {
    let recipient = keys();
    let by_hand = seal_by_hand(&recipient, b"documented");
    assert_eq!(open_single(&recipient, &by_hand).unwrap(), b"documented");
}

#[test]
fn a_well_formed_payload_over_the_limit_is_rejected() {
    // 384 bytes seal to 32 + 16 + 400 + 32 = 480: past the 464-byte limit,
    // yet otherwise valid, so only the size check can refuse it.
    let recipient = keys();
    let oversize = seal_by_hand(&recipient, &[0; ENCRYPTED_MDU + 1]);
    assert_eq!(oversize.len(), 480);
    assert_eq!(open_single(&recipient, &oversize), Err(LinkError::Decrypt));
}

#[test]
fn sealing_to_a_low_order_encryption_key_is_refused() {
    // A valid signing key with a zero X25519 key: no secret could be shared.
    let mut bytes = IdentityKeys::generate().unwrap().public().to_bytes();
    bytes[..32].fill(0);
    let recipient = kouneli_wire::IdentityPublic::from_bytes(bytes).unwrap();
    assert_eq!(
        seal_single(&recipient, b"x").err(),
        Some(LinkError::InvalidKey)
    );
}

#[test]
fn a_sealed_payload_hands_over_its_bytes() {
    let recipient = keys();
    let sealed = seal_single(&recipient.public(), b"owned").unwrap();
    let borrowed = sealed.as_bytes().to_vec();
    let owned = sealed.into_bytes();
    assert_eq!(owned, borrowed);
    assert_eq!(open_single(&recipient, &owned).unwrap(), b"owned");
}

#[test]
fn a_packet_the_reference_sealed_opens_to_its_plaintext() {
    // From `interop/known_answers.py`, which sealed it with the reference's
    // public API for the identity whose secret the fixture records.
    let fixture = include_str!("../../kouneli-wire/tests/fixtures/reference.txt");
    let value = |name: &str| -> Vec<u8> {
        let hex = fixture
            .lines()
            .find_map(|line| {
                let (key, hex) = line.split_once(" = ")?;
                (key == name).then_some(hex)
            })
            .unwrap();
        let pairs = hex.as_bytes().chunks_exact(2);
        assert!(pairs.remainder().is_empty(), "{name} has an odd digit");
        pairs
            .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    };
    let keys = IdentityKeys::from_secret_bytes(&value("identity_secret").try_into().unwrap());
    let opened = open_single(&keys, &value("sealed")).unwrap();
    assert_eq!(opened, value("sealed_plaintext"));
}
