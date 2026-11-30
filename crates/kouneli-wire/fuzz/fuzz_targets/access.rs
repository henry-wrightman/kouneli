//! Interface access codes (spec §6, ADR 0017 decision 5). The first byte
//! picks a code length; the rest is read both as a received frame, which
//! must open or be refused without panicking, and as a packet to send,
//! which, once sealed, must open to itself, and from 8 bytes up not under a
//! different code.

#![no_main]

use kouneli_types::limits::MTU;
use kouneli_wire::{ACCESS_CODE_MAX, ACCESS_FLAG, AccessCode, AccessError};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&pick, rest)) = data.split_first() else {
        return;
    };
    let len = usize::from(pick) % ACCESS_CODE_MAX + 1;
    let Ok(code) = AccessCode::new(Some("fuzz"), Some("zone"), len) else {
        return;
    };
    if let Ok(packet) = code.open(rest) {
        assert_eq!(packet.len(), rest.len() - len);
        assert_eq!(packet.first().map(|b| b & ACCESS_FLAG), Some(0));
        assert_eq!(code.seal(&packet).ok().as_deref(), Some(rest));
    }
    let mut packet = rest.to_vec();
    if let Some(first) = packet.first_mut() {
        *first &= !ACCESS_FLAG;
    }
    match code.seal(&packet) {
        Ok(sealed) => {
            assert!(packet.len() > 2 && packet.len() <= MTU);
            assert_eq!(sealed.len(), packet.len() + len);
            assert_eq!(code.open(&sealed).ok(), Some(packet));
            // A shorter code matches another key's by chance too often.
            if len >= 8 {
                let other = AccessCode::new(Some("fuzz"), Some("other"), len);
                assert_eq!(other.map(|o| o.open(&sealed)).ok(), Some(Err(AccessError::Invalid)));
            }
        }
        Err(error) => assert!(matches!(error, AccessError::Short | AccessError::TooLong)),
    }
});
