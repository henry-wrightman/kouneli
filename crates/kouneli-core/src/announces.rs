//! Announce streams (spec §12, ADR 0018 decision 3, D125): one per aspect,
//! at most 16, each holding 256 announces, bounded apart from the message
//! streams. An announce is queued only if it is later, by emission time,
//! than the last delivered for its destination: the last the application
//! took, remembered for 4,096 destinations, forgetting the one updated
//! longest ago. A newer announce for a destination already queued replaces
//! it in place, and an older one or a copy is refused. A full stream drops
//! its oldest and counts it. An announce dropped, or left when the last
//! handle goes, was never delivered, so a copy of it may come again.

use std::collections::{BTreeMap, VecDeque};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use kouneli_types::limits::{
    ANNOUNCE_DESTINATIONS_REMEMBERED, ANNOUNCE_STREAM_CAPACITY, ANNOUNCE_STREAMS_MAX,
};
use kouneli_types::{AnnounceDataError, Aspect, Destination, IdentityHash};
use kouneli_wire::{NAME_HASH_LEN, NameHash};
use tokio::sync::Notify;

/// An announce heard for an aspect a stream is open for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HeardAnnounce {
    /// The destination announced.
    pub destination: Destination,
    /// The identity whose key signed it.
    pub identity: IdentityHash,
    /// When it was made, in Unix seconds, signed (spec §8).
    pub emission_time: u64,
    /// The application's bytes, Kouneli mode's field stripped. Kouneli
    /// checked only that `identity`'s key signed them.
    pub data: Bytes,
}

type Name = [u8; NAME_HASH_LEN];

/// Every announce stream on a node, and the last delivered per destination.
#[derive(Debug, Default)]
pub(crate) struct Hub {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    streams: BTreeMap<Name, Queue>,
    marks: Marks,
    closed: bool,
}

#[derive(Debug, Default)]
struct Queue {
    held: VecDeque<HeardAnnounce>,
    dropped: u64,
    handles: usize,
    notify: Arc<Notify>,
}

/// The emission time last delivered per destination, and when each was
/// last updated, so the one updated longest ago is forgotten first.
#[derive(Debug, Default)]
struct Marks {
    latest: BTreeMap<Destination, (u64, u64)>,
    by_update: BTreeMap<u64, Destination>,
    updates: u64,
}

impl Marks {
    fn is_later(&self, destination: &Destination, time: u64) -> bool {
        self.latest
            .get(destination)
            .is_none_or(|(last, _)| time > *last)
    }

    fn record(&mut self, destination: Destination, time: u64) {
        let update = self.updates;
        self.updates = self.updates.saturating_add(1);
        if let Some((_, old)) = self.latest.insert(destination, (time, update)) {
            self.by_update.remove(&old);
        }
        self.by_update.insert(update, destination);
        if self.latest.len() > ANNOUNCE_DESTINATIONS_REMEMBERED
            && let Some((_, oldest)) = self.by_update.pop_first()
        {
            self.latest.remove(&oldest);
        }
    }
}

impl Queue {
    /// Queues `heard`, replacing one waiting for its destination only if
    /// it is newer, and returns whether it did. The data is copied only
    /// once it is queued.
    fn push(&mut self, heard: &Heard<'_>) -> bool {
        let mut queued = self.held.iter_mut();
        if let Some(waiting) = queued.find(|w| w.destination == heard.destination) {
            let newer = heard.emission_time > waiting.emission_time;
            if newer {
                *waiting = heard.copied();
            }
            return newer;
        }
        if self.held.len() >= ANNOUNCE_STREAM_CAPACITY {
            self.held.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.held.push_back(heard.copied());
        true
    }
}

impl Hub {
    /// The state, even if a thread panicked holding it: every change is
    /// made under one lock, so it stays consistent.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn open(self: &Arc<Self>, aspect: &Aspect) -> Result<Announces, AnnounceDataError> {
        let name = *NameHash::of(aspect).as_bytes();
        let mut state = self.lock();
        if !state.streams.contains_key(&name) && state.streams.len() >= ANNOUNCE_STREAMS_MAX {
            return Err(AnnounceDataError::TooManyStreams);
        }
        let queue = state.streams.entry(name).or_default();
        queue.handles = queue.handles.saturating_add(1);
        Ok(Announces {
            hub: Arc::clone(self),
            name,
            notify: Arc::clone(&queue.notify),
        })
    }

