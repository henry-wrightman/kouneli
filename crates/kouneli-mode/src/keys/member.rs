//! The keys a member holds from each sender, and the rules for taking one
//! (ADR 0016 decision 2, proposed invariant GROUP-2).

use core::ops::RangeInclusive;
use std::collections::BTreeMap;

use kouneli_types::{Destination, GroupId, IdentityHash};

use super::{GroupKey, KeyMessage};
use crate::group::{GroupContents, ReplayWindow, unseal};

/// Sender and group pairs a member holds keys for at most: one per other
/// member of each of its groups, 64 members in each of 16 groups.
pub const HELD_MAX: usize = 1_024;

/// A key rotation period, in the seconds an emission counter counts.
pub const ROTATION_SECS: u64 = 86_400;

/// How a member took a key message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acceptance {
    /// A key it didn't hold: it now does.
    New,
    /// The key it already holds as current, sent again under a higher
    /// sequence than any it answered for that key: answer it, as the last
    /// answer may have been lost. Nothing else changed.
    Again,
}

/// Why a member refused a key message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Meant for another member.
    NotForMe,
    /// For a group this member's application hasn't defined.
    NoSuchGroup,
    /// The sender owns none of the group's member destinations.
    NotAMember,
    /// No later than the key held from this sender for this group.
    Older,
    /// More than two rotation periods older than the sender's newest
    /// announce: a replay, perhaps after this member restarted. With no
    /// announce heard from the sender, a member can't tell, and doesn't
    /// refuse on this ground.
    Stale,
    /// The member holds keys for as many senders and groups as it may.
    Full,
    /// The current key under a sequence no higher than one already
    /// answered: a replay, or messages crossing. Answering it again would
    /// let a recorded key message make the member transmit.
    Answered,
    /// A key already held for the group from another sender: a member that
    /// knows it passing it on as its own, so its packets would be taken as
    /// that other sender's.
    Reused,
}

#[derive(Debug)]
struct Held {
    current: GroupKey,
    counter: u64,
    previous: Option<GroupKey>,
    /// The highest sequence answered for the current key.
    answered: u64,
    /// The replay windows of the current key and the previous one.
    windows: [ReplayWindow; 2],
}

impl Held {
    /// Takes `message`, from the sender these keys came from.
    fn take(&mut self, message: &KeyMessage) -> Result<Acceptance, Refusal> {
        // The same key resent, under any counter, changes nothing: the
        // previous key stays, as the sender may still send under it.
        if self.current == message.key {
            if message.sequence <= self.answered {
                return Err(Refusal::Answered);
            }
            self.answered = message.sequence;
            return Ok(Acceptance::Again);
        }
        if message.counter <= self.counter {
            return Err(Refusal::Older);
        }
        let previous = core::mem::replace(&mut self.current, message.key.clone());
        self.previous = Some(previous);
        self.counter = message.counter;
        self.answered = message.sequence;
        self.windows = [ReplayWindow::new(), self.windows[0]];
        Ok(Acceptance::New)
    }
}

/// The keys a member holds: per group and sender, a current and a previous
/// one. Keyed by group first, since a group packet doesn't say who sent it
/// and a member tries every key it holds for the group (ADR 0016).
#[derive(Debug)]
pub struct MemberKeys {
    held: BTreeMap<(GroupId, IdentityHash), Held>,
    max: usize,
}

impl Default for MemberKeys {
    fn default() -> Self {
        Self::new()
    }
}

