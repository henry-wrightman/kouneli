//! Signed delivery proofs (spec §10): the recipient signs the delivered
//! packet's hash with its identity key, so the sender can prove delivery.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_link::{DeliveryProof, LinkError, PROOF_LEN};
use ami_types::Destination;
use ami_wire::{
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
    use ami_crypto::CryptoError;
    assert_eq!(LinkError::from(CryptoError::Random), LinkError::Random);
    assert_eq!(
        LinkError::from(CryptoError::InvalidLength),
        LinkError::Internal
    );
    assert_eq!(LinkError::from(CryptoError::Decrypt), LinkError::Internal);
}

#[test]
fn a_proof_packet_goes_to_the_proven_packets_truncated_hash() {
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let hash = packet_hash(&delivered);
    let proof = DeliveryProof::for_packet(&recipient, &delivered);
    let bytes = proof.packet_bytes();
    let carried = Packet::parse(&bytes, ami_types::limits::MTU).unwrap();
    assert_eq!(carried.flags.packet_type, PacketType::Proof);
    assert_eq!(carried.flags.destination_type, DestinationType::Single);
    assert_eq!(carried.flags.propagation, Propagation::Broadcast);
    assert_eq!(
        (carried.hops, carried.context, carried.transport_id),
        (0, 0, None)
    );
    assert_eq!(carried.destination.as_bytes(), &hash[..16]);
    assert_eq!(carried.payload, proof.to_bytes());
    assert_eq!(proof.destination(), carried.destination);
    assert_eq!(DeliveryProof::from_packet(&carried), Ok(proof));
    // Relays change hops, and the proof still reads.
    let relayed = Packet { hops: 3, ..carried };
    assert_eq!(DeliveryProof::from_packet(&relayed), Ok(proof));
}

#[test]
fn anything_but_a_well_formed_proof_packet_is_refused() {
    let recipient = IdentityKeys::generate().unwrap();
    let proof = DeliveryProof::for_packet(&recipient, &packet(b"payment"));
    let bytes = proof.packet_bytes();
    let carried = Packet::parse(&bytes, ami_types::limits::MTU).unwrap();
    let mut data = carried.flags;
    data.packet_type = PacketType::Data;
    let mut to_link = carried.flags;
    to_link.destination_type = DestinationType::Link;
    let short = &carried.payload[..95];
    let wrong = [
        Packet {
            flags: data,
            ..carried
        },
        Packet {
            flags: to_link,
            ..carried
        },
        Packet {
            transport_id: Some([1; 16]),
            ..carried
        },
        Packet {
            context: 1,
            ..carried
        },
        Packet {
            destination: Destination::from_bytes([9; 16]),
            ..carried
        },
        Packet {
            payload: short,
            ..carried
        },
    ];
    for (n, packet) in wrong.iter().enumerate() {
        assert_eq!(
            DeliveryProof::from_packet(packet),
            Err(LinkError::Malformed),
            "case {n}"
        );
    }
}
