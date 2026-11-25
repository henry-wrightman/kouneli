//! Parsing and checking arbitrary delivery proofs and proof packets
//! (invariant WIRE-1, decision register D47, D52): never panics, only
//! exactly sized input parses, implicit or explicit in a packet, and a proof
//! read from a packet encodes back the same.

#![no_main]

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_link::{DeliveryProof, PROOF_LEN, ProofPacket};
use kouneli_types::limits::MTU;
use kouneli_wire::{IdentityKeys, Packet};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // As a whole packet: a proof read from one goes back out the same.
    if let Ok(packet) = Packet::parse(data, MTU)
        && let Ok(proof) = ProofPacket::from_packet(&packet)
    {
        assert!(packet.payload.len() == 64 || packet.payload.len() == PROOF_LEN);
        // Checking never panics, whether or not the hash fits the address.
        let signer = IdentityKeys::from_secrets(
            X25519Secret::from_bytes([1; 32]),
            Ed25519Secret::from_bytes(&[2; 32]),
        );
        let mut addressed = [0; 32];
        for (to, from) in addressed.iter_mut().zip(packet.destination.as_bytes()) {
            *to = *from;
        }
        let _ = proof.verify(&signer.public(), &addressed);
        let _ = proof.verify(&signer.public(), &[0; 32]);
        let again = proof.packet_bytes();
        let reread = Packet::parse(&again, MTU)
            .ok()
            .and_then(|packet| ProofPacket::from_packet(&packet).ok());
        assert_eq!(reread, Some(proof));
    }
    let Ok(proof) = DeliveryProof::parse(data) else {
        return;
    };
    assert_eq!(data.len(), PROOF_LEN);
    let signer = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    );
    let _ = proof.verify(&signer.public(), &proof.packet_hash());
});
