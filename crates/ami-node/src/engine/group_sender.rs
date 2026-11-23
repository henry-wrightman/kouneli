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
//! **Silence and proofs.** Once the packet leaves, the interface stays
//! silent until the deadline: the packet's end, bounded from above, then a
//! slot per expected member, the longest backoff and one more slot. Each
//! proof is checked within the proofs' signature budget, and settles its
//! member's receipt.
//!
//! **At the deadline.** Each expected member not proven is marked missed,
//! so it is due the key again, and gets a copy that settles its receipt.

use std::collections::BTreeMap;

use ami_delivery::QUEUE_WAIT_MAX;
use ami_mode::{
    AirTiming, Capabilities, GROUP_PROOF_PAYLOAD_LEN, GroupContents, PROOFS_MAX, ProofWait,
    deadline, expected_map, member_index,
};
use ami_route::Millis;
use ami_types::limits::MTU;
use ami_types::{
    Destination, GroupId, InterfaceId, Priority, ReceiptResolver, SendError, SendReceipt,
};
use ami_wire::{
    DestinationType, Flags, IdentityPublic, Packet, PacketType, Propagation, packet_hash,
};

use super::Engine;
use crate::budget::Flow;

/// A group send's result for each member, as `ami-core` lists them.
pub(super) type GroupResults = Vec<(Destination, Result<SendReceipt, SendError>)>;

/// A group packet waiting to leave, then for its proofs.
#[derive(Debug)]
pub(super) struct GroupWait {
    group: GroupId,
    class: Priority,
    payload: Vec<u8>,
    /// The packet's bytes, to know it as it leaves.
    bytes: Vec<u8>,
    /// The interface's timing as the packet was queued, which its slots and
    /// deadline keep.
    air: AirTiming,
    /// When it was queued: one that hasn't left within the queue wait ends.
    queued_at: u64,
    expected: u64,
    proofs: ProofWait,
    /// Each expected member's receipt, until it is settled, and the identity
    /// it proved, which a copy is sealed for.
    resolvers: BTreeMap<Destination, (ReceiptResolver, IdentityPublic)>,
    /// When it stops waiting, once the packet has left.
    pub(super) deadline: Option<u64>,
}

impl Engine {
    /// Sends `payload` in `class` to `group`'s `members`, as
    /// [`Backend::send_group`](ami_core::Backend::send_group) does: one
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
        let all = self.ami_mode.exchange.members(group)?;
        let accepted = self.ami_mode.exchange.expected(group, now.0);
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
            let lowest = by_node.entry(identity.hash()).or_insert(entry);
            if index < lowest.0 {
                *lowest = entry;
            }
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
        let free = !self.ami_mode.group_waits.contains_key(&interface);
        let timed = self.ami_mode.airs.contains_key(&interface);
        if !direct || !free || !timed || !self.outbound.encryption_allowed(interface) {
            return None;
        }
        let identity = self.ami_mode.exchange.identity(group, member)?;
        let offers = self.ami_mode.peers.get(&identity.hash());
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
        let air = self.ami_mode.airs.get(&interface).copied()?;
        let all = self.ami_mode.exchange.members(group)?;
        let indexes = expected.iter().filter_map(|(d, _)| member_index(all, d));
        let map = expected_map(indexes);
        if !self.outbound.has_room(class, interface) {
            return None;
        }
        let (key, counter) = self.ami_mode.exchange.next_packet(group, now.0)?;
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
            expected: map,
            proofs,
            resolvers,
            deadline: None,
        };
        self.ami_mode.group_waits.insert(interface, wait);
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

impl GroupWait {
    /// Marks the packet as having left at `now`, if `frame` is it, and
    /// starts the deadline: an upper bound on its airtime, then the slots.
    pub(super) fn left(&mut self, frame: &[u8], now: Millis) {
        if self.deadline.is_some() || frame != self.bytes.as_slice() {
            return;
        }
        let air = &self.air;
        let bound = u64::try_from(air.packet_airtime_bound().as_millis()).unwrap_or(u64::MAX);
        let end = now.0.saturating_add(bound);
        let at = deadline(end, air.slot_ms(), self.expected, air.max_backoff());
        self.deadline = Some(at);
        self.proofs.set_deadline(at);
    }
}

