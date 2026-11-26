//! Arbitrary message, acknowledgement and RTT packets on a link (invariant
//! WIRE-1): never panics, and an arbitrary payload is never accepted.

#![no_main]

use std::sync::{Mutex, OnceLock};

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_link::{CONTEXT_CHANNEL, CONTEXT_LINK_RTT, Link, PendingLink, respond};
use kouneli_types::Destination;
use kouneli_wire::{DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation};
use libfuzzer_sys::fuzz_target;

/// An established link with one message outstanding, and a responder's
/// link still waiting for its RTT packet.
fn links() -> &'static Mutex<(Link, Link)> {
    static LINKS: OnceLock<Mutex<(Link, Link)>> = OnceLock::new();
    LINKS.get_or_init(|| {
        let keys = IdentityKeys::from_secrets(
            X25519Secret::from_bytes([1; 32]),
            Ed25519Secret::from_bytes(&[2; 32]),
        );
        let destination = Destination::from_bytes([3; 16]);
        let mut pending = PendingLink::initiate(destination, &keys.public(), 0).unwrap();
        let (waiting, proof) = respond(&keys, destination, &pending.request(), 0).unwrap();
        let (mut open, _) = pending.accept_proof(&proof.packet(), 0).unwrap();
        open.send(b"outstanding", 0).unwrap();
        Mutex::new((open, waiting))
    })
}

fn on_link<'a>(link: &Link, packet_type: PacketType, context: u8, payload: &'a [u8]) -> Packet<'a> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Link,
            packet_type,
        },
        hops: 0,
        transport_id: None,
        destination: link.id().destination(),
        context,
        payload,
    }
}

fuzz_target!(|bytes: &[u8]| {
    let mut links = links().lock().unwrap();
    let (open, waiting) = &mut *links;
    let message = on_link(open, PacketType::Data, CONTEXT_CHANNEL, bytes);
    assert!(open.receive(&message, 0).is_err());
    let ack = on_link(open, PacketType::Proof, 0, bytes);
    assert!(open.accept_ack(&ack, 0).is_err());
    let rtt = on_link(waiting, PacketType::Data, CONTEXT_LINK_RTT, bytes);
    assert!(waiting.accept_rtt(&rtt, 0).is_err());
});
