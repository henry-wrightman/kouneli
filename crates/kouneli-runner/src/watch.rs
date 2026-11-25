//! A view of a running node for tools such as `kounelid`'s control socket
//! (decision register D36, D41): its API, its counters and its stopping,
//! without keeping it alive.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use kouneli_core::{Kouneli, Aspect, Backend as _, Destination};
use kouneli_node::Engine;

use crate::node::Shared;
use crate::{Backend, NetworkHandle};

/// A view of a running [`crate::Node`]. Cheap to clone. Unlike the node, it
/// doesn't keep the node running: once the node is dropped or shut down,
/// [`NodeWatch::unless_stopped`] returns `None`.
#[derive(Clone, Debug)]
pub struct NodeWatch {
    pub(crate) network: Arc<Kouneli<Backend>>,
    pub(crate) shared: Arc<Shared>,
}

impl NodeWatch {
    /// The section 12 API.
    #[must_use]
    pub fn network(&self) -> NetworkHandle {
        NetworkHandle(Arc::clone(&self.network))
    }

    /// The node's destination for `aspect`, as [`crate::Node::register`].
    pub fn register(&self, aspect: &Aspect) -> Destination {
        self.network.backend().register(aspect)
    }

    /// Runs `look` on the engine, as [`crate::Node::inspect`]. `look` must
    /// not call back into the node or this watch: that waits for the lock
    /// `look` holds, and never gets it.
    pub fn inspect<R>(&self, look: impl FnOnce(&Engine) -> R) -> R {
        look(&self.network.backend().engine())
    }

    /// Interfaces open.
    #[must_use]
    pub fn interfaces(&self) -> usize {
        self.shared.interfaces.load(Ordering::Acquire)
    }

    /// The addresses the node is listening on, as bound.
    #[must_use]
    pub fn listening(&self) -> Vec<std::net::SocketAddr> {
        self.shared.listening()
    }

    /// Interfaces closed at once because routing had no room or their ID
    /// was in use.
    #[must_use]
    pub fn interfaces_refused(&self) -> u64 {
        self.shared.interfaces_refused.load(Ordering::Relaxed)
    }

    /// Frames lost because their interface closed as they were handed over.
    #[must_use]
    pub fn frames_dropped(&self) -> u64 {
        self.shared.frames_dropped.load(Ordering::Relaxed)
    }

    /// Writes of the emission-time file that failed (D58). While one is
    /// failing, the node sends nothing.
    #[must_use]
    pub fn emission_writes_failed(&self) -> u64 {
        crate::emission::writes_failed(&self.shared.emission)
    }

    /// Whether the node has stopped, by shutdown, by being dropped, or
    /// because its driver ended.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.shared.is_stopped()
    }

    /// Frames handed to interfaces, and frames taken from them, as
    /// [`crate::Node::traffic`].
    #[must_use]
    pub fn traffic(&self) -> (u64, u64) {
        (
            self.shared.frames_sent.load(Ordering::Relaxed),
            self.shared.frames_received.load(Ordering::Relaxed),
        )
    }

    /// Runs `future` unless the node stops first, returning `None` if it
    /// does.
    pub async fn unless_stopped<F: Future>(&self, future: F) -> Option<F::Output> {
        self.shared.unless_stopped(future).await
    }
}
