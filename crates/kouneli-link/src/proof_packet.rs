//! Delivery proofs as proof packets carry them (spec §10, decision register
//! D47, D52). A proof packet goes to a single destination that is the
//! proven packet's hash cut to 16 bytes, with no transport ID and context
//! 0. Its payload is implicit, the recipient's 64-byte signature over the
//! packet's hash alone, as the reference sends it and Kouneli now does, or
//! explicit, the 32-byte hash and then the signature (D22).

use kouneli_crypto::{SHA256_LEN, SIGNATURE_LEN, Signature};
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, TRUNCATED_HASH_LEN};
use kouneli_wire::{
    DestinationType, Flags, IdentityKeys, IdentityPublic, Packet, PacketType, Propagation,
    packet_hash,
};

use crate::{DeliveryProof, LinkError, PROOF_LEN};

/// A delivery proof read from, or to send in, a proof packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofPacket {
    destination: Destination,
    /// The hash an explicit proof claims; an implicit one claims none.
    claimed: Option<[u8; SHA256_LEN]>,
    signature: Signature,
}

/// The first 16 bytes of `hash`: where a proof of it is sent.
fn truncated(hash: &[u8; SHA256_LEN]) -> Destination {
    let mut bytes = [0; TRUNCATED_HASH_LEN];
    for (to, from) in bytes.iter_mut().zip(hash) {
        *to = *from;
    }
    Destination::from_bytes(bytes)
}

impl ProofPacket {
    /// An implicit proof that `keys`' holder received `packet`: the
    /// signature over its hash, computed here, so the identity key never
    /// signs arbitrary 32 bytes on request (D22).
    #[must_use]
    pub fn implicit(keys: &IdentityKeys, packet: &Packet<'_>) -> Self {
        let hash = packet_hash(packet);
        Self {
            destination: truncated(&hash),
            claimed: None,
            signature: keys.ed25519().sign(&hash),
        }
    }

    /// `proof` sent explicitly, with the hash it claims.
    #[must_use]
    pub fn explicit(proof: &DeliveryProof) -> Self {
        let hash = proof.packet_hash();
        Self {
            destination: truncated(&hash),
            claimed: Some(hash),
            signature: proof.signature(),
        }
    }

    /// Reads a proof packet. Its payload must be 64 bytes, or 96 with a
    /// hash whose start is the packet's destination. Nothing is trusted
    /// until [`ProofPacket::verify`].
    ///
    /// # Errors
    ///
    /// [`LinkError::Malformed`] for any other packet.
    pub fn from_packet(packet: &Packet<'_>) -> Result<Self, LinkError> {
        let shaped = packet.flags.packet_type == PacketType::Proof
            && packet.flags.destination_type == DestinationType::Single
            && packet.transport_id.is_none()
            && packet.context == 0;
        if !shaped {
            return Err(LinkError::Malformed);
        }
        let (claimed, signature) = match packet.payload.len() {
            SIGNATURE_LEN => (None, packet.payload),
            PROOF_LEN => {
                let (hash, signature) = packet
                    .payload
                    .split_first_chunk::<SHA256_LEN>()
                    .ok_or(LinkError::Malformed)?;
                if truncated(hash) != packet.destination {
                    return Err(LinkError::Malformed);
                }
                (Some(*hash), signature)
            }
            _ => return Err(LinkError::Malformed),
        };
        let signature: [u8; SIGNATURE_LEN] =
            signature.try_into().map_err(|_| LinkError::Malformed)?;
        Ok(Self {
            destination: packet.destination,
            claimed,
            signature: Signature::from_bytes(signature),
        })
    }

    /// The proof packet's bytes: implicit or explicit, as it was made.
    #[must_use]
    pub fn packet_bytes(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(PROOF_LEN);
        if let Some(hash) = self.claimed {
            payload.extend_from_slice(&hash);
        }
        payload.extend_from_slice(&self.signature.to_bytes());
        let packet = Packet {
            flags: Flags {
                context_flag: false,
                propagation: Propagation::Broadcast,
                destination_type: DestinationType::Single,
                packet_type: PacketType::Proof,
            },
            hops: 0,
            transport_id: None,
            destination: self.destination,
            context: 0,
            payload: &payload,
        };
        // At most 96 bytes of payload, far within the MTU.
        packet.encode(MTU).unwrap_or_default()
    }

    /// Where the proof is addressed: the proven packet's hash cut to 16
    /// bytes, which is how a sender or relay finds what it awaits.
    #[must_use]
    pub const fn destination(&self) -> Destination {
        self.destination
    }

    /// Whether this is an explicit proof of a hash other than
    /// `expected`: forged, which needs no signature check to tell (D48).
    #[must_use]
    pub fn claims_other_than(&self, expected: &[u8; SHA256_LEN]) -> bool {
        self.claimed.is_some_and(|claimed| claimed != *expected)
    }

    /// Checks that `signer` signed this proof for `expected_hash`, the full
    /// hash the sender or relay awaits under this proof's destination.
    ///
    /// # Errors
    ///
    /// [`LinkError::BadProof`] for another packet or signer, or a bad
    /// signature.
    pub fn verify(
        &self,
        signer: &IdentityPublic,
        expected_hash: &[u8; SHA256_LEN],
    ) -> Result<(), LinkError> {
        if truncated(expected_hash) != self.destination || self.claims_other_than(expected_hash) {
            return Err(LinkError::BadProof);
        }
        signer
            .ed25519()
            .verify(expected_hash, &self.signature)
            .map_err(|_| LinkError::BadProof)
    }
}
