//! Opening arbitrary data and RTT packets on a link (invariant WIRE-1):
//! never panics, and an arbitrary payload never opens.

#![no_main]

use std::sync::{Mutex, OnceLock};

use ami_crypto::{Ed25519Secret, X25519Secret};
use ami_link::{CONTEXT_LINK_RTT, Link, PendingLink, respond};
use ami_types::Destination;
use ami_wire::{DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation};
use libfuzzer_sys::fuzz_target;

/// An established link, and a responder's link still waiting for its RTT.
fn links() -> &'static (Link, Mutex<Link>) {
    static LINKS: OnceLock<(Link, Mutex<Link>)> = OnceLock::new();
    LINKS.get_or_init(|| {
        let keys = IdentityKeys::from_secrets(
            X25519Secret::from_bytes([1; 32]),
            Ed25519Secret::from_bytes(&[2; 32]),
        );
        let destination = Destination::from_bytes([3; 16]);
        let mut pending = PendingLink::initiate(destination, &keys.public(), 0).unwrap();
        let (waiting, proof) = respond(&keys, destination, &pending.request(), 0).unwrap();
        let (open, _) = pending.accept_proof(&proof.packet(), 0).unwrap();
        (open, Mutex::new(waiting))
    })
}

fn data<'a>(link: &Link, context: u8, payload: &'a [u8]) -> Packet<'a> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Link,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: link.id().destination(),
        context,
        payload,
    }
}

fuzz_target!(|bytes: &[u8]| {
    let (open, waiting) = links();
    assert!(open.open(&data(open, 0, bytes)).is_err());
    let mut waiting = waiting.lock().unwrap();
    let packet = data(&waiting, CONTEXT_LINK_RTT, bytes);
    assert!(waiting.accept_rtt(&packet, 0).is_err());
});
