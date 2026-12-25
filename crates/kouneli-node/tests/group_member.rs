//! Group packets as a member takes them (ADR 0016 decisions 3 and 5): only
//! direct ones, on an interface with LoRa timing that allows encryption,
//! only when expected, once to each of its streams in the group, each MAC
//! check within the inbound budget, and proven in its slot within the proof
//! budget. The test plays the sender: it gives the member a key over
//! `ami.node`, signed with the sender's identity, and builds the packets.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use core::time::Duration;

use common::{LINK, NOW, aspect, engine, keys, pump};
use kouneli_core::{Inbound, Inboxes};
use kouneli_crypto::Signature;
use kouneli_mode::{GroupContents, GroupKey, KeyMessage, expected_map, member_index, rank};
use kouneli_node::{
    AirTiming, Capabilities, Engine, INBOUND_PACKETS_PER_SECOND_FAST, SLOT_PROOFS_MAX,
};
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination, GroupId, Priority};
use kouneli_wire::{
    DestinationType, Flags, NameHash, Packet, PacketType, Propagation, destination_hash,
    packet_hash,
};

const GROUP: GroupId = GroupId::from_bytes([7; 16]);
/// A member ahead of everyone, so the node under test is never rank 0.
const FIRST: Destination = Destination::from_bytes([0; 16]);
const SLOT: u16 = 130;

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// The member `b` with its inboxes, the group's members in ascending
/// order, the sender `a`'s destination, and the key `b` holds from `a`.
struct Setup {
    b: Engine,
    inboxes: Inboxes,
    members: Vec<Destination>,
    sender: Destination,
    key: GroupKey,
}

fn setup(extra: Option<&str>, allowance: Option<Duration>) -> Setup {
    let ((mut a, _), (mut b, inboxes)) = (engine(1), engine(2));
    for node in [&mut a, &mut b] {
        node.set_kouneli_mode(Capabilities::GROUPS, NOW);
    }
    let sender = a.register(&aspect(), NOW);
    let mut members = vec![FIRST, sender, b.register(&aspect(), NOW)];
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
    let node = b.kouneli_node().unwrap();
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
        sender,
        key,
    }
}

impl Setup {
    fn own(&self, aspect: &Aspect) -> Destination {
        destination_hash(&NameHash::of(aspect), &self.b.identity())
    }

    fn index(&self, destination: &Destination) -> usize {
        member_index(&self.members, destination).unwrap()
    }

    /// The indexes of the first member, the sender and `b`'s destination.
    fn all(&self) -> [usize; 3] {
        let mine = self.index(&self.own(&aspect()));
        [0, self.index(&self.sender), mine]
    }

    /// A group packet from `a` with `counter`, expecting the members at
    /// `expected`, with a reply slot of `slot_ms`, its header as `edit`
    /// leaves it.
    fn packet_as(
        &self,
        counter: u64,
        expected: &[usize],
        slot_ms: u16,
        edit: impl FnOnce(&mut Packet<'_>),
    ) -> Vec<u8> {
        let contents = GroupContents {
            counter,
            expected: expected_map(expected.iter().copied()),
            slot_ms,
            class: Priority::Consensus,
            message: format!("block {counter}").into_bytes(),
        };
        let token = contents.seal(&self.key).unwrap();
        let mut packet = Packet {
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
        edit(&mut packet);
        packet.encode(MTU).unwrap()
    }

    fn packet(&self, counter: u64, expected: &[usize], slot_ms: u16) -> Vec<u8> {
        self.packet_as(counter, expected, slot_ms, |_| {})
    }

    fn stream(&self, aspect: &Aspect) -> Inbound {
        self.inboxes.stream(self.own(aspect), aspect)
    }
}

fn messages(stream: &Inbound) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| stream.try_recv())
        .map(|m| m.payload.to_vec())
        .collect()
}

fn later(by: u64) -> Millis {
    Millis(NOW.0.saturating_add(by))
}

#[test]
fn an_expected_member_delivers_once_and_proves_in_its_slot_alone() {
    let mut s = setup(None, None);
    let stream = s.stream(&aspect());
    let all = s.all();
    let bytes = s.packet(5, &all, SLOT);
    s.b.receive(LINK, &bytes, NOW);
    assert_eq!(messages(&stream), [b"block 5".to_vec()]);
    let own_rank = rank(expected_map(all), all[2]).unwrap();
    assert!(own_rank > 0);
    let start = u64::from(SLOT) * u64::from(own_rank);
    assert_eq!(s.b.group_proofs_waiting(), 1);
    assert!(s.b.next_wake() <= later(start), "woken for the slot");
    assert!(s.b.next_frame(later(start - 1)).is_none(), "not before it");
    let (interface, proof) = s.b.next_frame(later(start)).unwrap();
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
    s.b.receive(LINK, &bytes, later(start));
    s.b.receive(LINK, &s.packet(5, &all, SLOT), later(start));
    assert!(messages(&stream).is_empty());
    assert_eq!(s.b.group_proofs_waiting(), 0);
}

