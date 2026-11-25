//! Announces (spec §8). `kouneli-wire` checks the destination binding first, then
//! the signing key, then the signature, and only then hands out a
//! [`VerifiedAnnounce`], the one type routing accepts (invariant ROUTE-1).
//!
//! Payload layout: public keys (64), name hash (10), random hash (10), a
//! ratchet key (32) when the context flag is set, the signature (64), then
//! app data. The random hash is 5 random bytes, then the emission time
//! ([`crate::emission_time`]). The signature covers the destination and every
//! payload field except itself, in that order. The interop rig confirmed the
//! layout without a ratchet; the reference takes Kouneli's announces and Kouneli
//! takes the reference's (ADR 0004). Hops, the transport ID and the context
//! byte are not signed.
//!
//! **Known weakness (decision register D19).** The context flag isn't signed,
//! and the signed bytes are the same whether 32 bytes count as a ratchet or as
//! the start of the app data. So one signature verifies two readings: an
//! attacker can strip a ratchet (its bytes then lead the app data) or promote
//! the first 32 bytes of app data to a ratchet. Kouneli doesn't encrypt to ratchets
//! yet, and applications must not rely on where app data starts.

use core::fmt;

use kouneli_crypto::{SIGNATURE_LEN, Signature, truncated_hash};
use kouneli_types::{Destination, IdentityHash};

use crate::identity::PUBLIC_KEY_LEN;
use crate::{
    DestinationType, Flags, IdentityKeys, IdentityPublic, MAX_PAYLOAD, NAME_HASH_LEN, NameHash,
    Packet, PacketType, Propagation, TransportId, destination_hash,
};

/// Length of an announce's random hash.
pub const RANDOM_HASH_LEN: usize = 10;
/// Length of a ratchet key.
pub const RATCHET_LEN: usize = 32;
/// Shortest announce payload: keys, name hash, random hash and signature.
pub const ANNOUNCE_MIN_LEN: usize =
    PUBLIC_KEY_LEN + NAME_HASH_LEN + RANDOM_HASH_LEN + SIGNATURE_LEN;

/// An announce's fields, parsed but not yet trusted.
#[derive(Clone, Copy, Debug)]
pub struct Announce<'a> {
    destination: Destination,
    hops: u8,
    transport_id: Option<TransportId>,
    context: u8,
    public_key: &'a [u8; PUBLIC_KEY_LEN],
    name_hash: &'a [u8; NAME_HASH_LEN],
    random_hash: &'a [u8; RANDOM_HASH_LEN],
    ratchet: Option<&'a [u8; RATCHET_LEN]>,
    signature: &'a [u8; SIGNATURE_LEN],
    app_data: &'a [u8],
    payload: &'a [u8],
}

/// An announce that passed destination binding and signature verification.
/// Only [`Announce::verify`] makes one.
#[derive(Clone, Copy, Debug)]
pub struct VerifiedAnnounce<'a> {
    fields: Announce<'a>,
    identity: IdentityPublic,
    identity_hash: IdentityHash,
}

/// One of the node's own announces, signed and ready to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedAnnounce {
    destination: Destination,
    context_flag: bool,
    payload: Vec<u8>,
}

/// Why an announce was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnnounceError {
    /// The packet isn't an announce.
    NotAnnounce,
    /// The packet's flags don't fit an announce: it must go to a single
    /// destination, with a transport ID exactly when propagation is transport.
    InvalidPacket,
    /// The payload ends before the fields do.
    Truncated,
    /// The announce wouldn't fit in a packet.
    TooLarge,
    /// The destination isn't the one the keys and name hash give.
    DestinationMismatch,
    /// The signing key isn't a valid, canonical point of large order.
    InvalidKey,
    /// The signature doesn't verify.
    BadSignature,
}

