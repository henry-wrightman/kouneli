//! A sender's keys for its groups (ADR 0016 decision 1): one current and at
//! most one previous key per group, which members have accepted each, when
//! each member is next due the current key, and the identity each
//! accepting member proved.
//!
//! Key messages spread out: each member is due a new key at a random time
//! within a spread, and a resend at a random time within a jitter after the
//! hour, so senders that keyed or rotated together don't all transmit at
//! once on a shared channel (ADR 0016: "a rotation spreads over hours").

use std::collections::BTreeMap;

use kouneli_crypto::fill_random;
use kouneli_types::{Destination, GroupId, IdentityHash};
use kouneli_wire::IdentityPublic;

use super::{GroupKey, KeyAccepted};

/// How long after a key message a member that hasn't accepted is sent it
/// again, in milliseconds.
pub const RESEND_MS: u64 = 60 * 60 * 1_000;

/// How much later than [`RESEND_MS`] a resend goes at most, at random, in
/// milliseconds (*provisional*).
pub const RESEND_JITTER_MS: u64 = 10 * 60 * 1_000;

/// How long a group's first key spreads over, in milliseconds: members get
/// stage-1 copies until they accept it (*provisional*).
pub const FIRST_SPREAD_MS: u64 = 10 * 60 * 1_000;

/// How long a rotated key spreads over, in milliseconds: packets go under
/// the previous key meanwhile (*provisional*).
pub const ROTATION_SPREAD_MS: u64 = 2 * 60 * 60 * 1_000;

/// Key messages a member is sent at most for one key, the first included:
/// hourly for a day.
pub const RESENDS_MAX: u8 = 24;

/// How often a sender makes a new key, and how long it sends under its
/// previous one waiting for the new one's acceptances, in milliseconds.
pub const ROTATION_MS: u64 = 24 * 60 * 60 * 1_000;

/// Groups a sender keeps keys for at most, as a node holds groups (§12).
pub const GROUPS_MAX: usize = 16;

/// Members of a group a sender keeps state for at most (§12).
pub const MEMBERS_MAX: usize = 64;

/// Why a group couldn't be keyed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeysError {
    /// The sender keys as many groups as it may.
    TooManyGroups,
    /// The group has more members than a group may.
    TooManyMembers,
    /// There was no randomness to make a key with.
    Random,
}

#[derive(Debug, Default)]
struct Member {
    /// The identity the member proved by accepting.
    identity: Option<IdentityPublic>,
    accepted_current: bool,
    accepted_previous: bool,
    /// When the member is next due the current key, unless it accepts.
    due_at: u64,
    sends: u8,
    /// The sequence of the last key message sent, which only an acceptance
    /// of that message echoes.
    sequence: Option<u64>,
}

/// A key message to send: the current key, the emission counter it was made
/// at, and the next sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub key: GroupKey,
    pub counter: u64,
    pub sequence: u64,
    /// Whether the key is the group's first since it was keyed, with no
    /// previous one to send under meanwhile (ADR 0016: `sync`, not `bulk`).
    pub first: bool,
}

#[derive(Debug)]
struct Sending {
    current: GroupKey,
    /// The emission counter the current key was made at, fixed for every key
    /// message that carries it, so a member sees a resend as the same key.
    counter: u64,
    made_at: u64,
    /// The last group packet counter used, under any of the group's keys.
    packets: u64,
    previous: Option<GroupKey>,
    members: BTreeMap<Destination, Member>,
}

impl Sending {
    /// Whether the previous key is still the one to send under: it exists,
    /// the current one is less than a rotation old, and a member that
    /// accepted the previous one hasn't yet accepted the current.
    fn on_previous(&self, now: u64) -> bool {
        self.previous.is_some()
            && now < self.made_at.saturating_add(ROTATION_MS)
            && self
                .members
                .values()
                .any(|m| m.accepted_previous && !m.accepted_current)
    }
}

/// A sender's keys for its groups.
#[derive(Debug)]
pub struct SenderKeys {
    /// The sender's own identity, which acceptances must name.
    identity: IdentityHash,
    groups: BTreeMap<GroupId, Sending>,
    /// The last sequence sent, in any group.
    sequence: u64,
}

