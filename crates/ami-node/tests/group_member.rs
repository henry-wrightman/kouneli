//! Group packets as a member takes them (ADR 0016 decisions 3 and 5): only
//! on an interface with LoRa timing, only when expected, once to each of its
//! streams in the group, and proven in its slot within the proof budget.
//! The test plays the sender: it gives the member a key over `ami.node`,
//! signed with the sender's identity, and builds the group packets.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use core::time::Duration;

use ami_crypto::Signature;

use ami_core::{Inbound, Inboxes};
use ami_mode::{GroupContents, GroupKey, KeyMessage, expected_map, member_index, rank};
use ami_node::{AirTiming, Capabilities, Engine, SLOT_PROOFS_MAX};
use ami_route::Millis;
use ami_types::limits::MTU;
use ami_types::{Aspect, Destination, GroupId, Priority};
use ami_wire::{DestinationType, Flags, NameHash, Packet, PacketType, Propagation, packet_hash};
use common::{LINK, NOW, aspect, engine, keys, pump};

const GROUP: GroupId = GroupId::from_bytes([7; 16]);

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// The sender `a`, the member `b` with its inboxes, the group's members in
/// ascending order, and the key `b` holds from `a`.
struct Setup {
    b: Engine,
    inboxes: Inboxes,
    members: Vec<Destination>,
    key: GroupKey,
}

fn setup(extra: Option<&str>, allowance: Option<Duration>) -> Setup {
    let ((mut a, _), (mut b, inboxes)) = (engine(1), engine(2));
    for node in [&mut a, &mut b] {
        node.set_ami_mode(Capabilities::GROUPS, NOW);
    }
    let mut members = vec![a.register(&aspect(), NOW), b.register(&aspect(), NOW)];
    if let Some(extra) = extra {
        members.push(b.register(&Aspect::new(extra).unwrap(), NOW));
    }
    members.sort();
    while pump(&mut a, &mut b).max(pump(&mut b, &mut a)) > 0 {}
    b.define_group(GROUP, &members, NOW);
    let key = GroupKey::generate().unwrap();
    let message = KeyMessage {
        group: GROUP,
        key: key.clone(),
        recipient: b.identity(),
        counter: 1_000_000,
        sequence: 1,
        sender: keys(1).public(),
        name: NameHash::of(&aspect()),
    };
    a.set_open_links(false);
    let node = b.ami_node().unwrap();
    a.send(&node, Priority::Bulk, &message.encode(&keys(1)), NOW)
        .unwrap();
    pump(&mut a, &mut b);
    assert_eq!(b.group_keys_held(&GROUP), 1);
    let timing = AirTiming::new(ms(100), ms(10), ms(800), allowance).unwrap();
    assert!(b.set_air_timing(LINK, timing));
    while b.next_frame(NOW).is_some() {}
    Setup {
        b,
        inboxes,
        members,
        key,
    }
}

impl Setup {
    /// The index of `b`'s destination for `aspect` in the group.
    fn index(&self, aspect: &Aspect) -> usize {
        let own = ami_wire::destination_hash(&NameHash::of(aspect), &self.b.identity());
        member_index(&self.members, &own).unwrap()
    }

    /// A group packet from `a` with `counter`, expecting the members at
    /// `expected`, with a reply slot of `slot_ms`.
    fn packet(&self, counter: u64, expected: &[usize], slot_ms: u16) -> Vec<u8> {
        let contents = GroupContents {
            counter,
            expected: expected_map(expected.iter().copied()),
            slot_ms,
            class: Priority::Consensus,
            message: format!("block {counter}").into_bytes(),
        };
        let token = contents.seal(&self.key).unwrap();
        let packet = Packet {
            flags: Flags {
                context_flag: false,
                propagation: Propagation::Broadcast,
                destination_type: DestinationType::Group,
                packet_type: PacketType::Data,
            },
            hops: 0,
            transport_id: None,
            destination: Destination::from_bytes(*GROUP.as_bytes()),
            context: 0,
            payload: &token,
        };
        packet.encode(MTU).unwrap()
    }

    fn stream(&self, aspect: &Aspect) -> Inbound {
        let own = ami_wire::destination_hash(&NameHash::of(aspect), &self.b.identity());
        self.inboxes.stream(own, aspect)
    }
}

fn messages(stream: &Inbound) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| stream.try_recv())
        .map(|m| m.payload.to_vec())
        .collect()
}

