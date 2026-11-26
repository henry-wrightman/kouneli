//! The three-packet link handshake (spec §9, ADR 0004, decision register
//! D23): a request with the initiator's ephemeral keys, a proof signed by the
//! destination's identity, and an RTT packet sealed on the new link.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{Ed25519Public, Signature, X25519Secret};
use kouneli_link::{
    CONTEXT_LINK_PROOF, CONTEXT_LINK_RTT, LINK_PROOF_LEN, LINK_REQUEST_LEN, Link, LinkError,
    LinkId, LinkPacket, PendingLink, respond,
};
use kouneli_types::Destination;
use kouneli_wire::{DestinationType, IdentityKeys, Packet, PacketType, packet_hash};

fn dest() -> Destination {
    Destination::from_bytes([7; 16])
}

fn keys() -> IdentityKeys {
    IdentityKeys::generate().unwrap()
}

fn initiate(keys: &IdentityKeys) -> PendingLink {
    PendingLink::initiate(dest(), &keys.public(), 1_000).unwrap()
}

/// Runs the whole handshake: request at 1 000 µs, proof at 1 500, RTT
/// received by the initiator at 2 000 and by the responder at 2 600.
fn handshake(keys: &IdentityKeys) -> (Link, Link) {
    let mut pending = initiate(keys);
    let (mut responder, proof) = respond(keys, dest(), &pending.request(), 1_500).unwrap();
    let (initiator, rtt) = pending.accept_proof(&proof.packet(), 2_000).unwrap();
    responder.accept_rtt(&rtt.packet(), 2_600).unwrap();
    (initiator, responder)
}

/// A proof for `pending` carrying `key`, signed correctly by `keys`, so only
/// the checks on the key itself can refuse it.
fn proof_with_key(keys: &IdentityKeys, pending: &PendingLink, key: [u8; 32]) -> Vec<u8> {
    let mut signed = pending.link_id().as_bytes().to_vec();
    signed.extend_from_slice(&key);
    signed.extend_from_slice(&keys.public().ed25519().to_bytes());
    let mut payload = keys.ed25519().sign(&signed).to_bytes().to_vec();
    payload.extend_from_slice(&key);
    payload
}

fn with_payload<'a>(packet: &Packet<'_>, payload: &'a [u8]) -> Packet<'a> {
    Packet {
        flags: packet.flags,
        hops: packet.hops,
        transport_id: packet.transport_id,
        destination: packet.destination,
        context: packet.context,
        payload,
    }
}

#[test]
fn a_three_packet_handshake_opens_a_link_both_ways() {
    let keys = keys();
    let (mut initiator, mut responder) = handshake(&keys);
    assert_eq!(initiator.id(), responder.id());
    assert!(initiator.is_established());
    assert!(responder.is_established());
    let sent = initiator.send(b"hello", 0).unwrap();
    let received = responder.receive(&sent.packet(), 0).unwrap();
    assert_eq!(received.messages, [b"hello".to_vec()]);
    let reply = responder.send(b"hi", 0).unwrap();
    let received = initiator.receive(&reply.packet(), 0).unwrap();
    assert_eq!(received.messages, [b"hi".to_vec()]);
}

#[test]
fn the_request_carries_two_ephemeral_keys_to_the_destination() {
    let pending = initiate(&keys());
    let request = pending.request();
    assert_eq!(request.flags.packet_type, PacketType::LinkRequest);
    assert_eq!(request.flags.destination_type, DestinationType::Single);
    assert_eq!(request.destination, dest());
    assert_eq!(request.context, 0);
    assert_eq!(LINK_REQUEST_LEN, 64);
    assert_eq!(request.payload.len(), LINK_REQUEST_LEN);
    assert_eq!(request.encode(500).unwrap().len(), 83);
    let signing: [u8; 32] = request.payload[32..].try_into().unwrap();
    assert!(Ed25519Public::from_bytes(signing).is_ok());
}

#[test]
fn the_link_id_is_the_requests_hash_truncated() {
    let pending = initiate(&keys());
    let request = pending.request();
    assert_eq!(
        pending.link_id().as_bytes()[..],
        packet_hash(&request)[..16]
    );
    assert_eq!(LinkId::of_request(&request), pending.link_id());
    let relayed = Packet {
        hops: 5,
        transport_id: Some([9; 16]),
        ..request
    };
    assert_eq!(LinkId::of_request(&relayed), pending.link_id());
    assert_eq!(
        pending.link_id().destination().as_bytes(),
        pending.link_id().as_bytes()
    );
}

