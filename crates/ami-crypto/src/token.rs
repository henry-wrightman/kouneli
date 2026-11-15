//! The token format (spec §9, ADR 0004): a 16-byte IV, AES-256-CBC ciphertext
//! with PKCS7 padding, then HMAC-SHA256 over the IV and ciphertext.
//!
//! The 64-byte key is split as in Fernet: the first half keys the MAC, the
//! second half keys AES. That split is not yet confirmed against the pinned
//! reference; the interop rig must check it (ADR 0004, *observe*).

use core::fmt;

use aes::Aes256;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use zeroize::Zeroizing;

use crate::{CryptoError, SHA256_LEN, fill_random, hmac_sha256, verify_hmac_sha256};

/// Length of a token key in bytes: 32 for the MAC, then 32 for AES-256.
pub const TOKEN_KEY_LEN: usize = 64;

const HALF: usize = 32;
const IV_LEN: usize = 16;
const BLOCK_LEN: usize = 16;

/// The smallest token: an IV, one padded block and a MAC. A token is longer
/// than its plaintext by at least this much minus one block.
pub const TOKEN_OVERHEAD_MIN: usize = IV_LEN + BLOCK_LEN + SHA256_LEN;

/// A token key. Wiped from memory when dropped.
pub struct TokenKey {
    mac: Zeroizing<[u8; HALF]>,
    cipher: Zeroizing<[u8; HALF]>,
}

/// Ciphertext in the token format. Only [`Token::encrypt`] makes one, so a
/// value of this type is never plaintext. Once the send path accepts only a
/// `Token` for encrypted payloads, this backs invariant CRYPTO-1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token(Vec<u8>);

impl TokenKey {
    /// A key derived with HKDF-SHA256 from `ikm`, `salt` and `info`. The
    /// derived bytes never leave this crate unwiped.
    ///
    /// # Errors
    ///
    /// [`CryptoError::InvalidLength`] if HKDF refuses, which it doesn't for
    /// 64 bytes.
    pub fn derive(ikm: &[u8], salt: Option<&[u8]>, info: &[u8]) -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0u8; TOKEN_KEY_LEN]);
        crate::hkdf_sha256(ikm, salt, info, bytes.as_mut())?;
        Ok(Self::from_bytes(&bytes))
    }

    /// The key with these bytes: the MAC key first, then the AES key. The
    /// bytes are borrowed, so the caller wipes its own copy.
    #[must_use]
    pub fn from_bytes(bytes: &[u8; TOKEN_KEY_LEN]) -> Self {
        let mut mac = Zeroizing::new([0u8; HALF]);
        let mut cipher = Zeroizing::new([0u8; HALF]);
        let halves = mac.iter_mut().chain(cipher.iter_mut());
        for (dst, src) in halves.zip(bytes.iter()) {
            *dst = *src;
        }
        Self { mac, cipher }
    }
}

impl fmt::Debug for TokenKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenKey(redacted)")
    }
}

impl Token {
    /// Encrypts `plaintext` under `key` with a fresh random IV.
    ///
    /// # Errors
    ///
    /// [`CryptoError::Random`] if no IV can be drawn, or
    /// [`CryptoError::InvalidLength`] if `plaintext` is too long to pad.
    pub fn encrypt(key: &TokenKey, plaintext: &[u8]) -> Result<Self, CryptoError> {
        let mut iv = [0u8; IV_LEN];
        fill_random(&mut iv)?;
        seal(key, &iv, plaintext).map(Self)
    }

