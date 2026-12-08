//! A group packet's contents and opening (ADR 0016 decision 3): the layout
//! inside the token, what is refused, a member opening it with the keys it
//! holds, and the replay window that refuses a counter seen or too old.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_crypto::{Token, TokenKey};
use kouneli_mode::{
    CONTENTS_HEADER_LEN, ContentsError, GROUP_MESSAGE_MAX, GroupContents, GroupKey, KeyMessage,
    MemberKeys, Refusal, ReplayWindow, WINDOW,
};
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination, GroupId, IdentityHash, Priority};
use kouneli_wire::{IdentityKeys, NameHash, destination_hash};

const GROUP: GroupId = GroupId::from_bytes([7; 16]);

fn contents(counter: u64) -> GroupContents {
    GroupContents {
        counter,
        expected: 0b1010,
        slot_ms: 1_320,
        class: Priority::Consensus,
        message: b"proposal for block 7".to_vec(),
    }
}

#[test]
fn the_contents_are_counter_map_slot_class_then_message() {
    assert_eq!((CONTENTS_HEADER_LEN, GROUP_MESSAGE_MAX), (19, 382));
    let plaintext = contents(0x0102).encode().unwrap();
    assert_eq!(&plaintext[..8], &0x0102_u64.to_be_bytes());
    assert_eq!(&plaintext[8..16], &0b1010_u64.to_be_bytes());
    assert_eq!(&plaintext[16..18], &1_320_u16.to_be_bytes());
    assert_eq!(plaintext[18], Priority::Consensus.rank());
    assert_eq!(&plaintext[19..], b"proposal for block 7");
    assert_eq!(GroupContents::parse(&plaintext), Ok(contents(0x0102)));
}

#[test]
fn contents_too_short_or_long_of_no_class_member_or_slot_are_refused() {
    let plaintext = contents(1).encode().unwrap();
    let refused = |bytes: &[u8]| GroupContents::parse(bytes).unwrap_err();
    assert_eq!(refused(&plaintext[..18]), ContentsError::Length);
    let mut class = plaintext.clone();
    class[18] = 5;
    assert_eq!(refused(&class), ContentsError::Class);
    for (at, bytes) in [(8, 8), (16, 2)] {
        let mut empty = plaintext.clone();
        empty[at..at + bytes].fill(0);
        assert_eq!(refused(&empty), ContentsError::Empty);
    }
    let mut long = contents(1);
    long.message = vec![0; GROUP_MESSAGE_MAX + 1];
    assert_eq!(long.encode(), Err(ContentsError::Length));
    let mut plaintext = contents(1).encode().unwrap();
    plaintext.truncate(CONTENTS_HEADER_LEN);
    plaintext.extend(vec![0; GROUP_MESSAGE_MAX + 1]);
    assert_eq!(refused(&plaintext), ContentsError::Length);
    long.message.pop();
    let largest = long.encode().unwrap();
    assert_eq!(GroupContents::parse(&largest), Ok(long));
    for (expected, slot_ms) in [(0, 1), (1, 0)] {
        let empty = GroupContents {
            expected,
            slot_ms,
            ..contents(1)
        };
        assert_eq!(empty.encode(), Err(ContentsError::Empty));
    }
}

/// A member, its identity and the group's destinations, and the key
/// message giving it `key` from `sender` at `counter`.
struct Member {
    keys: MemberKeys,
    me: IdentityHash,
    members: [Destination; 2],
}

fn key_message(
    sender: &IdentityKeys,
    me: IdentityHash,
    key: &GroupKey,
    counter: u64,
) -> KeyMessage {
    KeyMessage {
        group: GROUP,
        key: key.clone(),
        recipient: me,
        counter,
        sequence: counter,
        sender: sender.public(),
        name: name(),
    }
}

fn name() -> NameHash {
    NameHash::of(&Aspect::new("ithrane.zone").unwrap())
}

