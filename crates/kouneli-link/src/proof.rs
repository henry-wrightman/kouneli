//! Signed delivery proofs (spec §10): the recipient signs the delivered
//! packet's hash with its identity key, so the sender can prove delivery.
//!
//! Layout: the 32-byte packet hash, then the 64-byte Ed25519 signature over
//! it. Links acknowledge with these (D24), as the reference does. Single
//! packets are proven in proof packets, implicitly: see [`crate::ProofPacket`]
//! (D47, D52).

use kouneli_crypto::{Ed25519Public, Ed25519Secret, SHA256_LEN, SIGNATURE_LEN, Signature};
use kouneli_wire::{IdentityKeys, IdentityPublic, Packet, packet_hash};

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

    /// The signature over the packet hash.
    pub(crate) const fn signature(&self) -> Signature {
        self.signature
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
