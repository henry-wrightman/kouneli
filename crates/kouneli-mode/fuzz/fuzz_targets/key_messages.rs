//! The key message and the key-accepted message, from any bytes (ADR 0016):
//! opening never panics, refuses anything not exactly one type's length,
//! and refuses a message whose signature doesn't verify, which random bytes
//! all but never make. Each input is also tried behind a valid header of
//! each type, so the body parsing runs on every input.

#![no_main]

use kouneli_mode::{Header, KEY_ACCEPTED, KEY_MESSAGE, KeyAccepted, KeyMessage};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    check(data);
    for kind in [KEY_MESSAGE, KEY_ACCEPTED] {
        let mut framed = Header::new(kind).encode().to_vec();
        framed.extend_from_slice(data);
        check(&framed);
    }
});

fn check(message: &[u8]) {
    if let Ok(opened) = KeyMessage::open(message) {
        assert_eq!(message.len(), KeyMessage::LEN);
        let _ = opened.sender_destination();
    }
    if let Ok(opened) = KeyAccepted::open(message) {
        assert_eq!(message.len(), KeyAccepted::LEN);
        let _ = opened.member_destination();
    }
}