fn member_with(sender: &IdentityKeys, key: &GroupKey, counter: u64) -> Member {
    let me = IdentityKeys::generate().unwrap().public().hash();
    let members = [
        destination_hash(&name(), &sender.public().hash()),
        destination_hash(&name(), &me),
    ];
    let mut member = Member {
        keys: MemberKeys::new(),
        me,
        members,
    };
    member.take(&key_message(sender, me, key, counter));
    member
}

impl Member {
    fn take(&mut self, message: &KeyMessage) {
        let members = Some(&self.members[..]);
        self.keys.take(message, &self.me, members, None).unwrap();
    }

    fn open(&mut self, group: &GroupId, token: &[u8]) -> Option<(IdentityHash, GroupContents)> {
        self.keys.open(group, token, || true)
    }
}

#[test]
fn a_member_opens_a_packet_under_a_key_it_holds_once() {
    let sender = IdentityKeys::generate().unwrap();
    let key = GroupKey::generate().unwrap();
    let mut member = member_with(&sender, &key, 10);
    let token = contents(5).seal(&key).unwrap();
    // 467 bytes on the air for a 380-byte message: 448 of token.
    let mut big = contents(6);
    big.message = vec![1; 380];
    assert_eq!(big.seal(&key).unwrap().len(), 448);
    let opened = member.open(&GROUP, &token).unwrap();
    assert_eq!(opened, (sender.public().hash(), contents(5)));
    assert_eq!(member.open(&GROUP, &token), None, "a replay");
    // Another group, another key, or a token changed anywhere: nothing.
    assert_eq!(member.open(&GroupId::from_bytes([8; 16]), &token), None);
    let other = contents(7).seal(&GroupKey::generate().unwrap()).unwrap();
    assert_eq!(member.open(&GROUP, &other), None);
    let mut changed = contents(8).seal(&key).unwrap();
    changed[20] ^= 1;
    assert_eq!(member.open(&GROUP, &changed), None);
    assert!(
        member
            .open(&GROUP, &contents(8).seal(&key).unwrap())
            .is_some()
    );
}

#[test]
fn a_member_opens_under_the_previous_key_and_keeps_its_window() {
    let sender = IdentityKeys::generate().unwrap();
    let first = GroupKey::generate().unwrap();
    let mut member = member_with(&sender, &first, 10);
    let old = contents(1).seal(&first).unwrap();
    assert!(member.open(&GROUP, &old).is_some());
    // The sender rotates, and the member takes the new key.
    let second = GroupKey::generate().unwrap();
    let me = member.me;
    member.take(&key_message(&sender, me, &second, 11));
    assert_eq!(member.open(&GROUP, &old), None, "still a replay");
    assert!(
        member
            .open(&GROUP, &contents(2).seal(&first).unwrap())
            .is_some()
    );
    assert!(
        member
            .open(&GROUP, &contents(1).seal(&second).unwrap())
            .is_some()
    );
    // A third key drops the first, and its window with it.
    let third = GroupKey::generate().unwrap();
    member.take(&key_message(&sender, me, &third, 12));
    assert_eq!(
        member.open(&GROUP, &contents(3).seal(&first).unwrap()),
        None
    );
    assert!(
        member
            .open(&GROUP, &contents(2).seal(&second).unwrap())
            .is_some()
    );
    assert_eq!(
        member.open(&GROUP, &contents(1).seal(&second).unwrap()),
        None
    );
}

#[test]
fn the_replay_window_takes_new_counters_within_64_and_refuses_the_rest() {
    assert_eq!(WINDOW, 64);
    let mut window = ReplayWindow::new();
    assert!(window.take(100));
    assert!(!window.take(100));
    assert!(window.take(99), "late but new");
    assert!(!window.take(99));
    assert!(window.take(100 - 63), "the window's oldest");
    assert!(!window.take(100 - 64), "below the window");
    assert!(window.take(164));
    assert!(!window.take(100), "now below the window");
    assert!(window.take(101), "within the window and unseen");
    assert!(window.take(u64::MAX));
    assert!(!window.take(164));
    assert!(window.take(u64::MAX - 1));
    let mut fresh = ReplayWindow::default();
    assert!(fresh.take(0));
    assert!(!fresh.take(0));
}

