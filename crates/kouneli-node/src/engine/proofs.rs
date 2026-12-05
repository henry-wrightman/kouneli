//! Delivery proofs for single packets (spec §10, decision register D47,
//! D48). A node set to prove deliveries signs a proof for each single packet
//! that it hands to a stream, and sends it back on the interface the packet
//! came in on, in `bulk`. A relay passes a proof of a packet it forwarded
//! back the way the packet came, once it verifies. A sender checks proofs
//! of the packets it sent against the identity it sealed them for, and
//! counts each one proven.

use kouneli_link::ProofPacket;
use kouneli_route::Millis;
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{InterfaceId, Priority};
use kouneli_wire::Packet;

use crate::budget::Flow;

use super::Engine;

/// Proofs queue in `bulk`, like packets forwarded for others (D39): the
/// class byte is the sender's to choose, so a proof in the message's class
/// would let anyone fill this node's `control` queue with them.
const PROOF_CLASS: Priority = Priority::Bulk;

impl Engine {
    /// Sends a proof of `packet`, just handed to a stream, back on
    /// `interface`, if this node proves deliveries. With no room in the
    /// queue nothing is signed; the message is delivered either way.
    pub(super) fn prove_delivery(&mut self, packet: &Packet<'_>, interface: InterfaceId) {
        if !self.prove_deliveries || !self.outbound.has_room(PROOF_CLASS, interface) {
            return;
        }
        // A proof is for a single destination, so it couldn't leave (D65).
        if self.refuses_encryption(interface) {
            return;
        }
        let bytes = ProofPacket::implicit(&self.keys, packet).packet_bytes();
        if !bytes.is_empty() {
            let _ = self.outbound.push(PROOF_CLASS, (interface, bytes));
        }
    }

    /// Takes a delivery proof that arrived on `interface`: of a packet this
    /// node sent, or else of one it forwarded.
    pub(super) fn take_proof(&mut self, packet: &Packet<'_>, interface: InterfaceId, now: Millis) {
        if self.take_group_proof(packet, interface, now) {
            return;
        }
        let Ok(proof) = ProofPacket::from_packet(packet) else {
            return;
        };
        let to = proof.destination();
        if self.receipts.awaits(&to, now) || self.holds.awaits(&to, now) {
            self.take_own_proof(&proof, interface, now);
        } else {
            self.pass_proof_back(packet, &proof, interface, now);
        }
    }

    /// Only a proof of a packet this node sent and still awaits costs
    /// anything: it spends the interface's budget and a signature check from
    /// the proofs' own budget (spec §8, D62) before it is verified against
    /// the identity the packet was sealed for. One that fails lowers the
    /// interface's score, as a bad announce does; an explicit one claiming
    /// another hash fails before it spends anything (D52).
    fn take_own_proof(&mut self, proof: &ProofPacket, interface: InterfaceId, now: Millis) {
        let forged = self.receipts.claims_other(proof) || self.holds.claims_other(proof);
        if !forged && !self.verification_allowed(interface, Flow::Anonymous, now) {
            return;
        }
        if forged || !(self.receipts.prove(proof, now) || self.prove_held(proof, now)) {
            self.router.report_bad_announce(interface, now);
        }
    }

    /// Passes a proof of a packet this node forwarded back on the interface
    /// the packet came in on, one hop further (D48). It must arrive where
    /// the packet went out, and costs nothing until then. It must verify
    /// against the destination's identity, within the interface's budget
    /// and a signature check, so junk can't spend the entry before the real
    /// proof comes. One that fails lowers the interface's score.
    fn pass_proof_back(
        &mut self,
        packet: &Packet<'_>,
        proof: &ProofPacket,
        arrival: InterfaceId,
        now: Millis,
    ) {
        let key = proof.destination();
        let Some(reverse) = self.reverses.find(&key, arrival, now) else {
            return;
        };
        let back = reverse.back();
        let Some(hops) = packet.hops.checked_add(1).filter(|hops| *hops <= MAX_HOPS) else {
            return;
        };
        // Closing an interface forgets the entries across it, so `back` is
        // open. With no room there, nothing is spent and the entry waits.
        if !self.outbound.has_room(PROOF_CLASS, back) || self.refuses_encryption(back) {
            return;
        }
        // A proof of another hash with the same start is forged, which
        // needs no signature check to tell.
        let forged = proof.claims_other_than(&reverse.hash());
        if !forged && !self.verification_allowed(arrival, Flow::Forwarded, now) {
            return;
        }
        if forged || proof.verify(&reverse.signer(), &reverse.hash()).is_err() {
            self.router.report_bad_announce(arrival, now);
            return;
        }
        let onward = Packet { hops, ..*packet }.encode(MTU);
        if let Ok(bytes) = onward
            && self.outbound.push(PROOF_CLASS, (back, bytes))
        {
            self.reverses.remove(&key);
        }
    }

    /// Gives up on every send still awaiting its proof or acknowledgement,
    /// leaving their receipts unconfirmed (spec §12, D61). A driver calls
    /// it when the node stops, as nothing will settle them after.
    pub fn abandon_receipts(&mut self) {
        self.receipts.clear();
        // Group packets waiting for proofs end too, their receipts
        // unconfirmed.
        self.kouneli_mode.group_waits.clear();
        self.links.abandon_receipts();
        self.transfers.abandon();
        self.abandon_held();
    }

    /// How long a single packet's proof is awaited before its receipt is
    /// unconfirmed (spec §12, D61), [`crate::PROOF_WAIT`] by default.
    /// Packets already sent keep the wait they were sent with. Attempts at
    /// held messages are spaced from it (ADR 0012).
    pub fn set_proof_wait(&mut self, wait: Millis) {
        self.receipts.set_wait(wait);
        self.holds.set_spacing(wait);
    }

    /// Spends `interface`'s inbound budget, in `flow`, and a signature check
    /// from the proofs' own budgets (D62).
    fn verification_allowed(&mut self, interface: InterfaceId, flow: Flow, now: Millis) -> bool {
        self.budget.allow(interface, flow, now)
            && self.router.admit_proof_verification(interface, now)
    }
}
