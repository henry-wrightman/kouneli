//! Group delivery's first stage (spec §12, ADR 0011, D76): groups defined by
//! their members' destinations, and a group send that tries every member,
//! one copy each, with each member's result in the receipt.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::collections::BTreeMap;
use std::sync::Mutex;

use kouneli_core::{Kouneli, Backend, InboundConfig, Inboxes, Network, group_id};
use kouneli_types::limits::{GROUP_MEMBERS_MAX, GROUPS_MAX};
use kouneli_types::{
    Aspect, Delivery, Destination, GroupDelivery, GroupError, GroupId, GroupReceipt, IdentityHash,
    LinkQuality, Priority, ReceiptResolver, SendError, SendReceipt,
};
use bytes::Bytes;
use common::block_on;

/// How the fake backend answers a send to one destination.
#[derive(Clone)]
enum Answer {
    /// A receipt the test settles through the kept resolver.
    Tracked,
    /// This error.
    Fails(SendError),
}

/// A backend whose answers, sizes and own destinations the test sets.
#[derive(Default)]
struct Fake {
    local: Vec<Destination>,
    answers: BTreeMap<Destination, Answer>,
    max: BTreeMap<Destination, usize>,
    sent: Mutex<Vec<Destination>>,
    resolvers: Mutex<Vec<(Destination, ReceiptResolver)>>,
    /// Groups the backend heard defined, with their members, or forgotten.
    heard: Mutex<Vec<(GroupId, Option<Vec<Destination>>)>>,
    /// Whether it takes group sends itself, and the members each was for.
    takes_groups: bool,
    group_sends: Mutex<Vec<Vec<Destination>>>,
}

impl Backend for Fake {
    fn local_identity(&self) -> IdentityHash {
        IdentityHash::from_bytes([1; 16])
    }

    fn register(&self, _aspect: &Aspect) -> Destination {
        Destination::from_bytes([0xAA; 16])
    }

    fn is_local(&self, to: &Destination) -> bool {
        self.local.contains(to)
    }

    fn max_payload(&self, to: &Destination) -> usize {
        self.max.get(to).copied().unwrap_or(100)
    }

    fn send(&self, to: &Destination, _: Priority, _: Bytes) -> Result<SendReceipt, SendError> {
        self.sent.lock().unwrap().push(*to);
        match self.answers.get(to).cloned().unwrap_or(Answer::Tracked) {
            Answer::Fails(error) => Err(error),
            Answer::Tracked => {
                let (receipt, resolver) = SendReceipt::tracked();
                self.resolvers.lock().unwrap().push((*to, resolver));
                Ok(receipt)
            }
        }
    }

    fn group_defined(&self, group: &GroupId, members: &[Destination]) {
        let heard = (*group, Some(members.to_vec()));
        self.heard.lock().unwrap().push(heard);
    }

    fn send_group(
        &self,
        _group: &GroupId,
        members: &[Destination],
        _class: Priority,
        _payload: &Bytes,
    ) -> Option<Vec<(Destination, Result<SendReceipt, SendError>)>> {
        if !self.takes_groups {
            return None;
        }
        self.group_sends.lock().unwrap().push(members.to_vec());
        Some(
            members
                .iter()
                .map(|m| (*m, Err(SendError::Unsupported)))
                .collect(),
        )
    }

    fn group_forgotten(&self, group: &GroupId) {
        self.heard.lock().unwrap().push((*group, None));
    }

    fn link_quality(&self, _peer: &IdentityHash) -> Option<LinkQuality> {
        None
    }
}

fn node(fake: Fake) -> Kouneli<Fake> {
    let inboxes = Inboxes::new(InboundConfig::default());
    Kouneli::new(fake, inboxes)
}

fn dest(byte: u8) -> Destination {
    Destination::from_bytes([byte; 16])
}

fn members(bytes: &[u8]) -> Vec<Destination> {
    bytes.iter().map(|b| dest(*b)).collect()
}

