//! Groups (spec §12, ADR 0011, D76): defined by their members'
//! destinations, at most [`GROUPS_MAX`] a node and [`GROUP_MEMBERS_MAX`]
//! distinct members each. Each send to a group starts one member later than
//! the last, so when a queue fills it isn't always the same members that
//! miss out.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ami_crypto::sha256_parts;
use ami_types::limits::{GROUP_MEMBERS_MAX, GROUPS_MAX};
use ami_types::{Destination, GroupError, GroupId, TRUNCATED_HASH_LEN};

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

/// One group: its members in order, and where the next send starts.
struct Group {
    members: Vec<Destination>,
    next: usize,
}

/// The groups a node holds.
pub struct Groups(Mutex<BTreeMap<GroupId, Group>>);

impl core::fmt::Debug for Groups {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Groups")
            .field("held", &self.lock().len())
            .finish()
    }
}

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
            groups.insert(id, Group { members, next: 0 });
        }
        Ok(id)
    }

    /// Stops holding `group`, for every caller. An unknown id does nothing.
    pub fn forget(&self, group: &GroupId) {
        self.lock().remove(group);
    }

    /// `group`'s members in the order this send tries them, starting one
    /// later than the last send did, or `None` if it isn't held.
    pub fn next_order(&self, group: &GroupId) -> Option<Vec<Destination>> {
        let mut groups = self.lock();
        let held = groups.get_mut(group)?;
        let count = held.members.len();
        let start = held.next.checked_rem(count).unwrap_or(0);
        held.next = start.saturating_add(1).checked_rem(count).unwrap_or(0);
        let (head, tail) = held.members.split_at(start);
        Some(tail.iter().chain(head).copied().collect())
    }
}
