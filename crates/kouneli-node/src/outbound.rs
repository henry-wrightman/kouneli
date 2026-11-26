//! Frames waiting to be sent (decision register D9, D30, D70): the node's
//! own announces first, then `control`, then the other classes, which share
//! each interface's sending by weight (spec §11, [`ClassShares`]). Every
//! queue is bounded, and while other interfaces are open no
//! one interface may fill more than three quarters of a queue, so a peer
//! that reads slowly can't stop the node sending to the rest (D33).
//!
//! An interface configured for amateur use takes nothing encrypted (spec §7,
//! CRYPTO-1, D65). Every frame the node queues passes through here, so this
//! is where it is refused, whoever queued it; relayed announces, which the
//! router queues, are checked with the same test as they leave.

use std::collections::{BTreeSet, VecDeque};

use kouneli_types::limits::{MTU, OUTBOUND_QUEUE_PER_CLASS};
use kouneli_types::{InterfaceId, Priority};
use kouneli_wire::Packet;

use crate::class_shares::ClassShares;

/// The node's own announces waiting: at most this many.
const ANNOUNCES_MAX: usize = 256;

type Frame = (InterfaceId, Vec<u8>);

#[derive(Debug, Default)]
pub(crate) struct Outbound {
    announces: VecDeque<Frame>,
    classes: [VecDeque<Frame>; 5],
    /// Whether more than one interface is open, so each keeps to its share.
    shared: bool,
    /// Open interfaces that refuse encrypted frames.
    plain_only: BTreeSet<InterfaceId>,
    /// Frames refused for carrying encryption to one of them.
    refused_encrypted: u64,
    /// Each interface's credit among the weighted classes.
    shares: ClassShares,
}

/// Whether `queue`, of `capacity`, can take another frame for `interface`.
fn room(queue: &VecDeque<Frame>, capacity: usize, interface: InterfaceId, shared: bool) -> bool {
    if queue.len() >= capacity {
        return false;
    }
    if !shared {
        return true;
    }
    let share = capacity.saturating_sub(capacity / 4);
    queue.iter().filter(|(id, _)| *id == interface).count() < share
}

/// Whether a frame carries, sets up or announces encrypted traffic. One that
/// doesn't parse counts as encrypted, since nothing can tell.
fn encrypted(bytes: &[u8]) -> bool {
    Packet::parse(bytes, MTU).map_or(true, |packet| packet.flags.carries_encryption())
}

impl Outbound {
    /// Sets whether `interface` takes encrypted frames. Refusing them drops
    /// any already waiting for it, and counts them.
    pub(crate) fn set_encryption_allowed(&mut self, interface: InterfaceId, allowed: bool) {
        if allowed {
            self.plain_only.remove(&interface);
            return;
        }
        self.plain_only.insert(interface);
        let mut dropped = 0_u64;
        for queue in std::iter::once(&mut self.announces).chain(self.classes.iter_mut()) {
            queue.retain(|(id, bytes)| {
                let keep = *id != interface || !encrypted(bytes);
                dropped = dropped.saturating_add(u64::from(!keep));
                keep
            });
        }
        self.refused_encrypted = self.refused_encrypted.saturating_add(dropped);
    }

    /// Whether `interface` takes encrypted frames.
    pub(crate) fn encryption_allowed(&self, interface: InterfaceId) -> bool {
        !self.plain_only.contains(&interface)
    }

    /// Frames refused so far for carrying encryption to an interface that
    /// takes none.
    pub(crate) const fn refused_encrypted(&self) -> u64 {
        self.refused_encrypted
    }

    /// Whether `frame` may go to its interface, counting it if not. Frames
    /// that don't pass through the queues, such as relayed announces, are
    /// checked with this as they leave.
    pub(crate) fn permitted(&mut self, frame: &Frame) -> bool {
        let refused = self.plain_only.contains(&frame.0) && encrypted(&frame.1);
        if refused {
            self.count_refused();
        }
        !refused
    }

    /// Counts a frame not sent because its interface takes nothing
    /// encrypted.
    pub(crate) const fn count_refused(&mut self) {
        self.refused_encrypted = self.refused_encrypted.saturating_add(1);
    }

    /// Queues one of the node's announces. Returns false if too many are
    /// waiting already, or it may not go to its interface.
    pub(crate) fn push_announce(&mut self, frame: Frame) -> bool {
        if !self.permitted(&frame) || !room(&self.announces, ANNOUNCES_MAX, frame.0, self.shared) {
            return false;
        }
        self.announces.push_back(frame);
        true
    }

    /// Sets whether more than one interface is open.
    pub(crate) fn set_shared(&mut self, shared: bool) {
        self.shared = shared;
    }

    /// Whether `class`'s queue can take another frame for `interface`.
    pub(crate) fn has_room(&self, class: Priority, interface: InterfaceId) -> bool {
        self.classes
            .get(usize::from(class.rank()))
            .is_some_and(|queue| room(queue, OUTBOUND_QUEUE_PER_CLASS, interface, self.shared))
    }

