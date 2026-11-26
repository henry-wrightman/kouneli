//! Strict packet parsing and encoding (spec §6, ADR 0004): invariants WIRE-1,
//! WIRE-2 and WIRE-3. Trailing bytes are a payload matter, tested with the
//! payload parsers.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_types::{Destination, limits::MTU};
use kouneli_wire::{
    DestinationType, Flags, HEADER_1_LEN, HEADER_2_LEN, MAX_PAYLOAD, Packet, PacketType,
    ParseError, Propagation, WireError,
};

/// A small deterministic generator (xorshift64), so failures reproduce.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x.wrapping_shl(13);
        x ^= x.wrapping_shr(7);
        x ^= x.wrapping_shl(17);
        self.0 = x;
        x
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next())
            .unwrap()
            .checked_rem(bound)
            .unwrap()
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next().to_le_bytes()[0]).collect()
    }
}

fn data_packet(payload: &[u8]) -> Packet<'_> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([0xab; 16]),
        context: 0,
        payload,
    }
}

/// A header-1 packet: flags, hops, destination, context, then `payload_len`
/// payload bytes.
fn header_1_bytes(flags: u8, payload_len: usize) -> Vec<u8> {
    let mut bytes = vec![flags, 0];
    bytes.extend_from_slice(&[0x11; 16]);
    bytes.push(0);
    bytes.extend(std::iter::repeat_n(0x5a, payload_len));
    bytes
}

#[test]
fn header_and_payload_sizes_match_adr_0004() {
    assert_eq!(HEADER_1_LEN, 19);
    assert_eq!(HEADER_2_LEN, 35);
    assert_eq!(MAX_PAYLOAD, 465);
}

#[test]
fn flags_byte_follows_the_documented_layout() {
    // Header type 2, context flag, transport, link, proof: every bit but IFAC.
    let flags = Flags::from_byte(0x7f).unwrap();
    assert!(flags.context_flag);
    assert_eq!(flags.propagation, Propagation::Transport);
    assert_eq!(flags.destination_type, DestinationType::Link);
    assert_eq!(flags.packet_type, PacketType::Proof);
    let group_announce = Flags::from_byte(0b0000_0101).unwrap();
    assert_eq!(group_announce.destination_type, DestinationType::Group);
    assert_eq!(group_announce.packet_type, PacketType::Announce);
    assert!(!group_announce.is_valid_with(false));
}

#[test]
fn parses_a_header_1_packet() {
    let mut bytes = vec![0x01, 3];
    bytes.extend_from_slice(&[0x11; 16]);
    bytes.push(0x22);
    bytes.extend_from_slice(b"payload");
    let packet = Packet::parse(&bytes, MTU).unwrap();
    assert_eq!(packet.flags.packet_type, PacketType::Announce);
    assert_eq!(packet.hops, 3);
    assert_eq!(packet.transport_id, None);
    assert_eq!(packet.destination, Destination::from_bytes([0x11; 16]));
    assert_eq!(packet.context, 0x22);
    assert_eq!(packet.payload, b"payload");
}

#[test]
fn parses_a_header_2_packet_with_its_transport_id() {
    let mut bytes = vec![0b0101_0000, 1];
    bytes.extend_from_slice(&[0x33; 16]);
    bytes.extend_from_slice(&[0x44; 16]);
    bytes.push(0);
    let packet = Packet::parse(&bytes, MTU).unwrap();
    assert_eq!(packet.transport_id, Some([0x33; 16]));
    assert_eq!(packet.destination, Destination::from_bytes([0x44; 16]));
    assert_eq!(packet.flags.propagation, Propagation::Transport);
    assert!(packet.payload.is_empty());
}

#[test]
fn wire_1_oversize_input_is_rejected_before_anything_else() {
    // The first byte sets the unsupported access-code flag, so this only
    // passes if the size check runs first.
    let mut bytes = vec![0u8; MTU + 1];
    bytes[0] = 0x80;
    assert_eq!(Packet::parse(&bytes, MTU), Err(ParseError::Oversize));
    let mut small = vec![0u8; 65];
    small[0] = 0x80;
    assert_eq!(Packet::parse(&small, 64), Err(ParseError::Oversize));
}

#[test]
fn wire_1_the_limit_never_exceeds_the_mtu() {
    let bytes = header_1_bytes(0x00, MTU - HEADER_1_LEN + 1);
    assert_eq!(bytes.len(), MTU + 1);
    assert_eq!(Packet::parse(&bytes, usize::MAX), Err(ParseError::Oversize));
}

#[test]
fn wire_1_input_exactly_at_the_limit_is_accepted() {
    let bytes = header_1_bytes(0x00, 64 - HEADER_1_LEN);
    assert_eq!(bytes.len(), 64);
    assert!(Packet::parse(&bytes, 64).is_ok());
    assert_eq!(Packet::parse(&bytes, 63), Err(ParseError::Oversize));
}

#[test]
fn wire_1_parsing_random_input_never_panics() {
    let mut rng = Rng(0x5eed_0000_0000_0001);
    for _ in 0..20_000 {
        let len = rng.below(MTU + 40);
        let bytes = rng.bytes(len);
        if let Ok(packet) = Packet::parse(&bytes, MTU) {
            assert_eq!(packet.encoded_len(), bytes.len());
        }
    }
}

#[test]
fn wire_2_encoding_a_parsed_packet_reproduces_its_bytes() {
    let mut rng = Rng(0x5eed_0000_0000_0002);
    let mut parsed = 0;
    for _ in 0..20_000 {
        let len = HEADER_1_LEN + rng.below(MTU - HEADER_1_LEN + 1);
        let mut bytes = rng.bytes(len);
        bytes[0] &= 0x7f; // no interface access code, which is unsupported
        if let Ok(packet) = Packet::parse(&bytes, MTU) {
            assert_eq!(packet.encode(MTU).unwrap(), bytes);
            parsed += 1;
        }
    }
    assert!(parsed > 4_000, "only {parsed} inputs parsed");
}

