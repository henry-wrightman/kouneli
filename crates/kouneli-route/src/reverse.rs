//! The reverse table (spec §10, decision register D48): for each single
//! packet a transport node forwarded that could be proven, its hash, the
//! identity of the destination that must sign the proof, and the interfaces
//! it came in and went out on, keyed by where its proof is addressed. A
//! proof that arrives where its packet went out goes back where it came in.
//! Bounded per arrival interface and in all; each entry lasts as long as
//! the sender waits.

use std::collections::{BTreeMap, BTreeSet};

use kouneli_types::{Destination, InterfaceId, TRUNCATED_HASH_LEN};
use kouneli_wire::IdentityPublic;

use crate::Millis;

/// Packets remembered at once (*provisional*).
pub const REVERSE_TABLE_MAX: usize = 4_096;

/// Packets remembered that arrived on one interface (*provisional*). A TCP
/// acceptor takes four connections from one address, each its own
/// interface, so one host can hold at most a quarter of the table.
pub const REVERSE_PER_INTERFACE: usize = 256;

/// How long a relay remembers a packet for its proof (*provisional*): at
/// least a sender's default proof wait of 10 seconds (D61). A sender set to
/// wait longer gets no relayed proof after this.
pub const REVERSE_WAIT: Millis = Millis(60_000);

/// The bytes of a packet hash.
const HASH_LEN: usize = 32;

/// Where a proof goes back to, and what it must prove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reverse {
    hash: [u8; HASH_LEN],
    signer: IdentityPublic,
    back: InterfaceId,
}

impl Reverse {
    /// The full hash of the packet forwarded.
    #[must_use]
    pub const fn hash(&self) -> [u8; HASH_LEN] {
        self.hash
    }

    /// The identity of the destination, which signs the proof.
    #[must_use]
    pub const fn signer(&self) -> IdentityPublic {
        self.signer
    }

    /// The interface the packet arrived on, where its proof goes back.
    #[must_use]
    pub const fn back(&self) -> InterfaceId {
        self.back
    }
}

#[derive(Debug)]
struct Entry {
    reverse: Reverse,
    out: InterfaceId,
    recorded: Millis,
}

/// Where a proof of the packet with `hash` is addressed.
fn proof_destination(hash: &[u8; HASH_LEN]) -> Destination {
    let mut bytes = [0; TRUNCATED_HASH_LEN];
    for (to, from) in bytes.iter_mut().zip(hash) {
        *to = *from;
    }
    Destination::from_bytes(bytes)
}

/// Single packets forwarded, so their proofs can go back (D48).
#[derive(Debug, Default)]
pub struct ReverseTable {
    entries: BTreeMap<Destination, Entry>,
    /// Every entry by when it was recorded, oldest first.
    order: BTreeSet<(Millis, Destination)>,
    /// The same, for each arrival interface.
    by_back: BTreeMap<InterfaceId, BTreeSet<(Millis, Destination)>>,
}

impl ReverseTable {
    /// Remembers a packet with `hash`, for a destination of identity
    /// `signer`, that arrived on `back` and was forwarded on `out` at `now`.
    /// Expired entries go first. A full share for `back` drops that
    /// interface's oldest. A full table drops the oldest of the largest
    /// share, and among equal shares the one whose oldest is newest: the
    /// fastest to churn, so an interface flooding its own share pays first.
    /// A packet already remembered stays as it is, so a replay can't move
    /// it.
    pub fn record(
        &mut self,
        hash: [u8; HASH_LEN],
        signer: IdentityPublic,
        back: InterfaceId,
        out: InterfaceId,
        now: Millis,
    ) {
        self.expire(now);
        let key = proof_destination(&hash);
        if self.entries.contains_key(&key) {
            return;
        }
        if self
            .by_back
            .get(&back)
            .is_some_and(|share| share.len() >= REVERSE_PER_INTERFACE)
        {
            self.evict_from(back);
        }
        if self.entries.len() >= REVERSE_TABLE_MAX
            && let Some(largest) = self.largest_share()
        {
            self.evict_from(largest);
        }
        let reverse = Reverse { hash, signer, back };
        let entry = Entry {
            reverse,
            out,
            recorded: now,
        };
        self.entries.insert(key, entry);
        self.order.insert((now, key));
        self.by_back.entry(back).or_default().insert((now, key));
    }

    /// The interface with the most entries; among equals, the one whose
    /// oldest entry is newest.
    fn largest_share(&self) -> Option<InterfaceId> {
        self.by_back
            .iter()
            .max_by_key(|(_, share)| (share.len(), share.first().map(|(at, _)| *at)))
            .map(|(interface, _)| *interface)
    }

    /// Drops the oldest entry that arrived on `back`. It is taken from the
    /// share first, so the share shrinks even if the other records lost it.
    fn evict_from(&mut self, back: InterfaceId) {
        let Some(share) = self.by_back.get_mut(&back) else {
            return;
        };
        let oldest = share.pop_first();
        if share.is_empty() {
            self.by_back.remove(&back);
        }
        if let Some(at) = oldest {
            self.order.remove(&at);
            self.entries.remove(&at.1);
        }
    }

    /// The packet a proof addressed to `destination` proves, if that proof
    /// arrived on `arrival`, where the packet went out, before `now` passed
    /// its wait.
    #[must_use]
    pub fn find(
        &self,
        destination: &Destination,
        arrival: InterfaceId,
        now: Millis,
    ) -> Option<Reverse> {
        self.entries
            .get(destination)
            .filter(|entry| entry.out == arrival && is_live(entry.recorded, now))
            .map(|entry| entry.reverse)
    }

    /// Forgets the packet whose proof is addressed to `destination`.
    pub fn remove(&mut self, destination: &Destination) {
        let Some(entry) = self.entries.remove(destination) else {
            return;
        };
        let at = (entry.recorded, *destination);
        self.order.remove(&at);
        let back = entry.reverse.back;
        if let Some(share) = self.by_back.get_mut(&back) {
            share.remove(&at);
            if share.is_empty() {
                self.by_back.remove(&back);
            }
        }
    }

    /// Forgets every packet that came in or went out on `interface`, which
    /// has closed.
    pub fn close_interface(&mut self, interface: InterfaceId) {
        let crossed: Vec<Destination> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.reverse.back == interface || entry.out == interface)
            .map(|(key, _)| *key)
            .collect();
        for key in crossed {
            self.remove(&key);
        }
    }

    /// Packets remembered, counting any that expired since the last record.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no packet is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops entries whose wait has passed by `now`, oldest first. Each is
    /// taken from the order first, so the loop always moves on.
    fn expire(&mut self, now: Millis) {
        while let Some(&(recorded, key)) = self.order.first() {
            if is_live(recorded, now) {
                return;
            }
            self.order.pop_first();
            self.remove(&key);
        }
    }
}

fn is_live(recorded: Millis, now: Millis) -> bool {
    now < recorded.saturating_add(REVERSE_WAIT)
}
