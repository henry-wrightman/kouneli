//! An open link (spec §9, decision register D23, D24): the responder waits
//! for the RTT packet before it sends or accepts anything, and data travels
//! as numbered messages sealed under the link's key, at most 409 bytes each.
//! Invariants CRYPTO-1 and API-1.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_link::{
    CONTEXT_CHANNEL, CONTEXT_LINK_RTT, Link, LinkError, LinkPacket, PendingLink, respond,
};
use kouneli_types::Destination;
use kouneli_types::limits::{CHANNEL_MDU, PLAIN_MDU};
use kouneli_wire::{DestinationType, IdentityKeys, Packet, PacketType};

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
fn a_waiting_responder_sends_nothing_until_confirmed() {
    let (mut responder, _, _) = half_open();
    assert!(!responder.is_established());
    assert_eq!(responder.rtt_us(), None);
    assert_eq!(
        responder.send(b"early", 0).err(),
        Some(LinkError::NotEstablished)
    );
}

#[test]
fn the_initiators_first_message_confirms_a_waiting_responder() {
    let (mut responder, lost_rtt, mut initiator) = half_open();
    let sent = initiator.send(b"first", 0).unwrap();
    let received = responder.receive(&sent.packet(), 3_000).unwrap();
    assert_eq!(received.messages, [b"first".to_vec()]);
    assert!(!received.duplicate);
    assert!(responder.is_established());
    assert_eq!(responder.rtt_us(), Some(3_000));
    assert_eq!(
        responder.accept_rtt(&lost_rtt.packet(), 4_000),
        Err(LinkError::Malformed)
    );
    let again = responder.receive(&sent.packet(), 5_000).unwrap();
    assert!(again.duplicate && again.messages.is_empty());
}

#[test]
fn a_message_that_fails_leaves_the_responder_waiting() {
    let (mut responder, rtt, mut initiator) = half_open();
    let sent = initiator.send(b"first", 0).unwrap();
    let mut changed = sent.packet().payload.to_vec();
    changed[30] ^= 1;
    assert_eq!(
        responder
            .receive(&with_payload(&sent.packet(), &changed), 0)
            .err(),
        Some(LinkError::Decrypt)
    );
    let relabelled = Packet {
        context: CONTEXT_CHANNEL,
        ..rtt.packet()
    };
    assert_eq!(
        responder.receive(&relabelled, 0).err(),
        Some(LinkError::Malformed)
    );
    assert!(!responder.is_established());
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
    let (mut responder, rtt, mut initiator) = half_open();
    let good = rtt.packet();
    let data = initiator.send(b"not an rtt", 0).unwrap();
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
fn the_rtt_packet_is_never_opened_as_a_message() {
    let (mut responder, rtt, mut initiator) = half_open();
    responder.accept_rtt(&rtt.packet(), 0).unwrap();
    let relabelled = Packet {
        context: CONTEXT_CHANNEL,
        ..rtt.packet()
    };
    assert_eq!(
        responder.receive(&relabelled, 0).err(),
        Some(LinkError::Malformed)
    );
    assert_eq!(
        initiator.receive(&relabelled, 0).err(),
        Some(LinkError::Malformed)
    );
    let sent = initiator.send(b"real data", 0).unwrap();
    let received = responder.receive(&sent.packet(), 0).unwrap();
    assert_eq!(received.messages, [b"real data".to_vec()]);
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
fn messages_round_trip_at_every_size() {
    let (mut initiator, mut responder) = open();
    for len in [0, 1, 15, 16, 17, 200, CHANNEL_MDU] {
        let message: Vec<u8> = (0..len).map(|i: usize| i.to_le_bytes()[0]).collect();
        let sent = initiator.send(&message, 0).unwrap();
        let received = responder.receive(&sent.packet(), 0).unwrap();
        assert_eq!(received.messages, [message], "{len}");
        initiator.accept_ack(&received.proof.packet(), 0).unwrap();
    }
}

#[test]
fn the_largest_message_fills_a_plain_payload_exactly() {
    let (mut initiator, _) = open();
    assert_eq!(CHANNEL_MDU, 409);
    let sent = initiator.send(&[0; CHANNEL_MDU], 0).unwrap();
    assert_eq!(sent.packet().payload.len(), PLAIN_MDU);
}

#[test]
fn api_1_a_link_plaintext_over_the_limit_is_refused_not_split() {
    let (mut initiator, _) = open();
    assert_eq!(
        initiator.send(&[0; CHANNEL_MDU + 1], 0).err(),
        Some(LinkError::TooLarge { max: CHANNEL_MDU })
    );
    assert_eq!(initiator.outstanding(), 0);
}

#[test]
fn crypto_1_link_data_never_contains_its_plaintext() {
    let (mut initiator, _) = open();
    let message: Vec<u8> = (0..64).map(|i: u8| i.wrapping_mul(37)).collect();
    let sent = initiator.send(&message, 0).unwrap();
    let payload = sent.packet().payload;
    assert!(
        !payload
            .windows(16)
            .any(|w| message.windows(16).any(|p| p == w))
    );
}

#[test]
fn messages_are_addressed_to_the_link_with_the_channel_context() {
    let (mut initiator, _) = open();
    let sent = initiator.send(b"data", 0).unwrap();
    let packet = sent.packet();
    assert_eq!(packet.flags.packet_type, PacketType::Data);
    assert_eq!(packet.flags.destination_type, DestinationType::Link);
    assert_eq!(packet.destination, initiator.id().destination());
    assert_eq!(packet.context, CONTEXT_CHANNEL);
    assert_eq!(CONTEXT_CHANNEL, 0x0E);
}

#[test]
fn a_changed_bit_is_refused() {
    let (mut initiator, mut responder) = open();
    let sent = initiator.send(b"payment", 0).unwrap();
    let good = sent.packet();
    for i in 0..good.payload.len() {
        for bit in 0..8 {
            let mut changed = good.payload.to_vec();
            changed[i] ^= 1 << bit;
            assert_eq!(
                responder.receive(&with_payload(&good, &changed), 0).err(),
                Some(LinkError::Decrypt),
                "byte {i} bit {bit}"
            );
        }
    }
    assert!(responder.receive(&good, 0).is_ok());
}

#[test]
fn badly_sized_payloads_are_refused() {
    let (mut initiator, mut responder) = open();
    let sent = initiator.send(&[0; CHANNEL_MDU], 0).unwrap();
    let good = sent.packet();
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
            responder.receive(&with_payload(&good, bad), 0).err(),
            Some(LinkError::Decrypt),
            "{}",
            bad.len()
        );
    }
}

#[test]
fn messages_must_fit_the_link() {
    let (mut initiator, mut responder) = open();
    let sent = initiator.send(b"data", 0).unwrap();
    let good = sent.packet();
    let mut wrong_type = good;
    wrong_type.flags.packet_type = PacketType::Proof;
    let mut wrong_destination_type = good;
    wrong_destination_type.flags.destination_type = DestinationType::Single;
    let rejected = [
        wrong_type,
        wrong_destination_type,
        Packet { context: 0, ..good },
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
            responder.receive(&packet, 0).err(),
            Some(LinkError::Malformed),
            "{packet:?}"
        );
    }
}
