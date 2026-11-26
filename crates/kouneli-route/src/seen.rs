//! Announces already processed, by destination and random hash, so copies of
//! one announce arriving along other paths are recognised. Bounded, forgetting
//! the oldest first.

use std::collections::{BTreeSet, VecDeque};

use kouneli_types::Destination;
use kouneli_wire::RANDOM_HASH_LEN;

type Key = (Destination, [u8; RANDOM_HASH_LEN]);

#[derive(Debug)]
pub(crate) struct SeenAnnounces {
    order: VecDeque<Key>,
    keys: BTreeSet<Key>,
    max: usize,
}

impl SeenAnnounces {
    pub(crate) const fn new(max: usize) -> Self {
        Self {
            order: VecDeque::new(),
            keys: BTreeSet::new(),
            max,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.keys.len()
    }

    pub(crate) fn contains(&self, key: &Key) -> bool {
        self.keys.contains(key)
    }

    /// Records `key`, forgetting the oldest when full.
    pub(crate) fn insert(&mut self, key: Key) {
        if self.keys.contains(&key) {
            return;
        }
        if self.keys.len() >= self.max
            && let Some(oldest) = self.order.pop_front()
        {
            self.keys.remove(&oldest);
        }
        self.order.push_back(key);
        self.keys.insert(key);
    }
}
