//! Identities (spec §5): an X25519 key for encryption and an Ed25519 key for
//! signing. Public halves travel as 64 bytes. The 64 is stated in ADR 0004;
//! X25519 first is *observe* until the interop rig confirms the order.
//!
//! The X25519 key isn't checked here: a low-order key is refused when Ami
//! derives a shared secret from it (`ami-crypto`).

use ami_crypto::{
    CryptoError, Ed25519Public, Ed25519Secret, KEY_LEN, X25519Public, X25519Secret, truncated_hash,
};
use ami_types::IdentityHash;

/// Length of an identity's public keys on the wire.
pub const PUBLIC_KEY_LEN: usize = 2 * KEY_LEN;

/// A node's identity: both secret keys. They never leave the device (§5).
#[derive(Debug)]
pub struct IdentityKeys {
    x25519: X25519Secret,
    ed25519: Ed25519Secret,
}

/// The public half of an identity. The signing key is canonical and not of
/// small order (decision register D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdentityPublic {
    x25519: X25519Public,
    ed25519: Ed25519Public,
}

impl IdentityKeys {
    /// A new random identity.
    ///
    /// # Errors
    ///
    /// [`CryptoError::Random`] if the operating system can't supply randomness.
    pub fn generate() -> Result<Self, CryptoError> {
        Ok(Self::from_secrets(
            X25519Secret::generate()?,
            Ed25519Secret::generate()?,
        ))
    }

    /// An identity from secret keys loaded from storage.
    #[must_use]
    pub const fn from_secrets(x25519: X25519Secret, ed25519: Ed25519Secret) -> Self {
        Self { x25519, ed25519 }
    }

    /// The public half.
    #[must_use]
    pub fn public(&self) -> IdentityPublic {
        IdentityPublic {
            x25519: self.x25519.public_key(),
            ed25519: self.ed25519.public_key(),
        }
    }

    /// The encryption key.
    #[must_use]
    pub const fn x25519(&self) -> &X25519Secret {
        &self.x25519
    }

    /// The signing key.
    #[must_use]
    pub const fn ed25519(&self) -> &Ed25519Secret {
        &self.ed25519
    }
}

impl IdentityPublic {
    /// Decodes 64 bytes: the X25519 key, then the Ed25519 key.
    ///
    /// # Errors
    ///
    /// [`CryptoError::InvalidKey`] if the signing key isn't a valid, canonical
    /// point of large order.
    pub fn from_bytes(bytes: [u8; PUBLIC_KEY_LEN]) -> Result<Self, CryptoError> {
        let mut x25519 = [0u8; KEY_LEN];
        let mut ed25519 = [0u8; KEY_LEN];
        for (dst, src) in x25519.iter_mut().chain(ed25519.iter_mut()).zip(bytes) {
            *dst = src;
        }
        Ok(Self {
            x25519: X25519Public::from_bytes(x25519),
            ed25519: Ed25519Public::from_bytes(ed25519)?,
        })
    }

    /// The 64 wire bytes: the X25519 key, then the Ed25519 key.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; PUBLIC_KEY_LEN] {
        let mut out = [0u8; PUBLIC_KEY_LEN];
        let keys = self
            .x25519
            .to_bytes()
            .into_iter()
            .chain(self.ed25519.to_bytes());
        for (dst, src) in out.iter_mut().zip(keys) {
            *dst = src;
        }
        out
    }

    /// The identity hash: the truncated hash of the 64 wire bytes (*observe*).
    #[must_use]
    pub fn hash(&self) -> IdentityHash {
        IdentityHash::from_bytes(truncated_hash(&self.to_bytes()))
    }

    /// The encryption key.
    #[must_use]
    pub const fn x25519(&self) -> &X25519Public {
        &self.x25519
    }

    /// The signing key.
    #[must_use]
    pub const fn ed25519(&self) -> &Ed25519Public {
        &self.ed25519
    }
}
