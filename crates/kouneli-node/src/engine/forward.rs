//! Forwarding for other nodes (spec §8, decision register D39). A transport
//! node passes on a single packet addressed through it along its own path to
//! the destination: to the next transport node, or directly to the
//! destination when that is a neighbour. It never opens what it forwards.

use kouneli_link::LinkId;
use kouneli_route::{Millis, ReverseTable};
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{Destination, InterfaceId, Priority};
use kouneli_wire::{
    DestinationType, Flags, Packet, PacketType, Propagation, TransportId, packet_hash,
};

use crate::budget::Flow;
use crate::relay_links::RelayLinks;

use super::Engine;

/// Packets remembered as forwarded, so each is passed on once (D39). At the
/// inbound budget of one interface this covers about 160 seconds.
pub const FORWARDED_MAX: usize = 16_384;

/// The class forwarded packets queue in. A relay can't read the class byte,
/// which is sealed, so it puts them last: a flood through this node can
/// never delay or refuse its own higher classes (D39).
pub(super) const FORWARDED_CLASS: Priority = Priority::Bulk;

/// Where forwarded packets count in the arrival interface's budget (D59).
const FLOW: Flow = Flow::Forwarded;

impl Engine {
    /// Passes on a single data packet or link request that names this node
    /// as its transport node, if this node is one. Cheap checks come first;
    /// the arrival interface's budget is spent only on a packet that will be
    /// queued, and its hash is remembered only once it is. A link request
    /// also records the link, so its later packets can cross (D42); a data
    /// packet is remembered so its proof can go back (D48).
    pub(super) fn forward(&mut self, packet: &Packet<'_>, arrival: InterfaceId, now: Millis) {
        let Some(own) = self.router.transport() else {
            return;
        };
        // The receiver hands over only data packets and link requests.
        let through_us = packet.transport_id == Some(own)
            && packet.flags.destination_type == DestinationType::Single;
        let Some(hops) = packet.hops.checked_add(1).filter(|hops| *hops <= MAX_HOPS) else {
            return;
        };
        let hash = packet_hash(packet);
        if !through_us || self.forwarded.contains(&hash) {
            return;
        }
        let Some((out, next_hop)) = self.onward(&packet.destination, own, now) else {
            return;
        };
        let request = packet.flags.packet_type == PacketType::LinkRequest;
        let link = request.then(|| LinkId::of_request(packet).destination());
        if !self.may_forward(link, (arrival, out), now) {
            return;
        }
        let Some(bytes) = onward_bytes(packet, hops, next_hop) else {
            return;
        };
        if !self.outbound.push(FORWARDED_CLASS, (out, bytes)) {
            return;
        }
        self.forwarded.insert(hash);
        if let Some(link) = link {
            self.relay_links
                .add(link, arrival, out, packet.destination, now);
        } else if packet.context == 0
            && let Some(signer) = self.router.identity(&packet.destination)
        {
            // Only a packet with context 0 is opened, so only it can be
            // proven (D48).
            self.reverses.record(hash, signer, arrival, out, now);
        }
    }

    /// The checks before a packet is passed on from `arrival` to `out`, for
    /// the relayed link `link` if it is a link request. The arrival
    /// interface's budget is spent last, and only if all the others pass.
    fn may_forward(
        &mut self,
        link: Option<Destination>,
        (arrival, out): (InterfaceId, InterfaceId),
        now: Millis,
    ) -> bool {
        // A link that turned back on its own interface couldn't tell its
        // two directions apart (D42). A link already carried isn't asked
        // for again, in this form or with other signalling bytes (D50).
        if let Some(link) = link
            && (out == arrival
                || self.relay_links.contains(&link)
                || !self.relay_links.has_room(arrival, now))
        {
            return false;
        }
        // What a relay passes on is encrypted, and a link's proof would come
        // back on the arrival interface, so neither may be marked (D65).
        if self.refuses_encryption(out) || (link.is_some() && self.refuses_encryption(arrival)) {
            return false;
        }
        self.outbound.has_room(FORWARDED_CLASS, out) && self.budget.allow(arrival, FLOW, now)
    }

    /// The open interface and next transport node of this node's path to
    /// `destination`. A path back through this node itself would only loop.
    fn onward(
        &self,
        destination: &Destination,
        own: TransportId,
        now: Millis,
    ) -> Option<(InterfaceId, Option<TransportId>)> {
        let path = self.router.path(destination, now)?;
        let (out, next_hop) = (path.interface(), path.next_hop());
        (next_hop != Some(own) && self.interfaces.contains(&out)).then_some((out, next_hop))
    }

    /// Packets forwarded whose proofs this node would pass back (D48).
    #[must_use]
    pub fn reverse_entries(&self) -> usize {
        self.reverses.len()
    }

    /// Links carried for others (D42).
    #[must_use]
    pub fn relay_links(&self) -> usize {
        self.relay_links.len()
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

    /// Makes this node relay for others, with its identity hash as its
    /// transport ID, or stop, while it runs (spec §14, D73). Stopping drops
    /// the announces queued for rebroadcast and forgets the links relayed
    /// through it and the packets whose proofs it would pass back, so
    /// nothing more crosses it.
    pub fn set_transport(&mut self, on: bool) {
        self.router
            .set_transport(on.then(|| *self.identity.as_bytes()));
        if !on {
            self.relay_links = RelayLinks::default();
            self.reverses = ReverseTable::default();
        }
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

/// `packet` one hop further on, through `next_hop` or, with none, directly.
/// `None` only if it can't be encoded, which a parsed payload rules out.
fn onward_bytes(packet: &Packet<'_>, hops: u8, next_hop: Option<TransportId>) -> Option<Vec<u8>> {
    let propagation = if next_hop.is_some() {
        Propagation::Transport
    } else {
        Propagation::Broadcast
    };
    Packet {
        flags: Flags {
            propagation,
            ..packet.flags
        },
        hops,
        transport_id: next_hop,
        ..*packet
    }
    .encode(MTU)
    .ok()
}
