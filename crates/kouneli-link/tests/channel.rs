//! Acknowledged messages on a link (spec §10, decision register D24):
//! numbered, delivered in order and once, proved by the receiver's link
//! signing key, and sent again until proved.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::Ed25519Public;
use kouneli_link::{
    CHANNEL_WINDOW, DeliveryProof, Envelope, Link, LinkError, LinkPacket, MAX_TRIES, PROOF_LEN,
    PendingLink, respond,
};
use kouneli_types::Destination;
use kouneli_wire::{DestinationType, IdentityKeys, Packet, PacketType, packet_hash};

fn dest() -> Destination {
    Destination::from_bytes([7; 16])
}

struct Pair {
    keys: IdentityKeys,
    initiator_signing: Ed25519Public,
    initiator: Link,
    responder: Link,
}

/// Opens a link whose handshake measured a 1 000 µs round trip at both ends.
fn pair() -> Pair {
    pair_with_rtt(1_000)
}

/// Opens a link whose handshake measured `rtt_us` at both ends.
fn pair_with_rtt(rtt_us: u64) -> Pair {
    let keys = IdentityKeys::generate().unwrap();
    let mut pending = PendingLink::initiate(dest(), &keys.public(), 0).unwrap();
    let signing: [u8; 32] = pending.request().payload[32..].try_into().unwrap();
    let (mut responder, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let (initiator, rtt) = pending.accept_proof(&proof.packet(), rtt_us).unwrap();
    responder.accept_rtt(&rtt.packet(), rtt_us).unwrap();
    Pair {
        keys,
        initiator_signing: Ed25519Public::from_bytes(signing).unwrap(),
        initiator,
        responder,
    }
}

fn messages(link: &mut Link, packet: &LinkPacket) -> Vec<Vec<u8>> {
    link.receive(&packet.packet(), 0).unwrap().messages
}

#[test]
fn messages_flow_both_ways_and_are_acknowledged() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let sent = initiator.send(b"hello", 0).unwrap();
    assert_eq!(initiator.outstanding(), 1);
    let received = responder.receive(&sent.packet(), 0).unwrap();
    assert_eq!(received.messages, [b"hello".to_vec()]);
    assert_eq!(initiator.accept_ack(&received.proof.packet(), 0), Ok(()));
    assert_eq!(initiator.outstanding(), 0);
    assert_eq!(initiator.next_deadline(), None);
    let reply = responder.send(b"hi", 0).unwrap();
    let received = initiator.receive(&reply.packet(), 0).unwrap();
    assert_eq!(received.messages, [b"hi".to_vec()]);
    assert_eq!(responder.accept_ack(&received.proof.packet(), 0), Ok(()));
    assert_eq!(responder.outstanding(), 0);
}

#[test]
fn an_acknowledgement_is_a_delivery_proof_by_the_link_signing_key() {
    let pair = pair();
    let Pair {
        keys,
        initiator_signing,
        mut initiator,
        mut responder,
    } = pair;
    let sent = initiator.send(b"to responder", 0).unwrap();
    let ack = responder.receive(&sent.packet(), 0).unwrap().proof;
    let packet = ack.packet();
    assert_eq!(packet.flags.packet_type, PacketType::Proof);
    assert_eq!(packet.flags.destination_type, DestinationType::Link);
    assert_eq!(packet.destination, initiator.id().destination());
    assert_eq!(packet.context, 0);
    assert_eq!(packet.payload.len(), PROOF_LEN);
    let proof = DeliveryProof::parse(packet.payload).unwrap();
    let hash = packet_hash(&sent.packet());
    assert_eq!(proof.verify(&keys.public(), &hash), Ok(()));
    let reply = responder.send(b"to initiator", 0).unwrap();
    let ack = initiator.receive(&reply.packet(), 0).unwrap().proof;
    let proof = DeliveryProof::parse(ack.packet().payload).unwrap();
    let hash = packet_hash(&reply.packet());
    assert_eq!(proof.verify_key(&initiator_signing, &hash), Ok(()));
}

#[test]
fn the_envelope_is_type_sequence_length_then_the_message() {
    let envelope = Envelope {
        message_type: 0x0102,
        sequence: 0x0304,
        message: b"hi",
    };
    let bytes = envelope.encode().unwrap();
    assert_eq!(bytes, [1, 2, 3, 4, 0, 2, b'h', b'i']);
    assert_eq!(Envelope::parse(&bytes), Ok(envelope));
    for bad in [
        &bytes[..5],
        &bytes[..7],
        &[bytes.as_slice(), &[0]].concat()[..],
    ] {
        assert_eq!(Envelope::parse(bad), Err(LinkError::Malformed), "{bad:?}");
    }
}

