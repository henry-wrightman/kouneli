//! Signed delivery proofs (spec §10): the recipient signs the delivered
//! packet's hash with its identity key, so the sender can prove delivery.
//!
//! Layout, *observe*: the 32-byte packet hash, then the 64-byte Ed25519
//! signature over it. On the wire (D47, *observe*) a proof goes in a proof
//! packet to a single destination that is the proven packet's hash cut to
//! 16 bytes, with no transport ID and context 0. The reference may send
//! implicit proofs, the signature alone; the interop rig will tell.

use ami_crypto::{Ed25519Public, Ed25519Secret, SHA256_LEN, SIGNATURE_LEN, Signature};
use ami_types::limits::MTU;
use ami_types::{Destination, TRUNCATED_HASH_LEN};
use ami_wire::{
    DestinationType, Flags, IdentityKeys, IdentityPublic, Packet, PacketType, Propagation,
    packet_hash,
};

use crate::LinkError;

/// Length of a proof on the wire.
pub const PROOF_LEN: usize = SHA256_LEN + SIGNATURE_LEN;

/// Proof that the holder of an identity received a packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryProof {
    packet_hash: [u8; SHA256_LEN],
    signature: Signature,
}

impl DeliveryProof {
    /// Proves that `keys`' holder received `packet`. It signs the packet's
    /// hash, computed here, so the identity key never signs arbitrary 32
    /// bytes on request.
    #[must_use]
    pub fn for_packet(keys: &IdentityKeys, packet: &Packet<'_>) -> Self {
        Self::signed_with(keys.ed25519(), packet)
    }

    /// Proves receipt of `packet` with a link signing key (D24).
    pub(crate) fn signed_with(signer: &Ed25519Secret, packet: &Packet<'_>) -> Self {
        let hash = packet_hash(packet);
        Self {
            packet_hash: hash,
            signature: signer.sign(&hash),
        }
    }

    /// Parses a proof. Nothing is trusted until [`DeliveryProof::verify`].
    ///
    /// # Errors
    ///
    /// [`LinkError::Malformed`] unless `bytes` is exactly [`PROOF_LEN`] long.
    pub fn parse(bytes: &[u8]) -> Result<Self, LinkError> {
        let (packet_hash, signature) = bytes
            .split_first_chunk::<SHA256_LEN>()
            .ok_or(LinkError::Malformed)?;
        let signature: [u8; SIGNATURE_LEN] =
            signature.try_into().map_err(|_| LinkError::Malformed)?;
        Ok(Self {
            packet_hash: *packet_hash,
            signature: Signature::from_bytes(signature),
        })
    }

    /// Reads a proof from a proof packet (D47). The packet's destination
    /// must be the hash the proof claims, cut to 16 bytes. Nothing is
    /// trusted until [`DeliveryProof::verify`].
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
        let proof = Self::parse(packet.payload)?;
        if packet.destination != proof.destination() {
            return Err(LinkError::Malformed);
        }
        Ok(proof)
    }

    /// The proof packet that carries this proof back to the sender (D47).
    #[must_use]
    pub fn packet_bytes(&self) -> Vec<u8> {
        let payload = self.to_bytes();
        let packet = Packet {
            flags: Flags {
                context_flag: false,
                propagation: Propagation::Broadcast,
                destination_type: DestinationType::Single,
                packet_type: PacketType::Proof,
            },
            hops: 0,
            transport_id: None,
            destination: self.destination(),
            context: 0,
            payload: &payload,
        };
        // 96 bytes of payload, far within the MTU.
        packet.encode(MTU).unwrap_or_default()
    }

    /// Where a proof is sent: the proven packet's hash cut to 16 bytes.
    #[must_use]
    pub fn destination(&self) -> Destination {
        let mut bytes = [0; TRUNCATED_HASH_LEN];
        for (to, from) in bytes.iter_mut().zip(self.packet_hash) {
            *to = from;
        }
        Destination::from_bytes(bytes)
    }

    /// The proof's wire bytes: the packet hash, then the signature.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; PROOF_LEN] {
        let mut out = [0u8; PROOF_LEN];
        let parts = self
            .packet_hash
            .into_iter()
            .chain(self.signature.to_bytes());
        for (dst, src) in out.iter_mut().zip(parts) {
            *dst = src;
        }
        out
    }

    /// The packet hash the proof claims.
    #[must_use]
    pub const fn packet_hash(&self) -> [u8; SHA256_LEN] {
        self.packet_hash
    }

    /// Checks that `signer` signed this proof for `expected_hash`.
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
        self.verify_key(signer.ed25519(), expected_hash)
    }

    /// Checks that the holder of `key`, such as a link's signing key, signed
    /// this proof for `expected_hash`.
    ///
    /// # Errors
    ///
    /// [`LinkError::BadProof`] for another packet or key, or a bad signature.
    pub fn verify_key(
        &self,
        key: &Ed25519Public,
        expected_hash: &[u8; SHA256_LEN],
    ) -> Result<(), LinkError> {
        if self.packet_hash != *expected_hash {
            return Err(LinkError::BadProof);
        }
        key.verify(&self.packet_hash, &self.signature)
            .map_err(|_| LinkError::BadProof)
    }
}
