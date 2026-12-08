//! Announces (spec §8): destination binding first, then the signature. Only a
//! successful verify produces a `VerifiedAnnounce`, the type routing takes
//! (the wire half of invariant ROUTE-1), and where the emission time sits
//! (ROUTE-2). The interop rig confirmed the field layout (ADR 0004).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{Ed25519Secret, X25519Secret, truncated_hash};
use kouneli_types::{Aspect, Destination, IdentityHash, limits::MTU};
use kouneli_wire::{
    ANNOUNCE_MIN_LEN, Announce, AnnounceError, DestinationType, EMISSION_TIME_MAX, Flags,
    IdentityKeys, NameHash, Packet, PacketType, Propagation, RATCHET_LEN, destination_hash,
    emission_time, random_hash_at, sign_announce,
};

const RANDOM: [u8; 10] = [9; 10];

fn keys() -> IdentityKeys {
    IdentityKeys::generate().unwrap()
}

fn name() -> NameHash {
    NameHash::of(&Aspect::new("ithrane.zone.ab12").unwrap())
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
fn verify(bytes: &[u8]) -> Result<kouneli_wire::VerifiedAnnounce<'_>, AnnounceError> {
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
fn random_bound_announces_reach_the_signature_check_and_fail() {
    let mut state: u64 = 0x5eed_0000_0000_0003;
    let mut reached_signature = 0;
    for _ in 0..2_000 {
        state ^= state.wrapping_shl(13);
        state ^= state.wrapping_shr(7);
        state ^= state.wrapping_shl(17);
        let len = ANNOUNCE_MIN_LEN + usize::try_from(state.checked_rem(200).unwrap()).unwrap();
        let mut payload: Vec<u8> = (0..len)
            .map(|i| {
                state
                    .rotate_left(u32::try_from(i % 64).unwrap())
                    .to_le_bytes()[0]
            })
            .collect();
        // A real signing key, so verification gets past the key check.
        let keys = IdentityKeys::generate().unwrap();
        payload[..64].copy_from_slice(&keys.public().to_bytes());
        let destination = bound_destination(&payload);
        let parsed = packet(destination, state & 1 == 1, &payload);
        if let Ok(announce) = Announce::parse(&parsed) {
            assert_eq!(announce.verify().err(), Some(AnnounceError::BadSignature));
            reached_signature += 1;
        }
    }
    assert!(reached_signature > 1_500, "{reached_signature}");
}

/// The destination an announce payload binds to: what an attacker computes.
fn bound_destination(payload: &[u8]) -> Destination {
    let identity = IdentityHash::from_bytes(truncated_hash(&payload[..64]));
    let name = NameHash::from_bytes(payload[64..74].try_into().unwrap());
    destination_hash(&name, &identity)
}

#[test]
fn signed_fields_are_destination_keys_name_random_then_app_data() {
    // Fixed keys and a signature built by hand, in the documented order.
    let keys = IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    );
    let public_key = keys.public().to_bytes();
    let destination = destination_hash(&name(), &keys.public().hash());
    let mut message = destination.as_bytes().to_vec();
    message.extend_from_slice(&public_key);
    message.extend_from_slice(name().as_bytes());
    message.extend_from_slice(&RANDOM);
    message.extend_from_slice(b"app");
    let signature = keys.ed25519().sign(&message).to_bytes();
    let mut payload = public_key.to_vec();
    payload.extend_from_slice(name().as_bytes());
    payload.extend_from_slice(&RANDOM);
    payload.extend_from_slice(&signature);
    payload.extend_from_slice(b"app");
    let parsed = packet(destination, false, &payload);
    assert!(Announce::parse(&parsed).unwrap().verify().is_ok());
    // sign_announce produces exactly these bytes.
    let signed = sign_announce(&keys, &name(), &RANDOM, None, b"app").unwrap();
    assert_eq!(signed.packet().payload, payload.as_slice());
}

#[test]
fn the_unsigned_context_flag_lets_a_ratchet_be_stripped() {
    // Known weakness, decision register D19: moving the signature in front of
    // the ratchet and clearing the flag gives a second valid reading.
    let keys = keys();
    let signed = sign_announce(&keys, &name(), &RANDOM, Some(&[5; RATCHET_LEN]), b"app").unwrap();
    let original = signed.packet().payload;
    let mut stripped = original[..84].to_vec();
    stripped.extend_from_slice(&original[116..180]); // signature
    stripped.extend_from_slice(&original[84..116]); // ratchet, now app data
    stripped.extend_from_slice(&original[180..]);
    let parsed = packet(signed.destination(), false, &stripped);
    let announce = Announce::parse(&parsed).unwrap().verify().unwrap();
    assert_eq!(announce.ratchet(), None);
    assert_eq!(&announce.app_data()[..RATCHET_LEN], &[5; RATCHET_LEN]);
}

