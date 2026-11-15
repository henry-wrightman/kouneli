//! Forwarding for other nodes (spec §8, decision register D39). A transport
//! node passes on a single packet addressed through it along its own path to
//! the destination: to the next transport node, or directly to the
//! destination when that is a neighbour. It never opens what it forwards.

use ami_route::Millis;
use ami_types::limits::{MAX_HOPS, MTU};
use ami_types::{InterfaceId, Priority};
use ami_wire::{DestinationType, Flags, Packet, Propagation, packet_hash};

use super::Engine;

/// Packets remembered as forwarded, so each is passed on once (D39). At the
/// inbound budget of one interface this covers about 160 seconds.
pub const FORWARDED_MAX: usize = 16_384;

/// The class forwarded packets queue in. A relay can't read the class byte,
/// which is sealed, so it puts them last: a flood through this node can
/// never delay or refuse its own higher classes (D39).
const FORWARDED_CLASS: Priority = Priority::Bulk;

impl Engine {
    /// Passes on a single data packet that names this node as its transport
    /// node, if this node is one. Cheap checks come first; the arrival
    /// interface's budget is spent only on a packet that will be queued, and
    /// its hash is remembered only once it is.
    pub(super) fn forward(&mut self, packet: &Packet<'_>, arrival: InterfaceId, now: Millis) {
        let Some(own) = self.router.transport() else {
            return;
        };
        // The receiver hands over only data packets.
        let through_us = packet.transport_id == Some(own)
            && packet.flags.destination_type == DestinationType::Single;
        let Some(hops) = packet.hops.checked_add(1).filter(|hops| *hops <= MAX_HOPS) else {
            return;
        };
        if !through_us {
            return;
        }
        let hash = packet_hash(packet);
        if self.forwarded.contains(&hash) {
            return;
        }
        let Some(path) = self.router.path(&packet.destination, now) else {
            return;
        };
        let (out, next_hop) = (path.interface(), path.next_hop());
        // A path back through this node itself would only loop.
        if next_hop == Some(own) || !self.interfaces.contains(&out) {
            return;
        }
        if !self.outbound.has_room(FORWARDED_CLASS, out) || !self.budget.allow(arrival, now) {
            return;
        }
        let propagation = if next_hop.is_some() {
            Propagation::Transport
        } else {
            Propagation::Broadcast
        };
        let onward = Packet {
            flags: Flags {
                propagation,
                ..packet.flags
            },
            hops,
            transport_id: next_hop,
            ..*packet
        };
        // Can't fail: a parsed payload leaves room for a transport ID.
        let Ok(bytes) = onward.encode(MTU) else {
            return;
        };
        if self.outbound.push(FORWARDED_CLASS, (out, bytes)) {
            self.forwarded.insert(hash);
        }
    }

    /// Packets remembered as forwarded.
    #[must_use]
    pub fn forwarded(&self) -> usize {
        self.forwarded.len()
    }

    /// Whether this node relays and forwards for others (D21, D39).
    #[must_use]
    pub const fn is_transport(&self) -> bool {
        self.router.transport().is_some()
    }

    /// Whether a relayed announce was ready when frames were last taken but
    /// its interface had no room (D40). [`Engine::next_wake`] leaves it out,
    /// so the driver must try again soon, as for any frame it holds.
    #[must_use]
    pub fn relays_held(&self) -> bool {
        self.router.relay_covered(self.flushed_at)
    }

    /// Relayed announces waiting on the open interfaces.
    #[must_use]
    pub fn relays_waiting(&self) -> usize {
        self.interfaces
            .iter()
            .map(|interface| self.router.queued_announces(*interface))
            .sum()
    }
}
