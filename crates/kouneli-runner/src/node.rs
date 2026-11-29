//! The handle an application holds (decision register D33): the section 12
//! API, a way to add interfaces, and shutdown.

use std::collections::BTreeSet;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;

use kouneli_core::Backend as _;
use kouneli_core::{Aspect, Destination, InboundConfig, Inboxes, Kouneli};
use kouneli_iface::{Interface, InterfaceId};
use kouneli_node::{
    Capabilities, Engine, IdentityKeys, Millis, NodeBackend, NodeError, RouterConfig,
};
use tokio::sync::{Notify, mpsc};

use crate::emission::EmissionStore;
use crate::{NetworkHandle, NodeOptions, NodeWatch, clock, drive};

/// The backend a [`Node`] runs: the engine with the process clock.
pub type Backend = NodeBackend<fn() -> Millis>;

/// Interfaces waiting to be added: at most this many.
const ADDING_MAX: usize = 16;

/// What the node, its driver, and its listening and dialling tasks share.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    pub(crate) stopped: AtomicBool,
    /// Wakes the driver.
    pub(crate) wake: Notify,
    /// Wakes every task waiting for the node to stop.
    pub(crate) stopping: Notify,
    pub(crate) interfaces: AtomicUsize,
    pub(crate) interfaces_refused: AtomicU64,
    pub(crate) frames_dropped: AtomicU64,
    pub(crate) frames_sent: AtomicU64,
    pub(crate) frames_received: AtomicU64,
    next_id: AtomicU32,
    /// IDs of interfaces added and not yet closed or refused: at most the
    /// interfaces open plus those waiting to be added.
    live: Mutex<BTreeSet<InterfaceId>>,
    /// Addresses the node listens on: one per call to `listen`.
    listening: Mutex<Vec<std::net::SocketAddr>>,
    /// The emission-time file, if the node keeps one (D58).
    pub(crate) emission: Mutex<Option<EmissionStore>>,
    /// The drivers of each radio opened: one per call to open one (D111).
    pub(crate) radios: Mutex<Vec<kouneli_iface::Drivers>>,
}

impl Shared {
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Runs `future` unless the node stops first.
    pub(crate) async fn unless_stopped<F: Future>(&self, future: F) -> Option<F::Output> {
        let mut stopping = pin!(self.stopping.notified());
        stopping.as_mut().enable();
        if self.is_stopped() {
            return None;
        }
        let mut future = pin!(future);
        poll_fn(|cx| {
            if stopping.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            future.as_mut().poll(cx).map(Some)
        })
        .await
    }

    /// The addresses listened on, as bound.
    pub(crate) fn listening(&self) -> Vec<std::net::SocketAddr> {
        self.listening
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Stops the node's driver and every task waiting on it.
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.wake.notify_one();
        self.stopping.notify_waiters();
    }

    /// A fresh interface ID. IDs are never reused: once all 2^32 are taken,
    /// every further one is the last, and the node refuses interfaces that
    /// repeat an ID.
    pub(crate) fn next_id(&self) -> InterfaceId {
        let taken = self
            .next_id
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1));
        InterfaceId::new(taken.map_or(u32::MAX, |id| id.saturating_add(1)))
    }

    /// Whether interface `id` was added and hasn't closed or been refused.
    pub(crate) fn is_live(&self, id: InterfaceId) -> bool {
        self.live().contains(&id)
    }

    pub(crate) fn forget(&self, id: InterfaceId) {
        self.live().remove(&id);
    }

    pub(crate) fn listening_on(&self, addr: std::net::SocketAddr) {
        self.listening
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(addr);
    }

    pub(crate) fn not_listening_on(&self, addr: std::net::SocketAddr) {
        self.listening
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|bound| *bound != addr);
    }

    fn live(&self) -> MutexGuard<'_, BTreeSet<InterfaceId>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands `interface` to the driver through `adding`.
    pub(crate) fn add(
        &self,
        adding: &mpsc::Sender<Interface>,
        interface: Interface,
    ) -> Result<(), Interface> {
        if self.is_stopped() {
            return Err(interface);
        }
        let id = interface.id();
        let fresh = self.live().insert(id);
        adding.try_send(interface).map_err(|error| {
            if fresh {
                self.forget(id);
            }
            match error {
                mpsc::error::TrySendError::Full(i) | mpsc::error::TrySendError::Closed(i) => i,
            }
        })
    }
}

