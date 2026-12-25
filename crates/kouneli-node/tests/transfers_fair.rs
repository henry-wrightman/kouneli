//! Transfers that share fairly (ADR 0020): strangers holding a receiver's
//! room can't keep a peer's transfer out, and a vote gets through beside a
//! running transfer on the same connection.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, pump};
use kouneli_node::Engine;
use kouneli_route::Millis;
use kouneli_types::limits::TRANSFER_PAYLOAD_MAX;
use kouneli_types::{Delivery, Priority, Urgency};

/// Delivers every frame `from` has waiting at `now` to `to`.
fn pump_at(from: &mut Engine, to: &mut Engine, now: Millis) -> usize {
    std::iter::from_fn(|| from.next_frame(now))
        .map(|(_, bytes)| to.receive(LINK, &bytes, now))
        .count()
}

fn after(ms: u64) -> Millis {
    Millis(NOW.0.checked_add(ms).unwrap())
}

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect()
}

#[test]
fn res_2_strangers_holding_the_room_cant_keep_a_peers_transfer_out() {
    let (mut node, inboxes) = engine(10);
    let to = node.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    let announce: Vec<Vec<u8>> = std::iter::from_fn(|| node.next_frame(NOW))
        .map(|(_, frame)| frame)
        .collect();
    let hear = |seed| {
        let (mut peer, _) = engine(seed);
        for frame in &announce {
            peer.receive(LINK, frame, NOW);
        }
        peer
    };
    // Four strangers each start the largest transfer, as from behind one
    // relay, and then send nothing more.
    let huge = vec![0; TRANSFER_PAYLOAD_MAX];
    for (n, seed) in (20..24).enumerate() {
        let mut stranger = hear(seed);
        stranger
            .send_transfer(&to, Priority::Bulk, &huge, Urgency::Normal, NOW)
            .unwrap();
        while node.transfers_receiving() <= n {
            assert!(
                pump_at(&mut stranger, &mut node, NOW) + pump_at(&mut node, &mut stranger, NOW) > 0
            );
        }
    }
    assert_eq!(node.transfers_receiving(), 4);
    let mut peer = hear(1);
    let piece = bytes(20_000);
    let receipt = peer
        .send_transfer(&to, Priority::Sync, &piece, Urgency::Normal, after(2_000))
        .unwrap();
    for step in 0..400_u64 {
        let now = after(step.checked_mul(50).unwrap().checked_add(2_000).unwrap());
        peer.tick(now);
        node.tick(now);
        pump_at(&mut peer, &mut node, now);
        pump_at(&mut node, &mut peer, now);
    }
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    let got: Vec<_> = std::iter::from_fn(|| stream.try_recv()).collect();
    assert!(got.iter().any(|m| m.payload.as_ref() == piece.as_slice()));
}

#[test]
fn prio_3_a_vote_gets_through_beside_a_running_transfer() {
    let (mut node, inboxes) = engine(10);
    let to = node.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    let (mut peer, _) = engine(1);
    pump(&mut node, &mut peer);
    let blocks = bytes(200_000);
    let receipt = peer
        .send_transfer(&to, Priority::Sync, &blocks, Urgency::Normal, NOW)
        .unwrap();
    let mut votes = Vec::new();
    for step in 0..2_000_u64 {
        let now = after(step.checked_mul(10).unwrap());
        peer.tick(now);
        node.tick(now);
        pump_at(&mut peer, &mut node, now);
        // Each vote goes while the transfer fills the link's window.
        if step % 300 == 150 {
            votes.push(peer.send(&to, Priority::Consensus, b"vote", now).unwrap());
        }
        pump_at(&mut node, &mut peer, now);
    }
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    let got: Vec<_> = std::iter::from_fn(|| stream.try_recv()).collect();
    let arrived = got
        .iter()
        .filter(|m| m.class == Priority::Consensus && m.payload.as_ref() == b"vote")
        .count();
    assert_eq!(arrived, votes.len(), "{} of {} votes", arrived, votes.len());
}

#[test]
fn a_transfer_keeps_two_of_its_links_eight_places_free() {
    let (mut node, _) = engine(10);
    let to = node.register(&aspect(), NOW);
    let (mut peer, _) = engine(1);
    pump(&mut node, &mut peer);
    peer.send_transfer(&to, Priority::Bulk, &bytes(100_000), Urgency::Normal, NOW)
        .unwrap();
    // The link request, and the proof that opens the link.
    assert_eq!(pump_at(&mut peer, &mut node, NOW), 1);
    pump_at(&mut node, &mut peer, NOW);
    // With nothing acknowledged from here: the link's round-trip packet and
    // six of the transfer's frames, leaving two places for messages.
    let sent: Vec<usize> = (1..=5)
        .map(|ms| {
            peer.tick(after(ms));
            pump_at(&mut peer, &mut node, after(ms))
        })
        .collect();
    assert_eq!(sent, [7, 0, 0, 0, 0]);
}