impl SenderKeys {
    /// No groups, for the sender with `identity`.
    #[must_use]
    pub const fn new(identity: IdentityHash) -> Self {
        Self {
            identity,
            groups: BTreeMap::new(),
            sequence: 0,
        }
    }

    /// Makes a key for `group`, whose other `members` are given, unless it
    /// has one, at `now` and the sender's emission `counter`. Each member is
    /// due the key at once.
    ///
    /// # Errors
    ///
    /// A [`KeysError`] past the bounds, or with no randomness.
    pub fn define(
        &mut self,
        group: GroupId,
        members: &[Destination],
        (now, counter): (u64, u64),
    ) -> Result<(), KeysError> {
        if self.groups.contains_key(&group) {
            return Ok(());
        }
        if self.groups.len() >= GROUPS_MAX {
            return Err(KeysError::TooManyGroups);
        }
        if members.len() > MEMBERS_MAX {
            return Err(KeysError::TooManyMembers);
        }
        let current = GroupKey::generate().map_err(|_| KeysError::Random)?;
        let member = || Member {
            due_at: now.saturating_add(jitter(FIRST_SPREAD_MS)),
            ..Member::default()
        };
        let members = members.iter().map(|m| (*m, member())).collect();
        let sending = Sending {
            current,
            counter,
            made_at: now,
            packets: 0,
            previous: None,
            members,
        };
        self.groups.insert(group, sending);
        Ok(())
    }

    /// Forgets `group`'s keys.
    pub fn forget(&mut self, group: &GroupId) {
        self.groups.remove(group);
    }

    /// Groups keyed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    /// Whether no group is keyed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// The next counter for a group packet to `group`: higher for each
    /// packet, under whichever key it goes, as members' windows need.
    pub fn next_packet(&mut self, group: &GroupId) -> Option<u64> {
        let sending = self.groups.get_mut(group)?;
        sending.packets = sending.packets.checked_add(1)?;
        Some(sending.packets)
    }

    /// `group`'s current key, the one key messages carry.
    #[must_use]
    pub fn current(&self, group: &GroupId) -> Option<&GroupKey> {
        self.groups.get(group).map(|s| &s.current)
    }

    /// The key to send `group`'s packets under at `now`: the previous one
    /// while members that accepted it are still to accept the current, for a
    /// rotation at most; otherwise the current one.
    #[must_use]
    pub fn sending_key(&self, group: &GroupId, now: u64) -> Option<&GroupKey> {
        let sending = self.groups.get(group)?;
        if sending.on_previous(now) {
            return sending.previous.as_ref();
        }
        Some(&sending.current)
    }

    /// The members that hold the key [`sending_key`](Self::sending_key)
    /// gives at `now`: those the sender may expect a group packet to reach.
    #[must_use]
    pub fn expected(&self, group: &GroupId, now: u64) -> Vec<Destination> {
        let Some(sending) = self.groups.get(group) else {
            return Vec::new();
        };
        let previous = sending.on_previous(now);
        let holds = |m: &Member| {
            if previous {
                m.accepted_previous
            } else {
                m.accepted_current
            }
        };
        sending
            .members
            .iter()
            .filter(|(_, m)| holds(m))
            .map(|(destination, _)| *destination)
            .collect()
    }

    /// The identity `member` of `group` proved by accepting a key.
    #[must_use]
    pub fn identity(&self, group: &GroupId, member: &Destination) -> Option<IdentityPublic> {
        self.groups.get(group)?.members.get(member)?.identity
    }

    /// The key messages due at `now`: to each member that hasn't accepted
    /// the current key, hourly, [`RESENDS_MAX`] times at most.
    #[must_use]
    pub fn due(&self, now: u64) -> Vec<(GroupId, Destination)> {
        let mut due = Vec::new();
        for (group, sending) in &self.groups {
            for (destination, m) in &sending.members {
                if m.waits() && now >= m.due_at {
                    due.push((*group, *destination));
                }
            }
        }
        due
    }

