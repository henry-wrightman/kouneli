//! The key exchange for a node's groups (ADR 0016 decisions 1 and 2): two
//! nodes' exchanges, joined by hand, give each other keys for a group both
//! defined, and answer only what they should.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_mode::{
    Exchange, FIRST_SPREAD_MS, GROUPS_MAX, Header, MEMBERS_MAX, MessageKind, RESEND_JITTER_MS,
    RESEND_MS, ROTATION_MS, Taken, ToPeer,
};
use kouneli_types::{Aspect, Destination, GroupId, Priority};
use kouneli_wire::{IdentityKeys, NameHash, destination_hash};

const GROUP: GroupId = GroupId::from_bytes([7; 16]);

fn name(aspect: &str) -> NameHash {
    NameHash::of(&Aspect::new(aspect).unwrap())
}

struct Node {
    keys: IdentityKeys,
    exchange: Exchange,
    /// The node's own destinations, with their names.
    own: Vec<(Destination, NameHash)>,
}

impl Node {
    fn new(aspects: &[&str]) -> Self {
        let keys = IdentityKeys::generate().unwrap();
        let own = aspects
            .iter()
            .map(|a| (destination_hash(&name(a), &keys.public().hash()), name(a)))
            .collect();
        let exchange = Exchange::new(keys.public().hash());
        Self {
            keys,
            exchange,
            own,
        }
    }

    fn make_keys(&mut self, now: u64) {
        let mine = mine(self);
        self.exchange
            .make_keys(now, mine, || (now / 1_000).checked_add(1));
    }

    /// The key message due to `to`'s first destination.
    fn key_for(&mut self, to: &Node, now: u64) -> ToPeer {
        let mine = mine(self);
        let member = to.own[0].0;
        let recipient = to.keys.public().hash();
        self.exchange
            .key_message((&GROUP, &member), recipient, &self.keys, now, mine)
            .unwrap()
    }

    fn take(&mut self, message: &[u8]) -> Taken {
        let mine = mine(self);
        self.exchange
            .take(message, &self.keys, || true, |_| None, mine)
    }
}

fn answers(taken: Taken) -> Vec<ToPeer> {
    match taken {
        Taken::Answers(answers) => answers,
        Taken::Unknown => panic!("unknown"),
    }
}

/// Two nodes in one group that both defined it.
fn pair() -> (Node, Node, Vec<Destination>) {
    let (mut a, mut b) = (Node::new(&["ithrane.zone"]), Node::new(&["ithrane.zone"]));
    let members = vec![a.own[0].0, b.own[0].0];
    assert!(a.exchange.define(GROUP, &members));
    assert!(b.exchange.define(GROUP, &members));
    (a, b, members)
}

#[test]
fn a_key_given_and_accepted_makes_the_member_expected() {
    let (mut a, mut b, _) = pair();
    assert_eq!(a.exchange.next_wake(), None);
    a.make_keys(0);
    assert_eq!(a.exchange.due(FIRST_SPREAD_MS), [(GROUP, b.own[0].0)]);
    let key = a.key_for(&b, 0);
    assert_eq!(
        (key.to, key.class),
        (b.keys.public().hash(), Priority::Sync)
    );
    let resend = a.exchange.next_wake().unwrap();
    assert!((RESEND_MS..RESEND_MS + RESEND_JITTER_MS).contains(&resend));
    let accepted = answers(b.take(&key.message));
    assert_eq!(accepted.len(), 1);
    assert_eq!(
        (accepted[0].to, accepted[0].class),
        (a.keys.public().hash(), Priority::Sync)
    );
    assert_eq!(b.exchange.held(&GROUP), 1);
    assert!(answers(a.take(&accepted[0].message)).is_empty());
    assert_eq!(a.exchange.expected(&GROUP, 0), [b.own[0].0]);
    assert!(a.exchange.due(RESEND_MS + RESEND_JITTER_MS).is_empty());
    assert_eq!(a.exchange.next_wake(), Some(ROTATION_MS));
    // A replayed key message isn't answered again.
    assert!(answers(b.take(&key.message)).is_empty());
}

