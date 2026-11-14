//! Announces (spec §8): destination binding first, then the signature. Only a
//! successful verify produces a `VerifiedAnnounce`, the type routing takes
//! (the wire half of invariant ROUTE-1). The field layout is ADR 0004's
//! inferred one, still to be observed.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_crypto::truncated_hash;
use ami_types::{Aspect, Destination, IdentityHash, limits::MTU};
use ami_wire::{
    ANNOUNCE_MIN_LEN, Announce, AnnounceError, DestinationType, Flags, IdentityKeys, NameHash,
    Packet, PacketType, Propagation, RATCHET_LEN, destination_hash, sign_announce,
};

const RANDOM: [u8; 10] = [9; 10];

fn keys() -> IdentityKeys {
    IdentityKeys::generate().unwrap()
}

fn name() -> NameHash {
    NameHash::of(&Aspect::new("kizuna.zone.ab12").unwrap())
}

fn announce_flags(context_flag: bool) -> Flags {
    Flags {
        context_flag,
        propagation: Propagation::Broadcast,
        destination_type: DestinationType::Single,
        packet_type: PacketType::Announce,
    }
}

fn packet(destination: Destination, context_flag: bool, payload: &[u8]) -> Packet<'_> {
    Packet {
        flags: announce_flags(context_flag),
        hops: 0,
        transport_id: None,
        destination,
        context: 0,
        payload,
    }
}

/// Signs an announce and returns its wire bytes.
fn signed_bytes(keys: &IdentityKeys, ratchet: Option<[u8; 32]>, app_data: &[u8]) -> Vec<u8> {
    let signed = sign_announce(keys, &name(), &RANDOM, ratchet.as_ref(), app_data).unwrap();
    signed.packet().encode(MTU).unwrap()
}

/// Parses wire bytes and verifies the announce in them.
fn verify(bytes: &[u8]) -> Result<ami_wire::VerifiedAnnounce<'_>, AnnounceError> {
    let parsed = Packet::parse(bytes, MTU).unwrap();
    Announce::parse(&parsed)?.verify()
}

#[test]
fn a_minimal_announce_is_167_bytes() {
    assert_eq!(ANNOUNCE_MIN_LEN, 148);
    assert_eq!(signed_bytes(&keys(), None, b"").len(), 167);
}

#[test]
fn route_1_a_valid_announce_is_accepted() {
    let keys = keys();
    let bytes = signed_bytes(&keys, None, b"app data");
    let announce = verify(&bytes).unwrap();
    let identity: IdentityHash = keys.public().hash();
    assert_eq!(announce.identity_hash(), identity);
    assert_eq!(announce.identity(), keys.public());
    assert_eq!(announce.name_hash(), name());
    assert_eq!(announce.destination(), destination_hash(&name(), &identity));
    assert_eq!(announce.random_hash(), RANDOM);
    assert_eq!(announce.ratchet(), None);
    assert_eq!(announce.app_data(), b"app data");
    assert_eq!(announce.hops(), 0);
}

#[test]
fn route_1_a_valid_announce_with_a_ratchet_is_accepted() {
    let keys = keys();
    let bytes = signed_bytes(&keys, Some([5; RATCHET_LEN]), b"");
    let announce = verify(&bytes).unwrap();
    assert_eq!(announce.ratchet(), Some([5; RATCHET_LEN]));
    assert!(announce.app_data().is_empty());
}

#[test]
fn route_1_an_announce_for_another_destination_is_rejected() {
    let mut bytes = signed_bytes(&keys(), None, b"");
    bytes[2] ^= 1; // first byte of the destination
    assert_eq!(
        verify(&bytes).err(),
        Some(AnnounceError::DestinationMismatch)
    );
}

#[test]
fn route_1_changing_any_signed_field_is_rejected() {
    let keys = keys();
    let clean = signed_bytes(&keys, Some([5; RATCHET_LEN]), b"app");
    let header = 19;
    // Payload offsets: public key 0..64, name hash 64..74, random 74..84,
    // ratchet 84..116, signature 116..180, app data 180..
    let cases = [
        (0, AnnounceError::DestinationMismatch, "encryption key"),
        (40, AnnounceError::DestinationMismatch, "signing key"),
        (64, AnnounceError::DestinationMismatch, "name hash"),
        (74, AnnounceError::BadSignature, "random hash"),
        (84, AnnounceError::BadSignature, "ratchet"),
        (116, AnnounceError::BadSignature, "signature"),
        (180, AnnounceError::BadSignature, "app data"),
    ];
    for (offset, expected, field) in cases {
        let mut bytes = clean.clone();
        bytes[header + offset] ^= 1;
        assert_eq!(verify(&bytes).err(), Some(expected), "{field}");
    }
}