#[test]
fn the_largest_message_fits_a_packet() {
    let mut largest = contents(1);
    largest.message = vec![0; GROUP_MESSAGE_MAX];
    let token = largest.seal(&GroupKey::generate().unwrap()).unwrap();
    // The packet's header: flags, hops, the group's id and the context.
    assert!(token.len() + 19 <= MTU, "{} bytes", token.len() + 19);
}

#[test]
fn a_token_under_a_held_key_whose_contents_dont_parse_is_refused() {
    let sender = IdentityKeys::generate().unwrap();
    let key = GroupKey::generate().unwrap();
    let mut member = member_with(&sender, &key, 10);
    let short = Token::encrypt(&TokenKey::from_bytes(key.secret()), &[0; 18]).unwrap();
    assert_eq!(member.open(&GROUP, short.as_bytes()), None);
    assert!(
        member
            .open(&GROUP, &contents(1).seal(&key).unwrap())
            .is_some()
    );
}

#[test]
fn each_sender_has_its_own_window_and_its_packets_are_its_own() {
    let (a, b) = (
        IdentityKeys::generate().unwrap(),
        IdentityKeys::generate().unwrap(),
    );
    let (key_a, key_b) = (GroupKey::generate().unwrap(), GroupKey::generate().unwrap());
    let mut member = member_with(&a, &key_a, 10);
    member.members = [
        destination_hash(&name(), &a.public().hash()),
        destination_hash(&name(), &b.public().hash()),
    ];
    let me = member.me;
    member.take(&key_message(&b, me, &key_b, 10));
    let from_a = member
        .open(&GROUP, &contents(5).seal(&key_a).unwrap())
        .unwrap();
    let from_b = member
        .open(&GROUP, &contents(5).seal(&key_b).unwrap())
        .unwrap();
    assert_eq!((from_a.0, from_b.0), (a.public().hash(), b.public().hash()));
    // The key resent keeps its window: the packet is still a replay.
    let mut resent = key_message(&b, me, &key_b, 10);
    resent.sequence = 99;
    member.take(&resent);
    assert_eq!(
        member.open(&GROUP, &contents(5).seal(&key_b).unwrap()),
        None
    );
}

#[test]
fn a_key_held_from_another_sender_is_refused() {
    let (a, b) = (
        IdentityKeys::generate().unwrap(),
        IdentityKeys::generate().unwrap(),
    );
    let key_a = GroupKey::generate().unwrap();
    let mut member = member_with(&a, &key_a, 10);
    member.members = [
        destination_hash(&name(), &a.public().hash()),
        destination_hash(&name(), &b.public().hash()),
    ];
    let passed_on = key_message(&b, member.me, &key_a, 11);
    let members = Some(&member.members[..]);
    let refused = member.keys.take(&passed_on, &member.me, members, None);
    assert_eq!(refused, Err(Refusal::Reused));
}

#[test]
fn each_mac_check_is_admitted_first_and_a_refusal_stops_the_opening() {
    let sender = IdentityKeys::generate().unwrap();
    let first = GroupKey::generate().unwrap();
    let mut member = member_with(&sender, &first, 10);
    let second = GroupKey::generate().unwrap();
    let me = member.me;
    member.take(&key_message(&sender, me, &second, 11));
    let mut asked = 0;
    let stranger = contents(1).seal(&GroupKey::generate().unwrap()).unwrap();
    let opened = member.keys.open(&GROUP, &stranger, || {
        asked += 1;
        true
    });
    assert_eq!(
        (opened, asked),
        (None, 2),
        "the current key, then the previous"
    );
    let mut asked = 0;
    let under_current = contents(1).seal(&second).unwrap();
    let opened = member.keys.open(&GROUP, &under_current, || {
        asked += 1;
        true
    });
    assert_eq!((opened.is_some(), asked), (true, 1));
    // Refused before the check: nothing opens, and the counter isn't taken.
    let under_current = contents(2).seal(&second).unwrap();
    assert_eq!(member.keys.open(&GROUP, &under_current, || false), None);
    assert!(member.open(&GROUP, &under_current).is_some());
}
