//! Known answers from the pinned reference Reticulum (Phase 1 item 7, ADR
//! 0004): `interop/known_answers.py` produced `fixtures/reference.txt` with
//! the reference's public API from fixed inputs. Kouneli must give the same
//! hashes, key derivation, keys, shared secret and signature, and open the
//! reference's token.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{
    Ed25519Public, Ed25519Secret, Signature, TokenKey, X25519Public, X25519Secret, decrypt_token,
    hkdf_sha256, sha256, truncated_hash,
};

const FIXTURE: &str = include_str!("fixtures/reference.txt");

/// The bytes the fixture records under `name`, matched exactly.
fn value(name: &str) -> Vec<u8> {
    let hex = FIXTURE
        .lines()
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let (key, hex) = line.split_once(" = ")?;
            (key == name).then_some(hex)
        })
        .unwrap_or_else(|| panic!("no {name} in the fixture"));
    let pairs = hex.as_bytes().chunks_exact(2);
    assert!(pairs.remainder().is_empty(), "{name} has an odd digit");
    pairs
        .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn array<const N: usize>(name: &str) -> [u8; N] {
    value(name).try_into().unwrap()
}

#[test]
fn hashes_match_the_reference() {
    let message = value("message");
    assert_eq!(sha256(&message).to_vec(), value("sha256"));
    assert_eq!(truncated_hash(&message).to_vec(), value("truncated_hash"));
}

#[test]
fn hkdf_matches_the_reference() {
    let mut out = [0_u8; 64];
    hkdf_sha256(
        &value("hkdf_secret"),
        Some(&value("hkdf_salt")),
        &value("hkdf_context"),
        &mut out,
    )
    .unwrap();
    assert_eq!(out.to_vec(), value("hkdf_64"));
    // With no salt and an empty context, as links and single packets use.
    hkdf_sha256(&value("hkdf_secret"), None, b"", &mut out).unwrap();
    assert_eq!(out.to_vec(), value("hkdf_no_salt_64"));
}

#[test]
fn x25519_keys_and_agreement_match_the_reference() {
    let a = X25519Secret::from_bytes(array("x25519_a_secret"));
    let b = X25519Secret::from_bytes(array("x25519_b_secret"));
    assert_eq!(a.public_key().as_bytes().to_vec(), value("x25519_a_public"));
    assert_eq!(b.public_key().as_bytes().to_vec(), value("x25519_b_public"));
    let theirs = X25519Public::from_bytes(array("x25519_b_public"));
    let shared = a.diffie_hellman(&theirs).unwrap();
    assert_eq!(shared.as_bytes().to_vec(), value("x25519_shared"));
    // And from the other side.
    let ours = X25519Public::from_bytes(array("x25519_a_public"));
    let shared = b.diffie_hellman(&ours).unwrap();
    assert_eq!(shared.as_bytes().to_vec(), value("x25519_shared"));
}

#[test]
fn ed25519_keys_and_signatures_match_the_reference() {
    let message = value("message");
    let secret = Ed25519Secret::from_bytes(&array("ed25519_seed"));
    let public = secret.public_key();
    assert_eq!(public.to_bytes().to_vec(), value("ed25519_public"));
    // Ed25519 signs deterministically, so Kouneli's signature is the reference's.
    let signature = secret.sign(&message);
    assert_eq!(signature.to_bytes().to_vec(), value("ed25519_signature"));
    let theirs = Ed25519Public::from_bytes(array("ed25519_public")).unwrap();
    let signed = Signature::from_bytes(array("ed25519_signature"));
    assert!(theirs.verify(&message, &signed).is_ok());
}

#[test]
fn the_references_token_opens_to_its_plaintext() {
    let key = TokenKey::from_bytes(&array("token_key"));
    let plaintext = decrypt_token(&key, &value("token")).unwrap();
    assert_eq!(plaintext, value("token_plaintext"));
    // A changed byte is refused before anything is decrypted.
    let mut tampered = value("token");
    tampered[20] ^= 1;
    assert!(decrypt_token(&key, &tampered).is_err());
}
