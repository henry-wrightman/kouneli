//! A member's rules for taking a sender's group key (ADR 0016 decision 2,
//! proposed invariant GROUP-2): only for a group its own application
//! defined, only from the identity behind one of that group's member
//! destinations, only when meant for it, and never older than a key it
//! holds.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_mode::{
    Acceptance, GroupKey, HELD_MAX, KeyMessage, MemberKeys, ROTATION_SECS, Refusal,
};
use kouneli_types::{Aspect, Destination, GroupId, IdentityHash};
use kouneli_wire::{IdentityKeys, NameHash, destination_hash};

const GROUP: GroupId = GroupId::from_bytes([7; 16]);
const NOW: u64 = 1_794_928_956;

fn name() -> NameHash {
    NameHash::of(&Aspect::new("ithrane.zone").unwrap())
}

struct Setup {
    sender: IdentityKeys,
    me: IdentityHash,
    members: Vec<Destination>,
}

fn setup() -> Setup {
    let sender = IdentityKeys::generate().unwrap();
    let me = IdentityKeys::generate().unwrap().public().hash();
    let members = vec![
        destination_hash(&name(), &sender.public().hash()),
        destination_hash(&name(), &me),
    ];
    Setup {
        sender,
        me,
        members,
    }
}

fn message(s: &Setup, counter: u64) -> KeyMessage {
    KeyMessage {
        group: GROUP,
        key: GroupKey::generate().unwrap(),
        recipient: s.me,
        counter,
        sequence: 1,
        sender: s.sender.public(),
        name: name(),
    }
}

fn take(keys: &mut MemberKeys, s: &Setup, m: &KeyMessage) -> Result<Acceptance, Refusal> {
    keys.take(m, &s.me, Some(&s.members), Some(NOW))
}

fn held(keys: &MemberKeys, s: &Setup) -> Vec<[u8; 8]> {
    keys.keys(&s.sender.public().hash(), &GROUP)
        .map(GroupKey::id)
        .collect()
}

#[test]
fn group_2_a_member_takes_a_key_from_a_member_of_a_group_it_defined() {
    let s = setup();
    let mut keys = MemberKeys::new();
    let m = message(&s, NOW);
    assert_eq!(take(&mut keys, &s, &m), Ok(Acceptance::New));
    assert_eq!(held(&keys, &s), [m.key.id()]);
    // The same message again, a replay perhaps, isn't answered again.
    assert_eq!(take(&mut keys, &s, &m), Err(Refusal::Answered));
    // The same key resent, as a sender does when an acceptance was lost.
    let mut resent = m.clone();
    resent.sequence = 5;
    assert_eq!(take(&mut keys, &s, &resent), Ok(Acceptance::Again));
    assert_eq!(take(&mut keys, &s, &resent), Err(Refusal::Answered));
    resent.sequence = 4;
    assert_eq!(take(&mut keys, &s, &resent), Err(Refusal::Answered));
    assert_eq!(held(&keys, &s), [m.key.id()]);
}

#[test]
fn a_new_key_is_answered_whatever_its_sequence_and_resets_what_was_answered() {
    let s = setup();
    let mut keys = MemberKeys::new();
    let mut first = message(&s, NOW);
    first.sequence = 50;
    take(&mut keys, &s, &first).unwrap();
    // A sender that restarted counts its sequence from the start again.
    let second = message(&s, NOW + 1);
    assert_eq!(take(&mut keys, &s, &second), Ok(Acceptance::New));
    let mut resent = second.clone();
    resent.sequence = 2;
    assert_eq!(take(&mut keys, &s, &resent), Ok(Acceptance::Again));
}

#[test]
fn group_2_a_key_for_another_member_a_group_not_defined_or_a_non_member_is_refused() {
    let s = setup();
    let mut keys = MemberKeys::new();
    let mut m = message(&s, NOW);
    m.recipient = IdentityHash::from_bytes([9; 16]);
    assert_eq!(take(&mut keys, &s, &m), Err(Refusal::NotForMe));
    let m = message(&s, NOW);
    assert_eq!(
        keys.take(&m, &s.me, None, Some(NOW)),
        Err(Refusal::NoSuchGroup)
    );
    let only_me = [destination_hash(&name(), &s.me)];
    assert_eq!(
        keys.take(&m, &s.me, Some(&only_me), Some(NOW)),
        Err(Refusal::NotAMember)
    );
    let mut other_name = message(&s, NOW);
    other_name.name = NameHash::of(&Aspect::new("other.app").unwrap());
    assert_eq!(take(&mut keys, &s, &other_name), Err(Refusal::NotAMember));
    assert!(keys.is_empty());
}

