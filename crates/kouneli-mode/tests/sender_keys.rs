//! A sender's group keys (ADR 0016 decision 1): one per group, given to each
//! member until it accepts, resent hourly for a day, rotated daily, and the
//! previous one kept for sending until the members it expected accept the
//! new one, or for a day. An acceptance counts only for the current key and
//! the sequence of the last key message sent.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_mode::{
    FIRST_SPREAD_MS, GROUPS_MAX, KeyAccepted, MEMBERS_MAX, Outgoing, RESEND_JITTER_MS, RESEND_MS,
    RESENDS_MAX, ROTATION_MS, ROTATION_SPREAD_MS, SenderKeys,
};
use kouneli_types::{Aspect, Destination, GroupId, IdentityHash};
use kouneli_wire::{IdentityKeys, NameHash, destination_hash};

const GROUP: GroupId = GroupId::from_bytes([7; 16]);
const SENDER: IdentityHash = IdentityHash::from_bytes([1; 16]);

fn name() -> NameHash {
    NameHash::of(&Aspect::new("ithrane.zone").unwrap())
}

/// Two members, by their identities' keys and destinations.
fn members() -> (Vec<IdentityKeys>, Vec<Destination>) {
    let keys: Vec<IdentityKeys> = (0..2).map(|_| IdentityKeys::generate().unwrap()).collect();
    let destinations = keys
        .iter()
        .map(|k| destination_hash(&name(), &k.public().hash()))
        .collect();
    (keys, destinations)
}

/// `member`'s acceptance of the key message `sent`.
fn acceptance(member: &IdentityKeys, sent: &Outgoing) -> KeyAccepted {
    KeyAccepted {
        group: GROUP,
        key_id: sent.key.id(),
        sequence: sent.sequence,
        sender: SENDER,
        member: member.public(),
        name: name(),
    }
}

/// Sends `member` (index `i`) the current key at `now` and takes its
/// acceptance.
fn accept(
    keys: &mut SenderKeys,
    ids: &[IdentityKeys],
    members: &[Destination],
    i: usize,
    now: u64,
) -> bool {
    let sent = keys.send(&GROUP, &members[i], now).unwrap();
    keys.accepted(&acceptance(&ids[i], &sent))
}

fn current(keys: &SenderKeys) -> [u8; 8] {
    keys.current(&GROUP).unwrap().id()
}

#[test]
fn defining_a_group_makes_a_key_due_to_every_member_until_each_accepts() {
    let (ids, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &members, (0, 40)).unwrap();
    let mut due = keys.due(FIRST_SPREAD_MS);
    due.sort();
    let mut expected: Vec<_> = members.iter().map(|m| (GROUP, *m)).collect();
    expected.sort();
    assert_eq!(due, expected);
    assert!(keys.expected(&GROUP, 0).is_empty());
    let sent = keys.send(&GROUP, &members[0], 0).unwrap();
    assert_eq!((sent.key.id(), sent.counter), (current(&keys), 40));
    keys.send(&GROUP, &members[1], 0).unwrap();
    assert!(keys.due(FIRST_SPREAD_MS).is_empty());
    assert!(keys.accepted(&acceptance(&ids[0], &sent)));
    assert_eq!(keys.expected(&GROUP, 0), [members[0]]);
    assert_eq!(keys.identity(&GROUP, &members[0]), Some(ids[0].public()));
    // Accepted, it isn't due again once rested; the other member is.
    let resent = RESEND_MS + RESEND_JITTER_MS;
    assert_eq!(keys.due(resent), [(GROUP, members[1])]);
    // Defining it again changes nothing.
    let before = current(&keys);
    keys.define(GROUP, &members, (5, 50)).unwrap();
    assert_eq!(current(&keys), before);
    let again = keys.send(&GROUP, &members[1], resent).unwrap();
    assert_eq!(again.counter, 40, "a key keeps the counter it was made at");
    assert!(again.sequence > sent.sequence);
    assert!(sent.first && again.first, "no previous key yet");
}

