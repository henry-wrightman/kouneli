//! Duplicate suppression for packets other than announces (decision register
//! D8, D30): the hashes of the most recent packets, the oldest forgotten
//! first.

use std::collections::{HashSet, VecDeque};

use ami_crypto::SHA256_LEN;

#[derive(Debug)]
pub(crate) struct SeenPackets {
    max: usize,
    hashes: HashSet<[u8; SHA256_LEN]>,
    order: VecDeque<[u8; SHA256_LEN]>,
}

impl SeenPackets {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            hashes: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    /// Records `hash`. Returns false if it was already there: a duplicate.
    pub(crate) fn insert(&mut self, hash: [u8; SHA256_LEN]) -> bool {
        if self.max == 0 || !self.hashes.insert(hash) {
            return false;
        }
        self.order.push_back(hash);
        while self.order.len() > self.max {
            if let Some(oldest) = self.order.pop_front() {
                self.hashes.remove(&oldest);
            }
        }
        true
    }

    pub(crate) fn contains(&self, hash: &[u8; SHA256_LEN]) -> bool {
        self.hashes.contains(hash)
    }

    pub(crate) fn len(&self) -> usize {
        self.order.len()
    }
}
