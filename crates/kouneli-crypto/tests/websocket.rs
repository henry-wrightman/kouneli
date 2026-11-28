//! The WebSocket handshake's accept hash (RFC 6455 §4.2.2, D81): SHA-1 of
//! the browser's key and the protocol's fixed GUID. Not protocol crypto.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::hex_array;
use kouneli_crypto::{SHA1_LEN, websocket_accept};

#[test]
fn the_accept_hash_matches_rfc_6455s_example() {
    // RFC 6455 §1.3: this key's accept value is s3pPLMBiTxaQ9kYGzzhZRbK+xOo=.
    let expected: [u8; SHA1_LEN] = hex_array("b37a4f2cc0624f1690f64606cf385945b2bec4ea");
    assert_eq!(websocket_accept(b"dGhlIHNhbXBsZSBub25jZQ=="), expected);
}

#[test]
fn the_key_is_hashed_as_given() {
    let one = websocket_accept(b"AAAAAAAAAAAAAAAAAAAAAA==");
    let two = websocket_accept(b"AQAAAAAAAAAAAAAAAAAAAA==");
    assert_ne!(one, two);
    assert_eq!(one, websocket_accept(b"AAAAAAAAAAAAAAAAAAAAAA=="));
}
