//! A bounded map that forgets the least recently used entry when full.

use std::collections::{BTreeMap, BTreeSet};

use crate::Millis;

#[derive(Debug)]
pub(crate) struct LruMap<K, V> {
    entries: BTreeMap<K, (V, Millis)>,
    order: BTreeSet<(Millis, K)>,
    max: usize,
}

impl<K: Ord + Copy, V> LruMap<K, V> {
    pub(crate) const fn new(max: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            order: BTreeSet::new(),
            max,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(value, _)| value)
    }

    /// Sets `key` to `value`, used at `now`. A new key evicts the least
    /// recently used one when the map is full.
    pub(crate) fn insert(&mut self, key: K, value: V, now: Millis) {
        if let Some((_, used)) = self.entries.remove(&key) {
            self.order.remove(&(used, key));
        } else if self.entries.len() >= self.max
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.entries.remove(&oldest);
        }
        self.order.insert((now, key));
        self.entries.insert(key, (value, now));
    }

    /// The value for `key`, marked as used at `now`.
    pub(crate) fn get_mut(&mut self, key: K, now: Millis) -> Option<&mut V> {
        let (value, used) = self.entries.get_mut(&key)?;
        self.order.remove(&(*used, key));
        *used = now;
        self.order.insert((now, key));
        Some(value)
    }
}