/// A running node. Dropping it shuts it down: its driver sees it go.
#[derive(Debug)]
pub struct Node {
    network: Arc<Kouneli<Backend>>,
    shared: Arc<Shared>,
    adding: mpsc::Sender<Interface>,
}

impl Node {
    /// Starts a node with `keys`, delivering into streams sized by
    /// `inbound`, on the current Tokio runtime. It keeps announces' emission
    /// times in `store`, so they stay later than the last even after a
    /// restart with the clock behind (spec §8, D58); frames wait until each
    /// new time is stored.
    ///
    /// # Errors
    ///
    /// [`NodeError::Config`] if the routing settings are out of range.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, as Tokio does.
    pub fn start(
        keys: IdentityKeys,
        inbound: InboundConfig,
        store: EmissionStore,
    ) -> Result<Self, NodeError> {
        Self::start_with(keys, inbound, NodeOptions::default(), store)
    }

    /// As [`Node::start`], with `options`.
    ///
    /// # Errors
    ///
    /// [`NodeError::Config`] if the routing settings are out of range.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, as Tokio does.
    pub fn start_with(
        keys: IdentityKeys,
        inbound: InboundConfig,
        options: NodeOptions,
        store: EmissionStore,
    ) -> Result<Self, NodeError> {
        let inboxes = Inboxes::new(inbound);
        let mut router = RouterConfig {
            transport: options.transport.then(|| *keys.public().hash().as_bytes()),
            ..RouterConfig::default()
        };
        router.admission.max_interfaces = options.max_interfaces;
        let mut engine = Engine::new(keys, router, inboxes.clone())?;
        engine.set_prove_deliveries(options.prove_deliveries);
        engine.set_open_links(options.open_links);
        engine.set_proof_wait(Millis(
            u64::try_from(options.proof_wait.as_millis()).unwrap_or(u64::MAX),
        ));
        if let Some(unix) = clock::unix_now() {
            engine.set_unix_time(clock::now(), unix);
        }
        engine.keep_emission_times(store.last());
        if options.kouneli_mode {
            engine.set_kouneli_mode(Capabilities::GROUPS, clock::now());
        }
        let shared = Arc::new(Shared {
            emission: Mutex::new(Some(store)),
            ..Shared::default()
        });
        let waker = Arc::clone(&shared);
        let now: fn() -> Millis = clock::now;
        let backend = NodeBackend::new(engine, now).with_notify(move || waker.wake.notify_one());
        let network = Arc::new(Kouneli::new(backend, inboxes));
        let (adding, added) = mpsc::channel(ADDING_MAX);
        tokio::spawn(drive::drive(
            Arc::clone(&network),
            Arc::clone(&shared),
            added,
        ));
        Ok(Self {
            network,
            shared,
            adding,
        })
    }

    /// The section 12 API.
    #[must_use]
    pub fn network(&self) -> NetworkHandle {
        NetworkHandle(Arc::clone(&self.network))
    }

    /// The node's destination for `aspect`, which it starts accepting and
    /// announcing. Subscribe to the aspect first so nothing is missed.
    pub fn register(&self, aspect: &Aspect) -> Destination {
        self.network.backend().register(aspect)
    }

    /// Whether the node relays and forwards for others.
    #[must_use]
    pub fn is_transport(&self) -> bool {
        self.inspect(Engine::is_transport)
    }

    /// Makes the node relay and forward for others, or stop, while it runs:
    /// an app relays while charging and stops on battery (spec §14, D73).
    pub fn set_transport(&self, on: bool) {
        self.network.backend().engine().set_transport(on);
        self.shared.wake.notify_one();
    }

    /// Whether the node has a path to `to` now, for tools and tests that
    /// wait for an announce.
    #[must_use]
    pub fn knows_path(&self, to: &Destination) -> bool {
        self.inspect(|engine| engine.knows_path(to, clock::now()))
    }

