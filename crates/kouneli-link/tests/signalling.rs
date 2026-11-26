//! Link signalling bytes (decision register D50): the 3 bytes the reference
//! appends to link requests and proofs. The vectors are packets the pinned
//! reference sent to `kounelid` through the interop rig (D49).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_link::{LINK_PROOF_LEN, LINK_REQUEST_LEN, LinkId, PendingLink, proves_link, respond};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{IdentityKeys, IdentityPublic, Packet};

/// The reference's identity in the captured run.
const REFERENCE: &str = "414dc561e9bdf162c26e1c59279f777ae6fca9e550607f26c6bb23df9e2b6f48\
                         b18a5ad1d1a0031ad82ea83d1ffdccb75bdb01767b1fbc046b98356f50425397";

/// Kouneli's 64-byte link request to the reference.
const KOUNELI_REQUEST: &str = "02001fd72071842db0e2f7b0dbbeef26c6cd00599909bb3532c9871559be2696a8\
                           27a55dc4630f84a6ce9d45ee6ec9151e6f68c9e8fc4787761a935ff280ffa6260b\
                           fbd3fba46f84a9845b7ac13071591839aa";

/// The reference's proof of it, with signalling `20 01 f4`.
const REFERENCE_PROOF: &str = "0f00a55d119647500c11891f98353b5b2dadffb72a8444d2838457d20f6528b0\
                               2361bd5c788e332af5558075ef14ede42d10aa9647a9956eacc0841f5bac8944\
                               6311ed8ad260e447b3358d05b30c205009d90cffcc75c44c2181e509540168b6\
                               c43a79d53a0bd659031247309e262309f1895c2001f4";

/// The reference's own 67-byte request to Kouneli, with signalling `20 40 00`.
const REFERENCE_REQUEST: &str = "020020fbfcd01aaee9926743365031ebca7900b73f3be8104984cfe32abe71cb\
                                 8dabdf25ec3a948c7a76748c258124778718629bb2a2dd8a8951d0ab3239c27f\
                                 534857166aca05dc814598eec3ca48424569df204000";

/// The link ID the reference gave that request.
const REFERENCE_LINK_ID: &str = "febded480d65b167424e64e59f5e1b3e";

fn bytes(hex: &str) -> Vec<u8> {
    let hex: String = hex.split_whitespace().collect();
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn reference() -> IdentityPublic {
    IdentityPublic::from_bytes(bytes(REFERENCE).try_into().unwrap()).unwrap()
}

fn parse(raw: &[u8]) -> Packet<'_> {
    Packet::parse(raw, MTU).unwrap()
}

/// `packet` with its payload replaced.
fn with<'a>(packet: &Packet<'a>, payload: &'a [u8]) -> Packet<'a> {
    Packet { payload, ..*packet }
}

#[test]
fn the_link_id_leaves_the_signalling_out() {
    let raw = bytes(REFERENCE_REQUEST);
    let request = parse(&raw);
    assert_eq!(request.payload.len(), LINK_REQUEST_LEN + 3);
    let id = LinkId::of_request(&request);
    assert_eq!(id.as_bytes().to_vec(), bytes(REFERENCE_LINK_ID));
    // The same keys without signalling name the same link.
    let bare = with(&request, &request.payload[..LINK_REQUEST_LEN]);
    assert_eq!(LinkId::of_request(&bare), id);
}

#[test]
fn a_reference_proof_with_signalling_proves_its_link() {
    let request_raw = bytes(KOUNELI_REQUEST);
    let id = LinkId::of_request(&parse(&request_raw));
    let proof_raw = bytes(REFERENCE_PROOF);
    let proof = parse(&proof_raw);
    assert_eq!(proof.destination, id.destination());
    assert_eq!(proof.payload.len(), LINK_PROOF_LEN + 3);
    assert!(proves_link(id, &reference(), &proof));
    // The signature covers the signalling, and nothing may follow it.
    let mut changed = proof.payload.to_vec();
    *changed.last_mut().unwrap() ^= 1;
    assert!(!proves_link(id, &reference(), &with(&proof, &changed)));
    let without = &proof.payload[..LINK_PROOF_LEN];
    assert!(!proves_link(id, &reference(), &with(&proof, without)));
    let mut longer = proof.payload.to_vec();
    longer.push(0);
    assert!(!proves_link(id, &reference(), &with(&proof, &longer)));
}

/// A request from fresh keys to `destination`, with `signalling` appended.
fn request_with(pending: &PendingLink, signalling: &[u8]) -> Vec<u8> {
    let request = pending.request();
    let mut payload = request.payload.to_vec();
    payload.extend_from_slice(signalling);
    with(&request, &payload).encode(MTU).unwrap()
}

