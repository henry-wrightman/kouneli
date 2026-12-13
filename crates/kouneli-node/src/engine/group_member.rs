//! Group packets as a member takes them (ADR 0016 decisions 3 and 5, D90).
//!
//! A group packet arrives on a LoRa interface that has its timing and
//! allows encryption, while the node offers *groups*, for a group its
//! application defined. It is never forwarded.
//!
//! **Opening.** Only a direct packet, with no relay, hop or context, is
//! opened, once the duplicate cache passes it. Each MAC check, with the keys
//! held for the group, spends one of the interface's inbound budget, and the
//! counter goes through that key's replay window.
//!
//! **Delivery.** It is delivered only when one of the node's destinations in
//! the group has its bit set: to the stream of each of those destinations,
//! once. A member not expected drops it, since a copy is coming.
//!
//! **Proof.** The member proves it in the slot of its rank, under its
//! lowest destination whose bit is set. The proof waits in a bounded queue
//! until its slot starts. It is the first frame handed out once the slot has
//! started, and is dropped once the slot has ended, or its interface closes.
//! It goes only if:
//! - the stream of the destination it speaks for took the message (D138);
//! - the sender's slot length is plausible here;
//! - the proof budget can pay for it.

use kouneli_mode::{GroupContents, ProofBudget, member_index, prove, rank, slot};
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, GroupId, InterfaceId, TRUNCATED_HASH_LEN};
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation, packet_hash};

use crate::budget::Flow;

use super::Engine;

/// Proofs waiting for their slots at most: one each from a group's 63 other
/// members' packets, with room to spare.
pub const SLOT_PROOFS_MAX: usize = 64;

/// A proof waiting for its slot.
#[derive(Debug)]
pub(super) struct SlotProof {
    pub(super) interface: InterfaceId,
    start: u64,
    end: u64,
    frame: Vec<u8>,
}

impl Engine {
    /// Takes a group packet that arrived on `interface` at `now`.
    pub(super) fn take_group_packet(
        &mut self,
        packet: &Packet<'_>,
        interface: InterfaceId,
        now: Millis,
    ) {
        let direct = packet.hops == 0 && packet.transport_id.is_none() && packet.context == 0;
        if !direct || !self.offers_groups() || self.refuses_encryption(interface) {
            return;
        }
        if !self.kouneli_mode.airs.contains_key(&interface) {
            return;
        }
        let group = GroupId::from_bytes(*packet.destination.as_bytes());
        let hash = packet_hash(packet);
        if self.kouneli_mode.exchange.members(&group).is_none() || self.seen.contains(&hash) {
            return;
        }
        let budget = &mut self.budget;
        let admit = || budget.allow(interface, Flow::Anonymous, now);
        let Some((_, contents)) = self
            .kouneli_mode
            .exchange
            .open(&group, packet.payload, admit)
        else {
            return;
        };
        self.seen.insert(hash);
        let Some((proven, own_rank)) = self.own_expected(&group, &contents) else {
            return;
        };
        // The proof speaks for one destination, so it goes only if that
        // one's stream took the message (D138).
        let mut taken = false;
        for own in self.own_members(&group) {
            let queued = self
                .inboxes
                .deliver(&own, None, contents.class, &contents.message);
            taken |= queued && own == proven;
        }
        if taken {
            self.queue_group_proof(interface, &hash, &contents, own_rank, now);
        }
    }

    /// This node's destinations in `group`, by their place in it.
    fn own_members(&self, group: &GroupId) -> Vec<Destination> {
        let members = self
            .kouneli_mode
            .exchange
            .members(group)
            .unwrap_or_default();
        members
            .iter()
            .filter(|d| self.destinations.contains_key(d))
            .copied()
            .collect()
    }

    /// The destination and rank this node proves under: its lowest
    /// destination in the group whose bit is set, if any.
    fn own_expected(&self, group: &GroupId, contents: &GroupContents) -> Option<(Destination, u8)> {
        let members = self.kouneli_mode.exchange.members(group)?;
        self.own_members(group)
            .into_iter()
            .filter_map(|own| {
                let index = member_index(members, &own)?;
                Some((own, rank(contents.expected, index)?))
            })
            .min_by_key(|(_, rank)| *rank)
    }

