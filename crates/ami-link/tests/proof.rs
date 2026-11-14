//! Signed delivery proofs (spec §10): the recipient signs the packet hash with
//! its identity key, so the sender can prove delivery.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_link::{DeliveryProof, LinkError, PROOF_LEN};
use ami_wire::IdentityKeys;

const HASH: [u8; 32] = [7; 32];

#[test]
fn a_proof_verifies_under_the_recipients_identity() {
    let recipient = IdentityKeys::generate().unwrap();
    let proof = DeliveryProof::sign(&recipient, &HASH);
    assert_eq!(proof.verify(&recipient.public(), &HASH), Ok(()));
    assert_eq!(proof.packet_hash(), HASH);
}

#[test]
fn a_proof_is_the_packet_hash_then_the_signature() {
    let recipient = IdentityKeys::generate().unwrap();
    let bytes = DeliveryProof::sign(&recipient, &HASH).to_bytes();
    assert_eq!(PROOF_LEN, 96);
    assert_eq!(bytes.len(), PROOF_LEN);
    assert_eq!(bytes[..32], HASH);
    let signature = recipient.ed25519().sign(&HASH).to_bytes();
    assert_eq!(bytes[32..], signature);
}

#[test]
fn a_proof_for_another_packet_or_signer_is_rejected() {
    let recipient = IdentityKeys::generate().unwrap();
    let proof = DeliveryProof::sign(&recipient, &HASH);
    assert_eq!(
        proof.verify(&recipient.public(), &[8; 32]),
        Err(LinkError::BadProof)
    );
    let other = IdentityKeys::generate().unwrap();
    assert_eq!(
        proof.verify(&other.public(), &HASH),
        Err(LinkError::BadProof)
    );
}

#[test]
fn a_changed_proof_byte_is_rejected() {
    let recipient = IdentityKeys::generate().unwrap();
    let bytes = DeliveryProof::sign(&recipient, &HASH).to_bytes();
    for i in 0..PROOF_LEN {
        let mut changed = bytes;
        changed[i] ^= 1;
        let proof = DeliveryProof::parse(&changed).unwrap();
        assert_eq!(
            proof.verify(&recipient.public(), &HASH),
            Err(LinkError::BadProof),
            "{i}"
        );
    }
}

#[test]
fn proofs_parse_only_at_their_exact_length() {
    let recipient = IdentityKeys::generate().unwrap();
    let bytes = DeliveryProof::sign(&recipient, &HASH).to_bytes();
    let parsed = DeliveryProof::parse(&bytes).unwrap();
    assert_eq!(parsed.verify(&recipient.public(), &HASH), Ok(()));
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
    ];
    for (error, text) in errors {
        assert!(error.to_string().contains(text), "{error:?}");
    }
}
