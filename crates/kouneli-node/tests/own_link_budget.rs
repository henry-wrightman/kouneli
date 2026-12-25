//! Signature checks on the node's own links draw on the proofs' budget
//! (spec §8, decision register D63): a forged proof answering a link the
//! node started, or a forged acknowledgement of a message it awaits, spends
//! a check from it, so a flood of them costs bounded CPU.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::{LINK, NOW, aspect, engine, engine_with, keys, pump};
use kouneli_core::{Inbound, InboundConfig, Inboxes};
use kouneli_node::Engine;
use kouneli_route::{AdmissionConfig, Millis, Rate, RouterConfig};
use kouneli_types::{Delivery, Destination, InterfaceId, Priority};
use kouneli_wire::{DestinationType, Packet, PacketType};

const FORGED: usize = 50;
/// An interface the links in these tests don't use.
const OTHER: InterfaceId = InterfaceId::new(2);

/// The proofs' budget at 20 checks a second on the interface, 40 at once.
fn small_budget() -> RouterConfig {
    let admission = AdmissionConfig {
        verify_proofs_per_interface: Rate {
            count: 20,
            per: Millis(1_000),
            burst: 40,
        },
        ..AdmissionConfig::default()
    };
    RouterConfig {
        admission,
        ..RouterConfig::default()
    }
}

/// The own links' node budget at 20 checks a second, 40 at once.
fn small_node_budget() -> RouterConfig {
    let admission = AdmissionConfig {
        verify_own_links_node: Rate {
            count: 20,
            per: Millis(1_000),
            burst: 40,
        },
        ..AdmissionConfig::default()
    };
    RouterConfig {
        admission,
        ..RouterConfig::default()
    }
}

/// A with a small proofs' budget, and B, whose destination A has heard.
fn pair() -> (Engine, Engine, Destination, Inbound) {
    pair_with(small_budget())
}

/// A with `config`, and B, whose destination A has heard.
fn pair_with(config: RouterConfig) -> (Engine, Engine, Destination, Inbound) {
    let (mut a, _) = engine_with(1, config);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    (a, b, to, stream)
}

fn later(ms: u64) -> Millis {
    Millis(NOW.0.checked_add(ms).unwrap())
}

/// The first frame `from` has that is a proof on a link.
fn link_proof(from: &mut Engine) -> Vec<u8> {
    proof_to(from, DestinationType::Link)
}

/// The first frame `from` has that is a proof to a destination of `kind`.
fn proof_to(from: &mut Engine, kind: DestinationType) -> Vec<u8> {
    std::iter::from_fn(|| from.next_frame(NOW))
        .map(|(_, bytes)| bytes)
        .find(|bytes| {
            let packet = Packet::parse(bytes, 500).unwrap();
            packet.flags.packet_type == PacketType::Proof && packet.flags.destination_type == kind
        })
        .unwrap()
}

/// `bytes` with one bit of its payload's byte `at` flipped, from the end if
/// `from_end`.
fn forge(bytes: &[u8], from_end: bool) -> Vec<u8> {
    let payload = Packet::parse(bytes, 500).unwrap().payload.len();
    let start = bytes.len().checked_sub(payload).unwrap();
    let at = if from_end {
        bytes.len().checked_sub(1).unwrap()
    } else {
        start
    };
    let mut forged = bytes.to_vec();
    forged[at] ^= 1;
    forged
}

#[test]
fn forged_proofs_of_a_link_the_node_started_spend_the_proofs_budget() {
    let (mut a, mut b, to, _stream) = pair();
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    pump(&mut a, &mut b);
    let proof = link_proof(&mut b);
    let forged = forge(&proof, false);
    for _ in 0..FORGED {
        a.receive(LINK, &forged, NOW);
    }
    a.receive(LINK, &proof, NOW);
    assert!(a.next_frame(NOW).is_none(), "no budget left this instant");
    a.receive(LINK, &proof, later(3_000));
    assert!(a.next_frame(later(3_000)).is_some(), "the link opens");
}

