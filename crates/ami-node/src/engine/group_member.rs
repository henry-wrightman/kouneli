//! Group packets as a member takes them (ADR 0016 decisions 3 and 5, D90).
//!
//! A group packet arrives on a LoRa interface that has its timing and
//! allows encryption, while the node offers *groups*, for a group its
//! application defined. It is never forwarded.
//!
//! **Opening.** It is opened after the duplicate cache and the interface's
//! inbound budget pass, with the keys held for the group, through each key's
//! replay window.
//!
//! **Delivery.** It is delivered only when one of the node's destinations in
//! the group has its bit set: to the stream of each of those destinations,
//! once. A member not expected drops it, since a copy is coming.
//!
//! **Proof.** The member proves it in the slot of its rank, under its
//! lowest destination whose bit is set. The proof waits in a bounded queue
//! until its slot starts, goes out then ahead of everything else, and is
//! dropped once the slot has passed. It goes only if:
//! - the sender's slot length is plausible here;
//! - the proof budget can pay for it.

use ami_mode::{GroupContents, ProofBudget, member_index, prove, rank, slot};
use ami_route::Millis;
use ami_types::limits::MTU;
use ami_types::{Destination, GroupId, InterfaceId, Priority, TRUNCATED_HASH_LEN};
use ami_wire::{DestinationType, Flags, Packet, PacketType, Propagation, packet_hash};

use crate::budget::Flow;

use super::Engine;

/// Proofs waiting for their slots at most: one each from a group's 63 other
/// members' packets, with room to spare.
pub const SLOT_PROOFS_MAX: usize = 64;

/// A proof waiting for its slot.
#[derive(Debug)]
pub(super) struct SlotProof {
    interface: InterfaceId,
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
        if !self.offers_groups() || self.refuses_encryption(interface) {
            return;
        }
        if !self.ami_mode.airs.contains_key(&interface) {
            return;
        }
        let group = GroupId::from_bytes(*packet.destination.as_bytes());
        let hash = packet_hash(packet);
        if self.ami_mode.exchange.members(&group).is_none() || self.seen.contains(&hash) {
            return;
        }
        if !self.budget.allow(interface, Flow::Anonymous, now) {
            return;
        }
        let Some((_, contents)) = self.ami_mode.exchange.open(&group, packet.payload) else {
            return;
        };
        self.seen.insert(hash);
        let Some(own_rank) = self.own_rank(&group, &contents) else {
            return;
        };
        for own in self.own_members(&group) {
            self.inboxes
                .deliver(&own, None, contents.class, &contents.message);
        }
        self.queue_group_proof(interface, &hash, &contents, own_rank, now);
    }

    /// This node's destinations in `group`, by their place in it.
    fn own_members(&self, group: &GroupId) -> Vec<Destination> {
        let members = self.ami_mode.exchange.members(group).unwrap_or_default();
        members
            .iter()
            .filter(|d| self.destinations.contains_key(d))
            .copied()
            .collect()
    }

    /// The rank this node proves under: that of its lowest destination in
    /// the group whose bit is set, if any.
    fn own_rank(&self, group: &GroupId, contents: &GroupContents) -> Option<u8> {
        let members = self.ami_mode.exchange.members(group)?;
        self.own_members(group)
            .iter()
            .filter_map(|own| member_index(members, own))
            .filter_map(|index| rank(contents.expected, index))
            .min()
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
        let Some(air) = self.ami_mode.airs.get(&interface).copied() else {
            return;
        };
        let room = self.ami_mode.slot_proofs.len() < SLOT_PROOFS_MAX;
        if !room || !air.plausible_slot(contents.slot_ms) {
            return;
        }
        let budget = self
            .ami_mode
            .proof_budgets
            .entry(interface)
            .or_insert_with(|| ProofBudget::new(air.proof_budget(), now.0));
        if !budget.spend(now.0, air.proof_airtime()) {
            return;
        }
        let (start, end) = slot(now.0, contents.slot_ms, own_rank);
        let frame = proof_frame(hash, &prove(&self.keys, hash, own_rank));
        let proof = SlotProof {
            interface,
            start,
            end,
            frame,
        };
        self.ami_mode.slot_proofs.push(proof);
    }

    /// Sends each proof whose slot has started, ahead of anything else, and
    /// drops each whose slot has passed.
    pub(super) fn release_group_proofs(&mut self, now: Millis) {
        let proofs = core::mem::take(&mut self.ami_mode.slot_proofs);
        for proof in proofs {
            if now.0 > proof.end || !self.interfaces.contains(&proof.interface) {
                continue;
            }
            if now.0 < proof.start {
                self.ami_mode.slot_proofs.push(proof);
                continue;
            }
            let _ = self
                .outbound
                .push(Priority::Control, (proof.interface, proof.frame));
        }
    }

    /// Group proofs waiting for their slots.
    #[must_use]
    pub fn group_proofs_waiting(&self) -> usize {
        self.ami_mode.slot_proofs.len()
    }

    /// When the next proof's slot starts, if one waits.
    pub(super) fn group_proofs_wake(&self) -> u64 {
        self.ami_mode
            .slot_proofs
            .iter()
            .map(|proof| proof.start)
            .min()
            .unwrap_or(u64::MAX)
    }
}

/// A group proof's packet: a proof addressed to the proven packet's hash cut
/// to 16 bytes, as a single packet's proof is, with its 65-byte payload.
fn proof_frame(hash: &[u8; 32], payload: &[u8]) -> Vec<u8> {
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
    packet.encode(MTU).unwrap_or_default()
}