    /// Frames waiting in `class`'s queue for `interface`.
    pub(crate) fn queued(&self, class: Priority, interface: InterfaceId) -> usize {
        self.classes
            .get(usize::from(class.rank()))
            .map_or(0, |queue| {
                queue.iter().filter(|(id, _)| *id == interface).count()
            })
    }

    /// Queues a frame in `class`'s queue. Returns false if it is full, or
    /// the frame may not go to its interface.
    pub(crate) fn push(&mut self, class: Priority, frame: Frame) -> bool {
        if !self.permitted(&frame) || !self.has_room(class, frame.0) {
            return false;
        }
        let Some(queue) = self.classes.get_mut(usize::from(class.rank())) else {
            return false;
        };
        queue.push_back(frame);
        true
    }

    /// The next frame for an interface that is `ready`: the node's own
    /// announces first, then `control`, then the weighted classes by that
    /// interface's credit (D70). Frames for other interfaces keep their
    /// place. Once an interface has no weighted frame left, its credit is
    /// forgotten, so the next burst starts a fresh round, highest class
    /// first, rather than from credit left long ago.
    pub(crate) fn pop_where(&mut self, ready: impl Fn(InterfaceId) -> bool) -> Option<Frame> {
        let strict = std::iter::once(&mut self.announces).chain(self.classes.iter_mut().take(1));
        for queue in strict {
            if let Some(at) = queue.iter().position(|(interface, _)| ready(*interface)) {
                return queue.remove(at);
            }
        }
        let weighted = self.classes.get(1..)?;
        let interface = weighted.iter().find_map(|queue| {
            queue
                .iter()
                .find(|(interface, _)| ready(*interface))
                .map(|(interface, _)| *interface)
        })?;
        let waiting: [Option<usize>; 4] = core::array::from_fn(|class| {
            let queue = weighted.get(class)?;
            let (_, bytes) = queue.iter().find(|(id, _)| *id == interface)?;
            Some(bytes.len())
        });
        let class = self.shares.pick(interface, waiting)?;
        let queue = self.classes.get_mut(class.saturating_add(1))?;
        let at = queue.iter().position(|(id, _)| *id == interface)?;
        let frame = queue.remove(at)?;
        let more = self.classes.iter().skip(1).flatten();
        if !more.clone().any(|(id, _)| *id == interface) {
            self.shares.forget(interface);
        }
        Some(frame)
    }

    /// Drops every frame for `interface`, which has closed, and whether it
    /// refused encryption.
    pub(crate) fn forget(&mut self, interface: InterfaceId) {
        self.plain_only.remove(&interface);
        self.shares.forget(interface);
        self.announces.retain(|(id, _)| *id != interface);
        for queue in &mut self.classes {
            queue.retain(|(id, _)| *id != interface);
        }
    }

    /// Drops the frames waiting in `class`'s queue that `matches`, such as
    /// a held message's attempt once it is settled (ADR 0012).
    pub(crate) fn withdraw(&mut self, class: Priority, matches: impl Fn(&[u8]) -> bool) {
        if let Some(queue) = self.classes.get_mut(usize::from(class.rank())) {
            queue.retain(|(_, bytes)| !matches(bytes));
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.announces
            .len()
            .saturating_add(self.classes.iter().map(VecDeque::len).sum())
    }
}

#[cfg(test)]
mod tests {
    use kouneli_types::{Destination, InterfaceId, Priority};
    use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

    use super::Outbound;

    const MARKED: InterfaceId = InterfaceId::new(1);
    const OTHER: InterfaceId = InterfaceId::new(2);

    fn sealed() -> Vec<u8> {
        Packet {
            flags: Flags {
                context_flag: false,
                propagation: Propagation::Broadcast,
                destination_type: DestinationType::Single,
                packet_type: PacketType::Data,
            },
            hops: 0,
            transport_id: None,
            destination: Destination::from_bytes([3; 16]),
            context: 0,
            payload: &[7; 40],
        }
        .encode(kouneli_types::limits::MTU)
        .unwrap_or_default()
    }

    #[test]
    fn marking_one_interface_leaves_the_others_frames_queued() {
        let mut outbound = Outbound::default();
        outbound.set_shared(true);
        for interface in [MARKED, OTHER] {
            assert!(outbound.push(Priority::Payment, (interface, sealed())));
        }
        outbound.set_encryption_allowed(MARKED, false);
        assert_eq!(outbound.refused_encrypted(), 1);
        assert_eq!(outbound.queued(Priority::Payment, MARKED), 0);
        assert_eq!(outbound.queued(Priority::Payment, OTHER), 1);
        // Allowed again, it takes them.
        outbound.set_encryption_allowed(MARKED, true);
        assert!(outbound.push(Priority::Payment, (MARKED, sealed())));
    }
}
