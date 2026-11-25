//! The holding table (spec §12, §13, ADR 0012): its bounds, when attempts
//! are due, and what settles a held message's receipt.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_delivery::{
    ATTEMPT_SPACING_MAX, ATTEMPTS_MAX, HELD_MAX, HELD_PAYLOAD_MAX, HELD_PER_DESTINATION_MAX,
    HeldId, Holds, PATH_ASK_INTERVAL, PROOF_WAIT, RELEASED_MAX,
};
use kouneli_link::{DeliveryProof, ProofPacket};
use kouneli_route::Millis;
use kouneli_types::{Delivery, Destination, Priority, SendError, SendReceipt};
use kouneli_wire::{
    DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation, packet_hash,
};

const DAY: Millis = Millis(86_400_000);

fn to(byte: u8) -> Destination {
    Destination::from_bytes([byte; 16])
}

fn held(holds: &mut Holds, byte: u8, now: Millis) -> (HeldId, SendReceipt) {
    holds
        .hold(to(byte), Priority::Payment, b"m", DAY, now)
        .unwrap()
}

/// A single packet for `to` carrying `body`, as an attempt would send it.
fn packet(to: Destination, body: &[u8]) -> Packet<'_> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: to,
        context: 0,
        payload: body,
    }
}

/// Records an attempt at `id` as the single packet carrying `body`, signed
/// for by `keys`, and returns its implicit proof.
fn sent(
    holds: &mut Holds,
    id: HeldId,
    keys: &IdentityKeys,
    body: &[u8],
    now: Millis,
) -> ProofPacket {
    let packet = packet(id.destination(), body);
    holds.attempted_single(id, packet_hash(&packet), &keys.public(), now);
    ProofPacket::implicit(keys, &packet)
}

fn after(at: Millis, ms: u64) -> Millis {
    at.saturating_add(Millis(ms))
}

#[test]
fn store_2_a_destination_holds_32_and_the_node_512() {
    let mut holds = Holds::default();
    for _ in 0..HELD_PER_DESTINATION_MAX {
        let _ = held(&mut holds, 1, Millis(0));
    }
    assert_eq!(holds.held_for(&to(1)), 32);
    let full = holds.hold(to(1), Priority::Payment, b"m", DAY, Millis(0));
    assert_eq!(full.err(), Some(SendError::HoldFull));
    for byte in 2..=16 {
        for _ in 0..HELD_PER_DESTINATION_MAX {
            let _ = held(&mut holds, byte, Millis(0));
        }
    }
    assert_eq!((holds.len(), HELD_MAX), (512, 512));
    let full = holds.hold(to(17), Priority::Payment, b"m", DAY, Millis(0));
    assert_eq!(full.err(), Some(SendError::HoldFull));
}

#[test]
fn a_payload_is_held_up_to_a_single_packets_limit() {
    let mut holds = Holds::default();
    assert_eq!(HELD_PAYLOAD_MAX, 382);
    let (id, _receipt) = holds
        .hold(to(1), Priority::Bulk, &[7; 382], DAY, Millis(0))
        .unwrap();
    assert_eq!(holds.message(id), Some((Priority::Bulk, &[7_u8; 382][..])));
    let over = holds.hold(to(1), Priority::Bulk, &[7; 383], DAY, Millis(0));
    assert_eq!(over.err(), Some(SendError::PayloadTooLarge { max: 382 }));
    assert_eq!(holds.len(), 1);
}

#[test]
fn attempts_are_spaced_from_the_proof_wait_doubling_to_an_hour() {
    let mut holds = Holds::default();
    let keys = IdentityKeys::generate().unwrap();
    let (id, receipt) = held(&mut holds, 1, Millis(0));
    let mut now = Millis(0);
    for attempt in 0..ATTEMPTS_MAX - 1 {
        assert_eq!(holds.due(&to(1), now), [id], "attempt {attempt}");
        let _ = sent(&mut holds, id, &keys, &[attempt], now);
        let spacing = (PROOF_WAIT.0 << attempt).min(ATTEMPT_SPACING_MAX.0);
        assert!(holds.due(&to(1), after(now, spacing - 1)).is_empty());
        now = after(now, spacing);
    }
    assert_eq!(ATTEMPT_SPACING_MAX, Millis(3_600_000));
    assert_eq!(receipt.delivery(), Delivery::Pending);
}

