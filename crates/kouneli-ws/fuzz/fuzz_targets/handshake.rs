//! A connection's first bytes, read as an upgrade request (ADR 0014, D113):
//! it never panics; it waits only while no request has ended and one can
//! still end within the limit; it refuses only once one has ended or none
//! can; a request it takes ended within the bytes given and the limit, and
//! was waited for until then; and every answer is a status line.

#![no_main]

use kouneli_ws::{Origins, REQUEST_MAX, read_upgrade};
use libfuzzer_sys::fuzz_target;

/// Whether a request in `data` has ended within the limit.
fn ended(data: &[u8]) -> bool {
    let scanned = &data[..data.len().min(REQUEST_MAX)];
    scanned.windows(4).any(|w| w == b"\r\n\r\n")
}

fuzz_target!(|data: &[u8]| {
    let listed = Origins::listed(["https://zone.example"]).unwrap();
    for origins in [Origins::loopback(), listed] {
        match read_upgrade(data, &origins) {
            Ok(Some((upgrade, len))) => {
                assert!(len <= data.len() && len <= REQUEST_MAX);
                assert!(origins.allows(upgrade.origin()));
                assert!(upgrade.response().starts_with(b"HTTP/1.1 101 "));
                // The same bytes arriving one short of its end: it waits.
                let short = len.saturating_sub(1);
                assert!(matches!(read_upgrade(&data[..short], &origins), Ok(None)));
                let again = read_upgrade(&data[..len], &origins);
                assert_eq!(again, Ok(Some((upgrade, len))));
            }
            Ok(None) => assert!(data.len() < REQUEST_MAX && !ended(data)),
            Err(refusal) => {
                assert!(ended(data) || data.len() >= REQUEST_MAX);
                assert!(refusal.response().starts_with(b"HTTP/1.1 4"));
            }
        }
    }
});