#[test]
fn messages_arriving_early_wait_for_the_gap() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let sent: Vec<LinkPacket> = (0u8..3).map(|i| initiator.send(&[i], 0).unwrap()).collect();
    assert!(messages(&mut responder, &sent[2]).is_empty());
    assert!(messages(&mut responder, &sent[1]).is_empty());
    assert_eq!(
        messages(&mut responder, &sent[0]),
        [vec![0], vec![1], vec![2]]
    );
}

#[test]
fn a_duplicate_is_proved_again_but_never_delivered_twice() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let early = initiator.send(b"zero", 0).unwrap();
    let later = initiator.send(b"one", 0).unwrap();
    let held = responder.receive(&later.packet(), 0).unwrap();
    let again = responder.receive(&later.packet(), 0).unwrap();
    assert!(held.messages.is_empty() && again.messages.is_empty());
    assert_eq!(messages(&mut responder, &early).len(), 2);
    let replay = responder.receive(&early.packet(), 0).unwrap();
    assert!(replay.messages.is_empty());
    assert_eq!(initiator.accept_ack(&replay.proof.packet(), 0), Ok(()));
    assert_eq!(initiator.accept_ack(&again.proof.packet(), 0), Ok(()));
    assert_eq!(initiator.outstanding(), 0);
}

#[test]
fn a_full_window_refuses_more_until_the_oldest_is_acknowledged() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    assert_eq!(CHANNEL_WINDOW, 8);
    let sent: Vec<LinkPacket> = (0..CHANNEL_WINDOW)
        .map(|_| initiator.send(b"m", 0).unwrap())
        .collect();
    assert_eq!(initiator.send(b"m", 0).err(), Some(LinkError::WindowFull));
    let ack = responder.receive(&sent[3].packet(), 0).unwrap().proof;
    initiator.accept_ack(&ack.packet(), 0).unwrap();
    assert_eq!(initiator.send(b"m", 0).err(), Some(LinkError::WindowFull));
    let ack = responder.receive(&sent[0].packet(), 0).unwrap().proof;
    initiator.accept_ack(&ack.packet(), 0).unwrap();
    let next = initiator.send(b"m", 0).unwrap();
    assert_eq!(initiator.outstanding(), CHANNEL_WINDOW - 1);
    assert!(responder.receive(&next.packet(), 0).is_ok());
}

#[test]
fn an_unacknowledged_message_is_sent_again_with_a_fresh_iv() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let first = initiator.send(b"again", 0).unwrap();
    let deadline = initiator.next_deadline().unwrap();
    assert_eq!(deadline, 500_000);
    assert!(initiator.poll(deadline - 1).unwrap().is_empty());
    let retries = initiator.poll(deadline).unwrap();
    assert_eq!(retries.len(), 1);
    assert_ne!(retries[0].packet().payload, first.packet().payload);
    assert_ne!(
        packet_hash(&retries[0].packet()),
        packet_hash(&first.packet())
    );
    let received = responder.receive(&retries[0].packet(), 0).unwrap();
    assert_eq!(received.messages, [b"again".to_vec()]);
    let proof = DeliveryProof::parse(received.proof.packet().payload).unwrap();
    assert_eq!(proof.packet_hash(), packet_hash(&retries[0].packet()));
    assert!(messages(&mut responder, &first).is_empty());
    assert_eq!(initiator.accept_ack(&received.proof.packet(), 0), Ok(()));
    assert_eq!(initiator.outstanding(), 0);
}

#[test]
fn on_a_slow_link_the_wait_is_two_and_a_half_round_trips() {
    let Pair { mut initiator, .. } = pair_with_rtt(1_000_000);
    initiator.send(b"slow", 0).unwrap();
    assert_eq!(initiator.next_deadline(), Some(2_500_000));
}

#[test]
fn the_wait_never_passes_a_minute() {
    let Pair { mut initiator, .. } = pair_with_rtt(100_000_000);
    initiator.send(b"very slow", 0).unwrap();
    assert_eq!(initiator.next_deadline(), Some(60_000_000));
}

#[test]
fn an_acknowledgement_of_any_transmission_counts() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let first = initiator.send(b"again", 0).unwrap();
    let deadline = initiator.next_deadline().unwrap();
    initiator.poll(deadline).unwrap();
    let ack = responder.receive(&first.packet(), 0).unwrap().proof;
    assert_eq!(initiator.accept_ack(&ack.packet(), deadline), Ok(()));
    assert_eq!(initiator.outstanding(), 0);
}

#[test]
fn retries_back_off_and_then_the_link_fails() {
    let Pair { mut initiator, .. } = pair();
    initiator.send(b"lost", 0).unwrap();
    let mut gaps = Vec::new();
    let mut last = 0;
    for _ in 1..MAX_TRIES {
        let deadline = initiator.next_deadline().unwrap();
        gaps.push(deadline - last);
        assert_eq!(initiator.poll(deadline).unwrap().len(), 1);
        last = deadline;
    }
    assert_eq!(gaps, [500_000, 1_000_000, 2_000_000, 4_000_000]);
    let deadline = initiator.next_deadline().unwrap();
    assert_eq!(deadline - last, 8_000_000);
    assert_eq!(
        initiator.poll(deadline).err(),
        Some(LinkError::Unacknowledged)
    );
}

