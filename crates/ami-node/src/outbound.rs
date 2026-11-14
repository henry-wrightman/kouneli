//! Frames waiting to be sent (decision register D9, D30): the node's own
//! announces first, then one queue per class, drained strictly highest
//! first. Every queue is bounded.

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
}

impl Outbound {
    /// Queues one of the node's announces. Returns false if too many are
    /// waiting already.
    pub(crate) fn push_announce(&mut self, frame: Frame) -> bool {
        if self.announces.len() >= ANNOUNCES_MAX {
            return false;
        }
        self.announces.push_back(frame);
        true
    }

    /// Whether `class`'s queue has room for another frame.
    pub(crate) fn has_room(&self, class: Priority) -> bool {
        self.classes
            .get(usize::from(class.rank()))
            .is_some_and(|queue| queue.len() < OUTBOUND_QUEUE_PER_CLASS)
    }

    /// Queues a frame in `class`'s queue. Returns false if it is full.
    pub(crate) fn push(&mut self, class: Priority, frame: Frame) -> bool {
        let Some(queue) = self.classes.get_mut(usize::from(class.rank())) else {
            return false;
        };
        if queue.len() >= OUTBOUND_QUEUE_PER_CLASS {
            return false;
        }
        queue.push_back(frame);
        true
    }

    /// The next frame: announces first, then the highest class.
    pub(crate) fn pop(&mut self) -> Option<Frame> {
        self.announces
            .pop_front()
            .or_else(|| self.classes.iter_mut().find_map(VecDeque::pop_front))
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