#[test]
fn a_proof_waits_for_an_interface_with_room_and_goes_with_its_slot() {
    let mut s = setup(None, None);
    let _stream = s.stream(&aspect());
    let all = s.all();
    let own_rank = rank(expected_map(all), all[2]).unwrap();
    let (start, end) = (
        later(u64::from(SLOT) * u64::from(own_rank)),
        later(u64::from(SLOT) * u64::from(own_rank + 1)),
    );
    let before = s.b.next_wake();
    s.b.receive(LINK, &s.packet(1, &all, SLOT), NOW);
    assert_eq!(s.b.next_wake(), before.min(start), "woken for the slot");
    assert!(s.b.next_frame_where(start, |_| false).is_none());
    assert_eq!(s.b.group_proofs_waiting(), 1, "still waiting for room");
    // Due and waiting for room, it's left to the driver, as a relay is.
    assert_eq!(s.b.next_wake(), before);
    assert!(s.b.next_frame(end).is_none(), "gone as its slot ends");
    assert_eq!(s.b.group_proofs_waiting(), 0);
}

#[test]
fn only_direct_group_packets_on_a_timed_encrypting_interface_are_taken() {
    let mut s = setup(None, None);
    let stream = s.stream(&aspect());
    let all = s.all();
    let relayed = s.packet_as(1, &all, SLOT, |p| p.hops = 1);
    let context = s.packet_as(2, &all, SLOT, |p| p.context = 1);
    let transport = s.packet_as(3, &all, SLOT, |p| {
        p.flags.propagation = Propagation::Transport;
        p.transport_id = Some([9; 16]);
    });
    for bytes in [relayed, context, transport] {
        s.b.receive(LINK, &bytes, NOW);
    }
    assert!(messages(&stream).is_empty());
    assert!(s.b.set_encryption_allowed(LINK, false));
    s.b.receive(LINK, &s.packet(4, &all, SLOT), NOW);
    assert!(
        messages(&stream).is_empty(),
        "not where encryption is refused"
    );
    assert!(s.b.set_encryption_allowed(LINK, true));
    s.b.close_interface(LINK);
    assert!(s.b.open_interface(LINK, 10_000_000, true, NOW));
    s.b.receive(LINK, &s.packet(5, &all, SLOT), NOW);
    assert!(messages(&stream).is_empty(), "nor where there's no timing");
}

#[test]
fn a_member_not_expected_another_group_or_a_node_off_groups_take_nothing() {
    let mut s = setup(None, None);
    let stream = s.stream(&aspect());
    let [first, sender, _] = s.all();
    s.b.receive(LINK, &s.packet(1, &[first, sender], SLOT), NOW);
    assert!(messages(&stream).is_empty(), "a copy is coming");
    let all = s.all();
    let mut other = s.packet(2, &all, SLOT);
    other[2] ^= 1;
    s.b.receive(LINK, &other, NOW);
    assert!(messages(&stream).is_empty());
    s.b.receive(LINK, &s.packet(3, &all, SLOT), NOW);
    assert_eq!(s.b.group_proofs_waiting(), 1);
    s.b.set_kouneli_mode(Capabilities::from_bits(2), NOW);
    assert_eq!(messages(&stream).len(), 1);
    s.b.receive(LINK, &s.packet(4, &all, SLOT), NOW);
    assert!(messages(&stream).is_empty(), "groups no longer offered");
    s.b.set_kouneli_mode(Capabilities::NONE, NOW);
    assert_eq!(s.b.group_proofs_waiting(), 0, "dropped with Kouneli mode");
}

#[test]
fn each_mac_check_spends_the_inbound_budget_and_a_duplicate_none() {
    let mut s = setup(None, None);
    let stream = s.stream(&aspect());
    let all = s.all();
    let at = later(10_000);
    let first = s.packet(1, &all, SLOT);
    for _ in 0..2 * INBOUND_PACKETS_PER_SECOND_FAST {
        s.b.receive(LINK, &first, at);
    }
    s.b.receive(LINK, &s.packet(2, &all, SLOT), at);
    assert_eq!(messages(&stream).len(), 2, "duplicates cost no check");
    let stranger = GroupKey::generate().unwrap();
    for counter in 0..u64::from(INBOUND_PACKETS_PER_SECOND_FAST) {
        let contents = GroupContents {
            counter,
            expected: expected_map(all),
            slot_ms: SLOT,
            class: Priority::Bulk,
            message: Vec::new(),
        };
        let token = contents.seal(&stranger).unwrap();
        let mut bytes = s.packet(3, &all, SLOT);
        bytes.truncate(19);
        bytes.extend_from_slice(&token);
        s.b.receive(LINK, &bytes, at);
    }
    s.b.receive(LINK, &s.packet(3, &all, SLOT), at);
    assert!(messages(&stream).is_empty(), "the budget is spent");
    s.b.receive(LINK, &s.packet(3, &all, SLOT), later(11_000));
    assert_eq!(messages(&stream).len(), 1, "and back a second later");
}