#[test]
fn a_rotated_key_goes_in_bulk_and_keys_wait_for_an_emission_time() {
    let (mut a, mut b, _) = pair();
    let mut calls = 0;
    a.exchange.make_keys(0, mine(&a), || {
        calls += 1;
        None
    });
    assert_eq!((calls, a.exchange.due(0).len()), (1, 0));
    a.make_keys(0);
    a.make_keys(5);
    let first = a.key_for(&b, 5);
    answers(b.take(&first.message));
    let mut calls = 0;
    a.exchange.make_keys(ROTATION_MS - 1, mine(&a), || {
        calls += 1;
        Some(9)
    });
    assert_eq!(calls, 0, "no key made nor rotated");
    a.make_keys(ROTATION_MS);
    let rotated = a.key_for(&b, ROTATION_MS);
    assert_eq!(rotated.class, Priority::Bulk);
    let accepted = answers(b.take(&rotated.message));
    assert_eq!(accepted[0].class, Priority::Bulk);
    assert_eq!(b.exchange.held(&GROUP), 2);
}

fn mine(node: &Node) -> impl Fn(&Destination) -> Option<NameHash> + use<> {
    let own = node.own.clone();
    move |d: &Destination| own.iter().find(|(o, _)| o == d).map(|(_, n)| *n)
}

#[test]
fn a_node_answers_once_for_each_of_its_destinations_in_the_group() {
    let mut a = Node::new(&["ithrane.zone"]);
    let mut b = Node::new(&["ithrane.zone", "ithrane.other"]);
    let members = vec![a.own[0].0, b.own[0].0, b.own[1].0];
    a.exchange.define(GROUP, &members);
    b.exchange.define(GROUP, &members);
    a.make_keys(0);
    assert_eq!(a.exchange.due(FIRST_SPREAD_MS).len(), 2);
    let key = a.key_for(&b, 0);
    let accepted = answers(b.take(&key.message));
    assert_eq!(accepted.len(), 2);
    for answer in &accepted {
        answers(a.take(&answer.message));
    }
    // Only the destination the message was sent for echoes its sequence.
    assert_eq!(a.exchange.expected(&GROUP, 0), [b.own[0].0]);
}

#[test]
fn nothing_is_keyed_or_answered_for_a_group_the_node_isnt_in_or_didnt_define() {
    let (mut a, mut b, _) = pair();
    let mut stranger = Node::new(&["ithrane.zone"]);
    let members = [a.own[0].0, b.own[0].0];
    stranger.exchange.define(GROUP, &members);
    stranger.make_keys(0);
    assert!(stranger.exchange.due(0).is_empty());
    a.make_keys(0);
    let key = a.key_for(&b, 0);
    // The same node with nothing defined.
    b.exchange = Exchange::new(b.keys.public().hash());
    assert!(answers(b.take(&key.message)).is_empty());
    assert_eq!(b.exchange.held(&GROUP), 0);
    // Alone in a group, there's no one to key.
    let mut alone = Node::new(&["ithrane.zone"]);
    alone.exchange.define(GROUP, &[alone.own[0].0]);
    alone.make_keys(0);
    assert_eq!(alone.exchange.next_wake(), None);
}

#[test]
fn unknown_messages_and_unbudgeted_checks_take_nothing() {
    let (mut a, mut b, _) = pair();
    a.make_keys(0);
    let key = a.key_for(&b, 0);
    let mine = mine(&b);
    let refused = b
        .exchange
        .take(&key.message, &b.keys, || false, |_| None, mine);
    assert_eq!(refused, Taken::Answers(Vec::new()));
    assert_eq!(b.exchange.held(&GROUP), 0);
    let unknown = Header::new(MessageKind::from_byte(9)).encode();
    assert_eq!(b.take(&unknown), Taken::Unknown);
    assert_eq!(b.take(&[2, 1]), Taken::Unknown);
    assert_eq!(b.take(&[]), Taken::Unknown);
    let mut short = key.message.clone();
    short.pop();
    assert!(answers(b.take(&short)).is_empty());
    // An acceptance that doesn't open changes nothing.
    let accepted = answers(b.take(&key.message));
    let mut forged = accepted[0].message.clone();
    let last = forged.len() - 1;
    forged[last] ^= 1;
    answers(a.take(&forged));
    assert!(a.exchange.expected(&GROUP, 0).is_empty());
}

