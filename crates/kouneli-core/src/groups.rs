//! Groups (spec §12, ADR 0011, D76): defined by their members'
//! destinations, at most [`GROUPS_MAX`] a node and [`GROUP_MEMBERS_MAX`]
//! distinct members each. Each send to a group starts one member later than
//! the last among those it sends to, so when a queue fills it isn't always
//! the same members that miss out.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use kouneli_crypto::sha256_parts;
use kouneli_types::limits::{GROUP_MEMBERS_MAX, GROUPS_MAX};
use kouneli_types::{Destination, GroupError, GroupId, TRUNCATED_HASH_LEN};

/// What a group's id hashes before its members, so it can't be mistaken
/// for any other hash.
const DOMAIN: &[u8] = b"ami.group";

/// The id every node gives the group with these members: the first 16 bytes
/// of SHA-256 over `ami.group`, then each distinct member's destination in
/// ascending byte order. Order and repeats don't change it.
#[must_use]
pub fn group_id(members: &[Destination]) -> GroupId {
    id_of(&distinct(members))
}

fn distinct(members: &[Destination]) -> Vec<Destination> {
    let mut sorted = members.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}

fn id_of(sorted: &[Destination]) -> GroupId {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(sorted.len().saturating_add(1));
    parts.push(DOMAIN);
    parts.extend(sorted.iter().map(|member| member.as_bytes().as_slice()));
    let hash = sha256_parts(&parts);
    let mut id = [0_u8; TRUNCATED_HASH_LEN];
    if let Some(head) = hash.first_chunk::<TRUNCATED_HASH_LEN>() {
        id = *head;
    }
    GroupId::from_bytes(id)
}

/// One group: its members in order, and how many sends have gone out to it.
#[derive(Debug)]
struct Group {
    members: Vec<Destination>,
    turns: usize,
}

/// The groups a node holds.
#[derive(Debug)]
pub struct Groups(Mutex<BTreeMap<GroupId, Group>>);

impl Groups {
    /// No groups yet.
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<GroupId, Group>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds the group with `members`, and returns its id. A group already
    /// held is returned as it is.
    pub fn define(&self, members: &[Destination]) -> Result<GroupId, GroupError> {
        let members = distinct(members);
        if members.is_empty() {
            return Err(GroupError::Empty);
        }
        if members.len() > GROUP_MEMBERS_MAX {
            return Err(GroupError::TooManyMembers {
                max: GROUP_MEMBERS_MAX,
            });
        }
        let id = id_of(&members);
        let mut groups = self.lock();
        if !groups.contains_key(&id) {
            if groups.len() >= GROUPS_MAX {
                return Err(GroupError::TooManyGroups { max: GROUPS_MAX });
            }
            groups.insert(id, Group { members, turns: 0 });
        }
        Ok(id)
    }

    /// Stops holding `group`, for every caller. An unknown id does nothing.
    pub fn forget(&self, group: &GroupId) {
        self.lock().remove(group);
    }

    /// `group`'s members, or `None` if it isn't held.
    pub fn members(&self, group: &GroupId) -> Option<Vec<Destination>> {
        self.lock().get(group).map(|held| held.members.clone())
    }

    /// Counts a send to `group`, and returns how many went before it, so
    /// each send starts one member later. Zero for a group no longer held.
    pub fn next_turn(&self, group: &GroupId) -> usize {
        self.lock().get_mut(group).map_or(0, |held| {
            let turn = held.turns;
            held.turns = turn.wrapping_add(1);
            turn
        })
    }
}

/// `members` starting at the `turn`th, wrapping round.
pub fn rotated(members: &[Destination], turn: usize) -> Vec<Destination> {
    let start = turn.checked_rem(members.len()).unwrap_or(0);
    let (head, tail) = members.split_at(start);
    tail.iter().chain(head).copied().collect()
}