fn send(ami: &Kouneli<Fake>, group: &GroupId, len: usize) -> Result<GroupReceipt, SendError> {
    block_on(ami.send_group(group, Priority::Consensus, Bytes::from(vec![0; len])))
}

/// `to`'s result in `receipt`, if it was tried.
fn result(receipt: &GroupReceipt, to: u8) -> Option<&Result<SendReceipt, SendError>> {
    let to = dest(to);
    receipt
        .members()
        .iter()
        .find(|(member, _)| *member == to)
        .map(|(_, outcome)| outcome)
}

/// The counts, in the order delivered, unconfirmed, pending, not sent.
const fn counts(d: GroupDelivery) -> (usize, usize, usize, usize) {
    (d.delivered, d.unconfirmed, d.pending, d.not_sent)
}

/// The members a receipt lists, in the order they were tried.
fn tried(receipt: &GroupReceipt) -> Vec<Destination> {
    receipt.members().iter().map(|(to, _)| *to).collect()
}

#[test]
fn group_id_is_sha256_over_the_domain_and_the_sorted_members() {
    let expected = |hex: &str| {
        let bytes: Vec<u8> = hex
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        GroupId::from_bytes(bytes.try_into().unwrap())
    };
    // Python: hashlib.sha256(b"ami.group" + bytes([1]*16) + bytes([2]*16)).
    let two = expected("fade75706a0f3387a7e1ec0c0280bb31");
    assert_eq!(group_id(&members(&[1, 2])), two);
    assert_eq!(group_id(&members(&[2, 1, 2, 1])), two, "order and repeats");
    let one = expected("fba1be363a67b5a645387be75585f41c");
    assert_eq!(group_id(&members(&[7])), one);
}

#[test]
fn defining_a_group_returns_its_id_and_the_same_list_the_same_id() {
    let ami = node(Fake::default());
    let id = ami.define_group(&members(&[3, 2, 1])).unwrap();
    assert_eq!(id, group_id(&members(&[1, 2, 3])));
    assert_eq!(ami.define_group(&members(&[1, 2, 3, 3])), Ok(id));
}

#[test]
fn the_backend_hears_each_group_defined_as_held_and_each_forgotten() {
    let ami = node(Fake::default());
    let id = ami.define_group(&members(&[3, 1, 3])).unwrap();
    assert!(ami.define_group(&[]).is_err());
    ami.forget_group(&id);
    ami.close();
    assert!(ami.define_group(&members(&[4])).is_err());
    let heard = ami.backend().heard.lock().unwrap().clone();
    assert_eq!(heard, [(id, Some(members(&[1, 3]))), (id, None)]);
}

#[test]
fn a_backend_that_takes_group_sends_gets_the_members_in_turn_and_its_results_count() {
    let fake = Fake {
        takes_groups: true,
        local: members(&[1]),
        ..Fake::default()
    };
    let ami = node(fake);
    let group = ami.define_group(&members(&[1, 2, 3, 4])).unwrap();
    let first = send(&ami, &group, 1).unwrap();
    let second = send(&ami, &group, 1).unwrap();
    let sends = ami.backend().group_sends.lock().unwrap().clone();
    assert_eq!(
        sends,
        [members(&[2, 3, 4]), members(&[3, 4, 2])],
        "own left out, in turn"
    );
    assert!(
        ami.backend().sent.lock().unwrap().is_empty(),
        "no copy of its own"
    );
    assert_eq!(tried(&first), members(&[2, 3, 4]));
    assert_eq!(counts(second.delivery()), (0, 0, 0, 3));
    // Too large a payload never reaches it.
    assert!(send(&ami, &group, 101).is_err());
    assert_eq!(ami.backend().group_sends.lock().unwrap().len(), 2);
}