impl Engine {
    /// The interfaces silent at `now`: a group packet has left there and
    /// its deadline hasn't passed.
    pub(super) fn silent_interfaces(&self, now: Millis) -> Vec<InterfaceId> {
        self.ami_mode
            .group_waits
            .iter()
            .filter(|(_, wait)| wait.deadline.is_some_and(|at| now.0 < at))
            .map(|(interface, _)| *interface)
            .collect()
    }

    /// Notes `frame` leaving `interface` at `now`: if it is the group packet
    /// waiting there, its deadline starts.
    pub(super) fn group_frame_left(&mut self, interface: InterfaceId, frame: &[u8], now: Millis) {
        if let Some(wait) = self.ami_mode.group_waits.get_mut(&interface) {
            wait.left(frame, now);
        }
    }

    /// Takes `packet` if it is a group proof of the packet that left
    /// `interface` and still waits there: true if so. Each spends a check
    /// from the proofs' signature budgets first (D62), and one that proves
    /// an expected member settles its receipt.
    pub(super) fn take_group_proof(
        &mut self,
        packet: &Packet<'_>,
        interface: InterfaceId,
        now: Millis,
    ) -> bool {
        if packet.payload.len() != GROUP_PROOF_PAYLOAD_LEN {
            return false;
        }
        let Some(wait) = self.ami_mode.group_waits.get(&interface) else {
            return false;
        };
        // A proof can't come before the packet it proves has left, so the
        // wait's own deadline, unset until then, is all the timing needed.
        if wait.proofs.hash().first_chunk::<16>() != Some(packet.destination.as_bytes()) {
            return false;
        }
        // The arrival interface's budget first, so one interface's junk
        // can't spend the node's proofs budget for the others.
        let admitted = self.budget.allow(interface, Flow::Anonymous, now)
            && self.router.admit_proof_verification(interface, now);
        let wait = self.ami_mode.group_waits.get_mut(&interface);
        if let Some(wait) = wait.filter(|_| admitted)
            && let Some(member) = wait.proofs.take(now.0, packet.payload)
            && let Some((resolver, _)) = wait.resolvers.remove(&member)
        {
            resolver.delivered();
        }
        true
    }

    /// Settles each group packet whose deadline has passed by `now`: each
    /// expected member not proven is marked missed, and gets a copy that
    /// settles its receipt. One that hasn't left within the queue wait
    /// ends as well, and its members get copies, but aren't marked missed.
    pub(super) fn settle_group_waits(&mut self, now: Millis) {
        let stuck_at = |wait: &GroupWait| wait.queued_at.saturating_add(QUEUE_WAIT_MAX.0);
        let due: Vec<InterfaceId> = self
            .ami_mode
            .group_waits
            .iter()
            .filter(|(_, wait)| wait.deadline.unwrap_or(stuck_at(wait)) <= now.0)
            .map(|(interface, _)| *interface)
            .collect();
        for interface in due {
            let Some(mut wait) = self.ami_mode.group_waits.remove(&interface) else {
                continue;
            };
            let left = wait.deadline.is_some();
            for member in wait.proofs.missed() {
                if left {
                    self.ami_mode.exchange.missed(&wait.group, &member, now.0);
                }
                if let Some((resolver, identity)) = wait.resolvers.remove(&member) {
                    let copy = (&member, &identity, wait.class);
                    self.send_copy(copy, &wait.payload, resolver, now);
                }
            }
        }
    }

    /// A single-packet copy of `payload` to `to`, sealed for `identity`,
    /// whose proof settles `resolver`. With no way to send it, `resolver`
    /// goes, and its receipt is unconfirmed.
    fn send_copy(
        &mut self,
        (to, identity, class): (&Destination, &IdentityPublic, Priority),
        payload: &[u8],
        resolver: ReceiptResolver,
        now: Millis,
    ) {
        let Ok((interface, next_hop)) = self.usable_route(to, class, now) else {
            return;
        };
        if let Ok(hash) = self.send_single(to, identity, next_hop, class, payload, interface) {
            self.receipts.expect(hash, *identity, resolver, now);
        }
    }

    /// When the next group packet's deadline passes, or one still queued
    /// reaches the end of the queue wait.
    pub(super) fn group_waits_wake(&self) -> u64 {
        self.ami_mode
            .group_waits
            .values()
            .map(|wait| {
                wait.deadline
                    .unwrap_or(wait.queued_at.saturating_add(QUEUE_WAIT_MAX.0))
            })
            .min()
            .unwrap_or(u64::MAX)
    }
}
