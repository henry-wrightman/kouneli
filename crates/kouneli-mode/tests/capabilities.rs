//! The capability field in announces (spec §11, ADR 0013): what a node
//! offers, and how a peer reads it.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_mode::{
    Capabilities, FIELD_LEN, Peers, VERSION, after_field, field, opens_with_field, read_field,
};
use kouneli_types::IdentityHash;

#[test]
fn the_field_is_a_zero_kouneli_the_version_and_the_bits_most_significant_first() {
    let bits = Capabilities::from_bits(0x0102);
    assert_eq!(field(bits), [0x00, b'a', b'm', b'i', VERSION, 0x01, 0x02]);
    assert_eq!(FIELD_LEN, 7);
    assert_eq!(VERSION, 1);
}

#[test]
fn a_peer_offers_what_the_field_at_the_start_of_its_app_data_says() {
    let mut app_data = field(Capabilities::GROUPS).to_vec();
    assert_eq!(read_field(&app_data), Capabilities::GROUPS);
    // Anything after the field, such as a stamp later, is left alone.
    app_data.extend_from_slice(&[0xc1; 18]);
    assert_eq!(read_field(&app_data), Capabilities::GROUPS);
}

#[test]
fn app_data_without_the_field_means_nothing_is_offered() {
    let mut late = vec![1];
    late.extend_from_slice(&field(Capabilities::GROUPS));
    let mut wrong = field(Capabilities::GROUPS);
    wrong[0] = b'x';
    let cases: [&[u8]; 4] = [&[], &field(Capabilities::GROUPS)[..6], &wrong, &late];
    for app_data in cases {
        assert_eq!(read_field(app_data), Capabilities::NONE, "{app_data:?}");
    }
}

#[test]
fn unknown_bits_are_ignored_and_another_version_means_none() {
    let mut app_data = field(Capabilities::from_bits(0xffff));
    let offered = read_field(&app_data);
    assert!(offered.contains(Capabilities::GROUPS));
    for version in [0, VERSION + 1, 0xff] {
        app_data[4] = version;
        assert_eq!(
            read_field(&app_data),
            Capabilities::NONE,
            "version {version}"
        );
    }
}

#[test]
fn capabilities_combine_and_test_by_bit() {
    let none = Capabilities::NONE;
    assert!(none.is_empty() && !none.contains(Capabilities::GROUPS));
    let groups = none.with(Capabilities::GROUPS);
    assert!(!groups.is_empty() && groups.contains(Capabilities::GROUPS));
    assert_eq!(groups.bits(), 1);
    assert_eq!(Capabilities::from_bits(0x0102).bits(), 0x0102);
    // Offering a bit twice still offers it.
    assert_eq!(groups.with(Capabilities::GROUPS), Capabilities::GROUPS);
}

#[test]
fn kouneli_node_is_announced_every_6_hours() {
    assert_eq!(kouneli_mode::NODE_ANNOUNCE_INTERVAL.as_secs(), 21_600);
    assert_eq!(kouneli_mode::NODE_ASPECT, "ami.node");
}

fn peer(byte: u8) -> IdentityHash {
    IdentityHash::from_bytes([byte; 16])
}

#[test]
fn the_newest_announce_says_what_a_peer_offers() {
    let mut peers = Peers::new();
    assert!(peers.is_empty());
    assert_eq!(peers.get(&peer(1)), Capabilities::NONE);
    assert_eq!(peers.emission(&peer(1)), None);
    peers.observe(peer(1), 10, Capabilities::GROUPS);
    assert_eq!(peers.emission(&peer(1)), Some(10));
    assert!(!peers.is_empty());
    assert_eq!(peers.get(&peer(1)), Capabilities::GROUPS);
    // An older announce can't roll it back; a newer one can.
    peers.observe(peer(1), 9, Capabilities::NONE);
    assert_eq!(peers.get(&peer(1)), Capabilities::GROUPS);
    assert_eq!(peers.emission(&peer(1)), Some(10));
    peers.observe(peer(1), 11, Capabilities::NONE);
    assert_eq!(peers.get(&peer(1)), Capabilities::NONE);
    // On a tie, the one heard last counts.
    peers.observe(peer(1), 11, Capabilities::GROUPS);
    assert_eq!(peers.get(&peer(1)), Capabilities::GROUPS);
}

#[test]
fn res_1_the_peer_table_forgets_the_least_recently_heard_first() {
    let mut peers = Peers::with_max(2);
    peers.observe(peer(1), 1, Capabilities::GROUPS);
    peers.observe(peer(2), 1, Capabilities::GROUPS);
    // Hearing peer 1 again makes peer 2 the oldest.
    peers.observe(peer(1), 2, Capabilities::GROUPS);
    peers.observe(peer(3), 1, Capabilities::GROUPS);
    assert_eq!(peers.len(), 2);
    assert_eq!(peers.get(&peer(2)), Capabilities::NONE);
    assert_eq!(peers.get(&peer(1)), Capabilities::GROUPS);
    assert_eq!(peers.get(&peer(3)), Capabilities::GROUPS);
    for byte in 4..=100 {
        peers.observe(peer(byte), 1, Capabilities::GROUPS);
        assert!(peers.len() <= 2);
    }
}

#[test]
fn res_1_the_default_bound_is_one_per_known_destination() {
    assert_eq!(Peers::new().max(), kouneli_mode::PEERS_MAX);
    assert_eq!(kouneli_mode::PEERS_MAX, 16_384);
}

#[test]
fn readers_strip_the_field_of_any_version_and_keep_the_rest() {
    let mut app_data = field(Capabilities::GROUPS).to_vec();
    app_data.extend_from_slice(b"binding");
    assert_eq!(after_field(&app_data), b"binding");
    app_data[4] = 9; // a version this reader doesn't know: still 7 bytes (ADR 0018)
    assert_eq!(after_field(&app_data), b"binding");
    assert_eq!(after_field(b"no field here"), b"no field here");
    assert_eq!(after_field(&[0x00, b'a', b'm']), [0x00, b'a', b'm']);
    assert_eq!(after_field(&[0x00, b'a', b'm', b'i', 1]), b"", "cut short");
    assert_eq!(
        after_field(&field(Capabilities::GROUPS)),
        b"",
        "the field alone"
    );
}

#[test]
fn data_opens_with_the_field_when_its_first_4_bytes_are_the_magic() {
    assert!(opens_with_field(&[0x00, b'a', b'm', b'i']));
    assert!(opens_with_field(&field(Capabilities::NONE)));
    for data in [
        &b""[..],
        &[0x00, b'a', b'm'],
        &[0x01, b'a', b'm', b'i'],
        b"ami",
    ] {
        assert!(!opens_with_field(data), "{data:?}");
    }
}
