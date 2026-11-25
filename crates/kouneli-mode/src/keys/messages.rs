//! The key message and the key-accepted message (ADR 0016 decisions 1 and
//! 2), each after the 2-byte header. Every field is fixed-length.
//!
//! - Key message: group 16, key id 8, key 64, recipient 16, emission
//!   counter 8, sequence 8, sender's public key 64, name hash 10,
//!   signature 64.
//! - Key accepted: group 16, key id 8, sequence 8, the key's sender 16,
//!   member's public key 64, name hash 10, signature 64.
//!
//! Numbers are big-endian. The sequence increases with every key message a
//! sender sends, and the acceptance echoes it. The sender takes only the
//! echo of the last one it sent that member, so a recorded acceptance can't
//! be replayed; a member answers a key it holds only under a higher one, so
//! a recorded key message can't make it transmit again (spec §11).
//!
//! Each signature covers a domain string and every field but itself, with
//! the key itself as its SHA-256 hash: the public key too, both of whose
//! halves make the identity a member checks. So a key message is bound to
//! its recipient and an acceptance to the key's sender.

use kouneli_crypto::{SIGNATURE_LEN, Signature, TOKEN_KEY_LEN, sha256};
use kouneli_types::{Destination, GroupId, IdentityHash};
use kouneli_wire::{
    IdentityKeys, IdentityPublic, NAME_HASH_LEN, NameHash, PUBLIC_KEY_LEN, destination_hash,
};

use super::{GroupKey, KEY_ID_LEN};
use crate::header::{HEADER_LEN, Header, KEY_ACCEPTED, KEY_MESSAGE, MessageKind};

const ID_LEN: usize = 16;

const KEY_DOMAIN: &[u8] = b"ami.group.key";
const ACCEPT_DOMAIN: &[u8] = b"ami.group.accepted";

/// Why a key message or key-accepted message was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageError {
    /// Not a message of this type, or not this version's header.
    Kind,
    /// Not this type's length.
    Length,
    /// The public key isn't a valid key.
    Key,
    /// The signature doesn't verify.
    Signature,
    /// The caller's checks, made before the signature is, refused it.
    Refused,
}

/// A sender's key for a group, given to one member (ADR 0016 decision 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyMessage {
    pub group: GroupId,
    pub key: GroupKey,
    /// The member it is meant for.
    pub recipient: IdentityHash,
    /// The sender's emission counter when it was made: it increases across
    /// restarts (§8), so it orders a sender's keys.
    pub counter: u64,
    /// Higher for each key message the sender sends; the acceptance echoes
    /// it.
    pub sequence: u64,
    pub sender: IdentityPublic,
    /// The name of the sender's member destination.
    pub name: NameHash,
}

impl KeyMessage {
    /// The message's length, header included.
    pub const LEN: usize = HEADER_LEN
        + ID_LEN
        + KEY_ID_LEN
        + TOKEN_KEY_LEN
        + ID_LEN
        + 8
        + 8
        + PUBLIC_KEY_LEN
        + NAME_HASH_LEN
        + SIGNATURE_LEN;

    /// The sender's member destination: its name under its identity.
    #[must_use]
    pub fn sender_destination(&self) -> Destination {
        destination_hash(&self.name, &self.sender.hash())
    }

    fn signed(&self) -> Vec<u8> {
        let parts: [&[u8]; 9] = [
            KEY_DOMAIN,
            self.group.as_bytes(),
            &self.key.id(),
            &sha256(self.key.secret()),
            self.recipient.as_bytes(),
            &self.counter.to_be_bytes(),
            &self.sequence.to_be_bytes(),
            &self.sender.to_bytes(),
            self.name.as_bytes(),
        ];
        parts.concat()
    }

    /// The message, signed by `signer`, which must be `sender`'s keys.
    #[must_use]
    pub fn encode(&self, signer: &IdentityKeys) -> Vec<u8> {
        let signature = signer.ed25519().sign(&self.signed());
        let parts: [&[u8]; 10] = [
            &Header::new(KEY_MESSAGE).encode(),
            self.group.as_bytes(),
            &self.key.id(),
            self.key.secret(),
            self.recipient.as_bytes(),
            &self.counter.to_be_bytes(),
            &self.sequence.to_be_bytes(),
            &self.sender.to_bytes(),
            self.name.as_bytes(),
            &signature.to_bytes(),
        ];
        parts.concat()
    }

    /// The key message in `message`, header included, once its signature
    /// verifies against the public key it carries.
    ///
    /// # Errors
    ///
    /// A [`MessageError`] for another type or version, the wrong length, an
    /// invalid public key, or a signature that doesn't verify.
    pub fn open(message: &[u8]) -> Result<Self, MessageError> {
        Self::open_if(message, |_| true)
    }

