//! Duplicate suppression for packets other than announces (decision register
//! D8, D30): the hashes of the most recent packets, the oldest forgotten
//! first.

use std::collections::{HashSet, VecDeque};

use kouneli_crypto::SHA256_LEN;

#[derive(Debug)]
pub struct SeenPackets {
    max: usize,
    hashes: HashSet<[u8; SHA256_LEN]>,
    order: VecDeque<[u8; SHA256_LEN]>,
}

impl SeenPackets {
    pub fn new(max: usize) -> Self {
        Self {
            max,
            hashes: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    /// Records `hash`. Returns false if it was already there: a duplicate.
    pub fn insert(&mut self, hash: [u8; SHA256_LEN]) -> bool {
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

    pub fn contains(&self, hash: &[u8; SHA256_LEN]) -> bool {
        self.hashes.contains(hash)
    }

    /// Hashes held.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether no hash is held.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::SeenPackets;

    #[test]
    fn res_1_the_oldest_hash_is_forgotten_past_the_limit() {
        let mut seen = SeenPackets::new(2);
        assert!(seen.is_empty());
        assert!(seen.insert([1; 32]));
        assert!(!seen.is_empty());
        assert!(seen.insert([2; 32]));
        assert_eq!(seen.len(), 2);
        assert!(!seen.insert([2; 32]));
        assert!(seen.insert([3; 32]));
        assert_eq!(seen.len(), 2);
        assert!(!seen.contains(&[1; 32]));
        assert!(seen.contains(&[2; 32]) && seen.contains(&[3; 32]));
        assert!(!SeenPackets::new(0).insert([1; 32]));
    }
}
