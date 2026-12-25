//! Which packets would cost a signature check on the table's links, so a
//! node can spend a check from its proofs' budget before it hands one over
//! (spec §8, decision register D63).

use kouneli_wire::{Packet, PacketType};

use super::{Entry, LinkTable};
use crate::LinkId;
use crate::packet::CONTEXT_NONE;

impl LinkTable {
    /// Whether [`LinkTable::handle`] would check a signature on `packet`:
    /// the proof answering a link this table started, of the right shape,
    /// while the link waits for it, or an acknowledgement naming a message
    /// still awaited on an established link. Any other packet fails a cheap
    /// check first, or needs no signature.
    #[must_use]
    pub fn needs_signature_check(&self, packet: &Packet<'_>) -> bool {
        let id = LinkId::from_destination(packet.destination);
        match self.entries.get(&id) {
            Some(Entry::Pending { pending, .. }) => pending.proof_needs_check(packet),
            Some(Entry::Open(open)) => {
                (packet.flags.packet_type, packet.context) == (PacketType::Proof, CONTEXT_NONE)
                    && open.link.ack_needs_check(packet)
            }
            None => false,
        }
    }

    /// Whether the check [`LinkTable::needs_signature_check`] finds is one
    /// the node's own transmission covers: on a link this table started,
    /// the first [`crate::CHECKS_PER_TRANSMISSION`] of acknowledgements of a
    /// message's first transmission. Such a check spends no budget (ADR
    /// 0020); the proof of a link is never covered.
    #[must_use]
    pub fn check_is_covered(&self, packet: &Packet<'_>) -> bool {
        let id = LinkId::from_destination(packet.destination);
        match self.entries.get(&id) {
            Some(Entry::Open(open)) => {
                (packet.flags.packet_type, packet.context) == (PacketType::Proof, CONTEXT_NONE)
                    && open.link.ack_check_is_covered(packet)
            }
            _ => false,
        }
    }
}
