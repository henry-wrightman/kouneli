//! A sender's group packet, from its queue to its deadline (ADR 0016
//! decision 5, D93).
//!
//! **Handover.** Once the engine hands the packet to its driver, the
//! interface is silent: the engine hands out nothing more there.
//!
//! **Air report.** The driver reports when the packet ended on the air
//! (`Engine::frame_sent`), and the deadline counts from then: a slot per
//! expected member, the longest backoff and one more slot. Members time
//! their slots from when they heard it, so the two agree.
//!
//! **Silence.** It lasts from the handover to that deadline.
//!
//! **No report.** A packet not reported within the queue wait never went:
//! the radio's airtime gate refused it, say. Its members get copies, and
//! aren't marked missed.

use std::collections::BTreeMap;

use kouneli_delivery::QUEUE_WAIT_MAX;
use kouneli_mode::{AirTiming, GROUP_PROOF_PAYLOAD_LEN, ProofWait, deadline};
use kouneli_route::Millis;
use kouneli_types::{Destination, GroupId, InterfaceId, Priority, ReceiptResolver};
use kouneli_wire::{IdentityPublic, Packet};

use super::Engine;
use crate::budget::Flow;

/// A group packet waiting to leave, then for its proofs.
#[derive(Debug)]
pub(super) struct GroupWait {
    pub(super) group: GroupId,
    pub(super) class: Priority,
    pub(super) payload: Vec<u8>,
    /// The packet's bytes, to know it as it leaves and as it is reported.
    pub(super) bytes: Vec<u8>,
    /// The interface's timing as the packet was queued, which its slots and
    /// deadline keep.
    pub(super) air: AirTiming,
    /// When it was queued.
    pub(super) queued_at: u64,
    /// When it was handed to the driver.
    pub(super) handed_at: Option<u64>,
    pub(super) expected: u64,
    pub(super) proofs: ProofWait,
    /// Each expected member's receipt, until it is settled, and the identity
    /// it proved, which a copy is sealed for.
    pub(super) resolvers: BTreeMap<Destination, (ReceiptResolver, IdentityPublic)>,
    /// When it stops waiting, once the driver reported it on the air.
    pub(super) deadline: Option<u64>,
}

impl GroupWait {
    /// Whether the interface is silent at `now`: handed over, and the
    /// deadline not yet passed, or not yet known.
    fn silent(&self, now: u64) -> bool {
        self.handed_at.is_some() && self.deadline.is_none_or(|at| now < at)
    }

    /// When it ends: at its deadline, or, unreported, a queue wait after it
    /// was handed over, or queued.
    fn ends_at(&self) -> u64 {
        let since = self.handed_at.unwrap_or(self.queued_at);
        self.deadline
            .unwrap_or(since.saturating_add(QUEUE_WAIT_MAX.0))
    }
}

impl Engine {
    /// Notes that `frame`, handed to `interface`'s driver, ended on the air
    /// at `ended`, by the engine's clock. A driver of an interface with LoRa
    /// timing (D90) reports each frame so; a group packet's deadline counts
    /// from then (D93), and a single packet's proof wait (D97). Any other
    /// frame is ignored.
    pub fn frame_sent(&mut self, interface: InterfaceId, frame: &[u8], ended: Millis) {
        self.receipts.aired(interface, frame, ended);
        let Some(wait) = self.kouneli_mode.group_waits.get_mut(&interface) else {
            return;
        };
        if wait.deadline.is_some() || frame != wait.bytes.as_slice() {
            return;
        }
        // No later than a queue wait after the handover, so a report from a
        // clock gone wrong can't keep the interface silent for good.
        let since = wait.handed_at.unwrap_or(wait.queued_at);
        let ended = ended.0.min(since.saturating_add(QUEUE_WAIT_MAX.0));
        let air = &wait.air;
        let at = deadline(ended, air.slot_ms(), wait.expected, air.max_backoff());
        wait.deadline = Some(at);
        wait.proofs.set_deadline(at);
    }

    /// The interfaces silent at `now`: a group packet has gone to the
    /// driver there and its deadline hasn't passed.
    pub(super) fn silent_interfaces(&self, now: Millis) -> Vec<InterfaceId> {
        self.kouneli_mode
            .group_waits
            .iter()
            .filter(|(_, wait)| wait.silent(now.0))
            .map(|(interface, _)| *interface)
            .collect()
    }

    /// Notes `frame` handed to `interface`'s driver at `now`: if it is the
    /// group packet waiting there, the interface falls silent.
    pub(super) fn group_frame_left(&mut self, interface: InterfaceId, frame: &[u8], now: Millis) {
        if let Some(wait) = self.kouneli_mode.group_waits.get_mut(&interface)
            && wait.handed_at.is_none()
            && frame == wait.bytes.as_slice()
        {
            wait.handed_at = Some(now.0);
        }
    }

    /// Takes `packet` if it is a group proof of the packet waiting on
    /// `interface`: true if so. Each spends one of the arrival interface's
    /// inbound budget, then a check from the proofs' signature budgets
    /// (D62), and one that proves an expected member by the deadline
    /// settles its receipt.
    pub(super) fn take_group_proof(
        &mut self,
        packet: &Packet<'_>,
        interface: InterfaceId,
        now: Millis,
    ) -> bool {
        if packet.payload.len() != GROUP_PROOF_PAYLOAD_LEN {
            return false;
        }
        let Some(wait) = self.kouneli_mode.group_waits.get(&interface) else {
            return false;
        };
        if wait.proofs.hash().first_chunk::<16>() != Some(packet.destination.as_bytes()) {
            return false;
        }
        let admitted = self.budget.allow(interface, Flow::Anonymous, now)
            && self.router.admit_proof_verification(interface, now);
        let wait = self.kouneli_mode.group_waits.get_mut(&interface);
        if let Some(wait) = wait.filter(|_| admitted)
            && let Some(member) = wait.proofs.take(now.0, packet.payload)
            && let Some((resolver, _)) = wait.resolvers.remove(&member)
        {
            resolver.delivered();
        }
        true
    }

    /// Ends each group packet's wait that is over by `now`. Past a reported
    /// deadline, each expected member not proven is marked missed, and gets
    /// a copy that settles its receipt. One never reported on the air gives
    /// its members copies, but doesn't mark them missed.
    pub(super) fn settle_group_waits(&mut self, now: Millis) {
        let due: Vec<InterfaceId> = self
            .kouneli_mode
            .group_waits
            .iter()
            .filter(|(_, wait)| wait.ends_at() <= now.0)
            .map(|(interface, _)| *interface)
            .collect();
        for interface in due {
            let Some(mut wait) = self.kouneli_mode.group_waits.remove(&interface) else {
                continue;
            };
            let aired = wait.deadline.is_some();
            for member in wait.proofs.missed() {
                if aired {
                    self.kouneli_mode
                        .exchange
                        .missed(&wait.group, &member, now.0);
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

    /// When the next group packet's wait ends.
    pub(super) fn group_waits_wake(&self) -> u64 {
        self.kouneli_mode
            .group_waits
            .values()
            .map(GroupWait::ends_at)
            .min()
            .unwrap_or(u64::MAX)
    }
}
