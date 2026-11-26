//! A single packet's proof wait on an interface whose driver reports when
//! each frame ended on the air (D93, D97): it counts from that report, not
//! from the handover, and from each later one there while it runs. A
//! missing or wild report holds the receipt no longer than a queue wait and
//! a proof wait after the handover.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_delivery::{PROOF_WAIT, QUEUE_WAIT_MAX, Receipts};
use kouneli_link::ProofPacket;
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{Delivery, Destination, InterfaceId, SendReceipt};
use kouneli_wire::{
    DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation, packet_hash,
};

const HANDED: Millis = Millis(1_000);
const AIR: InterfaceId = InterfaceId::new(1);

/// A single packet's frame, awaited by `receipts` from `Millis(0)`, signed
/// for by `keys`, with its receipt and implicit proof.
struct Sent {
    frame: Vec<u8>,
    receipt: SendReceipt,
    proof: ProofPacket,
}

fn sent(receipts: &mut Receipts, body: &[u8]) -> Sent {
    let keys = IdentityKeys::generate().unwrap();
    let packet = Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([3; 16]),
        context: 0,
        payload: body,
    };
    let (receipt, resolver) = SendReceipt::tracked();
    receipts.expect(packet_hash(&packet), keys.public(), resolver, Millis(0));
    Sent {
        frame: packet.encode(MTU).unwrap(),
        receipt,
        proof: ProofPacket::implicit(&keys, &packet),
    }
}

fn at(ms: u64) -> Millis {
    HANDED.saturating_add(Millis(ms))
}

fn just_before(at: Millis) -> Millis {
    Millis(at.0.checked_sub(1).unwrap())
}

/// Where the latest wait can end: a queue wait and a proof wait after the
/// handover.
fn bound() -> Millis {
    at(QUEUE_WAIT_MAX.0).saturating_add(PROOF_WAIT)
}

#[test]
fn the_proof_wait_counts_from_the_air_report() {
    let mut receipts = Receipts::default();
    let sent = sent(&mut receipts, b"m");
    receipts.left(&sent.frame, Some(AIR), HANDED);
    // A wait set later is for packets that leave later.
    receipts.set_wait(Millis(2_000));
    receipts.expire(at(30_000));
    assert_eq!(receipts.len(), 1, "unreported, still awaited");
    // Reported from another interface, it isn't the frame handed here.
    receipts.aired(InterfaceId::new(2), &sent.frame, at(2_000));
    assert_eq!(receipts.next_expiry(), Some(bound()));
    receipts.aired(AIR, &sent.frame, at(13_000));
    assert_eq!(receipts.next_expiry(), Some(at(23_000)));
    assert!(receipts.awaits(&sent.proof.destination(), at(22_999)));
    assert!(receipts.prove(&sent.proof, at(22_999)));
    assert_eq!(sent.receipt.delivery(), Delivery::Delivered);
}

#[test]
fn the_wait_ends_its_proof_wait_after_the_report() {
    let mut receipts = Receipts::default();
    let sent = sent(&mut receipts, b"m");
    receipts.left(&sent.frame, Some(AIR), HANDED);
    receipts.aired(AIR, &sent.frame, at(13_000));
    assert!(!receipts.awaits(&sent.proof.destination(), at(23_000)));
    assert!(!receipts.prove(&sent.proof, at(23_000)));
    receipts.expire(at(23_000));
    assert_eq!(sent.receipt.delivery(), Delivery::Unconfirmed);
}

#[test]
fn an_unreported_frame_is_awaited_a_queue_wait_and_a_proof_wait_after_handover() {
    let mut receipts = Receipts::default();
    let sent = sent(&mut receipts, b"m");
    receipts.left(&sent.frame, Some(AIR), HANDED);
    assert_eq!(receipts.next_expiry(), Some(bound()));
    receipts.expire(Millis(bound().0.checked_sub(1).unwrap()));
    assert_eq!(sent.receipt.delivery(), Delivery::Pending);
    receipts.expire(bound());
    assert_eq!(sent.receipt.delivery(), Delivery::Unconfirmed);
    assert!(receipts.is_empty());
}

