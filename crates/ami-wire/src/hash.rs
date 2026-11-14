//! Packet hashes (spec §8): SHA-256 over the parts of a packet that relays
//! never change, so every node computes the same hash for it. That is the
//! destination and packet type bits of the flags byte, the destination, the
//! context and the payload; not hops, the transport ID, propagation, the
//! header type or the context flag (ADR 0004, inferred; the interop rig
//! confirms it).

use ami_crypto::{SHA256_LEN, sha256_parts};

use crate::Packet;

/// The low four bits of the flags byte: destination type and packet type.
const TYPE_BITS: u8 = 0b0000_1111;

/// The packet's hash, used for duplicate suppression and proofs.
#[must_use]
pub fn packet_hash(packet: &Packet<'_>) -> [u8; SHA256_LEN] {
    let type_bits = packet.flags.to_byte(false) & TYPE_BITS;
    sha256_parts(&[
        &[type_bits],
        packet.destination.as_bytes(),
        &[packet.context],
        packet.payload,
    ])
}
