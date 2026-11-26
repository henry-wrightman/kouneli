//! The capability field read from any app data (spec §11, ADR 0013): it
//! never panics, and what it reads writes back as the same field.

#![no_main]

use kouneli_mode::{FIELD_LEN, field, read_field};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let offered = read_field(data);
    if offered.is_empty() {
        return;
    }
    assert_eq!(data.get(..FIELD_LEN), Some(&field(offered)[..]));
    assert_eq!(read_field(&field(offered)), offered);
});