fn pair() -> (IdentityKeys, Destination, PendingLink) {
    let keys = IdentityKeys::generate().unwrap();
    let destination = Destination::from_bytes([3; 16]);
    let pending = PendingLink::initiate(destination, &keys.public(), 0).unwrap();
    (keys, destination, pending)
}

#[test]
fn a_request_with_signalling_gets_a_proof_with_amis_and_opens_the_link() {
    let (keys, destination, mut pending) = pair();
    let raw = request_with(&pending, &[0x20, 0x40, 0x00]);
    let (_, proof) = respond(&keys, destination, &parse(&raw), 0).unwrap();
    let proof = proof.packet();
    assert_eq!(proof.payload.len(), LINK_PROOF_LEN + 3);
    assert_eq!(proof.payload[LINK_PROOF_LEN..], [0x20, 0x01, 0xf4]);
    assert!(proves_link(pending.link_id(), &keys.public(), &proof));
    assert!(pending.accept_proof(&proof, 1).is_ok());
}

#[test]
fn a_request_without_signalling_gets_a_proof_without() {
    let (keys, destination, mut pending) = pair();
    let (_, proof) = respond(&keys, destination, &pending.request(), 0).unwrap();
    let proof = proof.packet();
    assert_eq!(proof.payload.len(), LINK_PROOF_LEN);
    assert!(pending.accept_proof(&proof, 1).is_ok());
    assert_eq!(pending.request().payload.len(), LINK_REQUEST_LEN);
}

#[test]
fn signalling_kouneli_cant_honour_is_refused() {
    // Mode 1 with an MTU of at least 500 is all Kouneli takes.
    let (keys, destination, pending) = pair();
    for signalling in [
        &[0x40, 0x01, 0xf4][..],
        &[0x00, 0x01, 0xf4],
        &[0x20, 0x01, 0xf3],
        &[0x20, 0x00],
        &[0x20, 0x01, 0xf4, 0x00],
    ] {
        let raw = request_with(&pending, signalling);
        assert!(
            respond(&keys, destination, &parse(&raw), 0).is_err(),
            "{signalling:?}"
        );
    }
    for signalling in [&[0x20, 0x01, 0xf4][..], &[0x3f, 0xff, 0xff]] {
        let raw = request_with(&pending, signalling);
        assert!(
            respond(&keys, destination, &parse(&raw), 0).is_ok(),
            "{signalling:?}"
        );
    }
}

#[test]
fn a_signed_proof_with_signalling_kouneli_cant_honour_is_refused_by_the_ends_only() {
    // The responder signs an MTU of 499: the signature holds, so a relay
    // passes it (the ends judge the MTU), but the initiator refuses it.
    let (keys, destination, mut pending) = pair();
    let raw = request_with(&pending, &[0x20, 0x40, 0x00]);
    let (_, proof) = respond(&keys, destination, &parse(&raw), 0).unwrap();
    let proof = proof.packet();
    let key = &proof.payload[64..96];
    let small = [0x20, 0x01, 0xf3];
    let mut signed = pending.link_id().as_bytes().to_vec();
    signed.extend_from_slice(key);
    signed.extend_from_slice(&keys.public().ed25519().to_bytes());
    signed.extend_from_slice(&small);
    let mut payload = keys.ed25519().sign(&signed).to_bytes().to_vec();
    payload.extend_from_slice(key);
    payload.extend_from_slice(&small);
    let resigned = with(&proof, &payload);
    assert!(proves_link(pending.link_id(), &keys.public(), &resigned));
    assert_eq!(
        pending.accept_proof(&resigned, 1).err(),
        Some(kouneli_link::LinkError::Malformed)
    );
    // A changed byte breaks the signature for relays and ends alike.
    let mut changed = proof.payload.to_vec();
    changed[LINK_PROOF_LEN + 2] = 0x00;
    assert!(!proves_link(
        pending.link_id(),
        &keys.public(),
        &with(&proof, &changed)
    ));
    assert!(pending.accept_proof(&proof, 1).is_ok());
}

#[test]
fn only_a_request_of_exactly_two_keys_and_signalling_has_its_signalling_left_out() {
    // A 68-byte request is named by its whole hash, as any other shape is.
    let (_, _, pending) = pair();
    let raw = request_with(&pending, &[0x20, 0x40, 0x00, 0x00]);
    let longer = parse(&raw);
    let whole = kouneli_wire::packet_hash(&longer);
    assert_eq!(LinkId::of_request(&longer).as_bytes()[..], whole[..16]);
    assert_ne!(LinkId::of_request(&longer), pending.link_id());
}