    /// Signs the proof of the packet with `hash`, and keeps it for its
    /// slot, if the slot length is plausible, the proof budget pays for it
    /// and the queue has room.
    fn queue_group_proof(
        &mut self,
        interface: InterfaceId,
        hash: &[u8; 32],
        contents: &GroupContents,
        own_rank: u8,
        now: Millis,
    ) {
        let Some(air) = self.kouneli_mode.airs.get(&interface).copied() else {
            return;
        };
        let room = self.kouneli_mode.slot_proofs.len() < SLOT_PROOFS_MAX;
        if !room || !air.plausible_slot(contents.slot_ms) {
            return;
        }
        let budget = self
            .kouneli_mode
            .proof_budgets
            .entry(interface)
            .or_insert_with(|| ProofBudget::new(Some(air.proof_budget()), now.0));
        if !budget.spend(now.0, air.proof_airtime()) {
            return;
        }
        let (start, end) = slot(now.0, contents.slot_ms, own_rank);
        let Some(frame) = proof_frame(hash, &prove(&self.keys, hash, own_rank)) else {
            return;
        };
        let proof = SlotProof {
            interface,
            start,
            end,
            frame,
        };
        self.kouneli_mode.slot_proofs.push(proof);
    }

    /// The next frame for an interface `ready` to take one, and not silent
    /// for a group packet's proofs: a proof whose slot is open, before
    /// anything else, then the outbound queues' next, then a relayed
    /// announce within its interface's budget. Proofs whose slots have
    /// ended are dropped here.
    pub(super) fn next_queued(
        &mut self,
        now: Millis,
        ready: &impl Fn(InterfaceId) -> bool,
    ) -> Option<(InterfaceId, Vec<u8>)> {
        // A sender is silent where its group packet waits for proofs.
        let silent = self.silent_interfaces(now);
        let ready = |interface| ready(interface) && !silent.contains(&interface);
        let proofs = &mut self.kouneli_mode.slot_proofs;
        proofs.retain(|proof| now.0 < proof.end);
        let open = |p: &SlotProof| p.start <= now.0 && ready(p.interface);
        if let Some(at) = proofs.iter().position(open) {
            let proof = proofs.swap_remove(at);
            return Some((proof.interface, proof.frame));
        }
        if let Some(frame) = self.outbound.pop_where(ready) {
            // A single packet's proof wait starts as it leaves (D61), or at
            // its air report where the driver reports one (D97), and a
            // group packet's deadline.
            let reports = self
                .kouneli_mode
                .airs
                .contains_key(&frame.0)
                .then_some(frame.0);
            self.receipts.left(&frame.1, reports, now);
            self.group_frame_left(frame.0, &frame.1, now);
            return Some(frame);
        }
        let interfaces: Vec<InterfaceId> = self
            .interfaces
            .iter()
            .copied()
            .filter(|interface| ready(*interface))
            .collect();
        interfaces
            .into_iter()
            .find_map(|interface| self.next_relayed_announce(interface, now))
    }

    /// Group proofs waiting for their slots.
    #[must_use]
    pub fn group_proofs_waiting(&self) -> usize {
        self.kouneli_mode.slot_proofs.len()
    }

    /// When the next proof's slot starts, if one waits whose slot hadn't
    /// started when frames were last taken. One whose slot had is left to
    /// the driver, which takes frames again once its interface has room, as
    /// relays are (D39).
    pub(super) fn group_proofs_wake(&self) -> u64 {
        self.kouneli_mode
            .slot_proofs
            .iter()
            .map(|proof| proof.start)
            .filter(|start| *start > self.flushed_at.0)
            .min()
            .unwrap_or(u64::MAX)
    }
}

/// A group proof's packet: a proof addressed to the proven packet's hash cut
/// to 16 bytes, as a single packet's proof is, with its 65-byte payload.
fn proof_frame(hash: &[u8; 32], payload: &[u8]) -> Option<Vec<u8>> {
    let mut destination = [0; TRUNCATED_HASH_LEN];
    for (to, from) in destination.iter_mut().zip(hash) {
        *to = *from;
    }
    let packet = Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Proof,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes(destination),
        context: 0,
        payload,
    };
    // 84 bytes, far within the MTU.
    packet.encode(MTU).ok()
}