#[test]
fn a_group_needs_members_and_at_most_its_bound_of_distinct_ones() {
    let ami = node(Fake::default());
    assert_eq!(ami.define_group(&[]), Err(GroupError::Empty));
    let max = GROUP_MEMBERS_MAX;
    let full: Vec<Destination> = (0..max).map(|i| dest(u8::try_from(i).unwrap())).collect();
    let mut repeated = full.clone();
    repeated.extend_from_slice(&full);
    assert!(ami.define_group(&repeated).is_ok(), "repeats count once");
    let mut over = full;
    over.push(dest(0xF0));
    assert_eq!(
        ami.define_group(&over),
        Err(GroupError::TooManyMembers { max })
    );
}

#[test]
fn a_node_holds_at_most_its_bound_of_groups_until_one_is_forgotten() {
    let ami = node(Fake::default());
    let ids: Vec<GroupId> = (0..GROUPS_MAX)
        .map(|i| ami.define_group(&[dest(u8::try_from(i).unwrap())]).unwrap())
        .collect();
    let another = [dest(0xF0)];
    let max = GROUPS_MAX;
    assert_eq!(
        ami.define_group(&another),
        Err(GroupError::TooManyGroups { max })
    );
    assert_eq!(ami.define_group(&[dest(0)]), Ok(ids[0]), "already held");
    ami.forget_group(&ids[0]);
    ami.forget_group(&ids[0]);
    ami.forget_group(&GroupId::from_bytes([0xEE; 16]));
    assert!(ami.define_group(&another).is_ok());
}

#[test]
fn an_unknown_or_forgotten_group_is_refused_as_a_whole() {
    let ami = node(Fake::default());
    let unknown = GroupId::from_bytes([9; 16]);
    assert_eq!(send(&ami, &unknown, 1).err(), Some(SendError::UnknownGroup));
    let id = ami.define_group(&members(&[1])).unwrap();
    ami.forget_group(&id);
    assert_eq!(send(&ami, &id, 1).err(), Some(SendError::UnknownGroup));
    assert!(ami.backend().sent.lock().unwrap().is_empty());
}

#[test]
fn a_closed_node_refuses_to_define_or_send() {
    let ami = node(Fake::default());
    let id = ami.define_group(&members(&[1])).unwrap();
    ami.close();
    assert_eq!(ami.define_group(&members(&[2])), Err(GroupError::Closed));
    assert_eq!(send(&ami, &id, 1).err(), Some(SendError::Closed));
}

#[test]
fn group_1_one_members_failure_never_stops_the_others() {
    let mut fake = Fake::default();
    fake.answers
        .insert(dest(2), Answer::Fails(SendError::NoPath));
    let queue_full = SendError::QueueFull {
        class: Priority::Consensus,
    };
    fake.answers
        .insert(dest(3), Answer::Fails(queue_full.clone()));
    let ami = node(fake);
    let id = ami.define_group(&members(&[1, 2, 3, 4])).unwrap();
    let receipt = send(&ami, &id, 10).unwrap();
    assert_eq!(tried(&receipt), members(&[1, 2, 3, 4]));
    assert!(result(&receipt, 1).unwrap().is_ok());
    assert_eq!(
        result(&receipt, 2).unwrap().as_ref().err(),
        Some(&SendError::NoPath)
    );
    assert_eq!(
        result(&receipt, 3).unwrap().as_ref().err(),
        Some(&queue_full)
    );
    assert!(result(&receipt, 4).unwrap().is_ok());
    assert_eq!(*ami.backend().sent.lock().unwrap(), members(&[1, 2, 3, 4]));
}

#[test]
fn group_1_the_nodes_own_destinations_are_left_out_of_the_send() {
    // Its own destination takes less, but isn't sent to, so doesn't count.
    let fake = Fake {
        local: members(&[2]),
        max: BTreeMap::from([(dest(2), 1)]),
        ..Fake::default()
    };
    let ami = node(fake);
    let id = ami.define_group(&members(&[1, 2, 3])).unwrap();
    let receipt = send(&ami, &id, 50).unwrap();
    assert_eq!(tried(&receipt), members(&[1, 3]));
    assert!(result(&receipt, 2).is_none());

    let alone = ami.define_group(&members(&[2])).unwrap();
    let empty = send(&ami, &alone, 50).unwrap();
    assert!(empty.members().is_empty());
    assert_eq!(counts(block_on(empty.delivered())), (0, 0, 0, 0));
}

