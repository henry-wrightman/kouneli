//! Both sides of the key exchange for the groups a node's application
//! defined (ADR 0016 decisions 1 and 2): which members are due a key
//! message, and what to answer each message to `ami.node`. It does no I/O:
//! the engine finds each member's identity and path, and sends what it is
//! given to that member's `ami.node`.
//!
//! A node is a member of a group through those of its own destinations the
//! group lists, which the engine names through a `mine` lookup. It sends its
//! key to the group's other destinations, and answers a key it takes once
//! for each of its own, so a sender expects each by name.

use std::collections::BTreeMap;

use kouneli_types::{Destination, GroupId, IdentityHash, Priority};
use kouneli_wire::{IdentityKeys, IdentityPublic, NameHash};

use super::{
    Acceptance, GROUPS_MAX, GroupKey, KeyAccepted, KeyMessage, MEMBERS_MAX, MemberKeys, SenderKeys,
};
use crate::group::GroupContents;
use crate::header::{Header, KEY_ACCEPTED, KEY_MESSAGE};

/// A message for a peer's `ami.node`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToPeer {
    /// The peer's identity, whose `ami.node` it goes to.
    pub to: IdentityHash,
    /// `sync` for a group's first key, which members get stage-1 copies
    /// until they accept; `bulk` otherwise (ADR 0016).
    pub class: Priority,
    pub message: Vec<u8>,
}

/// What became of a message to `ami.node`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Taken {
    /// Of a version or type this node doesn't know: dropped, and counted.
    Unknown,
    /// Taken, refused, or not checked for want of budget: these answers to
    /// send, if any.
    Answers(Vec<ToPeer>),
}

const fn class(first: bool) -> Priority {
    if first {
        Priority::Sync
    } else {
        Priority::Bulk
    }
}

/// The node's groups and the keys it sends and holds for them.
#[derive(Debug)]
pub struct Exchange {
    me: IdentityHash,
    defined: BTreeMap<GroupId, Vec<Destination>>,
    sender: SenderKeys,
    member: MemberKeys,
    /// The time keys were last made at, which the next wake is after.
    checked: u64,
}

impl Exchange {
    /// No groups, for the node with identity `me`.
    #[must_use]
    pub const fn new(me: IdentityHash) -> Self {
        Self {
            me,
            defined: BTreeMap::new(),
            sender: SenderKeys::new(me),
            member: MemberKeys::new(),
            checked: 0,
        }
    }

    /// Records that the application defined `group` with `members`. False,
    /// recording nothing, past [`GROUPS_MAX`] groups or [`MEMBERS_MAX`]
    /// members, as the application's own groups are bounded (§12).
    pub fn define(&mut self, group: GroupId, members: &[Destination]) -> bool {
        let full = !self.defined.contains_key(&group) && self.defined.len() >= GROUPS_MAX;
        if full || members.len() > MEMBERS_MAX {
            return false;
        }
        self.defined.insert(group, members.to_vec());
        true
    }

    /// Forgets `group`: its definition and every key sent or held for it.
    pub fn forget(&mut self, group: &GroupId) {
        self.defined.remove(group);
        self.sender.forget(group);
        self.member.forget_group(group);
    }

    /// Forgets every key sent or held, keeping the definitions, as when Kouneli
    /// mode is turned off: keys live in memory only.
    pub fn forget_keys(&mut self) {
        self.sender = SenderKeys::new(self.me);
        self.member = MemberKeys::new();
    }

    /// Makes a key for each defined group that lists one of the node's
    /// destinations and another member, and has none yet, and rotates each
    /// key a rotation old at `now`. Each new key takes an emission time from
    /// `counter`; with none left, keys wait.
    pub fn make_keys(
        &mut self,
        now: u64,
        mine: impl Fn(&Destination) -> Option<NameHash>,
        mut counter: impl FnMut() -> Option<u64>,
    ) {
        self.checked = now;
        for (group, members) in &self.defined {
            if self.sender.current(group).is_some() || !members.iter().any(|m| mine(m).is_some()) {
                continue;
            }
            let others: Vec<Destination> = members
                .iter()
                .filter(|m| mine(m).is_none())
                .copied()
                .collect();
            if others.is_empty() {
                continue;
            }
            let Some(at) = counter() else {
                return;
            };
            // Within the bounds `define` checked, so it can fail only for
            // want of randomness, and is tried again on the next call.
            let _ = self.sender.define(*group, &others, (now, at));
        }
        if self.sender.next_rotation().is_some_and(|at| at <= now)
            && let Some(at) = counter()
        {
            self.sender.rotate_due(now, at);
        }
    }

    /// Each group and member due a key message at `now`.
    #[must_use]
    pub fn due(&self, now: u64) -> Vec<(GroupId, Destination)> {
        self.sender.due(now)
    }

    /// The key message for `member` of `group`, whose identity is
    /// `recipient`, signed with `keys` as the node's first destination in
    /// the group, and recorded as sent at `now`. `None` if the group or
    /// member isn't keyed, or the group no longer lists one of the node's.
    pub fn key_message(
        &mut self,
        (group, member): (&GroupId, &Destination),
        recipient: IdentityHash,
        keys: &IdentityKeys,
        now: u64,
        mine: impl Fn(&Destination) -> Option<NameHash>,
    ) -> Option<ToPeer> {
        let name = self.defined.get(group)?.iter().find_map(mine)?;
        let sent = self.sender.send(group, member, now)?;
        let message = KeyMessage {
            group: *group,
            key: sent.key,
            recipient,
            counter: sent.counter,
            sequence: sent.sequence,
            sender: keys.public(),
            name,
        };
        Some(ToPeer {
            to: recipient,
            class: class(sent.first),
            message: message.encode(keys),
        })
    }

