//! Signed delivery proofs (spec §10): the recipient signs the delivered
//! packet's hash with its identity key, so the sender can prove delivery.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_link::{DeliveryProof, LinkError, PROOF_LEN};
use kouneli_types::Destination;
use kouneli_wire::{
    DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation, packet_hash,
};

fn packet(payload: &[u8]) -> Packet<'_> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([3; 16]),
        context: 0,
        payload,
    }
}

#[test]
fn a_proof_verifies_under_the_recipients_identity() {
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let hash = packet_hash(&delivered);
    let proof = DeliveryProof::for_packet(&recipient, &delivered);
    assert_eq!(proof.verify(&recipient.public(), &hash), Ok(()));
    assert_eq!(proof.packet_hash(), hash);
}

#[test]
fn a_proof_is_the_packet_hash_then_the_signature_over_it() {
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let hash = packet_hash(&delivered);
    let bytes = DeliveryProof::for_packet(&recipient, &delivered).to_bytes();
    assert_eq!(PROOF_LEN, 96);
    assert_eq!(bytes[..32], hash);
    assert_eq!(bytes[32..], recipient.ed25519().sign(&hash).to_bytes());
}

#[test]
fn a_proof_for_another_packet_or_signer_is_rejected() {
    let recipient = IdentityKeys::generate().unwrap();
    let proof = DeliveryProof::for_packet(&recipient, &packet(b"one"));
    let hash = packet_hash(&packet(b"one"));
    let other_hash = packet_hash(&packet(b"two"));
    assert_eq!(
        proof.verify(&recipient.public(), &other_hash),
        Err(LinkError::BadProof)
    );
    let other = IdentityKeys::generate().unwrap();
    assert_eq!(
        proof.verify(&other.public(), &hash),
        Err(LinkError::BadProof)
    );
}

#[test]
fn a_changed_proof_bit_is_rejected() {
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let hash = packet_hash(&delivered);
    let bytes = DeliveryProof::for_packet(&recipient, &delivered).to_bytes();
    for i in 0..PROOF_LEN {
        for bit in 0..8 {
            let mut changed = bytes;
            changed[i] ^= 1 << bit;
            let proof = DeliveryProof::parse(&changed).unwrap();
            assert_eq!(
                proof.verify(&recipient.public(), &hash),
                Err(LinkError::BadProof),
                "byte {i} bit {bit}"
            );
        }
    }
}

#[test]
fn proofs_parse_only_at_their_exact_length() {
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let bytes = DeliveryProof::for_packet(&recipient, &delivered).to_bytes();
    let parsed = DeliveryProof::parse(&bytes).unwrap();
    assert_eq!(
        parsed.verify(&recipient.public(), &packet_hash(&delivered)),
        Ok(())
    );
    let mut longer = bytes.to_vec();
    longer.push(0);
    assert_eq!(
        DeliveryProof::parse(&longer).err(),
        Some(LinkError::Malformed)
    );
    assert_eq!(
        DeliveryProof::parse(&bytes[..95]).err(),
        Some(LinkError::Malformed)
    );
    assert_eq!(DeliveryProof::parse(&[]).err(), Some(LinkError::Malformed));
}

#[test]
fn errors_have_distinct_messages() {
    let errors = [
        (LinkError::TooLarge { max: 383 }, "383"),
        (LinkError::Decrypt, "decrypt"),
        (LinkError::Malformed, "malformed"),
        (LinkError::BadProof, "proof"),
        (LinkError::Random, "random"),
        (LinkError::InvalidKey, "key is invalid"),
        (LinkError::Internal, "internal"),
        (LinkError::NotEstablished, "not established"),
        (LinkError::WindowFull, "window is full"),
        (LinkError::Exhausted, "sequence numbers"),
        (LinkError::Unacknowledged, "unacknowledged"),
        (LinkError::NoLink, "no such link"),
        (LinkError::TableFull, "table is full"),
    ];
    for (error, text) in errors {
        assert!(error.to_string().contains(text), "{error:?}");
    }
}

#[test]
fn crypto_errors_map_to_link_errors() {
    use kouneli_crypto::CryptoError;
    assert_eq!(LinkError::from(CryptoError::Random), LinkError::Random);
    assert_eq!(
        LinkError::from(CryptoError::InvalidLength),
        LinkError::Internal
    );
    assert_eq!(LinkError::from(CryptoError::Decrypt), LinkError::Internal);
}