#[test]
fn a_key_message_is_sent_only_for_a_keyed_group_and_member() {
    let (_, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    assert!(keys.is_empty());
    assert!(keys.send(&GROUP, &members[0], 0).is_none());
    keys.define(GROUP, &members[..1], (0, 0)).unwrap();
    assert!(!keys.is_empty());
    assert!(keys.send(&GROUP, &members[1], 0).is_none());
    assert_eq!(keys.due(FIRST_SPREAD_MS), [(GROUP, members[0])]);
}

#[test]
fn a_key_message_with_no_acceptance_is_resent_hourly_for_a_day() {
    assert_eq!((RESENDS_MAX, RESEND_MS), (24, 3_600_000));
    let (_, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &members[..1], (0, 0)).unwrap();
    let mut now = 0;
    let mut sends = 0;
    while now <= 2 * ROTATION_MS {
        if keys.due(now).is_empty() {
            now += 60_000;
            continue;
        }
        keys.send(&GROUP, &members[0], now).unwrap();
        sends += 1;
        assert!(sends <= usize::from(RESENDS_MAX), "{sends} sends");
        assert!(
            keys.due(now + RESEND_MS - 1).is_empty(),
            "not again within the hour"
        );
        let late = keys.due(now + RESEND_MS + RESEND_JITTER_MS);
        assert_eq!(late.len(), usize::from(sends < 24), "within the jitter");
    }
    assert_eq!(sends, usize::from(RESENDS_MAX), "{sends} sends");
}

#[test]
fn an_acceptance_of_another_key_group_or_from_a_non_member_counts_for_nothing() {
    let (ids, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &members, (0, 0)).unwrap();
    let sent = keys.send(&GROUP, &members[0], 0).unwrap();
    let mut other_key = acceptance(&ids[0], &sent);
    other_key.key_id = [0; 8];
    assert!(!keys.accepted(&other_key));
    let mut elsewhere = acceptance(&ids[0], &sent);
    elsewhere.group = GroupId::from_bytes([8; 16]);
    assert!(!keys.accepted(&elsewhere));
    let mut for_another = acceptance(&ids[0], &sent);
    for_another.sender = IdentityHash::from_bytes([2; 16]);
    assert!(!keys.accepted(&for_another));
    let stranger = IdentityKeys::generate().unwrap();
    assert!(!keys.accepted(&acceptance(&stranger, &sent)));
    assert!(keys.expected(&GROUP, 0).is_empty());
}

#[test]
fn an_acceptance_must_echo_the_last_sequence_sent_that_member() {
    let (ids, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &members, (0, 0)).unwrap();
    let first = keys.send(&GROUP, &members[0], 0).unwrap();
    // Never sent: whatever its sequence, nothing to echo.
    let mut unsent = acceptance(&ids[1], &first);
    unsent.sequence = 0;
    assert!(!keys.accepted(&unsent));
    let second = keys.send(&GROUP, &members[0], RESEND_MS).unwrap();
    assert!(
        !keys.accepted(&acceptance(&ids[0], &first)),
        "an old sequence"
    );
    assert!(keys.accepted(&acceptance(&ids[0], &second)));
    // Missed: a recorded acceptance replayed counts for nothing.
    keys.missed(&GROUP, &members[0], RESEND_MS);
    assert!(!keys.accepted(&acceptance(&ids[0], &second)));
    assert!(keys.expected(&GROUP, RESEND_MS).is_empty());
    assert!(accept(&mut keys, &ids, &members, 0, 2 * RESEND_MS));
    assert_eq!(keys.expected(&GROUP, 2 * RESEND_MS), [members[0]]);
}

#[test]
fn a_rotation_sends_under_the_previous_key_until_the_expected_members_accept_the_new() {
    let (ids, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &members, (0, 0)).unwrap();
    let first = current(&keys);
    let old = keys.send(&GROUP, &members[0], 0).unwrap();
    assert!(keys.accepted(&acceptance(&ids[0], &old)));
    assert!(accept(&mut keys, &ids, &members, 1, 0));
    assert_eq!(keys.rotate_due(ROTATION_MS - 1, 9), Vec::<GroupId>::new());
    assert_eq!(keys.rotate_due(ROTATION_MS, 9), [GROUP]);
    let second = current(&keys);
    assert_ne!(first, second);
    let now = ROTATION_MS;
    // Rotated, every member is due the new key within the spread, counted
    // afresh.
    assert_eq!(keys.due(now + ROTATION_SPREAD_MS).len(), 2);
    assert_eq!(keys.sending_key(&GROUP, now).unwrap().id(), first);
    assert_eq!(keys.expected(&GROUP, now).len(), 2);
    // A late acceptance of the previous key counts for nothing.
    assert!(!keys.accepted(&acceptance(&ids[0], &old)));
    let sent = keys.send(&GROUP, &members[0], now).unwrap();
    assert_eq!(
        (sent.key.id(), sent.counter, sent.first),
        (second, 9, false)
    );
    assert!(keys.accepted(&acceptance(&ids[0], &sent)));
    assert_eq!(
        keys.sending_key(&GROUP, now).unwrap().id(),
        first,
        "one still to accept"
    );
    assert!(accept(&mut keys, &ids, &members, 1, now));
    assert_eq!(keys.sending_key(&GROUP, now).unwrap().id(), second);
    assert_eq!(keys.expected(&GROUP, now).len(), 2);
}

#[test]
fn each_group_packet_counts_higher_than_the_last_across_a_rotation() {
    let (_, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    assert_eq!(keys.next_packet(&GROUP), None, "no such group");
    keys.define(GROUP, &members, (0, 0)).unwrap();
    let mut counters = vec![keys.next_packet(&GROUP).unwrap()];
    counters.push(keys.next_packet(&GROUP).unwrap());
    keys.rotate_due(ROTATION_MS, 1);
    counters.push(keys.next_packet(&GROUP).unwrap());
    assert!(
        counters.windows(2).all(|pair| pair[0] < pair[1]),
        "{counters:?}"
    );
}

#[test]
fn after_a_day_the_new_key_is_used_and_members_that_never_accepted_it_stop_being_expected() {
    let (ids, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &members, (0, 0)).unwrap();
    let first = current(&keys);
    for i in 0..2 {
        assert!(accept(&mut keys, &ids, &members, i, 0));
    }
    keys.rotate_due(ROTATION_MS, 1);
    let second = current(&keys);
    assert!(accept(&mut keys, &ids, &members, 0, ROTATION_MS));
    let a_day_on = 2 * ROTATION_MS;
    assert_eq!(keys.sending_key(&GROUP, a_day_on - 1).unwrap().id(), first);
    assert_eq!(keys.sending_key(&GROUP, a_day_on).unwrap().id(), second);
    assert_eq!(keys.expected(&GROUP, a_day_on), [members[0]]);
    // The next rotation drops the oldest key whatever happened.
    keys.rotate_due(a_day_on, 2);
    assert_ne!(current(&keys), second);
}

#[test]
fn a_missed_proof_makes_the_member_unexpected_and_due_a_key_again_within_the_hourly_limit() {
    let (ids, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &members, (0, 0)).unwrap();
    assert!(accept(&mut keys, &ids, &members, 0, 0));
    keys.send(&GROUP, &members[1], 0).unwrap();
    keys.missed(&GROUP, &members[0], 10);
    assert!(keys.expected(&GROUP, 10).is_empty());
    assert!(
        keys.due(10).iter().all(|(_, m)| *m != members[0]),
        "not within the hour"
    );
    let resent = RESEND_MS + RESEND_JITTER_MS;
    assert!(keys.due(resent).contains(&(GROUP, members[0])));
}

#[test]
fn res_1_a_sender_keeps_keys_for_at_most_its_groups_and_their_members() {
    assert_eq!((GROUPS_MAX, MEMBERS_MAX), (16, 64));
    let mut keys = SenderKeys::new(SENDER);
    let (_, members) = members();
    for byte in 0..16 {
        keys.define(GroupId::from_bytes([byte; 16]), &members, (0, 0))
            .unwrap();
    }
    assert!(
        keys.define(GroupId::from_bytes([200; 16]), &members, (0, 0))
            .is_err()
    );
    assert_eq!(keys.len(), 16);
    keys.forget(&GroupId::from_bytes([0; 16]));
    assert!(
        keys.define(GroupId::from_bytes([200; 16]), &members, (0, 0))
            .is_ok()
    );
    keys.forget(&GroupId::from_bytes([1; 16]));
    let many: Vec<Destination> = (0..=64).map(|b| Destination::from_bytes([b; 16])).collect();
    assert!(
        keys.define(GroupId::from_bytes([201; 16]), &many, (0, 0))
            .is_err()
    );
    assert!(
        keys.define(GroupId::from_bytes([201; 16]), &many[..64], (0, 0))
            .is_ok()
    );
}

#[test]
fn key_messages_spread_and_the_next_due_is_after_the_time_given() {
    assert_eq!(
        (FIRST_SPREAD_MS, ROTATION_SPREAD_MS, RESEND_JITTER_MS),
        (600_000, 7_200_000, 600_000)
    );
    let (ids, members) = members();
    let mut keys = SenderKeys::new(SENDER);
    assert_eq!((keys.next_due(0), keys.next_rotation()), (None, None));
    keys.define(GROUP, &members, (100, 0)).unwrap();
    assert!(
        keys.next_due(99)
            .is_some_and(|at| at <= 100 + FIRST_SPREAD_MS)
    );
    // Due by the end of the spread: left to the caller.
    assert_eq!(keys.next_due(100 + FIRST_SPREAD_MS), None);
    assert_eq!(keys.next_rotation(), Some(100 + ROTATION_MS));
    keys.send(&GROUP, &members[0], 200).unwrap();
    let resend = keys.next_due(200 + FIRST_SPREAD_MS).unwrap();
    assert!((200 + RESEND_MS..200 + RESEND_MS + RESEND_JITTER_MS).contains(&resend));
    assert!(accept(&mut keys, &ids, &members, 0, 300));
    assert_eq!(keys.next_due(300), keys.next_due(0).filter(|at| *at > 300));
    assert!(accept(&mut keys, &ids, &members, 1, 400));
    assert_eq!(keys.next_due(0), None);
    // Many members' first keys fall all through the spread.
    let many: Vec<Destination> = (0..64).map(|b| Destination::from_bytes([b; 16])).collect();
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &many, (0, 0)).unwrap();
    let early = keys.due(FIRST_SPREAD_MS / 2).len();
    assert!(early > 0 && early < 64, "{early} of 64 in the first half");
    assert_eq!(keys.due(FIRST_SPREAD_MS).len(), 64);
    // A member due at exactly the time given is the caller's, not a wake.
    let mut keys = SenderKeys::new(SENDER);
    keys.define(GROUP, &many[..1], (1, 0)).unwrap();
    let at = keys.next_due(0).unwrap();
    assert_eq!(keys.due(at).len(), 1);
    assert_eq!(keys.next_due(at), None);
}
