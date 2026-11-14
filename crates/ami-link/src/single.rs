//! Encrypted single packets (spec §9, §10, decision register D22).
//!
//! Payload, *observe*: a fresh ephemeral X25519 public key (32 bytes), then a
//! token (ADR 0004) keyed by HKDF-SHA256 over the X25519 shared secret,
//! salted with the recipient's identity hash, with empty info.
//!
//! What this gives and doesn't:
//! - Only the recipient can read the payload, and a changed byte is refused.
//!   The ephemeral key must be canonically encoded, so a copy can't be made
//!   from different bytes that open to the same plaintext.
//! - The sender is not authenticated: anyone can seal to anyone.
//!   Applications that need to know the sender sign their own payloads.
//! - There's no forward secrecy if the recipient's identity key leaks;
//!   ratchets would add it (D19).
//! - Replays are stopped only by the receiver's duplicate suppression.
//! - Every failure to open returns the same error, but checks that need no
//!   key run first, so timing shows how far a payload got. Everything those
//!   checks look at is public.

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

/// AES block size: a token's ciphertext is a whole number of these.
const BLOCK_LEN: usize = 16;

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
/// [`LinkError::InvalidKey`] if the recipient's key has low order,
/// [`LinkError::Random`], or [`LinkError::Internal`].
pub fn seal_single(
    recipient: &IdentityPublic,
    plaintext: &[u8],
) -> Result<EncryptedPayload, LinkError> {
    if plaintext.len() > ENCRYPTED_MDU {
        return Err(LinkError::TooLarge { max: ENCRYPTED_MDU });
    }
    let ephemeral = X25519Secret::generate().map_err(LinkError::from)?;
    let shared = ephemeral
        .diffie_hellman(recipient.x25519())
        .map_err(|_| LinkError::InvalidKey)?;
    let key = token_key(&shared, &recipient.hash())?;
    let token = Token::encrypt(&key, plaintext).map_err(LinkError::from)?;
    let mut out = Vec::with_capacity(KEY_LEN.saturating_add(token.as_bytes().len()));
    out.extend_from_slice(ephemeral.public_key().as_bytes());
    out.extend_from_slice(token.as_bytes());
    Ok(EncryptedPayload(out))
}

/// Opens a payload sealed for `keys`. Length, alignment and the ephemeral
/// key's encoding are checked before any key operation.
///
/// # Errors
///
/// [`LinkError::Decrypt`] for any failure.
pub fn open_single(keys: &IdentityKeys, payload: &[u8]) -> Result<Vec<u8>, LinkError> {
    if !has_sealed_shape(payload.len()) {
        return Err(LinkError::Decrypt);
    }
    let (ephemeral, token) = payload
        .split_first_chunk::<KEY_LEN>()
        .ok_or(LinkError::Decrypt)?;
    let ephemeral = X25519Public::from_bytes(*ephemeral);
    if !ephemeral.is_canonical() {
        return Err(LinkError::Decrypt);
    }
    let shared = keys
        .x25519()
        .diffie_hellman(&ephemeral)
        .map_err(|_| LinkError::Decrypt)?;
    let key = token_key(&shared, &keys.public().hash()).map_err(|_| LinkError::Decrypt)?;
    decrypt_token(&key, token).map_err(|_| LinkError::Decrypt)
}

/// Whether a payload of `len` bytes could be a sealed packet: within the
/// plain payload limit, at least the minimum, and a whole number of blocks
/// after the ephemeral key and the token's fixed parts.
fn has_sealed_shape(len: usize) -> bool {
    if !(SINGLE_OVERHEAD_MIN..=PLAIN_MDU).contains(&len) {
        return false;
    }
    let fixed = SINGLE_OVERHEAD_MIN.saturating_sub(BLOCK_LEN);
    len.checked_sub(fixed)
        .and_then(|ciphertext| ciphertext.checked_rem(BLOCK_LEN))
        == Some(0)
}

fn token_key(shared: &SharedKey, recipient: &IdentityHash) -> Result<TokenKey, LinkError> {
    TokenKey::derive(shared.as_bytes(), Some(recipient.as_bytes()), &[]).map_err(LinkError::from)
}
