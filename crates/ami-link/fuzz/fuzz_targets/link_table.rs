//! Arbitrary packets handed to a link table holding an open link and a
//! pending one, as link packets and as requests (invariants WIRE-1, RES-1):
//! never panics and never grows past its capacity.

#![no_main]

use std::sync::{Mutex, OnceLock};

use ami_crypto::{Ed25519Secret, X25519Secret};
use ami_link::LinkTable;
use ami_types::Destination;
use ami_wire::{IdentityKeys, Packet};
use libfuzzer_sys::fuzz_target;

fn keys() -> IdentityKeys {
    IdentityKeys::from_secrets(
        X25519Secret::from_bytes([1; 32]),
        Ed25519Secret::from_bytes(&[2; 32]),
    )
}

fn table() -> &'static Mutex<LinkTable> {
    static TABLE: OnceLock<Mutex<LinkTable>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let keys = keys();
        let destination = Destination::from_bytes([3; 16]);
        let mut a = LinkTable::new(8);
        let mut b = LinkTable::new(8);
        let (_, request) = a.initiate(destination, &keys.public(), 0).unwrap();
        let proof = b.accept_request(&keys, destination, &request.packet(), 0).unwrap();
        let rtt = a.handle(&proof.send[0].packet(), 0).unwrap();
        b.handle(&rtt.send[0].packet(), 0).unwrap();
        a.initiate(destination, &keys.public(), 0).unwrap();
        Mutex::new(a)
    })
}

fuzz_target!(|data: &[u8]| {
    let Ok(packet) = Packet::parse(data, 500) else {
        return;
    };
    let mut table = table().lock().unwrap();
    let _ = table.handle(&packet, 1);
    let _ = table.accept_request(&keys(), packet.destination, &packet, 1);
    assert!(table.len() <= table.capacity());
});
