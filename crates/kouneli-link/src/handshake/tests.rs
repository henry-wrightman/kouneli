//! The handshake with keys chosen by the test, so the derivation and the
//! RTT encoding are checked independently of both ends.

use kouneli_crypto::{Ed25519Secret, TokenKey, X25519Secret, decrypt_token};
use kouneli_types::Destination;
use kouneli_wire::IdentityKeys;

use super::{PendingLink, answer, parse_request, rtt_plaintext};

fn secret(byte: u8) -> X25519Secret {
    X25519Secret::from_bytes([byte; 32])
}

#[test]
fn the_link_key_is_hkdf_over_the_fresh_keys_salted_with_the_link_id() {
    let identity = IdentityKeys::from_secrets(secret(1), Ed25519Secret::from_bytes(&[2; 32]));
    let signing = Ed25519Secret::from_bytes(&[5; 32]);
    let destination = Destination::from_bytes([6; 16]);
    let mut pending =
        PendingLink::with_keys(secret(3), signing, destination, &identity.public(), 0);
    let initiator = parse_request(pending.request().payload).unwrap();
    let id = pending.link_id();
    let (_, proof) = answer(&identity, id, &initiator, secret(4), 0).unwrap();
    let (_, rtt) = pending.accept_proof(&proof.packet(), 1_500_000).unwrap();
    let shared = secret(3).diffie_hellman(&secret(4).public_key()).unwrap();
    let key = TokenKey::derive(shared.as_bytes(), Some(id.as_bytes()), &[]).unwrap();
    let plaintext = decrypt_token(&key, rtt.packet().payload).unwrap();
    assert_eq!(plaintext, rtt_plaintext(1_500_000));
}

fn float(bytes: &[u8]) -> f64 {
    assert_eq!(bytes.len(), 9);
    assert_eq!(bytes[0], 0xcb);
    f64::from_be_bytes(bytes[1..].try_into().unwrap())
}

#[test]
fn the_rtt_is_sent_in_seconds() {
    assert_eq!(
        float(&rtt_plaintext(1_500_000)).to_bits(),
        1.5_f64.to_bits()
    );
    assert_eq!(float(&rtt_plaintext(0)).to_bits(), 0.0_f64.to_bits());
}

#[test]
fn a_huge_rtt_is_clamped() {
    let max = f64::from(u32::MAX) / 1_000_000.0;
    assert_eq!(float(&rtt_plaintext(u64::MAX)).to_bits(), max.to_bits());
}