#[test]
fn a_report_neither_outlasts_the_bound_nor_shortens_the_wait_from_handover() {
    let mut receipts = Receipts::default();
    let late = sent(&mut receipts, b"late");
    let early = sent(&mut receipts, b"early");
    receipts.left(&late.frame, Some(AIR), HANDED);
    receipts.left(&early.frame, Some(AIR), HANDED);
    // A clock gone wrong either way.
    receipts.aired(AIR, &late.frame, Millis(u64::MAX));
    receipts.aired(AIR, &early.frame, Millis(0));
    assert!(receipts.awaits(&late.proof.destination(), just_before(bound())));
    assert!(!receipts.awaits(&late.proof.destination(), bound()));
    let from_handover = HANDED.saturating_add(PROOF_WAIT);
    assert_eq!(receipts.next_expiry(), Some(from_handover));
    assert!(receipts.awaits(&early.proof.destination(), just_before(from_handover)));
}

#[test]
fn a_report_of_a_frame_whose_wait_started_at_handover_changes_nothing() {
    let mut receipts = Receipts::default();
    let sent = sent(&mut receipts, b"m");
    receipts.left(&sent.frame, None, HANDED);
    receipts.aired(AIR, &sent.frame, at(5_000));
    assert_eq!(
        receipts.next_expiry(),
        Some(HANDED.saturating_add(PROOF_WAIT))
    );
    // Nor does a report of a frame still queued, or of another frame.
    let queued = sent_queued(&mut receipts);
    receipts.aired(AIR, &queued, at(5_000));
    receipts.aired(AIR, b"not a packet", at(5_000));
    receipts.left(&queued, Some(AIR), at(6_000));
    assert_eq!(receipts.len(), 2);
    receipts.aired(AIR, &queued, at(6_000));
    assert_eq!(
        receipts.next_expiry(),
        Some(HANDED.saturating_add(PROOF_WAIT))
    );
    receipts.expire(HANDED.saturating_add(PROOF_WAIT));
    assert_eq!(
        receipts.next_expiry(),
        Some(at(6_000).saturating_add(PROOF_WAIT))
    );
}

#[test]
fn a_wait_counts_from_the_interfaces_later_frames_while_it_runs() {
    let mut receipts = Receipts::default();
    let first = sent(&mut receipts, b"first");
    let second = sent(&mut receipts, b"second");
    receipts.left(&first.frame, Some(AIR), HANDED);
    receipts.left(&second.frame, Some(AIR), HANDED);
    receipts.aired(AIR, &first.frame, at(4_000));
    // A frame on another interface doesn't hold the channel here.
    receipts.aired(InterfaceId::new(2), b"elsewhere", at(8_000));
    assert_eq!(receipts.next_expiry(), Some(at(14_000)));
    // The second keeps the channel busy, so the first's proof couldn't
    // come back meanwhile.
    receipts.aired(AIR, &second.frame, at(13_000));
    assert_eq!(receipts.next_expiry(), Some(at(23_000)));
    assert!(receipts.prove(&first.proof, at(22_999)));
    // A wait over by the time a frame ends isn't revived by it.
    receipts.aired(AIR, b"later", at(23_000));
    receipts.aired(AIR, b"latest", at(40_000));
    assert!(!receipts.awaits(&second.proof.destination(), at(23_000)));
    assert_eq!(second.receipt.delivery(), Delivery::Pending);
    receipts.expire(at(23_000));
    assert_eq!(second.receipt.delivery(), Delivery::Unconfirmed);
}

#[test]
fn once_its_interface_closes_a_wait_counts_from_its_last_report_or_its_handover() {
    let mut receipts = Receipts::default();
    let unreported = sent(&mut receipts, b"unreported");
    let reported = sent(&mut receipts, b"reported");
    let elsewhere = sent(&mut receipts, b"elsewhere");
    let other = InterfaceId::new(2);
    receipts.left(&unreported.frame, Some(AIR), HANDED);
    receipts.left(&reported.frame, Some(AIR), HANDED);
    receipts.left(&elsewhere.frame, Some(other), HANDED);
    receipts.aired(AIR, &reported.frame, at(13_000));
    receipts.closed(AIR);
    // Nothing more counts from the closed interface.
    receipts.aired(AIR, &unreported.frame, at(14_000));
    let wait = |s: &Sent, ms| receipts.awaits(&s.proof.destination(), at(ms));
    assert!(
        wait(&unreported, PROOF_WAIT.0.checked_sub(1).unwrap()) && !wait(&unreported, PROOF_WAIT.0)
    );
    assert!(wait(&reported, 22_999) && !wait(&reported, 23_000));
    assert!(wait(&elsewhere, 60_000), "still awaiting its report");
    receipts.aired(other, &elsewhere.frame, at(2_000));
    assert_eq!(receipts.next_expiry(), Some(at(PROOF_WAIT.0)));
}

/// Another awaited packet's frame, still queued.
fn sent_queued(receipts: &mut Receipts) -> Vec<u8> {
    sent(receipts, b"queued").frame
}
