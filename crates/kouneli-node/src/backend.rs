//! The engine behind `kouneli-core`'s backend trait (decision register D29,
//! D30). The engine sits behind a lock; the clock is the caller's, so the
//! simulator can drive it with simulated time.

use std::sync::{Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use kouneli_core::Backend;
use kouneli_route::Millis;
use kouneli_types::{
    AnnounceDataError, Aspect, Destination, GroupId, IdentityHash, LinkQuality, Priority,
    SendError, SendOptions, SendReceipt, Urgency,
};

use crate::Engine;

/// The engine as a backend, with a clock.
pub struct NodeBackend<C> {
    engine: Mutex<Engine>,
    clock: C,
    queued: Option<Box<dyn Fn() + Send + Sync>>,
}

impl<C: Fn() -> Millis + Send + Sync> NodeBackend<C> {
    /// `engine`, reading the time from `clock`.
    pub const fn new(engine: Engine, clock: C) -> Self {
        Self {
            engine: Mutex::new(engine),
            clock,
            queued: None,
        }
    }

    /// Calls `queued` after each send or registration that queued frames,
    /// so the driver knows to take them. The engine's lock is released
    /// first.
    #[must_use]
    pub fn with_notify(mut self, queued: impl Fn() + Send + Sync + 'static) -> Self {
        self.queued = Some(Box::new(queued));
        self
    }

    fn notify(&self) {
        if let Some(queued) = &self.queued {
            queued();
        }
    }

    /// The engine, for the code that drives it: packets in, frames out.
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<C> core::fmt::Debug for NodeBackend<C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("NodeBackend")
    }
}

impl<C: Fn() -> Millis + Send + Sync> Backend for NodeBackend<C> {
    fn local_identity(&self) -> IdentityHash {
        self.engine().identity()
    }

    fn register(&self, aspect: &Aspect) -> Destination {
        let now = (self.clock)();
        let destination = self.engine().register(aspect, now);
        self.notify();
        destination
    }

    fn set_announce_data(&self, aspect: &Aspect, data: Bytes) -> Result<(), AnnounceDataError> {
        let now = (self.clock)();
        let set = self.engine().set_announce_data(aspect, data, now);
        self.notify();
        set
    }

    fn hears_announces(&self, aspect: &Aspect) -> Result<(), AnnounceDataError> {
        self.engine().hears_announces(aspect)
    }

    fn is_local(&self, to: &Destination) -> bool {
        self.engine().is_local(to)
    }

    fn max_payload(&self, _to: &Destination) -> usize {
        self.engine().max_payload()
    }

    fn send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> Result<SendReceipt, SendError> {
        let now = (self.clock)();
        let mut engine = self.engine();
        let before = engine.queued();
        let sent = engine.send(to, class, &payload, now);
        // Every accepted send queues a frame; a refused one may still have
        // queued a link's close.
        let queued = engine.queued() != before;
        drop(engine);
        if queued {
            self.notify();
        }
        sent
    }

    fn send_held(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        options: &SendOptions,
    ) -> Result<SendReceipt, SendError> {
        let now = (self.clock)();
        let hold = Millis(u64::try_from(options.held_for().as_millis()).unwrap_or(u64::MAX));
        let mut engine = self.engine();
        let before = engine.queued();
        let held = engine.send_held(to, class, &payload, hold, now);
        let queued = engine.queued() != before;
        drop(engine);
        if queued {
            self.notify();
        }
        held
    }

    fn send_transfer(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        urgency: Urgency,
    ) -> Result<SendReceipt, SendError> {
        let now = (self.clock)();
        let mut engine = self.engine();
        let before = engine.queued();
        let sent = engine.send_transfer(to, class, &payload, urgency, now);
        let queued = engine.queued() != before;
        drop(engine);
        if queued {
            self.notify();
        }
        sent
    }

    /// Held messages end unconfirmed when the node closes (spec §12).
    fn close(&self) {
        self.engine().abandon_held();
    }

    /// One group packet to the members expected on a LoRa interface and a
    /// copy to every other, or `None` to leave it to one copy each.
    fn send_group(
        &self,
        group: &GroupId,
        members: &[Destination],
        class: Priority,
        payload: &Bytes,
    ) -> Option<Vec<(Destination, Result<SendReceipt, SendError>)>> {
        let now = (self.clock)();
        let mut engine = self.engine();
        let before = engine.queued();
        let results = engine.send_group(group, members, class, payload, now);
        let queued = engine.queued() != before;
        drop(engine);
        if queued {
            self.notify();
        }
        results
    }

    /// The engine keeps the group. The driver is told even if nothing was
    /// queued: keys made now fall due later, so its next wake moved.
    fn group_defined(&self, group: &GroupId, members: &[Destination]) {
        let now = (self.clock)();
        self.engine().define_group(*group, members, now);
        self.notify();
    }

    fn group_forgotten(&self, group: &GroupId) {
        self.engine().forget_group(group);
    }

    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality> {
        self.engine().link_quality(peer)
    }
}
