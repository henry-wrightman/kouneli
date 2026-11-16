//! Delivery proofs for single packets (spec §10, decision register D47).
//! A node set to prove deliveries signs a proof for each single packet it
//! delivers and sends it back on the interface the packet came in on, in
//! the message's class. A sender checks proofs of the packets it sent
//! against the identity it sealed them for, and counts each one proven.

use ami_link::DeliveryProof;
use ami_route::Millis;
use ami_types::{InterfaceId, Priority};
use ami_wire::Packet;

use super::Engine;

impl Engine {
    /// Sends a proof of `packet`, just delivered in `class`, back on
    /// `interface`, if this node proves deliveries. A full queue drops it:
    /// the message is delivered either way.
    pub(super) fn prove_delivery(
        &mut self,
        packet: &Packet<'_>,
        class: Priority,
        interface: InterfaceId,
    ) {
        if !self.prove_deliveries {
            return;
        }
        let bytes = DeliveryProof::for_packet(&self.keys, packet).packet_bytes();
        let _ = self.outbound.push(class, (interface, bytes));
    }

    /// Takes a delivery proof that arrived on `interface`. Only a proof of a
    /// packet this node sent and still awaits costs anything: it spends the
    /// interface's budget and a signature check (spec §8) before it is
    /// verified against the identity the packet was sealed for.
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
        self.receipts.prove(&proof, now);
    }
}