impl MemberKeys {
    /// No keys, for at most [`HELD_MAX`] senders and groups.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_max(HELD_MAX)
    }

    /// No keys, for at most `max` senders and groups.
    #[must_use]
    pub const fn with_max(max: usize) -> Self {
        Self {
            held: BTreeMap::new(),
            max,
        }
    }

    /// Takes the key in `message`, whose signature has verified, if it is
    /// meant for `me`, for a group whose `members` this member's application
    /// defined, from the identity behind one of them, later than any held,
    /// and not stale against the sender's `newest` announce.
    ///
    /// # Errors
    ///
    /// A [`Refusal`] saying which rule it broke.
    pub fn take(
        &mut self,
        message: &KeyMessage,
        me: &IdentityHash,
        members: Option<&[Destination]>,
        newest: Option<u64>,
    ) -> Result<Acceptance, Refusal> {
        if message.recipient != *me {
            return Err(Refusal::NotForMe);
        }
        let members = members.ok_or(Refusal::NoSuchGroup)?;
        if !members.contains(&message.sender_destination()) {
            return Err(Refusal::NotAMember);
        }
        let oldest = message
            .counter
            .saturating_add(ROTATION_SECS.saturating_mul(2));
        if newest.is_some_and(|newest| newest > oldest) {
            return Err(Refusal::Stale);
        }
        let key = (message.group, message.sender.hash());
        if self.held_from_another(&key, &message.key) {
            return Err(Refusal::Reused);
        }
        if let Some(held) = self.held.get_mut(&key) {
            return held.take(message);
        }
        if self.held.len() >= self.max {
            return Err(Refusal::Full);
        }
        let held = Held {
            current: message.key.clone(),
            counter: message.counter,
            previous: None,
            answered: message.sequence,
            windows: [ReplayWindow::new(); 2],
        };
        self.held.insert(key, held);
        Ok(Acceptance::New)
    }

    /// Whether `key` is held for the group from a sender other than the one
    /// in `from`: it would open that sender's packets under the wrong sender
    /// and window.
    fn held_from_another(&self, from: &(GroupId, IdentityHash), key: &GroupKey) -> bool {
        self.held
            .range(senders(&from.0))
            .filter(|(at, _)| *at != from)
            .any(|(_, held)| held.current == *key || held.previous.as_ref() == Some(key))
    }

    /// The keys held from `sender` for `group`: the current one, then the
    /// previous one.
    pub fn keys(&self, sender: &IdentityHash, group: &GroupId) -> impl Iterator<Item = &GroupKey> {
        let held = self.held.get(&(*group, *sender));
        let current = held.map(|held| &held.current);
        let previous = held.and_then(|held| held.previous.as_ref());
        current.into_iter().chain(previous)
    }

    /// Every key held for `group`, from every sender: what a member tries on
    /// a group packet, at most two per other member.
    pub fn keys_for_group(&self, group: &GroupId) -> impl Iterator<Item = &GroupKey> {
        self.held
            .range(senders(group))
            .flat_map(|(_, held)| core::iter::once(&held.current).chain(held.previous.as_ref()))
    }

    /// Opens a group packet's `token` for `group` with the keys held for it,
    /// each sender's current key then its previous one, and takes its
    /// counter into that key's replay window (ADR 0016 decision 3). The
    /// sender and the contents; `None` if no key opens it, its contents
    /// don't parse, or its counter was seen or is below the window. At most
    /// two MAC checks for each sender held for the group, 64 at most, and
    /// each only once `admit` allows it, as the inbound budget does.
    pub fn open(
        &mut self,
        group: &GroupId,
        token: &[u8],
        mut admit: impl FnMut() -> bool,
    ) -> Option<(IdentityHash, GroupContents)> {
        for ((_, sender), held) in self.held.range_mut(senders(group)) {
            let keys = [Some(&held.current), held.previous.as_ref()];
            for (key, window) in keys.into_iter().zip(held.windows.iter_mut()) {
                let Some(key) = key else {
                    continue;
                };
                if !admit() {
                    return None;
                }
                let Some(plaintext) = unseal(key, token) else {
                    continue;
                };
                let contents = GroupContents::parse(&plaintext).ok()?;
                return window.take(contents.counter).then_some((*sender, contents));
            }
        }
        None
    }

    /// Forgets every key held for `group`.
    pub fn forget_group(&mut self, group: &GroupId) {
        self.held.retain(|(held_for, _), _| held_for != group);
    }

    /// Sender and group pairs held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.held.len()
    }

    /// Whether no key is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

/// Every sender's place for `group` in the held keys.
fn senders(group: &GroupId) -> RangeInclusive<(GroupId, IdentityHash)> {
    let from = (*group, IdentityHash::from_bytes([0; 16]));
    let to = (*group, IdentityHash::from_bytes([0xff; 16]));
    from..=to
}
