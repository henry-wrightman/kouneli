//! Encrypted single packets (spec §9, §10).
//!
//! Payload: a fresh ephemeral X25519 public key (32 bytes), then a token
//! (ADR 0004) keyed by HKDF-SHA256 over the X25519 shared secret, salted with
//! the recipient's identity hash. Those HKDF inputs are *observe*. Ratchets
//! aren't used yet (decision register D19), so a destination that requires
//! them won't accept these.

use ami_crypto::{
    KEY_LEN, SharedKey, TOKEN_OVERHEAD_MIN, Token, TokenKey, X25519Public, X25519Secret,
    decrypt_token,
};
use ami_types::IdentityHash;
use ami_types::limits::{ENCRYPTED_MDU, PLAIN_MDU};
use ami_wire::{IdentityKeys, IdentityPublic};

use crate::LinkError;

/// The smallest sealed payload: an ephemeral key and an empty token.
pub const SINGLE_OVERHEAD_MIN: usize = KEY_LEN + TOKEN_OVERHEAD_MIN;

/// A payload sealed for one recipient. Only [`seal_single`] makes one, so a
/// value of this type is never plaintext (invariant CRYPTO-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncryptedPayload(Vec<u8>);

impl EncryptedPayload {
    /// The payload's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The payload's bytes, by value.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Seals `plaintext` for `recipient` with a fresh ephemeral key.
///
/// # Errors
///
/// [`LinkError::TooLarge`] above [`ENCRYPTED_MDU`] bytes,
/// [`LinkError::InvalidKey`] if the recipient's key has low order, or
/// [`LinkError::Random`].
pub fn seal_single(
    recipient: &IdentityPublic,
    plaintext: &[u8],
) -> Result<EncryptedPayload, LinkError> {
    if plaintext.len() > ENCRYPTED_MDU {
        return Err(LinkError::TooLarge { max: ENCRYPTED_MDU });
    }
    let ephemeral = X25519Secret::generate().map_err(|_| LinkError::Random)?;
    let shared = ephemeral
        .diffie_hellman(recipient.x25519())
        .map_err(|_| LinkError::InvalidKey)?;
    let key = token_key(&shared, &recipient.hash())?;
    let token = Token::encrypt(&key, plaintext).map_err(|_| LinkError::Random)?;
    let mut out = Vec::with_capacity(KEY_LEN.saturating_add(token.as_bytes().len()));
    out.extend_from_slice(ephemeral.public_key().as_bytes());
    out.extend_from_slice(token.as_bytes());
    Ok(EncryptedPayload(out))
}

/// Opens a payload sealed for `keys`.
///
/// # Errors
///
/// [`LinkError::Decrypt`] for any failure: too long or short, a low-order
/// ephemeral key, a wrong recipient or a changed byte all look the same.
pub fn open_single(keys: &IdentityKeys, payload: &[u8]) -> Result<Vec<u8>, LinkError> {
    if payload.len() > PLAIN_MDU {
        return Err(LinkError::Decrypt);
    }
    let (ephemeral, token) = payload
        .split_first_chunk::<KEY_LEN>()
        .ok_or(LinkError::Decrypt)?;
    let shared = keys
        .x25519()
        .diffie_hellman(&X25519Public::from_bytes(*ephemeral))
        .map_err(|_| LinkError::Decrypt)?;
    let key = token_key(&shared, &keys.public().hash()).map_err(|_| LinkError::Decrypt)?;
    decrypt_token(&key, token).map_err(|_| LinkError::Decrypt)
}

fn token_key(shared: &SharedKey, recipient: &IdentityHash) -> Result<TokenKey, LinkError> {
    TokenKey::derive(shared.as_bytes(), Some(recipient.as_bytes()), &[])
        .map_err(|_| LinkError::Random)
}