    /// Takes a message to `ami.node`. A key message or acceptance is
    /// checked first for what costs nothing: its length, and that it is for
    /// this node, a group it defined, and a key it sends or could take. Only
    /// then does `admit` allow its signature check. A key taken is answered,
    /// signed with `keys`, once for each of the node's destinations in the
    /// group; `newest` gives a sender's newest announce, for staleness.
    pub fn take(
        &mut self,
        message: &[u8],
        keys: &IdentityKeys,
        admit: impl FnOnce() -> bool,
        newest: impl Fn(&IdentityHash) -> Option<u64>,
        mine: impl Fn(&Destination) -> Option<NameHash>,
    ) -> Taken {
        let Ok((header, _)) = Header::parse(message) else {
            return Taken::Unknown;
        };
        let kind = header.kind();
        if kind == KEY_ACCEPTED {
            let ours = |a: &KeyAccepted| {
                a.sender == self.me && self.sender.current(&a.group).is_some() && admit()
            };
            if let Ok(accepted) = KeyAccepted::open_if(message, ours) {
                self.sender.accepted(&accepted);
            }
            return Taken::Answers(Vec::new());
        }
        if kind != KEY_MESSAGE {
            return Taken::Unknown;
        }
        let ours = |k: &KeyMessage| {
            let members = self.defined.get(&k.group);
            k.recipient == self.me
                && members.is_some_and(|m| m.iter().any(|d| mine(d).is_some()))
                && admit()
        };
        let Ok(key) = KeyMessage::open_if(message, ours) else {
            return Taken::Answers(Vec::new());
        };
        Taken::Answers(self.answer(&key, keys, &newest, &mine))
    }

    fn answer(
        &mut self,
        key: &KeyMessage,
        keys: &IdentityKeys,
        newest: &impl Fn(&IdentityHash) -> Option<u64>,
        mine: &impl Fn(&Destination) -> Option<NameHash>,
    ) -> Vec<ToPeer> {
        let members = self.defined.get(&key.group).map(Vec::as_slice);
        let names: Vec<NameHash> = members.into_iter().flatten().filter_map(mine).collect();
        if names.is_empty() {
            return Vec::new();
        }
        let sender = key.sender.hash();
        let Ok(taken) = self.member.take(key, &self.me, members, newest(&sender)) else {
            return Vec::new();
        };
        let first = taken == Acceptance::New && self.member.keys(&sender, &key.group).count() == 1;
        names
            .into_iter()
            .map(|name| {
                let accepted = KeyAccepted {
                    group: key.group,
                    key_id: key.key.id(),
                    sequence: key.sequence,
                    sender,
                    member: keys.public(),
                    name,
                };
                ToPeer {
                    to: sender,
                    class: class(first),
                    message: accepted.encode(keys),
                }
            })
            .collect()
    }

    /// The members expected to hold the key `group`'s packets go under at
    /// `now`: those that accepted it.
    #[must_use]
    pub fn expected(&self, group: &GroupId, now: u64) -> Vec<Destination> {
        self.sender.expected(group, now)
    }

    /// The members of `group`, as the application defined it.
    #[must_use]
    pub fn members(&self, group: &GroupId) -> Option<&[Destination]> {
        self.defined.get(group).map(Vec::as_slice)
    }

    /// Opens a group packet's token for `group`, as [`MemberKeys::open`]
    /// does, each MAC check once `admit` allows it: the sender and the
    /// contents, or `None`.
    pub fn open(
        &mut self,
        group: &GroupId,
        token: &[u8],
        admit: impl FnMut() -> bool,
    ) -> Option<(IdentityHash, GroupContents)> {
        self.member.open(group, token, admit)
    }

    /// The key `group`'s packets go under at `now`, and the next packet's
    /// counter, if the node keys the group.
    pub fn next_packet(&mut self, group: &GroupId, now: u64) -> Option<(GroupKey, u64)> {
        let key = self.sender.sending_key(group, now)?.clone();
        Some((key, self.sender.next_packet(group)?))
    }

    /// The identity `member` of `group` proved by accepting this node's key.
    #[must_use]
    pub fn identity(&self, group: &GroupId, member: &Destination) -> Option<IdentityPublic> {
        self.sender.identity(group, member)
    }

    /// Records that `member` missed a group packet's deadline: it stops being
    /// expected until it accepts again, and is due the key again.
    pub fn missed(&mut self, group: &GroupId, member: &Destination, now: u64) {
        self.sender.missed(group, member, now);
    }

    /// Keys held for `group`, from every other member.
    #[must_use]
    pub fn held(&self, group: &GroupId) -> usize {
        self.member.keys_for_group(group).count()
    }

    /// When a key message is next due or a key next rotated, if ever, after
    /// keys were last made. Members due by then that couldn't be reached
    /// are tried again on the caller's next tick or announce, not here.
    #[must_use]
    pub fn next_wake(&self) -> Option<u64> {
        let resend = self.sender.next_due(self.checked).unwrap_or(u64::MAX);
        let rotation = self.sender.next_rotation().unwrap_or(u64::MAX);
        Some(resend.min(rotation)).filter(|&at| at < u64::MAX)
    }
}
