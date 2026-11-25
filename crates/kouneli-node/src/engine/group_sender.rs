//! Group packets as a sender sends them (ADR 0016 decisions 4 to 6, D93).
//!
//! **Who is expected.** On each LoRa interface that has its timing and
//! allows encryption, and isn't still waiting on an earlier packet's proofs,
//! a member is expected when all of these hold:
//! - it has accepted the key the group's packets go under now;
//! - its path is direct on that interface;
//! - its node offers *groups*.
//!
//! A node counts once, under its lowest-ranked destination. The interface
//! with the most expected members, two at least, gets one group packet.
//! Every other member gets a copy at once. With no such interface, the send
//! is left to one copy each.
//!
//! **Silence and proofs.** Once the packet goes to the driver, the
//! interface stays silent until the deadline, which counts from when the
//! driver reports the packet ended on the air: a slot per expected member,
//! the longest backoff and one more slot (`group_wait`). Each proof is
//! checked within the interface's inbound budget and the proofs' signature
//! budget, and settles its member's receipt.
//!
//! **At the deadline.** Each expected member not proven is marked missed,
//! so it is due the key again, and gets a copy that settles its receipt.

use std::collections::BTreeMap;

use kouneli_mode::{
    Capabilities, GroupContents, PROOFS_MAX, ProofWait, expected_map, member_index,
};
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{
    Destination, GroupId, InterfaceId, Priority, ReceiptResolver, SendError, SendReceipt,
};
use kouneli_wire::{
    DestinationType, Flags, IdentityPublic, Packet, PacketType, Propagation, packet_hash,
};

use super::Engine;
use super::group_wait::GroupWait;

/// A group send's result for each member, as `kouneli-core` lists them.
pub(super) type GroupResults = Vec<(Destination, Result<SendReceipt, SendError>)>;