/// A with a small proofs' budget and B, on an interface of `bitrate_bps`,
/// with a link between them. A forges `forged` acknowledgements of a message
/// it sent, then has the real one: what the receipt says then.
fn after_forged_acks(bitrate_bps: u64, forged: usize) -> Delivery {
    let make = |seed, config| {
        let inboxes = Inboxes::new(InboundConfig::default());
        let mut engine = Engine::new(keys(seed), config, inboxes.clone()).unwrap();
        assert!(engine.open_interface(LINK, bitrate_bps, false, NOW));
        (engine, inboxes)
    };
    let (mut a, _) = make(1, small_budget());
    let (mut b, inboxes) = make(10, RouterConfig::default());
    let to = b.register(&aspect(), NOW);
    let _stream = inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    while pump(&mut a, &mut b) > 0 || pump(&mut b, &mut a) > 0 {}
    let receipt = a.send(&to, Priority::Payment, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    let ack = link_proof(&mut b);
    for _ in 0..forged {
        a.receive(LINK, &forge(&ack, true), NOW);
    }
    a.receive(LINK, &ack, NOW);
    receipt.delivery()
}

/// The first check of a message's acknowledgements is covered on a fast
/// interface (ADR 0020). Opening the link spent two of the burst of 40, so
/// 38 forgeries leave room for the real acknowledgement there, and on a
/// slow interface, where nothing is covered, 37 do.
#[test]
fn res_3_only_a_fast_interface_covers_checks_of_a_messages_acknowledgements() {
    assert_eq!(after_forged_acks(10_000_000, 38), Delivery::Delivered);
    assert_eq!(after_forged_acks(10_000_000, 39), Delivery::Pending);
    assert_eq!(after_forged_acks(500_000, 37), Delivery::Delivered);
    assert_eq!(after_forged_acks(500_000, 38), Delivery::Pending);
}

#[test]
fn forged_acknowledgements_spend_the_proofs_budget() {
    let (mut a, mut b, to, _stream) = pair();
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    let receipt = a.send(&to, Priority::Payment, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    let ack = link_proof(&mut b);
    let forged = forge(&ack, true);
    for _ in 0..FORGED {
        a.receive(LINK, &forged, NOW);
    }
    a.receive(LINK, &ack, NOW);
    assert_eq!(receipt.delivery(), Delivery::Pending, "no budget left");
    a.receive(LINK, &ack, later(3_000));
    assert_eq!(receipt.delivery(), Delivery::Delivered);
}

#[test]
fn link_messages_pass_while_the_proofs_budget_is_spent() {
    // B, with the small budget, answers the link A opens, and sends single
    // packets only.
    let (mut a, a_inboxes) = engine(1);
    let (mut b, b_inboxes) = engine_with(10, small_budget());
    b.set_open_links(false);
    let to = b.register(&aspect(), NOW);
    let b_stream = b_inboxes.stream(to, &aspect());
    let from = a.register(&aspect(), NOW);
    let _a_stream = a_inboxes.stream(from, &aspect());
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    assert_eq!(a.links(), 1);
    // Forged proofs of a single packet B sent spend B's proofs' budget.
    b.send(&from, Priority::Bulk, b"x", NOW).unwrap();
    pump(&mut b, &mut a);
    let proof = proof_to(&mut a, DestinationType::Single);
    let forged = forge(&proof, true);
    for _ in 0..FORGED {
        b.receive(LINK, &forged, NOW);
    }
    b.receive(LINK, &proof, NOW);
    assert_eq!(b.deliveries_proven(), 0, "no budget left");
    // A message on the link costs B no signature check, so it arrives.
    a.send(&to, Priority::Payment, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    let got: Vec<_> = std::iter::from_fn(|| b_stream.try_recv())
        .map(|m| m.payload)
        .collect();
    // The inbox hands out `payment` before `bulk`.
    assert_eq!(got.first().map(|p| &p[..]), Some(&b"m"[..]));
}

#[test]
fn other_proofs_spending_their_budget_leave_own_links_theirs() {
    // A's node budget for other proofs holds one check.
    let admission = AdmissionConfig {
        verify_proofs_node: Rate {
            count: 1,
            per: Millis(1_000),
            burst: 1,
        },
        ..AdmissionConfig::default()
    };
    let config = RouterConfig {
        admission,
        ..RouterConfig::default()
    };
    let (mut a, _) = engine_with(1, config);
    let (mut b, b_inboxes) = engine(10);
    let to = b.register(&aspect(), NOW);
    let _stream = b_inboxes.stream(to, &aspect());
    pump(&mut b, &mut a);
    // The first send goes as a single packet and asks for a link; B proves
    // the packet and answers the request.
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    pump(&mut a, &mut b);
    let frames: Vec<Vec<u8>> = std::iter::from_fn(|| b.next_frame(NOW))
        .map(|(_, bytes)| bytes)
        .collect();
    let proof = |kind| {
        frames
            .iter()
            .find(|bytes| {
                let packet = Packet::parse(bytes, 500).unwrap();
                packet.flags.packet_type == PacketType::Proof
                    && packet.flags.destination_type == kind
            })
            .unwrap()
    };
    let (delivery, link) = (proof(DestinationType::Single), proof(DestinationType::Link));
    a.receive(LINK, &forge(delivery, true), NOW);
    a.receive(LINK, delivery, NOW);
    assert_eq!(
        a.deliveries_proven(),
        0,
        "the other proofs' budget is spent"
    );
    a.receive(LINK, link, NOW);
    assert!(a.next_frame(NOW).is_some(), "the link still opens");
}

#[test]
fn a_link_proof_counts_only_on_its_links_interface() {
    let (mut a, mut b, to, _stream) = pair_with(small_node_budget());
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    pump(&mut a, &mut b);
    let proof = link_proof(&mut b);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    let forged = forge(&proof, false);
    for _ in 0..FORGED {
        a.receive(OTHER, &forged, NOW);
    }
    a.receive(OTHER, &proof, NOW);
    let peer = keys(10).public().hash();
    assert!(
        a.link_quality(&peer).is_none(),
        "not on the link's interface"
    );
    a.receive(LINK, &proof, NOW);
    assert!(
        a.link_quality(&peer).is_some(),
        "the budget was left for it"
    );
}

#[test]
fn acknowledgements_count_only_on_their_links_interface() {
    let (mut a, mut b, to, _stream) = pair_with(small_node_budget());
    a.send(&to, Priority::Bulk, b"open", NOW).unwrap();
    pump(&mut a, &mut b);
    pump(&mut b, &mut a);
    pump(&mut a, &mut b);
    let receipt = a.send(&to, Priority::Payment, b"m", NOW).unwrap();
    pump(&mut a, &mut b);
    let ack = link_proof(&mut b);
    assert!(a.open_interface(OTHER, 10_000_000, false, NOW));
    let forged = forge(&ack, true);
    for _ in 0..FORGED {
        a.receive(OTHER, &forged, NOW);
    }
    a.receive(OTHER, &ack, NOW);
    assert_eq!(
        receipt.delivery(),
        Delivery::Pending,
        "not on the link's interface"
    );
    a.receive(LINK, &ack, NOW);
    assert_eq!(
        receipt.delivery(),
        Delivery::Delivered,
        "the budget was left for it"
    );
}
