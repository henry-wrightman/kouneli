//! Path requests on the wire (spec §8, decision register D44): what a request
//! holds, and the strict checks on what is read as one.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::sha256;
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination};
use kouneli_wire::{
    DestinationType, NameHash, PATH_REQUEST_NAME, Packet, PacketType, PathRequest,
    PathRequestError, path_request_destination, plain_destination_hash,
};

const WANTED: Destination = Destination::from_bytes([7; 16]);
const RELAY: [u8; 16] = [9; 16];
const TAG: [u8; 16] = [3; 16];

fn request_with(payload: &[u8]) -> Vec<u8> {
    let bytes = PathRequest::new(WANTED, None, TAG).encode();
    let packet = Packet::parse(&bytes, MTU).unwrap();
    Packet { payload, ..packet }.encode(MTU).unwrap()
}

fn parse(bytes: &[u8]) -> Result<PathRequest, PathRequestError> {
    PathRequest::parse(&Packet::parse(bytes, MTU).unwrap())
}

#[test]
fn a_plain_destination_is_the_truncated_hash_of_its_name_hash() {
    let name = NameHash::of(&Aspect::new(PATH_REQUEST_NAME).unwrap());
    let expected: [u8; 16] = sha256(name.as_bytes())[..16].try_into().unwrap();
    assert_eq!(
        plain_destination_hash(&name),
        Destination::from_bytes(expected)
    );
    assert_eq!(
        path_request_destination(),
        Destination::from_bytes(expected)
    );
}

#[test]
fn a_request_is_a_plain_broadcast_holding_the_destination_and_a_tag() {
    let bytes = PathRequest::new(WANTED, None, TAG).encode();
    let packet = Packet::parse(&bytes, MTU).unwrap();
    assert_eq!(packet.flags.packet_type, PacketType::Data);
    assert_eq!(packet.flags.destination_type, DestinationType::Plain);
    assert_eq!(packet.transport_id, None);
    assert_eq!(packet.destination, path_request_destination());
    assert_eq!((packet.hops, packet.context), (0, 0));
    assert_eq!(packet.payload, [[7; 16], TAG].concat());
    let request = PathRequest::parse(&packet).unwrap();
    assert_eq!(request.destination(), WANTED);
    assert_eq!(request.transport_id(), None);
    assert_eq!(request.tag(), TAG);
}

#[test]
fn a_transport_node_puts_its_id_between_the_destination_and_the_tag() {
    let bytes = PathRequest::new(WANTED, Some(RELAY), TAG).encode();
    let packet = Packet::parse(&bytes, MTU).unwrap();
    assert_eq!(packet.payload, [[7; 16], RELAY, TAG].concat());
    let request = PathRequest::parse(&packet).unwrap();
    assert_eq!(request.transport_id(), Some(RELAY));
    assert_eq!(request.tag(), TAG);
}

#[test]
fn tags_of_one_to_sixteen_bytes_are_read() {
    for len in 1..=16 {
        let payload = [&[7; 16][..], &TAG[..len]].concat();
        let request = parse(&request_with(&payload)).unwrap();
        assert_eq!(request.tag(), &TAG[..len], "tag of {len}");
        assert_eq!(request.transport_id(), None);
    }
    for len in 1..=16 {
        let payload = [&[7; 16][..], &RELAY[..], &TAG[..len]].concat();
        let request = parse(&request_with(&payload)).unwrap();
        assert_eq!(request.tag(), &TAG[..len], "tag of {len} after an ID");
        assert_eq!(request.transport_id(), Some(RELAY));
    }
}

#[test]
fn a_payload_with_no_tag_or_too_long_is_refused() {
    for len in [0, 1, 15, 16, 49, 64] {
        assert_eq!(
            parse(&request_with(&vec![1; len])),
            Err(PathRequestError::BadLength),
            "payload of {len}"
        );
    }
}

#[test]
fn anything_but_a_plain_data_packet_to_the_request_destination_is_refused() {
    let bytes = PathRequest::new(WANTED, None, TAG).encode();
    let packet = Packet::parse(&bytes, MTU).unwrap();
    let mut announce = packet.flags;
    announce.packet_type = PacketType::Announce;
    let mut single = packet.flags;
    single.destination_type = DestinationType::Single;
    let wrong = [
        Packet {
            flags: announce,
            ..packet
        },
        Packet {
            flags: single,
            ..packet
        },
        Packet {
            destination: WANTED,
            ..packet
        },
        Packet {
            context: 1,
            ..packet
        },
        Packet {
            transport_id: Some(RELAY),
            ..packet
        },
    ];
    for (n, packet) in wrong.iter().enumerate() {
        assert_eq!(
            PathRequest::parse(packet),
            Err(PathRequestError::NotARequest),
            "case {n}"
        );
    }
}

#[test]
fn a_relayed_request_keeps_the_destination_and_tag_and_names_the_relay() {
    let payload = [&[7; 16][..], &TAG[..5]].concat();
    let request = parse(&request_with(&payload)).unwrap();
    let relayed = request.relayed(RELAY).unwrap();
    assert_eq!(relayed.destination(), WANTED);
    assert_eq!(relayed.transport_id(), Some(RELAY));
    assert_eq!(relayed.tag(), &TAG[..5]);
    assert_eq!(relayed.hops(), 1);
    let reread = parse(&relayed.encode()).unwrap();
    assert_eq!(reread, relayed);
    assert_eq!(Packet::parse(&relayed.encode(), MTU).unwrap().hops, 1);
}

#[test]
fn a_request_is_passed_on_no_further_than_the_hop_limit() {
    let mut request = PathRequest::new(WANTED, None, TAG);
    for hop in 1..=kouneli_types::limits::MAX_HOPS {
        request = request.relayed(RELAY).unwrap();
        assert_eq!(request.hops(), hop);
    }
    assert_eq!(request.relayed(RELAY), None);
}