#[test]
fn a_slot_implausible_and_a_spent_budget_send_no_proof() {
    // A budget of one 100 ms proof an hour.
    let mut s = setup(None, Some(ms(400)));
    let stream = s.stream(&aspect());
    let all = s.all();
    // Implausible: shorter than this node's own proof and turnaround.
    s.b.receive(LINK, &s.packet(1, &all, 109), NOW);
    assert_eq!(messages(&stream).len(), 1, "delivered all the same");
    assert_eq!(s.b.group_proofs_waiting(), 0);
    s.b.receive(LINK, &s.packet(2, &all, SLOT), NOW);
    assert_eq!(s.b.group_proofs_waiting(), 1);
    s.b.receive(LINK, &s.packet(3, &all, SLOT), NOW);
    assert_eq!(messages(&stream).len(), 2);
    assert_eq!(s.b.group_proofs_waiting(), 1, "the budget paid for one");
    // An hour on, the first proof's slot has long passed, and the budget
    // has refilled.
    assert!(s.b.next_frame(later(3_600_000)).is_none());
    assert_eq!(s.b.group_proofs_waiting(), 0);
    s.b.receive(LINK, &s.packet(4, &all, SLOT), later(3_600_000));
    assert_eq!(s.b.group_proofs_waiting(), 1);
    // Closing the interface drops its proofs.
    s.b.close_interface(LINK);
    assert_eq!(s.b.group_proofs_waiting(), 0);
}

#[test]
fn a_node_with_two_destinations_delivers_to_each_and_proves_under_the_lowest() {
    let extra = Aspect::new("ithrane.other").unwrap();
    let mut s = setup(Some("ithrane.other"), None);
    let (first, second) = (s.stream(&aspect()), s.stream(&extra));
    let own = [s.index(&s.own(&aspect())), s.index(&s.own(&extra))];
    let expected = [0, own[0], own[1]];
    s.b.receive(LINK, &s.packet(1, &expected, SLOT), NOW);
    assert_eq!(messages(&first).len(), 1);
    assert_eq!(messages(&second).len(), 1);
    assert_eq!(s.b.group_proofs_waiting(), 1);
    let map = expected_map(expected);
    let lowest = rank(map, own[0].min(own[1])).unwrap();
    let end = later(u64::from(SLOT) * 3);
    let proof = std::iter::from_fn(|| {
        (0..end.0)
            .step_by(10)
            .find_map(|t| s.b.next_frame(Millis(t)))
    })
    .next()
    .unwrap();
    assert_eq!(Packet::parse(&proof.1, MTU).unwrap().payload[64], lowest);
}

#[test]
fn res_1_proofs_waiting_for_their_slots_are_bounded() {
    assert_eq!(SLOT_PROOFS_MAX, 64);
    let mut s = setup(None, None);
    let _stream = s.stream(&aspect());
    let all = s.all();
    for counter in 1..=65 {
        s.b.receive(LINK, &s.packet(counter, &all, SLOT), NOW);
    }
    assert_eq!(s.b.group_proofs_waiting(), SLOT_PROOFS_MAX);
}

/// The proof speaks for the lowest destination alone, so another's stream
/// taking the message doesn't earn it (D138).
#[test]
fn another_destinations_stream_doesnt_prove_for_the_lowest() {
    let mut s = setup(Some("ithrane.other"), None);
    let extra = Aspect::new("ithrane.other").unwrap();
    let mine = [s.own(&aspect()), s.own(&extra)];
    let (lowest, other) = (*mine.iter().min().unwrap(), *mine.iter().max().unwrap());
    let expected = [0, s.index(&lowest), s.index(&other)];
    let taking = s.inboxes.stream(other, &extra);
    s.b.receive(LINK, &s.packet(1, &expected, SLOT), NOW);
    assert_eq!(messages(&taking).len(), 1);
    assert_eq!(s.b.group_proofs_waiting(), 0);
    // With the lowest not expected, the proof speaks for the other.
    s.b.receive(LINK, &s.packet(2, &[0, s.index(&other)], SLOT), NOW);
    assert_eq!(s.b.group_proofs_waiting(), 1);
    let _lowest = s.inboxes.stream(lowest, &aspect());
    s.b.receive(LINK, &s.packet(3, &expected, SLOT), NOW);
    assert_eq!(s.b.group_proofs_waiting(), 2);
}

#[test]
fn a_group_packet_not_admitted_to_a_stream_is_not_proven() {
    let mut s = setup(None, None);
    let all = s.all();
    // No stream subscribed: not proven.
    s.b.receive(LINK, &s.packet(1, &all, SLOT), NOW);
    assert_eq!(s.b.group_proofs_waiting(), 0);
    // Stream full of Control messages: a Consensus group packet drops and is not proven.
    let stream = s.stream(&aspect());
    let own = s.own(&aspect());
    for _ in 0..kouneli_types::limits::INBOUND_STREAM_DEFAULT {
        assert!(s.inboxes.deliver(&own, None, Priority::Control, b"c"));
    }
    s.b.receive(LINK, &s.packet(2, &all, SLOT), NOW);
    assert_eq!(stream.dropped(), 1);
    assert_eq!(s.b.group_proofs_waiting(), 0);
}
