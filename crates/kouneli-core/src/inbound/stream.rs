//! One stream's queues and the section 12 drop rule.

use std::collections::VecDeque;
use std::sync::Arc;

use kouneli_types::Priority;
use tokio::sync::Notify;

use super::InboundMessage;

#[derive(Debug)]
pub(super) struct Stream {
    capacity: usize,
    /// One queue per class, highest first.
    queues: [VecDeque<InboundMessage>; 5],
    bytes: usize,
    pub(super) dropped: u64,
    pub(super) handles: usize,
    pub(super) notify: Arc<Notify>,
}

impl Stream {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            queues: Default::default(),
            bytes: 0,
            dropped: 0,
            handles: 0,
            notify: Arc::new(Notify::new()),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.queues.iter().map(VecDeque::len).sum()
    }

    pub(super) const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Makes room for a message of `class` and `len` bytes, given `room`
    /// bytes this stream may hold. Evicts the oldest of the lowest class, no
    /// higher than `class`, only if that is enough; otherwise the arrival is
    /// the one dropped. Returns whether to queue it. Counts every drop.
    pub(super) fn admit(&mut self, class: Priority, len: usize, room: usize) -> bool {
        if !self.can_make_room(class, len, room) {
            self.dropped = self.dropped.saturating_add(1);
            return false;
        }
        while self.len() >= self.capacity || self.bytes.saturating_add(len) > room {
            let Some(evicted) = self.evict_lowest() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(evicted.payload.len());
            self.dropped = self.dropped.saturating_add(1);
        }
        true
    }

    /// Whether evicting every message no higher than `class` would fit one
    /// more of `len` bytes. Evicting more only ever helps, so if this holds,
    /// evicting lowest and oldest first stops as soon as there is room.
    fn can_make_room(&self, class: Priority, len: usize, room: usize) -> bool {
        let (count, bytes) =
            self.evictable(class)
                .flatten()
                .fold((0_usize, 0_usize), |(count, bytes), message| {
                    (
                        count.saturating_add(1),
                        bytes.saturating_add(message.payload.len()),
                    )
                });
        let left = self.len().saturating_sub(count);
        let held = self.bytes.saturating_sub(bytes);
        left < self.capacity && held.saturating_add(len) <= room
    }

    /// The queues of `class` and lower, lowest first.
    fn evictable(&self, class: Priority) -> impl Iterator<Item = &VecDeque<InboundMessage>> {
        let rank = usize::from(class.rank());
        self.queues.iter().skip(rank).rev()
    }

    fn evict_lowest(&mut self) -> Option<InboundMessage> {
        self.queues
            .iter_mut()
            .rev()
            .find(|queue| !queue.is_empty())?
            .pop_front()
    }

    pub(super) fn push(&mut self, message: InboundMessage) {
        let len = message.payload.len();
        if let Some(queue) = self.queues.get_mut(usize::from(message.class.rank())) {
            queue.push_back(message);
            self.bytes = self.bytes.saturating_add(len);
        }
    }

    pub(super) fn pop(&mut self) -> Option<InboundMessage> {
        let message = self.queues.iter_mut().find_map(VecDeque::pop_front)?;
        self.bytes = self.bytes.saturating_sub(message.payload.len());
        Some(message)
    }
}
