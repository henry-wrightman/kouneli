//! Identities (spec §5): an X25519 key for encryption and an Ed25519 key for
//! signing. Public halves travel as 64 bytes. The 64 is stated in ADR 0004;
//! X25519 first is *observe* until the interop rig confirms the order.
//!
//! The X25519 key isn't checked here: a low-order key is refused when Kouneli
//! derives a shared secret from it (`kouneli-crypto`).

use kouneli_crypto::{
    CryptoError, Ed25519Public, Ed25519Secret, KEY_LEN, X25519Public, X25519Secret, Zeroizing,
    truncated_hash,
};
use kouneli_types::IdentityHash;

/// Length of an identity's public keys on the wire.
pub const PUBLIC_KEY_LEN: usize = 2 * KEY_LEN;

/// Length of an identity's secret keys in storage (decision register D34).
pub const SECRET_KEY_LEN: usize = 2 * KEY_LEN;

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

    /// Both secret keys for storage, the X25519 key first (D34). Wiped when
    /// dropped.
    #[must_use]
    pub fn to_secret_bytes(&self) -> Zeroizing<[u8; SECRET_KEY_LEN]> {
        let mut bytes = Zeroizing::new([0_u8; SECRET_KEY_LEN]);
        let (x25519, ed25519) = bytes.split_at_mut(KEY_LEN);
        x25519.copy_from_slice(self.x25519.to_bytes().as_ref());
        ed25519.copy_from_slice(self.ed25519.to_bytes().as_ref());
        bytes
    }

    /// An identity from bytes [`IdentityKeys::to_secret_bytes`] stored. The
    /// caller wipes its own copy.
    #[must_use]
    pub fn from_secret_bytes(bytes: &[u8; SECRET_KEY_LEN]) -> Self {
        let mut x25519 = Zeroizing::new([0_u8; KEY_LEN]);
        let mut ed25519 = Zeroizing::new([0_u8; KEY_LEN]);
        let (first, second) = bytes.split_at(KEY_LEN);
        x25519.copy_from_slice(first);
        ed25519.copy_from_slice(second);
        Self::from_secrets(
            X25519Secret::from_bytes(*x25519),
            Ed25519Secret::from_bytes(&ed25519),
        )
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