    /// As [`KeyMessage::open`], with the signature checked only if `check`
    /// passes the fields first: cheap checks, and a budget, before the
    /// costly one.
    ///
    /// # Errors
    ///
    /// As [`KeyMessage::open`], or [`MessageError::Refused`].
    pub fn open_if(
        message: &[u8],
        check: impl FnOnce(&Self) -> bool,
    ) -> Result<Self, MessageError> {
        let mut body = body(message, KEY_MESSAGE, Self::LEN)?;
        let opened = Self {
            group: GroupId::from_bytes(take(&mut body)?),
            key: GroupKey::from_parts(take(&mut body)?, take(&mut body)?),
            recipient: IdentityHash::from_bytes(take(&mut body)?),
            counter: u64::from_be_bytes(take(&mut body)?),
            sequence: u64::from_be_bytes(take(&mut body)?),
            sender: public_key(take(&mut body)?)?,
            name: NameHash::from_bytes(take(&mut body)?),
        };
        let signature = take(&mut body)?;
        if !check(&opened) {
            return Err(MessageError::Refused);
        }
        verify(&opened.sender, &opened.signed(), signature)?;
        Ok(opened)
    }
}

/// A member's acceptance of a sender's key (ADR 0016 decision 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyAccepted {
    pub group: GroupId,
    pub key_id: [u8; KEY_ID_LEN],
    /// The sequence of the key message it answers.
    pub sequence: u64,
    /// The identity whose key it accepts.
    pub sender: IdentityHash,
    pub member: IdentityPublic,
    /// The name of the member's destination in the group.
    pub name: NameHash,
}

impl KeyAccepted {
    /// The message's length, header included.
    pub const LEN: usize = HEADER_LEN
        + ID_LEN
        + KEY_ID_LEN
        + 8
        + ID_LEN
        + PUBLIC_KEY_LEN
        + NAME_HASH_LEN
        + SIGNATURE_LEN;

    /// The member's destination in the group: its name under its identity.
    #[must_use]
    pub fn member_destination(&self) -> Destination {
        destination_hash(&self.name, &self.member.hash())
    }

    fn signed(&self) -> Vec<u8> {
        let parts: [&[u8]; 7] = [
            ACCEPT_DOMAIN,
            self.group.as_bytes(),
            &self.key_id,
            &self.sequence.to_be_bytes(),
            self.sender.as_bytes(),
            &self.member.to_bytes(),
            self.name.as_bytes(),
        ];
        parts.concat()
    }

    /// The message, signed by `signer`, which must be `member`'s keys.
    #[must_use]
    pub fn encode(&self, signer: &IdentityKeys) -> Vec<u8> {
        let signature = signer.ed25519().sign(&self.signed());
        let parts: [&[u8]; 8] = [
            &Header::new(KEY_ACCEPTED).encode(),
            self.group.as_bytes(),
            &self.key_id,
            &self.sequence.to_be_bytes(),
            self.sender.as_bytes(),
            &self.member.to_bytes(),
            self.name.as_bytes(),
            &signature.to_bytes(),
        ];
        parts.concat()
    }

    /// The key-accepted message in `message`, header included, once its
    /// signature verifies against the public key it carries.
    ///
    /// # Errors
    ///
    /// As [`KeyMessage::open`].
    pub fn open(message: &[u8]) -> Result<Self, MessageError> {
        Self::open_if(message, |_| true)
    }

    /// As [`KeyMessage::open_if`].
    ///
    /// # Errors
    ///
    /// As [`KeyMessage::open_if`].
    pub fn open_if(
        message: &[u8],
        check: impl FnOnce(&Self) -> bool,
    ) -> Result<Self, MessageError> {
        let mut body = body(message, KEY_ACCEPTED, Self::LEN)?;
        let opened = Self {
            group: GroupId::from_bytes(take(&mut body)?),
            key_id: take(&mut body)?,
            sequence: u64::from_be_bytes(take(&mut body)?),
            sender: IdentityHash::from_bytes(take(&mut body)?),
            member: public_key(take(&mut body)?)?,
            name: NameHash::from_bytes(take(&mut body)?),
        };
        let signature = take(&mut body)?;
        if !check(&opened) {
            return Err(MessageError::Refused);
        }
        verify(&opened.member, &opened.signed(), signature)?;
        Ok(opened)
    }
}

/// The body of `message` if its header is this version and `kind`, and the
/// whole message is `len` bytes.
fn body(message: &[u8], kind: MessageKind, len: usize) -> Result<&[u8], MessageError> {
    let (header, body) = Header::parse(message).map_err(|_| MessageError::Kind)?;
    if header.kind() != kind {
        return Err(MessageError::Kind);
    }
    if message.len() != len {
        return Err(MessageError::Length);
    }
    Ok(body)
}

/// The next `N` bytes of `body`.
fn take<const N: usize>(body: &mut &[u8]) -> Result<[u8; N], MessageError> {
    let (head, rest) = body.split_first_chunk::<N>().ok_or(MessageError::Length)?;
    *body = rest;
    Ok(*head)
}

fn public_key(bytes: [u8; PUBLIC_KEY_LEN]) -> Result<IdentityPublic, MessageError> {
    IdentityPublic::from_bytes(bytes).map_err(|_| MessageError::Key)
}

fn verify(
    key: &IdentityPublic,
    signed: &[u8],
    signature: [u8; SIGNATURE_LEN],
) -> Result<(), MessageError> {
    let signature = Signature::from_bytes(signature);
    key.ed25519()
        .verify(signed, &signature)
        .map_err(|_| MessageError::Signature)
}