    /// A key message for `member` of `group` at `now`: the current key, its
    /// counter and the next sequence, recorded as sent. `None` for a member
    /// or group not keyed here.
    pub fn send(&mut self, group: &GroupId, member: &Destination, now: u64) -> Option<Outgoing> {
        let sending = self.groups.get_mut(group)?;
        let m = sending.members.get_mut(member)?;
        let sequence = self.sequence.saturating_add(1);
        self.sequence = sequence;
        m.due_at = now
            .saturating_add(RESEND_MS)
            .saturating_add(jitter(RESEND_JITTER_MS));
        m.sends = m.sends.saturating_add(1);
        m.sequence = Some(sequence);
        Some(Outgoing {
            key: sending.current.clone(),
            counter: sending.counter,
            sequence,
            first: sending.previous.is_none(),
        })
    }

    /// When a key message is next due after `now`, if ever. Those due by
    /// `now` are left to the caller, which sends them once it can reach the
    /// member.
    #[must_use]
    pub fn next_due(&self, now: u64) -> Option<u64> {
        self.groups
            .values()
            .flat_map(|sending| sending.members.values())
            .filter(|m| m.waits() && m.due_at > now)
            .map(|m| m.due_at)
            .min()
    }

    /// When a key is next a rotation old, if any group is keyed.
    #[must_use]
    pub fn next_rotation(&self) -> Option<u64> {
        self.groups
            .values()
            .map(|sending| sending.made_at.saturating_add(ROTATION_MS))
            .min()
    }

    /// Takes an acceptance, whose signature has verified. True if it
    /// accepts this sender's current key for one of its groups, from the
    /// identity behind one of that group's members, and echoes the sequence
    /// of the last key message sent that member: a recorded acceptance can't
    /// be replayed, and a late one of an earlier key counts for nothing.
    pub fn accepted(&mut self, accepted: &KeyAccepted) -> bool {
        if accepted.sender != self.identity {
            return false;
        }
        let Some(sending) = self.groups.get_mut(&accepted.group) else {
            return false;
        };
        if sending.current.id() != accepted.key_id {
            return false;
        }
        let Some(m) = sending.members.get_mut(&accepted.member_destination()) else {
            return false;
        };
        if m.sequence != Some(accepted.sequence) {
            return false;
        }
        m.accepted_current = true;
        m.identity = Some(accepted.member);
        true
    }

    /// Records that `member` of `group` missed a group packet: it stops
    /// being expected until it accepts again, and is due the current key
    /// again, still at most hourly.
    pub fn missed(&mut self, group: &GroupId, member: &Destination, _now: u64) {
        if let Some(m) = self.member(group, member) {
            m.accepted_current = false;
            m.accepted_previous = false;
            m.sends = 0;
            // Only an acceptance of the next key message counts again.
            m.sequence = None;
        }
    }

    /// Makes a new key, at the sender's emission `counter`, for each group
    /// whose current one is a rotation old at `now`, and returns those
    /// groups. The previous key is dropped and the current one becomes
    /// previous; a group with no randomness keeps its keys until the next
    /// try.
    pub fn rotate_due(&mut self, now: u64, counter: u64) -> Vec<GroupId> {
        let mut rotated = Vec::new();
        for (group, sending) in &mut self.groups {
            if now < sending.made_at.saturating_add(ROTATION_MS) {
                continue;
            }
            let Ok(key) = GroupKey::generate() else {
                continue;
            };
            sending.previous = Some(core::mem::replace(&mut sending.current, key));
            sending.counter = counter;
            sending.made_at = now;
            for m in sending.members.values_mut() {
                m.accepted_previous = m.accepted_current;
                m.accepted_current = false;
                m.due_at = now.saturating_add(jitter(ROTATION_SPREAD_MS));
                m.sends = 0;
                m.sequence = None;
            }
            rotated.push(*group);
        }
        rotated
    }

    fn member(&mut self, group: &GroupId, member: &Destination) -> Option<&mut Member> {
        self.groups.get_mut(group)?.members.get_mut(member)
    }
}

impl Member {
    /// Whether the member is still to be sent the current key.
    const fn waits(&self) -> bool {
        !self.accepted_current && self.sends < RESENDS_MAX
    }
}

/// A random time below `spread`, or none without randomness.
fn jitter(spread: u64) -> u64 {
    let mut bytes = [0_u8; 8];
    match fill_random(&mut bytes) {
        Ok(()) => u64::from_be_bytes(bytes).checked_rem(spread).unwrap_or(0),
        Err(_) => 0,
    }
}
