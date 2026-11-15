//! The links a transport node carries for others (spec §8, decision register
//! D42): for each link whose request it passed on, the interface back toward
//! the initiator, the interface on toward the destination, and whether the
//! destination's proof has verified. Bounded per interface and in all;
//! unproven links last the handshake's timeout, proven ones until they go
//! quiet.

use std::collections::BTreeMap;

use ami_link::{HANDSHAKE_TIMEOUT_US, STALE_US};
use ami_route::Millis;
use ami_types::{Destination, InterfaceId};

/// Links a relay carries at once (*provisional*).
pub const RELAY_LINKS_MAX: usize = 1_024;

/// Links whose requests arrived on one interface (*provisional*), so one
/// neighbour can't fill the table.
pub const RELAY_LINKS_PER_INTERFACE: usize = 256;

const UNPROVEN_FOR: Millis = Millis(HANDSHAKE_TIMEOUT_US / 1_000);
const QUIET_FOR: Millis = Millis(STALE_US / 1_000);

#[derive(Debug)]
struct Entry {
    initiator_side: InterfaceId,
    destination_side: InterfaceId,
    destination: Destination,
    proven: bool,
    expires: Millis,
}

/// Where a packet on a relayed link goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// On, through this interface.
    To(InterfaceId),
    /// Back toward the initiator, but only if it is the proof from
    /// `destination`, which must verify first.
    ProofTo(InterfaceId, Destination),
}

/// Keyed by the link's own destination, which its packets carry.
#[derive(Debug, Default)]
pub(crate) struct RelayLinks {
    entries: BTreeMap<Destination, Entry>,
}

impl RelayLinks {
    /// Whether a request arriving on `interface` at `now` has room.
    pub(crate) fn has_room(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.expire(now);
        let from_interface = self
            .entries
            .values()
            .filter(|entry| entry.initiator_side == interface)
            .count();
        self.entries.len() < RELAY_LINKS_MAX && from_interface < RELAY_LINKS_PER_INTERFACE
    }

    /// Records a link whose request this node passed on. An existing entry
    /// for the same link is kept, so a replayed request can't move it.
    pub(crate) fn add(
        &mut self,
        link: Destination,
        initiator_side: InterfaceId,
        destination_side: InterfaceId,
        destination: Destination,
        now: Millis,
    ) {
        self.entries.entry(link).or_insert(Entry {
            initiator_side,
            destination_side,
            destination,
            proven: false,
            expires: now.saturating_add(UNPROVEN_FOR),
        });
    }

    /// Where a packet for `link` arriving on `arrival` at `now` goes. Before
    /// the proof only the proof passes, back from the destination's side.
    pub(crate) fn step(
        &self,
        link: &Destination,
        arrival: InterfaceId,
        now: Millis,
    ) -> Option<Step> {
        let entry = self.entries.get(link).filter(|entry| entry.expires > now)?;
        if arrival == entry.destination_side {
            return Some(if entry.proven {
                Step::To(entry.initiator_side)
            } else {
                Step::ProofTo(entry.initiator_side, entry.destination)
            });
        }
        (arrival == entry.initiator_side && entry.proven)
            .then_some(Step::To(entry.destination_side))
    }

    /// Marks `link` proven, or keeps a proven link alive: it now lasts until
    /// it has been quiet for as long as its ends allow.
    pub(crate) fn used(&mut self, link: &Destination, now: Millis) {
        if let Some(entry) = self.entries.get_mut(link) {
            entry.proven = true;
            entry.expires = now.saturating_add(QUIET_FOR);
        }
    }

    /// Forgets links that have expired by `now`.
    pub(crate) fn expire(&mut self, now: Millis) {
        self.entries.retain(|_, entry| entry.expires > now);
    }

    /// Forgets every link across `interface`, which has closed.
    pub(crate) fn close_interface(&mut self, interface: InterfaceId) {
        self.entries.retain(|_, entry| {
            entry.initiator_side != interface && entry.destination_side != interface
        });
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}
