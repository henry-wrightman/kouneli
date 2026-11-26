//! The header of a message to ami.node, from any bytes (spec §11, ADR
//! 0013): it never panics, and a header it reads writes back as the bytes
//! it read, with the rest left as the body.

#![no_main]

use kouneli_mode::{HEADER_LEN, Header};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok((header, body)) = Header::parse(data) else {
        return;
    };
    assert_eq!(data.get(..HEADER_LEN), Some(&header.encode()[..]));
    assert_eq!(data.get(HEADER_LEN..), Some(body));
});
