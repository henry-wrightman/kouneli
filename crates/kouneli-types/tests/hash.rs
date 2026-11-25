//! Identity hashes, destination addresses and group IDs (spec §5, §6): fixed
//! 16-byte arrays, never strings.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_types::{Destination, GroupId, IdentityHash, TRUNCATED_HASH_LEN};

const BYTES: [u8; 16] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0xff,
];

#[test]
fn hashes_are_sixteen_bytes() {
    assert_eq!(TRUNCATED_HASH_LEN, 16);
}

#[test]
fn identity_hash_round_trips_its_bytes() {
    let hash = IdentityHash::from_bytes(BYTES);
    assert_eq!(hash.as_bytes(), &BYTES);
    assert_eq!(hash.to_bytes(), BYTES);
}

#[test]
fn destination_round_trips_its_bytes() {
    let dest = Destination::from_bytes(BYTES);
    assert_eq!(dest.as_bytes(), &BYTES);
}

#[test]
fn group_id_round_trips_its_bytes() {
    let group = GroupId::from_bytes(BYTES);
    assert_eq!(group.as_bytes(), &BYTES);
}

#[test]
fn debug_output_is_lowercase_hex() {
    let hash = IdentityHash::from_bytes(BYTES);
    assert_eq!(
        format!("{hash:?}"),
        "IdentityHash(000102030405060708090a0b0c0d0eff)"
    );
    assert_eq!(
        format!("{}", Destination::from_bytes(BYTES)),
        "000102030405060708090a0b0c0d0eff"
    );
}

#[test]
fn every_hash_type_displays_as_hex() {
    let hex = "000102030405060708090a0b0c0d0eff";
    assert_eq!(IdentityHash::from_bytes(BYTES).to_string(), hex);
    assert_eq!(GroupId::from_bytes(BYTES).to_string(), hex);
    assert_eq!(
        format!("{:?}", GroupId::from_bytes(BYTES)),
        format!("GroupId({hex})")
    );
}

#[test]
fn equal_bytes_compare_equal_and_order_by_bytes() {
    let low = Destination::from_bytes([0; 16]);
    let high = Destination::from_bytes(BYTES);
    assert_eq!(low, Destination::from_bytes([0; 16]));
    assert!(low < high);
}