#[test]
fn the_proof_is_a_signature_then_the_responders_key() {
    let keys = keys();
    let pending = initiate(&keys);
    let (_, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let packet = proof.packet();
    assert_eq!(packet.flags.packet_type, PacketType::Proof);
    assert_eq!(packet.flags.destination_type, DestinationType::Link);
    assert_eq!(packet.destination, pending.link_id().destination());
    assert_eq!(packet.context, CONTEXT_LINK_PROOF);
    assert_eq!(LINK_PROOF_LEN, 96);
    assert_eq!(packet.payload.len(), LINK_PROOF_LEN);
    assert_eq!(packet.encode(500).unwrap().len(), 115);
    let signature = Signature::from_bytes(packet.payload[..64].try_into().unwrap());
    let mut signed = pending.link_id().as_bytes().to_vec();
    signed.extend_from_slice(&packet.payload[64..]);
    signed.extend_from_slice(&keys.public().ed25519().to_bytes());
    assert_eq!(keys.public().ed25519().verify(&signed, &signature), Ok(()));
}

#[test]
fn every_link_gets_fresh_keys() {
    let keys = keys();
    let first = initiate(&keys);
    let second = initiate(&keys);
    assert_ne!(first.link_id(), second.link_id());
    assert_ne!(first.request().payload, second.request().payload);
    let (mut a, _) = handshake(&keys);
    let (_, mut b) = handshake(&keys);
    let sealed = a.send(b"for a", 0).unwrap();
    let readdressed = Packet {
        destination: b.id().destination(),
        ..sealed.packet()
    };
    assert_eq!(b.receive(&readdressed, 0).err(), Some(LinkError::Decrypt));
}

#[test]
fn round_trip_times_are_measured_on_both_sides() {
    let (initiator, responder) = handshake(&keys());
    assert_eq!(initiator.rtt_us(), Some(1_000));
    assert_eq!(responder.rtt_us(), Some(1_100));
}

#[test]
fn a_clock_running_backwards_gives_a_zero_rtt() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let (mut responder, proof) = respond(&keys, dest(), &pending.request(), 5_000).unwrap();
    let (initiator, rtt) = pending.accept_proof(&proof.packet(), 10).unwrap();
    responder.accept_rtt(&rtt.packet(), 20).unwrap();
    assert_eq!(initiator.rtt_us(), Some(0));
    assert_eq!(responder.rtt_us(), Some(0));
}

#[test]
fn the_rtt_packet_is_sealed_on_the_link() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let (_, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let (_, rtt) = pending.accept_proof(&proof.packet(), 0).unwrap();
    let packet = rtt.packet();
    assert_eq!(packet.flags.packet_type, PacketType::Data);
    assert_eq!(packet.flags.destination_type, DestinationType::Link);
    assert_eq!(packet.destination, pending.link_id().destination());
    assert_eq!(packet.context, CONTEXT_LINK_RTT);
    // A 9-byte value pads to one block: IV, one block and a MAC.
    assert_eq!(packet.payload.len(), 64);
}

#[test]
fn a_proof_from_another_identity_is_rejected() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let (_, forged) = respond(&self::keys(), dest(), &pending.request(), 0).unwrap();
    assert_eq!(
        pending.accept_proof(&forged.packet(), 0).err(),
        Some(LinkError::BadProof)
    );
}

#[test]
fn a_changed_proof_bit_is_rejected_and_the_link_still_opens() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let (_, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let original = proof.packet();
    for i in 0..LINK_PROOF_LEN {
        for bit in 0..8 {
            let mut changed = original.payload.to_vec();
            changed[i] ^= 1 << bit;
            let packet = with_payload(&original, &changed);
            assert!(
                pending.accept_proof(&packet, 0).is_err(),
                "byte {i} bit {bit}"
            );
        }
    }
    assert!(pending.accept_proof(&original, 0).is_ok());
}

#[test]
fn a_second_proof_is_refused_once_one_is_accepted() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let (_, first) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let (_, replayed) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    assert!(pending.accept_proof(&first.packet(), 0).is_ok());
    for proof in [&first, &replayed] {
        assert_eq!(
            pending.accept_proof(&proof.packet(), 0).err(),
            Some(LinkError::Malformed)
        );
    }
}

