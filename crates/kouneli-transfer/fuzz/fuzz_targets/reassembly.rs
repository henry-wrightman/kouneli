//! A real transfer from one peer, interleaved with arbitrary frames from
//! three others, fed to reassembly with small limits (invariants WIRE-1,
//! RES-1, RES-2): never panics, never holds more than its limits, never drops
//! the real transfer, which stays within its share (D146), delivers it byte
//! for byte, and frees everything once the rest stall.

#![no_main]

use kouneli_transfer::{Delivered, Outgoing, Reassembly, TransferLimits};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&size, data)) = data.split_first() else {
        return;
    };
    // At most 765 bytes: within the real peer's share of 768 below.
    let payload: Vec<u8> = data.iter().copied().cycle().take(usize::from(size) * 3).collect();
    let mut real = Outgoing::new(1, payload.clone()).unwrap();
    // Four peers share 3,072 bytes, which the others' 3 × 1,024 can fill.
    let limits = TransferLimits::new(2, 4, 1_024, 1_024, 3_072);
    let mut table: Reassembly<u8> = Reassembly::with_limits(limits);
    let mut delivered = false;
    let mut now = 0_u64;
    // Junk frames are: a peer byte, a length byte, then that many bytes.
    let mut rest = data;
    loop {
        if let Some(frame) = real.next_frame() {
            match table.receive(0, &frame, now) {
                Ok(Some(Delivered::Transfer { id: 1, payload: got })) => {
                    assert_eq!(got, payload);
                    delivered = true;
                }
                Ok(None) => {}
                other => panic!("the real transfer was refused: {other:?}"),
            }
        }
        let Some((&peer, after)) = rest.split_first() else {
            break;
        };
        let Some((&len, after)) = after.split_first() else {
            break;
        };
        let len = usize::from(len).min(after.len());
        let (junk, after) = after.split_at(len);
        let _ = table.receive(1 + peer % 3, junk, now);
        assert!(table.len() <= 4);
        assert!(table.reserved_bytes() <= 3_072);
        assert!(table.take_dropped().iter().all(|&(p, _)| p != 0));
        now = now.saturating_add(1_000);
        rest = after;
    }
    while let Some(frame) = real.next_frame() {
        if let Ok(Some(Delivered::Transfer { payload: got, .. })) = table.receive(0, &frame, now) {
            assert_eq!(got, payload);
            delivered = true;
        }
    }
    assert!(delivered);
    table.poll(now.saturating_add(u64::MAX / 2));
    assert!(table.is_empty());
    assert_eq!(table.reserved_bytes(), 0);
});
