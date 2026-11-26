//! An acceptor's connection slots: at most a total, and at most a number
//! from any one address. Reserving checks and counts in one step, so
//! concurrent accepts can't pass a limit.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Debug)]
pub(super) struct Slots {
    counts: Arc<Mutex<Counts>>,
    max_total: usize,
    max_per_address: usize,
}

/// Connections held, in all and by address. The map holds at most one entry
/// per connection held, so it is bounded by the total.
#[derive(Debug, Default)]
struct Counts {
    total: usize,
    by_address: BTreeMap<IpAddr, usize>,
}

/// One connection's slot, given back when dropped.
#[derive(Debug)]
pub(super) struct Slot {
    counts: Arc<Mutex<Counts>>,
    address: IpAddr,
}

impl Slots {
    pub(super) fn new(max_total: usize, max_per_address: usize) -> Self {
        Self {
            counts: Arc::new(Mutex::new(Counts::default())),
            max_total,
            max_per_address,
        }
    }

    /// A slot for a connection from `address`, if both limits allow one.
    pub(super) fn reserve(&self, address: IpAddr) -> Option<Slot> {
        let mut counts = lock(&self.counts);
        let from_address = counts.by_address.get(&address).copied().unwrap_or(0);
        if counts.total >= self.max_total || from_address >= self.max_per_address {
            return None;
        }
        counts.total = counts.total.saturating_add(1);
        counts
            .by_address
            .insert(address, from_address.saturating_add(1));
        Some(Slot {
            counts: Arc::clone(&self.counts),
            address,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = lock(&self.counts);
        counts.total = counts.total.saturating_sub(1);
        let left = counts
            .by_address
            .get(&self.address)
            .copied()
            .unwrap_or(0)
            .saturating_sub(1);
        if left == 0 {
            counts.by_address.remove(&self.address);
        } else {
            counts.by_address.insert(self.address, left);
        }
    }
}

/// The counts, even if a thread panicked while holding them: they are only
/// numbers, so they stay usable.
fn lock(counts: &Mutex<Counts>) -> MutexGuard<'_, Counts> {
    counts.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::Slots;

    const A: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
    const B: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));

    #[test]
    fn res_1_slots_stay_within_both_limits_and_come_back() {
        let slots = Slots::new(3, 2);
        let a1 = slots.reserve(A).unwrap();
        let a2 = slots.reserve(A).unwrap();
        assert!(slots.reserve(A).is_none());
        let b1 = slots.reserve(B).unwrap();
        assert!(slots.reserve(B).is_none());
        drop(a1);
        assert!(slots.reserve(B).is_some());
        drop((a2, b1));
        assert_eq!(super::lock(&slots.counts).total, 0);
        assert!(super::lock(&slots.counts).by_address.is_empty());
    }
}
