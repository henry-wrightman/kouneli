//! The header every Kouneli-mode message starts with (spec §11, ADR 0013): a
//! version byte, then a type byte.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_mode::{HEADER_LEN, Header, HeaderError, MESSAGE_VERSION, MessageKind};

#[test]
fn a_header_is_the_version_then_the_type() {
    assert_eq!(MessageKind::from_byte(7).byte(), 7);
    let written = Header::new(MessageKind::from_byte(7)).encode();
    assert_eq!(written, [MESSAGE_VERSION, 7]);
    assert_eq!(HEADER_LEN, 2);
    let mut message = written.to_vec();
    message.extend_from_slice(b"body");
    let (header, body) = Header::parse(&message).unwrap();
    assert_eq!(header.kind(), MessageKind::from_byte(7));
    assert_eq!(body, b"body");
}

#[test]
fn a_short_message_or_another_version_is_refused() {
    assert_eq!(Header::parse(&[]), Err(HeaderError::Short));
    assert_eq!(Header::parse(&[MESSAGE_VERSION]), Err(HeaderError::Short));
    for version in [0, MESSAGE_VERSION + 1, 0xff] {
        let message = [version, 1, 2];
        assert_eq!(Header::parse(&message), Err(HeaderError::Version(version)));
    }
}

#[test]
fn version_1_defines_the_key_and_key_accepted_messages_only() {
    // Group delivery's stage 2 (ADR 0016).
    for byte in 0..=u8::MAX {
        assert_eq!(
            MessageKind::from_byte(byte).is_known(),
            matches!(byte, 1 | 2),
            "{byte}"
        );
    }
}
