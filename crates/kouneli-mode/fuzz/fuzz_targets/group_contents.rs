//! A group packet's contents, from any bytes (ADR 0016 decision 3): parsing
//! never panics, and what parses encodes back to exactly the same bytes.
//! The input, read as counters, also drives a replay window, which takes no
//! counter twice.

#![no_main]

use kouneli_mode::{GroupContents, ReplayWindow};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(contents) = GroupContents::parse(data) {
        assert_eq!(contents.encode().as_deref(), Ok(data));
    }
    let mut window = ReplayWindow::new();
    let mut taken = std::collections::BTreeSet::new();
    for chunk in data.chunks_exact(8) {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(chunk);
        let counter = u64::from_be_bytes(bytes);
        if window.take(counter) {
            assert!(taken.insert(counter), "{counter} taken twice");
        }
    }
});
