//! An open link (spec §9, decision register D23): the responder waits for
//! the RTT packet before it sends or accepts anything, and data is sealed in
//! a token under the link's key, at most 415 bytes per packet. Invariants
//! CRYPTO-1 and API-1.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_link::{CONTEXT_LINK_RTT, Link, LinkError, LinkPacket, PendingLink, respond};
use ami_types::Destination;
use ami_types::limits::{LINK_MDU, PLAIN_MDU};
use ami_wire::{DestinationType, IdentityKeys, Packet, PacketType};

fn dest() -> Destination {
    Destination::from_bytes([7; 16])
}

/// A responder's link still waiting for its RTT packet, and that packet.
fn half_open() -> (Link, LinkPacket, Link) {
    let keys = IdentityKeys::generate().unwrap();
    let mut pending = PendingLink::initiate(dest(), &keys.public(), 0).unwrap();
    let (responder, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let (initiator, rtt) = pending.accept_proof(&proof.packet(), 0).unwrap();
    (responder, rtt, initiator)
}

fn open() -> (Link, Link) {
    let (mut responder, rtt, initiator) = half_open();
    responder.accept_rtt(&rtt.packet(), 0).unwrap();
    (initiator, responder)
}

fn with_payload<'a>(packet: &Packet<'_>, payload: &'a [u8]) -> Packet<'a> {
    Packet {
        flags: packet.flags,
        hops: packet.hops,
        transport_id: packet.transport_id,
        destination: packet.destination,
        context: packet.context,
        payload,
    }
}

#[test]
fn the_responder_sends_and_accepts_nothing_before_the_rtt() {
    let (responder, _, initiator) = half_open();
    assert!(!responder.is_established());
    assert_eq!(responder.rtt_us(), None);
    assert_eq!(
        responder.seal(b"early").err(),
        Some(LinkError::NotEstablished)
    );
    let sent = initiator.seal(b"early").unwrap();
    assert_eq!(
        responder.open(&sent.packet()),
        Err(LinkError::NotEstablished)
    );
}

#[test]
fn a_bad_rtt_packet_leaves_the_link_waiting() {
    let (mut responder, rtt, _) = half_open();
    let good = rtt.packet();
    for i in 0..good.payload.len() {
        let mut changed = good.payload.to_vec();
        changed[i] ^= 1;
        assert_eq!(
            responder.accept_rtt(&with_payload(&good, &changed), 0),
            Err(LinkError::Decrypt),
            "byte {i}"
        );
        assert!(!responder.is_established());
    }
    assert_eq!(responder.accept_rtt(&good, 0), Ok(()));
    assert!(responder.is_established());
    assert_eq!(responder.accept_rtt(&good, 0), Err(LinkError::Malformed));
}

#[test]
fn an_rtt_packet_must_fit_the_link() {
    let (mut responder, rtt, initiator) = half_open();
    let good = rtt.packet();
    let data = initiator.seal(b"not an rtt").unwrap();
    let (_, other_rtt, _) = half_open();
    let mut wrong_type = good;
    wrong_type.flags.packet_type = PacketType::Proof;
    let rejected = [
        data.packet(),
        other_rtt.packet(),
        wrong_type,
        Packet {
            destination: dest(),
            ..good
        },
    ];
    for packet in rejected {
        assert_eq!(
            responder.accept_rtt(&packet, 0),
            Err(LinkError::Malformed),
            "{packet:?}"
        );
    }
    let readdressed = Packet {
        destination: responder.id().destination(),
        ..other_rtt.packet()
    };
    assert_eq!(
        responder.accept_rtt(&readdressed, 0),
        Err(LinkError::Decrypt)
    );
    assert!(!responder.is_established());
}

#[test]
fn the_rtt_packet_is_never_opened_as_data() {
    let (mut responder, rtt, initiator) = half_open();
    responder.accept_rtt(&rtt.packet(), 0).unwrap();
    let relabelled = Packet {
        context: 0,
        ..rtt.packet()
    };
    assert_eq!(responder.open(&relabelled), Err(LinkError::Malformed));
    assert_eq!(initiator.open(&relabelled), Err(LinkError::Malformed));
    let sent = initiator.seal(b"real data").unwrap();
    assert_eq!(responder.open(&sent.packet()).unwrap(), b"real data");
}

#[test]
fn a_resent_rtt_packet_opens_the_link_once() {
    let (mut responder, rtt, _) = half_open();
    let resent = rtt.clone();
    assert_eq!(responder.accept_rtt(&resent.packet(), 0), Ok(()));
    assert_eq!(
        responder.accept_rtt(&rtt.packet(), 0),
        Err(LinkError::Malformed)
    );
}

#[test]
fn link_data_round_trips_at_every_size() {
    let (initiator, responder) = open();
    for len in [0, 1, 15, 16, 17, 200, LINK_MDU] {
        let plaintext: Vec<u8> = (0..len).map(|i: usize| i.to_le_bytes()[0]).collect();
        let sealed = initiator.seal(&plaintext).unwrap();
        assert_eq!(
            responder.open(&sealed.packet()).unwrap(),
            plaintext,
            "{len}"
        );
    }
}

#[test]
fn the_largest_link_plaintext_fills_a_plain_payload_exactly() {
    let (initiator, _) = open();
    assert_eq!(LINK_MDU, 415);
    let sealed = initiator.seal(&[0; LINK_MDU]).unwrap();
    assert_eq!(sealed.packet().payload.len(), PLAIN_MDU);
}

#[test]
fn api_1_a_link_plaintext_over_the_limit_is_refused_not_split() {
    let (initiator, _) = open();
    assert_eq!(
        initiator.seal(&[0; LINK_MDU + 1]).err(),
        Some(LinkError::TooLarge { max: LINK_MDU })
    );
}

#[test]
fn crypto_1_link_data_never_contains_its_plaintext() {
    let (initiator, _) = open();
    let plaintext: Vec<u8> = (0..64).map(|i: u8| i.wrapping_mul(37)).collect();
    let sealed = initiator.seal(&plaintext).unwrap();
    let payload = sealed.packet().payload;
    assert!(
        !payload
            .windows(16)
            .any(|w| plaintext.windows(16).any(|p| p == w))
    );
}

#[test]
fn link_data_is_addressed_to_the_link() {
    let (initiator, _) = open();
    let sealed = initiator.seal(b"data").unwrap();
    let packet = sealed.packet();
    assert_eq!(packet.flags.packet_type, PacketType::Data);
    assert_eq!(packet.flags.destination_type, DestinationType::Link);
    assert_eq!(packet.destination, initiator.id().destination());
    assert_eq!(packet.context, 0);
}

#[test]
fn a_changed_data_bit_is_refused() {
    let (initiator, responder) = open();
    let sealed = initiator.seal(b"payment").unwrap();
    let good = sealed.packet();
    for i in 0..good.payload.len() {
        for bit in 0..8 {
            let mut changed = good.payload.to_vec();
            changed[i] ^= 1 << bit;
            assert_eq!(
                responder.open(&with_payload(&good, &changed)),
                Err(LinkError::Decrypt),
                "byte {i} bit {bit}"
            );
        }
    }
}

#[test]
fn badly_sized_data_is_refused() {
    let (initiator, responder) = open();
    let sealed = initiator.seal(&[0; LINK_MDU]).unwrap();
    let good = sealed.packet();
    let mut longer = good.payload.to_vec();
    longer.extend_from_slice(&[0; 16]);
    for bad in [
        &good.payload[..63],
        &good.payload[..65],
        &good.payload[..good.payload.len() - 1],
        &longer[..],
        &[],
    ] {
        assert_eq!(
            responder.open(&with_payload(&good, bad)),
            Err(LinkError::Decrypt),
            "{}",
            bad.len()
        );
    }
}

#[test]
fn data_must_fit_the_link() {
    let (initiator, responder) = open();
    let sealed = initiator.seal(b"data").unwrap();
    let good = sealed.packet();
    let mut wrong_type = good;
    wrong_type.flags.packet_type = PacketType::Proof;
    let mut wrong_destination_type = good;
    wrong_destination_type.flags.destination_type = DestinationType::Single;
    let rejected = [
        wrong_type,
        wrong_destination_type,
        Packet {
            context: CONTEXT_LINK_RTT,
            ..good
        },
        Packet {
            destination: dest(),
            ..good
        },
    ];
    for packet in rejected {
        assert_eq!(
            responder.open(&packet),
            Err(LinkError::Malformed),
            "{packet:?}"
        );
    }
}