    /// The token's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The token's bytes, by value.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Decrypts a token. The MAC is checked in constant time first, and nothing is
/// decrypted unless it matches.
///
/// # Errors
///
/// [`CryptoError::Decrypt`] for any failure: wrong length, wrong MAC or bad
/// padding all look the same.
pub fn decrypt_token(key: &TokenKey, token: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let body_len = token
        .len()
        .checked_sub(SHA256_LEN)
        .ok_or(CryptoError::Decrypt)?;
    let (body, tag) = token
        .split_at_checked(body_len)
        .ok_or(CryptoError::Decrypt)?;
    let (iv, ciphertext) = body
        .split_first_chunk::<IV_LEN>()
        .ok_or(CryptoError::Decrypt)?;
    if ciphertext.is_empty() || ciphertext.len().checked_rem(BLOCK_LEN) != Some(0) {
        return Err(CryptoError::Decrypt);
    }
    verify_hmac_sha256(key.mac.as_slice(), body, tag).map_err(|_| CryptoError::Decrypt)?;
    let mut buf = ciphertext.to_vec();
    let plaintext_len = cbc::Decryptor::<Aes256>::new((&*key.cipher).into(), iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|_| CryptoError::Decrypt)?
        .len();
    buf.truncate(plaintext_len);
    Ok(buf)
}

/// Builds a token from a given IV: the IV, the ciphertext, then the MAC over
/// both. Only [`Token::encrypt`] calls it with a production IV.
fn seal(key: &TokenKey, iv: &[u8; IV_LEN], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let ciphertext = cbc_encrypt(&key.cipher, iv, plaintext)?;
    let mut out = Vec::with_capacity(
        IV_LEN
            .saturating_add(ciphertext.len())
            .saturating_add(SHA256_LEN),
    );
    out.extend_from_slice(iv);
    out.extend_from_slice(&ciphertext);
    let tag = hmac_sha256(key.mac.as_slice(), &out)?;
    out.extend_from_slice(&tag);
    Ok(out)
}

/// Pads `plaintext` with PKCS7 and encrypts it with AES-256-CBC.
fn cbc_encrypt(
    key: &[u8; HALF],
    iv: &[u8; IV_LEN],
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    // PKCS7 always adds between 1 and 16 bytes, up to the next whole block.
    let padded_len = plaintext
        .len()
        .checked_div(BLOCK_LEN)
        .and_then(|blocks| blocks.checked_add(1))
        .and_then(|blocks| blocks.checked_mul(BLOCK_LEN))
        .ok_or(CryptoError::InvalidLength)?;
    let mut buf = vec![0u8; padded_len];
    for (dst, src) in buf.iter_mut().zip(plaintext) {
        *dst = *src;
    }
    let ciphertext_len = cbc::Encryptor::<Aes256>::new(key.into(), iv.into())
        .encrypt_padded_mut::<Pkcs7>(&mut buf, plaintext.len())
        .map_err(|_| CryptoError::InvalidLength)?
        .len();
    buf.truncate(ciphertext_len);
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NIST SP 800-38A, F.2.5 (CBC-AES256.Encrypt), first block. PKCS7 adds a
    /// second block after it.
    #[test]
    fn cbc_matches_nist_sp_800_38a() {
        let key: [u8; 32] = [
            0x60, 0x3d, 0xeb, 0x10, 0x15, 0xca, 0x71, 0xbe, 0x2b, 0x73, 0xae, 0xf0, 0x85, 0x7d,
            0x77, 0x81, 0x1f, 0x35, 0x2c, 0x07, 0x3b, 0x61, 0x08, 0xd7, 0x2d, 0x98, 0x10, 0xa3,
            0x09, 0x14, 0xdf, 0xf4,
        ];
        let iv: [u8; 16] = core::array::from_fn(|i| u8::try_from(i).unwrap());
        let plaintext = [
            0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96, 0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93,
            0x17, 0x2a,
        ];
        let expected = [
            0xf5, 0x8c, 0x4c, 0x04, 0xd6, 0xe5, 0xf1, 0xba, 0x77, 0x9e, 0xab, 0xfb, 0x5f, 0x7b,
            0xfb, 0xd6,
        ];
        let ciphertext = cbc_encrypt(&key, &iv, &plaintext).unwrap();
        assert_eq!(ciphertext.len(), 32);
        assert_eq!(&ciphertext[..16], &expected);
    }

    /// A fixed-IV token built by hand from the parts: catches swapped key
    /// halves and a MAC over the wrong range.
    #[test]
    fn seal_is_iv_then_ciphertext_then_mac_over_both() {
        let bytes: [u8; 64] = core::array::from_fn(|i| u8::try_from(i).unwrap());
        let key = TokenKey::from_bytes(&bytes);
        let iv = [0x24u8; 16];
        let token = seal(&key, &iv, b"ami").unwrap();
        let mac_key: [u8; 32] = core::array::from_fn(|i| u8::try_from(i).unwrap());
        let aes_key: [u8; 32] = core::array::from_fn(|i| u8::try_from(i + 32).unwrap());
        let ciphertext = cbc_encrypt(&aes_key, &iv, b"ami").unwrap();
        let mut expected = iv.to_vec();
        expected.extend_from_slice(&ciphertext);
        let tag = hmac_sha256(&mac_key, &expected).unwrap();
        expected.extend_from_slice(&tag);
        assert_eq!(token, expected);
        assert_eq!(decrypt_token(&key, &token).unwrap(), b"ami");
    }

    #[test]
    fn key_halves_are_mac_first_then_cipher() {
        let bytes: [u8; 64] = core::array::from_fn(|i| u8::try_from(i).unwrap());
        let key = TokenKey::from_bytes(&bytes);
        assert_eq!(key.mac[0], 0);
        assert_eq!(key.mac[31], 31);
        assert_eq!(key.cipher[0], 32);
        assert_eq!(key.cipher[31], 63);
    }
}
