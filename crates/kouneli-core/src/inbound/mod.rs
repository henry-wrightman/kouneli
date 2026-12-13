//! Inbound streams (spec §12, decision register D5): one per subscribed
//! aspect, bounded in messages, and bounded together in bytes.
//!
//! When a stream is full, the message to drop is chosen from those queued
//! and the arriving one: the lowest class present, the oldest within it. A
//! lower class never displaces a higher one, nothing is evicted unless that
//! makes room, and every drop is counted. A stream yields higher classes
//! first, then arrival order. A stream ends when its last handle is dropped.
//!
//! `recv` waits with Tokio's `Notify`, which needs no runtime, so it works on
//! any executor (ADR 0003).

mod stream;

use std::collections::BTreeMap;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use kouneli_types::{AnnounceDataError, Aspect, Destination, IdentityHash, Priority};
use kouneli_wire::NameHash;
use tokio::sync::Notify;

use crate::InboundConfig;
use crate::announces::{Announces, Heard, Hub};
use stream::Stream;

/// A message taken from a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct InboundMessage {
    /// The sender, when Kouneli has authenticated it. Single packets are
    /// anonymous (D22), so this is `None` until links identify their
    /// initiator; applications that need the sender sign their payloads.
    pub from: Option<IdentityHash>,
    /// The class the sender gave it (decision register D9).
    pub class: Priority,
    /// The payload.
    pub payload: Bytes,
}

/// Every stream on a node, shared by the node and its backend, which hands
/// received messages to [`Inboxes::deliver`] and verified announces to
/// [`Inboxes::hear_announce`]. Announce streams are bounded apart.
#[derive(Clone, Debug)]
pub struct Inboxes {
    shared: Arc<Shared>,
    announces: Arc<Hub>,
}

/// One subscriber's handle to a stream. Handles to one aspect share it, and
/// the stream ends when the last is dropped.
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

impl Inboxes {
    /// No streams yet, holding what `config` allows once there are.
    #[must_use]
    pub fn new(config: InboundConfig) -> Self {
        Self {
            shared: Arc::new(Shared {
                config,
                state: Mutex::new(State::default()),
            }),
            announces: Arc::default(),
        }
    }

    /// A handle to the stream for `destination`, `aspect`'s destination,
    /// made with its configured capacity if it doesn't exist yet.
    #[must_use]
    pub fn stream(&self, destination: Destination, aspect: &Aspect) -> Inbound {
        let capacity = self.shared.config.capacity(aspect);
        let mut state = self.shared.lock();
        let stream = state
            .streams
            .entry(destination)
            .or_insert_with(|| Stream::new(capacity));
        stream.handles = stream.handles.saturating_add(1);
        Inbound {
            shared: Arc::clone(&self.shared),
            destination,
            notify: Arc::clone(&stream.notify),
        }
    }

    /// Hands a received message to its stream, dropping by the section 12
    /// rule if the stream or the byte budget is full. The payload is copied,
    /// so the budget counts exactly what is held. Returns whether the message
    /// was queued: false if no stream has that destination, the node has
    /// closed, or the arriving message was the one dropped.
    pub fn deliver(
        &self,
        destination: &Destination,
        from: Option<IdentityHash>,
        class: Priority,
        payload: &[u8],
    ) -> bool {
        let total = self.shared.config.total_bytes();
        let mut guard = self.shared.lock();
        let state = &mut *guard;
        if state.closed {
            return false;
        }
        let Some(stream) = state.streams.get_mut(destination) else {
            return false;
        };
        let held_elsewhere = state.bytes.saturating_sub(stream.bytes());
        let room = total.saturating_sub(held_elsewhere);
        let mut wake = None;
        if stream.admit(class, payload.len(), room) {
            let message = InboundMessage {
                from,
                class,
                payload: Bytes::copy_from_slice(payload),
            };
            stream.push(message);
            wake = Some(Arc::clone(&stream.notify));
        }
        state.bytes = held_elsewhere.saturating_add(stream.bytes());
        drop(guard);
        // Woken after the lock is released: an executor may poll inside
        // `wake()`, and that poll takes the lock again.
        let Some(notify) = wake else {
            return false;
        };
        notify.notify_waiters();
        true
    }