impl<'a> Announce<'a> {
    /// Splits an announce packet's payload into its fields. Nothing is
    /// trusted until [`Announce::verify`] succeeds.
    ///
    /// # Errors
    ///
    /// [`AnnounceError::NotAnnounce`], [`AnnounceError::InvalidPacket`] or
    /// [`AnnounceError::Truncated`].
    pub fn parse(packet: &Packet<'a>) -> Result<Self, AnnounceError> {
        if packet.flags.packet_type != PacketType::Announce {
            return Err(AnnounceError::NotAnnounce);
        }
        // Checked here too: a `Packet` can be built by hand, not only parsed.
        if packet.flags.destination_type != DestinationType::Single
            || !packet.flags.is_valid_with(packet.transport_id.is_some())
        {
            return Err(AnnounceError::InvalidPacket);
        }
        let short = AnnounceError::Truncated;
        let (public_key, rest) = packet.payload.split_first_chunk().ok_or(short)?;
        let (name_hash, rest) = rest.split_first_chunk().ok_or(short)?;
        let (random_hash, rest) = rest.split_first_chunk().ok_or(short)?;
        let (ratchet, rest) = if packet.flags.context_flag {
            let (ratchet, rest) = rest.split_first_chunk().ok_or(short)?;
            (Some(ratchet), rest)
        } else {
            (None, rest)
        };
        let (signature, app_data) = rest.split_first_chunk().ok_or(short)?;
        Ok(Self {
            destination: packet.destination,
            hops: packet.hops,
            transport_id: packet.transport_id,
            context: packet.context,
            public_key,
            name_hash,
            random_hash,
            ratchet,
            signature,
            app_data,
            payload: packet.payload,
        })
    }

    /// Checks the destination binding, then the signing key, then the
    /// signature (spec §8: the cheaper check first).
    ///
    /// # Errors
    ///
    /// [`AnnounceError::DestinationMismatch`], [`AnnounceError::InvalidKey`]
    /// or [`AnnounceError::BadSignature`].
    pub fn verify(&self) -> Result<VerifiedAnnounce<'a>, AnnounceError> {
        let identity_hash = IdentityHash::from_bytes(truncated_hash(self.public_key));
        let name = NameHash::from_bytes(*self.name_hash);
        if destination_hash(&name, &identity_hash) != self.destination {
            return Err(AnnounceError::DestinationMismatch);
        }
        let identity =
            IdentityPublic::from_bytes(*self.public_key).map_err(|_| AnnounceError::InvalidKey)?;
        let message = signed_data(
            &self.destination,
            self.public_key,
            &[self.name_hash, self.random_hash],
            self.ratchet,
            self.app_data,
        );
        identity
            .ed25519()
            .verify(&message, &Signature::from_bytes(*self.signature))
            .map_err(|_| AnnounceError::BadSignature)?;
        Ok(VerifiedAnnounce {
            fields: *self,
            identity,
            identity_hash,
        })
    }
}

impl<'a> VerifiedAnnounce<'a> {
    /// The announced destination.
    #[must_use]
    pub const fn destination(&self) -> Destination {
        self.fields.destination
    }

    /// The identity's public keys.
    #[must_use]
    pub const fn identity(&self) -> IdentityPublic {
        self.identity
    }

    /// The identity's hash.
    #[must_use]
    pub const fn identity_hash(&self) -> IdentityHash {
        self.identity_hash
    }

    /// The name hash.
    #[must_use]
    pub const fn name_hash(&self) -> NameHash {
        NameHash::from_bytes(*self.fields.name_hash)
    }

    /// The random hash, which makes each announce unique.
    #[must_use]
    pub const fn random_hash(&self) -> [u8; RANDOM_HASH_LEN] {
        *self.fields.random_hash
    }

    /// When the announce was made: the end of its random hash (spec §8).
    #[must_use]
    pub fn emission_time(&self) -> u64 {
        crate::emission::emission_time(self.fields.random_hash)
    }

    /// The ratchet key, if the announce carries one.
    #[must_use]
    pub fn ratchet(&self) -> Option<[u8; RATCHET_LEN]> {
        self.fields.ratchet.copied()
    }

    /// The application's data. Its start isn't authenticated: see the known
    /// weakness in the module docs.
    #[must_use]
    pub const fn app_data(&self) -> &[u8] {
        self.fields.app_data
    }

    /// Hops travelled. Not signed.
    #[must_use]
    pub const fn hops(&self) -> u8 {
        self.fields.hops
    }

    /// The transport node it came through, if any. Not signed.
    #[must_use]
    pub const fn transport_id(&self) -> Option<TransportId> {
        self.fields.transport_id
    }

    /// The packet's context byte. Not signed, so it can differ between copies
    /// of one announce; deduplicate on destination and random hash instead.
    #[must_use]
    pub const fn context(&self) -> u8 {
        self.fields.context
    }

