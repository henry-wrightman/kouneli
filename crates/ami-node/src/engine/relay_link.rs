//! Carrying the packets of links this transport node relays (spec §8,
//! decision register D42). A packet crosses only between the two interfaces
//! its link's request crossed, so it needs no path and can't loop. Until the
//! destination's proof verifies, only that proof crosses, back toward the
//! initiator.

use ami_link::{CONTEXT_LINK_PROOF, LinkId, proves_link};
use ami_route::Millis;
use ami_types::InterfaceId;
use ami_types::limits::{MAX_HOPS, MTU};
use ami_wire::{Packet, PacketType};

use super::Engine;
use super::forward::FORWARDED_CLASS;
use crate::relay_links::Step;

impl Engine {
    /// Passes on a packet for a link this node relays. The arrival
    /// interface's budget is spent before the proof's signature is checked,
    /// and only once the cheap checks pass.
    pub(super) fn relay_link_packet(
        &mut self,
        packet: &Packet<'_>,
        arrival: InterfaceId,
        now: Millis,
    ) {
        let link = packet.destination;
        let Some(step) = self.relay_links.step(&link, arrival, now) else {
            return;
        };
        let Some(hops) = packet.hops.checked_add(1).filter(|hops| *hops <= MAX_HOPS) else {
            return;
        };
        let out = match step {
            Step::To(out) => out,
            Step::ProofTo(out, _) => {
                let proof = packet.flags.packet_type == PacketType::Proof
                    && packet.context == CONTEXT_LINK_PROOF;
                if !proof {
                    return;
                }
                out
            }
        };
        if !self.interfaces.contains(&out)
            || !self.outbound.has_room(FORWARDED_CLASS, out)
            || !self.budget.allow(arrival, now)
        {
            return;
        }
        if let Step::ProofTo(_, destination) = step {
            let proven = self.router.identity(&destination).is_some_and(|identity| {
                proves_link(LinkId::from_destination(link), &identity, packet)
            });
            if !proven {
                return;
            }
        }
        let Ok(bytes) = Packet { hops, ..*packet }.encode(MTU) else {
            return;
        };
        if self.outbound.push(FORWARDED_CLASS, (out, bytes)) {
            self.relay_links.used(&link, now);
        }
    }
}