#[test]
fn after_the_last_attempt_the_hold_ends_once_its_spacing_passes() {
    let mut holds = Holds::default();
    holds.set_spacing(Millis(1));
    let keys = IdentityKeys::generate().unwrap();
    let (id, receipt) = held(&mut holds, 1, Millis(0));
    let mut now = Millis(0);
    for attempt in 0..ATTEMPTS_MAX {
        assert_eq!(holds.due(&to(1), now), [id]);
        let _ = sent(&mut holds, id, &keys, &[attempt], now);
        now = after(now, 1 << attempt);
    }
    assert!(
        holds.due(&to(1), after(now, 1_000_000)).is_empty(),
        "16 at most"
    );
    // The sixteenth went at 2^15 - 1 and waits 2^15 for its proof.
    assert_eq!(holds.next_wake(), Some(Millis((1 << 16) - 1)));
    holds.expire(Millis((1 << 16) - 2));
    assert_eq!(receipt.delivery(), Delivery::Pending);
    holds.expire(Millis((1 << 16) - 1));
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert_eq!(holds.take_withdrawn().len(), 16, "every attempt withdrawn");
}

#[test]
fn one_appearance_releases_the_oldest_four() {
    let mut holds = Holds::default();
    let ids: Vec<HeldId> = (0..6).map(|_| held(&mut holds, 1, Millis(0)).0).collect();
    let _other = held(&mut holds, 2, Millis(0));
    assert_eq!(RELEASED_MAX, 4);
    assert_eq!(holds.due(&to(1), Millis(0)), ids[..4]);
    let keys = IdentityKeys::generate().unwrap();
    for (n, id) in ids[..4].iter().enumerate() {
        let _ = sent(
            &mut holds,
            *id,
            &keys,
            &[u8::try_from(n).unwrap()],
            Millis(0),
        );
    }
    assert_eq!(holds.due(&to(1), Millis(0)), ids[4..]);
}

#[test]
fn store_1_a_hold_ends_unconfirmed_and_withdraws_its_attempts() {
    let mut holds = Holds::default();
    holds.set_spacing(Millis(1));
    let keys = IdentityKeys::generate().unwrap();
    let (id, receipt) = holds
        .hold(to(1), Priority::Consensus, b"m", Millis(5_000), Millis(100))
        .unwrap();
    let proof = sent(&mut holds, id, &keys, b"one", Millis(100));
    assert!(!holds.is_empty());
    assert_eq!(holds.next_wake(), Some(Millis(5_100)));
    // Spaced well within the hold, but not due once it has ended.
    assert_eq!(holds.due(&to(1), Millis(5_099)), [id]);
    assert!(holds.due(&to(1), Millis(5_100)).is_empty());
    holds.expire(Millis(5_099));
    assert!(holds.awaits(&proof.destination(), Millis(5_099)));
    assert!(
        !holds.awaits(&proof.destination(), Millis(5_100)),
        "hold over"
    );
    holds.expire(Millis(5_100));
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert!(holds.is_empty());
    let hash = packet_hash(&packet(to(1), b"one"));
    assert_eq!(holds.take_withdrawn(), [(Priority::Consensus, hash)]);
    assert!(holds.take_withdrawn().is_empty(), "taken once");
    assert!(!holds.prove(&proof, Millis(5_100)));
    assert_eq!(holds.next_wake(), None);
}

#[test]
fn store_1_a_late_proof_of_an_earlier_attempt_delivers() {
    let mut holds = Holds::default();
    let keys = IdentityKeys::generate().unwrap();
    let (id, receipt) = held(&mut holds, 1, Millis(0));
    let first = sent(&mut holds, id, &keys, b"one", Millis(0));
    let _second = sent(&mut holds, id, &keys, b"two", Millis(20_000));
    assert!(holds.awaits(&first.destination(), Millis(30_000)));
    assert!(holds.prove(&first, Millis(30_000)));
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    assert_eq!(holds.take_withdrawn().len(), 2);
    assert!(holds.is_empty());
    assert!(!holds.prove(&first, Millis(30_000)), "settled once");
}

