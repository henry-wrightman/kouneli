//! Frames waiting to be sent (decision register D9, D30): the node's own
//! announces first, then one queue per class, drained strictly highest
//! first. Every queue is bounded, and while other interfaces are open no
//! one interface may fill more than three quarters of a queue, so a peer
//! that reads slowly can't stop the node sending to the rest (D33).

use std::collections::VecDeque;

use ami_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use ami_types::{InterfaceId, Priority};

/// The node's own announces waiting: at most this many.
const ANNOUNCES_MAX: usize = 256;

type Frame = (InterfaceId, Vec<u8>);

#[derive(Debug, Default)]
pub(crate) struct Outbound {
    announces: VecDeque<Frame>,
    classes: [VecDeque<Frame>; 5],
    /// Whether more than one interface is open, so each keeps to its share.
    shared: bool,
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

impl Outbound {
    /// Queues one of the node's announces. Returns false if too many are
    /// waiting already.
    pub(crate) fn push_announce(&mut self, frame: Frame) -> bool {
        if !room(&self.announces, ANNOUNCES_MAX, frame.0, self.shared) {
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

    /// Queues a frame in `class`'s queue. Returns false if it is full.
    pub(crate) fn push(&mut self, class: Priority, frame: Frame) -> bool {
        if !self.has_room(class, frame.0) {
            return false;
        }
        let Some(queue) = self.classes.get_mut(usize::from(class.rank())) else {
            return false;
        };
        queue.push_back(frame);
        true
    }

    /// The next frame for an interface that is `ready`: announces first,
    /// then the highest class. Frames for other interfaces keep their place.
    pub(crate) fn pop_where(&mut self, ready: impl Fn(InterfaceId) -> bool) -> Option<Frame> {
        std::iter::once(&mut self.announces)
            .chain(self.classes.iter_mut())
            .find_map(|queue| {
                let at = queue.iter().position(|(interface, _)| ready(*interface))?;
                queue.remove(at)
            })
    }

    /// Drops every frame for `interface`, which has closed.
    pub(crate) fn forget(&mut self, interface: InterfaceId) {
        self.announces.retain(|(id, _)| *id != interface);
        for queue in &mut self.classes {
            queue.retain(|(id, _)| *id != interface);
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.announces
            .len()
            .saturating_add(self.classes.iter().map(VecDeque::len).sum())
    }
}
