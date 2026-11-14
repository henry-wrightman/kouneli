//! The engine behind `ami-core`'s backend trait (decision register D29,
//! D30). The engine sits behind a lock; the clock is the caller's, so the
//! simulator can drive it with simulated time.

use std::sync::{Mutex, MutexGuard, PoisonError};

use ami_core::Backend;
use ami_route::Millis;
use ami_types::{Aspect, Destination, IdentityHash, LinkQuality, Priority, SendError, SendReceipt};
use bytes::Bytes;

use crate::Engine;

/// The engine as a backend, with a clock.
pub struct NodeBackend<C> {
    engine: Mutex<Engine>,
    clock: C,
}

impl<C: Fn() -> Millis + Send + Sync> NodeBackend<C> {
    /// `engine`, reading the time from `clock`.
    pub const fn new(engine: Engine, clock: C) -> Self {
        Self {
            engine: Mutex::new(engine),
            clock,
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
        self.engine().register(aspect, now)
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
        self.engine().send(to, class, &payload, now)
    }

    fn link_quality(&self, _peer: &IdentityHash) -> Option<LinkQuality> {
        // Links arrive in a later part of the engine (D30).
        None
    }
}
