//! Packet sizes (spec §6, ADR 0004) and the hard caps every table and queue
//! stays within (spec §2, invariant RES-1, decision register D8).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

// How the sizes and caps relate to each other is checked at compile time in
// `limits.rs` itself.

use kouneli_types::limits;

#[test]
fn packet_sizes_match_the_pinned_reference() {
    assert_eq!(limits::MTU, 500);
    assert_eq!(limits::PLAIN_MDU, 464);
    assert_eq!(limits::ENCRYPTED_MDU, 383);
    assert_eq!(limits::MAX_HOPS, 128);
}

#[test]
fn every_table_and_queue_has_a_nonzero_cap() {
    let caps = [
        limits::PATH_TABLE_MAX,
        limits::KNOWN_IDENTITIES_MAX,
        limits::ANNOUNCE_CACHE_MAX,
        limits::SEEN_PACKETS_MAX,
        limits::PENDING_PATH_REQUESTS_MAX,
        limits::LINK_TABLE_MAX,
        limits::RATE_LIMIT_ENTRIES_MAX,
        limits::OUTBOUND_QUEUE_PER_CLASS,
        limits::INBOUND_STREAM_DEFAULT,
        limits::INBOUND_TOTAL_BYTES_MAX,
        limits::TRANSFERS_PER_PEER_MAX,
        limits::TRANSFERS_TOTAL_MAX,
        limits::TRANSFERS_SENDING_MAX,
        limits::TRANSFER_BYTES_MAX,
        limits::TRANSFER_TOTAL_BYTES_MAX,
    ];
    assert!(caps.iter().all(|&cap| cap > 0), "{caps:?}");
}

#[test]
fn caps_match_the_decision_register() {
    // Decision register D8. Changing a cap means changing D8 too.
    assert_eq!(limits::PATH_TABLE_MAX, 16_384);
    assert_eq!(limits::KNOWN_IDENTITIES_MAX, 16_384);
    assert_eq!(limits::ANNOUNCE_CACHE_MAX, 16_384);
    assert_eq!(limits::SEEN_PACKETS_MAX, 65_536);
    assert_eq!(limits::PENDING_PATH_REQUESTS_MAX, 1_024);
    assert_eq!(limits::LINK_TABLE_MAX, 1_024);
    assert_eq!(limits::RATE_LIMIT_ENTRIES_MAX, 16_384);
    assert_eq!(limits::INTERFACES_MAX, 256);
    assert_eq!(limits::ANNOUNCE_QUEUE_MAX, 64);
    assert_eq!(limits::OUTBOUND_QUEUE_PER_CLASS, 256);
    assert_eq!(limits::INBOUND_STREAM_DEFAULT, 256);
    assert_eq!(limits::INBOUND_TOTAL_BYTES_MAX, 8 << 20);
    assert_eq!(limits::TRANSFERS_PER_PEER_MAX, 4);
    assert_eq!(limits::TRANSFERS_TOTAL_MAX, 128);
    assert_eq!(limits::TRANSFERS_SENDING_MAX, 32);
    assert_eq!(limits::TRANSFER_BYTES_MAX, 8 << 20);
    assert_eq!(limits::TRANSFER_TOTAL_BYTES_MAX, 32 << 20);
}

#[test]
fn announce_share_is_two_percent() {
    assert_eq!(limits::ANNOUNCE_BANDWIDTH_PPM, 20_000);
}
