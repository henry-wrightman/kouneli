//! Carrying the packets of links this transport node relays (spec §8,
//! decision register D42). A packet crosses only between the two interfaces
//! its link's request crossed, so it needs no path and can't loop. Until the
//! destination's proof verifies, only that proof crosses, back toward the
//! initiator.

use ami_link::{CONTEXT_LINK_CLOSE, LinkId, proves_link};
use ami_route::Millis;
use ami_types::InterfaceId;
use ami_types::limits::{MAX_HOPS, MTU};
use ami_wire::Packet;

use crate::budget::Flow;

use super::Engine;
use super::forward::FORWARDED_CLASS;
use crate::relay_links::Step;

impl Engine {
    /// Passes on a packet for a link this node relays. The arrival
    /// interface's budget, and for a proof the node's signature budget, are
    /// spent before the proof's signature is checked, and only once the
    /// cheap checks pass.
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
        let (Step::To(out) | Step::ProofTo(out, _)) = step;
        // Closing an interface forgets the links across it, so `out` is open;
        // a full queue refuses the packet at the push below.
        if !self
            .budget
            .allow(arrival, Flow::Link(packet.destination), now)
        {
            return;
        }
        // Proofs draw on the node-wide signature budget announces use, so
        // forged ones can't spend more CPU than forged announces (spec §8).
        if let Step::ProofTo(_, destination) = step {
            let proven = self.router.admit_for_verification(arrival, now)
                && self.router.identity(&destination).is_some_and(|identity| {
                    proves_link(LinkId::from_destination(link), &identity, packet)
                });
            if !proven {
                return;
            }
        }
        let Ok(bytes) = Packet { hops, ..*packet }.encode(MTU) else {
            return;
        };
        // A close says the link is ending, so it doesn't renew the entry,
        // which lasts as long as the link's last other packet allows. The
        // relay can't authenticate a close, so it doesn't forget the link
        // either: anyone could end others' links that way (D43).
        if self.outbound.push(FORWARDED_CLASS, (out, bytes)) && packet.context != CONTEXT_LINK_CLOSE
        {
            self.relay_links.used(&link, now);
        }
    }
}
