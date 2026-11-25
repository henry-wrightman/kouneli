//! Checking arbitrary link proofs (invariant WIRE-1): never panics, and an
//! arbitrary payload never passes as the destination's proof.

#![no_main]

use std::sync::{Mutex, OnceLock};

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_link::{CONTEXT_LINK_PROOF, PendingLink};
use kouneli_types::Destination;
use kouneli_wire::{DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation};
use libfuzzer_sys::fuzz_target;

fn pending() -> &'static Mutex<PendingLink> {
    static PENDING: OnceLock<Mutex<PendingLink>> = OnceLock::new();
    PENDING.get_or_init(|| {
        let keys = IdentityKeys::from_secrets(
            X25519Secret::from_bytes([1; 32]),
            Ed25519Secret::from_bytes(&[2; 32]),
        );
        let pending = PendingLink::initiate(Destination::from_bytes([3; 16]), &keys.public(), 0);
        Mutex::new(pending.unwrap())
    })
}

fuzz_target!(|data: &[u8]| {
    let mut pending = pending().lock().unwrap();
    let proof = Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Link,
            packet_type: PacketType::Proof,
        },
        hops: 0,
        transport_id: None,
        destination: pending.link_id().destination(),
        context: CONTEXT_LINK_PROOF,
        payload: data,
    };
    assert!(pending.accept_proof(&proof, 0).is_err());
});
