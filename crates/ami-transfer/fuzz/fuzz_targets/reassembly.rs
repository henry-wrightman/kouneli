//! Arbitrary frames from a few peers fed to reassembly with small limits
//! (invariants WIRE-1, RES-1): never panics, never holds more than its
//! limits, and frees everything once the transfers stall.

#![no_main]

use ami_transfer::{Reassembly, STALL_US, TransferLimits};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = TransferLimits::new(2, 3, 1_000, 2_000);
    let mut table: Reassembly<u8> = Reassembly::with_limits(limits);
    let mut now = 0_u64;
    // Each frame is: a peer byte, a length byte, then that many bytes.
    let mut rest = data;
    while let Some((&peer, after)) = rest.split_first() {
        let Some((&len, after)) = after.split_first() else {
            break;
        };
        let len = usize::from(len).min(after.len());
        let (frame, after) = after.split_at(len);
        let _ = table.receive(peer % 4, frame, now);
        assert!(table.len() <= 3);
        assert!(table.reserved_bytes() <= 2_000);
        now = now.saturating_add(1_000);
        rest = after;
    }
    table.poll(now.saturating_add(STALL_US));
    assert!(table.is_empty());
    assert_eq!(table.reserved_bytes(), 0);
});
