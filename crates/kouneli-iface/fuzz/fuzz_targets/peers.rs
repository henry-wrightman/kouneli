//! A listener's peer list (ADR 0017 decision 3) parsed from arbitrary text:
//! it never panics, holds at most `PEERS_MAX` blocks, and a list parsed
//! with an extra comment or blank line is the same list.

#![no_main]

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use kouneli_iface::{PEERS_MAX, PeerList};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let Ok(list) = PeerList::parse(&text) else {
        return;
    };
    assert!(list.len() <= PEERS_MAX);
    let padded = format!("# a comment\n\n{text}\n");
    assert_eq!(PeerList::parse(&padded), Ok(list.clone()));
    // Looking up any address is total; take a few from the input.
    let bytes: [u8; 16] = core::array::from_fn(|i| data.get(i).copied().unwrap_or(0));
    let v6 = Ipv6Addr::from(bytes);
    let [a, b, c, d, ..] = bytes;
    let v4 = Ipv4Addr::new(a, b, c, d);
    for address in [IpAddr::V6(v6), IpAddr::V4(v4), IpAddr::V6(v4.to_ipv6_mapped())] {
        let _ = list.contains(address);
    }
    assert_eq!(
        list.contains(IpAddr::V4(v4)),
        list.contains(IpAddr::V6(v4.to_ipv6_mapped())),
        "a mapped address is its IPv4 address"
    );
});
