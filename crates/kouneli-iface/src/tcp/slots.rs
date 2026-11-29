//! An acceptor's connection slots: at most a total, at most a number from
//! any one address, and at most a number from any one IPv6 site (ADR 0017
//! decision 1, D119). An IPv6 address counts by its /64 block, which one
//! host usually holds whole, and its site is its /48. An IPv4-mapped IPv6
//! address counts as its IPv4 address. Reserving checks and counts in one
//! step, so concurrent accepts can't pass a limit.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Debug)]
pub(super) struct Slots {
    counts: Arc<Mutex<Counts>>,
    max_total: usize,
    max_per_address: usize,
    max_per_site: usize,
}

/// Where a connection comes from, as the limits count it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Block {
    V4(u32),
    /// The address's first 64 bits.
    V6(u64),
}

impl Block {
    fn of(address: IpAddr) -> Self {
        match address.to_canonical() {
            IpAddr::V4(v4) => Self::V4(u32::from(v4)),
            // The top 64 bits always fit.
            IpAddr::V6(v6) => Self::V6(u64::try_from(u128::from(v6) >> 64).unwrap_or(u64::MAX)),
        }
    }

    /// The IPv6 /48 holding the block. IPv4 addresses have none.
    fn site(self) -> Option<u64> {
        match self {
            Self::V4(_) => None,
            Self::V6(prefix) => Some(prefix >> 16),
        }
    }
}

/// Connections held, in all, by address block and by site. Each map holds
/// at most one entry per connection held, so both are bounded by the total.
#[derive(Debug, Default)]
struct Counts {
    total: usize,
    by_address: BTreeMap<Block, usize>,
    by_site: BTreeMap<u64, usize>,
}

/// One connection's slot, given back when dropped.
#[derive(Debug)]
pub(super) struct Slot {
    counts: Arc<Mutex<Counts>>,
    block: Block,
}

impl Slots {
    pub(super) fn new(max_total: usize, max_per_address: usize, max_per_site: usize) -> Self {
        Self {
            counts: Arc::new(Mutex::new(Counts::default())),
            max_total,
            max_per_address,
            max_per_site,
        }
    }

    /// A slot for a connection from `address`, if every limit allows one.
    pub(super) fn reserve(&self, address: IpAddr) -> Option<Slot> {
        let block = Block::of(address);
        let mut counts = lock(&self.counts);
        let from_address = count(&counts.by_address, &block);
        let from_site = block.site().map_or(0, |site| count(&counts.by_site, &site));
        if counts.total >= self.max_total
            || from_address >= self.max_per_address
            || from_site >= self.max_per_site
        {
            return None;
        }
        counts.total = counts.total.saturating_add(1);
        counts
            .by_address
            .insert(block, from_address.saturating_add(1));
        if let Some(site) = block.site() {
            counts.by_site.insert(site, from_site.saturating_add(1));
        }
        Some(Slot {
            counts: Arc::clone(&self.counts),
            block,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = lock(&self.counts);
        counts.total = counts.total.saturating_sub(1);
        give_back(&mut counts.by_address, self.block);
        if let Some(site) = self.block.site() {
            give_back(&mut counts.by_site, site);
        }
    }
}

fn count<K: Ord>(map: &BTreeMap<K, usize>, key: &K) -> usize {
    map.get(key).copied().unwrap_or(0)
}

/// Takes one from `key`'s count, forgetting the key at zero.
fn give_back<K: Ord>(map: &mut BTreeMap<K, usize>, key: K) {
    let left = count(map, &key).saturating_sub(1);
    if left == 0 {
        map.remove(&key);
    } else {
        map.insert(key, left);
    }
}

/// The counts, even if a thread panicked while holding them: they are only
/// numbers, so they stay usable.
fn lock(counts: &Mutex<Counts>) -> MutexGuard<'_, Counts> {
    counts.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::Slots;

    const A: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
    const B: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));

    /// An address in the IPv6 block `2001:db8:<site>:<subnet>::/64`.
    fn v6(site: u16, subnet: u16, host: u16) -> IpAddr {
        IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, site, subnet, 0, 0, 0, host))
    }

    #[test]
    fn res_1_slots_stay_within_both_limits_and_come_back() {
        let slots = Slots::new(3, 2, 8);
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

    #[test]
    fn an_ipv6_slash_64_counts_as_one_address() {
        let slots = Slots::new(16, 2, 8);
        let held = [slots.reserve(v6(1, 1, 1)), slots.reserve(v6(1, 1, 2))];
        assert!(held.iter().all(Option::is_some));
        assert!(slots.reserve(v6(1, 1, 3)).is_none(), "the same /64");
        assert!(slots.reserve(v6(1, 2, 1)).is_some(), "the next /64");
    }

    #[test]
    fn an_ipv6_slash_48_holds_at_most_its_share() {
        let slots = Slots::new(16, 2, 3);
        let held: Vec<_> = (1..=3).map(|n| slots.reserve(v6(1, n, 1))).collect();
        assert!(held.iter().all(Option::is_some));
        assert!(slots.reserve(v6(1, 4, 1)).is_none(), "the same /48");
        assert!(slots.reserve(v6(2, 1, 1)).is_some(), "another /48");
        drop(held);
        assert!(slots.reserve(v6(1, 4, 1)).is_some(), "given back");
    }

    /// Whether `a` and `b` share a block: with room for one connection from
    /// each block or site, `b` is refused while `a` holds its slot.
    fn shared(a: &str, b: &str, per_address: usize, per_site: usize) -> bool {
        let slots = Slots::new(16, per_address, per_site);
        let held = slots.reserve(a.parse().unwrap());
        assert!(held.is_some());
        slots.reserve(b.parse().unwrap()).is_none()
    }

    #[test]
    fn blocks_are_exactly_a_slash_64_and_sites_a_slash_48() {
        // Bits just inside and just outside each prefix.
        assert!(shared("2001:db8:1:1::1", "2001:db8:1:1:8000::", 1, 8));
        assert!(!shared(
            "2001:db8:1:0:ffff:ffff:ffff:ffff",
            "2001:db8:1:1::",
            1,
            8
        ));
        assert!(shared("2001:db8:1::", "2001:db8:1:ffff::", 8, 1));
        assert!(!shared("2001:db8:0:ffff::", "2001:db8:1::", 8, 1));
    }

    #[test]
    fn an_ipv4_mapped_address_counts_as_its_ipv4_address() {
        let slots = Slots::new(16, 1, 1);
        let mapped = |last| IpAddr::V6(Ipv4Addr::new(10, 0, 0, last).to_ipv6_mapped());
        let held = slots.reserve(mapped(1));
        assert!(held.is_some());
        assert!(slots.reserve(A).is_none(), "the same address");
        assert!(slots.reserve(mapped(2)).is_some(), "not one IPv6 block");
    }

    #[test]
    fn ipv4_addresses_have_no_site_limit() {
        let slots = Slots::new(16, 1, 1);
        let held = [slots.reserve(A), slots.reserve(B)];
        assert!(held.iter().all(Option::is_some), "not one /16 or /24");
    }

    #[test]
    fn every_count_comes_back() {
        let slots = Slots::new(16, 4, 8);
        let held: Vec<_> = [A, v6(1, 1, 1), v6(1, 2, 1), v6(1, 2, 2)]
            .into_iter()
            .map(|address| slots.reserve(address))
            .collect();
        assert!(held.iter().all(Option::is_some));
        drop(held);
        let counts = super::lock(&slots.counts);
        assert_eq!(counts.total, 0);
        assert!(counts.by_address.is_empty() && counts.by_site.is_empty());
    }
}
