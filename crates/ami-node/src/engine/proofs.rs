//! Delivery proofs for single packets (spec §10, decision register D47).
//! A node set to prove deliveries signs a proof for each single packet from
//! a neighbour that it hands to a stream, and sends it back on the interface
//! the packet came in on, in `bulk`. A sender checks proofs of the packets
//! it sent to neighbours against the identity it sealed them for, and
//! counts each one proven.

use ami_link::DeliveryProof;
use ami_route::Millis;
use ami_types::{InterfaceId, Priority};
use ami_wire::Packet;

use super::Engine;

/// Proofs queue in `bulk`, like packets forwarded for others (D39): the
/// class byte is the sender's to choose, so a proof in the message's class
/// would let anyone fill this node's `control` queue with them.
const PROOF_CLASS: Priority = Priority::Bulk;

impl Engine {
    /// Sends a proof of `packet`, just handed to a stream, back on
    /// `interface`, if this node proves deliveries and the packet came
    /// straight from its sender: relays don't carry proofs back yet. With
    /// no room in the queue nothing is signed; the message is delivered
    /// either way.
    pub(super) fn prove_delivery(&mut self, packet: &Packet<'_>, interface: InterfaceId) {
        if !self.prove_deliveries
            || packet.hops != 0
            || !self.outbound.has_room(PROOF_CLASS, interface)
        {
            return;
        }
        let bytes = DeliveryProof::for_packet(&self.keys, packet).packet_bytes();
        if !bytes.is_empty() {
            let _ = self.outbound.push(PROOF_CLASS, (interface, bytes));
        }
    }

    /// Takes a delivery proof that arrived on `interface`. Only a proof of a
    /// packet this node sent and still awaits costs anything: it spends the
    /// interface's budget and a signature check (spec §8) before it is
    /// verified against the identity the packet was sealed for. One that
    /// fails lowers the interface's score, as a bad announce does.
    pub(super) fn take_proof(&mut self, packet: &Packet<'_>, interface: InterfaceId, now: Millis) {
        let Ok(proof) = DeliveryProof::from_packet(packet) else {
            return;
        };
        if !self.receipts.awaits(&proof.destination(), now)
            || !self.budget.allow(interface, now)
            || !self.router.admit_for_verification(interface, now)
        {
            return;
        }
        if !self.receipts.prove(&proof, now) {
            self.router.report_bad_announce(interface, now);
        }
    }
}