#[test]
fn a_payload_above_the_smallest_members_limit_is_refused_and_nothing_sent() {
    let mut fake = Fake::default();
    fake.max.insert(dest(2), 40);
    fake.max.insert(dest(3), 60);
    let ami = node(fake);
    let id = ami.define_group(&members(&[1, 2, 3])).unwrap();
    assert_eq!(
        send(&ami, &id, 41).err(),
        Some(SendError::PayloadTooLarge { max: 40 })
    );
    assert!(ami.backend().sent.lock().unwrap().is_empty());
    assert_eq!(send(&ami, &id, 40).unwrap().members().len(), 3);
}

#[test]
fn each_send_starts_one_member_later() {
    let ami = node(Fake::default());
    let id = ami.define_group(&members(&[1, 2, 3])).unwrap();
    let orders: Vec<Vec<Destination>> = (0..4)
        .map(|_| tried(&send(&ami, &id, 1).unwrap()))
        .collect();
    assert_eq!(orders[0], members(&[1, 2, 3]));
    assert_eq!(orders[1], members(&[2, 3, 1]));
    assert_eq!(orders[2], members(&[3, 1, 2]));
    assert_eq!(orders[3], members(&[1, 2, 3]));
}

#[test]
fn the_receipt_counts_each_members_fate_now_and_once_settled() {
    let mut fake = Fake::default();
    fake.answers
        .insert(dest(4), Answer::Fails(SendError::NoPath));
    let ami = node(fake);
    let id = ami.define_group(&members(&[1, 2, 3, 4])).unwrap();
    let receipt = send(&ami, &id, 1).unwrap();
    let copy = receipt.clone();
    assert_eq!(counts(receipt.delivery()), (0, 0, 3, 1));

    let mut resolvers = std::mem::take(&mut *ami.backend().resolvers.lock().unwrap());
    let (to, first) = resolvers.remove(0);
    assert_eq!(to, dest(1));
    first.delivered();
    assert_eq!(counts(copy.delivery()), (1, 0, 2, 1));
    let first_member = result(&receipt, 1).unwrap().as_ref().unwrap();
    assert_eq!(first_member.delivery(), Delivery::Delivered);
    let (_, second) = resolvers.remove(0);
    second.delivered();
    // Dropping the last resolver unresolved leaves it unconfirmed.
    drop(resolvers);
    assert_eq!(counts(block_on(receipt.delivered())), (2, 1, 0, 1));
}

#[test]
fn rotation_counts_only_the_members_sent_to() {
    // The node's own destination first: it is left out before rotating.
    let fake = Fake {
        local: members(&[1]),
        ..Fake::default()
    };
    let ami = node(fake);
    let id = ami.define_group(&members(&[1, 2, 3])).unwrap();
    let orders: Vec<Vec<Destination>> = (0..3)
        .map(|_| tried(&send(&ami, &id, 1).unwrap()))
        .collect();
    assert_eq!(
        orders,
        [members(&[2, 3]), members(&[3, 2]), members(&[2, 3])]
    );
}

#[test]
fn a_refused_send_doesnt_move_the_start() {
    let fake = Fake {
        max: BTreeMap::from([(dest(2), 5)]),
        ..Fake::default()
    };
    let ami = node(fake);
    let id = ami.define_group(&members(&[1, 2])).unwrap();
    assert_eq!(tried(&send(&ami, &id, 1).unwrap()), members(&[1, 2]));
    assert!(send(&ami, &id, 6).is_err());
    assert_eq!(tried(&send(&ami, &id, 1).unwrap()), members(&[2, 1]));
}