    /// The same announce as relayed by the transport node `transport_id`: one
    /// more hop, that node's ID and transport propagation. The payload and
    /// context byte are unchanged, so the copy verifies as the original did.
    /// `None` once the hop count can't grow.
    #[must_use]
    pub fn relay(&self, transport_id: TransportId) -> Option<Packet<'a>> {
        let hops = self.fields.hops.checked_add(1)?;
        Some(Packet {
            flags: Flags {
                context_flag: self.fields.ratchet.is_some(),
                propagation: Propagation::Transport,
                destination_type: DestinationType::Single,
                packet_type: PacketType::Announce,
            },
            hops,
            transport_id: Some(transport_id),
            destination: self.fields.destination,
            context: self.fields.context,
            payload: self.fields.payload,
        })
    }
}

/// Signs an announce for `keys` under `name`. `random_hash` must be fresh for
/// every announce; the caller supplies it because `kouneli-wire` reads no clock.
///
/// # Errors
///
/// [`AnnounceError::TooLarge`] if the payload wouldn't fit in a packet.
pub fn sign_announce(
    keys: &IdentityKeys,
    name: &NameHash,
    random_hash: &[u8; RANDOM_HASH_LEN],
    ratchet: Option<&[u8; RATCHET_LEN]>,
    app_data: &[u8],
) -> Result<SignedAnnounce, AnnounceError> {
    let public = keys.public();
    let public_key = public.to_bytes();
    let destination = destination_hash(name, &public.hash());
    let ratchet_len = ratchet.map_or(0, |r| r.len());
    let len = ANNOUNCE_MIN_LEN
        .saturating_add(ratchet_len)
        .saturating_add(app_data.len());
    if len > MAX_PAYLOAD {
        return Err(AnnounceError::TooLarge);
    }
    let fields = [name.as_bytes().as_slice(), random_hash.as_slice()];
    let message = signed_data(&destination, &public_key, &fields, ratchet, app_data);
    let signature = keys.ed25519().sign(&message).to_bytes();
    let mut payload = Vec::with_capacity(len);
    payload.extend_from_slice(&public_key);
    payload.extend_from_slice(name.as_bytes());
    payload.extend_from_slice(random_hash);
    if let Some(ratchet) = ratchet {
        payload.extend_from_slice(ratchet);
    }
    payload.extend_from_slice(&signature);
    payload.extend_from_slice(app_data);
    Ok(SignedAnnounce {
        destination,
        context_flag: ratchet.is_some(),
        payload,
    })
}

impl SignedAnnounce {
    /// The announced destination.
    #[must_use]
    pub const fn destination(&self) -> Destination {
        self.destination
    }

    /// The packet to broadcast: header type 1, no hops yet.
    #[must_use]
    pub fn packet(&self) -> Packet<'_> {
        Packet {
            flags: Flags {
                context_flag: self.context_flag,
                propagation: Propagation::Broadcast,
                destination_type: DestinationType::Single,
                packet_type: PacketType::Announce,
            },
            hops: 0,
            transport_id: None,
            destination: self.destination,
            context: 0,
            payload: &self.payload,
        }
    }
}

/// What an announce signature covers: the destination, the keys, the other
/// fixed fields, the ratchet if any, then the app data.
fn signed_data(
    destination: &Destination,
    public_key: &[u8; PUBLIC_KEY_LEN],
    fixed: &[&[u8]; 2],
    ratchet: Option<&[u8; RATCHET_LEN]>,
    app_data: &[u8],
) -> Vec<u8> {
    let mut message = Vec::with_capacity(MAX_PAYLOAD);
    message.extend_from_slice(destination.as_bytes());
    message.extend_from_slice(public_key);
    for field in fixed {
        message.extend_from_slice(field);
    }
    if let Some(ratchet) = ratchet {
        message.extend_from_slice(ratchet);
    }
    message.extend_from_slice(app_data);
    message
}

impl fmt::Display for AnnounceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAnnounce => "packet is not an announce",
            Self::InvalidPacket => "packet flags don't fit an announce",
            Self::Truncated => "announce is too short",
            Self::TooLarge => "announce is too large for a packet",
            Self::DestinationMismatch => "announce destination doesn't match its keys and name",
            Self::InvalidKey => "announce public key is invalid",
            Self::BadSignature => "announce signature doesn't verify",
        })
    }
}

impl std::error::Error for AnnounceError {}
