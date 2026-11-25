//! Arbitrary packets handed to a fresh link table holding an open link and
//! a pending one, as link packets and as requests, then its timers run at a
//! time taken from the input (invariants WIRE-1, RES-1): never panics and
//! never grows past its capacity.

#![no_main]

use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_link::LinkTable;
use kouneli_types::Destination;
use kouneli_wire::{IdentityKeys, Packet};
use libfuzzer_sys::fuzz_target;

fn keys() -> IdentityKeys {
    IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    )
}

/// A table with one open link it started and one request pending.
fn table(keys: &IdentityKeys) -> LinkTable {
    let destination = Destination::from_bytes([3; 16]);
    let mut a = LinkTable::new(4);
    let mut b = LinkTable::new(4);
    let (_, request) = a.initiate(destination, &keys.public(), 0).unwrap();
    let proof = b.accept_request(keys, destination, &request.packet(), 0).unwrap();
    let rtt = a.handle(&proof.send[0].packet(), 0).unwrap();
    b.handle(&rtt.send[0].packet(), 0).unwrap();
    a.initiate(destination, &keys.public(), 0).unwrap();
    a
}

fuzz_target!(|data: &[u8]| {
    let Some((time, bytes)) = data.split_first_chunk::<8>() else {
        return;
    };
    let now = u64::from_be_bytes(*time);
    let Ok(packet) = Packet::parse(bytes, 500) else {
        return;
    };
    let keys = keys();
    let mut table = table(&keys);
    let _ = table.handle(&packet, now);
    let _ = table.accept_request(&keys, packet.destination, &packet, now);
    let _ = table.poll(now);
    let _ = table.next_deadline();
    assert!(table.len() <= table.capacity());
});