#[test]
fn store_1_a_proof_by_another_identity_or_of_another_hash_settles_nothing() {
    let mut holds = Holds::default();
    let keys = IdentityKeys::generate().unwrap();
    let (id, receipt) = held(&mut holds, 1, Millis(0));
    let packet = packet(to(1), b"one");
    let hash = packet_hash(&packet);
    holds.attempted_single(id, hash, &keys.public(), Millis(0));
    let stranger = IdentityKeys::generate().unwrap();
    assert!(!holds.prove(&ProofPacket::implicit(&stranger, &packet), Millis(1)));
    let mut other = hash;
    other[31] ^= 1;
    let mut bytes = other.to_vec();
    bytes.extend_from_slice(&[0; 64]);
    let forged = ProofPacket::explicit(&DeliveryProof::parse(&bytes).unwrap());
    assert!(holds.claims_other(&forged));
    let mut bytes = hash.to_vec();
    bytes.extend_from_slice(&[0; 64]);
    let claimed = ProofPacket::explicit(&DeliveryProof::parse(&bytes).unwrap());
    assert!(
        !holds.claims_other(&claimed),
        "the right hash, if a bad signature"
    );
    assert!(!holds.prove(&claimed, Millis(1)));
    assert_eq!(receipt.delivery(), Delivery::Pending);
    assert!(holds.prove(&ProofPacket::implicit(&keys, &packet), Millis(1)));
}

#[test]
fn a_link_attempt_waits_on_the_link_and_its_acknowledgement_delivers() {
    let mut holds = Holds::default();
    let (id, receipt) = held(&mut holds, 1, Millis(0));
    let (on_link, link) = SendReceipt::tracked();
    holds.attempted_link(id, on_link, Millis(0));
    assert!(
        holds.due(&to(1), Millis(DAY.0 - 1)).is_empty(),
        "the link has it"
    );
    holds.settle_links();
    assert_eq!(receipt.delivery(), Delivery::Pending);
    link.delivered();
    holds.settle_links();
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    assert!(holds.is_empty());
}

#[test]
fn a_link_that_closes_first_leaves_the_message_held() {
    let mut holds = Holds::default();
    let (id, receipt) = held(&mut holds, 1, Millis(0));
    let (on_link, link) = SendReceipt::tracked();
    holds.attempted_link(id, on_link, Millis(0));
    drop(link);
    holds.settle_links();
    assert_eq!(receipt.delivery(), Delivery::Pending);
    assert!(holds.due(&to(1), Millis(PROOF_WAIT.0 - 1)).is_empty());
    assert_eq!(holds.due(&to(1), PROOF_WAIT), [id]);
}

#[test]
fn paths_are_asked_for_every_five_minutes_while_held() {
    let mut holds = Holds::default();
    let (id, receipt) = held(&mut holds, 1, Millis(0));
    let _two = held(&mut holds, 1, Millis(1_000));
    assert_eq!(PATH_ASK_INTERVAL, Millis(300_000));
    assert_eq!(holds.next_wake(), Some(PATH_ASK_INTERVAL));
    assert!(holds.paths_to_ask(Millis(299_999)).is_empty());
    assert_eq!(holds.paths_to_ask(PATH_ASK_INTERVAL), [to(1)]);
    assert!(holds.paths_to_ask(Millis(599_999)).is_empty());
    assert_eq!(holds.next_wake(), Some(Millis(600_000)));
    assert_eq!(holds.paths_to_ask(Millis(600_000)), [to(1)]);
    holds.close();
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert!(holds.paths_to_ask(DAY).is_empty(), "nothing held");
    assert!(holds.message(id).is_none());
}

#[test]
fn settling_one_message_keeps_asking_for_the_rest() {
    let mut holds = Holds::default();
    let keys = IdentityKeys::generate().unwrap();
    let (one, _) = held(&mut holds, 1, Millis(0));
    let _two = held(&mut holds, 1, Millis(0));
    let proof = sent(&mut holds, one, &keys, b"one", Millis(0));
    assert!(holds.prove(&proof, Millis(1)));
    assert_eq!(holds.paths_to_ask(PATH_ASK_INTERVAL), [to(1)]);
}

#[test]
fn only_an_announce_newer_than_any_heard_while_held_releases() {
    let mut holds = Holds::default();
    assert!(!holds.appeared(&to(1), 5), "nothing held for it");
    let _held = held(&mut holds, 1, Millis(0));
    assert!(holds.appeared(&to(1), 5));
    assert!(!holds.appeared(&to(1), 5), "the same one again");
    assert!(!holds.appeared(&to(1), 4), "an older one");
    assert!(holds.appeared(&to(1), 6));
}

#[test]
fn a_closed_table_holds_nothing_more() {
    let mut holds = Holds::default();
    holds.close();
    let refused = holds.hold(to(1), Priority::Payment, b"m", DAY, Millis(0));
    assert_eq!(refused.err(), Some(SendError::Closed));
}
