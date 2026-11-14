//! Inbound streams (spec §12, decision register D5): one per subscribed
//! aspect, bounded in messages, and bounded together in bytes.
//!
//! When a stream is full, the message to drop is chosen from those queued
//! and the arriving one: the lowest class present, the oldest within it. A
//! lower class never displaces a higher one, and every drop is counted. A
//! stream yields higher classes first, then arrival order.
//!
//! `recv` waits with Tokio's `Notify`, which needs no runtime, so it works on
//! any executor (ADR 0003).

use std::collections::{BTreeMap, VecDeque};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ami_types::{Aspect, Destination, Priority};
use bytes::Bytes;
use tokio::sync::Notify;

use crate::InboundConfig;

/// A message taken from a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct InboundMessage {
    /// The class the sender gave it (decision register D9).
    pub class: Priority,
    /// The payload.
    pub payload: Bytes,
}

/// Every stream on a node, shared by the node and its backend, which hands
/// received messages to [`Inboxes::deliver`].
#[derive(Clone, Debug)]
pub struct Inboxes {
    shared: Arc<Shared>,
}

/// One subscriber's handle to a stream. Handles to one aspect share it.
#[derive(Debug)]
pub struct Inbound {
    shared: Arc<Shared>,
    destination: Destination,
    notify: Arc<Notify>,
}

#[derive(Debug)]
struct Shared {
    config: InboundConfig,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    streams: BTreeMap<Destination, Stream>,
    bytes: usize,
    closed: bool,
}

#[derive(Debug)]
struct Stream {
    capacity: usize,
    /// One queue per class, highest first.
    queues: [VecDeque<Bytes>; 5],
    dropped: u64,
    notify: Arc<Notify>,
}

impl Inboxes {
    /// No streams yet, holding what `config` allows once there are.
    #[must_use]
    pub fn new(config: InboundConfig) -> Self {
        Self {
            shared: Arc::new(Shared {
                config,
                state: Mutex::new(State::default()),
            }),
        }
    }

    /// A handle to the stream for `destination`, `aspect`'s destination,
    /// made with its configured capacity if it doesn't exist yet.
    #[must_use]
    pub fn stream(&self, destination: Destination, aspect: &Aspect) -> Inbound {
        let capacity = self.shared.config.capacity(aspect);
        let mut state = self.shared.lock();
        let stream = state.streams.entry(destination).or_insert_with(|| Stream {
            capacity,
            queues: Default::default(),
            dropped: 0,
            notify: Arc::new(Notify::new()),
        });
        Inbound {
            shared: Arc::clone(&self.shared),
            destination,
            notify: Arc::clone(&stream.notify),
        }
    }

    /// Hands a received message to its stream, dropping by the section 12
    /// rule if the stream or the byte budget is full. Returns false if no
    /// stream has that destination or the node has closed.
    pub fn deliver(&self, destination: &Destination, class: Priority, payload: Bytes) -> bool {
        let total = self.shared.config.total_bytes();
        let mut guard = self.shared.lock();
        let state = &mut *guard;
        if state.closed {
            return false;
        }
        let Some(stream) = state.streams.get_mut(destination) else {
            return false;
        };
        loop {
            let full = stream.len() >= stream.capacity;
            let over = state.bytes.saturating_add(payload.len()) > total;
            if !full && !over {
                state.bytes = state.bytes.saturating_add(payload.len());
                stream.push(class, payload);
                stream.notify.notify_waiters();
                return true;
            }
            stream.dropped = stream.dropped.saturating_add(1);
            let Some(evicted) = stream.evict_for(class) else {
                return true;
            };
            state.bytes = state.bytes.saturating_sub(evicted.len());
        }
    }

    /// Bytes queued across every stream.
    #[must_use]
    pub fn queued_bytes(&self) -> usize {
        self.shared.lock().bytes
    }

    /// Closes every stream: nothing more is delivered, and `recv` returns
    /// what is queued, then `None`.
    pub fn close(&self) {
        let mut state = self.shared.lock();
        state.closed = true;
        for stream in state.streams.values() {
            stream.notify.notify_waiters();
        }
    }
}

impl Shared {
    /// The state, even if a thread panicked holding it: it stays consistent
    /// because every change is made under one lock.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Stream {
    fn len(&self) -> usize {
        self.queues.iter().map(VecDeque::len).sum()
    }

    fn push(&mut self, class: Priority, payload: Bytes) {
        if let Some(queue) = self.queues.get_mut(usize::from(class.rank())) {
            queue.push_back(payload);
        }
    }

    /// Makes room for a message of `class`: removes the oldest of the lowest
    /// class queued, if that class is no higher than `class`. `None` means
    /// the arriving message is the one to drop.
    fn evict_for(&mut self, class: Priority) -> Option<Bytes> {
        let rank = usize::from(class.rank());
        let (lowest, queue) = self
            .queues
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, queue)| !queue.is_empty())?;
        if lowest < rank {
            return None;
        }
        queue.pop_front()
    }

    fn pop(&mut self) -> Option<(Priority, Bytes)> {
        Priority::ALL.into_iter().find_map(|class| {
            let queue = self.queues.get_mut(usize::from(class.rank()))?;
            queue.pop_front().map(|payload| (class, payload))
        })
    }
}

impl Inbound {
    /// The next message, without waiting: higher classes first, then
    /// arrival order.
    pub fn try_recv(&mut self) -> Option<InboundMessage> {
        let mut state = self.shared.lock();
        let (class, payload) = state.streams.get_mut(&self.destination)?.pop()?;
        state.bytes = state.bytes.saturating_sub(payload.len());
        Some(InboundMessage { class, payload })
    }

    /// The next message, waiting for one. Once the node has closed, returns
    /// what is still queued, then `None`.
    pub async fn recv(&mut self) -> Option<InboundMessage> {
        let notify = Arc::clone(&self.notify);
        loop {
            let mut notified = pin!(notify.notified());
            notified.as_mut().enable();
            if let Some(message) = self.try_recv() {
                return Some(message);
            }
            if self.shared.lock().closed {
                return None;
            }
            notified.await;
        }
    }

    /// Messages queued in this stream.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.shared
            .lock()
            .streams
            .get(&self.destination)
            .map_or(0, Stream::len)
    }

    /// Messages this stream has dropped.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.shared
            .lock()
            .streams
            .get(&self.destination)
            .map_or(0, |stream| stream.dropped)
    }
}
