//! Delivery proofs in proof packets (spec §10, decision register D47, D52):
//! implicit, the signature alone, as the pinned reference sends them, or
//! explicit, the packet hash then the signature. The vectors are packets
//! the reference and `kounelid` exchanged through the interop rig (D49).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_link::{DeliveryProof, LinkError, ProofPacket};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{
    DestinationType, Flags, IdentityKeys, IdentityPublic, Packet, PacketType, Propagation,
    packet_hash,
};

/// The reference's identity in the captured run.
const REFERENCE: &str = "414dc561e9bdf162c26e1c59279f777ae6fca9e550607f26c6bb23df9e2b6f48\
                         b18a5ad1d1a0031ad82ea83d1ffdccb75bdb01767b1fbc046b98356f50425397";

/// A single packet Kouneli sent to the reference.
const KOUNELI_PACKET: &str = "00001fd72071842db0e2f7b0dbbeef26c6cd005e1899bbd5e42d40708156d1eab\
                          f79b4b812ccca70f26a0dcac741116528385591e4b094c34a904dfe2e60e7939c1e\
                          ab18e0ab7dd8b8dc56e0d945a71dfebcbf4cfc7192c44c1161937560ee9515cbd5\
                          dc154dce45789acfc51b44bbe735311a";

/// The reference's implicit proof of it.
const REFERENCE_PROOF: &str = "0300bad042bc0e3b3bffeebb8362ea3c6ac000865db273b1034ac53393f95af\
                               33e9593ac3edcd6999e30743227c1cba1a51e483b68f9ed8aa20f800a212556\
                               2d2fd04e9930ea4f65b7f51dff5547a9f10a250d";

fn bytes(hex: &str) -> Vec<u8> {
    let hex: String = hex.split_whitespace().collect();
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn parse(raw: &[u8]) -> Packet<'_> {
    Packet::parse(raw, MTU).unwrap()
}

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
fn the_references_implicit_proof_proves_amis_packet() {
    let reference = IdentityPublic::from_bytes(bytes(REFERENCE).try_into().unwrap()).unwrap();
    let sent = bytes(KOUNELI_PACKET);
    let hash = packet_hash(&parse(&sent));
    let raw = bytes(REFERENCE_PROOF);
    let proof = ProofPacket::from_packet(&parse(&raw)).unwrap();
    assert_eq!(proof.destination().as_bytes(), &hash[..16]);
    assert_eq!(proof.verify(&reference, &hash), Ok(()));
    let mut other = hash;
    other[31] ^= 1;
    assert_eq!(proof.verify(&reference, &other), Err(LinkError::BadProof));
    let stranger = IdentityKeys::generate().unwrap().public();
    assert_eq!(proof.verify(&stranger, &hash), Err(LinkError::BadProof));
}

#[test]
fn kouneli_sends_implicit_proofs_to_the_truncated_hash() {
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let hash = packet_hash(&delivered);
    let raw = ProofPacket::implicit(&recipient, &delivered).packet_bytes();
    let carried = parse(&raw);
    assert_eq!(carried.flags.packet_type, PacketType::Proof);
    assert_eq!(carried.flags.destination_type, DestinationType::Single);
    assert_eq!(carried.flags.propagation, Propagation::Broadcast);
    assert_eq!(
        (carried.hops, carried.context, carried.transport_id),
        (0, 0, None)
    );
    assert_eq!(carried.destination.as_bytes(), &hash[..16]);
    assert_eq!(carried.payload.len(), 64);
    let read = ProofPacket::from_packet(&carried).unwrap();
    assert_eq!(read.verify(&recipient.public(), &hash), Ok(()));
    // Relays change hops, and the proof still reads.
    let relayed = Packet { hops: 3, ..carried };
    assert_eq!(ProofPacket::from_packet(&relayed), Ok(read));
}

#[test]
fn an_explicit_proof_reads_too_and_must_claim_the_hash_awaited() {
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let hash = packet_hash(&delivered);
    let explicit = ProofPacket::explicit(&DeliveryProof::for_packet(&recipient, &delivered));
    let raw = explicit.packet_bytes();
    let carried = parse(&raw);
    assert_eq!(carried.payload.len(), 96);
    let read = ProofPacket::from_packet(&carried).unwrap();
    assert_eq!(read, explicit);
    assert_eq!(read.verify(&recipient.public(), &hash), Ok(()));
    // One that claims another hash with the same start is forged.
    let mut payload = carried.payload.to_vec();
    payload[31] ^= 1;
    let claimed = ProofPacket::from_packet(&Packet {
        payload: &payload,
        ..carried
    })
    .unwrap();
    assert!(claimed.claims_other_than(&hash));
    assert!(!read.claims_other_than(&hash));
    assert_eq!(
        claimed.verify(&recipient.public(), &hash),
        Err(LinkError::BadProof)
    );
}

#[test]
fn a_proof_never_proves_a_hash_it_isnt_addressed_to() {
    let recipient = IdentityKeys::generate().unwrap();
    let raw = ProofPacket::implicit(&recipient, &packet(b"one")).packet_bytes();
    let read = ProofPacket::from_packet(&parse(&raw)).unwrap();
    let other = packet_hash(&packet(b"two"));
    assert_eq!(
        read.verify(&recipient.public(), &other),
        Err(LinkError::BadProof)
    );
}

/// An explicit proof packet's bytes, to bend in the refusal tests.
fn explicit_raw() -> Vec<u8> {
    let recipient = IdentityKeys::generate().unwrap();
    ProofPacket::explicit(&DeliveryProof::for_packet(&recipient, &packet(b"pay"))).packet_bytes()
}

fn refused(packets: &[Packet<'_>]) {
    for (n, packet) in packets.iter().enumerate() {
        assert_eq!(
            ProofPacket::from_packet(packet),
            Err(LinkError::Malformed),
            "case {n}"
        );
    }
}

#[test]
fn a_packet_of_another_shape_is_refused() {
    let raw = explicit_raw();
    let carried = parse(&raw);
    let mut data = carried.flags;
    data.packet_type = PacketType::Data;
    let mut to_link = carried.flags;
    to_link.destination_type = DestinationType::Link;
    refused(&[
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
        // An explicit proof's hash must match its destination.
        Packet {
            destination: Destination::from_bytes([9; 16]),
            ..carried
        },
    ]);
}

#[test]
fn only_64_or_96_bytes_of_proof_read() {
    let raw = explicit_raw();
    let carried = parse(&raw);
    let mut longer = carried.payload.to_vec();
    longer.push(0);
    let lengths = [
        &carried.payload[..95],
        &carried.payload[..63],
        &carried.payload[..65],
        &longer,
    ];
    let packets: Vec<Packet<'_>> = lengths
        .iter()
        .map(|payload| Packet { payload, ..carried })
        .collect();
    refused(&packets);
}

#[test]
fn an_implicit_proof_readdressed_proves_nothing() {
    // An implicit proof names its hash only by its destination, so a copy
    // sent elsewhere must fail against the hash it really signs.
    let recipient = IdentityKeys::generate().unwrap();
    let delivered = packet(b"payment");
    let hash = packet_hash(&delivered);
    let raw = ProofPacket::implicit(&recipient, &delivered).packet_bytes();
    let carried = parse(&raw);
    let moved = Packet {
        destination: Destination::from_bytes([7; 16]),
        ..carried
    };
    let read = ProofPacket::from_packet(&moved).unwrap();
    assert_eq!(
        read.verify(&recipient.public(), &hash),
        Err(LinkError::BadProof)
    );
}
