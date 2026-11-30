//! An acceptor's connection slots: at most a total, at most a number from
//! any one address, and at most a number from any one IPv6 site (ADR 0017
//! decision 1, D119). An IPv6 address counts by its /64 block, which one
//! host usually holds whole, and its site is its /48. An IPv4-mapped IPv6
//! address counts as its IPv4 address. Reserving checks and counts in one
//! step, so concurrent accepts can't pass a limit.
//!
//! A full acceptor makes room by closing the newest connection of its most
//! crowded network group, an IPv4 /16 or IPv6 /32, when the newcomer's group,
//! with it, would hold fewer than that group holds now (ADR 0017 decision 2, D122). It doesn't look
//! at what connections send, which junk can fake.
//!
//! Of the total, a number of slots may be kept for listed peers (ADR 0017
//! decision 3). Others never use them, and a listed peer's connection is
//! never evicted. A listed newcomer evicts others as a newcomer from a
//! group of its own would, counting only others' connections.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::task::AbortHandle;

use super::PeerList;

#[derive(Debug)]
pub(super) struct Slots {
    counts: Arc<Mutex<Counts>>,
    max_total: usize,
    max_per_address: usize,
    max_per_site: usize,
    kept: usize,
    peers: Arc<PeerList>,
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

    /// The network group holding the block.
    fn group(self) -> Group {
        match self {
            Self::V4(address) => Group::V4(u16::try_from(address >> 16).unwrap_or(u16::MAX)),
            Self::V6(prefix) => Group::V6(u32::try_from(prefix >> 32).unwrap_or(u32::MAX)),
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

/// An IPv4 /16 or an IPv6 /32.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    V4(u16),
    V6(u32),
}

/// Connections held: in all, from listed peers, by address block, by site,
/// and each one by the order it came in. Each map holds at most one entry
/// per connection held, so all are bounded by the total.
#[derive(Debug, Default)]
struct Counts {
    total: usize,
    listed: usize,
    by_address: BTreeMap<Block, usize>,
    by_site: BTreeMap<u64, usize>,
    held: BTreeMap<u64, Held>,
    next: u64,
}

/// One connection held: where it comes from, and whether that is listed.
#[derive(Debug)]
struct Held {
    block: Block,
    listed: bool,
    closer: Arc<Closer>,
}

/// One connection's slot, given back when dropped unless it was evicted.
#[derive(Debug)]
pub(super) struct Slot {
    counts: Arc<Mutex<Counts>>,
    id: u64,
    closer: Arc<Closer>,
}

/// Stops a connection's tasks when it is evicted, even if they are handed
/// over only after.
#[derive(Debug, Default)]
pub(super) struct Closer(Mutex<(bool, Vec<AbortHandle>)>);

impl Slots {
    pub(super) fn new(max_total: usize, max_per_address: usize, max_per_site: usize) -> Self {
        Self {
            counts: Arc::new(Mutex::new(Counts::default())),
            max_total,
            max_per_address,
            max_per_site,
            kept: 0,
            peers: Arc::default(),
        }
    }

    /// The same slots with `kept` of the total, or all of it if more, only
    /// for connections from `peers`.
    pub(super) fn keeping(self, kept: usize, peers: Arc<PeerList>) -> Self {
        Self {
            kept,
            peers,
            ..self
        }
    }

    /// A slot for a connection from `address`, if every limit allows one,
    /// evicting another connection when only the total, or for an unlisted
    /// peer the slots not kept, are full.
    pub(super) fn reserve(&self, address: IpAddr) -> Option<Slot> {
        let block = Block::of(address);
        let listed = self.peers.contains(address);
        let mut counts = lock(&self.counts);
        let from_address = count(&counts.by_address, &block);
        let from_site = block.site().map_or(0, |site| count(&counts.by_site, &site));
        if from_address >= self.max_per_address || from_site >= self.max_per_site {
            return None;
        }
        // Another group's connection, so the newcomer's counts are as read.
        let others = counts.total.saturating_sub(counts.listed);
        let shared = self.max_total.saturating_sub(self.kept);
        let evicted = if counts.total >= self.max_total || (!listed && others >= shared) {
            Some(counts.evict_for((!listed).then_some(block.group()))?)
        } else {
            None
        };
        let id = counts.next;
        counts.next = id.saturating_add(1);
        let closer = Arc::new(Closer::default());
        let held = Held {
            block,
            listed,
            closer: Arc::clone(&closer),
        };
        counts.held.insert(id, held);
        counts.total = counts.total.saturating_add(1);
        counts.listed = counts.listed.saturating_add(usize::from(listed));
        counts
            .by_address
            .insert(block, from_address.saturating_add(1));
        if let Some(site) = block.site() {
            counts.by_site.insert(site, from_site.saturating_add(1));
        }
        drop(counts);
        // Outside the lock: the evicted tasks give nothing back when stopped.
        if let Some(evicted) = evicted {
            evicted.close();
        }
        Some(Slot {
            counts: Arc::clone(&self.counts),
            id,
            closer,
        })
    }
}

impl Counts {
    /// Forgets the newest connection of the most crowded group, if the
    /// newcomer's `group`, with it, would hold fewer than it holds now, and
    /// returns its closer. Listed peers' connections aren't counted or
    /// evicted, and a listed newcomer, with no `group`, counts as one alone.
    fn evict_for(&mut self, group: Option<Group>) -> Option<Arc<Closer>> {
        let mut sizes = BTreeMap::new();
        for held in self.held.values().filter(|held| !held.listed) {
            let size: &mut usize = sizes.entry(held.block.group()).or_default();
            *size = size.saturating_add(1);
        }
        let most = sizes.values().copied().max()?;
        if group
            .map_or(0, |group| count(&sizes, &group))
            .saturating_add(1)
            >= most
        {
            return None;
        }
        let (&id, _) = (self.held.iter().rev())
            .find(|(_, held)| !held.listed && count(&sizes, &held.block.group()) == most)?;
        let held = self.held.remove(&id)?;
        self.forget(&held);
        Some(held.closer)
    }

    fn forget(&mut self, held: &Held) {
        self.total = self.total.saturating_sub(1);
        self.listed = self.listed.saturating_sub(usize::from(held.listed));
        give_back(&mut self.by_address, held.block);
        if let Some(site) = held.block.site() {
            give_back(&mut self.by_site, site);
        }
    }
}

impl Slot {
    /// What stops this connection's tasks if it is evicted.
    pub(super) fn closer(&self) -> Arc<Closer> {
        Arc::clone(&self.closer)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = lock(&self.counts);
        if let Some(held) = counts.held.remove(&self.id) {
            counts.forget(&held);
        }
    }
}

impl Closer {
    /// Stops `tasks` when the connection is evicted, or now if it was.
    pub(super) fn hold(&self, tasks: [AbortHandle; 2]) {
        let mut state = lock(&self.0);
        if state.0 {
            tasks.iter().for_each(AbortHandle::abort);
        } else {
            state.1.extend(tasks);
        }
    }

    fn close(&self) {
        let mut state = lock(&self.0);
        state.0 = true;
        state.1.drain(..).for_each(|task| task.abort());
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

/// The state, even if a thread panicked while holding it: it is only
/// numbers and handles, so it stays usable.
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