#[test]
fn group_2_a_newer_key_replaces_the_current_one_which_is_kept_and_an_older_one_is_refused() {
    let s = setup();
    let mut keys = MemberKeys::new();
    let (first, second, third) = (
        message(&s, NOW),
        message(&s, NOW + 10),
        message(&s, NOW + 20),
    );
    take(&mut keys, &s, &first).unwrap();
    take(&mut keys, &s, &second).unwrap();
    assert_eq!(held(&keys, &s), [second.key.id(), first.key.id()]);
    // Never older than one held, whether it was held before or not.
    assert_eq!(take(&mut keys, &s, &first), Err(Refusal::Older));
    assert_eq!(
        take(&mut keys, &s, &message(&s, NOW + 5)),
        Err(Refusal::Older)
    );
    // Another key under the same counter is no newer.
    let mut same_counter = message(&s, NOW + 10);
    same_counter.sequence = 9;
    assert_eq!(take(&mut keys, &s, &same_counter), Err(Refusal::Older));
    // A third drops the oldest: two at most.
    take(&mut keys, &s, &third).unwrap();
    assert_eq!(held(&keys, &s), [third.key.id(), second.key.id()]);
}

#[test]
fn group_2_the_current_key_resent_under_any_counter_changes_nothing() {
    let s = setup();
    let mut keys = MemberKeys::new();
    let (first, second) = (message(&s, NOW), message(&s, NOW + 10));
    take(&mut keys, &s, &first).unwrap();
    take(&mut keys, &s, &second).unwrap();
    for (counter, sequence) in [(NOW, 2), (NOW + 10, 3), (NOW + 99, 4)] {
        let mut resent = second.clone();
        resent.counter = counter;
        resent.sequence = sequence;
        assert_eq!(take(&mut keys, &s, &resent), Ok(Acceptance::Again));
        assert_eq!(held(&keys, &s), [second.key.id(), first.key.id()]);
    }
    // The higher counter wasn't kept: a key between the two is still newer.
    assert_eq!(
        take(&mut keys, &s, &message(&s, NOW + 11)),
        Ok(Acceptance::New)
    );
}

#[test]
fn group_2_a_key_message_far_older_than_the_senders_newest_announce_is_refused() {
    let s = setup();
    let mut keys = MemberKeys::new();
    let old = message(&s, NOW);
    let newest = NOW + 2 * ROTATION_SECS + 1;
    assert_eq!(
        keys.take(&old, &s.me, Some(&s.members), Some(newest)),
        Err(Refusal::Stale)
    );
    let recent = NOW + 2 * ROTATION_SECS;
    assert_eq!(
        keys.take(&old, &s.me, Some(&s.members), Some(recent)),
        Ok(Acceptance::New)
    );
}

#[test]
fn with_no_announce_heard_a_key_is_never_stale() {
    let s = setup();
    let mut keys = MemberKeys::new();
    let m = message(&s, 0);
    assert_eq!(
        keys.take(&m, &s.me, Some(&s.members), None),
        Ok(Acceptance::New)
    );
}

#[test]
fn a_groups_keys_are_every_senders_and_forgetting_it_leaves_other_groups() {
    let (s, t) = (setup(), setup());
    let mut keys = MemberKeys::new();
    take(&mut keys, &s, &message(&s, NOW)).unwrap();
    take(&mut keys, &s, &message(&s, NOW + 1)).unwrap();
    let mut from_t = message(&t, NOW);
    from_t.recipient = s.me;
    let members = [t.members[0], s.members[1]];
    keys.take(&from_t, &s.me, Some(&members), Some(NOW))
        .unwrap();
    let other = GroupId::from_bytes([8; 16]);
    let mut elsewhere = message(&s, NOW);
    elsewhere.group = other;
    take(&mut keys, &s, &elsewhere).unwrap();
    assert_eq!((keys.len(), keys.is_empty()), (3, false));
    assert_eq!(keys.keys_for_group(&GROUP).count(), 3);
    assert_eq!(keys.keys_for_group(&other).count(), 1);
    keys.forget_group(&GROUP);
    assert_eq!(keys.len(), 1);
    assert_eq!(keys.keys_for_group(&GROUP).count(), 0);
    let left: Vec<_> = keys.keys_for_group(&other).map(GroupKey::id).collect();
    assert_eq!(left, [elsewhere.key.id()]);
}

#[test]
fn res_1_a_member_holds_keys_for_at_most_held_max_senders_and_groups() {
    assert_eq!(HELD_MAX, 1_024);
    let mut keys = MemberKeys::with_max(2);
    let s = setup();
    take(&mut keys, &s, &message(&s, NOW)).unwrap();
    for _ in 0..3 {
        let other = setup();
        let mut m = message(&other, NOW);
        m.recipient = s.me;
        let members = [other.members[0], destination_hash(&name(), &s.me)];
        let _ = keys.take(&m, &s.me, Some(&members), Some(NOW));
        assert!(keys.len() <= 2);
    }
    let full = setup();
    let mut m = message(&full, NOW);
    m.recipient = s.me;
    let members = [full.members[0], destination_hash(&name(), &s.me)];
    assert_eq!(
        keys.take(&m, &s.me, Some(&members), Some(NOW)),
        Err(Refusal::Full)
    );
    // A sender already held still gets its newer key in.
    assert_eq!(
        take(&mut keys, &s, &message(&s, NOW + 1)),
        Ok(Acceptance::New)
    );
}