    /// A handle to `aspect`'s announce stream, made if it doesn't exist yet.
    ///
    /// # Errors
    ///
    /// [`AnnounceDataError::TooManyStreams`] for a new stream when the node
    /// has 16 already.
    pub fn announces(&self, aspect: &Aspect) -> Result<Announces, AnnounceDataError> {
        self.announces.open(aspect)
    }

    /// Hands a verified announce for `name` from another node to its
    /// stream, if one is open and it is later than the last delivered for
    /// `destination`. `data` is what the application gets, copied. Returns
    /// whether it was queued.
    pub fn hear_announce(
        &self,
        name: &NameHash,
        destination: Destination,
        identity: IdentityHash,
        emission_time: u64,
        data: &[u8],
    ) -> bool {
        let heard = Heard {
            destination,
            identity,
            emission_time,
            data,
        };
        self.announces.hear(name, heard)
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
        let waiters: Vec<Arc<Notify>> = state
            .streams
            .values()
            .map(|stream| Arc::clone(&stream.notify))
            .collect();
        drop(state);
        // Woken after the lock is released, as in `deliver`.
        for notify in waiters {
            notify.notify_waiters();
        }
        self.announces.close();
    }
}

impl Shared {
    /// The state, even if a thread panicked holding it: it stays consistent
    /// because every change is made under one lock.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What one look at a stream found.
enum Polled {
    Message(InboundMessage),
    Empty,
    Ended,
}

impl Inbound {
    /// The next message, without waiting: higher classes first, then
    /// arrival order.
    pub fn try_recv(&self) -> Option<InboundMessage> {
        match self.poll() {
            Polled::Message(message) => Some(message),
            Polled::Empty | Polled::Ended => None,
        }
    }

    /// The next message, waiting for one. Once the node has closed, returns
    /// what is still queued, then `None`.
    pub async fn recv(&self) -> Option<InboundMessage> {
        loop {
            let mut notified = pin!(self.notify.notified());
            notified.as_mut().enable();
            match self.poll() {
                Polled::Message(message) => return Some(message),
                Polled::Ended => return None,
                Polled::Empty => notified.await,
            }
        }
    }

    /// Takes a message, or says whether the stream is empty or has ended,
    /// under one lock so a close can't slip between the two.
    fn poll(&self) -> Polled {
        let mut state = self.shared.lock();
        let popped = state
            .streams
            .get_mut(&self.destination)
            .and_then(Stream::pop);
        match popped {
            Some(message) => {
                state.bytes = state.bytes.saturating_sub(message.payload.len());
                Polled::Message(message)
            }
            None if state.closed => Polled::Ended,
            None => Polled::Empty,
        }
    }

    /// Messages queued in this stream.
    #[must_use]
    pub fn len(&self) -> usize {
        self.with_stream(Stream::len)
    }

    /// Whether this stream has nothing queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Messages this stream has dropped.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.with_stream(|stream| stream.dropped)
    }

    fn with_stream<T: Default>(&self, read: impl FnOnce(&Stream) -> T) -> T {
        self.shared
            .lock()
            .streams
            .get(&self.destination)
            .map(read)
            .unwrap_or_default()
    }
}

impl Drop for Inbound {
    /// Ends the stream, freeing what it holds, once no handle is left.
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        let Some(stream) = state.streams.get_mut(&self.destination) else {
            return;
        };
        stream.handles = stream.handles.saturating_sub(1);
        if stream.handles == 0 {
            let freed = stream.bytes();
            state.streams.remove(&self.destination);
            state.bytes = state.bytes.saturating_sub(freed);
        }
    }
}
