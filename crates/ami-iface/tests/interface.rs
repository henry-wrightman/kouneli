//! What each interface carries (decision register D27): its largest packet
//! and payload, a bitrate for the announce budget, whether its medium is
//! shared, and UDP's one packet per datagram.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_iface::{IfaceError, InterfaceKind, datagram};
use ami_types::limits::MTU;
use ami_wire::{HEADER_1_LEN, MAX_PAYLOAD};

#[test]
fn tcp_and_udp_carry_whole_packets_up_to_the_mtu() {
    for kind in [InterfaceKind::Tcp, InterfaceKind::Udp] {
        assert_eq!(kind.mtu(), MTU, "{kind:?}");
        assert_eq!(kind.max_payload(), MAX_PAYLOAD, "{kind:?}");
        assert_eq!(kind.default_bitrate_bps(), 10_000_000, "{kind:?}");
    }
}

#[test]
fn udp_broadcast_is_shared_and_tcp_is_point_to_point() {
    assert!(InterfaceKind::Udp.is_shared());
    assert!(!InterfaceKind::Tcp.is_shared());
}

#[test]
fn a_datagram_is_one_packet_within_limits() {
    let packet = vec![0; HEADER_1_LEN];
    assert_eq!(datagram(&packet), Ok(&packet[..]));
    let largest = vec![0; MTU];
    assert_eq!(datagram(&largest), Ok(&largest[..]));
    assert_eq!(datagram(&[0; MTU + 1]), Err(IfaceError::TooLarge));
    assert_eq!(datagram(&[0; HEADER_1_LEN - 1]), Err(IfaceError::TooShort));
    assert_eq!(datagram(&[]), Err(IfaceError::TooShort));
}

#[test]
fn errors_have_distinct_messages() {
    assert!(IfaceError::TooLarge.to_string().contains("larger"));
    assert!(IfaceError::TooShort.to_string().contains("shorter"));
}
