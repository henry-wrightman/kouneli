//! A transport node checks a link proof before it trusts a link it relays
//! (spec §8, decision register D42): the destination's identity signed it,
//! for this link, with only public keys to go on.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_link::{CONTEXT_LINK_PROOF, LinkId, PendingLink, proves_link, respond};
use kouneli_types::Destination;
use kouneli_wire::{DestinationType, IdentityKeys, Packet, PacketType};

fn dest() -> Destination {
    Destination::from_bytes([7; 16])
}

/// A request from a fresh initiator, and the destination's proof for it.
fn request_and_proof(keys: &IdentityKeys) -> (LinkId, Vec<u8>, Packet<'static>) {
    let pending = PendingLink::initiate(dest(), &keys.public(), 1_000).unwrap();
    let (_, proof) = respond(keys, dest(), &pending.request(), 1_500).unwrap();
    let packet = proof.packet();
    let payload = packet.payload.to_vec();
    let template = Packet {
        payload: &[],
        ..packet
    };
    (pending.link_id(), payload, template)
}

fn with<'a>(template: &Packet<'_>, payload: &'a [u8]) -> Packet<'a> {
    Packet {
        flags: template.flags,
        hops: template.hops,
        transport_id: template.transport_id,
        destination: template.destination,
        context: template.context,
        payload,
    }
}

#[test]
fn the_destinations_proof_for_the_link_is_accepted() {
    let keys = IdentityKeys::generate().unwrap();
    let (id, payload, template) = request_and_proof(&keys);
    let proof = with(&template, &payload);
    assert!(proves_link(id, &keys.public(), &proof));
    // Relays change hops and nothing else it covers.
    let relayed = Packet { hops: 9, ..proof };
    assert!(proves_link(id, &keys.public(), &relayed));
}

#[test]
fn a_proof_by_another_identity_is_refused() {
    let keys = IdentityKeys::generate().unwrap();
    let other = IdentityKeys::generate().unwrap();
    let (id, payload, template) = request_and_proof(&keys);
    assert!(!proves_link(
        id,
        &other.public(),
        &with(&template, &payload)
    ));
}

#[test]
fn a_proof_for_another_link_is_refused() {
    let keys = IdentityKeys::generate().unwrap();
    let (_, payload, template) = request_and_proof(&keys);
    let (other_link, _, _) = request_and_proof(&keys);
    let proof = with(&template, &payload);
    assert!(!proves_link(other_link, &keys.public(), &proof));
}

#[test]
fn a_changed_or_misaddressed_proof_is_refused() {
    let keys = IdentityKeys::generate().unwrap();
    let (id, payload, template) = request_and_proof(&keys);
    let public = keys.public();
    for at in [0, 63, 64, 95] {
        let mut changed = payload.clone();
        changed[at] ^= 1;
        assert!(
            !proves_link(id, &public, &with(&template, &changed)),
            "byte {at}"
        );
    }
    assert!(!proves_link(id, &public, &with(&template, &payload[..95])));
    let mut longer = payload.clone();
    longer.push(0);
    assert!(!proves_link(id, &public, &with(&template, &longer)));
    let proof = with(&template, &payload);
    let wrong = [
        Packet {
            context: CONTEXT_LINK_PROOF ^ 1,
            ..proof
        },
        Packet {
            destination: dest(),
            ..proof
        },
    ];
    for packet in wrong {
        assert!(!proves_link(id, &public, &packet));
    }
    let mut flags = proof.flags;
    flags.packet_type = PacketType::Data;
    assert!(!proves_link(id, &public, &Packet { flags, ..proof }));
    let mut flags = proof.flags;
    flags.destination_type = DestinationType::Single;
    assert!(!proves_link(id, &public, &Packet { flags, ..proof }));
}