    /// Runs `look` on the engine, for status and tests. The lock is held
    /// only while `look` runs, which can't await. `look` must not call back
    /// into the node, such as to register or send: that waits for the same
    /// lock, and never gets it.
    pub fn inspect<R>(&self, look: impl FnOnce(&Engine) -> R) -> R {
        look(&self.network.backend().engine())
    }

    /// A fresh ID for an interface about to be opened. IDs are never reused:
    /// once all 2^32 are taken, every further one is the last, and the node
    /// refuses interfaces that repeat an ID.
    pub fn interface_id(&self) -> InterfaceId {
        self.shared.next_id()
    }

    /// Hands `interface` to the node, which opens it and announces on it.
    /// An interface routing has no room for, or whose ID is in use, is
    /// closed and counted in [`Node::interfaces_refused`].
    ///
    /// # Errors
    ///
    /// The interface back if the node has shut down or too many are waiting
    /// to be added.
    pub fn add_interface(&self, interface: Interface) -> Result<(), Interface> {
        self.shared.add(&self.adding, interface)
    }

    /// The addresses the node is listening on, as bound.
    #[must_use]
    pub fn listening(&self) -> Vec<std::net::SocketAddr> {
        self.shared.listening()
    }

    /// Whether the node has stopped, by shutdown or because its driver
    /// ended.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.shared.is_stopped()
    }

    /// Interfaces open.
    #[must_use]
    pub fn interfaces(&self) -> usize {
        self.shared.interfaces.load(Ordering::Acquire)
    }

    /// Interfaces closed at once because routing had no room or their ID
    /// was in use.
    #[must_use]
    pub fn interfaces_refused(&self) -> u64 {
        self.shared.interfaces_refused.load(Ordering::Relaxed)
    }

    /// Frames handed to interfaces, and frames taken from them: on
    /// point-to-point links, equal totals across connected nodes mean
    /// nothing is in flight.
    #[must_use]
    pub fn traffic(&self) -> (u64, u64) {
        (
            self.shared.frames_sent.load(Ordering::Relaxed),
            self.shared.frames_received.load(Ordering::Relaxed),
        )
    }

    /// Frames lost because their interface closed as they were handed over.
    #[must_use]
    pub fn frames_dropped(&self) -> u64 {
        self.shared.frames_dropped.load(Ordering::Relaxed)
    }

    /// Stops the node: sends are refused, streams yield what they hold and
    /// end, and every interface closes.
    pub fn shutdown(&self) {
        self.network.close();
        self.shared.stop();
    }

    /// A view of the node for tools such as a control socket, which doesn't
    /// keep it running.
    #[must_use]
    pub fn watch(&self) -> NodeWatch {
        NodeWatch {
            network: Arc::clone(&self.network),
            shared: Arc::clone(&self.shared),
        }
    }

    /// What listening and dialling tasks need: the shared state, and a way
    /// to add interfaces that doesn't keep the node alive.
    pub(crate) fn parts(&self) -> (Arc<Shared>, mpsc::WeakSender<Interface>) {
        (Arc::clone(&self.shared), self.adding.downgrade())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use kouneli_core::InboundConfig;
    use kouneli_node::IdentityKeys;

    use super::Node;
    use crate::emission::EmissionStore;

    #[test]
    fn the_counters_report_what_the_driver_counted() {
        let dir = std::env::temp_dir().join(format!("kouneli-counters-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let store = EmissionStore::open(&dir).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let keys = IdentityKeys::generate().unwrap();
        let node = Node::start(keys, InboundConfig::default(), store).unwrap();
        node.shared.interfaces_refused.store(2, Ordering::Relaxed);
        node.shared.frames_dropped.store(3, Ordering::Relaxed);
        node.shared.frames_sent.store(4, Ordering::Relaxed);
        node.shared.frames_received.store(5, Ordering::Relaxed);
        assert_eq!(node.traffic(), (4, 5));
        assert_eq!((node.interfaces_refused(), node.frames_dropped()), (2, 3));
        let first = node.interface_id();
        assert_ne!(first, node.interface_id());
        node.shared.next_id.store(u32::MAX, Ordering::Relaxed);
        assert_eq!(
            node.interface_id(),
            node.interface_id(),
            "the last ID repeats"
        );
        drop(node);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