#[test]
fn an_expected_member_delivers_once_and_proves_in_its_slot() {
    let mut s = setup(None, None);
    let stream = s.stream(&aspect());
    let (mine, theirs) = (s.index(&aspect()), 1 - s.index(&aspect()));
    let bytes = s.packet(5, &[mine, theirs], 130);
    s.b.receive(LINK, &bytes, NOW);
    assert_eq!(messages(&stream), [b"block 5".to_vec()]);
    let own_rank = rank(expected_map([mine, theirs]), mine).unwrap();
    let start = Millis(NOW.0 + 130 * u64::from(own_rank));
    assert!(s.b.next_wake() <= start, "woken for the slot");
    assert_eq!(s.b.group_proofs_waiting(), 1);
    s.b.tick(start);
    let (interface, proof) = s.b.next_frame(start).unwrap();
    assert_eq!(interface, LINK);
    let proof = Packet::parse(&proof, MTU).unwrap();
    let hash = packet_hash(&Packet::parse(&bytes, MTU).unwrap());
    assert_eq!(proof.flags.packet_type, PacketType::Proof);
    assert_eq!(proof.destination.as_bytes(), &hash[..16]);
    assert_eq!(proof.payload.len(), 65);
    assert_eq!(proof.payload[64], own_rank);
    let signature = Signature::from_bytes(proof.payload[..64].try_into().unwrap());
    assert!(keys(2).public().ed25519().verify(&hash, &signature).is_ok());
    // The same packet again, or the same counter sealed again: nothing.
    s.b.receive(LINK, &bytes, start);
    s.b.receive(LINK, &s.packet(5, &[mine], 130), start);
    assert!(messages(&stream).is_empty());
    assert_eq!(s.b.group_proofs_waiting(), 0);
}

#[test]
fn a_member_not_expected_or_off_a_timed_interface_takes_nothing() {
    let mut s = setup(None, None);
    let stream = s.stream(&aspect());
    let theirs = 1 - s.index(&aspect());
    s.b.receive(LINK, &s.packet(1, &[theirs], 130), NOW);
    assert!(messages(&stream).is_empty(), "a copy is coming");
    assert_eq!(s.b.group_proofs_waiting(), 0);
    // Another group, or a key not held: nothing either.
    let mine = s.index(&aspect());
    let mut other = s.packet(2, &[mine], 130);
    other[2] ^= 1;
    s.b.receive(LINK, &other, NOW);
    assert!(messages(&stream).is_empty());
    // No timing on the interface: group packets aren't taken there.
    s.b.close_interface(LINK);
    assert!(s.b.open_interface(LINK, 10_000_000, true, NOW));
    s.b.receive(LINK, &s.packet(3, &[mine], 130), NOW);
    assert!(messages(&stream).is_empty());
}

#[test]
fn a_node_that_stops_offering_groups_takes_no_group_packet() {
    let mut s = setup(None, None);
    let stream = s.stream(&aspect());
    let mine = s.index(&aspect());
    s.b.set_ami_mode(Capabilities::from_bits(2), NOW);
    s.b.receive(LINK, &s.packet(1, &[mine], 130), NOW);
    assert!(messages(&stream).is_empty());
}

#[test]
fn a_slot_passed_or_implausible_and_a_spent_budget_send_no_proof() {
    // A budget of one 100 ms proof an hour.
    let mut s = setup(None, Some(ms(400)));
    let stream = s.stream(&aspect());
    let mine = s.index(&aspect());
    // Implausible: shorter than this node's own proof and turnaround.
    s.b.receive(LINK, &s.packet(1, &[mine], 109), NOW);
    assert_eq!(messages(&stream).len(), 1, "delivered all the same");
    assert_eq!(s.b.group_proofs_waiting(), 0);
    // Passed: the node ticks only after the slot has ended.
    s.b.receive(LINK, &s.packet(2, &[mine], 130), NOW);
    assert_eq!(s.b.group_proofs_waiting(), 1);
    let late = Millis(NOW.0 + 131);
    s.b.tick(late);
    assert!(s.b.next_frame(late).is_none());
    assert_eq!(s.b.group_proofs_waiting(), 0);
    // The budget paid for that one; the next isn't proven.
    s.b.receive(LINK, &s.packet(3, &[mine], 130), late);
    assert_eq!(messages(&stream).len(), 2);
    assert_eq!(s.b.group_proofs_waiting(), 0);
    let hour = Millis(late.0 + 3_600_000);
    s.b.receive(LINK, &s.packet(4, &[mine], 130), hour);
    assert_eq!(s.b.group_proofs_waiting(), 1, "refilled an hour later");
}

#[test]
fn a_node_with_two_destinations_delivers_to_each_and_proves_once() {
    let extra = Aspect::new("kizuna.other").unwrap();
    let mut s = setup(Some("kizuna.other"), None);
    let (first, second) = (s.stream(&aspect()), s.stream(&extra));
    let lowest = s.index(&aspect()).min(s.index(&extra));
    s.b.receive(LINK, &s.packet(1, &[lowest], 130), NOW);
    assert_eq!(messages(&first).len(), 1);
    assert_eq!(messages(&second).len(), 1);
    assert_eq!(s.b.group_proofs_waiting(), 1);
}

#[test]
fn res_1_proofs_waiting_for_their_slots_are_bounded() {
    assert_eq!(SLOT_PROOFS_MAX, 64);
    let mut s = setup(None, None);
    let mine = s.index(&aspect());
    let theirs = 1 - mine;
    // Ranked after the other member, so each waits a slot.
    let expected = [mine, theirs];
    for counter in 1..=65 {
        s.b.receive(LINK, &s.packet(counter, &expected, 130), NOW);
    }
    assert_eq!(s.b.group_proofs_waiting(), SLOT_PROOFS_MAX);
}
