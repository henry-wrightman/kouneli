//! Identity, name, destination and packet hashes (spec §5, §8, ADR 0004). The
//! hash inputs are ADR 0004's inferred ones, still to be observed.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{sha256, truncated_hash};
use kouneli_types::{Aspect, Destination, IdentityHash};
use kouneli_wire::{
    DestinationType, Flags, IdentityKeys, IdentityPublic, NAME_HASH_LEN, NameHash, Packet,
    PacketType, Propagation, destination_hash, packet_hash,
};

#[test]
fn identity_hash_is_the_truncated_hash_of_both_public_keys() {
    let keys = IdentityKeys::generate().unwrap();
    let public = keys.public();
    let bytes = public.to_bytes();
    assert_eq!(
        public.hash(),
        IdentityHash::from_bytes(truncated_hash(&bytes))
    );
    assert_eq!(IdentityPublic::from_bytes(bytes).unwrap(), public);
}

#[test]
fn identity_keys_are_the_x25519_key_then_the_ed25519_key() {
    let keys = IdentityKeys::generate().unwrap();
    let bytes = keys.public().to_bytes();
    assert_eq!(&bytes[..32], keys.x25519().public_key().as_bytes());
    assert_eq!(bytes[32..], keys.ed25519().public_key().to_bytes());
}

#[test]
fn a_weak_signing_key_is_not_an_identity() {
    let mut bytes = [0u8; 64];
    bytes[32] = 1; // Ed25519 identity point
    assert!(IdentityPublic::from_bytes(bytes).is_err());
}

#[test]
fn name_hash_is_the_first_ten_bytes_of_the_names_sha256() {
    let aspect = Aspect::new("ithrane.zone.ab12").unwrap();
    let full = sha256(b"ithrane.zone.ab12");
    assert_eq!(NAME_HASH_LEN, 10);
    assert_eq!(NameHash::of(&aspect).as_bytes(), &full[..10]);
}

#[test]
fn destination_hash_binds_the_name_to_the_identity() {
    let name = NameHash::of(&Aspect::new("app.thing").unwrap());
    let identity = IdentityHash::from_bytes([7; 16]);
    // Built by hand: the truncated hash of the name hash then the identity hash.
    let mut input = name.as_bytes().to_vec();
    input.extend_from_slice(&[7; 16]);
    assert_eq!(
        destination_hash(&name, &identity),
        Destination::from_bytes(truncated_hash(&input))
    );
    let other = IdentityHash::from_bytes([8; 16]);
    assert_ne!(
        destination_hash(&name, &identity),
        destination_hash(&name, &other)
    );
}

fn data(payload: &[u8]) -> Packet<'_> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([1; 16]),
        context: 4,
        payload,
    }
}

#[test]
fn packet_hash_covers_type_destination_context_and_payload() {
    let base = data(b"hello");
    // Built by hand: destination and packet type bits, destination, context,
    // payload.
    let mut input = vec![0b0000_0000];
    input.extend_from_slice(&[1; 16]);
    input.push(4);
    input.extend_from_slice(b"hello");
    assert_eq!(packet_hash(&base), sha256(&input));

    let mut other = base;
    other.payload = b"hellp";
    assert_ne!(packet_hash(&other), packet_hash(&base));
    let mut other = base;
    other.context = 5;
    assert_ne!(packet_hash(&other), packet_hash(&base));
    let mut other = base;
    other.destination = Destination::from_bytes([2; 16]);
    assert_ne!(packet_hash(&other), packet_hash(&base));
    let mut other = base;
    other.flags.packet_type = PacketType::Proof;
    assert_ne!(packet_hash(&other), packet_hash(&base));
    let mut other = base;
    other.flags.destination_type = DestinationType::Plain;
    assert_ne!(packet_hash(&other), packet_hash(&base));
}

#[test]
fn packet_hash_ignores_what_relays_change() {
    let base = data(b"hello");
    let mut relayed = base;
    relayed.hops = 9;
    relayed.transport_id = Some([6; 16]);
    relayed.flags.propagation = Propagation::Transport;
    relayed.flags.context_flag = true;
    assert_eq!(packet_hash(&relayed), packet_hash(&base));
}
