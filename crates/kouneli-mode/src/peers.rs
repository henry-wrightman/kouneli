//! What each peer offers, from its newest announce (spec §11, ADR 0013):
//! per identity, since a node's emission times increase per identity.

use std::collections::BTreeMap;

use kouneli_types::IdentityHash;

use crate::Capabilities;

/// Peers remembered at most: one per destination a node remembers keys for
/// (16,384), since each announce names one identity.
pub const PEERS_MAX: usize = 16_384;

#[derive(Debug)]
struct Entry {
    emission: u64,
    offered: Capabilities,
    /// When it was last updated, in the table's own count.
    heard: u64,
}

/// What each peer offers, bounded, forgetting the least recently heard
/// first.
#[derive(Debug)]
pub struct Peers {
    entries: BTreeMap<IdentityHash, Entry>,
    /// Identities by when they were last heard, oldest first.
    order: BTreeMap<u64, IdentityHash>,
    next: u64,
    max: usize,
}

impl Default for Peers {
    fn default() -> Self {
        Self::new()
    }
}

impl Peers {
    /// An empty table of at most [`PEERS_MAX`] peers.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_max(PEERS_MAX)
    }

    /// An empty table of at most `max` peers.
    #[must_use]
    pub const fn with_max(max: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
            next: 0,
            max,
        }
    }

    /// Records that `identity`'s announce made at `emission` offers
    /// `offered`. A later announce replaces what an earlier one said, and
    /// on a tie the one heard last counts; an earlier one changes nothing,
    /// so a replay can't roll capabilities back.
    pub fn observe(&mut self, identity: IdentityHash, emission: u64, offered: Capabilities) {
        if let Some(entry) = self.entries.get(&identity)
            && emission < entry.emission
        {
            return;
        }
        let heard = self.next;
        self.next = self.next.saturating_add(1);
        if let Some(old) = self.entries.remove(&identity) {
            self.order.remove(&old.heard);
        } else if self.entries.len() >= self.max {
            self.forget_oldest();
        }
        if self.max == 0 {
            return;
        }
        self.order.insert(heard, identity);
        let entry = Entry {
            emission,
            offered,
            heard,
        };
        self.entries.insert(identity, entry);
    }

    /// What `identity` offers: none if it was never heard, or forgotten.
    #[must_use]
    pub fn get(&self, identity: &IdentityHash) -> Capabilities {
        self.entries
            .get(identity)
            .map_or(Capabilities::NONE, |entry| entry.offered)
    }

    /// The emission time of `identity`'s newest announce heard, if it is
    /// remembered.
    #[must_use]
    pub fn emission(&self, identity: &IdentityHash) -> Option<u64> {
        self.entries.get(identity).map(|entry| entry.emission)
    }

    /// Peers remembered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no peer is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The most peers remembered.
    #[must_use]
    pub const fn max(&self) -> usize {
        self.max
    }

    fn forget_oldest(&mut self) {
        if let Some((_, identity)) = self.order.pop_first() {
            self.entries.remove(&identity);
        }
    }
}