#[test]
fn wire_2_every_valid_flags_byte_round_trips_through_a_packet() {
    let mut valid = 0;
    for byte in 0..=0x7f_u8 {
        let flags = Flags::from_byte(byte).unwrap();
        let header_2 = byte & 0x40 != 0;
        assert_eq!(flags.to_byte(header_2), byte, "{byte:#04x}");
        let mut bytes = vec![byte, 0];
        if header_2 {
            bytes.extend_from_slice(&[0x22; 16]);
        }
        bytes.extend_from_slice(&[0x11; 16]);
        bytes.extend_from_slice(&[0, 1, 2, 3]);
        match Packet::parse(&bytes, MTU) {
            Ok(packet) => {
                assert!(flags.is_valid_with(header_2), "{byte:#04x}");
                assert_eq!(packet.encode(MTU).unwrap(), bytes, "{byte:#04x}");
                valid += 1;
            }
            Err(error) => {
                assert_eq!(error, ParseError::InvalidFlags, "{byte:#04x}");
                assert!(!flags.is_valid_with(header_2), "{byte:#04x}");
            }
        }
    }
    // Per header type: context flag (2) × 10 destination and packet type pairs.
    assert_eq!(valid, 40);
}

#[test]
fn wire_3_packets_with_an_interface_access_code_are_rejected() {
    // Interface access codes aren't supported yet (decision register D12).
    let bytes = header_1_bytes(0x80, 0);
    assert_eq!(
        Packet::parse(&bytes, MTU),
        Err(ParseError::UnsupportedFlags)
    );
}

#[test]
fn wire_3_flag_combinations_kouneli_rejects() {
    let cases = [
        (0b0100_0000, "header type 2 without transport propagation"),
        (0b0001_0000, "transport propagation without a transport ID"),
        (0b0000_1001, "announce to a plain destination"),
        (0b0000_0101, "announce to a group"),
        (0b0000_1101, "announce to a link"),
        (0b0000_0110, "link request to a group"),
        (0b0000_1110, "link request to a link"),
    ];
    for (flags, why) in cases {
        let mut bytes = header_1_bytes(flags, 0);
        if flags & 0x40 != 0 {
            bytes.extend_from_slice(&[0; 16]);
        }
        assert_eq!(
            Packet::parse(&bytes, MTU),
            Err(ParseError::InvalidFlags),
            "{why}"
        );
    }
}

#[test]
fn wire_3_oversize_payloads_are_rejected() {
    // 485 bytes in all: under the MTU, but no relay could forward it.
    let bytes = header_1_bytes(0x00, MAX_PAYLOAD + 1);
    assert!(bytes.len() <= MTU);
    assert_eq!(Packet::parse(&bytes, MTU), Err(ParseError::Oversize));
    let fits = header_1_bytes(0x00, MAX_PAYLOAD);
    assert!(Packet::parse(&fits, MTU).is_ok());
}

#[test]
fn wire_3_truncated_headers_are_rejected() {
    for len in 0..HEADER_1_LEN {
        assert_eq!(
            Packet::parse(&vec![0; len], MTU),
            Err(ParseError::Truncated),
            "{len}"
        );
    }
    for len in 2..HEADER_2_LEN {
        let mut bytes = vec![0; len];
        bytes[0] = 0x50; // header type 2, transport
        assert_eq!(
            Packet::parse(&bytes, MTU),
            Err(ParseError::Truncated),
            "{len}"
        );
    }
}

#[test]
fn encoding_refuses_what_parsing_would_reject() {
    let too_long = vec![0u8; MAX_PAYLOAD + 1];
    assert_eq!(data_packet(&too_long).encode(MTU), Err(WireError::Oversize));
    let fits = vec![0u8; MAX_PAYLOAD];
    assert!(data_packet(&fits).encode(MTU).is_ok());
    assert_eq!(data_packet(&fits).encode(100), Err(WireError::Oversize));
    let mut no_transport = data_packet(b"abc");
    no_transport.transport_id = Some([0; 16]);
    assert_eq!(no_transport.encode(MTU), Err(WireError::InvalidFlags));
}

#[test]
fn encoded_length_counts_the_transport_id() {
    let mut packet = data_packet(b"abc");
    assert_eq!(packet.encoded_len(), HEADER_1_LEN + 3);
    packet.transport_id = Some([0; 16]);
    packet.flags.propagation = Propagation::Transport;
    assert_eq!(packet.encoded_len(), HEADER_2_LEN + 3);
    let bytes = packet.encode(MTU).unwrap();
    assert_eq!(bytes[0] & 0x40, 0x40, "header type 2 bit");
    assert_eq!(Packet::parse(&bytes, MTU).unwrap(), packet);
}

#[test]
fn errors_have_distinct_messages() {
    let parse = [
        (ParseError::Oversize, "longer than the interface allows"),
        (ParseError::Truncated, "ends inside its header"),
        (ParseError::UnsupportedFlags, "unsupported flag"),
        (ParseError::InvalidFlags, "don't fit together"),
    ];
    for (error, text) in parse {
        assert!(error.to_string().contains(text), "{error:?}");
    }
    let wire = [
        (WireError::Oversize, "longer than the limit"),
        (WireError::InvalidFlags, "don't fit it"),
    ];
    for (error, text) in wire {
        assert!(error.to_string().contains(text), "{error:?}");
    }
}
