//! The listed peers' blocks and their parser (ADR 0017 decision 3).

use std::net::IpAddr;

use super::{PEERS_MAX, PeerList, PeerListError};

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[test]
fn blocks_hold_exactly_their_prefix() {
    let list = PeerList::parse("10.1.0.0/16\n2001:db8:1::/48\n").unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.contains(ip("10.1.0.0")) && list.contains(ip("10.1.255.255")));
    assert!(!list.contains(ip("10.0.255.255")) && !list.contains(ip("10.2.0.0")));
    assert!(list.contains(ip("2001:db8:1:ffff:ffff:ffff:ffff:ffff")));
    assert!(!list.contains(ip("2001:db8:0:ffff::")) && !list.contains(ip("2001:db8:2::")));
}

#[test]
fn a_bare_address_is_that_address_alone() {
    let list = PeerList::parse("192.0.2.7\n2001:db8::7").unwrap();
    assert!(list.contains(ip("192.0.2.7")) && !list.contains(ip("192.0.2.8")));
    assert!(list.contains(ip("2001:db8::7")) && !list.contains(ip("2001:db8::6")));
}

#[test]
fn comments_blank_lines_and_spaces_around_are_skipped() {
    let text = "# validators\n\n  10.0.0.0/8  # zone a\n\t\n# end";
    let list = PeerList::parse(text).unwrap();
    assert_eq!(list.len(), 1);
    assert!(!list.is_empty() && list.contains(ip("10.200.0.1")));
    assert!(PeerList::parse("").unwrap().is_empty());
}

#[test]
fn an_ipv4_block_holds_mapped_addresses_and_no_ipv6_ones() {
    let list = PeerList::parse("0.0.0.0/0").unwrap();
    assert!(list.contains(ip("198.51.100.1")));
    assert!(
        list.contains(ip("::ffff:198.51.100.1")),
        "as a dual-stack listener reports it"
    );
    assert!(!list.contains(ip("2001:db8::1")) && !list.contains(ip("::1")));
    let v6 = PeerList::parse("2001:db8::/32").unwrap();
    assert!(
        !v6.contains(ip("32.1.13.184")),
        "the same leading bits, as IPv4"
    );
}

#[test]
fn an_ipv6_block_of_everything_holds_everything() {
    let list = PeerList::parse("::/0").unwrap();
    assert!(list.contains(ip("2001:db8::1")) && list.contains(ip("10.0.0.1")));
}

#[test]
fn malformed_lines_are_refused_with_their_number() {
    let cases = [
        "10.0.0.0/33",
        "2001:db8::/129",
        "10.0.0.0/",
        "10.0.0.0/+8",
        "10.0.0.0/08x",
        "10.0.0.0 /8",
        "10.0.0/8",
        "/8",
        "example.com",
        "10.0.0.0/8/8",
        "10.0.0.0/0008",
    ];
    for case in cases {
        let text = format!("# first\n10.0.0.0/8\n{case}\n");
        assert_eq!(
            PeerList::parse(&text),
            Err(PeerListError::Malformed { line: 3 }),
            "{case}"
        );
    }
}

#[test]
fn a_block_with_host_bits_set_is_refused() {
    assert_eq!(
        PeerList::parse("10.0.0.1/8"),
        Err(PeerListError::HostBits { line: 1 })
    );
    assert_eq!(
        PeerList::parse("\n2001:db8::1/64"),
        Err(PeerListError::HostBits { line: 2 })
    );
    assert!(PeerList::parse("10.0.0.1/32\n2001:db8::1/128").is_ok());
}

#[test]
fn at_most_256_blocks() {
    let blocks: Vec<String> = (0..=PEERS_MAX)
        .map(|n| format!("10.{}.{}.0/24", n / 256, n % 256))
        .collect();
    let full = blocks.get(..PEERS_MAX).unwrap().join("\n");
    assert_eq!(PeerList::parse(&full).unwrap().len(), PEERS_MAX);
    assert_eq!(
        PeerList::parse(&blocks.join("\n")),
        Err(PeerListError::TooMany { max: PEERS_MAX })
    );
}

#[test]
fn errors_say_what_is_wrong() {
    let text = |error: PeerListError| error.to_string();
    assert_eq!(
        text(PeerListError::Malformed { line: 4 }),
        "line 4: not an address or a block"
    );
    assert_eq!(
        text(PeerListError::HostBits { line: 2 }),
        "line 2: the address has bits set past the prefix"
    );
    assert_eq!(
        text(PeerListError::TooMany { max: 256 }),
        "more than 256 blocks"
    );
}