impl Engine {
    /// Sends `payload` in `class` to `group`'s `members`, as
    /// [`Backend::send_group`](kouneli_core::Backend::send_group) does: one
    /// group packet to the members expected on a LoRa interface, and a copy
    /// to every other, sent first so it goes at once rather than after the
    /// packet's deadline. If the packet can't be queued, the expected
    /// members get copies too. `None` when the node doesn't offer *groups*
    /// or no interface has two expected members.
    pub fn send_group(
        &mut self,
        group: &GroupId,
        members: &[Destination],
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> Option<GroupResults> {
        if !self.offers_groups() {
            return None;
        }
        let (interface, expected) = self.group_plan(group, members, now)?;
        let covered = |member: &Destination| expected.iter().any(|(d, _)| d == member);
        let mut copies: BTreeMap<Destination, Result<SendReceipt, SendError>> = BTreeMap::new();
        for member in members.iter().filter(|m| !covered(m)) {
            copies.insert(*member, self.send(member, class, payload, now));
        }
        let packet = self.queue_group_packet(group, interface, &expected, class, payload, now);
        let results = members
            .iter()
            .map(|member| {
                let result = match (
                    packet.as_ref().and_then(|r| r.get(member)),
                    copies.remove(member),
                ) {
                    (Some(receipt), _) => Ok(receipt.clone()),
                    (None, Some(copy)) => copy,
                    (None, None) => self.send(member, class, payload, now),
                };
                (*member, result)
            })
            .collect();
        Some(results)
    }

    /// The interface to send `group`'s packet on, and the members expected
    /// there in ascending order of destination with the identity each
    /// proved: the interface with the most, two at least.
    fn group_plan(
        &self,
        group: &GroupId,
        members: &[Destination],
        now: Millis,
    ) -> Option<(InterfaceId, Vec<(Destination, IdentityPublic)>)> {
        let all = self.kouneli_mode.exchange.members(group)?;
        // In ascending order of destination, the order ranks follow, so the
        // first of a node's destinations met is its lowest-ranked one.
        let mut accepted = self.kouneli_mode.exchange.expected(group, now.0);
        accepted.sort();
        let mut plans: BTreeMap<InterfaceId, BTreeMap<_, (usize, Destination, IdentityPublic)>> =
            BTreeMap::new();
        for member in accepted.iter().filter(|m| members.contains(m)) {
            let Some((interface, identity)) = self.direct_member(group, member, now) else {
                continue;
            };
            let Some(index) = member_index(all, member) else {
                continue;
            };
            let entry = (index, *member, identity);
            let by_node = plans.entry(interface).or_default();
            // A node counts once, under its lowest-ranked destination.
            by_node.entry(identity.hash()).or_insert(entry);
        }
        let (interface, by_node) = plans
            .into_iter()
            .filter(|(_, by_node)| by_node.len() >= 2 && by_node.len() <= PROOFS_MAX)
            .max_by_key(|(_, by_node)| by_node.len())?;
        let mut expected: Vec<_> = by_node.into_values().collect();
        expected.sort_by_key(|(index, _, _)| *index);
        let expected = expected.into_iter().map(|(_, d, id)| (d, id)).collect();
        Some((interface, expected))
    }

    /// The interface `member` is expected on, and the identity it proved,
    /// if its path is direct on a LoRa interface that may carry a group
    /// packet now, and its node offers *groups*.
    fn direct_member(
        &self,
        group: &GroupId,
        member: &Destination,
        now: Millis,
    ) -> Option<(InterfaceId, IdentityPublic)> {
        let path = self.router.path(member, now)?;
        let interface = path.interface();
        let direct = path.hops() == 0 && path.next_hop().is_none();
        let free = !self.kouneli_mode.group_waits.contains_key(&interface);
        let timed = self.kouneli_mode.airs.contains_key(&interface);
        if !direct || !free || !timed || !self.outbound.encryption_allowed(interface) {
            return None;
        }
        let identity = self.kouneli_mode.exchange.identity(group, member)?;
        let offers = self.kouneli_mode.peers.get(&identity.hash());
        offers
            .contains(Capabilities::GROUPS)
            .then_some((interface, identity))
    }

    /// Seals and queues the group packet to `expected` on `interface`, and
    /// returns a receipt for each expected member. `None`, queueing nothing,
    /// if it can't be sealed or the class's queue has no room.
    fn queue_group_packet(
        &mut self,
        group: &GroupId,
        interface: InterfaceId,
        expected: &[(Destination, IdentityPublic)],
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> Option<BTreeMap<Destination, SendReceipt>> {
        let air = self.kouneli_mode.airs.get(&interface).copied()?;
        let all = self.kouneli_mode.exchange.members(group)?;
        let indexes = expected.iter().filter_map(|(d, _)| member_index(all, d));
        let map = expected_map(indexes);
        if !self.outbound.has_room(class, interface) {
            return None;
        }
        let (key, counter) = self.kouneli_mode.exchange.next_packet(group, now.0)?;
        let contents = GroupContents {
            counter,
            expected: map,
            slot_ms: air.slot_ms(),
            class,
            message: payload.to_vec(),
        };
        let token = contents.seal(&key).ok()?;
        let bytes = group_packet(group, &token)?;
        let hash = packet_hash(&Packet::parse(&bytes, MTU).ok()?);
        let proofs = ProofWait::new(hash, u64::MAX, expected.to_vec())?;
        if !self.outbound.push(class, (interface, bytes.clone())) {
            return None;
        }
        let (receipts, resolvers) = tracked(expected);
        let wait = GroupWait {
            group: *group,
            class,
            payload: payload.to_vec(),
            bytes,
            air,
            queued_at: now.0,
            handed_at: None,
            expected: map,
            proofs,
            resolvers,
            deadline: None,
        };
        self.kouneli_mode.group_waits.insert(interface, wait);
        Some(receipts)
    }
}

/// A receipt for each expected member, and the resolvers that settle them.
fn tracked(
    expected: &[(Destination, IdentityPublic)],
) -> (
    BTreeMap<Destination, SendReceipt>,
    BTreeMap<Destination, (ReceiptResolver, IdentityPublic)>,
) {
    expected
        .iter()
        .map(|(member, identity)| {
            let (receipt, resolver) = SendReceipt::tracked();
            ((*member, receipt), (*member, (resolver, *identity)))
        })
        .unzip()
}

/// A group packet carrying `token`: destination type *group*, the group's
/// id as its address, direct, context 0.
fn group_packet(group: &GroupId, token: &[u8]) -> Option<Vec<u8>> {
    let packet = Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Group,
            packet_type: PacketType::Data,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes(*group.as_bytes()),
        context: 0,
        payload: token,
    };
    packet.encode(MTU).ok()
}
