//! What a group packet's token carries (ADR 0016 decision 3): an 8-byte
//! counter per key, an 8-byte map of the expected members, a 2-byte reply
//! slot length in milliseconds, the class byte and the message. Numbers are
//! big-endian. The token is a §9 token under the sender's key.

use kouneli_crypto::{Token, TokenKey, decrypt_token};
use kouneli_types::Priority;
use kouneli_types::limits::ENCRYPTED_MDU;

use crate::keys::GroupKey;

/// The bytes before the message: counter, map, slot length and class.
pub const CONTENTS_HEADER_LEN: usize = 8 + 8 + 2 + 1;

/// The longest message a group packet carries: a single packet's, so a
/// member that needs a copy can take one (§12).
pub const GROUP_MESSAGE_MAX: usize = ENCRYPTED_MDU - 1;

/// Why contents were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentsError {
    /// Shorter than the header, or a message above [`GROUP_MESSAGE_MAX`].
    Length,
    /// A class byte no class has.
    Class,
    /// No member is expected, or the slot length is zero.
    Empty,
    /// The token couldn't be made.
    Seal,
}

/// A group packet's contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupContents {
    /// The sender's counter for its key, which members keep a window of.
    pub counter: u64,
    /// Bit `i` is set when the group's `i`th member, its destinations in
    /// ascending order, is expected to prove the packet.
    pub expected: u64,
    /// The reply slot length the sender set, in milliseconds.
    pub slot_ms: u16,
    pub class: Priority,
    pub message: Vec<u8>,
}

impl GroupContents {
    /// The plaintext the token carries.
    ///
    /// # Errors
    ///
    /// [`ContentsError`] for a message too long, no member expected, or a
    /// slot of zero.
    pub fn encode(&self) -> Result<Vec<u8>, ContentsError> {
        if self.message.len() > GROUP_MESSAGE_MAX {
            return Err(ContentsError::Length);
        }
        if self.expected == 0 || self.slot_ms == 0 {
            return Err(ContentsError::Empty);
        }
        let class = self.class.rank();
        let parts: [&[u8]; 5] = [
            &self.counter.to_be_bytes(),
            &self.expected.to_be_bytes(),
            &self.slot_ms.to_be_bytes(),
            &[class],
            &self.message,
        ];
        Ok(parts.concat())
    }

    /// The contents in `plaintext`.
    ///
    /// # Errors
    ///
    /// [`ContentsError`] for the wrong length, an unknown class, no member
    /// expected or a slot of zero.
    pub fn parse(plaintext: &[u8]) -> Result<Self, ContentsError> {
        let (header, message) = plaintext
            .split_first_chunk::<CONTENTS_HEADER_LEN>()
            .ok_or(ContentsError::Length)?;
        if message.len() > GROUP_MESSAGE_MAX {
            return Err(ContentsError::Length);
        }
        let (counter, rest) = header
            .split_first_chunk::<8>()
            .ok_or(ContentsError::Length)?;
        let (expected, rest) = rest.split_first_chunk::<8>().ok_or(ContentsError::Length)?;
        let (slot, rest) = rest.split_first_chunk::<2>().ok_or(ContentsError::Length)?;
        let class = rest.first().ok_or(ContentsError::Length)?;
        let class = Priority::ALL
            .get(usize::from(*class))
            .copied()
            .ok_or(ContentsError::Class)?;
        let contents = Self {
            counter: u64::from_be_bytes(*counter),
            expected: u64::from_be_bytes(*expected),
            slot_ms: u16::from_be_bytes(*slot),
            class,
            message: message.to_vec(),
        };
        if contents.expected == 0 || contents.slot_ms == 0 {
            return Err(ContentsError::Empty);
        }
        Ok(contents)
    }

    /// The group packet's payload: the contents in a token under `key`.
    ///
    /// # Errors
    ///
    /// As [`GroupContents::encode`], or [`ContentsError::Seal`].
    pub fn seal(&self, key: &GroupKey) -> Result<Vec<u8>, ContentsError> {
        let plaintext = self.encode()?;
        let token = Token::encrypt(&token_key(key), &plaintext).map_err(|_| ContentsError::Seal)?;
        Ok(token.into_bytes())
    }
}

/// The plaintext of `token` under `key`, once its MAC checks out.
pub(crate) fn unseal(key: &GroupKey, token: &[u8]) -> Option<Vec<u8>> {
    decrypt_token(&token_key(key), token).ok()
}

fn token_key(key: &GroupKey) -> TokenKey {
    TokenKey::from_bytes(key.secret())
}