#[test]
fn the_round_trip_time_follows_first_transmissions_only() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    assert_eq!(initiator.rtt_us(), Some(1_000));
    let sent = initiator.send(b"timed", 10_000).unwrap();
    let ack = responder.receive(&sent.packet(), 0).unwrap().proof;
    initiator.accept_ack(&ack.packet(), 19_000).unwrap();
    assert_eq!(initiator.rtt_us(), Some(2_000));
    let sent = initiator.send(b"retried", 20_000).unwrap();
    let deadline = initiator.next_deadline().unwrap();
    initiator.poll(deadline).unwrap();
    let ack = responder.receive(&sent.packet(), 0).unwrap().proof;
    initiator.accept_ack(&ack.packet(), deadline + 1).unwrap();
    assert_eq!(initiator.rtt_us(), Some(2_000));
}

#[test]
fn forged_or_misaddressed_acknowledgements_are_refused() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let sent = initiator.send(b"m", 0).unwrap();
    let ack = responder.receive(&sent.packet(), 0).unwrap().proof;
    let good = ack.packet();
    let mut forged = good.payload.to_vec();
    forged[40] ^= 1;
    let forged = Packet {
        payload: &forged,
        ..good
    };
    assert_eq!(initiator.accept_ack(&forged, 0), Err(LinkError::BadProof));
    let mut unknown = good.payload.to_vec();
    unknown[0] ^= 1;
    let unknown = Packet {
        payload: &unknown,
        ..good
    };
    assert_eq!(initiator.accept_ack(&unknown, 0), Err(LinkError::Malformed));
    let mut wrong_type = good;
    wrong_type.flags.packet_type = PacketType::Data;
    for packet in [
        wrong_type,
        Packet { context: 1, ..good },
        Packet {
            destination: dest(),
            ..good
        },
        Packet {
            payload: &good.payload[..95],
            ..good
        },
    ] {
        assert_eq!(
            initiator.accept_ack(&packet, 0),
            Err(LinkError::Malformed),
            "{packet:?}"
        );
    }
    assert_eq!(initiator.accept_ack(&good, 0), Ok(()));
    assert_eq!(initiator.accept_ack(&good, 0), Err(LinkError::Malformed));
}

#[test]
fn a_reflected_message_is_refused_even_after_its_acknowledgement() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let mine = initiator.send(b"from initiator", 0).unwrap();
    let ack = responder.receive(&mine.packet(), 0).unwrap().proof;
    initiator.accept_ack(&ack.packet(), 0).unwrap();
    assert_eq!(
        initiator.receive(&mine.packet(), 0).err(),
        Some(LinkError::Malformed)
    );
    let theirs = responder.send(b"from responder", 0).unwrap();
    assert_eq!(
        responder.receive(&theirs.packet(), 0).err(),
        Some(LinkError::Malformed)
    );
    let received = initiator.receive(&theirs.packet(), 0).unwrap();
    assert_eq!(received.messages, [b"from responder".to_vec()]);
}

#[test]
fn a_reflected_outstanding_message_is_refused() {
    let Pair { mut initiator, .. } = pair();
    let sent = initiator.send(b"mine", 0).unwrap();
    assert_eq!(
        initiator.receive(&sent.packet(), 0).err(),
        Some(LinkError::Malformed)
    );
}

#[test]
fn a_clock_running_backwards_gives_a_zero_sample() {
    let Pair {
        mut initiator,
        mut responder,
        ..
    } = pair();
    let sent = initiator.send(b"m", 10_000).unwrap();
    let ack = responder.receive(&sent.packet(), 0).unwrap().proof;
    initiator.accept_ack(&ack.packet(), 5_000).unwrap();
    assert_eq!(initiator.rtt_us(), Some(875));
}

#[test]
fn a_waiting_link_neither_acknowledges_nor_polls() {
    let keys = IdentityKeys::generate().unwrap();
    let mut pending = PendingLink::initiate(dest(), &keys.public(), 0).unwrap();
    let (mut responder, proof) = respond(&keys, dest(), &pending.request(), 0).unwrap();
    let (mut initiator, _) = pending.accept_proof(&proof.packet(), 0).unwrap();
    let sent = initiator.send(b"m", 0).unwrap();
    let ack = DeliveryProof::for_packet(&keys, &sent.packet());
    let ack_packet = Packet {
        payload: &ack.to_bytes(),
        ..sent.packet()
    };
    assert_eq!(
        responder.accept_ack(&ack_packet, 0),
        Err(LinkError::NotEstablished)
    );
    assert_eq!(responder.poll(0).err(), Some(LinkError::NotEstablished));
    assert_eq!(responder.next_deadline(), None);
}