#[test]
fn hand_built_packets_that_dont_fit_an_announce_are_refused() {
    let payload = signed_bytes(&keys(), None, b"");
    let parsed = Packet::parse(&payload, MTU).unwrap();
    let mut group = parsed;
    group.flags.destination_type = DestinationType::Group;
    assert_eq!(
        Announce::parse(&group).err(),
        Some(AnnounceError::InvalidPacket)
    );
    let mut transport_without_id = parsed;
    transport_without_id.flags.propagation = Propagation::Transport;
    assert_eq!(
        Announce::parse(&transport_without_id).err(),
        Some(AnnounceError::InvalidPacket)
    );
}

#[test]
fn an_announce_of_the_largest_size_verifies() {
    let keys = keys();
    let room = kouneli_wire::MAX_PAYLOAD - ANNOUNCE_MIN_LEN - RATCHET_LEN;
    let bytes = signed_bytes(&keys, Some([5; RATCHET_LEN]), &vec![7; room]);
    let announce = verify(&bytes).unwrap();
    assert_eq!(announce.app_data().len(), room);
}

#[test]
fn the_context_byte_is_reported_but_not_signed() {
    let keys = keys();
    let signed = sign_announce(&keys, &name(), &RANDOM, None, b"").unwrap();
    let mut other = signed.packet();
    other.context = 0x42;
    let bytes = other.encode(MTU).unwrap();
    assert_eq!(verify(&bytes).unwrap().context(), 0x42);
}

#[test]
fn errors_have_distinct_messages() {
    let errors = [
        (AnnounceError::NotAnnounce, "not an announce"),
        (AnnounceError::InvalidPacket, "flags don't fit"),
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
    let room = kouneli_wire::MAX_PAYLOAD - ANNOUNCE_MIN_LEN;
    let fits = sign_announce(&keys, &name(), &RANDOM, None, &vec![0; room]).unwrap();
    assert_eq!(fits.packet().payload.len(), kouneli_wire::MAX_PAYLOAD);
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

#[test]
fn a_relayed_announce_gains_a_hop_and_still_verifies() {
    let keys = keys();
    let bytes = signed_bytes(&keys, Some([5; RATCHET_LEN]), b"app");
    let parsed = Packet::parse(&bytes, MTU).unwrap();
    let original = Announce::parse(&parsed).unwrap().verify().unwrap();
    let relayed = original.relay([7; 16]).unwrap();
    assert_eq!(relayed.hops, 1);
    assert_eq!(relayed.transport_id, Some([7; 16]));
    assert_eq!(relayed.flags.propagation, Propagation::Transport);
    assert!(relayed.flags.context_flag);
    assert_eq!(relayed.payload, parsed.payload);
    assert_eq!(relayed.context, parsed.context);
    let wire = relayed.encode(MTU).unwrap();
    let again = verify(&wire).unwrap();
    assert_eq!(again.hops(), 1);
    assert_eq!(again.ratchet(), Some([5; RATCHET_LEN]));
    assert_eq!(again.app_data(), b"app");
}

#[test]
fn a_relay_stops_when_the_hop_count_cant_grow() {
    let keys = keys();
    let signed = sign_announce(&keys, &name(), &RANDOM, None, b"").unwrap();
    let mut packet = signed.packet();
    packet.hops = u8::MAX;
    let bytes = packet.encode(MTU).unwrap();
    assert!(verify(&bytes).unwrap().relay([1; 16]).is_none());
}

#[test]
fn route_2_the_emission_time_is_the_last_five_bytes_of_the_random_part() {
    // A random part the pinned reference sent at Unix time 1,794,928,956
    // (ADR 0004).
    let captured = [0x2e, 0xac, 0x73, 0xa0, 0x02, 0x00, 0x6a, 0xfc, 0x71, 0x3c];
    assert_eq!(emission_time(&captured), 1_794_928_956);
    let made = random_hash_at([0x2e, 0xac, 0x73, 0xa0, 0x02], 1_794_928_956).unwrap();
    assert_eq!(made, captured);
    // Signed in, and read back from a verified announce.
    let signed = sign_announce(&keys(), &name(), &made, None, b"").unwrap();
    let bytes = signed.packet().encode(MTU).unwrap();
    let packet = Packet::parse(&bytes, MTU).unwrap();
    let announce = Announce::parse(&packet).unwrap().verify().unwrap();
    assert_eq!(announce.emission_time(), 1_794_928_956);
    // Five bytes hold up to 2^40 - 1 and no more.
    assert_eq!(EMISSION_TIME_MAX, (1 << 40) - 1);
    let last = random_hash_at([0; 5], EMISSION_TIME_MAX).unwrap();
    assert_eq!(emission_time(&last), EMISSION_TIME_MAX);
    assert_eq!(random_hash_at([0; 5], EMISSION_TIME_MAX + 1), None);
}