#[test]
fn proofs_must_fit_the_link_exactly() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let (_, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let good = proof.packet();
    let mut longer = good.payload.to_vec();
    longer.push(0);
    let mut wrong_type = good;
    wrong_type.flags.packet_type = PacketType::Data;
    let mut wrong_destination_type = good;
    wrong_destination_type.flags.destination_type = DestinationType::Single;
    let rejected = [
        with_payload(&good, &longer),
        with_payload(&good, &good.payload[..95]),
        Packet {
            destination: dest(),
            ..good
        },
        Packet {
            context: CONTEXT_LINK_RTT,
            ..good
        },
        wrong_type,
        wrong_destination_type,
    ];
    for packet in rejected {
        assert_eq!(
            pending.accept_proof(&packet, 0).err(),
            Some(LinkError::Malformed),
            "{packet:?}"
        );
    }
}

#[test]
fn a_non_canonical_responder_key_is_rejected() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let mut key = X25519Secret::generate().unwrap().public_key().to_bytes();
    key[31] |= 0x80;
    let payload = proof_with_key(&keys, &pending, key);
    let (_, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let packet = with_payload(&proof.packet(), &payload);
    assert_eq!(
        pending.accept_proof(&packet, 0).err(),
        Some(LinkError::Malformed)
    );
}

#[test]
fn a_low_order_responder_key_is_rejected() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let payload = proof_with_key(&keys, &pending, [0; 32]);
    let (_, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let packet = with_payload(&proof.packet(), &payload);
    assert_eq!(
        pending.accept_proof(&packet, 0).err(),
        Some(LinkError::InvalidKey)
    );
}

#[test]
fn a_correctly_signed_hand_made_proof_is_accepted() {
    let keys = keys();
    let mut pending = initiate(&keys);
    let key = X25519Secret::generate().unwrap().public_key().to_bytes();
    let payload = proof_with_key(&keys, &pending, key);
    let (_, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let packet = with_payload(&proof.packet(), &payload);
    assert!(pending.accept_proof(&packet, 0).is_ok());
}

fn request_with(pending: &PendingLink, payload: &[u8]) -> Result<(Link, LinkPacket), LinkError> {
    let keys = keys();
    respond(&keys, dest(), &with_payload(&pending.request(), payload), 0)
}

#[test]
fn requests_must_be_well_formed() {
    let keys = keys();
    let pending = initiate(&keys);
    let request = pending.request();
    let payload = request.payload.to_vec();
    let mut signalled = payload.clone();
    signalled.extend_from_slice(&[0; 3]);
    for bad in [&payload[..63], &signalled[..65], &signalled[..]] {
        assert_eq!(
            request_with(&pending, bad).err(),
            Some(LinkError::Malformed)
        );
    }
    let mut wrong_type = request;
    wrong_type.flags.packet_type = PacketType::Data;
    let mut wrong_destination_type = request;
    wrong_destination_type.flags.destination_type = DestinationType::Link;
    let elsewhere = Packet {
        destination: Destination::from_bytes([8; 16]),
        ..request
    };
    let wrong_context = Packet {
        context: CONTEXT_LINK_PROOF,
        ..request
    };
    for packet in [wrong_type, wrong_destination_type, elsewhere, wrong_context] {
        assert_eq!(
            respond(&keys, dest(), &packet, 0).err(),
            Some(LinkError::Malformed),
            "{packet:?}"
        );
    }
}

#[test]
fn bad_initiator_keys_are_rejected() {
    let pending = initiate(&keys());
    let payload = pending.request().payload.to_vec();
    let mut non_canonical = payload.clone();
    non_canonical[31] |= 0x80;
    let mut low_order = payload.clone();
    low_order[..32].copy_from_slice(&[0; 32]);
    let mut weak_signing = payload;
    let mut identity_point = [0; 32];
    identity_point[0] = 1;
    weak_signing[32..].copy_from_slice(&identity_point);
    assert_eq!(
        request_with(&pending, &non_canonical).err(),
        Some(LinkError::Malformed)
    );
    assert_eq!(
        request_with(&pending, &low_order).err(),
        Some(LinkError::InvalidKey)
    );
    assert_eq!(
        request_with(&pending, &weak_signing).err(),
        Some(LinkError::Malformed)
    );
}
