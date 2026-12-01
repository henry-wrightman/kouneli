//! The path table: one path per destination, bounded, evicting the path that
//! expires first (and among those, the one with most hops).

use core::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::{RANDOM_HASH_LEN, TransportId, emission_time};

use crate::{AnnounceOutcome, Millis};

/// The best known way to reach a destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Path {
    pub(crate) hops: u8,
    pub(crate) next_hop: Option<TransportId>,
    pub(crate) interface: InterfaceId,
    pub(crate) expires: Millis,
    pub(crate) random_hash: [u8; RANDOM_HASH_LEN],
    /// Where its announce is still owed a relay (D135, D136).
    pub(crate) owed: Owed,
}

/// Where a path's announce is still owed a relay, because the copy that set
/// the path wasn't relayed there. The first broadcast copy of the same
/// announce to arrive while the path is live pays it (D135, D136).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Owed {
    /// Relayed wherever it goes, or never to be.
    #[default]
    Nothing,
    /// Relayed but for radios: a browser's announce (D135).
    Radios,
    /// Relayed nowhere: it came first as a path response, or at the hop
    /// limit (D136).
    Everywhere,
}

impl Path {
    /// Hops to the destination, as the announce reported them. Unsigned, so
    /// a relay can understate it (spec §8).
    #[must_use]
    pub const fn hops(&self) -> u8 {
        self.hops
    }

    /// The transport node to send through, or `None` to send directly on
    /// [`Path::interface`]. Unsigned: taken from the announce as received.
    #[must_use]
    pub const fn next_hop(&self) -> Option<TransportId> {
        self.next_hop
    }

    /// The interface the announce arrived on.
    #[must_use]
    pub const fn interface(&self) -> InterfaceId {
        self.interface
    }

    /// When the path stops being used unless a fresh announce renews it.
    #[must_use]
    pub const fn expires(&self) -> Millis {
        self.expires
    }

    /// The random hash of the announce this path came from.
    #[must_use]
    pub const fn random_hash(&self) -> [u8; RANDOM_HASH_LEN] {
        self.random_hash
    }
}

/// Eviction order: earliest expiry first, then most hops, then destination.
type EvictionKey = (Millis, Reverse<u8>, Destination);

fn eviction_key(destination: Destination, path: &Path) -> EvictionKey {
    (path.expires, Reverse(path.hops), destination)
}

/// The bounded path table.
#[derive(Debug)]
pub(crate) struct PathTable {
    paths: BTreeMap<Destination, Path>,
    order: BTreeSet<EvictionKey>,
    max: usize,
}

impl PathTable {
    pub(crate) const fn new(max: usize) -> Self {
        Self {
            paths: BTreeMap::new(),
            order: BTreeSet::new(),
            max,
        }
    }

    pub(crate) fn get(&self, destination: &Destination) -> Option<&Path> {
        self.paths.get(destination)
    }

    pub(crate) fn len(&self) -> usize {
        self.paths.len()
    }

    /// Sets the path for `destination`. A new destination evicts the first
    /// path in eviction order when the table is full.
    pub(crate) fn insert(&mut self, destination: Destination, path: Path) {
        if let Some(old) = self.paths.remove(&destination) {
            self.order.remove(&eviction_key(destination, &old));
        } else if self.paths.len() >= self.max {
            self.evict_first();
        }
        self.order.insert(eviction_key(destination, &path));
        self.paths.insert(destination, path);
    }

    /// Removes every path that has expired at `now`, returning how many.
    pub(crate) fn remove_expired(&mut self, now: Millis) -> usize {
        let mut removed = 0usize;
        while self
            .order
            .first()
            .is_some_and(|&(expires, _, _)| expires <= now)
        {
            if let Some((_, _, destination)) = self.order.pop_first() {
                self.paths.remove(&destination);
                removed = removed.saturating_add(1);
            }
        }
        removed
    }

    fn evict_first(&mut self) {
        if let Some((_, _, destination)) = self.order.pop_first() {
            self.paths.remove(&destination);
        }
    }
}

/// How the interface an announce arrived on ranks against the current
/// path's (D74): one that refuses encryption is worse than one that allows
/// it, whatever the hops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rank {
    Better,
    Same,
    Worse,
}

/// What an announce should do, given the current path for its destination
/// and how its interface ranks against the path's.
pub(crate) fn decide(
    current: Option<&Path>,
    seen: bool,
    random_hash: [u8; RANDOM_HASH_LEN],
    hops: u8,
    rank: Rank,
    now: Millis,
) -> AnnounceOutcome {
    let Some(current) = current else {
        // A replay never brings back a path that expired or was evicted.
        return if seen {
            AnnounceOutcome::Duplicate
        } else {
            AnnounceOutcome::New
        };
    };
    let live = current.expires > now;
    // A worse interface never takes or moves a live path (D74).
    let worse = live && rank == Rank::Worse;
    let better = rank == Rank::Better;
    // Only a copy of the current path's own announce may shorten it (D21).
    // Any other one already seen is a replay, whatever its hops (§8).
    if random_hash == current.random_hash {
        return if live && !worse && (hops < current.hops || better) {
            AnnounceOutcome::Shortened
        } else {
            AnnounceOutcome::Duplicate
        };
    }
    if seen {
        return AnnounceOutcome::Duplicate;
    }
    if emission_time(&random_hash) <= emission_time(&current.random_hash) {
        return AnnounceOutcome::Stale;
    }
    // A later announce takes the path whatever its hops, so a destination
    // that moved is followed; copies over fewer hops then shorten it (D83).
    if worse {
        AnnounceOutcome::Kept
    } else {
        AnnounceOutcome::Replaced
    }
}
