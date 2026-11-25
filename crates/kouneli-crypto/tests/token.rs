//! The token format (spec §9, ADR 0004): IV, AES-256-CBC ciphertext with
//! PKCS7 padding, then an HMAC-SHA256 over both. The MAC is checked before
//! anything is decrypted, and every failure looks the same (register D2).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{
    CryptoError, TOKEN_OVERHEAD_MIN, Token, TokenKey, decrypt_token, hkdf_sha256, hmac_sha256,
};

fn key(fill: u8) -> TokenKey {
    TokenKey::from_bytes(&[fill; 64])
}

#[test]
fn a_token_round_trips() {
    let k = key(7);
    for len in [0, 1, 15, 16, 17, 383] {
        let plaintext: Vec<u8> = (0..len).map(|i: usize| i.to_le_bytes()[0]).collect();
        let token = Token::encrypt(&k, &plaintext).unwrap();
        assert_eq!(decrypt_token(&k, token.as_bytes()).unwrap(), plaintext);
    }
}

#[test]
fn token_length_is_iv_padded_ciphertext_and_mac() {
    let k = key(7);
    // 16-byte IV, ciphertext padded to the next whole block, 32-byte MAC.
    assert_eq!(
        Token::encrypt(&k, &[]).unwrap().as_bytes().len(),
        16 + 16 + 32
    );
    assert_eq!(Token::encrypt(&k, &[0; 15]).unwrap().as_bytes().len(), 64);
    assert_eq!(Token::encrypt(&k, &[0; 16]).unwrap().as_bytes().len(), 80);
    assert_eq!(TOKEN_OVERHEAD_MIN, 16 + 16 + 32);
}

#[test]
fn crypto_1_a_token_never_contains_its_plaintext() {
    let k = key(7);
    let plaintext = b"this payload is marked encrypted";
    let token = Token::encrypt(&k, plaintext).unwrap();
    let bytes = token.as_bytes();
    assert!(!bytes.windows(plaintext.len()).any(|w| w == plaintext));
}

#[test]
fn the_same_plaintext_encrypts_differently_each_time() {
    let k = key(7);
    let a = Token::encrypt(&k, b"same").unwrap();
    let b = Token::encrypt(&k, b"same").unwrap();
    assert_ne!(a.as_bytes(), b.as_bytes());
}

#[test]
fn any_changed_byte_is_rejected() {
    let k = key(7);
    let token = Token::encrypt(&k, b"hello, ami").unwrap();
    for i in 0..token.as_bytes().len() {
        let mut bytes = token.as_bytes().to_vec();
        bytes[i] ^= 0x01;
        assert_eq!(
            decrypt_token(&k, &bytes),
            Err(CryptoError::Decrypt),
            "byte {i}"
        );
    }
}

#[test]
fn a_wrong_key_is_rejected() {
    let token = Token::encrypt(&key(7), b"hello").unwrap();
    assert_eq!(
        decrypt_token(&key(8), token.as_bytes()),
        Err(CryptoError::Decrypt)
    );
}

#[test]
fn short_or_misaligned_input_is_rejected() {
    let k = key(7);
    let token = Token::encrypt(&k, b"hello").unwrap();
    let bytes = token.as_bytes();
    for len in [0, 1, 47, 63, bytes.len() - 1] {
        assert_eq!(
            decrypt_token(&k, &bytes[..len]),
            Err(CryptoError::Decrypt),
            "{len}"
        );
    }
    let mut longer = bytes.to_vec();
    longer.push(0);
    assert_eq!(decrypt_token(&k, &longer), Err(CryptoError::Decrypt));
}

#[test]
fn bad_padding_under_a_valid_mac_reads_the_same_as_a_bad_mac() {
    // key(7) puts seven in every byte, so its MAC half is [7; 32]. This token
    // has a correct MAC over a block whose decryption isn't valid PKCS7.
    let iv = [0u8; 16];
    let block = [0x42u8; 16];
    let mut token = iv.to_vec();
    token.extend_from_slice(&block);
    let tag = hmac_sha256(&[7; 32], &token).unwrap();
    token.extend_from_slice(&tag);
    assert_eq!(decrypt_token(&key(7), &token), Err(CryptoError::Decrypt));
    // A bad MAC gives exactly the same error.
    let last = token.len() - 1;
    token[last] ^= 1;
    assert_eq!(decrypt_token(&key(7), &token), Err(CryptoError::Decrypt));
}

#[test]
fn token_keys_never_print_their_bytes() {
    assert_eq!(format!("{:?}", key(7)), "TokenKey(redacted)");
}

#[test]
fn a_derived_key_is_the_hkdf_output_split_as_usual() {
    let mut bytes = [0u8; 64];
    hkdf_sha256(b"shared", Some(b"salt"), b"info", &mut bytes).unwrap();
    let manual = TokenKey::from_bytes(&bytes);
    let derived = TokenKey::derive(b"shared", Some(b"salt"), b"info").unwrap();
    let token = Token::encrypt(&manual, b"same key").unwrap();
    assert_eq!(
        decrypt_token(&derived, token.as_bytes()).unwrap(),
        b"same key"
    );
    let other = TokenKey::derive(b"shared", Some(b"other"), b"info").unwrap();
    assert_eq!(
        decrypt_token(&other, token.as_bytes()),
        Err(CryptoError::Decrypt)
    );
}
