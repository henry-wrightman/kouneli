//! What each interface carries (decision register D27): its largest packet,
//! a bitrate for the announce budget, whether its medium is shared, and
//! UDP's one packet per datagram. And an interface driven from outside this
//! crate, as `kouneli-ws`'s connections are (ADR 0014).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_iface::{IfaceError, Interface, InterfaceKind, datagram};
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::HEADER_1_LEN;

#[test]
fn tcp_and_udp_carry_whole_packets_up_to_the_mtu() {
    for kind in [
        InterfaceKind::Tcp,
        InterfaceKind::Udp,
        InterfaceKind::WebSocket,
    ] {
        assert_eq!(kind.mtu(), MTU, "{kind:?}");
        assert_eq!(kind.default_bitrate_bps(), 10_000_000, "{kind:?}");
    }
}

#[test]
fn udp_broadcast_is_shared_and_tcp_is_point_to_point() {
    assert!(InterfaceKind::Udp.is_shared());
    assert!(!InterfaceKind::Tcp.is_shared());
    assert!(!InterfaceKind::WebSocket.is_shared());
}

#[test]
fn a_driver_outside_the_crate_moves_packets_and_counts() {
    let id = InterfaceId::new(7);
    let (mut interface, uplink, mut outgoing) = Interface::driven(id, InterfaceKind::WebSocket);
    assert_eq!(
        (interface.id(), interface.kind()),
        (id, InterfaceKind::WebSocket)
    );
    assert!(uplink.deliver(vec![1; 19]));
    assert_eq!(interface.try_recv(), Some(vec![1; 19]));
    interface.send(vec![2; 19]).unwrap();
    assert_eq!(outgoing.try_recv().ok(), Some(vec![2; 19]));
    uplink.bad_frames(2);
    assert_eq!(interface.stats().bad_frames, 2);
    drop(interface);
    assert!(!uplink.deliver(vec![1; 19]), "the interface is gone");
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