    pub(crate) fn hear(&self, name: &NameHash, heard: Heard<'_>) -> bool {
        let mut guard = self.lock();
        let state = &mut *guard;
        let Some(queue) = state.streams.get_mut(name.as_bytes()) else {
            return false;
        };
        let later = state
            .marks
            .is_later(&heard.destination, heard.emission_time);
        if state.closed || !later {
            return false;
        }
        if !queue.push(&heard) {
            return false;
        }
        let notify = Arc::clone(&queue.notify);
        drop(guard);
        // Woken after the lock is released: an executor may poll inside
        // `wake()`, and that poll takes the lock again.
        notify.notify_waiters();
        true
    }

    pub(crate) fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        let waiters: Vec<Arc<Notify>> = state
            .streams
            .values()
            .map(|queue| Arc::clone(&queue.notify))
            .collect();
        drop(state);
        for notify in waiters {
            notify.notify_waiters();
        }
    }
}

/// An announce as the backend hands it over, its data borrowed.
pub(crate) struct Heard<'a> {
    pub(crate) destination: Destination,
    pub(crate) identity: IdentityHash,
    pub(crate) emission_time: u64,
    pub(crate) data: &'a [u8],
}

impl Heard<'_> {
    fn copied(&self) -> HeardAnnounce {
        HeardAnnounce {
            destination: self.destination,
            identity: self.identity,
            emission_time: self.emission_time,
            data: Bytes::copy_from_slice(self.data),
        }
    }
}

/// One handle to an aspect's announce stream. Handles to one aspect share
/// it, and the stream ends when the last is dropped.
#[derive(Debug)]
pub struct Announces {
    hub: Arc<Hub>,
    name: Name,
    notify: Arc<Notify>,
}

impl Announces {
    /// The next announce, without waiting, in the order they arrived.
    pub fn try_recv(&self) -> Option<HeardAnnounce> {
        self.poll().ok().flatten()
    }

    /// The next announce, waiting for one. Once the node has closed,
    /// returns what is still held, then `None`.
    pub async fn recv(&self) -> Option<HeardAnnounce> {
        loop {
            let mut notified = pin!(self.notify.notified());
            notified.as_mut().enable();
            match self.poll() {
                Ok(Some(heard)) => return Some(heard),
                Ok(None) => notified.await,
                Err(Ended) => return None,
            }
        }
    }

    /// Takes an announce, delivering it, or says the stream has ended,
    /// under one lock so a close can't slip between the two.
    fn poll(&self) -> Result<Option<HeardAnnounce>, Ended> {
        let mut state = self.hub.lock();
        let popped = state
            .streams
            .get_mut(&self.name)
            .and_then(|queue| queue.held.pop_front());
        if let Some(heard) = &popped {
            state.marks.record(heard.destination, heard.emission_time);
        }
        match popped {
            None if state.closed => Err(Ended),
            popped => Ok(popped),
        }
    }

    /// Announces held in this stream.
    #[must_use]
    pub fn len(&self) -> usize {
        self.with_queue(|queue| queue.held.len())
    }

    /// Whether this stream holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Announces this stream has dropped because it was full.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.with_queue(|queue| queue.dropped)
    }

    fn with_queue<T: Default>(&self, read: impl FnOnce(&Queue) -> T) -> T {
        self.hub
            .lock()
            .streams
            .get(&self.name)
            .map(read)
            .unwrap_or_default()
    }
}

/// The stream has ended: the node closed and nothing is held.
struct Ended;

impl Drop for Announces {
    /// Ends the stream once no handle is left.
    fn drop(&mut self) {
        let mut state = self.hub.lock();
        if let Some(queue) = state.streams.get_mut(&self.name) {
            queue.handles = queue.handles.saturating_sub(1);
            if queue.handles == 0 {
                state.streams.remove(&self.name);
            }
        }
    }
}