#[test]
fn route_1_hops_and_transport_id_are_not_signed() {
    let keys = keys();
    let signed = sign_announce(&keys, &name(), &RANDOM, None, b"").unwrap();
    let mut relayed = signed.packet();
    relayed.hops = 7;
    relayed.transport_id = Some([3; 16]);
    relayed.flags.propagation = Propagation::Transport;
    let bytes = relayed.encode(MTU).unwrap();
    let announce = verify(&bytes).unwrap();
    assert_eq!(announce.hops(), 7);
    assert_eq!(announce.transport_id(), Some([3; 16]));
}

#[test]
fn route_1_a_correctly_bound_weak_key_is_rejected() {
    // An attacker can compute a matching destination for any key, so the
    // binding check alone can't stop a weak signing key.
    let mut public_key = [0u8; 64];
    public_key[0] = 9; // any X25519 key
    public_key[32] = 1; // Ed25519 identity point: small order
    let identity = IdentityHash::from_bytes(truncated_hash(&public_key));
    let destination = destination_hash(&name(), &identity);
    let mut payload = public_key.to_vec();
    payload.extend_from_slice(name().as_bytes());
    payload.extend_from_slice(&RANDOM);
    payload.extend_from_slice(&[0; 64]);
    let bytes = packet(destination, false, &payload).encode(MTU).unwrap();
    assert_eq!(verify(&bytes).err(), Some(AnnounceError::InvalidKey));
}

#[test]
fn short_payloads_are_rejected() {
    let destination = Destination::from_bytes([1; 16]);
    for len in [0, 1, 64, ANNOUNCE_MIN_LEN - 1] {
        let payload = vec![0; len];
        let parsed = packet(destination, false, &payload);
        assert_eq!(
            Announce::parse(&parsed).err(),
            Some(AnnounceError::Truncated),
            "{len}"
        );
    }
    // With the context flag set, a ratchet must be present as well.
    let payload = vec![0; ANNOUNCE_MIN_LEN + RATCHET_LEN - 1];
    let parsed = packet(destination, true, &payload);
    assert_eq!(
        Announce::parse(&parsed).err(),
        Some(AnnounceError::Truncated)
    );
}

#[test]
fn only_announce_packets_are_announces() {
    let payload = vec![0; ANNOUNCE_MIN_LEN];
    let mut parsed = packet(Destination::from_bytes([1; 16]), false, &payload);
    parsed.flags.packet_type = PacketType::Data;
    assert_eq!(
        Announce::parse(&parsed).err(),
        Some(AnnounceError::NotAnnounce)
    );
}

#[test]
fn random_payloads_never_verify_and_never_panic() {
    let mut state: u64 = 0x5eed_0000_0000_0003;
    for _ in 0..2_000 {
        state ^= state.wrapping_shl(13);
        state ^= state.wrapping_shr(7);
        state ^= state.wrapping_shl(17);
        let len = usize::try_from(state.checked_rem(300).unwrap()).unwrap();
        let payload: Vec<u8> = (0..len)
            .map(|i| {
                state
                    .rotate_left(u32::try_from(i % 64).unwrap())
                    .to_le_bytes()[0]
            })
            .collect();
        let parsed = packet(Destination::from_bytes([1; 16]), state & 1 == 1, &payload);
        if let Ok(announce) = Announce::parse(&parsed) {
            assert!(announce.verify().is_err());
        }
    }
}

#[test]
fn errors_have_distinct_messages() {
    let errors = [
        (AnnounceError::NotAnnounce, "not an announce"),
        (AnnounceError::Truncated, "too short"),
        (AnnounceError::TooLarge, "too large"),
        (AnnounceError::DestinationMismatch, "doesn't match"),
        (AnnounceError::InvalidKey, "public key"),
        (AnnounceError::BadSignature, "signature"),
    ];
    for (error, text) in errors {
        assert!(error.to_string().contains(text), "{error:?}");
    }
}

#[test]
fn signing_refuses_an_announce_that_wont_fit() {
    let keys = keys();
    let room = ami_wire::MAX_PAYLOAD - ANNOUNCE_MIN_LEN;
    let fits = sign_announce(&keys, &name(), &RANDOM, None, &vec![0; room]).unwrap();
    assert_eq!(fits.packet().payload.len(), ami_wire::MAX_PAYLOAD);
    assert_eq!(
        fits.destination(),
        destination_hash(&name(), &keys.public().hash())
    );
    assert_eq!(
        sign_announce(&keys, &name(), &RANDOM, None, &vec![0; room + 1]).err(),
        Some(AnnounceError::TooLarge)
    );
    let ratchet = [0; RATCHET_LEN];
    assert_eq!(
        sign_announce(
            &keys,
            &name(),
            &RANDOM,
            Some(&ratchet),
            &vec![0; room - RATCHET_LEN + 1]
        )
        .err(),
        Some(AnnounceError::TooLarge)
    );
}
