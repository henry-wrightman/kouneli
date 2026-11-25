//! X25519 key agreement (spec §5, §9).

use core::fmt;

use zeroize::Zeroizing;

use crate::{CryptoError, KEY_LEN, fill_random};

/// An X25519 secret key. Wiped from memory when dropped.
pub struct X25519Secret(x25519_dalek::StaticSecret);

/// An X25519 public key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct X25519Public([u8; KEY_LEN]);

/// A shared secret from X25519. Wiped from memory when dropped. Derive keys
/// from it with HKDF rather than using it directly.
pub struct SharedKey(Zeroizing<[u8; KEY_LEN]>);

impl X25519Secret {
    /// A new random secret key.
    ///
    /// # Errors
    ///
    /// [`CryptoError::Random`] if the operating system can't supply randomness.
    pub fn generate() -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        fill_random(bytes.as_mut())?;
        // The library takes the array by value, so one unwiped copy is
        // unavoidable here.
        Ok(Self::from_bytes(*bytes))
    }

    /// The secret key with these bytes, such as one loaded from storage. The
    /// caller wipes its own copy.
    #[must_use]
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(x25519_dalek::StaticSecret::from(bytes))
    }

    /// The key's bytes, for storage. Wiped when the result is dropped.
    #[must_use]
    pub fn to_bytes(&self) -> Zeroizing<[u8; KEY_LEN]> {
        Zeroizing::new(self.0.to_bytes())
    }

    /// The matching public key.
    #[must_use]
    pub fn public_key(&self) -> X25519Public {
        X25519Public(x25519_dalek::PublicKey::from(&self.0).to_bytes())
    }

    /// The secret shared with the holder of `theirs`.
    ///
    /// # Errors
    ///
    /// [`CryptoError::LowOrderPoint`] if `theirs` has low order, which would
    /// make the result predictable.
    pub fn diffie_hellman(&self, theirs: &X25519Public) -> Result<SharedKey, CryptoError> {
        let shared = self
            .0
            .diffie_hellman(&x25519_dalek::PublicKey::from(theirs.0));
        if !shared.was_contributory() {
            return Err(CryptoError::LowOrderPoint);
        }
        Ok(SharedKey(Zeroizing::new(shared.to_bytes())))
    }
}

impl fmt::Debug for X25519Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("X25519Secret(redacted)")
    }
}

impl X25519Public {
    /// The public key with these bytes. Any 32 bytes are accepted here; low
    /// order keys are refused by [`X25519Secret::diffie_hellman`].
    #[must_use]
    pub const fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    /// The key's bytes.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; KEY_LEN] {
        self.0
    }

    /// Borrows the key's bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// Whether the bytes are the one canonical encoding of their u
    /// coordinate: top bit clear and the value below p = 2^255 − 19. X25519
    /// ignores the top bit and reduces modulo p, so other encodings give the
    /// same shared secret from different bytes. Accepting them would let
    /// anyone make a second valid copy of a packet.
    #[must_use]
    pub fn is_canonical(&self) -> bool {
        let Some((&first, rest)) = self.0.split_first() else {
            return false;
        };
        let Some((&last, middle)) = rest.split_last() else {
            return false;
        };
        last & 0x80 == 0 && (last < 0x7f || middle.iter().any(|&b| b != 0xff) || first < 0xed)
    }
}

impl SharedKey {
    /// Borrows the shared secret.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl fmt::Debug for SharedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedKey(redacted)")
    }
}
