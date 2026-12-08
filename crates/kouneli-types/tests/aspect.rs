//! Application names with aspects (spec §5), such as `ithrane.zone.ab12`.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_types::{ASPECT_MAX_LEN, Aspect, AspectError};

#[test]
fn accepts_an_app_name_with_aspects() {
    let aspect = Aspect::new("ithrane.zone.ab12").unwrap();
    assert_eq!(aspect.as_str(), "ithrane.zone.ab12");
    assert_eq!(aspect.app_name(), "ithrane");
    assert_eq!(aspect.aspects().collect::<Vec<_>>(), ["zone", "ab12"]);
}

#[test]
fn accepts_an_app_name_alone() {
    let aspect = Aspect::new("lxmf").unwrap();
    assert_eq!(aspect.app_name(), "lxmf");
    assert_eq!(aspect.aspects().count(), 0);
}

#[test]
fn accepts_underscores_and_hyphens() {
    assert!(Aspect::new("my_app.sub-part.X9").is_ok());
}

#[test]
fn rejects_an_empty_name() {
    assert_eq!(Aspect::new(""), Err(AspectError::Empty));
}

#[test]
fn rejects_empty_components() {
    for name in [".", ".a", "a.", "a..b"] {
        assert_eq!(
            Aspect::new(name),
            Err(AspectError::EmptyComponent),
            "{name}"
        );
    }
}

#[test]
fn rejects_bytes_outside_the_allowed_set() {
    for name in ["a b", "a/b", "caf\u{e9}", "a\0b", "a.b\n"] {
        assert_eq!(Aspect::new(name), Err(AspectError::InvalidByte), "{name:?}");
    }
}

#[test]
fn accepts_the_maximum_length_and_rejects_one_more() {
    let longest = "a".repeat(ASPECT_MAX_LEN);
    assert!(Aspect::new(&longest).is_ok());
    let too_long = "a".repeat(ASPECT_MAX_LEN + 1);
    assert_eq!(Aspect::new(&too_long), Err(AspectError::TooLong));
}

#[test]
fn length_counts_dots_and_is_checked_before_bytes() {
    // 64 + 1 + 63 = 128 bytes, dots included.
    let dotted = format!("{}.{}", "a".repeat(64), "b".repeat(63));
    assert!(Aspect::new(&dotted).is_ok());
    let dotted_too_long = format!("{dotted}c");
    assert_eq!(Aspect::new(&dotted_too_long), Err(AspectError::TooLong));
    let long_and_invalid = format!("{} ", "a".repeat(ASPECT_MAX_LEN));
    assert_eq!(Aspect::new(&long_and_invalid), Err(AspectError::TooLong));
}

#[test]
fn errors_explain_themselves() {
    let message = AspectError::TooLong.to_string();
    assert!(message.contains(&ASPECT_MAX_LEN.to_string()), "{message}");
}

#[test]
fn every_byte_is_accepted_only_if_allowed() {
    for byte in 0..=u8::MAX {
        // A dot between two letters is a separator, so `a.b` is valid too.
        let allowed = byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte == b'.';
        let name = [b'a', byte, b'b'];
        let result = core::str::from_utf8(&name).map(Aspect::new);
        match result {
            Ok(Ok(_)) => assert!(allowed, "{byte:#04x} was accepted"),
            Ok(Err(error)) => {
                assert!(!allowed, "{byte:#04x}");
                assert_eq!(error, AspectError::InvalidByte, "{byte:#04x}");
            }
            // Not UTF-8 on its own: a lone byte of 0x80 or above.
            Err(_) => assert!(byte >= 0x80, "{byte:#04x}"),
        }
    }
}
