//! Group delivery's stage 2 keys (ADR 0016, D87): each sender's key for a
//! group, the messages that give and accept it, and what each side keeps.

mod exchange;
mod member;
mod messages;
mod sender;

use core::fmt;

use kouneli_crypto::{CryptoError, TOKEN_KEY_LEN, Zeroizing, constant_time_eq, fill_random};

pub use exchange::{Exchange, Taken, ToPeer};
pub use member::{Acceptance, HELD_MAX, MemberKeys, ROTATION_SECS, Refusal};
pub use messages::{KeyAccepted, KeyMessage, MessageError};
pub use sender::{
    FIRST_SPREAD_MS, GROUPS_MAX, KeysError, MEMBERS_MAX, Outgoing, RESEND_JITTER_MS, RESEND_MS,
    RESENDS_MAX, ROTATION_MS, ROTATION_SPREAD_MS, SenderKeys,
};

/// A key's id: random, so members can tell a sender's keys apart.
pub const KEY_ID_LEN: usize = 8;

/// A sender's key for a group: an id, and a §9 token key its group packets
/// are encrypted with. Its `Debug` form shows only the id, and two keys
/// compare in constant time.
#[derive(Clone)]
pub struct GroupKey {
    id: [u8; KEY_ID_LEN],
    secret: Zeroizing<[u8; TOKEN_KEY_LEN]>,
}

impl PartialEq for GroupKey {
    fn eq(&self, other: &Self) -> bool {
        let id = constant_time_eq(&self.id, &other.id);
        let secret = constant_time_eq(self.secret.as_slice(), other.secret.as_slice());
        id & secret
    }
}

impl Eq for GroupKey {}

impl fmt::Debug for GroupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupKey")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl GroupKey {
    /// A fresh random key and id.
    ///
    /// # Errors
    ///
    /// [`CryptoError::Random`] if the operating system has no randomness.
    pub fn generate() -> Result<Self, CryptoError> {
        let mut id = [0_u8; KEY_ID_LEN];
        fill_random(&mut id)?;
        let mut secret = Zeroizing::new([0_u8; TOKEN_KEY_LEN]);
        fill_random(secret.as_mut())?;
        Ok(Self { id, secret })
    }

    /// The key with this id and secret, as a key message carries it.
    #[must_use]
    pub fn from_parts(id: [u8; KEY_ID_LEN], secret: [u8; TOKEN_KEY_LEN]) -> Self {
        Self {
            id,
            secret: Zeroizing::new(secret),
        }
    }

    /// The key's id.
    #[must_use]
    pub const fn id(&self) -> [u8; KEY_ID_LEN] {
        self.id
    }

    /// The token key's bytes.
    #[must_use]
    pub fn secret(&self) -> &[u8; TOKEN_KEY_LEN] {
        &self.secret
    }
}
