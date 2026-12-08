//! Known answers from the pinned reference Reticulum (Phase 1 items 5 and
//! 8, ADR 0004): `interop/known_answers.py` produced `fixtures/reference.txt`
//! from a fixed identity. Kouneli must read the reference's 64-byte secret the
//! same way, derive the same identity, name and destination hashes, and take
//! the reference's signed announce.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_types::{Aspect, limits::MTU};
use kouneli_wire::{Announce, IdentityKeys, NameHash, Packet, destination_hash};

const FIXTURE: &str = include_str!("fixtures/reference.txt");

/// The bytes the fixture records under `name`, matched exactly.
fn value(name: &str) -> Vec<u8> {
    let hex = FIXTURE
        .lines()
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let (key, hex) = line.split_once(" = ")?;
            (key == name).then_some(hex)
        })
        .unwrap_or_else(|| panic!("no {name} in the fixture"));
    let pairs = hex.as_bytes().chunks_exact(2);
    assert!(pairs.remainder().is_empty(), "{name} has an odd digit");
    pairs
        .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn keys() -> IdentityKeys {
    IdentityKeys::from_secret_bytes(&value("identity_secret").try_into().unwrap())
}

#[test]
fn an_identity_from_the_references_secret_has_its_keys_and_hash() {
    let public = keys().public();
    assert_eq!(public.to_bytes().to_vec(), value("identity_public"));
    assert_eq!(public.hash().as_bytes().to_vec(), value("identity_hash"));
}

#[test]
fn name_and_destination_hashes_match_the_reference() {
    // The fixture was made for this aspect before Kizuna became Ithrane. The
    // name is only test data; renaming it means regenerating the fixture.
    let name = NameHash::of(&Aspect::new("kizuna.zone").unwrap());
    assert_eq!(name.as_bytes().to_vec(), value("name_hash"));
    let destination = destination_hash(&name, &keys().public().hash());
    assert_eq!(destination.as_bytes().to_vec(), value("destination"));
}

#[test]
fn the_references_announce_verifies_for_its_destination() {
    let bytes = value("announce");
    let packet = Packet::parse(&bytes, MTU).unwrap();
    let announce = Announce::parse(&packet).unwrap().verify().unwrap();
    assert_eq!(
        announce.destination().as_bytes().to_vec(),
        value("destination")
    );
    assert_eq!(announce.identity_hash(), keys().public().hash());
    assert_eq!(announce.name_hash().as_bytes().to_vec(), value("name_hash"));
    // Re-encoding gives back the reference's exact bytes (WIRE-2).
    assert_eq!(packet.encode(MTU).unwrap(), bytes);
    // Its random part ends in the time it was made, big-endian (spec §8,
    // D58). The fixture is fixed, so its time is too; regenerating it
    // changes this.
    assert_eq!(announce.emission_time(), 1_794_969_524);
}

#[test]
fn the_references_announce_with_app_data_verifies_and_carries_it() {
    let bytes = value("announce_with_app_data");
    let packet = Packet::parse(&bytes, MTU).unwrap();
    let announce = Announce::parse(&packet).unwrap().verify().unwrap();
    assert_eq!(
        announce.destination().as_bytes().to_vec(),
        value("destination")
    );
    assert_eq!(announce.app_data().to_vec(), value("app_data"));
    assert_eq!(packet.encode(MTU).unwrap(), bytes);
}
