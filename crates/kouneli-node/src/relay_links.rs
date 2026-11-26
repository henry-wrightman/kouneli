//! The links a transport node carries for others (spec §8, decision register
//! D42): for each link whose request it passed on, the interface back toward
//! the initiator, the interface on toward the destination, and whether the
//! destination's proof has verified. Bounded per interface and in all;
//! unproven links last the handshake's timeout, proven ones until they go
//! quiet.

use std::collections::BTreeMap;

use kouneli_link::{HANDSHAKE_TIMEOUT_US, STALE_US};
use kouneli_route::Millis;
use kouneli_types::{Destination, InterfaceId};

/// Links a relay carries at once (*provisional*).
pub const RELAY_LINKS_MAX: usize = 1_024;

/// Links whose requests arrived on one interface (*provisional*). A TCP
/// acceptor takes four connections from one address, each its own
/// interface, so one host can hold at most a quarter of the table.
pub const RELAY_LINKS_PER_INTERFACE: usize = 64;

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

    /// Whether a request for `link` was already passed on and is still
    /// recorded. Its variants, with other signalling bytes (D50), share the
    /// link ID but not the packet hash.
    pub(crate) fn contains(&self, link: &Destination) -> bool {
        self.entries.contains_key(link)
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

#[cfg(test)]
mod tests {
    use kouneli_route::Millis;
    use kouneli_types::{Destination, InterfaceId};

    use super::{RELAY_LINKS_MAX, RELAY_LINKS_PER_INTERFACE, RelayLinks, Step, UNPROVEN_FOR};

    fn link(n: usize) -> Destination {
        let mut bytes = [0_u8; 16];
        bytes[..8].copy_from_slice(&n.to_le_bytes());
        Destination::from_bytes(bytes)
    }

    const DEST: Destination = Destination::from_bytes([9; 16]);
    const OUT: InterfaceId = InterfaceId::new(1_000);

    #[test]
    fn res_1_the_table_holds_at_most_its_total() {
        let mut table = RelayLinks::default();
        let interfaces = RELAY_LINKS_MAX / RELAY_LINKS_PER_INTERFACE;
        for n in 0..RELAY_LINKS_MAX {
            let from = InterfaceId::new(u32::try_from(n % interfaces).unwrap());
            assert!(table.has_room(from, Millis(0)), "link {n}");
            table.add(link(n), from, OUT, DEST, Millis(0));
        }
        let fresh = InterfaceId::new(u32::try_from(interfaces).unwrap());
        assert!(
            !table.has_room(fresh, Millis(0)),
            "full, even for a new interface"
        );
        assert_eq!(table.len(), RELAY_LINKS_MAX);
        assert!(table.has_room(fresh, UNPROVEN_FOR), "room once they expire");
    }

    #[test]
    fn a_second_request_for_a_link_keeps_the_first() {
        let mut table = RelayLinks::default();
        let (a, b) = (InterfaceId::new(1), InterfaceId::new(2));
        table.add(link(1), a, OUT, DEST, Millis(0));
        table.add(link(1), b, OUT, Destination::from_bytes([3; 16]), Millis(0));
        assert_eq!(
            table.step(&link(1), OUT, Millis(0)),
            Some(Step::ProofTo(a, DEST))
        );
        assert_eq!(table.step(&link(1), b, Millis(0)), None);
    }

    #[test]
    fn steps_follow_the_two_sides_and_the_proof() {
        let mut table = RelayLinks::default();
        let back = InterfaceId::new(1);
        table.add(link(1), back, OUT, DEST, Millis(0));
        assert_eq!(
            table.step(&link(1), back, Millis(0)),
            None,
            "not before the proof"
        );
        table.used(&link(1), Millis(5));
        assert_eq!(table.step(&link(1), back, Millis(5)), Some(Step::To(OUT)));
        assert_eq!(table.step(&link(1), OUT, Millis(5)), Some(Step::To(back)));
        assert_eq!(table.step(&link(1), InterfaceId::new(7), Millis(5)), None);
        assert_eq!(table.step(&link(2), back, Millis(5)), None);
    }

    #[test]
    fn a_link_is_gone_the_moment_it_expires() {
        let mut table = RelayLinks::default();
        let back = InterfaceId::new(1);
        table.add(link(1), back, OUT, DEST, Millis(0));
        let last = Millis(UNPROVEN_FOR.0.checked_sub(1).unwrap());
        assert!(table.step(&link(1), OUT, last).is_some());
        assert_eq!(table.step(&link(1), OUT, UNPROVEN_FOR), None);
    }

    #[test]
    fn closing_either_side_forgets_the_link() {
        let mut table = RelayLinks::default();
        let back = InterfaceId::new(1);
        table.add(link(1), back, OUT, DEST, Millis(0));
        table.add(link(2), back, OUT, DEST, Millis(0));
        table.add(
            link(3),
            InterfaceId::new(2),
            InterfaceId::new(3),
            DEST,
            Millis(0),
        );
        table.close_interface(back);
        assert_eq!(table.len(), 1);
        table.close_interface(InterfaceId::new(3));
        assert_eq!(table.len(), 0);
    }
}
