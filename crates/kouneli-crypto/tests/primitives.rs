//! SHA-256, HMAC-SHA256, HKDF-SHA256 and randomness, checked against the
//! published test vectors (FIPS 180-2, RFC 4231, RFC 5869).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{hex, hex_array};
use kouneli_crypto::{
    CryptoError, constant_time_eq, fill_random, hkdf_sha256, hmac_sha256, sha256, sha256_parts,
    truncated_hash, verify_hmac_sha256,
};

#[test]
fn sha256_matches_fips_180_2() {
    let abc: [u8; 32] =
        hex_array("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(sha256(b"abc"), abc);
    let empty: [u8; 32] =
        hex_array("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(sha256(b""), empty);
}

#[test]
fn sha256_parts_hashes_the_concatenation() {
    assert_eq!(sha256_parts(&[b"a", b"", b"bc"]), sha256(b"abc"));
}

#[test]
fn truncated_hash_is_the_first_sixteen_bytes() {
    let full = sha256(b"abc");
    assert_eq!(truncated_hash(b"abc").as_slice(), &full[..16]);
}

#[test]
fn hmac_matches_rfc_4231_case_2() {
    let tag: [u8; 32] =
        hex_array("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    assert_eq!(
        hmac_sha256(b"Jefe", b"what do ya want for nothing?").unwrap(),
        tag
    );
}

#[test]
fn hmac_verification_accepts_only_the_right_tag() {
    let tag = hmac_sha256(b"key", b"data").unwrap();
    assert_eq!(verify_hmac_sha256(b"key", b"data", &tag), Ok(()));
    let mut wrong = tag;
    wrong[31] ^= 1;
    assert_eq!(
        verify_hmac_sha256(b"key", b"data", &wrong),
        Err(CryptoError::BadMac)
    );
    assert_eq!(
        verify_hmac_sha256(b"key", b"data", &tag[..31]),
        Err(CryptoError::BadMac)
    );
}

#[test]
fn hkdf_matches_rfc_5869_case_1() {
    let ikm = hex("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b");
    let salt = hex("000102030405060708090a0b0c");
    let info = hex("f0f1f2f3f4f5f6f7f8f9");
    let mut okm = [0u8; 42];
    hkdf_sha256(&ikm, Some(&salt), &info, &mut okm).unwrap();
    let expected =
        hex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
    assert_eq!(okm.as_slice(), expected.as_slice());
}

#[test]
fn hkdf_refuses_more_than_255_blocks() {
    let mut too_long = vec![0u8; 255 * 32 + 1];
    assert_eq!(
        hkdf_sha256(b"ikm", None, b"", &mut too_long),
        Err(CryptoError::InvalidLength)
    );
}

#[test]
fn random_bytes_differ_between_calls() {
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    fill_random(&mut a).unwrap();
    fill_random(&mut b).unwrap();
    assert_ne!(a, b);
    assert_ne!(a, [0u8; 32]);
}

#[test]
fn constant_time_eq_compares_length_and_content() {
    assert!(constant_time_eq(b"abc", b"abc"));
    assert!(!constant_time_eq(b"abc", b"abd"));
    assert!(!constant_time_eq(b"abc", b"ab"));
}

/// The hash crates wipe their state only with their `zeroize` feature on. This
/// stops compiling if a manifest drops it (register D145).
#[test]
fn hash_states_are_wiped_when_dropped() {
    const fn wiped_on_drop<T: zeroize::ZeroizeOnDrop>() {}
    wiped_on_drop::<sha2::Sha256>();
    // Ed25519's hash, through the same crate.
    wiped_on_drop::<sha2::Sha512>();
}