/// Whether `node` spent a signature check on `message`.
fn admitted(node: &mut Node, message: &[u8]) -> bool {
    let mut spent = false;
    let mine = mine(node);
    node.exchange.take(
        message,
        &node.keys,
        || {
            spent = true;
            true
        },
        |_| None,
        mine,
    );
    spent
}

#[test]
fn nothing_not_for_this_node_spends_a_signature_check() {
    let (mut a, mut b, _) = pair();
    let mut c = Node::new(&["ithrane.zone"]);
    a.make_keys(0);
    let key = a.key_for(&b, 0);
    // For another recipient, or a group c never defined.
    assert!(!admitted(&mut c, &key.message));
    c.exchange.define(GROUP, &[a.own[0].0, b.own[0].0]);
    assert!(!admitted(&mut c, &key.message), "c isn't a member");
    let mut short = key.message.clone();
    short.pop();
    assert!(!admitted(&mut b, &short));
    // An acceptance of another sender's key, or for a group not keyed.
    let accepted = answers(b.take(&key.message));
    assert!(!admitted(&mut c, &accepted[0].message));
    assert!(admitted(&mut a, &accepted[0].message));
    a.exchange.forget(&GROUP);
    assert!(!admitted(&mut a, &accepted[0].message));
    let again = a_key_again(&mut a, &b);
    assert!(admitted(&mut b, &again));
}

/// A fresh key from `a` to `b` once `a` defined the group again.
fn a_key_again(a: &mut Node, b: &Node) -> Vec<u8> {
    a.exchange.define(GROUP, &[a.own[0].0, b.own[0].0]);
    a.make_keys(0);
    a.key_for(b, 0).message
}

#[test]
fn a_member_due_but_unreachable_never_puts_the_wake_in_the_past() {
    let (mut a, _, _) = pair();
    a.make_keys(0);
    assert!(
        a.exchange
            .next_wake()
            .is_some_and(|at| at > 0 && at <= FIRST_SPREAD_MS)
    );
    a.make_keys(FIRST_SPREAD_MS);
    assert_eq!(a.exchange.due(FIRST_SPREAD_MS).len(), 1);
    assert_eq!(a.exchange.next_wake(), Some(ROTATION_MS));
}

#[test]
fn forgetting_a_group_or_every_key_and_the_bounds() {
    let (mut a, mut b, members) = pair();
    a.make_keys(0);
    let key = a.key_for(&b, 0);
    answers(b.take(&key.message));
    b.exchange.forget(&GROUP);
    assert_eq!(b.exchange.held(&GROUP), 0);
    assert!(answers(b.take(&a.key_for(&b, RESEND_MS).message)).is_empty());
    a.exchange.forget_keys();
    assert!(a.exchange.due(0).is_empty());
    a.make_keys(0);
    assert_eq!(a.exchange.due(FIRST_SPREAD_MS).len(), 1, "definition kept");
    a.exchange.forget(&GROUP);
    a.make_keys(0);
    assert!(a.exchange.due(0).is_empty());
    for byte in 0..u8::try_from(GROUPS_MAX).unwrap() {
        assert!(a.exchange.define(GroupId::from_bytes([byte; 16]), &members));
    }
    assert!(!a.exchange.define(GroupId::from_bytes([200; 16]), &members));
    assert!(a.exchange.define(GroupId::from_bytes([0; 16]), &members));
    let many: Vec<Destination> = (0..=MEMBERS_MAX)
        .map(|i| Destination::from_bytes([u8::try_from(i).unwrap(); 16]))
        .collect();
    assert!(!b.exchange.define(GROUP, &many));
    assert!(b.exchange.define(GROUP, &many[..MEMBERS_MAX]));
}
