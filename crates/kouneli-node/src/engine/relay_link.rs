//! Carrying the packets of links this transport node relays (spec §8,
//! decision register D42). A packet crosses only between the two interfaces
//! its link's request crossed, so it needs no path and can't loop. Until the
//! destination's proof verifies, only that proof crosses, back toward the
//! initiator.

use kouneli_link::{CONTEXT_LINK_CLOSE, LinkId, proves_link};
use kouneli_route::Millis;
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::Packet;

use crate::budget::Flow;

use super::Engine;
use super::forward::FORWARDED_CLASS;
use crate::relay_links::Step;

impl Engine {
    /// Passes on a packet for a link this node relays. The arrival
    /// interface's budget, and for a proof a check from the proofs' signature
    /// budgets, are spent before the proof's signature is checked, and only
    /// once the cheap checks pass.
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
        // A link's packets are encrypted or prove encrypted traffic (D65).
        if self.refuses_encryption(out) {
            return;
        }
        // Closing an interface forgets the links across it, so `out` is open;
        // a full queue refuses the packet at the push below.
        if !self
            .budget
            .allow(arrival, Flow::Link(packet.destination), now)
        {
            return;
        }
        if let Step::ProofTo(_, destination) = step
            && !self.relayed_proof_verifies(packet, destination, arrival, now)
        {
            return;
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

    /// Whether the destination's proof of a relayed link verifies. The check
    /// draws on the proofs' own signature budgets, per interface and for the
    /// node, so forged proofs cost bounded CPU and can't stop the node
    /// verifying announces (spec §8, D62). A proof that fails lowers the
    /// interface's score, as a failed delivery proof does (D48).
    fn relayed_proof_verifies(
        &mut self,
        packet: &Packet<'_>,
        destination: Destination,
        arrival: InterfaceId,
        now: Millis,
    ) -> bool {
        if !self.router.admit_proof_verification(arrival, now) {
            return false;
        }
        let Some(identity) = self.router.identity(&destination) else {
            return false;
        };
        let link = LinkId::from_destination(packet.destination);
        let proven = proves_link(link, &identity, packet);
        if !proven {
            self.router.report_bad_announce(arrival, now);
        }
        proven
    }
}
