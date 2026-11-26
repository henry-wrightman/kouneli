//! Ed25519 signatures (spec §5, §8), always verified strictly (register D3).

use core::fmt;

use ed25519_dalek::Signer as _;
use zeroize::Zeroizing;

use crate::{CryptoError, KEY_LEN, fill_random};

/// Length of an Ed25519 signature in bytes.
pub const SIGNATURE_LEN: usize = 64;

/// An Ed25519 secret key. Wiped from memory when dropped.
pub struct Ed25519Secret(ed25519_dalek::SigningKey);

/// An Ed25519 public key: a canonical encoding of a point on the curve that
/// isn't of small order (register D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ed25519Public(ed25519_dalek::VerifyingKey);

/// An Ed25519 signature's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signature([u8; SIGNATURE_LEN]);

impl Ed25519Secret {
    /// A new random secret key.
    ///
    /// # Errors
    ///
    /// [`CryptoError::Random`] if the operating system can't supply randomness.
    pub fn generate() -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        fill_random(bytes.as_mut())?;
        Ok(Self::from_bytes(&bytes))
    }

    /// The secret key with these bytes, such as one loaded from storage. The
    /// bytes are borrowed, so the caller wipes its own copy.
    #[must_use]
    pub fn from_bytes(bytes: &[u8; KEY_LEN]) -> Self {
        Self(ed25519_dalek::SigningKey::from_bytes(bytes))
    }

    /// The key's bytes, for storage. Wiped when the result is dropped.
    #[must_use]
    pub fn to_bytes(&self) -> Zeroizing<[u8; KEY_LEN]> {
        Zeroizing::new(self.0.to_bytes())
    }

    /// The matching public key.
    #[must_use]
    pub fn public_key(&self) -> Ed25519Public {
        Ed25519Public(self.0.verifying_key())
    }

    /// Signs `message`.
    #[must_use]
    pub fn sign(&self, message: &[u8]) -> Signature {
        Signature(self.0.sign(message).to_bytes())
    }
}

impl fmt::Debug for Ed25519Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Ed25519Secret(redacted)")
    }
}

impl Ed25519Public {
    /// Decodes a public key.
    ///
    /// # Errors
    ///
    /// [`CryptoError::InvalidKey`] if the bytes aren't a point on the curve,
    /// encode it non-canonically (y ≥ p), or the point has small order.
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Result<Self, CryptoError> {
        if !is_canonical_y(&bytes) {
            return Err(CryptoError::InvalidKey);
        }
        let key =
            ed25519_dalek::VerifyingKey::from_bytes(&bytes).map_err(|_| CryptoError::InvalidKey)?;
        if key.is_weak() {
            return Err(CryptoError::InvalidKey);
        }
        Ok(Self(key))
    }

    /// The key's bytes.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; KEY_LEN] {
        self.0.to_bytes()
    }

    /// Checks `signature` on `message` under strict rules: weak (small-order)
    /// keys and non-canonical signatures are refused.
    ///
    /// # Errors
    ///
    /// [`CryptoError::BadSignature`] if the signature doesn't verify.
    pub fn verify(&self, message: &[u8], signature: &Signature) -> Result<(), CryptoError> {
        let signature = ed25519_dalek::Signature::from_bytes(&signature.0);
        self.0
            .verify_strict(message, &signature)
            .map_err(|_| CryptoError::BadSignature)
    }
}

/// Whether the y coordinate in `bytes` (the sign bit masked off) is below
/// p = 2^255 − 19. Its little-endian bytes are 0xed, thirty 0xff, then 0x7f.
fn is_canonical_y(bytes: &[u8; KEY_LEN]) -> bool {
    let Some((&first, rest)) = bytes.split_first() else {
        return false;
    };
    let Some((&last, middle)) = rest.split_last() else {
        return false;
    };
    last & 0x7f < 0x7f || middle.iter().any(|&b| b != 0xff) || first < 0xed
}

impl Signature {
    /// A signature with these bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; SIGNATURE_LEN]) -> Self {
        Self(bytes)
    }

    /// The signature's bytes.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; SIGNATURE_LEN] {
        self.0
    }
}
