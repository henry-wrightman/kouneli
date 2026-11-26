//! Announce parsing and verification (invariants WIRE-1 and ROUTE-1). Two
//! shapes per input: the bytes as a whole packet, and the bytes as an announce
//! payload sent to the destination its keys and name bind to, so verification
//! runs all the way to the signature check. Neither may panic.

#![no_main]

use kouneli_crypto::truncated_hash;
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, IdentityHash};
use kouneli_wire::{
    Announce, DestinationType, Flags, NameHash, Packet, PacketType, Propagation, destination_hash,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(packet) = Packet::parse(data, MTU) {
        if let Ok(announce) = Announce::parse(&packet) {
            let _ = announce.verify();
        }
    }
    let Some((context_flag, payload)) = data.split_first() else {
        return;
    };
    let packet = Packet {
        flags: Flags {
            context_flag: context_flag & 1 == 1,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Announce,
        },
        hops: 0,
        transport_id: None,
        destination: bound_destination(payload),
        context: 0,
        payload,
    };
    if let Ok(announce) = Announce::parse(&packet) {
        let _ = announce.verify();
    }
});

fn bound_destination(payload: &[u8]) -> Destination {
    let (Some(keys), Some(name)) = (payload.get(..64), payload.get(64..74)) else {
        return Destination::from_bytes([0; 16]);
    };
    let identity = IdentityHash::from_bytes(truncated_hash(keys));
    let mut name_bytes = [0u8; 10];
    name_bytes.copy_from_slice(name);
    destination_hash(&NameHash::from_bytes(name_bytes), &identity)
}
